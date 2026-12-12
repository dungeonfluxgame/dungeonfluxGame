//! What the playground is showing, and how many changes it has had.
//!
//! One lock holds the controls, the live scene overlay, the revision and a fixture generation. A
//! change is checked and applied under that lock, so it is all or nothing; a change computed
//! against a fixture that has since changed (a scene change, or a choice of fixture) is refused
//! instead of applied to the wrong scene; and the audit line of a change is written by a callback
//! that runs with the lock held, so the log is in revision order. Refusals are typed, so the routes
//! answer with the right status, the log names the reason as a key, and a bug is not mistaken
//! for a refusal.

use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use axum::http::StatusCode;

use df_playground::controls::{Controls, ControlsChange, ControlsError, ControlsReply, PlateTimer};
use df_playground::fixture::{Camera, Fixture, ImageRef};
use df_playground::limits::MINIMUM_ZOOM_PERCENT;
use df_playground::media::ClientReport;
use df_playground::overlay::Edit;
use df_playground::scene::{SceneChange, SceneError, SceneOverlay};
use df_table::ports::Clock;
use df_types::saturating_millis;

use super::clients::ClientTable;
use super::files::PlaygroundFiles;
use super::settings::{Restore, restore};
use crate::limits::MAXIMUM_BATCH_CHANGES;
use crate::wire::ClientView;

/// Why a change of the controls was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ControlsChangeError {
    /// The fixture chosen is not among the files; `available` are the ones that are.
    NoSuchFixture {
        name: String,
        available: Vec<String>,
    },
    /// The fixture files changed (one was written or removed, or another was shown) between
    /// reading their names and applying the choice.
    FixtureChanged,
    /// A batch with no change in it.
    EmptyBatch,
    /// A batch with more changes than `MAXIMUM_BATCH_CHANGES`.
    TooManyChanges { given: usize },
    /// The playground's own checks refuse the change.
    Invalid(ControlsError),
}

/// Transitional name of `ControlsChangeError`, for a test outside this area that still uses it.
pub type ControlsRefusal = ControlsChangeError;

impl ControlsChangeError {
    pub fn status(&self) -> StatusCode {
        match self {
            Self::FixtureChanged => StatusCode::CONFLICT,
            Self::NoSuchFixture { .. }
            | Self::EmptyBatch
            | Self::TooManyChanges { .. }
            | Self::Invalid(_) => StatusCode::BAD_REQUEST,
        }
    }

    /// A closed word for the audit line, so a log says why without carrying free text.
    pub fn key(&self) -> &'static str {
        match self {
            Self::NoSuchFixture { .. } => "no_such_fixture",
            Self::FixtureChanged => "fixture_changed",
            Self::EmptyBatch => "empty_batch",
            Self::TooManyChanges { .. } => "too_many_changes",
            Self::Invalid(ControlsError::UnknownStatus(_)) => "unknown_status",
            Self::Invalid(ControlsError::EmptyFixtureName) => "empty_fixture_name",
            Self::Invalid(ControlsError::TransitionTooLong(_)) => "transition_too_long",
            Self::Invalid(ControlsError::VolumeTooHigh(_)) => "volume_too_high",
        }
    }
}

impl fmt::Display for ControlsChangeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoSuchFixture { name, available } => write!(
                formatter,
                "there is no fixture '{name}'; the fixtures are: {}",
                if available.is_empty() {
                    "none".to_owned()
                } else {
                    available.join(", ")
                }
            ),
            Self::FixtureChanged => {
                formatter.write_str("the fixtures changed while this was being checked, try again")
            }
            Self::EmptyBatch => formatter.write_str("a batch needs at least one change"),
            Self::TooManyChanges { given } => write!(
                formatter,
                "a batch holds at most {MAXIMUM_BATCH_CHANGES} changes, not {given}"
            ),
            Self::Invalid(error) => write!(formatter, "{error}"),
        }
    }
}

impl std::error::Error for ControlsChangeError {}

