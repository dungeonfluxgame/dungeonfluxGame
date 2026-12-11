//! The room code: six characters from an unambiguous alphabet (`lobby::model::ROOM_CODE_ALPHABET`)
//! that a new phone must carry to take a seat (`JoinRequest`), shown on the shared screen's lobby
//! with a QR code of the join link `http://<lan>:<players port>/play?code=<code>`.
//!
//! The host makes a code when the table's lobby opens (`SeatDesk::new` at boot, and `renew` when a
//! day ends and the table gathers again) and puts it on the TV lobby's join panel
//! (`open_lobby`). A wrong code is refused `code_mismatch` at once, and opens a wait for its
//! address that grows with each miss in a row (`MISS_FIRST_DELAY` doubling to
//! `MISS_LONGEST_DELAY`): any code from that address inside its wait, right or wrong, is refused
//! `too_many_guesses` at once and unchecked, so guessing is slow however many connections ask,
//! and no answer is held open. The check and the wait are taken under one lock, so one check per
//! address is in flight. The addresses remembered are bounded. A phone whose key holds a seat
//! comes back without a code (`JoinRequest::Returning`). The code itself is never logged: it is on
//! the screen, and `players` prints it for the developer.
//!
//! The door also holds the host key (`HOST_KEY_CHARACTERS` long), made once and kept when a day
//! ends. The host link is the join link plus `&host=<key>` (`host_link`): a seated phone that sends
//! the key (`PLAY_SEAT_HOST`) becomes the host. The key is checked through the same misses and
//! waits as the room code (`RoomDoor::check_host`), is never on the TV and never logged; the
//! loopback host page and `players` print the link.
//!
//! Lines: `SEAT code made chars= link=yes|no qr=yes|no tv=shown|<error>`, `SEAT join|code refused
//! reason=code_mismatch misses= delay_ms=`, `SEAT join|code refused reason=too_many_guesses
//! retry_after_ms=`, `SEAT host claimed seat=`, `SEAT host refused
//! reason=wrong_key|taken|too_many_guesses ...`, `SEAT host_choice seat= choice= tv=` (and
//! `refused reason= seat= choice=`), `SEAT lobby closed tv=closed|<error>`.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use df_playground::lobby::change::ScreenEdit;
use df_playground::lobby::model::{JoinCode, ROOM_CODE_ALPHABET, ROOM_CODE_CHARACTERS, room_code};
use df_playground::scene::SceneChange;

use crate::state::AppState;

/// How long the address of a first miss waits before its next try.
const MISS_FIRST_DELAY: Duration = Duration::from_millis(250);
/// The longest wait a run of misses reaches.
const MISS_LONGEST_DELAY: Duration = Duration::from_secs(4);
/// A run of misses is forgotten after this long without another.
const MISS_MEMORY_MS: u64 = 10 * 60 * 1_000;
/// The most addresses whose misses are remembered; the one missed longest ago goes first.
const MOST_MISSING_ADDRESSES: usize = 256;

/// A run of misses from one address: how many, when the last was, and until when the address
/// waits before its next try.
#[derive(Debug, Clone, Copy)]
struct Misses {
    count: u32,
    last_ms: u64,
    wait_until_ms: u64,
}

/// A code not taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Missed {
    /// The code is not the room's: how many misses in a row the address has made, and how long it
    /// waits before its next try.
    Wrong { misses: u32, delay: Duration },
    /// The address tried inside its wait: the code was not looked at, and it may try again after
    /// `retry_after`.
    TooSoon { retry_after: Duration },
}

/// How many characters of the alphabet a host key has: far more than a room code, because the
/// key is the one thing that makes a phone the host.
const HOST_KEY_CHARACTERS: usize = 20;

/// The room's code, the host key, privacy mode (hides join code and QR on the TV for streaming),
/// and the misses from each address.
#[derive(Debug)]
pub(crate) struct RoomDoor {
    code: String,
    /// The secret of the host link (`host_link`): the phone that claims the host seat with it is
    /// the host. Made once with the door, kept when a day ends (`renew`), never on the TV, never
    /// logged.
    host_key: String,
    private: bool,
    misses: BTreeMap<String, Misses>,
}

/// Samples `count` characters uniformly from `ROOM_CODE_ALPHABET` using the OS CSPRNG with
/// rejection sampling to avoid modulo bias.
fn random_alphabet_chars(count: usize) -> String {
    let alphabet: Vec<char> = ROOM_CODE_ALPHABET.chars().collect();
    let alphabet_len = alphabet.len();
    let limit = (256 / alphabet_len) * alphabet_len;
    let mut out = String::with_capacity(count);
    while out.len() < count {
        let bytes = df_campaign::secrets::random_bytes::<32>()
            .expect("operating system CSPRNG must be available");
        for byte in bytes {
            if usize::from(byte) < limit {
                out.push(alphabet[usize::from(byte) % alphabet_len]);
                if out.len() == count {
                    break;
                }
            }
        }
    }
    out
}

