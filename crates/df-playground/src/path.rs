//! The addresses the page asks the host for, and the query of a frame request. The host's router
//! (`df_table_host::wire::route`, and its speech and persona routes) serves every one of these
//! constants and reads every query parameter here, so a rename breaks the build instead of a
//! running page.

/// The phone page (GET), served on the player listener: the playground page in its phone role
/// (`role::PageRole`).
pub const PLAY: &str = "/play";
/// The live canvas (GET).
pub const CANVAS: &str = "/canvas.json";
/// Changes when any playground file does (GET).
pub const REVISION: &str = "/playground/revision";
/// The page's stylesheet (GET).
pub const THEME: &str = "/playground/theme.css";
/// The page's boot module (GET): the one script of the page, which imports the compiled client
/// and starts it, so the page carries no inline script and loads under `script-src 'self'`.
pub const BOOT: &str = "/playground/boot.js";
/// The names of the fixture files (GET).
pub const FIXTURE_LIST: &str = "/playground/fixtures.json";
/// One fixture file, `NAME_PLACEHOLDER` standing for its file name (GET). `fixture_file` fills it.
pub const FIXTURE_FILE: &str = "/playground/fixtures/{name}";
/// One file of the media library, `NAME_PLACEHOLDER` standing for its name (GET). `media_file`
/// fills it.
pub const MEDIA_FILE: &str = "/playground/media/{name}";
/// One picture of the dice, `NAME_PLACEHOLDER` standing for its file name (GET). `dice_file`
/// fills it.
pub const DICE_FILE: &str = "/playground/dice/{name}";
/// The part of `FIXTURE_FILE`, `MEDIA_FILE` and `DICE_FILE` that names the file, as the host's
/// router writes a path parameter.
pub const NAME_PLACEHOLDER: &str = "{name}";
/// A long poll for the next frame (GET, with the parameters below).
pub const FRAME: &str = "/playground/frame";
/// What the playground shows (GET).
pub const CONTROLS: &str = "/playground/controls.json";
/// Changes what the playground shows (POST a `controls::ControlsChange`).
pub const CONTROLS_CHANGE: &str = "/dev/playground/controls";
/// What this host offers a page (GET, a `media::HostCapabilities`): a page calls the `/dev/` routes
/// below (the report, the speech status, the personas) only when the host says it has them.
pub const CAPABILITIES: &str = "/playground/capabilities.json";
/// A page tells the host what it is showing and playing (POST a `media::ClientReportPost`). Only a
/// development host (`HostCapabilities::dev_surfaces`) has this route; a production host answers
/// 404.
pub const CLIENT_REPORT: &str = "/dev/playground/report";
/// The host's current players and room code (GET, dev hosts only).
pub const DEV_PLAYERS: &str = "/dev/players";
/// The host's runtime feature toggles (GET, dev hosts only).
pub const DEV_TOGGLES: &str = "/dev/playground/toggles";
/// Flips one runtime feature toggle on the dev host (POST `{ "key", "enabled" }`).
pub const DEV_TOGGLES_SET: &str = "/dev/playground/toggles/set";
/// Reloads roleplay Lua scripts on the dev host (POST `{}`).
pub const DEV_LUA_RELOAD: &str = "/dev/roleplay/lua/reload";
/// Available 3D battle levels served by `df-battle` via `/battle` proxy (GET).
pub const BATTLE_LEVELS: &str = "/battle/levels.json";
/// Configures the live 3D battle view via roleplay Lua orchestration (POST).
pub const DEV_BATTLE_VIEW: &str = "/dev/roleplay/lua/battle-view";
/// Switches the active `df-battle` map/preset at runtime via the dev proxy (POST).
pub const DEV_BATTLE_CONFIG: &str = "/dev/battle/config";
/// Whether speech to text is set up on the host (GET).
pub const SPEECH_STATUS: &str = "/dev/speech/status";
/// Turns a recording into text (POST raw 16 kHz mono signed 16-bit little-endian PCM).
pub const SPEECH_TRANSCRIBE: &str = "/dev/speech/transcribe";
/// The content type of the recording `SPEECH_TRANSCRIBE` takes.
pub const SPEECH_CONTENT_TYPE: &str = "audio/L16;rate=16000";
/// The stored personas, who each is (GET).
pub const PERSONA_LIST: &str = "/dev/persona";
/// Puts a question to a character of the shown scene (POST a `voice_wire::AskRequest`).
pub const PERSONA_ASK: &str = "/dev/persona/ask";

