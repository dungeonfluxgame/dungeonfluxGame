//! Bounded background hero 3D model generation pipeline (Stage 1 front/back T-poses, Stage 2
//! multiview mesh + orientation + Mixamo auto-rig + rig fit, spend metering, and persistence).

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use tokio::task::JoinHandle;
use tokio::time::Instant;

use df_commerce::margin::ModelKind;
use df_playground::look::wire::{HeroModelFit, HeroModelStage};
use df_rig::{GlbCause, RigError};
use df_table::ports::Clock;
use df_types::saturating_millis;

use crate::atomic_file::write_atomically;
use crate::creation::rig_fit::{
    DisabledRigFitAdvisor, RigFitAdvisor, RigFitLimits, fit_and_store,
};
use crate::imagegen::ImageGenerator;
use crate::media_library::media_directory;
use crate::observe::WallClock;
use crate::spend::{SpendCharge, SpendRefusal, format_spend_audit_line};
use crate::state::AppState;

use super::port::{
    BattleModelCause, BattleModelPort, DisabledBattleModelAdapter, MeshRequest, RigRequest,
    battle_model_port_from_environment,
};
use super::status::{
    HeroModelStatus, HeroModelStatusRecord, TriggerOutcome, hero_glb_file_name, hero_glb_path,
    hero_model_status, hero_models_dir, hero_status_path, inspect_hip_height,
    mirror_account_hero_glb, normalize_glb_facing, species_height_meters, write_status_async,
};
use super::tpose::{
    HeroModelPlan, generate_tpose_back, generate_tpose_front, load_hero_model_plan,
    mime_for_media_name, read_file_async,
};

const DEFAULT_MODEL_3D_DEADLINE: Duration = Duration::from_secs(600);
const MAXIMUM_TRACKED_JOBS: usize = 128;

struct InFlightModelJob {
    portrait_revision: String,
    task: JoinHandle<()>,
}

/// Owner of bounded background hero 3D model generation jobs for one [`AppState`] / `LookStudio`.
pub struct HeroModelPipeline {
    generator: Arc<ImageGenerator>,
    port: Arc<dyn BattleModelPort>,
    rig_advisor: Arc<dyn RigFitAdvisor>,
    rig_fit_limits: RigFitLimits,
    deadline: Duration,
    in_flight: Mutex<BTreeMap<u64, InFlightModelJob>>,
}

impl HeroModelPipeline {
    /// Creates a pipeline using `generator` for Stage 1 T-poses and `port` for Stage 2 3D models.
    #[must_use]
    pub fn new(generator: Arc<ImageGenerator>, port: Arc<dyn BattleModelPort>) -> Self {
        Self {
            generator,
            port,
            rig_advisor: Arc::new(DisabledRigFitAdvisor),
            rig_fit_limits: RigFitLimits::default(),
            deadline: DEFAULT_MODEL_3D_DEADLINE,
            in_flight: Mutex::new(BTreeMap::new()),
        }
    }

    /// Sets the advisor a rig that does not fit by its structure is put to (none by default).
    #[must_use]
    pub fn with_rig_advisor(mut self, advisor: Arc<dyn RigFitAdvisor>) -> Self {
        self.rig_advisor = advisor;
        self
    }

    /// Overrides the bounds of the rig fit's advisor rounds.
    #[must_use]
    pub fn with_rig_fit_limits(mut self, limits: RigFitLimits) -> Self {
        self.rig_fit_limits = limits;
        self
    }

    /// Creates a disabled pipeline that never spawns background jobs (default for unit tests).
    #[must_use]
    pub fn disabled(generator: Arc<ImageGenerator>) -> Self {
        Self::new(generator, Arc::new(DisabledBattleModelAdapter))
    }

    /// Creates a pipeline configured from process environment variables.
    #[must_use]
    pub fn from_environment(generator: Arc<ImageGenerator>) -> Self {
        Self::new(generator, battle_model_port_from_environment())
    }

    /// Overrides the per-call Stage 2 provider deadline.
    #[must_use]
    pub fn with_deadline(mut self, deadline: Duration) -> Self {
        self.deadline = deadline;
        self
    }

    /// Whether both Stage 1 image generation and Stage 2 3D model generation are switched on.
    #[must_use]
    pub fn is_enabled(&self) -> bool {
        self.generator.generates() && self.port.is_enabled()
    }

    /// Whether a background 3D model task is currently running for `hero_id`.
    #[must_use]
    pub fn is_running(&self, hero_id: u64) -> bool {
        let guard = self
            .in_flight
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        guard
            .get(&hero_id)
            .is_some_and(|job| !job.task.is_finished())
    }

    /// Aborts any in-flight background 3D model task for `hero_id`.
    pub fn cancel_hero(&self, hero_id: u64) {
        let removed = {
            let mut guard = self
                .in_flight
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            guard.remove(&hero_id)
        };
        if let Some(job) = removed
            && !job.task.is_finished()
        {
            job.task.abort();
        }
    }

