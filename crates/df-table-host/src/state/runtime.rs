//! Canvas lock, clock tick/motion notifications, turn tracking, audit logging, and host status.

use std::collections::BTreeMap;
#[cfg(feature = "dev-surfaces")]
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::{Arc, MutexGuard, PoisonError};
use std::time::Duration;
#[cfg(feature = "dev-surfaces")]
use std::time::Instant;

use tokio::sync::watch;

use df_table::canvas::Canvas;
use df_table::element::ElementId;
use df_table::event::{EffectKind, RejectionCause, TableEvent};
use df_table::ports::EventSink;
use df_types::saturating_millis;

use super::app::AppState;
use crate::event_log::EventLog;
use crate::limits::TICK_INTERVAL;
#[cfg(feature = "dev-surfaces")]
use crate::limits::TURN_SETTLE;
use crate::observe::HostEventSink;
use crate::playground::PlaygroundState;
use crate::server::request::{ClockStatus, HostStatus, LogStatus};
use crate::sink::LineEcho;

impl AppState {
    /// Records a structured runtime log event into the bounded ring buffer and emits it to
    /// `df_observe::record_audit_line` for telemetry/audit delivery without duplicating it in the
    /// ring buffer.
    pub fn emit_structured_log(
        &self,
        level: &str,
        subsystem: &'static str,
        message: &str,
        fields: BTreeMap<String, String>,
    ) {
        let mut line = format!("{subsystem} {message}");
        for (key, value) in &fields {
            line.push(' ');
            line.push_str(key);
            line.push('=');
            line.push_str(value);
        }
        self.runtime_logs.record(level, subsystem, message, fields);
        crate::event_log::with_runtime_log_mirror_suppressed(|| {
            df_observe::record_audit_line(subsystem, line);
        });
    }

    /// Says that something a reader could see has changed. A reader waiting on `changes` wakes.
    pub(crate) fn announce_change(&self) {
        self.changes.send_modify(|count| {
            *count += 1;
            // Stored under the channel's lock, so it never goes back past a later change.
            self.last_content_change.store(*count, Ordering::Release);
        });
    }

    /// Says that the clock moved something: readers wake as for any change, but no frame line is
    /// written for it (a travel steps every tick).
    fn announce_motion(&self) {
        self.changes.send_modify(|count| *count += 1);
    }

    #[cfg(test)]
    pub(crate) fn announce_motion_for_test(&self) {
        self.announce_motion();
    }

    /// The count of changes so far.
    pub(crate) fn change_count(&self) -> u64 {
        *self.changes.borrow()
    }

    /// The change count of the newest non-motion change (`announce_change`), read lock-free.
    /// Untouched by clock motion ticks (`announce_motion`).
    pub(crate) fn last_content_change(&self) -> u64 {
        self.last_content_change.load(Ordering::Acquire)
    }

    /// A receiver that sees every later announcement.
    pub(crate) fn watch_changes(&self) -> watch::Receiver<u64> {
        self.changes.subscribe()
    }

    #[cfg(feature = "dev-surfaces")]
    /// Wakes the clock. Call it after an effect that may have started a travel; a signal with
    /// nothing waiting is kept, so one made before the clock parks is not lost.
    pub(crate) fn wake_clock(&self) {
        self.motion.notify_one();
    }

    /// Waits until the clock is woken.
    pub(crate) async fn clock_woken(&self) {
        self.motion.notified().await;
    }

    #[cfg(feature = "dev-surfaces")]
    /// Says that the turn of `element` just changed, so the page is gliding it for `TURN_SETTLE`.
    /// Elements whose glide is over are forgotten, so this holds only the ones turned lately.
    pub(crate) fn note_turn(&self, element: ElementId) {
        let now = Instant::now();
        let mut turns = self.turns.lock().unwrap_or_else(PoisonError::into_inner);
        turns.retain(|_, turned| now.saturating_duration_since(*turned) < TURN_SETTLE);
        turns.insert(element, now);
    }

    #[cfg(feature = "dev-surfaces")]
    /// How much longer the page is gliding the turn of `element`, or `None` when it is not.
    pub(crate) fn turn_settling(&self, element: &ElementId) -> Option<Duration> {
        let turns = self.turns.lock().unwrap_or_else(PoisonError::into_inner);
        let turned = turns.get(element)?;
        TURN_SETTLE.checked_sub(Instant::now().saturating_duration_since(*turned))
    }

