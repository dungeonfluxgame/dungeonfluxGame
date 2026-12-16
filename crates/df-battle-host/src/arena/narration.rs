//! Live battle narration hold tracking, prompt dispatching, and background voicing worker.

use std::sync::{Arc, Mutex};
use std::time::Instant;

use df_battle_script::BattleSnapshot;
use df_battlefield::wire::NarrationView;

use crate::dice::DicePoll;
use crate::mcp::LogSink;
use crate::narration::{self, Ask, NarratedLine, Narration, NarrationState};
use crate::replay::Timeline;

use super::{Arena, record};

impl Arena {
    /// Whether the paced ticks wait for the DM's line now (being written and voiced, or
    /// playing); logs when the wait ends.
    pub(super) fn holds_narration(&self) -> bool {
        let now = Instant::now();
        let poll = self.narration_now().poll(now);
        if poll == DicePoll::Resumed {
            record(format!(
                "BATTLE narration hold resumed level={}",
                self.level
            ));
        }
        // The page shows a line once the dice before it land, so its caption may end as late as
        // the dice hold plus its time left: the ticks wait for that too.
        let line = self.narration();
        let dice_until = self
            .dice_hold
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .until();
        let mut caption = self
            .caption_hold
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(line) = line {
            let left_ms = u64::from(line.caption_ms).saturating_sub(line.age_ms);
            if caption.note(line.number, left_ms, dice_until, now) {
                let after_dice_ms =
                    dice_until.map_or(0, |until| until.saturating_duration_since(now).as_millis());
                record(format!(
                    concat!(
                        "BATTLE narration caption hold level={} line={} ",
                        "after_dice_ms={} caption_ms={}"
                    ),
                    self.level, line.number, after_dice_ms, left_ms
                ));
            }
        }
        let caption_poll = caption.poll(now);
        if caption_poll == DicePoll::Resumed {
            record(format!(
                "BATTLE narration caption hold resumed level={}",
                self.level
            ));
        }
        poll == DicePoll::Held || caption_poll == DicePoll::Held
    }

    pub(super) fn narration_now(&self) -> std::sync::MutexGuard<'_, NarrationState> {
        self.narration
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// The DM's line playing now, for the page.
    pub fn narration(&self) -> Option<NarrationView> {
        self.narration_now().view(Instant::now())
    }

    /// Asks for the DM's line about the events the tick just played, when they hold a key moment
    /// and the battle plays live: the ticks wait while it is written and voiced in its own task,
    /// at most the narration's deadline, then for the line itself (`crate::narration`).
    pub(super) fn narrate_with(&self, snapshot: &BattleSnapshot, live: bool) {
        if !live || !self.toggles.is_enabled("narration_enabled") {
            return;
        }
        let Some(narrator) = narration::installed() else {
            return;
        };
        let asked = self.narration_now().ask(
            snapshot,
            narrator.most_lines(),
            narrator.deadline(),
            Instant::now(),
        );
        let (number, ask) = match asked {
            None => return,
            Some(Err(moment)) => {
                let mut fields = serde_json::Map::new();
                fields.insert("level".to_owned(), serde_json::json!(self.level));
                fields.insert("moment".to_owned(), serde_json::json!(moment.key()));
                fields.insert("cause".to_owned(), serde_json::json!("limit"));
                fields.insert(
                    "most_lines".to_owned(),
                    serde_json::json!(narrator.most_lines()),
                );
                self.log_sink.record_event(
                    "narration",
                    "warn",
                    "narration_skipped",
                    format!("narration skipped on {} (limit)", self.level),
                    fields,
                );
                return;
            }
            Some(Ok(asked)) => asked,
        };
        let mut fields = serde_json::Map::new();
        fields.insert("level".to_owned(), serde_json::json!(self.level));
        fields.insert("line".to_owned(), serde_json::json!(number));
        fields.insert("moment".to_owned(), serde_json::json!(ask.moment.key()));
        fields.insert("text_id".to_owned(), serde_json::json!(ask.text_id()));
        fields.insert("seq".to_owned(), serde_json::json!(ask.seq));
        self.log_sink.record_event(
            "narration",
            "info",
            "narration_asked",
            format!("narration asked line={number} moment={}", ask.moment.key()),
            fields,
        );
        tokio::spawn(voice_line(
            narrator,
            ask,
            number,
            self.level.clone(),
            Arc::clone(&self.narration),
            Arc::clone(&self.timeline),
            Arc::clone(&self.state_version),
            Arc::clone(&self.log_sink),
        ));
    }
}