/// The room a phone is joining: its adventure, who has joined and whether it gathers (GET, a
/// `seat::wire::RoomReply`).
pub const PLAY_ROOM: &str = "/play/room";
/// A phone says hello with its seat key (POST `{}`, a `seat::wire::HelloReply`).
pub const PLAY_HELLO: &str = "/play/hello";
/// A phone asks for a seat (POST a `seat::wire::JoinRequest`, a `seat::wire::JoinStatus`).
pub const PLAY_JOIN: &str = "/play/join";
/// A phone checks the room code typed at Next, before the join choices, under the same wait as a
/// join (POST a `seat::wire::CodeCheck`, a `seat::wire::CodeTaken`).
pub const PLAY_JOIN_CODE: &str = "/play/join/code";
/// Where a phone's request for a seat stands (GET, a `seat::wire::JoinStatus`).
pub const PLAY_JOIN_STATUS: &str = "/play/join/status";
/// The heroes the player at this phone may play (GET, a `seat::wire::HeroesReply`).
pub const PLAY_HEROES: &str = "/play/heroes";
/// The seat's view of the table (GET, a `seat::wire::SeatView`).
pub const PLAY_SEAT_VIEW: &str = "/play/seat/view";
/// Everything a seated phone does at the table, one typed action with its own id (POST a
/// `seat::wire::SeatAction`, a `seat::wire::SeatOutcome`; refusals are the
/// `seat::wire::SeatActionErrorKind` family). The one route for a seat's actions: only the
/// recording (`PLAY_SEAT_TRANSCRIBE`, a binary body) and the keyless entry routes stand apart.
pub const PLAY_SEAT_ACTION: &str = "/play/seat/action";
/// A recording of the seat's player written down (POST 16 kHz 16-bit mono PCM as
/// `SPEECH_CONTENT_TYPE`, a `voice_wire::Transcript`), while the seat's switch is on.
pub const PLAY_SEAT_TRANSCRIBE: &str = "/play/seat/transcribe";
/// What the seat's live pages show: its bag, the people here, its notebook, its map and the things
/// in sight (GET, a `pages::wire::SeatPages`).
pub const PLAY_SEAT_PAGES: &str = "/play/seat/pages";
/// A check of the seat's hero sheet rolled by the host (POST a `seat::wire::SeatRoll`, a
/// `seat::wire::SeatRolled`): the phone names the check, never a number.
pub const PLAY_SEAT_ROLL: &str = "/play/seat/roll";
/// Toggles whether the lobby hides the room's join code and QR on the TV for private viewings or
/// streaming (POST a `seat::wire::RoomPrivacyRequest`, a `seat::wire::RoomPrivacyReply`).
pub const PLAY_SEAT_PRIVACY: &str = "/play/seat/privacy";
/// A seated phone claims the host seat with the host key of the host link (POST a
/// `seat::wire::HostClaimRequest`, a `seat::wire::HostClaimReply`). The first claim opens the TV
/// lobby; a wrong key is refused `host_key_mismatch`, one while another seat hosts `host_taken`.
pub const PLAY_SEAT_HOST: &str = "/play/seat/host";
/// What a new hero may be started as (GET, a `look::wire::LookStartOptions`), or a new hero for
/// the seat with its look studio afresh (POST a `look::wire::LookStartAsk`, a
/// `look::wire::LookStudioView`).
pub const PLAY_LOOK_START: &str = "/play/look/start";
/// A random look for the seat's hero, spending nothing (POST a `look::wire::LookRollAsk`, a
/// `look::wire::LookDraft`).
pub const PLAY_LOOK_ROLL: &str = "/play/look/roll";
/// The seat's look studio (GET, a `look::wire::LookStudioView`).
pub const PLAY_LOOK: &str = "/play/look";
/// The look controls of the seat's hero (GET, a `look::wire::LookControls`).
pub const PLAY_LOOK_CONTROLS: &str = "/play/look/controls";
/// The player's words read into details (POST a `look::wire::LookDetailsAsk`, a
/// `look::wire::LookDetails`).
pub const PLAY_LOOK_DETAILS: &str = "/play/look/details";
/// One new version (POST a `look::wire::LookRefineAsk`, a `look::wire::LookVersion`).
pub const PLAY_LOOK_REFINE: &str = "/play/look/refine";
/// Keep a version, or go back to one (POST a `look::wire::LookVersionAsk`).
pub const PLAY_LOOK_KEEP: &str = "/play/look/keep";
/// Keep the old version over a new one (POST a `look::wire::LookVersionAsk`).
pub const PLAY_LOOK_DISCARD: &str = "/play/look/discard";
/// Start again from the base pose (POST a `look::wire::LookAgainAsk`).
pub const PLAY_LOOK_AGAIN: &str = "/play/look/again";
/// Lock the look in (POST a `look::wire::LookLockAsk`, a `look::wire::LookStudioView`).
pub const PLAY_LOOK_LOCK: &str = "/play/look/lock";
/// Reopen the look studio for a locked-in hero while gathering (POST `LookReopenAsk`).
pub const PLAY_LOOK_REOPEN: &str = "/play/look/reopen";
/// Generate missing reference sheet and profile photos for the seat's hero (POST `LookPackAsk`).
pub const PLAY_LOOK_PACK: &str = "/play/look/pack";
/// Streams the seat's locked hero 3D model binary (GET, `model/gltf-binary`).
pub const MODEL_3D_GLB: &str = "/play/look/model-3d/glb";
/// Retries async 3D hero model generation for the seat's locked hero (POST).
pub const MODEL_3D_RETRY: &str = "/play/look/model-3d/retry";
/// Returns the seat's locked hero expression manifest (GET, `ExpressionManifest`).
pub const EXPRESSIONS: &str = "/play/look/expressions";
/// The seat's hero build (GET, a `pages::creation::CreationView`).
pub const PLAY_CREATION: &str = "/play/creation";
/// Set and clear picks, then the rest is filled ("random unless chosen"); with nothing in it, it
/// starts the seat's build from its look-studio hero (POST a `pages::creation::BuildChoose`, a
/// `pages::creation::CreationView`).
pub const PLAY_CREATION_CHOOSE: &str = "/play/creation/choose";
/// "Surprise me": a new build from the hero's species and class (POST a
/// `pages::creation::BuildStep`, a `pages::creation::CreationView`).
pub const PLAY_CREATION_SURPRISE: &str = "/play/creation/surprise";
/// The reviewed build becomes the hero and the seat is ready in the lobby (POST a
/// `pages::creation::BuildStep`, a `pages::creation::CreationView`).
pub const PLAY_CREATION_SUBMIT: &str = "/play/creation/submit";
/// A ready seat goes back to reviewing and is not ready in the lobby (POST a
/// `pages::creation::BuildStep`, a `pages::creation::CreationView`).
pub const PLAY_CREATION_REOPEN: &str = "/play/creation/reopen";
/// Save the hero's quick-hit and detailed backstory (POST `BackstorySave`, `CreationView`).
pub const PLAY_CREATION_BACKSTORY: &str = "/play/creation/backstory";
/// Generate or reroll the hero's backstory (POST `BackstoryGenerate`, `CreationView`).
pub const PLAY_CREATION_BACKSTORY_GENERATE: &str = "/play/creation/backstory/generate";
/// Reset the hero's backstory to its saved base snapshot (POST `BuildStep`, `CreationView`).
pub const PLAY_CREATION_BACKSTORY_RESET: &str = "/play/creation/backstory/reset";
/// Promote campaign backstory edits to the hero's base (POST `BuildStep`, `CreationView`).
pub const PLAY_CREATION_BACKSTORY_PROMOTE: &str = "/play/creation/backstory/promote";
/// Reset the hero's build picks and backstory to its saved base snapshot (POST `BuildStep`).
pub const PLAY_CREATION_HERO_RESET: &str = "/play/creation/hero/reset";
/// Tie the saved hero to a DungeonFlux account id (POST `AccountLinkAsk`, `CreationView`).
pub const PLAY_CREATION_ACCOUNT: &str = "/play/creation/account";
/// Host phone skips an AFK seat's open ask/roll (POST `{ "seat": N }`).
pub const PLAY_SEAT_HOST_SKIP: &str = "/play/seat/host/skip";
/// Host phone removes/kicks another seat from the table (POST `{ "seat": N }`).
pub const PLAY_SEAT_HOST_KICK: &str = "/play/seat/host/kick";
/// Host phone launches a 3D tactical battle from the tabletop (POST optional JSON).
pub const PLAY_SEAT_HOST_BATTLE: &str = "/play/seat/host/battle";
/// Host phone closes an active 3D tactical battle and returns to the tabletop (POST `{}`).
pub const PLAY_SEAT_HOST_BATTLE_FINISH: &str = "/play/seat/host/battle/finish";
/// Player chooses at run end whether to keep the adventure's story/loot on their hero
/// (POST `seat::wire::ChronicleDecision`, `seat::wire::HeroCard`).
pub const PLAY_HERO_CHRONICLE: &str = "/play/seat/hero/chronicle";
/// Player renames one of their saved heroes (POST `seat::wire::HeroRenameRequest`, `HeroCard`).
pub const PLAY_HERO_RENAME: &str = "/play/seat/hero/rename";
/// Player deletes one of their saved heroes (POST `seat::wire::HeroDeleteRequest`, `HeroesReply`).
pub const PLAY_HERO_DELETE: &str = "/play/seat/hero/delete";
/// Player exports a portable hero transfer passport (POST `seat::wire::HeroExportRequest`,
/// `seat::wire::HeroPassportReply`).
pub const PLAY_HERO_EXPORT: &str = "/play/seat/hero/export";
/// Player imports a portable hero transfer passport into their library
/// (POST `seat::wire::HeroImportRequest`, `HeroCard`).
pub const PLAY_HERO_IMPORT: &str = "/play/seat/hero/import";
/// Player links a hero (and their seat) to a DungeonFlux account ID for cross-device/account
/// library access (POST `seat::wire::HeroAccountLinkRequest`, `HeroCard`).
pub const PLAY_HERO_ACCOUNT: &str = "/play/seat/hero/account";
/// Current shared session pool balance, spend totals, and contributors
/// (GET, `seat::wire::SessionPoolView`).
pub const PLAY_SEAT_POOL: &str = "/play/seat/pool";
/// Any seated player contributes funds from their account balance into the shared session pool
/// (POST `seat::wire::PoolContributeRequest`, `seat::wire::SessionPoolView`).
pub const PLAY_SEAT_POOL_CONTRIBUTE: &str = "/play/seat/pool/contribute";
/// Live Lua-authored UI patch for the active surface (GET, `lua_ui_wire::UiPatchDocument`).
pub const UI_LUA: &str = "/play/ui/lua";
/// The header that carries a phone's seat key on the `PLAY_*` routes, and never anywhere else:
/// not in an address, not in a log.
pub const SEAT_KEY_HEADER: &str = "x-df-seat-key";

