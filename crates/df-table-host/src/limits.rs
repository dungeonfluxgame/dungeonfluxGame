//! Every limit and timing value of the host, in one place.
//!
//! The owner's rule is that there are no small invented caps: a limit is a very large named
//! constant, memory stays bounded by design, and a value is scoped down later when a measurement
//! says so. A limit here is either a safety rule (it is not in this file, it lives with the domain
//! type that needs it, such as a rotation of 0 to 359) or a size nobody has measured, and those
//! are the ones in this file. The help text and the error messages of the host are built from
//! these constants, so they follow a change.
//!
//! The limits of the media library (file size, file count, video duration) are in
//! `media_ingest`, which owns the checks that use them.

use std::time::Duration;

const KIBIBYTE: usize = 1024;
const MEBIBYTE: usize = 1024 * KIBIBYTE;
const GIBIBYTE: u64 = 1024 * 1024 * 1024;

/// Most audit lines kept. The log is the evidence of a playtest, and 30 arrivals a tick can push
/// hundreds of lines out in a second.
pub const MAXIMUM_LOGGED_LINES: usize = 100_000;
/// Most bytes of audit lines kept, whatever their number: the memory bound of the log. A line is
/// bounded too (a batch holds at most `MAXIMUM_BATCH_CHANGES` changes), so this is reached only by
/// a very long run of long lines.
pub const MAXIMUM_LOGGED_BYTES: usize = 256 * MEBIBYTE;
/// Most changes one batch of playground controls holds: far above any real batch, so a generated
/// batch is never refused for its length; it bounds the audit line of a batch.
pub const MAXIMUM_BATCH_CHANGES: usize = 100_000;
/// Most event lines one events answer and the viewer carry.
pub const MAXIMUM_EVENTS_PER_ANSWER: usize = 10_000;
/// Largest request body accepted on the developer API, in bytes. The media add route reads its
/// own body (see `media_ingest`).
pub const MAXIMUM_REQUEST_BYTES: usize = 256 * MEBIBYTE;
/// Largest request body a phone may send on the player listener, in bytes: a phone sends a name,
/// a line, a look's words or its page's report, never a file, so a megabyte is far above any of
/// them while a stranger on the network cannot make the host read hundreds.
pub const MAXIMUM_PLAYER_REQUEST_BYTES: usize = MEBIBYTE;
/// How long a signed media link a phone is given holds: the page's own
/// `df_playground::limits::MEDIA_LINK_LIFETIME_S`, which also decides when the page takes a newer
/// link, so the two cannot drift.
pub const MEDIA_LINK_LIFETIME: std::time::Duration =
    std::time::Duration::from_secs(df_playground::limits::MEDIA_LINK_LIFETIME_S);
