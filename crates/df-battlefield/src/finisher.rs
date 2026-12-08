//! Finishing-move clips on the TV (planning/battle-finisher.md): the host's list of the clips a
//! level's battle asked for, the page's report of what it played, and [`FinisherQueue`], which
//! decides when the page plays each clip. Cosmetic only: the battle never waits for a clip. A
//! clip plays after the kill moment it follows has had its time on screen, one at a time; a clip
//! not ready in time is not played live but in a short "Finishing moves" recap once the battle's
//! ending moment has had its time, and the host keeps listing it for a replay. The page draws and
//! logs; the host decides which kills get a clip.
use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

/// The finisher routes, beside `wire::path`.
pub mod path {
    /// GET: the finishing-move clips of a level's battle, a [`super::FinisherList`].
    pub const LIST: &str = "/battle/finisher/{level}";
    /// GET: one clip, `video/mp4`, by its id ([`super::FinisherEntry::clip`]).
    pub const CLIP: &str = "/battle/finisher-clip/{clip}";
    /// POST: what the page did with the clips, a [`super::FinisherLogReport`]; the host records
    /// each as a `BATTLE finisher` line.
    pub const LOG: &str = "/battle/finisher-log/{level}";
    /// GET: the finisher's dev view (provider, caps, ledger and recent clips). POST
    /// `?level=<id>[&attacker=<id>][&target=<id>]`: one finisher now, under the same caps.
    pub const DEV: &str = "/dev/battle/finisher";
}

/// The address of `level`'s finisher list.
pub fn list_address(level: &str) -> String {
    format!("/battle/finisher/{level}")
}

/// The address of clip `clip`.
pub fn clip_address(clip: &str) -> String {
    format!("/battle/finisher-clip/{clip}")
}

/// The address the page reports `level`'s played clips to.
pub fn log_address(level: &str) -> String {
    format!("/battle/finisher-log/{level}")
}

/// The kill moment's own time on screen before a clip may start over it, in milliseconds: the
/// hit and the fall play first.
pub const KILL_MOMENT_MS: f64 = 1800.0;
/// A clip not ready this long after the page first saw its finisher is not played live, in
/// milliseconds.
pub const PLAY_WINDOW_MS: f64 = 15_000.0;
/// After the battle ends, its ending moment (the victory or defeat banner and its music) has this
/// long on screen before the recap of late clips starts, in milliseconds.
pub const RECAP_DELAY_MS: f64 = 4000.0;
/// How long the clip's frame fades in and out, in milliseconds (`--finisher-fade` in
/// `static/battle-theme.css` matches it).
pub const FADE_MS: f64 = 600.0;
/// A clip still showing this long after it started is ended (a stalled stream), in milliseconds.
pub const MAXIMUM_SHOW_MS: f64 = 30_000.0;

/// How dramatic a killing blow on a foe is, least first; the host asks for a clip from its
/// configured least drama up.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq, Ord, PartialOrd)]
#[serde(rename_all = "snake_case")]
pub enum Drama {
    KillingBlow,
    Critical,
    /// The foe worth the most experience, when it is worth more than every other foe.
    Boss,
    /// The blow that leaves no foe standing.
    LastFoe,
    /// Asked for from the dev route.
    OnDemand,
}

impl Drama {
    pub const ALL: [Self; 5] = [
        Self::KillingBlow,
        Self::Critical,
        Self::Boss,
        Self::LastFoe,
        Self::OnDemand,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::KillingBlow => "killing_blow",
            Self::Critical => "critical",
            Self::Boss => "boss",
            Self::LastFoe => "last_foe",
            Self::OnDemand => "on_demand",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|drama| drama.key() == key)
    }
}

/// Where a finisher's clip is.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum FinisherState {
    /// Asked for (or waiting for the same clip asked for by another finisher).
    Pending,
    Ready,
    /// No clip: [`FinisherEntry::reason`] says why.
    Skipped,
}

