//! Live multi-wave combat gauntlet controller for `df-battle-host`.
//!
//! Connects a running CounterSplat 3D battlefield [`Arena`](crate::arena::Arena) directly to
//! Narrative Engine v2 (`df-narrative` + `df-table-host::battle_bridge`): starts *The Crucible
//! of the Ashen Crown* Wave 1 on any CounterSplat level, ingests live `FeedEvent`s into
//! [`CombatEventDigest`] and `Story::steering`, and advances through all 5 escalating waves.

use std::collections::BTreeMap;

use serde::Serialize;
use serde_json::Value;

use df_battle_script::BattleSnapshot;
use df_narrative::{
    CombatEventDigest, CombatMomentKind, CombatNarrativeBeat, GauntletSummary, GauntletWave,
};
use df_table_host::battle_bridge::{Story, ashen_crown_gauntlet, translate_feed_event};

/// Maximum narrative beats retained in memory per [`GauntletSession`].
pub const MAX_GAUNTLET_BEATS: usize = 256;

/// Why a gauntlet wave advance could not begin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdvanceBeginError {
    /// Another wave advance is already in flight for this level.
    AlreadyAdvancing,
    /// The gauntlet is already on its final wave.
    NoNextWave,
}

/// Public JSON view of a running gauntlet on a CounterSplat level (`GET /battle/gauntlet/{level}`).
#[derive(Debug, Clone, Serialize)]
pub struct GauntletView {
    pub title: String,
    pub hook: String,
    pub wave_number: usize,
    pub total_waves: usize,
    pub wave_title: String,
    pub preset_id: String,
    pub boss_name: String,
    pub boss_taunt: String,
    pub tension: u8,
    pub surprises_sprung: Vec<String>,
    pub summary: GauntletSummary,
    pub recent_beats: Vec<CombatNarrativeBeat>,
    pub wave_winner: Option<String>,
    pub can_advance: bool,
    pub finished: bool,
}

/// Mutable state of one live multi-wave gauntlet running on a level.
pub struct GauntletSession {
    pub story: Story,
    pub waves: Vec<GauntletWave>,
    pub current_wave: usize,
    digest: CombatEventDigest,
    last_seq: u64,
    last_round: u32,
    wave_recorded: bool,
    advancing: bool,
    pub summary: GauntletSummary,
    pub beats: Vec<CombatNarrativeBeat>,
}

impl GauntletSession {
    /// Starts a fresh 5-wave *Crucible of the Ashen Crown* session at Wave 1.
    pub fn start_ashen_crown() -> Self {
        let (mut story, waves) = ashen_crown_gauntlet();
        let mut beats = Vec::new();
        if let Some(wave) = waves.first() {
            prepare_wave_narrative(&mut story, wave, &mut beats);
        }
        Self {
            story,
            waves,
            current_wave: 0,
            digest: CombatEventDigest::new(0),
            last_seq: 0,
            last_round: 1,
            wave_recorded: false,
            advancing: false,
            summary: GauntletSummary::default(),
            beats,
        }
    }

    /// The current wave definition.
    pub fn wave(&self) -> &GauntletWave {
        &self.waves[self.current_wave]
    }

    /// Syncs new feed events from `snapshot` into Narrative Engine v2's `CombatEventDigest` and
    /// `Story::steering`, returning the current [`GauntletView`].
    pub fn observe(&mut self, snapshot: &BattleSnapshot) -> GauntletView {
        let round = snapshot
            .turn
            .as_ref()
            .and_then(|t| t.get("round"))
            .and_then(Value::as_u64)
            .unwrap_or(1) as u32;
        self.last_round = self.last_round.max(round);

        let wave = self.waves[self.current_wave].clone();
        for raw in &snapshot.feed {
            if raw.seq <= self.last_seq {
                continue;
            }
            self.last_seq = raw.seq;
            let typed = translate_feed_event(raw, round);
            let emitted = self.digest.ingest(
                &typed,
                &wave,
                &self.story.surprises,
                &mut self.story.steering,
            );
            self.beats.extend(emitted);
            trim_beats(&mut self.beats);
        }

        let wave_winner = snapshot
            .state
            .as_ref()
            .filter(|s| s.get("phase").and_then(Value::as_str) == Some("ended"))
            .and_then(|s| s.get("winner"))
            .and_then(Value::as_str)
            .map(str::to_owned);

        if let Some(winner) = &wave_winner
            && !self.wave_recorded
        {
            self.wave_recorded = true;
            let cleared = winner == "heroes";
            let wave_beats: Vec<CombatNarrativeBeat> = self
                .beats
                .iter()
                .filter(|b| b.wave_index == self.current_wave)
                .cloned()
                .collect();
            self.summary
                .record_wave(self.last_round, cleared, &wave_beats, &self.story.steering);
            if cleared && self.current_wave + 1 >= self.waves.len() {
                self.summary.survived_all = true;
            }
        }

        let can_advance =
            wave_winner.as_deref() == Some("heroes") && self.current_wave + 1 < self.waves.len();
        let finished = wave_winner.is_some() && !can_advance;
        let recent_start = self.beats.len().saturating_sub(16);

        GauntletView {
            title: self.story.title.clone(),
            hook: self.story.hook.clone(),
            wave_number: self.current_wave + 1,
            total_waves: self.waves.len(),
            wave_title: wave.title,
            preset_id: wave.preset_id,
            boss_name: wave.boss_name,
            boss_taunt: wave.boss_taunt,
            tension: self.story.steering.tension,
            surprises_sprung: self.story.steering.sprung_surprises.clone(),
            summary: self.summary.clone(),
            recent_beats: self.beats[recent_start..].to_vec(),
            wave_winner,
            can_advance,
            finished,
        }
    }