    /// Non-blocking Look Studio lock-in trigger: deduplicates by portrait revision and spawns a
    /// bounded background task that generates Stage 1 front/back T-poses and Stage 2 oriented 3D
    /// GLB without delaying the caller.
    pub async fn trigger_for_hero(
        self: &Arc<Self>,
        app: &Arc<AppState>,
        seat: Option<u64>,
        hero_id: u64,
    ) -> TriggerOutcome {
        if !self.is_enabled() {
            return TriggerOutcome::Disabled;
        }
        let Some(plan) = load_hero_model_plan(app, hero_id).await else {
            return TriggerOutcome::MissingAnchor;
        };
        let players_dir = app.players_dir().to_path_buf();
        let revision = plan.portrait_revision.clone();
        let already_ready = tokio::task::spawn_blocking(move || {
            let Some(existing) = hero_model_status(&players_dir, hero_id) else {
                return false;
            };
            existing.portrait_revision == revision
                && matches!(existing.status, HeroModelStatus::Ready { .. })
                && hero_glb_path(&players_dir, hero_id).is_file()
        })
        .await
        .unwrap_or(false);
        if already_ready {
            return TriggerOutcome::AlreadyReady;
        }

        // Check in-flight deduplication and abort any superseded revision under one short lock.
        let mut guard = self
            .in_flight
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        prune_finished_jobs(&mut guard);
        if let Some(active) = guard.get(&hero_id)
            && !active.task.is_finished()
        {
            if active.portrait_revision == plan.portrait_revision {
                return TriggerOutcome::AlreadyInFlight;
            }
            active.task.abort();
        }
        if guard.len() >= MAXIMUM_TRACKED_JOBS {
            return TriggerOutcome::Disabled;
        }

        let pipeline = Arc::clone(self);
        let owner = Arc::clone(app);
        let plan_revision = plan.portrait_revision.clone();
        let task = tokio::spawn(async move {
            let _record = pipeline.execute_plan(&owner, seat, plan).await;
        });
        guard.insert(
            hero_id,
            InFlightModelJob {
                portrait_revision: plan_revision,
                task,
            },
        );
        TriggerOutcome::Spawned
    }

    /// Cancels any stale in-flight job for `hero_id`, clears a `Failed` or standee-fallback
    /// status sidecar so `trigger_for_hero` does not short-circuit as already ready, and
    /// re-triggers background 3D model generation with full spend metering and dev-safety checks.
    pub async fn retry_for_hero(
        self: &Arc<Self>,
        app: &Arc<AppState>,
        seat: Option<u64>,
        hero_id: u64,
    ) -> TriggerOutcome {
        if !self.is_enabled() {
            return TriggerOutcome::Disabled;
        }
        self.cancel_hero(hero_id);
        let players_dir = app.players_dir().to_path_buf();
        let _ = tokio::task::spawn_blocking(move || {
            let Some(existing) = hero_model_status(&players_dir, hero_id) else {
                return;
            };
            if matches!(
                existing.status.stage(),
                HeroModelStage::Failed
                    | HeroModelStage::Ready {
                        fit: Some(HeroModelFit::FellBack),
                    }
            ) {
                let _ = std::fs::remove_file(hero_status_path(&players_dir, hero_id));
            }
        })
        .await;
        self.trigger_for_hero(app, seat, hero_id).await
    }

    /// Runs the full two-stage hero 3D model pipeline inline for `hero_id` and returns its final
    /// persisted [`HeroModelStatusRecord`]. Primarily for deterministic tests and operator tools.
    pub async fn run_hero_model_now(
        self: &Arc<Self>,
        app: &Arc<AppState>,
        seat: Option<u64>,
        hero_id: u64,
    ) -> HeroModelStatusRecord {
        if !self.is_enabled() {
            return HeroModelStatusRecord {
                hero_id,
                portrait_revision: String::new(),
                updated_ms: WallClock.now_ms(),
                status: HeroModelStatus::Failed {
                    reason: BattleModelCause::Disabled.key().to_owned(),
                },
            };
        }
        let Some(plan) = load_hero_model_plan(app, hero_id).await else {
            return HeroModelStatusRecord {
                hero_id,
                portrait_revision: String::new(),
                updated_ms: WallClock.now_ms(),
                status: HeroModelStatus::Failed {
                    reason: "missing_anchor".to_owned(),
                },
            };
        };
        self.execute_plan(app, seat, plan).await
    }

