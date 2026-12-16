//! Battle playback controls, timeline queries, combatant mutations, phone hands, and view helpers.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Instant;

use df_battle_hand::wire::HandError;
use df_battle_script::{BattleSnapshot, HeroBattleState};
use df_battlefield::timeline::{SeekTarget, TimelineView};
use df_battlefield::wire::{BattleView, DataFailureView, InspectView, MusicView};

use crate::feed::SliceFailures;
use crate::floor::FloorGrid;
use crate::hand::view::{HandContext, hand_view};
use crate::hand::{HandInput, HandState};
use crate::intro::HoldEnd;
use crate::replay::Timeline;
use crate::tempo::compose;

use super::holds::show_opening_of;
use super::{Arena, ArenaError, HandAnswer};

impl Arena {
    /// Pauses or resumes the paced ticks (live play, or playing the recording while reviewing);
    /// `None` toggles. Returns whether they are paused now.
    pub fn set_paused(&self, paused: Option<bool>) -> bool {
        let now = paused.unwrap_or(!self.paused());
        let was = self.paused.swap(now, Ordering::Relaxed);
        let mut since = self
            .paused_since
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match (was, now) {
            (false, true) => {
                let at = Instant::now();
                *since = Some(at);
                self.freeze_holds(at);
            }
            (true, false) if since.take().is_some() => self.thaw_holds(Instant::now()),
            _ => {}
        }
        if was != now {
            let mut fields = serde_json::Map::new();
            fields.insert("level".to_owned(), serde_json::json!(self.level));
            fields.insert("paused".to_owned(), serde_json::json!(now));
            self.log_sink.record(
                "arena",
                "info",
                if now { "arena_pause" } else { "arena_resume" },
                format!(
                    "arena {} {}",
                    self.level,
                    if now { "paused" } else { "resumed" }
                ),
                fields,
            );
            self.notify();
            if !now {
                self.wake_ticks.notify_one();
            }
        }
        now
    }

    pub async fn snapshot(&self) -> Result<BattleSnapshot, ArenaError> {
        let runtime = Arc::clone(&self.runtime);
        tokio::task::spawn_blocking(move || runtime.snapshot())
            .await
            .map_err(|_| ArenaError::Interrupted)?
            .map_err(ArenaError::Runtime)
    }

    /// Synchronizes tabletop or previous-wave [`HeroBattleState`] records into this arena's live
    /// battle ECS world, notifying watchers if any hero entity was updated.
    pub async fn sync_hero_states(
        &self,
        states: Vec<HeroBattleState>,
    ) -> Result<usize, ArenaError> {
        if states.is_empty() {
            return Ok(0);
        }
        let updated = self
            .with_timeline(move |runtime, _| Ok(runtime.sync_hero_states(&states)?))
            .await?;
        if updated > 0 {
            self.notify();
        }
        Ok(updated)
    }

    /// Extracts live [`HeroBattleState`] records for every non-token hero combatant in this arena.
    pub async fn extract_hero_states(&self) -> Result<Vec<HeroBattleState>, ArenaError> {
        let runtime = Arc::clone(&self.runtime);
        tokio::task::spawn_blocking(move || runtime.extract_hero_states())
            .await
            .map_err(|_| ArenaError::Interrupted)?
            .map_err(ArenaError::Runtime)
    }

    /// Reads the current snapshot and waiting hero in a single blocking hop on the runtime.
    pub(crate) async fn snapshot_and_waiting(
        &self,
    ) -> Result<(Arc<BattleSnapshot>, Option<String>), ArenaError> {
        let runtime = Arc::clone(&self.runtime);
        tokio::task::spawn_blocking(move || {
            let snapshot = runtime.snapshot().map_err(ArenaError::Runtime)?;
            let waiting = HandState::read(&runtime)
                .ok()
                .and_then(|state| state.waiting().map(|waiting| waiting.id.to_owned()));
            Ok((Arc::new(snapshot), waiting))
        })
        .await
        .map_err(|_| ArenaError::Interrupted)?
    }