/// Why a change of the scene was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SceneChangeError {
    /// The playground's own checks refuse the change.
    Invalid(SceneError),
    /// The fixture shown changed (another was chosen, or its file was written or removed) between
    /// reading it and applying the change.
    FixtureChanged,
}

impl SceneChangeError {
    pub fn status(&self) -> StatusCode {
        match self {
            Self::Invalid(_) => StatusCode::BAD_REQUEST,
            Self::FixtureChanged => StatusCode::CONFLICT,
        }
    }

    /// A closed word for the audit line, so a log says why without carrying free text.
    pub fn key(&self) -> &'static str {
        match self {
            Self::FixtureChanged => "fixture_changed",
            Self::Invalid(SceneError::Empty(_)) => "empty",
            Self::Invalid(SceneError::TooLong { .. }) => "too_long",
            Self::Invalid(SceneError::DuplicateMember(_)) => "duplicate_member",
            Self::Invalid(SceneError::UnknownMember(_)) => "unknown_member",
            Self::Invalid(SceneError::TooManyMembers) => "too_many_members",
            Self::Invalid(SceneError::TooManyChoices { .. }) => "too_many_choices",
            Self::Invalid(SceneError::InvalidVolume(_)) => "bad_volume",
            Self::Invalid(SceneError::InvalidRotation(_)) => "bad_rotation",
            Self::Invalid(SceneError::InvalidSlide | SceneError::SlideNeedsTheCard) => "bad_slide",
            Self::Invalid(SceneError::InvalidZoom(_)) => "bad_zoom",
            Self::Invalid(SceneError::InvalidCameraTime(_)) => "bad_camera_time",
            Self::Invalid(_) => "invalid_scene_change",
        }
    }
}

impl fmt::Display for SceneChangeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(error) => write!(formatter, "{error}"),
            Self::FixtureChanged => {
                formatter.write_str("the scene changed while this was being checked, try again")
            }
        }
    }
}

impl std::error::Error for SceneChangeError {}

/// What is shown, and which fixture it is built on.
#[derive(Debug)]
struct Shown {
    reply: ControlsReply,
    /// Rises whenever the fixture shown, or any fixture file, changes. A change that was checked
    /// against the files names the generation it read them at.
    generation: u64,
    /// Optional runtime override for the scheduled scene-update timer
    /// (`POST /dev/persona/frame/every`).
    plate_every_override_ms: Option<u64>,
}

/// Milliseconds since this clock was made, from the monotonic system clock: the playground's
/// default clock, read only here at the edge.
#[derive(Debug, Clone, Copy)]
pub struct RunClock {
    started: Instant,
}

impl RunClock {
    pub fn new() -> Self {
        Self {
            started: Instant::now(),
        }
    }
}

impl Default for RunClock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock for RunClock {
    fn now_ms(&self) -> u64 {
        saturating_millis(self.started.elapsed())
    }
}

/// What the playground is showing, the pages that are open, and where its files are.
pub struct PlaygroundState {
    files: PlaygroundFiles,
    shown: Mutex<Shown>,
    clients: ClientTable,
    /// Milliseconds of this run of the host, so a move can say how long ago it started and a page
    /// how long ago it last spoke.
    clock: Arc<dyn Clock>,
    /// How the remembered switches of this run came to be (`settings`).
    restored: Restore,
}

impl fmt::Debug for PlaygroundState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PlaygroundState")
            .field("files", &self.files)
            .field("shown", &self.shown)
            .field("clients", &self.clients)
            .finish_non_exhaustive()
    }
}

impl PlaygroundState {
    /// The playground of this run, timed by a `RunClock` started now. The switches the host
    /// remembers (`settings`) are read from the playground's directory; with none saved, or none
    /// readable, they are at their defaults.
    pub fn new(files: PlaygroundFiles, boot_id: String) -> Self {
        let restored = restore(files.assets());
        let controls = restored.settings().applied_to(Controls::default());
        Self {
            files,
            shown: Mutex::new(Shown {
                reply: ControlsReply {
                    revision: 0,
                    boot_id,
                    controls,
                    scene: SceneOverlay::default(),
                },
                generation: 0,
                plate_every_override_ms: None,
            }),
            clients: ClientTable::default(),
            clock: Arc::new(RunClock::new()),
            restored,
        }
    }