/// Why a finisher has no clip, or why the page did not play it.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum FinisherReason {
    /// The battle already had its most finishers, or its last one is held for the last foe or
    /// a boss.
    BattleCap,
    /// The last hour already had its most finishers.
    HourCap,
    /// The clip's estimated cost would pass the spend cap.
    SpendCap,
    /// The ledger could not be written, so nothing more is spent.
    LedgerUnwritable,
    /// Neither combatant has a picture to show the provider.
    NoReference,
    /// The provider did not answer within the deadline.
    Deadline,
    /// The provider refused or failed the call.
    Provider,
    /// The clip is not an MP4 the page can play.
    InvalidClip,
    /// The clip was not ready within [`PLAY_WINDOW_MS`]: it plays in the recap after the battle
    /// ends instead (page).
    LateRecap,
    /// A viewer skipped it (page).
    Viewer,
    /// The clip stopped playing on its own before its end (page).
    Stalled,
}

impl FinisherReason {
    pub const ALL: [Self; 11] = [
        Self::BattleCap,
        Self::HourCap,
        Self::SpendCap,
        Self::LedgerUnwritable,
        Self::NoReference,
        Self::Deadline,
        Self::Provider,
        Self::InvalidClip,
        Self::LateRecap,
        Self::Viewer,
        Self::Stalled,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::BattleCap => "battle_cap",
            Self::HourCap => "hour_cap",
            Self::SpendCap => "spend_cap",
            Self::LedgerUnwritable => "ledger_unwritable",
            Self::NoReference => "no_reference",
            Self::Deadline => "deadline",
            Self::Provider => "provider",
            Self::InvalidClip => "invalid_clip",
            Self::LateRecap => "late_recap",
            Self::Viewer => "viewer",
            Self::Stalled => "stalled",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|reason| reason.key() == key)
    }
}

/// One finisher: the kill it follows, who struck whom with what, and its clip.
#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct FinisherEntry {
    /// The host's number for it, unique while the host runs.
    pub id: u64,
    /// The feed event of the killing blow; 0 for one asked for on demand.
    pub seq: u64,
    /// The names as the battle shows them.
    pub attacker: String,
    pub target: String,
    /// The weapon, attack or spell, when the feed names it.
    pub move_name: Option<String>,
    pub drama: Drama,
    pub state: FinisherState,
    pub reason: Option<FinisherReason>,
    /// The clip's id once it is ready (the hash of what was asked for, shared by every finisher
    /// asking for the same clip).
    pub clip: Option<String>,
    /// Whether the ready clip carries a sound track (the page plays every clip muted).
    pub audio: bool,
}

/// A level's recent finishers, oldest first; `enabled` is false when the host makes none, and the
/// page then stops asking.
#[derive(Clone, Debug, Default, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct FinisherList {
    pub enabled: bool,
    pub finishers: Vec<FinisherEntry>,
    /// The level's battle, counting restarts from 0.
    pub battle: u64,
    /// Whether that battle has ended (its phase is `ended`).
    pub battle_ended: bool,
}

/// What the page did with a clip.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum FinisherPhase {
    Play,
    End,
    Skipped,
}

impl FinisherPhase {
    pub fn key(self) -> &'static str {
        match self {
            Self::Play => "play",
            Self::End => "end",
            Self::Skipped => "skipped",
        }
    }
}

/// One thing the page did with finisher `id`: `waited_ms` from first seeing it to this, and for
/// an end, how long the clip showed.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct FinisherLogEntry {
    pub id: u64,
    pub phase: FinisherPhase,
    pub reason: Option<FinisherReason>,
    pub waited_ms: f64,
    pub duration_ms: f64,
}

/// The body of a finisher log report.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct FinisherLogReport {
    pub entries: Vec<FinisherLogEntry>,
}

/// What the page does next with one finisher.
#[derive(Clone, Debug, PartialEq)]
pub enum FinisherCue {
    /// Play its clip now, `waited_ms` after the page first saw it; `recap` when it plays in the
    /// recap after the battle ended.
    Play {
        entry: FinisherEntry,
        waited_ms: f64,
        recap: bool,
    },
    /// Do not play it live, for `reason` ([`FinisherReason::LateRecap`]: it waits for the recap).
    Skip {
        id: u64,
        reason: FinisherReason,
        waited_ms: f64,
    },
}