    /// Plays one whole turn now: live, recorded; while reviewing, to the next recorded turn.
    pub async fn step(&self) -> Result<(), ArenaError> {
        self.end_opening(HoldEnd::Step);
        self.with_timeline(|runtime, timeline| timeline.step_turn(runtime))
            .await?;
        self.advance_holds_to_snapshot().await;
        self.mark_active_for_ticks();
        self.notify();
        Ok(())
    }

    /// Spawns a combatant into this running battle and splices it into initiative order.
    pub async fn add_combatant(
        &self,
        entry: serde_json::Value,
        side: String,
    ) -> Result<serde_json::Value, ArenaError> {
        let added = self
            .with_timeline(move |runtime, _timeline| Ok(runtime.add_combatant(entry, &side)?))
            .await?;
        self.mark_active_for_ticks();
        self.notify();
        Ok(added)
    }

    /// Removes a combatant from this running battle.
    pub async fn remove_combatant(&self, id: String) -> Result<serde_json::Value, ArenaError> {
        let removed = self
            .with_timeline(move |runtime, _timeline| Ok(runtime.remove_combatant(&id)?))
            .await?;
        self.mark_active_for_ticks();
        self.notify();
        Ok(removed)
    }

    /// Starts the battle again from its seed, in a new recording; heroes played by phones stay
    /// theirs. The claims are written before the recording begins, so its step 0 holds them and
    /// no tick plays; the new opening holds before the timeline is let go, so nothing acts before
    /// it, and the first offer comes with the first paced tick after it.
    pub async fn reset(&self) -> Result<(), ArenaError> {
        let (source, level, opening) = (
            self.source.clone(),
            self.level.clone(),
            Arc::clone(&self.opening),
        );
        self.with_timeline(move |runtime, timeline| {
            let claims = HandState::read(runtime)?.claims();
            runtime.reset()?;
            if let Some(claims) = claims {
                runtime.set_resource(&claims.resource, claims.value)?;
            }
            *timeline = Timeline::begin(runtime, source)?;
            show_opening_of(&opening, &level, runtime);
            Ok(())
        })
        .await?;
        self.reread_assets().await;
        self.clear_dice_hold();
        self.clear_move_hold();
        self.narration_now().clear();
        self.caption_hold
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
        *self
            .slice_failures
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = SliceFailures::default();
        self.explored
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
        let mut fields = serde_json::Map::new();
        fields.insert("level".to_owned(), serde_json::json!(self.level));
        self.log_sink.record(
            "arena",
            "info",
            "arena_reset",
            format!("arena {} reset", self.level),
            fields,
        );
        self.mark_active_for_ticks();
        self.notify();
        Ok(())
    }

    /// Computes party line-of-sight against `floor`, updates this arena's explored fog memory,
    /// and strips unseen enemies from `view` before it is serialized to clients.
    pub fn apply_visibility(&self, floor: &FloorGrid, view: &mut BattleView) {
        let mut explored = self
            .explored
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        crate::view::apply_party_visibility(floor, &mut explored, view);
    }

    /// Moves the battle to `target` of its recording; a divergence found on the way pauses it.
    pub async fn seek(&self, target: SeekTarget) -> Result<TimelineView, ArenaError> {
        let (level, opening) = (self.level.clone(), Arc::clone(&self.opening));
        let diverged = self
            .with_timeline(move |runtime, timeline| {
                timeline.seek(runtime, target)?;
                // Back at its start the battle shows its opening again, held before a tick can
                // play; anywhere else it has none.
                if timeline.position() == 0 {
                    show_opening_of(&opening, &level, runtime);
                } else {
                    opening
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .end(&level, HoldEnd::Seek, Instant::now());
                }
                Ok(timeline.diverged())
            })
            .await?;
        self.advance_holds_to_snapshot().await;
        self.narration_now().clear();
        self.caption_hold
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
        if diverged {
            self.set_paused(Some(true));
        }
        self.mark_active_for_ticks();
        self.notify();
        self.timeline().await
    }