    /// The audit line that says where this run's remembered switches came from.
    pub(crate) fn restore_line(&self) -> String {
        self.restored.line()
    }

    /// The same playground timed by `clock`, so a test moves time itself.
    pub fn with_clock(self, clock: Arc<dyn Clock>) -> Self {
        Self { clock, ..self }
    }

    /// Milliseconds since this run of the host began.
    fn now_ms(&self) -> u64 {
        self.clock.now_ms()
    }

    fn lock(&self) -> MutexGuard<'_, Shown> {
        self.shown.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn files(&self) -> &PlaygroundFiles {
        &self.files
    }

    /// Remembers what a page said. See `ClientTable::record`.
    pub fn record_client(&self, client: String, report: ClientReport) {
        self.clients.record(client, report, None, self.now_ms());
    }

    /// The table of open pages, for the client routes, which write the lines it gives.
    pub(super) fn client_table(&self) -> &ClientTable {
        &self.clients
    }

    /// The pages heard from, by name, with how long ago each last spoke.
    pub fn clients(&self) -> Vec<ClientView> {
        self.clients_at(self.now_ms())
    }

    /// `clients` as of `now_ms` on the playground's clock, which tests move forward.
    pub fn clients_at(&self, now_ms: u64) -> Vec<ClientView> {
        self.clients.views_at(now_ms)
    }

    /// Milliseconds on the playground's clock now.
    pub fn clock_ms(&self) -> u64 {
        self.now_ms()
    }

    pub fn revision(&self) -> u64 {
        self.lock().reply.revision
    }

    /// Whether `boot_id` names this run of the host.
    pub fn is_boot(&self, boot_id: &str) -> bool {
        self.lock().reply.boot_id == boot_id
    }

    /// What is shown now, as it is, without looking at the fixture files, with each move saying how
    /// long ago it began as of this moment. The frame and `controls.json` both answer with this.
    pub fn snapshot(&self) -> ControlsReply {
        self.lock().reply.at(self.now_ms())
    }

    /// The live scene's own change of the backdrop, or `Keep` while it shows the fixture's.
    pub fn scene_backdrop(&self) -> Edit<ImageRef> {
        self.lock().reply.scene.backdrop.clone()
    }

    /// The generation of the fixture files as the playground knows them. Read it before reading
    /// the file names, and pass it with them to `change_all`.
    pub fn generation(&self) -> u64 {
        self.lock().generation
    }

    /// The fixture a scene change would sit on and its generation, or `None` while no fixture is
    /// shown.
    pub fn scene_target(&self) -> Option<(String, u64)> {
        let shown = self.lock();
        let name = shown.reply.controls.fixture.clone()?;
        Some((name, shown.generation))
    }

    /// Says that a fixture file was written or removed, so a change that read the old files is
    /// refused.
    pub fn fixture_files_changed(&self) {
        self.lock().generation += 1;
    }

    /// Makes one change to the live scene on top of `base`, the fixture shown at `generation`
    /// (from `scene_target`). A change that alters nothing does not count and `on_applied` is not
    /// called; otherwise it is called with the lock held, so its audit line is in revision order.
    pub fn change_scene(
        &self,
        change: SceneChange,
        base: &Fixture,
        generation: u64,
        on_applied: impl FnOnce(&ControlsReply),
    ) -> Result<ControlsReply, SceneChangeError> {
        self.change_scenes(vec![change], base, generation, on_applied)
    }

    /// Makes several changes to the live scene as one numbered change (a cue and its sound start
    /// together): if any is refused none is applied. Otherwise as `change_scene`.
    pub fn change_scenes(
        &self,
        changes: Vec<SceneChange>,
        base: &Fixture,
        generation: u64,
        on_applied: impl FnOnce(&ControlsReply),
    ) -> Result<ControlsReply, SceneChangeError> {
        let (reply, _) = self.change_scenes_tracking(changes, base, generation, |reply, _| {
            on_applied(reply);
        })?;
        Ok(reply)
    }