    #[cfg(feature = "dev-surfaces")]
    /// Forgets the turns of `elements` that no longer exist.
    pub(crate) fn forget_turns(&self, elements: &[String]) {
        self.turns
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|element, _| !elements.iter().any(|gone| gone == element.as_str()));
    }

    /// Whether any element is travelling.
    pub(crate) fn is_moving(&self) -> bool {
        self.canvas().is_moving()
    }

    /// How many ticks have taken the canvas lock.
    pub fn tick_count(&self) -> u64 {
        self.ticks.load(Ordering::Relaxed)
    }

    /// How many elements are travelling. It copies the elements under the canvas lock, so it is
    /// for the clock's wake-up line and the status, not for every tick.
    pub(crate) fn moving_count(&self) -> usize {
        self.canvas()
            .elements()
            .filter(|element| element.motion.is_some())
            .count()
    }

    /// `true` the first time a frame of change count `count` that holds the newest change that was
    /// not the clock's is served, so the caller writes its `FRAME served` line once per such
    /// change. Frames that differ only by the clock's steps of a travel are not logged.
    pub(crate) fn first_to_serve_frame(&self, count: u64) -> bool {
        let change = self.last_content_change.load(Ordering::Relaxed);
        if count < change {
            return false;
        }
        let marker = change.saturating_add(1);
        self.frame_logged.fetch_max(marker, Ordering::Relaxed) < marker
    }

    /// Advances every travelling element by `seconds` of the host's clock. Idle, it takes the lock
    /// and returns. A tick that moved something is announced, and an arrival is echoed.
    pub fn tick(&self, seconds: f32) {
        self.ticks.fetch_add(1, Ordering::Relaxed);
        let report = {
            let mut canvas = self.canvas();
            if !canvas.is_moving() {
                return;
            }
            canvas.tick(seconds, &*self.sink)
        };
        if report.moved > 0 || !report.arrived.is_empty() {
            self.announce_motion();
        }
        if !report.arrived.is_empty() {
            self.echo_new_lines();
        }
    }

    pub(crate) fn canvas(&self) -> MutexGuard<'_, Canvas> {
        self.canvas.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The host's sink as a shared handle, for the engine to record through (its fatal lines
    /// then reach the shared diagnostic path the host composed).
    pub(crate) fn shared_sink(&self) -> Arc<HostEventSink> {
        Arc::clone(&self.sink)
    }

    pub(crate) fn sink(&self) -> &HostEventSink {
        &self.sink
    }

    pub(crate) fn log(&self) -> &Arc<EventLog> {
        self.sink.log()
    }

    #[cfg(feature = "dev-surfaces")]
    pub(crate) fn kind_directory(&self) -> &Path {
        &self.kind_directory
    }

    pub(crate) fn playground(&self) -> &PlaygroundState {
        &self.playground
    }

    /// Records a rejection that happened before a request became an effect.
    pub(crate) fn record_rejection(
        &self,
        effect: Option<EffectKind>,
        element: Option<ElementId>,
        cause: RejectionCause,
    ) {
        self.sink.record(&TableEvent::EffectRejected {
            effect,
            element,
            cause,
        });
    }

    /// Records one audit line that is not a table event, such as a playground change. Inside a
    /// request this is all a route does: the `guard_requests` middleware echoes the request's lines
    /// once it has been answered. It takes no lock but the log's, so it may run under the canvas
    /// lock.
    pub(crate) fn record_line(&self, text: String) {
        let line = match self.session_tag() {
            Some(tag) => format!("session={tag} {text}"),
            None => text,
        };
        self.log().push(line);
    }

    /// Records one audit line and queues it for the terminal at once, for work that goes on after
    /// its request was answered (a background job), which no middleware echoes. Call it with no
    /// lock held.
    pub(crate) fn record_line_and_echo(&self, text: String) {
        self.record_line(text);
        self.echo_new_lines();
    }

    /// Waits up to `patience` for the terminal echo to print what is queued, and stops it taking
    /// more. `true` when it did (or there is no echo).
    pub fn finish_echo(&self, patience: Duration) -> bool {
        self.echo.as_ref().is_none_or(|echo| echo.finish(patience))
    }

    /// The log and its echo, as `host status` shows them.
    pub(crate) fn log_status(&self) -> LogStatus {
        let counts = self.log().counts();
        LogStatus {
            latest: counts.latest,
            kept: counts.kept,
            bytes: counts.bytes,
            forgotten: counts.forgotten,
            echo_pending: self.echo.as_ref().map_or(0, LineEcho::pending_bytes),
            echo_dropped: self.echo.as_ref().map_or(0, LineEcho::dropped_lines),
            echo_writer_gone: self.echo.as_ref().is_some_and(LineEcho::writer_gone),
            undelivered_audit_lines: df_observe::undelivered_audit_lines(),
        }
    }

    /// What `GET /dev/host/status` answers.
    pub(crate) fn host_status(&self) -> HostStatus {
        HostStatus {
            log: self.log_status(),
            sink: self.sink.health(),
            clock: ClockStatus {
                ticks: self.tick_count(),
                moving: self.moving_count(),
                tick_ms: saturating_millis(TICK_INTERVAL),
            },
            engine_sink: None,
            player_links: self.player_links().to_vec(),
        }
    }

    /// Prints new audit lines. Call it with no lock held.
    pub(crate) fn echo_new_lines(&self) {
        if let Some(echo) = &self.echo {
            echo.echo_new(self.log());
        }
    }
}
