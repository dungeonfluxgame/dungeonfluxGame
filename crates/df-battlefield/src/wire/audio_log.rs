use serde::{Deserialize, Serialize};

use crate::audio::Bus;

/// A scene's sound mix (`resources.battle.audio.mix` in its manifest): each fader's level in
/// decibels, 0 the files' own level. [`AudioMix::SILENT_DB`] or below is silent. A scene without
/// one plays the [`Default`] mix.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AudioMix {
    pub master: f32,
    pub music: f32,
    pub ambience: f32,
    pub sfx: f32,
    pub voice: f32,
    pub ui: f32,
}

impl AudioMix {
    /// A fader at or below this is silent.
    pub const SILENT_DB: f32 = -60.0;
    /// The loudest a fader goes.
    pub const LOUDEST_DB: f32 = 6.0;

    /// Whether every level is a number from [`Self::SILENT_DB`] to [`Self::LOUDEST_DB`].
    pub fn is_valid(&self) -> bool {
        self.levels()
            .iter()
            .all(|level| (Self::SILENT_DB..=Self::LOUDEST_DB).contains(level))
    }

    /// The levels in fader order: master, music, ambience, effects, voices, cues.
    pub fn levels(&self) -> [f32; 6] {
        [
            self.master,
            self.music,
            self.ambience,
            self.sfx,
            self.voice,
            self.ui,
        ]
    }

    /// The mix of `levels` in fader order (as [`Self::levels`] gives them).
    pub fn from_levels(levels: [f32; 6]) -> Self {
        let [master, music, ambience, sfx, voice, ui] = levels;
        Self {
            master,
            music,
            ambience,
            sfx,
            voice,
            ui,
        }
    }
}

impl Default for AudioMix {
    /// The house mix: effects and voices in front, the music under them and the ambience a quiet
    /// bed far below.
    fn default() -> Self {
        Self {
            master: -3.0,
            music: -8.0,
            ambience: -3.0,
            sfx: -2.0,
            voice: -1.0,
            ui: -6.0,
        }
    }
}

/// The effects the page played since its last report, for the host's `BATTLE vfx` lines.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VfxLogReport {
    pub entries: Vec<VfxLogEntry>,
}

/// One effect's start or end on the page's clock.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VfxLogEntry {
    /// The feed line it shows.
    pub seq: u64,
    /// The recipe drawn (`fire_bolt`, `fallback:fire:area`, ...).
    pub recipe: String,
    /// What was drawn: `projectile`, `beam`, `area`, `impact`, `sprite_flash`, ...
    pub part: String,
    pub phase: VfxPhase,
    /// Milliseconds on the page's clock (wall time, which runs on through a pause), the one clock
    /// every `BATTLE` page line is timed on.
    pub at_ms: f64,
    /// How long the part lasts (`Start`) or lasted (`End`), in milliseconds.
    pub duration_ms: f64,
    /// Whether the attack it shows hit, when an attack roll decided it.
    pub hit: Option<bool>,
    /// For a part timed by the battle's own clock, which stands still while paused (the play
    /// clock, or the stage's that a hit-stop also slows): when it happened on that clock.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub play_ms: Option<f64>,
}

impl VfxLogEntry {
    /// The moment it happened on the clock that timed it: `play_ms` when the battle's clock did,
    /// else `at_ms`.
    pub fn timed_ms(&self) -> f64 {
        self.play_ms.unwrap_or(self.at_ms)
    }

    /// Puts `entries`, timed on a battle clock reading `clock_ms` while the page's read
    /// `page_ms`, on the page's clock, keeping their battle times as `play_ms`.
    pub fn onto_page_clock(entries: &mut [Self], page_ms: f64, clock_ms: f64) {
        for entry in entries {
            let timed_ms = entry.timed_ms();
            entry.play_ms = Some(timed_ms);
            entry.at_ms = timed_ms + (page_ms - clock_ms);
        }
    }
}

/// The two moments of an effect the page reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VfxPhase {
    Start,
    End,
    /// A die of the dice tray came to rest.
    Settle,
    /// The dice tray's number slammed in.
    Reveal,
}

impl VfxPhase {
    pub fn key(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::End => "end",
            Self::Settle => "settle",
            Self::Reveal => "reveal",
        }
    }
}

/// The sounds the page started, stopped, ducked under or dropped since its last report, for the
/// host's `BATTLE audio` lines.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AudioLogReport {
    pub entries: Vec<AudioLogEntry>,
}

/// One sound's start, stop, duck or drop on the page's clock.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AudioLogEntry {
    pub verb: AudioVerb,
    /// The sound's id in the library's manifest, or a music track's id.
    pub sound: String,
    /// The feed line it sounds, when one caused it.
    pub seq: Option<u64>,
    /// What it sounds: a vfx part (`impact`, `blow`), a landing, a feed event or `ambience`.
    pub cause: String,
    /// When it reaches the speakers (its start plus the output latency), in milliseconds on the
    /// page's clock.
    pub at_ms: f64,
    /// When the visual it goes with starts, on the same clock; `None` for a sound without one.
    pub visual_ms: Option<f64>,
    /// Its length (`Play`) or the duck's hold (`Duck`), in milliseconds.
    pub duration_ms: f64,
    /// Its stereo place, -1 (left) to 1 (right).
    pub pan: f32,
    /// The bus it plays on (`Play`, `Stop`); `None` for a duck or a drop.
    #[serde(default)]
    pub bus: Option<Bus>,
    /// Its gain from the file to the speakers as it starts, in decibels: its own (a music
    /// track's with its loudness matched), its bus fader's and the master's; ducks are their
    /// own lines. `None` when not played or silenced.
    #[serde(default)]
    pub gain_db: Option<f32>,
}