    /// Like [`Self::change_scenes`], eliding no-op `ClearNarration` changes when no narration box
    /// is active, passing only effective changes to `on_applied`, and returning whether the live
    /// scene actually changed.
    pub(super) fn change_scenes_tracking(
        &self,
        changes: Vec<SceneChange>,
        base: &Fixture,
        generation: u64,
        on_applied: impl FnOnce(&ControlsReply, &[SceneChange]),
    ) -> Result<(ControlsReply, bool), SceneChangeError> {
        let mut shown = self.lock();
        if shown.generation != generation {
            return Err(SceneChangeError::FixtureChanged);
        }
        let mut next = shown.reply.scene.clone();
        let now_ms = self.now_ms();
        let mut effective = Vec::with_capacity(changes.len());
        for change in changes {
            if matches!(change, SceneChange::ClearNarration {})
                && next.narration.drawn(base.tv.narration.as_ref()).is_none()
            {
                continue;
            }
            next.apply_at(change.clone(), base, now_ms)
                .map_err(SceneChangeError::Invalid)?;
            effective.push(change);
        }
        let changed = next != shown.reply.scene;
        if changed {
            shown.reply.scene = next;
            shown.reply.revision += 1;
            on_applied(&shown.reply, &effective);
        }
        Ok((shown.reply.at(self.now_ms()), changed))
    }

    /// Replaces the fixture shown by the first of `names` when the chosen one is missing from
    /// them (or none is chosen and one exists). That replacement counts as a change: `on_applied`
    /// is called with the lock held and the reply says what is shown afterwards; `None` means
    /// nothing needed replacing.
    pub fn reconcile(
        &self,
        names: &[String],
        on_applied: impl FnOnce(&ControlsReply),
    ) -> Option<ControlsReply> {
        let mut shown = self.lock();
        let present = shown
            .reply
            .controls
            .fixture
            .as_ref()
            .is_some_and(|chosen| names.contains(chosen));
        if present {
            return None;
        }
        let first = names.first().cloned();
        if shown.reply.controls.fixture == first {
            return None;
        }
        shown.reply.controls.fixture = first;
        shown.reply.scene = shown.reply.scene.cleared();
        shown.reply.revision += 1;
        shown.generation += 1;
        on_applied(&shown.reply);
        Some(shown.reply.at(self.now_ms()))
    }

    /// Pulls the camera back to the whole stage when it looks at an element that is among `gone`
    /// (despawned or cleared), as one numbered change. `on_applied` is called with the lock held,
    /// the name of the element the camera had, and the reply; `None` means the camera was not
    /// looking at any of them.
    pub fn release_camera_from(
        &self,
        gone: &[String],
        on_applied: impl FnOnce(&ControlsReply, &str),
    ) -> Option<ControlsReply> {
        let mut shown = self.lock();
        let target = shown
            .reply
            .scene
            .camera_target()
            .filter(|target| gone.iter().any(|name| name == target))?
            .to_owned();
        let now = self.now_ms();
        shown.reply.scene.camera_count += 1;
        let serial = shown.reply.scene.camera_count;
        shown.reply.scene.camera = Edit::Set(Camera {
            target: None,
            zoom_percent: MINIMUM_ZOOM_PERCENT,
            duration_ms: 0,
            serial,
            began_ms: now,
            elapsed_ms: 0,
        });
        shown.reply.revision += 1;
        on_applied(&shown.reply, &target);
        Some(shown.reply.at(now))
    }

    /// Changes the plate timer the toolbar shows (the frame watch's schedule) by `edit`, with
    /// `now_ms` on the playground's clock; a change that alters it counts as a numbered change.
    /// Whether it altered it.
    pub fn change_plate(&self, edit: impl FnOnce(&mut PlateTimer, u64)) -> bool {
        let now_ms = self.now_ms();
        let mut shown = self.lock();
        let mut next = shown.reply.controls.plate.clone();
        edit(&mut next, now_ms);
        if next == shown.reply.controls.plate {
            return false;
        }
        shown.reply.controls.plate = next;
        shown.reply.revision += 1;
        true
    }