/// Writes and voices line `number` about `ask`, then plays it (`NarrationState::voiced`) and
/// records it in the replay at the step it narrates, or skips it with a log line.
#[expect(
    clippy::too_many_arguments,
    reason = "spawned narration worker taking shared arena handles"
)]
async fn voice_line(
    narrator: Arc<Narration>,
    ask: Ask,
    number: u64,
    level: String,
    state: Arc<Mutex<NarrationState>>,
    timeline: Arc<Mutex<Timeline>>,
    state_version: Arc<tokio::sync::watch::Sender<u64>>,
    log_sink: Arc<LogSink>,
) {
    let text_id = ask.text_id();
    let voiced = match narrator.voice_line_for_level(&level, &ask).await {
        Ok(voiced) => voiced,
        Err(skip) => {
            let mut fields = serde_json::Map::new();
            fields.insert("level".to_owned(), serde_json::json!(level));
            fields.insert("line".to_owned(), serde_json::json!(number));
            fields.insert("moment".to_owned(), serde_json::json!(ask.moment.key()));
            fields.insert("text_id".to_owned(), serde_json::json!(text_id));
            fields.insert("cause".to_owned(), serde_json::json!(skip.key()));
            fields.insert("why".to_owned(), serde_json::json!(skip.to_string()));
            log_sink.record(
                "narration",
                "warn",
                "narration_skipped",
                format!("narration skipped line={number} cause={}", skip.key()),
                fields,
            );
            state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .skipped(number);
            return;
        }
    };
    let line = NarratedLine {
        number,
        moment: ask.moment,
        seq: ask.seq,
        text: voiced.text.clone(),
        voice: narrator.voice_name().to_owned(),
        clip: voiced.clip.clone(),
        duration_ms: voiced.duration_ms,
    };
    let playing = state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .voiced(line.clone(), Instant::now());
    if !playing {
        let mut fields = serde_json::Map::new();
        fields.insert("level".to_owned(), serde_json::json!(level));
        fields.insert("line".to_owned(), serde_json::json!(number));
        fields.insert("moment".to_owned(), serde_json::json!(ask.moment.key()));
        fields.insert("text_id".to_owned(), serde_json::json!(text_id));
        fields.insert("cause".to_owned(), serde_json::json!("stale"));
        log_sink.record(
            "narration",
            "warn",
            "narration_skipped",
            format!("narration skipped line={number} cause=stale"),
            fields,
        );
        return;
    }
    state_version.send_modify(|version| {
        *version = version.wrapping_add(1);
    });
    let recorded = tokio::task::spawn_blocking(move || {
        timeline
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .record_narration(line)
    })
    .await
    .unwrap_or(false);
    let mut fields = serde_json::Map::new();
    fields.insert("level".to_owned(), serde_json::json!(level));
    fields.insert("line".to_owned(), serde_json::json!(number));
    fields.insert("moment".to_owned(), serde_json::json!(ask.moment.key()));
    fields.insert("text_id".to_owned(), serde_json::json!(text_id));
    fields.insert("text_ms".to_owned(), serde_json::json!(voiced.text_ms));
    fields.insert("voice_ms".to_owned(), serde_json::json!(voiced.voice_ms));
    fields.insert(
        "duration_ms".to_owned(),
        serde_json::json!(voiced.duration_ms),
    );
    fields.insert(
        "characters".to_owned(),
        serde_json::json!(voiced.characters),
    );
    fields.insert("voice".to_owned(), serde_json::json!(narrator.voice_name()));
    fields.insert("clip".to_owned(), serde_json::json!(voiced.clip));
    fields.insert("recorded".to_owned(), serde_json::json!(recorded));
    log_sink.record("narration", "info", "narration_cue", voiced.text, fields);
}