/// What happened to a sound.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioVerb {
    Play,
    Stop,
    /// The ambience and music went down under it.
    Duck,
    /// Not played: its bus was full, it repeated too soon, or its file did not load.
    Drop,
}

impl AudioVerb {
    pub const ALL: [Self; 4] = [Self::Play, Self::Stop, Self::Duck, Self::Drop];

    /// Its serde name.
    pub fn key(self) -> &'static str {
        match self {
            Self::Play => "play",
            Self::Stop => "stop",
            Self::Duck => "duck",
            Self::Drop => "drop",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|verb| verb.key() == key)
    }
}

/// One line the DM speaks over the battle: played once per `number` on the voice bus, the music
/// and ambience ducked under it, its words captioned for `caption_ms`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NarrationView {
    /// Counts the battle's narrated lines.
    pub number: u64,
    /// What it narrates (`battle_start`, `big_hit`, `critical`, `kill`, `down`, `battle_end`).
    pub moment: String,
    pub text: String,
    /// The clip's file name and where the page fetches it ([`crate::wire::narration_address`]).
    pub clip: String,
    pub address: String,
    /// How long the clip plays and how long its caption stays, in milliseconds.
    pub duration_ms: u32,
    pub caption_ms: u32,
    /// Milliseconds since the host made it ready, when the view was built.
    pub age_ms: u64,
}

/// The battle's music as the host's tempo engine directs it. The page plays it and decides
/// nothing: the cue to hold, when it changed and the one-shots to fire once.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MusicView {
    /// The run of the tempo: a new battle, a restart, a seek or a loaded replay starts a new one;
    /// the page drops the cue and stingers of an older epoch.
    pub epoch: u64,
    pub phase: MusicPhase,
    /// The tempo's intensity, 0 to 1.
    pub intensity: f32,
    /// What plays now; `None` is silence.
    pub cue: Option<MusicCueView>,
    /// The one-shots fired in the last few seconds, oldest first.
    pub stingers: Vec<StingerView>,
}

/// The tempo engine's phase.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MusicPhase {
    Calm,
    Build,
    Anticipation,
    Peak,
    Release,
}

impl MusicPhase {
    pub const ALL: [Self; 5] = [
        Self::Calm,
        Self::Build,
        Self::Anticipation,
        Self::Peak,
        Self::Release,
    ];

    /// Its serde name.
    pub fn key(self) -> &'static str {
        match self {
            Self::Calm => "calm",
            Self::Build => "build",
            Self::Anticipation => "anticipation",
            Self::Peak => "peak",
            Self::Release => "release",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|phase| phase.key() == key)
    }
}

/// The music cue that plays now.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MusicCueView {
    /// Counts the cue changes of the epoch: the same `seq` keeps playing, never restarts.
    pub seq: u64,
    /// The music table's profile, such as `combat`.
    pub profile: String,
    /// The track's id.
    pub track: String,
    /// Where the page fetches the track ([`crate::wire::music_address`]).
    pub address: String,
    /// Where in the track the cue starts, in milliseconds.
    pub offset_ms: u32,
    /// How long the cue had played on the host when the view was built: the page plays from
    /// `(offset_ms + elapsed_ms) % loop_ms`, which also resyncs a reconnected page.
    pub elapsed_ms: u64,
    /// The loop's length in milliseconds; 0 is the file's length.
    pub loop_ms: u32,
    pub looping: bool,
    /// The old cue fades out and this one in over this many milliseconds.
    pub crossfade_ms: u32,
    /// The music bus gain, 0 to 1.
    pub gain: f32,
    /// The newest feed event heard when the cue was chosen: the page starts it once the dice
    /// that decide that event have landed, so the music never tells an outcome first.
    #[serde(default)]
    pub at_seq: u64,
}

/// A one-shot music sting: played once per `seq`, never replayed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StingerView {
    /// Counts the stingers of the epoch.
    pub seq: u64,
    /// The music table's stinger kind, such as `victory`.
    pub kind: String,
    pub track: String,
    /// Where the page fetches the track ([`crate::wire::music_address`]).
    pub address: String,
    /// The gain, 0 to 1.
    pub gain: f32,
    /// Milliseconds since it fired, when the view was built.
    pub age_ms: u64,
    /// How long the music bus ducks under it, in milliseconds.
    pub duck_ms: u32,
    /// The feed event it marks (a hero's fall, a kill, a critical hit, the battle's end): the page
    /// plays it once the dice that decide that event have landed.
    #[serde(default)]
    pub at_seq: u64,
}