    /// Runtime override for the scheduled scene-update interval, in milliseconds (`Some(0)` pauses
    /// scheduled updates; `None` uses the scenario/settings default).
    pub fn plate_every_override_ms(&self) -> Option<u64> {
        self.lock().plate_every_override_ms
    }

    /// Sets or clears the runtime override for the scheduled scene-update interval and updates
    /// `controls.plate.every_ms` immediately when a value is given. Returns whether it changed.
    pub fn set_plate_every_override_ms(&self, every_ms: Option<u64>) -> bool {
        let mut shown = self.lock();
        if shown.plate_every_override_ms == every_ms {
            return false;
        }
        shown.plate_every_override_ms = every_ms;
        if let Some(ms) = every_ms {
            shown.reply.controls.plate.every_ms = ms;
            shown.reply.revision += 1;
        }
        true
    }

    /// The name of the element the camera looks at, if it looks at one. A cheap look, so a
    /// despawn can skip collecting names when there is nothing to release.
    pub fn camera_target(&self) -> Option<String> {
        self.lock().reply.scene.camera_target().map(str::to_owned)
    }

    /// Makes several changes as one: if any is refused none is applied, and the whole is one
    /// numbered change. `names` are the fixture files as read at `generation` (from `generation`
    /// before the read); a choice of fixture is refused when the files changed since, or when the
    /// name is not among them. An empty batch and one with more than `MAXIMUM_BATCH_CHANGES`
    /// changes are refused. A batch that alters nothing does not count and `on_applied` is not
    /// called; otherwise it is called with the lock held, so its audit line is in revision order.
    pub fn change_all(
        &self,
        changes: Vec<ControlsChange>,
        names: &[String],
        generation: u64,
        on_applied: impl FnOnce(&ControlsReply),
    ) -> Result<ControlsReply, ControlsChangeError> {
        if changes.is_empty() {
            return Err(ControlsChangeError::EmptyBatch);
        }
        if changes.len() > MAXIMUM_BATCH_CHANGES {
            return Err(ControlsChangeError::TooManyChanges {
                given: changes.len(),
            });
        }
        let mut shown = self.lock();
        let chooses_fixture = changes
            .iter()
            .any(|change| matches!(change, ControlsChange::Fixture(_)));
        if chooses_fixture && shown.generation != generation {
            return Err(ControlsChangeError::FixtureChanged);
        }
        for change in &changes {
            if let ControlsChange::Fixture(name) = change
                && !names.contains(name)
            {
                return Err(ControlsChangeError::NoSuchFixture {
                    name: name.clone(),
                    available: names.to_vec(),
                });
            }
        }
        let mut next = shown.reply.controls.clone();
        for change in changes {
            next.apply(change).map_err(ControlsChangeError::Invalid)?;
        }
        if next != shown.reply.controls {
            // Another scenario starts from its own file, without the last one's live changes.
            if next.fixture != shown.reply.controls.fixture {
                shown.reply.scene = shown.reply.scene.cleared();
                shown.generation += 1;
            }
            shown.reply.controls = next;
            shown.reply.revision += 1;
            on_applied(&shown.reply);
        }
        Ok(shown.reply.at(self.now_ms()))
    }
}

#[cfg(test)]
mod tests {
    use df_playground::fixture::Fixture;
    use df_playground::overlay::{Edit, NarrationBox, NarrationPlacement};
    use df_playground::scene::SceneChange;

    use super::PlaygroundState;
    use crate::playground::files::PlaygroundFiles;

    fn test_state() -> (tempfile::TempDir, PlaygroundState) {
        let directory = tempfile::TempDir::new().expect("tempdir");
        let files = PlaygroundFiles::new(directory.path().to_path_buf(), directory.path().into());
        let state = PlaygroundState::new(files, "boot-test".to_owned());
        (directory, state)
    }