/// The TV page (GET): the playground page in its TV role (`role::PageRole::Tv`), only the shared
/// screen. A placed host opens it from the portal's link `TV?k=<display boot token>`.
pub const TV: &str = "/tv";
/// Establishes a session-scoped `HttpOnly` display cookie from the `x-df-display` header so
/// WebSocket gRPC upgrades on `/s/<session_id>/playground/grpc` carry display authorization.
pub const TV_AUTH: &str = "/tv/auth";
/// The TV's frame long poll (GET, with the query of `FRAME`): the shared screen's frame, given
/// only with the display credential (`DISPLAY_HEADER`) on a placed host.
pub const DISPLAY_FRAME: &str = "/tv/frame";
/// Path prefix for session-scoped TV and player routes (`/s/<session_id>/...`).
pub const SESSION_ROUTE_PREFIX: &str = "/s/";
/// Minimum length of a URL-safe session identifier.
pub const MIN_SESSION_ID_LEN: usize = 16;
/// Maximum length of a URL-safe session identifier.
pub const MAX_SESSION_ID_LEN: usize = 64;
/// The header that carries the TV's display credential on every request it makes, and in which
/// a placed host hands back the credential renewed (a sliding lifetime). Never in an address.
pub const DISPLAY_HEADER: &str = "x-df-display";
/// The `name` of the `<meta>` a placed host's `TV` page carries the display credential in, once,
/// when it redeemed the boot token of the address.
pub const DISPLAY_META: &str = "df-display";
/// The header that carries the link a phone was opened with (a join token or a seat grant, the
/// `LINK_QUERY_KEY` of its address) on the entry routes (`PLAY_ROOM`, `PLAY_HELLO`, `PLAY_JOIN`,
/// `PLAY_JOIN_CODE`, `PLAY_JOIN_STATUS`). Never in an address after the page read it.
pub const LINK_HEADER: &str = "x-df-link";
/// The query key of the token in a link the portal hands out (`/tv?k=`, `/play?k=&code=`).
pub const LINK_QUERY_KEY: &str = "k";