/// When the page plays each finisher's clip: after its kill moment, one at a time, within the
/// play window; a late one after the battle ends, [`RECAP_DELAY_MS`] after the page saw it end.
/// Finishers listed when the page first reads the list are from before it opened and are never
/// played. A restarted battle drops the recap.
#[derive(Debug, Default)]
pub struct FinisherQueue {
    /// When the page first saw each listed finisher, on its clock.
    seen_ms: BTreeMap<u64, f64>,
    /// Finishers played or skipped, or from before the page opened.
    settled: BTreeSet<u64>,
    /// Late finishers waiting for the recap, oldest first.
    recap: Vec<u64>,
    /// The battle the list was last about.
    battle: u64,
    /// When the page first saw the battle ended, on its clock.
    ended_ms: Option<f64>,
    playing: Option<u64>,
    primed: bool,
}

impl FinisherQueue {
    /// The cues `list`, read at `now_ms`, gives. Only finishers still listed are remembered.
    pub fn cues(&mut self, list: &FinisherList, now_ms: f64) -> Vec<FinisherCue> {
        let listed: BTreeSet<u64> = list.finishers.iter().map(|entry| entry.id).collect();
        self.seen_ms.retain(|id, _| listed.contains(id));
        self.settled
            .retain(|id| listed.contains(id) || Some(*id) == self.playing);
        if list.battle != self.battle {
            self.battle = list.battle;
            self.recap.clear();
            self.ended_ms = None;
        }
        self.ended_ms = list.battle_ended.then(|| self.ended_ms.unwrap_or(now_ms));
        if !self.primed {
            self.primed = true;
            self.settled.extend(listed);
            return Vec::new();
        }
        let mut cues = Vec::new();
        for entry in &list.finishers {
            if self.settled.contains(&entry.id) {
                continue;
            }
            if entry.state == FinisherState::Skipped {
                // The host recorded why it has no clip; the page has nothing to add.
                self.settled.insert(entry.id);
                continue;
            }
            let waited_ms = now_ms - *self.seen_ms.entry(entry.id).or_insert(now_ms);
            let late = waited_ms > PLAY_WINDOW_MS;
            let skip = match entry.state {
                FinisherState::Pending | FinisherState::Ready if late => {
                    self.recap.push(entry.id);
                    Some(FinisherReason::LateRecap)
                }
                FinisherState::Ready if self.playing.is_none() && waited_ms >= KILL_MOMENT_MS => {
                    self.playing = Some(entry.id);
                    self.settled.insert(entry.id);
                    cues.push(FinisherCue::Play {
                        entry: entry.clone(),
                        waited_ms,
                        recap: false,
                    });
                    None
                }
                FinisherState::Pending | FinisherState::Ready | FinisherState::Skipped => None,
            };
            if let Some(reason) = skip {
                self.settled.insert(entry.id);
                cues.push(FinisherCue::Skip {
                    id: entry.id,
                    reason,
                    waited_ms,
                });
            }
        }
        if let Some(cue) = self.recap_cue(list, now_ms) {
            cues.push(cue);
        }
        cues
    }

    /// The next recap clip to play, once the battle's ending moment has had its time and nothing
    /// is playing. A late finisher the host gave up on, or no longer lists, leaves the recap.
    fn recap_cue(&mut self, list: &FinisherList, now_ms: f64) -> Option<FinisherCue> {
        let entries: BTreeMap<u64, &FinisherEntry> = list
            .finishers
            .iter()
            .map(|entry| (entry.id, entry))
            .collect();
        self.recap.retain(|id| {
            entries
                .get(id)
                .is_some_and(|entry| entry.state != FinisherState::Skipped)
        });
        let ended_ms = self.ended_ms?;
        if self.playing.is_some() || now_ms - ended_ms < RECAP_DELAY_MS {
            return None;
        }
        let position = self.recap.iter().position(|id| {
            entries
                .get(id)
                .is_some_and(|entry| entry.state == FinisherState::Ready)
        })?;
        let entry = *entries.get(&self.recap.remove(position))?;
        self.playing = Some(entry.id);
        Some(FinisherCue::Play {
            entry: entry.clone(),
            waited_ms: now_ms - self.seen_ms.get(&entry.id).copied().unwrap_or(now_ms),
            recap: true,
        })
    }

    /// The clip playing has ended or was skipped; the next may start.
    pub fn finished(&mut self) {
        self.playing = None;
    }

    pub fn is_playing(&self) -> bool {
        self.playing.is_some()
    }
}