/// A new host key: `HOST_KEY_CHARACTERS` of the room code's alphabet from the OS CSPRNG.
fn new_host_key() -> String {
    random_alphabet_chars(HOST_KEY_CHARACTERS)
}

/// A new room code: `ROOM_CODE_CHARACTERS` of the alphabet from the OS CSPRNG.
fn new_code() -> String {
    random_alphabet_chars(ROOM_CODE_CHARACTERS)
}

/// Constant-time byte-slice equality over equal-length slices without early return.
pub(crate) fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut diff = 0_u8;
    for (&a, &b) in left.iter().zip(right.iter()) {
        diff |= a ^ b;
    }
    std::hint::black_box(diff) == 0
}

impl RoomDoor {
    /// A door with a new code.
    pub(crate) fn new() -> Self {
        Self {
            code: new_code(),
            host_key: new_host_key(),
            private: false,
            misses: BTreeMap::new(),
        }
    }

    pub(crate) fn code(&self) -> &str {
        &self.code
    }

    #[cfg(feature = "dev-surfaces")]
    pub(crate) fn host_key(&self) -> &str {
        &self.host_key
    }

    pub(crate) fn is_private(&self) -> bool {
        self.private
    }

    pub(crate) fn set_private(&mut self, private: bool) -> bool {
        self.private = private;
        self.private
    }

    /// A new code, for a lobby that opens again; the misses are forgotten with the old one.
    pub(crate) fn renew(&mut self) {
        self.code = new_code();
        self.misses.clear();
    }

    /// Whether `typed` is the room's code, from `address` at `now_ms`. A try inside the address's
    /// wait is `TooSoon`, unchecked; a miss is counted for the address and opens its next wait; a
    /// match forgets the address's misses.
    pub(crate) fn check(&mut self, address: &str, typed: &str, now_ms: u64) -> Result<(), Missed> {
        let matches = room_code(typed)
            .as_deref()
            .is_some_and(|code| constant_time_eq(code.as_bytes(), self.code.as_bytes()));
        self.attempt(address, matches, now_ms)
    }

    /// As [`Self::check`], for the host key: it shares the address's misses and waits with the room
    /// code, so guessing either is slow.
    pub(crate) fn check_host(
        &mut self,
        address: &str,
        typed: &str,
        now_ms: u64,
    ) -> Result<(), Missed> {
        let candidate = typed.trim().to_ascii_uppercase();
        let matches = constant_time_eq(candidate.as_bytes(), self.host_key.as_bytes());
        self.attempt(address, matches, now_ms)
    }

    /// One try from `address` at `now_ms`, `matches` being whether it was right: the wait, the
    /// count of misses and the forgetting of them that `check` describes.
    fn attempt(&mut self, address: &str, matches: bool, now_ms: u64) -> Result<(), Missed> {
        if let Some(run) = self.misses.get(address)
            && now_ms < run.wait_until_ms
        {
            return Err(Missed::TooSoon {
                retry_after: Duration::from_millis(run.wait_until_ms - now_ms),
            });
        }
        if matches {
            self.misses.remove(address);
            return Ok(());
        }
        let earlier = self
            .misses
            .get(address)
            .filter(|run| now_ms.saturating_sub(run.last_ms) < MISS_MEMORY_MS)
            .map_or(0, |run| run.count);
        if !self.misses.contains_key(address) && self.misses.len() >= MOST_MISSING_ADDRESSES {
            let oldest = self
                .misses
                .iter()
                .min_by_key(|(_, run)| run.last_ms)
                .map(|(oldest, _)| oldest.clone());
            if let Some(oldest) = oldest {
                self.misses.remove(&oldest);
            }
        }
        let count = earlier.saturating_add(1);
        let doublings = count.saturating_sub(1).min(8);
        let delay = MISS_FIRST_DELAY
            .saturating_mul(1 << doublings)
            .min(MISS_LONGEST_DELAY);
        let delay_ms = u64::try_from(delay.as_millis()).unwrap_or(u64::MAX);
        self.misses.insert(
            address.to_owned(),
            Misses {
                count,
                last_ms: now_ms,
                wait_until_ms: now_ms.saturating_add(delay_ms),
            },
        );
        Err(Missed::Wrong {
            misses: count,
            delay,
        })
    }
}

/// Fallback local phone URL when the LAN player listener (`--players`) is not enabled, so the TV
/// lobby still renders a scannable QR code in public mode.
const DEFAULT_LOCAL_JOIN_LINK: &str = "http://localhost:7878/play";

/// Hint shown in the TV lobby's join panel while the room is private (streaming mode).
const PRIVATE_ROOM_HINT: &str = "Private room · Code hidden";