    /// The next wave's preset id, without advancing yet.
    pub fn next_preset(&self) -> Option<String> {
        self.waves
            .get(self.current_wave + 1)
            .map(|wave| wave.preset_id.clone())
    }

    /// Atomically reserves a wave transition so concurrent requests cannot skip a wave.
    pub fn begin_advance(&mut self) -> Result<(usize, String), AdvanceBeginError> {
        if self.advancing {
            return Err(AdvanceBeginError::AlreadyAdvancing);
        }
        let Some(preset) = self.next_preset() else {
            return Err(AdvanceBeginError::NoNextWave);
        };
        self.advancing = true;
        Ok((self.current_wave, preset))
    }

    /// Commits a reserved wave transition if the session is still on `expected_wave`, clearing
    /// the in-flight guard and returning the new 1-based wave number.
    pub fn complete_advance(&mut self, expected_wave: usize) -> Option<usize> {
        self.advancing = false;
        if self.current_wave != expected_wave {
            return None;
        }
        self.advance()?;
        Some(self.current_wave + 1)
    }

    /// Releases an in-flight wave transition after an error or cancellation.
    pub fn cancel_advance(&mut self) {
        self.advancing = false;
    }

    /// Advances to the next wave if one remains, returning the next preset id.
    pub fn advance(&mut self) -> Option<String> {
        if self.current_wave + 1 >= self.waves.len() {
            return None;
        }
        self.current_wave += 1;
        self.digest = CombatEventDigest::new(self.current_wave);
        self.last_seq = 0;
        self.last_round = 1;
        self.wave_recorded = false;
        let wave = self.waves[self.current_wave].clone();
        prepare_wave_narrative(&mut self.story, &wave, &mut self.beats);
        Some(wave.preset_id)
    }
}

fn trim_beats(beats: &mut Vec<CombatNarrativeBeat>) {
    if beats.len() > MAX_GAUNTLET_BEATS {
        let drop_count = beats.len() - MAX_GAUNTLET_BEATS;
        beats.drain(..drop_count);
    }
}

/// Active gauntlets keyed by CounterSplat level id.
#[derive(Default)]
pub struct GauntletBook {
    sessions: BTreeMap<String, GauntletSession>,
}

impl GauntletBook {
    pub fn start(&mut self, level: &str) -> String {
        let session = GauntletSession::start_ashen_crown();
        let preset = session.wave().preset_id.clone();
        self.sessions.insert(level.to_owned(), session);
        preset
    }

    pub fn insert(&mut self, level: &str, session: GauntletSession) {
        self.sessions.insert(level.to_owned(), session);
    }

    pub fn contains(&self, level: &str) -> bool {
        self.sessions.contains_key(level)
    }

    pub fn get(&self, level: &str) -> Option<&GauntletSession> {
        self.sessions.get(level)
    }

    pub fn get_mut(&mut self, level: &str) -> Option<&mut GauntletSession> {
        self.sessions.get_mut(level)
    }
}