    fn base_fixture(with_narration: bool) -> Fixture {
        let mut fixture = Fixture::parse(include_str!(
            "../../../../assets/playground/fixtures/scene_ember_roads.json"
        ))
        .expect("fixture parses");
        fixture.tv.narration = with_narration.then(|| NarrationBox {
            speaker: Some("Storyteller".to_owned()),
            text: "Opening text.".to_owned(),
            continue_label: None,
            badge: None,
            voice: true,
            progress: None,
            placement: NarrationPlacement::default(),
        });
        fixture
    }

    fn narration_set(text: &str) -> SceneChange {
        SceneChange::Narration {
            text: Some(text.to_owned()),
            speaker: Edit::Keep,
            badge: Edit::Keep,
            continue_label: Edit::Keep,
            voice: None,
            placement: None,
            progress: Edit::Keep,
        }
    }

    #[test]
    fn clear_narration_is_a_no_op_when_no_narration_is_active() {
        let (_dir, state) = test_state();
        let base = base_fixture(false);
        let generation = state.generation();
        let mut callback_called = false;

        let (reply, changed) = state
            .change_scenes_tracking(
                vec![SceneChange::ClearNarration {}],
                &base,
                generation,
                |_, _| callback_called = true,
            )
            .expect("clear succeeds as no-op");

        assert!(!changed);
        assert!(!callback_called);
        assert_eq!(reply.revision, 0);
        assert_eq!(reply.scene.narration, Edit::Keep);
    }

    #[test]
    fn clear_narration_clears_active_narration_once_and_elides_repeats() {
        let (_dir, state) = test_state();
        let base = base_fixture(false);
        let generation = state.generation();

        state
            .change_scene(
                narration_set("The door creaks open."),
                &base,
                generation,
                |_| {},
            )
            .expect("sets narration");
        assert_eq!(state.revision(), 1);

        let mut logged_first = Vec::new();
        let (first, changed_first) = state
            .change_scenes_tracking(
                vec![SceneChange::ClearNarration {}],
                &base,
                generation,
                |_, applied| logged_first = applied.to_vec(),
            )
            .expect("clears active narration");
        assert!(changed_first);
        assert_eq!(first.revision, 2);
        assert_eq!(first.scene.narration, Edit::Clear);
        assert_eq!(logged_first, vec![SceneChange::ClearNarration {}]);

        let mut second_called = false;
        let (second, changed_second) = state
            .change_scenes_tracking(
                vec![SceneChange::ClearNarration {}],
                &base,
                generation,
                |_, _| second_called = true,
            )
            .expect("second clear is no-op");
        assert!(!changed_second);
        assert!(!second_called);
        assert_eq!(second.revision, 2);
    }

    #[test]
    fn batch_with_redundant_clear_narration_elides_clear_from_applied_changes() {
        let (_dir, state) = test_state();
        let base = base_fixture(false);
        let generation = state.generation();
        let mut applied_changes = Vec::new();

        let (reply, changed) = state
            .change_scenes_tracking(
                vec![
                    SceneChange::ClearNarration {},
                    SceneChange::Brand { on: false },
                ],
                &base,
                generation,
                |_, applied| applied_changes = applied.to_vec(),
            )
            .expect("batch applies brand change");

        assert!(changed);
        assert_eq!(reply.revision, 1);
        assert_eq!(applied_changes, vec![SceneChange::Brand { on: false }]);
    }

    #[test]
    fn clear_narration_clears_fixture_narration_once_and_elides_second_clear() {
        let (_dir, state) = test_state();
        let base = base_fixture(true);
        let generation = state.generation();

        let (first, changed_first) = state
            .change_scenes_tracking(
                vec![SceneChange::ClearNarration {}],
                &base,
                generation,
                |_, _| {},
            )
            .expect("clears fixture narration");
        assert!(changed_first);
        assert_eq!(first.revision, 1);
        assert_eq!(first.scene.narration, Edit::Clear);

        let (second, changed_second) = state
            .change_scenes_tracking(
                vec![SceneChange::ClearNarration {}],
                &base,
                generation,
                |_, _| panic!("second clear must be elided"),
            )
            .expect("second clear is no-op");
        assert!(!changed_second);
        assert_eq!(second.revision, 1);
    }
}
