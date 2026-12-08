//! The battle music's size, count and time bounds. Except where a line says it is a budget or a
//! provider's contract, each only protects against a mistake and is generous.

/// The battle music table, beside the battle assets' other audio (`assets/battle/audio/`).
pub const MUSIC_TABLE_FILE: &str = "audio/music.json";

/// Largest music table read, in bytes.
pub const MAXIMUM_TABLE_BYTES: u64 = 1024 * 1024;

/// Most profiles, tracks, impulse kinds or stingers a table holds, each.
pub const MAXIMUM_TABLE_ENTRIES: usize = 256;

/// Longest minimum dwell of a cue, a stinger gap or a `recent` window, in milliseconds: an hour.
pub const MAXIMUM_WINDOW_MS: u64 = 3_600_000;

/// Longest crossfade or duck, in milliseconds.
pub const MAXIMUM_CROSSFADE_MS: u32 = 60_000;

/// The largest permille: the whole range of an intensity.
pub const MAXIMUM_PERMILLE: u16 = 1_000;

/// The largest volume percent.
pub const MAXIMUM_VOLUME_PERCENT: u8 = 100;

/// How long a fired stinger stays in the view, in milliseconds: long enough for a page polling at
/// the battle's pace to see it, short enough that a reconnect does not play an old one.
pub const STINGER_VISIBLE_MS: u64 = 5_000;

/// Most stingers kept for the view.
pub const MAXIMUM_VISIBLE_STINGERS: usize = 8;

/// Budget (owner decision 2026-12-08): the shortest time between two new compositions, across
/// restarts, in milliseconds. 30 minutes. The table cannot lower it.
pub const MINIMUM_COMPOSE_INTERVAL_MS: u64 = 30 * 60 * 1000;

/// How long one composition call may take, in milliseconds.
pub const COMPOSE_DEADLINE_MS: u64 = 300_000;

/// Most characters of a composition prompt (`/v1/music`'s contract, 4100).
pub const MAXIMUM_PROMPT_CHARACTERS: usize = 4_100;

/// Shortest and longest composition, in milliseconds (`/v1/music`'s contract).
pub const MINIMUM_COMPOSE_LENGTH_MS: u32 = 3_000;
pub const MAXIMUM_COMPOSE_LENGTH_MS: u32 = 600_000;

/// Largest track file served or ledger read, in bytes.
pub const MAXIMUM_TRACK_BYTES: u64 = 64 * 1024 * 1024;