/// The query parameter of `FRAME` that names the last frame already seen.
pub const FRAME_AFTER_PARAMETER: &str = "after";
/// The query parameter of `FRAME` that names the run of the host the last frame came from.
pub const FRAME_BOOT_PARAMETER: &str = "boot";
/// The query parameter of `FRAME` with which a page says it accepts an empty answer when nothing
/// changed before the wait ran out.
pub const FRAME_IDLE_PARAMETER: &str = "idle";
/// The value of `FRAME_IDLE_PARAMETER` that asks for a bodiless 204 on a timeout.
pub const FRAME_IDLE_NO_CONTENT: u16 = 204;

/// The address of the fixture file `file_name`.
pub fn fixture_file(file_name: &str) -> String {
    FIXTURE_FILE.replace(NAME_PLACEHOLDER, file_name)
}

/// The header in which the player listener gives a phone short-lived signed links to the media
/// its answer names, as `name=link;name=link`: the player listener serves a media file only with
/// its link (`MEDIA_LINK_PARAM`). The loopback dev listener gives none and needs none.
pub const MEDIA_LINKS_HEADER: &str = "x-df-media-links";
/// The query parameter that carries a media file's signed link.
pub const MEDIA_LINK_PARAM: &str = "ml";

/// One signed media link remembered by the page.
#[derive(Clone)]
struct MediaLink {
    link: String,
    /// Set when the host restarts so the existing signed URL remains in place for DOM elements
    /// already showing it (avoiding unsigned fallback 404s) and is replaced atomically as soon as
    /// fresh `x-df-media-links` arrive.
    stale: bool,
}