/// The join link of `code` on the public origin (or the player listener's first address, or the
/// local fallback URL), scoped to `/s/<session_id>/play?code=<code>` when the table runs under a
/// session identifier.
pub(crate) fn join_link(state: &AppState, code: &str) -> String {
    if let Some(session_id) = state.session_id() {
        let origin = state.public_origin().unwrap_or_else(|| {
            state
                .player_links()
                .first()
                .map(|link| {
                    link.strip_suffix(df_playground::path::PLAY)
                        .unwrap_or(link)
                        .trim_end_matches('/')
                        .to_owned()
                })
                .unwrap_or_else(|| {
                    DEFAULT_LOCAL_JOIN_LINK
                        .strip_suffix(df_playground::path::PLAY)
                        .unwrap_or("http://localhost:7878")
                        .to_owned()
                })
        });
        return format!(
            "{origin}{}{session_id}{}?code={code}",
            df_playground::path::SESSION_ROUTE_PREFIX,
            df_playground::path::PLAY
        );
    }
    if let Some(origin) = state.public_origin() {
        return format!("{origin}{}?code={code}", df_playground::path::PLAY);
    }
    let base = state
        .player_links()
        .first()
        .map_or(DEFAULT_LOCAL_JOIN_LINK, String::as_str);
    format!("{base}?code={code}")
}

/// The host link: the join link with the host key (`&host=<key>`). A phone that opens it joins and
/// claims the host seat (`PLAY_SEAT_HOST`). Shown only on the loopback host page and the `players`
/// report, never on the TV and never logged.
#[cfg(feature = "dev-surfaces")]
pub(crate) fn host_link(state: &AppState) -> String {
    let link = join_link(state, &state.seats().room_code());
    format!("{link}&host={}", state.seats().host_key())
}

/// The TV lobby's join panel for `code`: when public, always includes the code, join link, and QR;
/// when private (streaming mode), omits the code, link, and QR from the TV payload altogether.
pub(crate) fn join_code(state: &AppState, code: &str) -> JoinCode {
    if state.seats().room_private() {
        return JoinCode {
            hint: Some(PRIVATE_ROOM_HINT.to_owned()),
            join_link: None,
            game_code: None,
            qr: None,
        };
    }
    let link = join_link(state, code);
    let qr = df_qr::qr_modules(&link).ok();
    JoinCode {
        hint: None,
        join_link: Some(link),
        game_code: Some(code.to_owned()),
        qr,
    }
}

/// The table's lobby opens: its code goes on the TV lobby (`lobby::open`), with the join link and
/// its QR code. One `SEAT code made` line.
pub(crate) async fn open_lobby(state: &Arc<AppState>) {
    let code = state.seats().room_code();
    let join = join_code(state, &code);
    let (linked, drawn) = (join.join_link.is_some(), join.qr.is_some());
    let shown = super::lobby::open(state).await;
    state.record_line(format!(
        "SEAT code made chars={ROOM_CODE_CHARACTERS} link={} qr={} tv={shown}",
        yes(linked),
        yes(drawn)
    ));
}

/// Takes the lobby off the TV and forgets it as put up; the answer of the TV. The seats and the
/// room code are not touched.
pub(crate) async fn take_lobby_down(state: &AppState) -> String {
    let edit = ScreenEdit::LobbyClear {};
    let closed = crate::playground::apply_scene_changes(state, vec![SceneChange::Screen { edit }])
        .await
        .map_or_else(
            |error| error.status.as_u16().to_string(),
            |_| "closed".to_owned(),
        );
    state.seats().lobby().forget();
    closed
}

/// Takes the lobby off the TV: the game has started. One `SEAT lobby closed` line.
pub(crate) async fn close_lobby(state: &AppState) {
    let closed = take_lobby_down(state).await;
    state.record_line(format!("SEAT lobby closed tv={closed}"));
}

fn yes(value: bool) -> &'static str {
    if value { "yes" } else { "no" }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csprng_codes_and_host_keys_use_alphabet_and_vary() {
        let first = RoomDoor::new();
        let second = RoomDoor::new();
        assert_eq!(first.code().len(), ROOM_CODE_CHARACTERS);
        assert!(
            first
                .code()
                .chars()
                .all(|ch| ROOM_CODE_ALPHABET.contains(ch))
        );
        assert_eq!(first.host_key.len(), HOST_KEY_CHARACTERS);
        assert!(
            first
                .host_key
                .chars()
                .all(|ch| ROOM_CODE_ALPHABET.contains(ch))
        );
        assert_ne!(first.host_key, second.host_key);
    }

    #[test]
    fn constant_time_eq_checks_exact_equality() {
        assert!(constant_time_eq(b"ABCDEF", b"ABCDEF"));
        assert!(!constant_time_eq(b"ABCDEF", b"ABCDEG"));
        assert!(!constant_time_eq(b"ABCDEF", b"ABCDE"));
        assert!(constant_time_eq(b"", b""));
    }
}