fn prepare_wave_narrative(
    story: &mut Story,
    wave: &GauntletWave,
    beats: &mut Vec<CombatNarrativeBeat>,
) {
    let foreshadow_ids: Vec<String> =
        df_narrative::foreshadow_surprises_at(&story.surprises, &story.steering, &wave.scene_id)
            .into_iter()
            .map(|s| s.id.clone())
            .collect();
    for id in foreshadow_ids {
        story.steering.mark_surprise_foreshadowed(&id);
    }
    story.steering.mark_encounter_triggered(&wave.preset_id);
    story.steering.bump_tension(10);
    beats.push(CombatNarrativeBeat {
        wave_index: wave.wave_index,
        round: 1,
        kind: CombatMomentKind::WaveOpening,
        actor: Some(wave.boss_name.clone()),
        target: None,
        combo_name: None,
        headline: format!("{} — {}", wave.title, wave.opening_beat),
        tactical_note: format!("{}: \"{}\"", wave.boss_name, wave.boss_taunt),
        tension_delta: 10,
    });
    trim_beats(beats);
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use df_battle_script::{BattleSnapshot, FeedEvent, GridSnapshot, ReloadStatus};
    use serde_json::json;

    use super::*;
    use crate::narration::{FeedWatch, Moment};

    fn dummy_snapshot(round: u32, feed: Vec<FeedEvent>, winner: Option<&str>) -> BattleSnapshot {
        BattleSnapshot {
            grid: GridSnapshot {
                cols: 18,
                rows: 16,
                blocked: Vec::new(),
            },
            combatants: Vec::new(),
            turn: Some(json!({ "round": round })),
            state: Some(match winner {
                Some(w) => json!({ "phase": "ended", "winner": w, "reason": "enemies_defeated" }),
                None => json!({ "phase": "running" }),
            }),
            feed,
            reload: ReloadStatus::default(),
            script_error: None,
        }
    }

    #[test]
    fn gauntlet_session_advances_all_five_waves_and_tracks_narration() {
        let mut session = GauntletSession::start_ashen_crown();
        assert_eq!(session.wave().preset_id, "gauntlet_w1_ambush");

        let end_w1 = dummy_snapshot(4, Vec::new(), Some("heroes"));
        let view = session.observe(&end_w1);
        assert_eq!(view.wave_number, 1);
        assert_eq!(view.total_waves, 5);
        assert!(view.can_advance);
        assert!(!view.finished);
        assert_eq!(view.summary.waves_cleared, 1);

        let expected = [
            "gauntlet_w2_vampire",
            "gauntlet_w3_dragons",
            "gauntlet_w4_sanctum",
            "gauntlet_w5_finale",
        ];
        for preset in expected {
            assert_eq!(session.advance().as_deref(), Some(preset));
        }
        assert_eq!(session.advance(), None);
    }

    #[test]
    fn feed_watch_with_gauntlet_wave_emits_twist_and_story_facts() {
        let session = GauntletSession::start_ashen_crown();
        let wave2 = session.waves[1].clone();
        let mut watch = FeedWatch::with_gauntlet_wave(
            wave2,
            session.story.surprises.clone(),
            session.story.steering.clone(),
        );
        let snap_r2 = dummy_snapshot(
            2,
            vec![FeedEvent {
                seq: 1,
                name: "damage".to_owned(),
                payload: json!({
                    "attacker": "ser_veyra",
                    "who": "vampire_1",
                    "total": 18,
                    "hp_after": 120
                }),
            }],
            None,
        );
        let ask = watch
            .note(&snap_r2)
            .expect("round 2 mid-fight twist should trigger narration");
        assert_eq!(ask.moment, Moment::Twist);
        assert!(ask.facts.get("twist").is_some());
        assert_eq!(ask.facts["story"]["boss_name"], json!("Lord Cassian"));
        let _ = BTreeMap::<String, String>::new();
    }

    #[test]
    fn gauntlet_session_prevents_concurrent_wave_skip_and_caps_beats() {
        let mut session = GauntletSession::start_ashen_crown();
        let (expected_wave, preset) = session.begin_advance().expect("first advance begins");
        assert_eq!(expected_wave, 0);
        assert_eq!(preset, "gauntlet_w2_vampire");
        // Concurrent second begin_advance is rejected while the first is in flight.
        assert_eq!(
            session.begin_advance(),
            Err(AdvanceBeginError::AlreadyAdvancing)
        );
        // Cancel restores ability to advance.
        session.cancel_advance();
        let (expected_wave, _) = session.begin_advance().expect("re-begins after cancel");
        // Mismatched expected wave does not advance.
        assert_eq!(session.complete_advance(expected_wave + 1), None);
        assert_eq!(session.current_wave, 0);
        // Matching expected wave advances by exactly one wave.
        let (expected_wave, _) = session.begin_advance().expect("begins");
        assert_eq!(session.complete_advance(expected_wave), Some(2));
        assert_eq!(session.current_wave, 1);

        // Beats list is bounded at MAX_GAUNTLET_BEATS retaining newest entries.
        let template = session.beats[0].clone();
        for idx in 0..(MAX_GAUNTLET_BEATS + 40) {
            let mut beat = template.clone();
            beat.headline = format!("beat-{idx}");
            session.beats.push(beat);
            trim_beats(&mut session.beats);
        }
        assert_eq!(session.beats.len(), MAX_GAUNTLET_BEATS);
        assert_eq!(
            session.beats.last().map(|b| b.headline.as_str()),
            Some(format!("beat-{}", MAX_GAUNTLET_BEATS + 39).as_str())
        );
    }
}