thread_local! {
    /// The signed links the page was given, by media name (`keeps_link` says which one is kept).
    static MEDIA_LINKS: std::cell::RefCell<std::collections::BTreeMap<String, MediaLink>> =
        const { std::cell::RefCell::new(std::collections::BTreeMap::new()) };
    /// Active session identifier when the page was loaded from `/s/<session_id>/...`.
    static SESSION_ID: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// Whether `id` is a valid URL-safe session identifier (`16..=64` ASCII `[A-Za-z0-9_-]`).
pub fn is_valid_session_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    (MIN_SESSION_ID_LEN..=MAX_SESSION_ID_LEN).contains(&bytes.len())
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

/// Extracts `<session_id>` from a pathname like `/s/<session_id>/tv` or `/s/<session_id>/play`.
pub fn session_id_of_path(pathname: &str) -> Option<&str> {
    let rest = pathname.strip_prefix(SESSION_ROUTE_PREFIX)?;
    let (session_id, _) = rest.split_once('/').unwrap_or((rest, ""));
    is_valid_session_id(session_id).then_some(session_id)
}

/// Strips a valid `/s/<session_id>` prefix from `pathname`, returning the inner route path
/// (starting with `/`) or the original `pathname` if not session-scoped.
pub fn strip_session_prefix(pathname: &str) -> &str {
    let Some(rest) = pathname.strip_prefix(SESSION_ROUTE_PREFIX) else {
        return pathname;
    };
    let Some((session_id, _)) = rest.split_once('/') else {
        return pathname;
    };
    if !is_valid_session_id(session_id) {
        return pathname;
    }
    &pathname[SESSION_ROUTE_PREFIX.len() + session_id.len()..]
}

/// Records the active session identifier for this page load (`None` clears it).
pub fn set_session_id(session_id: Option<&str>) {
    SESSION_ID.with(|cell| {
        *cell.borrow_mut() = session_id
            .filter(|id| is_valid_session_id(id))
            .map(str::to_owned);
    });
}

/// The active session identifier for this page load, if loaded under `/s/<session_id>/...`.
pub fn current_session_id() -> Option<String> {
    SESSION_ID.with(|cell| cell.borrow().clone())
}

/// Whether `path` is a stateful route that must be prefixed with `/s/<session_id>` when a session
/// is active (static cacheable assets like `/playground/pkg/*` and `/playground/theme.css` remain
/// at root).
fn is_session_scoped_route(path: &str) -> bool {
    let base = path.split_once('?').map_or(path, |(head, _)| head);
    base == TV
        || base.starts_with("/tv/")
        || base == PLAY
        || base.starts_with("/play/")
        || base == FRAME
        || base == "/playground/grpc"
        || base == CAPABILITIES
        || base.starts_with("/playground/media/")
        || base == "/battle"
        || base == "/hand"
}

/// Prefixes stateful routes with `/s/<session_id>` when the page is running inside a session.
pub fn scoped_path(path: &str) -> String {
    if path.starts_with(SESSION_ROUTE_PREFIX) || !is_session_scoped_route(path) {
        return path.to_owned();
    }
    match current_session_id() {
        Some(session_id) => format!("{SESSION_ROUTE_PREFIX}{session_id}{path}"),
        None => path.to_owned(),
    }
}

/// The expiry of a signed link (`<expiry, unix seconds>.<signature>`), read on the host's clock.
fn link_expiry(link: &str) -> Option<u64> {
    link.split_once('.')?.0.parse().ok()
}

/// Whether the page keeps the link `kept` it has for a file over the link `offered` in a newer
/// answer. Every answer signs anew, so taking each new link would give the file a new address on
/// every poll and the browser would fetch the whole picture again; the kept link is changed only
/// once the offered one lasts at least half a lifetime (`MEDIA_LINK_LIFETIME_S`) longer, so a kept
/// link always has half a lifetime left. Both expiries are the host's, so the phone's own clock
/// does not matter. A link that cannot be read is replaced.
pub fn keeps_link(kept: &str, offered: &str) -> bool {
    match (link_expiry(kept), link_expiry(offered)) {
        (Some(kept), Some(offered)) => {
            offered < kept.saturating_add(crate::limits::MEDIA_LINK_LIFETIME_S / 2)
        }
        _ => false,
    }
}

/// Keeps the signed links of a `MEDIA_LINKS_HEADER` value: a fresh file's link only changes when
/// `keeps_link` lets it, so its address stays the same and the browser's copy is used. Stale links
/// from a prior host boot are replaced atomically as soon as a fresh header arrives.
pub fn remember_media_links(header: &str) {
    MEDIA_LINKS.with(|links| {
        let mut links = links.borrow_mut();
        for (name, link) in header.split(';').filter_map(|pair| pair.split_once('=')) {
            if links
                .get(name)
                .is_some_and(|kept| !kept.stale && keeps_link(&kept.link, link))
            {
                continue;
            }
            links.insert(
                name.to_owned(),
                MediaLink {
                    link: link.to_owned(),
                    stale: false,
                },
            );
        }
    });
}

/// Marks every remembered signed link stale after a host restart without clearing it, so DOM
/// elements keep their existing signed URLs (never emitting unsigned fallback URLs) until fresh
/// `x-df-media-links` headers arrive and replace them atomically.
pub fn mark_media_links_stale() {
    MEDIA_LINKS.with(|links| {
        for entry in links.borrow_mut().values_mut() {
            entry.stale = true;
        }
    });
}

/// Forgets every signed link.
pub fn forget_media_links() {
    MEDIA_LINKS.with(|links| links.borrow_mut().clear());
}

/// The address of the media file `name`, with its signed link when the page was given one.
pub fn media_file(name: &str) -> String {
    let address = scoped_path(&MEDIA_FILE.replace(NAME_PLACEHOLDER, name));
    match MEDIA_LINKS.with(|links| links.borrow().get(name).map(|entry| entry.link.clone())) {
        Some(link) => format!("{address}?{MEDIA_LINK_PARAM}={link}"),
        None => address,
    }
}

/// One page's timeline, `CLIENT_PLACEHOLDER` standing for the page's name (GET, with the
/// parameters of `timeline::TimelineQuery`). `client_timeline` fills it.
pub const CLIENT_TIMELINE: &str = "/playground/clients/{client}/timeline.json";
/// The part of `CLIENT_TIMELINE` that names the page, as the host's router writes a path
/// parameter.
pub const CLIENT_PLACEHOLDER: &str = "{client}";
/// The header every request of a page (`page-xxxxxxxx`, a phone's `phone-xxxxxxxx`) or of the dev
/// CLI (`cli`) carries, so the host can say who asked.
pub const CLIENT_HEADER: &str = "x-df-client";

/// The address of the timeline of the page `client`.
pub fn client_timeline(client: &str) -> String {
    CLIENT_TIMELINE.replace(CLIENT_PLACEHOLDER, client)
}

/// The address of the dice picture `name`.
pub fn dice_file(name: &str) -> String {
    DICE_FILE.replace(NAME_PLACEHOLDER, name)
}

/// The value `key` has in a page address's query (`?phone_kit=3&x=1`), if the query names it.
pub fn query_value<'query>(query: &'query str, key: &str) -> Option<&'query str> {
    query
        .trim_start_matches('?')
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .find(|(name, _)| *name == key)
        .map(|(_, value)| value)
}