    /// Plays on live from the point shown, in a branch of the recording, and unpauses.
    pub async fn resume(&self) -> Result<TimelineView, ArenaError> {
        self.with_timeline(|runtime, timeline| timeline.resume(runtime))
            .await?;
        self.end_opening(HoldEnd::Step);
        self.set_paused(Some(false));
        self.mark_active_for_ticks();
        self.notify();
        self.timeline().await
    }

    /// The timeline as the page draws it.
    pub async fn timeline(&self) -> Result<TimelineView, ArenaError> {
        let (playing, tick_ms) = (!self.paused(), self.tick_ms());
        self.with_timeline(move |_, timeline| Ok(timeline.view(playing, tick_ms)))
            .await
    }

    /// The data files that failed to load and still stand, after reading `snapshot`.
    pub fn data_failures(&self, snapshot: &BattleSnapshot) -> Vec<DataFailureView> {
        self.slice_failures
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .update(snapshot)
    }

    /// Plays a phone's `input` for `hero` (none: only reads), then the battle as that phone sees
    /// it, for `hero` when one is named. While the battle holds its opening every input is turned
    /// down (`HandError::Opening`): a claim or a choice would play a tick under the opening, and no
    /// offer is shown or timed until it ends.
    pub async fn hand(
        &self,
        hero: Option<String>,
        input: Option<HandInput>,
    ) -> Result<HandAnswer, ArenaError> {
        let level = self.level.clone();
        let opening = self.holds_opening();
        let had_input = input.is_some();
        let (outcome, view, state) = self
            .with_timeline(move |runtime, timeline| {
                let outcome = match (hero.as_deref(), input) {
                    (Some(_), Some(_)) if opening => Err(HandError::Opening),
                    (Some(hero), Some(input)) => crate::hand::play(runtime, timeline, hero, input)?,
                    _ => Ok(()),
                };
                let snapshot = runtime.snapshot()?;
                let state = HandState::read(runtime)?;
                let context = HandContext {
                    level: &level,
                    hero: hero.as_deref(),
                    reviewing: !timeline.is_live(),
                    opening,
                };
                let view = hand_view(&snapshot, &state, &context);
                Ok((outcome, view, state))
            })
            .await?;
        if !opening {
            self.hand_offers.note(&self.level, &state);
        }
        if had_input && outcome.is_ok() {
            self.notify();
        }
        Ok(HandAnswer { outcome, view })
    }

    /// Square (`col`, `row`) of the battle on `floor` as the rules answer it
    /// (`rules.query("inspect")`: distance and cover from the active combatant).
    pub async fn inspect(
        &self,
        floor: &FloorGrid,
        col: u16,
        row: u16,
    ) -> Result<InspectView, ArenaError> {
        let runtime = Arc::clone(&self.runtime);
        let answer = tokio::task::spawn_blocking(move || {
            runtime.query("inspect", serde_json::json!({ "col": col, "row": row }))
        })
        .await
        .map_err(|_| ArenaError::Interrupted)?
        .map_err(ArenaError::Runtime)?;
        Ok(crate::view::inspected(&answer, floor, col, row))
    }

    /// The music after hearing `snapshot` of this battle; `None` without a music table.
    pub fn music(&self, snapshot: &BattleSnapshot) -> Option<MusicView> {
        let now_ms = u64::try_from(self.music_clock.elapsed().as_millis()).unwrap_or(u64::MAX);
        let composed = compose::installed()
            .map(|composer| composer.composed())
            .unwrap_or_default();
        let mut music = self
            .music
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let music = music.as_mut()?;
        music.observe(snapshot, now_ms, &composed);
        Some(music.view(now_ms))
    }

    /// The hero waiting for its phone's move, when one is; a hand that cannot be read names none.
    pub async fn waiting_on(&self) -> Option<String> {
        let runtime = Arc::clone(&self.runtime);
        let read = tokio::task::spawn_blocking(move || HandState::read(&runtime)).await;
        let state = read.ok()?.ok()?;
        state.waiting().map(|waiting| waiting.id.to_owned())
    }

    /// Milliseconds the hero waited from offer `stamp` to now, when the offer was seen.
    pub fn hand_waited_ms(&self, hero: &str, stamp: u64) -> Option<u128> {
        self.hand_offers.waited_ms(hero, stamp)
    }
}
