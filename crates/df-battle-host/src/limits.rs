//! The battle dev host's sizes, counts and bounds, in one place.

/// One rules square: five feet (SRD 5.2.1 Playing on a Grid), in metres.
pub const SQUARE_M: f32 = 1.524;
/// Headroom a square needs above its floor to count as open: a Medium creature standing.
pub const CLEARANCE_M: f32 = 1.5;
/// Width of the height bins the floor's surfaces are counted in when the main floor is found.
pub const FLOOR_BIN_M: f32 = 0.25;
/// A surface within this height of the main floor belongs to it (a gently uneven floor).
pub const FLOOR_BAND_M: f32 = 0.3;
/// Squares whose floors differ by more than this are not joined when the battlefield's extent is
/// found: the highest rise a creature climbs without a check, `climb_max_m` in `data/movement.lua`
/// (a test keeps the two equal; the floor is fitted before the rules run).
pub const LINKED_RISE_M: f32 = 1.5;
/// A height change of up to this keeps two floors on one level (the `levels=` count in the log).
pub const STEP_M: f32 = 0.3;
/// Body height between two squares, above the higher floor: solid voxels from here...
pub const BODY_LOW_M: f32 = 0.3;
/// ...up to here make a wall (planning/battle-lua.md "Floor heights, walls and pathing").
pub const BODY_HIGH_M: f32 = 1.8;
/// The finest spacing of the points a wall test samples, in metres (fine voxels are sampled at
/// this spacing rather than per cell).
pub const MINIMUM_WALL_STEP_M: f32 = 0.05;
/// The share of a square's area that must be main floor for the square to be open, in percent.
pub const OPEN_SHARE_PERCENT: u32 = 70;
/// Most squares along each side of a battlefield: 200 feet, a wide fight that one overhead view
/// still shows. The rules accept up to 128.
pub const MAXIMUM_SIDE_SQUARES: u16 = 40;
/// Squares along each side of a battlefield fitted to a voxel floor when its scene sets no size:
/// 120 feet, a place and its surroundings that one table view shows well.
pub const BATTLEFIELD_SIDE_SQUARES: u16 = 24;
/// A square's structure score is the floor relief around it (the highest less the lowest floor
/// surface over it and its eight neighbours), counted up to this many metres: walls, rubble and
/// steps score, open meadow does not.
pub const STRUCTURE_RELIEF_CAP_M: f32 = 3.0;
/// The structure score of a square with less than half its area scanned: the battlefield keeps
/// off the scan's ragged edge.
pub const UNSCANNED_SQUARE_SCORE: f32 = -3.0;
/// A battlefield window is chosen among those with at least this share of open squares, in
/// percent, when any has it.
pub const MINIMUM_FIELD_OPEN_PERCENT: u32 = 50;
/// How many offsets within one square are tried along each axis to line the squares up with the
/// floor's walls and steps (the offset leaving the most squares open wins).
pub const ALIGNMENT_OFFSETS: u16 = 6;
/// A floor surface point within this height of a square's floor drapes its grid lines (rubble and
/// slopes within the square); surfaces farther off are walls, crates or a lower level.
pub const DRAPE_BAND_M: f32 = 0.6;
/// Largest level file the host reads into memory to send, in bytes (a dev bound).
pub const MAXIMUM_LEVEL_FILE_BYTES: u64 = 512 * 1024 * 1024;
/// Most path segments in a level file address (`0_0/means_l.webp` has two).
pub const MAXIMUM_FILE_SEGMENTS: usize = 4;
/// Reading window for the page. A turn spanning its start is included in full.
pub const FEED_LINES: usize = 12;
/// The most of a running hold (dice, walks, a caption) a pause gives back: the page shows what a
/// tick holds for this long after the host starts the hold at most (its next state read, and the
/// walk or roll it plays first), so a pause in that gap must not cost the page any of it
/// (`crate::dice::HoldClock`).
pub const HOLD_PAGE_LAG_MS: u64 = 2_000;
/// How many points a line of sight or cover trace samples per square it crosses (grids without
/// voxels).
pub const SIGHT_SAMPLES_PER_SQUARE: f64 = 8.0;
/// Eye and target height above the floor for the rules' 2D sight and cover calls, in metres.
pub const STANDING_EYE_M: f32 = 1.5;
/// A creature's eye height as a share of its figure's height (planning/battle-lua.md, "Line of
/// fire").
pub const EYE_SHARE: f32 = 0.75;
/// The spacing of the points a sight line samples through the voxels, at least, in metres.
pub const SIGHT_STEP_M: f32 = 0.1;
/// How far a corner of a square is drawn in toward its middle for a cover line, as a share of the
/// square: a line to a corner touching a wall beside it is not blocked by that wall alone.
pub const CORNER_INSET_SHARE: f32 = 0.1;
/// Largest replay file the host reads back in, in bytes (a dev bound: a long fight with a
/// checkpoint at every turn start is a few megabytes).
pub const MAXIMUM_REPLAY_FILE_BYTES: u64 = 256 * 1024 * 1024;
/// Most saved replays the replay list names, newest first.
pub const MAXIMUM_LISTED_REPLAYS: usize = 200;
/// Longest replay id accepted in an address.
pub const MAXIMUM_REPLAY_ID_CHARS: usize = 96;
/// Most characters of a recorded and a re-simulated value a divergence report shows.
pub const MAXIMUM_DIVERGENCE_TEXT_CHARS: usize = 400;
/// Most ticks a live step plays while waiting for the next combatant's turn.
pub const MAXIMUM_TICKS_PER_TURN: u32 = 200;
/// Feed lines a phone is sent while another creature acts.
pub const HAND_FEED_LINES: usize = 8;
/// Squares the phone's move map shows beyond the squares the hero may reach, on each side.
pub const HAND_MAP_MARGIN_SQUARES: u16 = 1;
/// Squares the phone's move map always shows around the hero, so nearby foes stay in view while
/// its movement runs out.
pub const HAND_MAP_RADIUS_SQUARES: u16 = 4;
/// A grid at most this many squares each way shows whole on the phone's move map.
pub const HAND_MAP_WHOLE_SQUARES: u16 = 12;