/// Query or fragment keys carrying sensitive join/bearer secrets scrubbed from the browser URL
/// during boot ([`scrub_secret_query_params`]).
pub const SECRET_QUERY_KEYS: [&str; 4] = ["code", "host", "account_token", "display_token"];

/// Reads `key` from `hash` (`#key=val`) or `search` (`?key=val`), preferring the fragment when
/// both are present so secrets passed via `#...` stay out of server access logs.
pub fn url_param_value<'url>(search: &'url str, hash: &'url str, key: &str) -> Option<&'url str> {
    query_value(hash.trim_start_matches('#'), key).or_else(|| query_value(search, key))
}

fn strip_secret_pairs(raw: &str, keys: &[&str]) -> (String, bool) {
    let mut kept = Vec::new();
    let mut removed = false;
    for pair in raw.split('&').filter(|segment| !segment.is_empty()) {
        let name = pair.split_once('=').map_or(pair, |(name, _)| name);
        if keys.iter().any(|secret| name.eq_ignore_ascii_case(secret)) {
            removed = true;
        } else {
            kept.push(pair);
        }
    }
    (kept.join("&"), removed)
}

/// Removes sensitive bearer parameters (`code`, `host`, `account_token`) from a browser URL's
/// `pathname`, `search`, and `hash`, returning `Some(cleaned_url)` when any secret parameter was
/// stripped or `None` when none were present. Safe parameters and path are preserved intact.
pub fn scrub_secret_query_params(pathname: &str, search: &str, hash: &str) -> Option<String> {
    let (clean_search, search_changed) =
        strip_secret_pairs(search.trim_start_matches('?'), &SECRET_QUERY_KEYS);
    let raw_hash = hash.trim_start_matches('#');
    let (clean_hash, hash_changed) = if raw_hash.contains('=') {
        strip_secret_pairs(raw_hash, &SECRET_QUERY_KEYS)
    } else {
        (raw_hash.to_owned(), false)
    };
    if !search_changed && !hash_changed {
        return None;
    }
    let mut cleaned = String::from(pathname);
    if !clean_search.is_empty() {
        cleaned.push('?');
        cleaned.push_str(&clean_search);
    }
    if !clean_hash.is_empty() {
        cleaned.push('#');
        cleaned.push_str(&clean_hash);
    }
    Some(cleaned)
}