/// Most notices or problems one answer carries; more are summarized as "and N more".
pub const MAXIMUM_LISTED_PROBLEMS: usize = 10_000;
/// Largest answer the command line reads, in bytes.
pub const MAXIMUM_RESPONSE_BYTES: usize = 256 * MEBIBYTE;
/// Most characters of an unexpected answer echoed in an error: enough for any answer a dev route
/// gives, so the whole of it is seen.
pub const MAXIMUM_ECHOED_ANSWER_CHARACTERS: usize = MEBIBYTE;
/// Bytes of a local file the command line reads, encodes and sends at a time when it uploads one:
/// a multiple of three, so every piece but the last encodes to base64 without padding. A size
/// that bounds memory per piece, not the file.
pub const UPLOAD_PIECE_BYTES: usize = 3 * 64 * KIBIBYTE;
/// Bytes a media add request carries besides the file's base64: the JSON braces, the two keys,
/// the name (with escapes) and whitespace. It is added to the largest file's base64 to give the
/// largest add request (`media_ingest`).
pub const UPLOAD_ENVELOPE_BYTES: u64 = 4 * KIBIBYTE as u64;
/// Pieces of an upload waiting for the thread that decodes them, `UPLOAD_PIECE_BYTES` each at
/// most; a full queue holds the sender back, so an upload in flight holds a few pieces, not the
/// file. A size that bounds memory per upload, not the file.
pub const UPLOAD_QUEUE_PIECES: usize = 4;
/// Bytes of a media file read and sent at a time: the most of a file the host holds for one
/// answer. A size that bounds memory per answer, not the file.
pub const SERVE_CHUNK_BYTES: u64 = 256 * KIBIBYTE as u64;
/// Largest compiled package file served, in bytes. It is streamed, never held whole, so this
/// bounds a response and not memory.
pub const MAXIMUM_PACKAGE_FILE_BYTES: u64 = GIBIBYTE;
/// Largest page, theme or fixture file read, in bytes. These are read whole (a fixture is parsed
/// into a tree several times its size), so the bound is what such a file is for, not what a disk
/// holds.
pub const MAXIMUM_ASSET_FILE_BYTES: u64 = GIBIBYTE;
/// Longest name of a fixture file, in bytes: the longest a common file system allows (an external
/// limit, not a dev cap).
pub const MAXIMUM_FIXTURE_NAME_LENGTH: usize = 255;
/// Most open pages remembered at once; a page silent for `FORGET_CLIENT_AFTER` is forgotten
/// first, so this bounds a flood of page names, not real pages.
pub const MAXIMUM_CLIENTS: usize = 1_024;
/// Longest name a page may give itself.
pub const MAXIMUM_CLIENT_NAME: usize = 256;
/// Longest `wait` and longest hold in a `cycle`, in milliseconds (a day).
pub const MAXIMUM_WAIT_MS: u64 = 86_400_000;
/// Most rounds a `cycle` runs.
pub const MAXIMUM_CYCLES: u32 = u32::MAX;
/// Most kind files read from the kind directory.
pub const MAXIMUM_KIND_FILES: usize = 4_096;
/// Largest kind file, in bytes.
pub const MAXIMUM_KIND_FILE_BYTES: u64 = 64 * MEBIBYTE as u64;
/// Most characters of an element's label the debugging view draws (the text maximum of a field).
pub const MAXIMUM_LABEL_CHARACTERS: usize = 65_536;
/// Most bytes of audit lines waiting for the terminal, each counted with
/// `ECHO_LINE_OVERHEAD_BYTES`. A terminal that stops accepting output fills this and then lines
/// are dropped and counted, so a blocked console costs memory up to this and nothing else.
pub const MAXIMUM_PENDING_ECHO_BYTES: usize = 256 * MEBIBYTE;
/// What a queued audit line costs besides its text: the string header, allocator slack and the
/// queue node.
pub const ECHO_LINE_OVERHEAD_BYTES: usize = 128;
/// Longest name of a key of the media upload envelope (`name`, `data_base64`), in bytes: the
/// envelope's own keys are this short (a protocol bound, not a dev cap).
pub const MAXIMUM_UPLOAD_KEY_BYTES: usize = 16;
/// Longest media name in the upload envelope, in bytes: a media name is at most 255 plain
/// characters, and the envelope may spell it with escapes.
pub const MAXIMUM_UPLOAD_NAME_BYTES: usize = 512;

// Tuning values, not caps: how often and how long, collected here so they are found together.