    async fn execute_plan(
        &self,
        app: &Arc<AppState>,
        seat: Option<u64>,
        plan: HeroModelPlan,
    ) -> HeroModelStatusRecord {
        let started = Instant::now();
        let hero_id = plan.hero_id;
        let revision = plan.portrait_revision.clone();
        let seat_label = seat.map(|num| format!("seat-{num}"));

        let _ = write_status_async(
            app.players_dir().to_path_buf(),
            hero_id,
            &revision,
            HeroModelStatus::Pending,
        )
        .await;
        app.record_line_and_echo(format!(
            "HERO_3D started hero={hero_id} adapter={} revision={}",
            self.port.name(),
            &revision[..revision.len().min(12)]
        ));

        let _ = write_status_async(
            app.players_dir().to_path_buf(),
            hero_id,
            &revision,
            HeroModelStatus::GeneratingTpose,
        )
        .await;

        let tpose_front_file = match generate_tpose_front(&self.generator, app, &plan).await {
            Ok(file) => file,
            Err(reason) => {
                app.record_line_and_echo(format!(
                    "HERO_3D failed hero={hero_id} stage=tpose_front reason={reason}"
                ));
                return write_status_async(
                    app.players_dir().to_path_buf(),
                    hero_id,
                    &revision,
                    HeroModelStatus::Failed { reason },
                )
                .await;
            }
        };

        let tpose_back_file =
            match generate_tpose_back(&self.generator, app, &plan, &tpose_front_file).await {
                Ok(file) => Some(file),
                Err(reason) => {
                    app.record_line_and_echo(format!(
                        "HERO_3D skipped hero={hero_id} stage=tpose_back reason={reason}"
                    ));
                    None
                }
            };

        let media_dir = media_directory(app.playground().files());
        let front_path = media_dir.join(&tpose_front_file);
        let back_path = tpose_back_file.as_ref().map(|file| media_dir.join(file));
        let Ok(front_bytes) = read_file_async(front_path).await else {
            let reason = "tpose_front_unreadable".to_owned();
            app.record_line_and_echo(format!(
                "HERO_3D failed hero={hero_id} stage=read_tpose reason={reason}"
            ));
            return write_status_async(
                app.players_dir().to_path_buf(),
                hero_id,
                &revision,
                HeroModelStatus::Failed { reason },
            )
            .await;
        };
        let back_bytes = match back_path {
            Some(path) => read_file_async(path).await.ok(),
            None => None,
        };

        let _ = write_status_async(
            app.players_dir().to_path_buf(),
            hero_id,
            &revision,
            HeroModelStatus::GeneratingMesh,
        )
        .await;

        let mesh_reservation = match app
            .spend()
            .reserve_pool_owned(self.port.estimated_mesh_supplier_micro_usd())
        {
            Ok(reservation) => reservation,
            Err(refusal) => {
                let reason = refusal_reason(refusal).to_owned();
                app.record_line_and_echo(format!(
                    "HERO_3D skipped hero={hero_id} stage=mesh reason={reason}"
                ));
                return write_status_async(
                    app.players_dir().to_path_buf(),
                    hero_id,
                    &revision,
                    HeroModelStatus::Failed { reason },
                )
                .await;
            }
        };

        let mesh_request = MeshRequest {
            hero_id,
            front_image_bytes: front_bytes,
            front_mime: mime_for_media_name(&tpose_front_file).to_owned(),
            back_mime: tpose_back_file
                .as_deref()
                .map(|file| mime_for_media_name(file).to_owned()),
            back_image_bytes: back_bytes,
        };
        let mesh_output = match self.port.generate_mesh(&mesh_request, self.deadline).await {
            Ok(output) => {
                let (entry, balance) = mesh_reservation.commit(SpendCharge {
                    kind: ModelKind::Model3d,
                    provider: output.provider.clone(),
                    model: output.model.clone(),
                    supplier_micro_usd: output.supplier_micro_usd,
                    seat: seat_label.clone(),
                });
                app.record_line(format_spend_audit_line(&entry, balance));
                output
            }
            Err(error) => {
                mesh_reservation.release();
                let reason = error.cause.key().to_owned();
                app.record_line_and_echo(format!(
                    "HERO_3D failed hero={hero_id} stage=mesh cause={reason}"
                ));
                return write_status_async(
                    app.players_dir().to_path_buf(),
                    hero_id,
                    &revision,
                    HeroModelStatus::Failed { reason },
                )
                .await;
            }
        };

        let raw_glb = mesh_output.glb_bytes;
        let turned_glb = match tokio::task::spawn_blocking(move || normalize_glb_facing(&raw_glb))
            .await
            .map_err(|_| RigError::InvalidGlb {
                cause: GlbCause::Truncated,
            })
            .and_then(|res| res)
        {
            Ok(bytes) => bytes,
            Err(_) => {
                let reason = "glb_orientation_failed".to_owned();
                app.record_line_and_echo(format!(
                    "HERO_3D failed hero={hero_id} stage=orient reason={reason}"
                ));
                return write_status_async(
                    app.players_dir().to_path_buf(),
                    hero_id,
                    &revision,
                    HeroModelStatus::Failed { reason },
                )
                .await;
            }
        };

        let height_m = species_height_meters(&plan.species);
        let (final_glb, rigged) = if self.port.rig_enabled() {
            let rig_reservation = match app
                .spend()
                .reserve_pool_owned(self.port.estimated_rig_supplier_micro_usd())
            {
                Ok(reservation) => reservation,
                Err(refusal) => {
                    let reason = refusal_reason(refusal).to_owned();
                    app.record_line_and_echo(format!(
                        "HERO_3D skipped hero={hero_id} stage=rig reason={reason}"
                    ));
                    return write_status_async(
                        app.players_dir().to_path_buf(),
                        hero_id,
                        &revision,
                        HeroModelStatus::Failed { reason },
                    )
                    .await;
                }
            };
            let _ = write_status_async(
                app.players_dir().to_path_buf(),
                hero_id,
                &revision,
                HeroModelStatus::Rigging,
            )
            .await;
            let rig_request = RigRequest {
                hero_id,
                turned_glb_bytes: turned_glb,
                height_meters: height_m,
            };
            match self.port.rig_character(&rig_request, self.deadline).await {
                Ok(output) => {
                    let (entry, balance) = rig_reservation.commit(SpendCharge {
                        kind: ModelKind::Model3d,
                        provider: output.provider.clone(),
                        model: output.model.clone(),
                        supplier_micro_usd: output.supplier_micro_usd,
                        seat: seat_label,
                    });
                    app.record_line(format_spend_audit_line(&entry, balance));
                    (output.glb_bytes, true)
                }
                Err(error) => {
                    rig_reservation.release();
                    let reason = error.cause.key().to_owned();
                    app.record_line_and_echo(format!(
                        "HERO_3D failed hero={hero_id} stage=rig cause={reason}"
                    ));
                    return write_status_async(
                        app.players_dir().to_path_buf(),
                        hero_id,
                        &revision,
                        HeroModelStatus::Failed { reason },
                    )
                    .await;
                }
            }
        } else {
            (turned_glb, false)
        };
        let (final_glb, rig_fit) = if rigged {
            let (fitted_glb, summary) = fit_and_store(
                app,
                hero_id,
                &revision,
                final_glb,
                height_m,
                self.rig_advisor.as_ref(),
                self.rig_fit_limits,
            )
            .await;
            (fitted_glb, Some(summary))
        } else {
            (final_glb, None)
        };

        let assets_dir = app.playground().files().assets().to_path_buf();
        let players_dir = app.players_dir().to_path_buf();
        let account_id = plan.account_id.clone();
        let write_result = tokio::task::spawn_blocking(move || {
            let hip_height_m = inspect_hip_height(&assets_dir, &final_glb);
            let models_dir = hero_models_dir(&players_dir);
            let glb_name = hero_glb_file_name(hero_id);
            write_atomically(&models_dir, &glb_name, &final_glb)?;
            if let Some(account) = account_id.as_deref() {
                mirror_account_hero_glb(&players_dir, account, &glb_name, &final_glb);
            }
            Ok::<(String, Option<f32>), std::io::Error>((glb_name, hip_height_m))
        })
        .await;

        let (glb_file, hip_height_m) = match write_result {
            Ok(Ok(written)) => written,
            _ => {
                let reason = "glb_write_failed".to_owned();
                app.record_line_and_echo(format!(
                    "HERO_3D failed hero={hero_id} stage=persist reason={reason}"
                ));
                return write_status_async(
                    app.players_dir().to_path_buf(),
                    hero_id,
                    &revision,
                    HeroModelStatus::Failed { reason },
                )
                .await;
            }
        };

        let ready = HeroModelStatus::Ready {
            glb_file: glb_file.clone(),
            tpose_front: tpose_front_file,
            tpose_back: tpose_back_file,
            height_m: Some(height_m),
            hip_height_m,
            rigged,
            rig_fit: rig_fit.map(Box::new),
        };
        let record =
            write_status_async(app.players_dir().to_path_buf(), hero_id, &revision, ready).await;
        let ms = saturating_millis(started.elapsed());
        app.record_line_and_echo(format!(
            "HERO_3D ready hero={hero_id} glb={glb_file} rigged={rigged} ms={ms}"
        ));
        record
    }
}

fn prune_finished_jobs(jobs: &mut BTreeMap<u64, InFlightModelJob>) {
    jobs.retain(|_, job| !job.task.is_finished());
}

fn refusal_reason(refusal: SpendRefusal) -> &'static str {
    match refusal {
        SpendRefusal::InsufficientPool { .. } => "insufficient_pool",
        SpendRefusal::InvalidMargin(_) => "invalid_margin",
    }
}
