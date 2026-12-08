//! The battle dev host's sizes, counts and bounds, in one place.

/// One rules square: five feet (SRD 5.2.1 Playing on a Grid), in metres.
pub const SQUARE_M: f32 = 1.524;
/// Headroom a square needs above its floor to count as open: a Medium creature standing.
pub const CLEARANCE_M: f32 = 1.5;
/// Width of the height bins the floor's surfaces are counted in when the main floor is found.
pub const FLOOR_BIN_M: f32 = 0.25;
/// A surface within this height of the main floor belongs to it (a gently uneven floor).
pub const FLOOR_BAND_M: f32 = 0.3;
/// The share of a square's area that must be main floor for the square to be open, in percent.
pub const OPEN_SHARE_PERCENT: u32 = 70;
/// Most squares along each side of a battlefield: 200 feet, a wide fight that one overhead view
/// still shows. The rules accept up to 128.
pub const MAXIMUM_SIDE_SQUARES: u16 = 40;
/// Largest level file the host reads into memory to send, in bytes (a dev bound).
pub const MAXIMUM_LEVEL_FILE_BYTES: u64 = 512 * 1024 * 1024;
/// Most path segments in a level file address (`0_0/means_l.webp` has two).
pub const MAXIMUM_FILE_SEGMENTS: usize = 4;
/// Feed events the page is sent: the newest, about a dozen lines of reading.
pub const FEED_LINES: usize = 12;
/// How many points a line of sight or cover trace samples per square it crosses.
pub const SIGHT_SAMPLES_PER_SQUARE: f64 = 8.0;