/// How often the host's clock moves travelling elements (about 30 times a second), while
/// something moves.
pub const TICK_INTERVAL: Duration = Duration::from_millis(33);
/// Longest step of travel the canvas takes: a longer gap between ticks (a stalled host) is cut to
/// this, and the clock records the stall. It is `df_table`'s `MAXIMUM_TICK_SECONDS` (0.25 s), which
/// that crate keeps private, so the two are kept equal by hand.
pub const TRAVEL_TICK_CUT: Duration = Duration::from_millis(250);
/// Longest a frame request is held waiting for a change before it is answered anyway.
pub const FRAME_WAIT: Duration = Duration::from_secs(25);
/// A page not heard from for this long is forgotten: it sends a sign of life every ten seconds,
/// so silence means it was closed.
pub const FORGET_CLIENT_AFTER: Duration = Duration::from_secs(45);
/// A phone not heard from for this long has lost its link (it reports every ten seconds); its
/// `CLIENT link state=quiet` line is written, and `state=heard` when it reports again.
pub const PHONE_QUIET_AFTER: Duration = Duration::from_secs(25);
/// How often the player listener's watch looks for phones gone quiet and pages gone, so their lines
/// are written while nothing else asks.
pub const CLIENT_WATCH_INTERVAL: Duration = Duration::from_secs(5);
/// How often the host reads the playground's files for their revision, so the pages, which learn of
/// a new theme, fixture or package from their frames, follow an edit within this. One read serves
/// every page.
pub const FILES_WATCH_INTERVAL: Duration = Duration::from_secs(2);
/// Most requests the player listener answers at once: a table of phones keeps a few each in
/// flight (the frame's long wait, its seat's view and pages, a picture or two), so this is far
/// above a table while a flood from the network cannot hold the host's workers.
pub const MAXIMUM_PLAYER_REQUESTS: usize = 64;
/// How long a window of the player listener's `PLAYER traffic` line covers: what phones cost the
/// network shows once a minute, not once a request.
pub const PLAYER_TRAFFIC_WINDOW: Duration = Duration::from_secs(60);
/// How long open connections get to finish after an interrupt.
pub const SHUTDOWN_GRACE: Duration = Duration::from_secs(3);
/// How long the connections cut off at the end of `SHUTDOWN_GRACE` get to end.
pub const SHUTDOWN_CUT: Duration = Duration::from_secs(1);
/// Deadline for connecting, sending and reading one answer on the command line. It covers the
/// longest job a command waits for (`media generate wait=true`, whose deadline is
/// `imagegen::DEFAULT_DEADLINE`, 15 minutes, plus its grace) with a wide margin.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(60 * 60);
/// Deadline for each sending step of a streamed upload on the command line: connecting, and
/// sending one piece. Every piece gets a fresh deadline, so a long upload is never cut off while
/// it keeps moving; this only notices a host that has stopped reading.
pub const STREAM_STEP_TIMEOUT: Duration = Duration::from_secs(10 * 60);
/// Deadline for the answer to a streamed upload, once the whole body is sent. It is one fixed
/// ceiling: the host answers only after it has stored the whole file (a large video is probed and
/// written first), and nothing arrives meanwhile that could reset a deadline. It matches
/// `REQUEST_TIMEOUT`, the wait for the answer to any other command.
pub const STREAM_ANSWER_TIMEOUT: Duration = REQUEST_TIMEOUT;
/// How long the echo writer waits for a line before it reports what it dropped.
pub const ECHO_NOTICE_AFTER: Duration = Duration::from_millis(500);
/// The page glides a turn over this long (`.figure` in `theme.css`, `CAMERA_GLIDE_MS` in the
/// playground), and `transform-origin` does not glide, so a pivot changed during a glide jumps.
pub const FIGURE_GLIDE_MS: u64 = 90;
/// How long after a change of an element's turn its pivot may not change: the glide and a margin
/// for the frame that carries it to the page.
pub const TURN_SETTLE: Duration = Duration::from_millis(150);
/// Most requests for a seat as a friend that wait for the host at once (approved, refused and
/// unread refusals count); a further one is refused `pending_full` until one is answered. Bounded
/// so a phone that keeps asking cannot grow the host's memory.
pub const MAXIMUM_PENDING_APPROVALS: usize = 64;
/// Most friend profiles the dev host's friends book keeps. Deliberately large.
pub const MAXIMUM_FRIEND_PROFILES: usize = 10_000;
/// Most heroes the dev host's hero library keeps. Deliberately large.
pub const MAXIMUM_HEROES: usize = 100_000;
/// Most lines a seat's inbox keeps for a runner that has not taken them; the oldest are forgotten
/// first. Deliberately large.
pub const MAXIMUM_INBOX_LINES: usize = 1_000;
/// Most lines a seat's answers are kept for by their draft id, so a retry is answered as before;
/// the oldest are forgotten first.
pub const MAXIMUM_SAID_IDS: usize = 1_000;
/// Most places designed in play the world keeps to go back to; the oldest are forgotten first.
/// Deliberately large.
pub const MAXIMUM_KEPT_PLACES: usize = 1_000;
/// Most lines the table heard that the phones' story keeps; the oldest are forgotten first.
pub const MAXIMUM_STORY_LINES: usize = 10_000;
/// How long a seat may stay away during play before its player counts as having left the game
/// (`seat::presence`): ten minutes. Its pending roll and unanswered asks are withdrawn then; the
/// seat stays reserved, and the player comes back by returning. The shorter `AWAY_AFTER_MS` only
/// marks a seat away.
pub const LEAVE_AFTER: Duration = Duration::from_secs(10 * 60);
/// The longest a runner may wait for a seat's next line in one call.
pub const LONGEST_INBOX_WAIT: Duration = Duration::from_secs(60 * 60);
/// The most bytes all the files of a release package may have together: the production host
/// holds them in memory (`playground::package`).
pub const MAXIMUM_RELEASE_PACKAGE_BYTES: u64 = 128 * 1024 * 1024;
/// The most connections the player listener has open at once; a connection past it waits to be
/// accepted until one ends. It bounds the sockets and the tasks the listener holds.
pub const MAXIMUM_PLAYER_CONNECTIONS: usize = 1_024;
/// The most connections a placed host's control listener has open at once: the portal's one
/// caller and the supervisor's probe, with room for a retry.
pub const MAXIMUM_CONTROL_CONNECTIONS: usize = 16;
/// Most request tasks (seat actions, transcriptions, looks) the host runs on tasks of their own at
/// once (`blocking::OwnedWork`); one more is refused, not queued.
pub const MAXIMUM_OWNED_TASKS: usize = 256;
/// How long a connection may take to send the head of a request before the listener closes it and
/// frees its slot.
pub const PLAYER_HEADER_READ_TIMEOUT: Duration = Duration::from_secs(10);
/// How long an answer of the player listener may sit unwritten because the peer does not read it
/// before the connection is closed and its slot freed.
pub const PLAYER_WRITE_STALL_TIMEOUT: Duration = Duration::from_secs(30);
/// The most bytes one file of a release package (a client file or a fixture) may have: the
/// production host holds each verified file in memory (`playground::package`).
pub const MAXIMUM_RELEASE_PACKAGE_FILE_BYTES: u64 = 64 * 1024 * 1024;
/// The most bytes a release package's manifest (`playground::package`) may have.
pub const MAXIMUM_PACKAGE_MANIFEST_BYTES: u64 = 64 * 1024;
