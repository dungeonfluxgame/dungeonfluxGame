//! Finite encoded-container inspection; no pixel, video-bitstream or audio playback decoding.

use std::fmt;

use crate::output_fetch::is_bounded_image_size;

/// The most chunks, boxes, table entries or frames one container may hold: a bound on inspection
/// work against a hostile file, far above any provider output (65,536 frames is 36 minutes at
/// 30 frames per second).
const MAXIMUM_CONTAINER_ENTRIES: usize = 65_536;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaContainerCause {
    Malformed,
    Unsupported,
    Bounds,
    Dimensions,
    Timebase,
    SampleRange,
    /// The blocking inspection job ended without a result, so the bytes were not judged.
    Interrupted,
}

impl fmt::Display for MediaContainerCause {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Malformed => "the media container is malformed",
            Self::Unsupported => "the media container is not supported",
            Self::Bounds => "the media container breaks an inspection bound",
            Self::Dimensions => "the media has unusable dimensions",
            Self::Timebase => "the media has an unusable timebase",
            Self::SampleRange => "the media has an unusable sample range",
            Self::Interrupted => "the media inspection ended without a result",
        })
    }
}

impl std::error::Error for MediaContainerCause {}

/// Encoded media failed inspection; the cause says why.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MediaContainerError {
    pub cause: MediaContainerCause,
}

impl fmt::Display for MediaContainerError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.cause.fmt(formatter)
    }
}

impl std::error::Error for MediaContainerError {}

/// Actual container clock; values are never copied from requested duration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MediaTimebase {
    pub ticks: u64,
    pub ticks_per_second: u32,
}

impl MediaTimebase {
    pub fn milliseconds_ceil(self) -> Result<u128, MediaContainerError> {
        if self.ticks_per_second == 0 {
            return Err(MediaContainerError {
                cause: MediaContainerCause::Timebase,
            });
        }
        let numerator = u128::from(self.ticks) * 1000;
        Ok(numerator.div_ceil(u128::from(self.ticks_per_second)))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EncodedMediaFacts {
    Png {
        width: u32,
        height: u32,
    },
    Mp4 {
        width: u32,
        height: u32,
        frames: u64,
        timebase: MediaTimebase,
    },
    PcmWave {
        sample_rate: u32,
        channels: u16,
        bits_per_sample: u16,
        frames: u64,
        timebase: MediaTimebase,
    },
}

fn bytes(data: &[u8], start: usize, length: usize) -> Result<&[u8], MediaContainerCause> {
    data.get(
        start
            ..start
                .checked_add(length)
                .ok_or(MediaContainerCause::Bounds)?,
    )
    .ok_or(MediaContainerCause::Malformed)
}

fn be32(data: &[u8], offset: usize) -> Result<u32, MediaContainerCause> {
    Ok(u32::from_be_bytes(
        bytes(data, offset, 4)?
            .try_into()
            .map_err(|_| MediaContainerCause::Malformed)?,
    ))
}

fn be64(data: &[u8], offset: usize) -> Result<u64, MediaContainerCause> {
    Ok(u64::from_be_bytes(
        bytes(data, offset, 8)?
            .try_into()
            .map_err(|_| MediaContainerCause::Malformed)?,
    ))
}

fn le16(data: &[u8], offset: usize) -> Result<u16, MediaContainerCause> {
    Ok(u16::from_le_bytes(
        bytes(data, offset, 2)?
            .try_into()
            .map_err(|_| MediaContainerCause::Malformed)?,
    ))
}

fn le32(data: &[u8], offset: usize) -> Result<u32, MediaContainerCause> {
    Ok(u32::from_le_bytes(
        bytes(data, offset, 4)?
            .try_into()
            .map_err(|_| MediaContainerCause::Malformed)?,
    ))
}

fn dimensions(width: u32, height: u32) -> Result<(), MediaContainerCause> {
    if !is_bounded_image_size(width, height) {
        return Err(MediaContainerCause::Dimensions);
    }
    Ok(())
}

/// Byte-indexed remainders for the reflected CRC-32 polynomial used by PNG chunks.
const CRC32_TABLE: [u32; 256] = crc32_table();

const fn crc32_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut index = 0;
    while index < 256 {
        let mut crc = index as u32;
        let mut bit = 0;
        while bit < 8 {
            crc = if crc & 1 == 1 {
                0xedb8_8320 ^ (crc >> 1)
            } else {
                crc >> 1
            };
            bit += 1;
        }
        table[index] = crc;
        index += 1;
    }
    table
}

/// Table-driven CRC-32: one lookup per byte keeps 16 MiB image inspection off the bitwise loop.
fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for byte in data {
        // The index is the low byte of `crc` XOR the input byte, so it is always below 256.
        crc = CRC32_TABLE[usize::from((crc as u8) ^ *byte)] ^ (crc >> 8);
    }
    !crc
}

pub(crate) fn inspect_png(data: &[u8]) -> Result<EncodedMediaFacts, MediaContainerCause> {
    if bytes(data, 0, 8)? != b"\x89PNG\r\n\x1a\n" {
        return Err(MediaContainerCause::Malformed);
    }
    let mut position = 8usize;
    let mut size = None;
    let mut image_data = 0usize;
    let mut data_ended = false;
    for count in 0..MAXIMUM_CONTAINER_ENTRIES {
        let length =
            usize::try_from(be32(data, position)?).map_err(|_| MediaContainerCause::Bounds)?;
        let kind = bytes(data, position + 4, 4)?;
        if !kind.iter().all(u8::is_ascii_alphabetic) || kind[2].is_ascii_lowercase() {
            return Err(MediaContainerCause::Malformed);
        }
        let chunk = bytes(data, position + 8, length)?;
        let crc_offset = position
            .checked_add(8)
            .and_then(|v| v.checked_add(length))
            .ok_or(MediaContainerCause::Bounds)?;
        if crc32(bytes(data, position + 4, length + 4)?) != be32(data, crc_offset)? {
            return Err(MediaContainerCause::Malformed);
        }
        position = crc_offset
            .checked_add(4)
            .ok_or(MediaContainerCause::Bounds)?;
        match kind {
            b"IHDR" => {
                if count != 0 || size.is_some() || length != 13 {
                    return Err(MediaContainerCause::Malformed);
                }
                let width = be32(chunk, 0)?;
                let height = be32(chunk, 4)?;
                dimensions(width, height)?;
                if !matches!(chunk[8], 8 | 16)
                    || !matches!(chunk[9], 0 | 2 | 4 | 6)
                    || chunk[10] != 0
                    || chunk[11] != 0
                    || chunk[12] != 0
                {
                    return Err(MediaContainerCause::Unsupported);
                }
                size = Some((width, height));
            }
            b"IDAT" => {
                if size.is_none() || data_ended {
                    return Err(MediaContainerCause::Malformed);
                }
                image_data = image_data
                    .checked_add(length)
                    .ok_or(MediaContainerCause::Bounds)?;
            }
            b"IEND" => {
                if length != 0 || image_data == 0 || position != data.len() {
                    return Err(MediaContainerCause::Malformed);
                }
                let (width, height) = size.ok_or(MediaContainerCause::Malformed)?;
                return Ok(EncodedMediaFacts::Png { width, height });
            }
            b"acTL" | b"fcTL" | b"fdAT" => return Err(MediaContainerCause::Unsupported),
            _ => {
                if kind[0].is_ascii_uppercase() {
                    return Err(MediaContainerCause::Unsupported);
                }
                if image_data > 0 {
                    data_ended = true;
                }
            }
        }
    }
    Err(MediaContainerCause::Bounds)
}

/// Runs the PNG chunk scan on tokio's blocking pool. Its CRC pass is linear in the image size
/// (up to 16 MiB), so it must not hold an async worker. The bytes move into the job and come
/// back with the facts, so nothing is copied. The caller's await owns the handle; once the
/// job starts it runs to completion, which is bounded and touches no sockets or game state.
pub async fn inspect_png_off_worker(
    bytes: Vec<u8>,
) -> Result<(Vec<u8>, EncodedMediaFacts), MediaContainerError> {
    match tokio::task::spawn_blocking(move || {
        let facts = inspect_png(&bytes)?;
        Ok((bytes, facts))
    })
    .await
    {
        Ok(result) => result.map_err(|cause| MediaContainerError { cause }),
        // A panic in the scan is a bug in this module, so it propagates instead of becoming a
        // refusal of the provider's output.
        Err(error) if error.is_panic() => std::panic::resume_unwind(error.into_panic()),
        // Only runtime shutdown cancels a blocking job, so the bytes were never judged.
        Err(_) => Err(MediaContainerError {
            cause: MediaContainerCause::Interrupted,
        }),
    }
}

pub(crate) fn inspect_wave(data: &[u8]) -> Result<EncodedMediaFacts, MediaContainerCause> {
    if bytes(data, 0, 4)? != b"RIFF"
        || bytes(data, 8, 4)? != b"WAVE"
        || u64::from(le32(data, 4)?) + 8 != data.len() as u64
    {
        return Err(MediaContainerCause::Malformed);
    }
    let mut position = 12usize;
    let mut format = None;
    let mut data_length = None;
    let mut chunks = 0usize;
    while position < data.len() {
        chunks += 1;
        if chunks > MAXIMUM_CONTAINER_ENTRIES {
            return Err(MediaContainerCause::Bounds);
        }
        let kind = bytes(data, position, 4)?;
        let length =
            usize::try_from(le32(data, position + 4)?).map_err(|_| MediaContainerCause::Bounds)?;
        let chunk = bytes(data, position + 8, length)?;
        match kind {
            b"fmt " => {
                if format.is_some() || length != 16 || le16(chunk, 0)? != 1 {
                    return Err(MediaContainerCause::Unsupported);
                }
                let channels = le16(chunk, 2)?;
                let rate = le32(chunk, 4)?;
                let byte_rate = le32(chunk, 8)?;
                let alignment = le16(chunk, 12)?;
                let bits = le16(chunk, 14)?;
                if !matches!(channels, 1 | 2)
                    || !(8000..=192000).contains(&rate)
                    || !matches!(bits, 8 | 16 | 24 | 32)
                    || alignment != channels * (bits / 8)
                    || byte_rate
                        != rate
                            .checked_mul(u32::from(alignment))
                            .ok_or(MediaContainerCause::Bounds)?
                {
                    return Err(MediaContainerCause::Timebase);
                }
                format = Some((channels, rate, bits, alignment));
            }
            b"data" => {
                if data_length.is_some() || format.is_none() || length == 0 {
                    return Err(MediaContainerCause::Malformed);
                }
                data_length = Some(length);
            }
            b"JUNK" | b"LIST" => {}
            _ => return Err(MediaContainerCause::Unsupported),
        }
        position = position
            .checked_add(8)
            .and_then(|v| v.checked_add(length))
            .ok_or(MediaContainerCause::Bounds)?;
        if length % 2 != 0 {
            if bytes(data, position, 1)? != [0] {
                return Err(MediaContainerCause::Malformed);
            }
            position += 1;
        }
    }
    let (channels, sample_rate, bits_per_sample, alignment) =
        format.ok_or(MediaContainerCause::Malformed)?;
    let length = data_length.ok_or(MediaContainerCause::Malformed)?;
    if position != data.len() || length % usize::from(alignment) != 0 {
        return Err(MediaContainerCause::Malformed);
    }
    let frames =
        u64::try_from(length / usize::from(alignment)).map_err(|_| MediaContainerCause::Bounds)?;
    Ok(EncodedMediaFacts::PcmWave {
        sample_rate,
        channels,
        bits_per_sample,
        frames,
        timebase: MediaTimebase {
            ticks: frames,
            ticks_per_second: sample_rate,
        },
    })
}

struct IsoBox<'a> {
    kind: &'a [u8],
    payload: &'a [u8],
    start: usize,
    end: usize,
}

fn boxes(data: &[u8], absolute: usize) -> Result<Vec<IsoBox<'_>>, MediaContainerCause> {
    let mut found = Vec::new();
    let mut position = 0usize;
    while position < data.len() {
        if found.len() == MAXIMUM_CONTAINER_ENTRIES {
            return Err(MediaContainerCause::Bounds);
        }
        let short = be32(data, position)?;
        let kind = bytes(data, position + 4, 4)?;
        let (length, header) = match short {
            0 => return Err(MediaContainerCause::Unsupported),
            1 => (
                usize::try_from(be64(data, position + 8)?)
                    .map_err(|_| MediaContainerCause::Bounds)?,
                16,
            ),
            v => (
                usize::try_from(v).map_err(|_| MediaContainerCause::Bounds)?,
                8,
            ),
        };
        if length < header {
            return Err(MediaContainerCause::Malformed);
        }
        let end = position
            .checked_add(length)
            .ok_or(MediaContainerCause::Bounds)?;
        let payload = bytes(data, position + header, length - header)?;
        found.push(IsoBox {
            kind,
            payload,
            start: absolute
                .checked_add(position + header)
                .ok_or(MediaContainerCause::Bounds)?,
            end: absolute
                .checked_add(end)
                .ok_or(MediaContainerCause::Bounds)?,
        });
        position = end;
    }
    Ok(found)
}

fn one<'a, 'b>(
    children: &'b [IsoBox<'a>],
    kind: &[u8],
) -> Result<&'b IsoBox<'a>, MediaContainerCause> {
    let mut selected = children.iter().filter(|child| child.kind == kind);
    let value = selected.next().ok_or(MediaContainerCause::Malformed)?;
    if selected.next().is_some() {
        return Err(MediaContainerCause::Malformed);
    }
    Ok(value)
}

fn only(children: &[IsoBox<'_>], allowed: &[&[u8]]) -> Result<(), MediaContainerCause> {
    if children.iter().any(|child| !allowed.contains(&child.kind)) {
        return Err(MediaContainerCause::Unsupported);
    }
    Ok(())
}

fn full_zero(data: &[u8]) -> Result<(), MediaContainerCause> {
    if bytes(data, 0, 4)? != [0, 0, 0, 0] {
        return Err(MediaContainerCause::Unsupported);
    }
    Ok(())
}

/// Whether an MP4 may carry an audio track beside its one video track.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mp4Audio {
    /// One H.264 video track and nothing else.
    Refused,
    /// One H.264 video track and at most one AAC audio track (Seedance's clips).
    Allowed,
}

/// The kind of one checked track.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TrackKind {
    Video,
    Audio,
}

/// One H.264 video track and nothing else: its facts.
pub(crate) fn inspect_mp4(data: &[u8]) -> Result<EncodedMediaFacts, MediaContainerCause> {
    inspect_mp4_tracks(data, Mp4Audio::Refused).map(|(facts, _)| facts)
}

/// One H.264 video track, and one AAC audio track when `audio` allows it: the video's facts and
/// whether the audio track is there.
pub(crate) fn inspect_mp4_tracks(
    data: &[u8],
    audio: Mp4Audio,
) -> Result<(EncodedMediaFacts, bool), MediaContainerCause> {
    let top = boxes(data, 0)?;
    // `udta` at the top level is user metadata (the provider's clips carry one); it has no media,
    // so it is allowed beside the boxes that do. Every sample and track is still checked below.
    only(&top, &[b"ftyp", b"moov", b"mdat", b"free", b"udta"])?;
    let file_type = one(&top, b"ftyp")?.payload;
    if file_type.len() < 8
        || file_type.len() % 4 != 0
        || ![b"isom".as_slice(), b"iso2", b"avc1", b"mp41", b"mp42"]
            .contains(&bytes(file_type, 0, 4)?)
    {
        return Err(MediaContainerCause::Unsupported);
    }
    let movie = one(&top, b"moov")?;
    let media = one(&top, b"mdat")?;
    if media.payload.is_empty() {
        return Err(MediaContainerCause::Malformed);
    }
    let movie_children = boxes(movie.payload, movie.start)?;
    only(&movie_children, &[b"mvhd", b"trak", b"udta"])?;
    let movie_header = one(&movie_children, b"mvhd")?.payload;
    let movie_time = match bytes(movie_header, 0, 4)? {
        [0, 0, 0, 0] if movie_header.len() == 100 => MediaTimebase {
            ticks: u64::from(be32(movie_header, 16)?),
            ticks_per_second: be32(movie_header, 12)?,
        },
        [1, 0, 0, 0] if movie_header.len() == 112 => MediaTimebase {
            ticks: be64(movie_header, 24)?,
            ticks_per_second: be32(movie_header, 20)?,
        },
        _ => return Err(MediaContainerCause::Unsupported),
    };
    if movie_time.ticks == 0 || movie_time.ticks_per_second == 0 {
        return Err(MediaContainerCause::Timebase);
    }
    let tracks: Vec<&IsoBox<'_>> = movie_children
        .iter()
        .filter(|child| child.kind == b"trak")
        .collect();
    let most_tracks = match audio {
        Mp4Audio::Refused => 1,
        Mp4Audio::Allowed => 2,
    };
    if tracks.is_empty() || tracks.len() > most_tracks {
        return Err(MediaContainerCause::Malformed);
    }
    let mut video = None;
    let mut sound = false;
    let mut longest = 0u64;
    for track in tracks {
        let (facts, duration) = inspect_track(track, movie_time, media)?;
        longest = longest.max(duration);
        match facts {
            Some(_) if video.is_some() => return Err(MediaContainerCause::Malformed),
            Some(facts) => video = Some(facts),
            None if sound => return Err(MediaContainerCause::Malformed),
            None => sound = true,
        }
    }
    let facts = video.ok_or(MediaContainerCause::Unsupported)?;
    if longest != movie_time.ticks {
        return Err(MediaContainerCause::Timebase);
    }
    Ok((facts, sound))
}

/// Checks one track: its facts for video (`None` for audio) and its duration in movie ticks.
fn inspect_track(
    track: &IsoBox<'_>,
    movie_time: MediaTimebase,
    media: &IsoBox<'_>,
) -> Result<(Option<EncodedMediaFacts>, u64), MediaContainerCause> {
    let track_children = boxes(track.payload, track.start)?;
    only(&track_children, &[b"tkhd", b"edts", b"mdia"])?;
    // An edit list may only start the track at its beginning (or be empty): a shifted start would
    // move the clip's frames against the clock the adapter checks, so any other list is refused.
    let mut edit_start = 0u64;
    for edit in track_children.iter().filter(|child| child.kind == b"edts") {
        let edits = boxes(edit.payload, edit.start)?;
        only(&edits, &[b"elst"])?;
        let list = one(&edits, b"elst")?.payload;
        let count = u32::from_be_bytes(
            bytes(list, 4, 4)?
                .try_into()
                .map_err(|_| MediaContainerCause::Malformed)?,
        );
        // One entry at normal speed: its media time is the encoder's composition offset, which
        // only moves the first presented frame, so it is accepted; a changed rate is not.
        if bytes(list, 0, 1)? != [0] || count != 1 || list.len() != 8 + 12 {
            return Err(MediaContainerCause::Unsupported);
        }
        let entry = &list[8..20];
        let media_time = i32::from_be_bytes([entry[4], entry[5], entry[6], entry[7]]);
        let rate = [entry[8], entry[9], entry[10], entry[11]];
        if media_time < -1 || rate != [0, 1, 0, 0] {
            return Err(MediaContainerCause::Unsupported);
        }
        edit_start = u64::try_from(media_time).unwrap_or(0);
    }
    let header = one(&track_children, b"tkhd")?.payload;
    let (matrix_offset, width_offset) = match bytes(header, 0, 1)? {
        [0] if header.len() == 84 => (40, 76),
        [1] if header.len() == 96 => (52, 88),
        _ => return Err(MediaContainerCause::Unsupported),
    };
    let matrix = [65536u32, 0, 0, 0, 65536, 0, 0, 0, 0x4000_0000];
    for (index, expected) in matrix.into_iter().enumerate() {
        if be32(header, matrix_offset + index * 4)? != expected {
            return Err(MediaContainerCause::Unsupported);
        }
    }
    let width_fixed = be32(header, width_offset)?;
    let height_fixed = be32(header, width_offset + 4)?;
    if width_fixed & 0xffff != 0 || height_fixed & 0xffff != 0 {
        return Err(MediaContainerCause::Dimensions);
    }
    let width = width_fixed >> 16;
    let height = height_fixed >> 16;
    let mdia = one(&track_children, b"mdia")?;
    let mdia_children = boxes(mdia.payload, mdia.start)?;
    only(&mdia_children, &[b"mdhd", b"hdlr", b"minf"])?;
    let timing = one(&mdia_children, b"mdhd")?.payload;
    let timebase = match bytes(timing, 0, 4)? {
        [0, 0, 0, 0] if timing.len() == 24 => MediaTimebase {
            ticks: u64::from(be32(timing, 16)?),
            ticks_per_second: be32(timing, 12)?,
        },
        [1, 0, 0, 0] if timing.len() == 36 => MediaTimebase {
            ticks: be64(timing, 24)?,
            ticks_per_second: be32(timing, 20)?,
        },
        _ => return Err(MediaContainerCause::Unsupported),
    };
    if timebase.ticks == 0 || timebase.ticks_per_second == 0 {
        return Err(MediaContainerCause::Timebase);
    }
    let track_duration = if header[0] == 0 {
        u64::from(be32(header, 20)?)
    } else {
        be64(header, 28)?
    };
    // Encoders round each duration to its own timescale, so the track's duration in movie ticks
    // and its media clock agree to within two milliseconds; the longest track's duration must
    // match the movie's exactly (checked by the caller). The media clock is either the whole
    // media or the part after the edit's start, which trims AAC's encoder priming.
    let track_scaled = u128::from(track_duration) * u128::from(timebase.ticks_per_second);
    let tolerance =
        2 * u128::from(movie_time.ticks_per_second) * u128::from(timebase.ticks_per_second) / 1000;
    let agrees = |media_ticks: u64| {
        let media_scaled = u128::from(media_ticks) * u128::from(movie_time.ticks_per_second);
        track_scaled.abs_diff(media_scaled) <= tolerance
    };
    if track_duration > movie_time.ticks
        || edit_start >= timebase.ticks
        || !(agrees(timebase.ticks) || agrees(timebase.ticks - edit_start))
    {
        return Err(MediaContainerCause::Timebase);
    }
    let handler = one(&mdia_children, b"hdlr")?.payload;
    full_zero(handler)?;
    let kind = match bytes(handler, 8, 4)? {
        b"vide" => TrackKind::Video,
        b"soun" => TrackKind::Audio,
        _ => return Err(MediaContainerCause::Unsupported),
    };
    let minf = one(&mdia_children, b"minf")?;
    let minf_children = boxes(minf.payload, minf.start)?;
    match kind {
        TrackKind::Video => {
            only(&minf_children, &[b"vmhd", b"dinf", b"stbl"])?;
            let vmhd = one(&minf_children, b"vmhd")?.payload;
            if vmhd.len() != 12 || bytes(vmhd, 0, 4)? != [0, 0, 0, 1] {
                return Err(MediaContainerCause::Unsupported);
            }
        }
        TrackKind::Audio => {
            only(&minf_children, &[b"smhd", b"dinf", b"stbl"])?;
            let smhd = one(&minf_children, b"smhd")?.payload;
            full_zero(smhd)?;
            if smhd.len() != 8 {
                return Err(MediaContainerCause::Unsupported);
            }
        }
    }
    let dinf = one(&minf_children, b"dinf")?;
    let dinf_children = boxes(dinf.payload, dinf.start)?;
    only(&dinf_children, &[b"dref"])?;
    let dref = one(&dinf_children, b"dref")?;
    full_zero(dref.payload)?;
    if be32(dref.payload, 4)? != 1 {
        return Err(MediaContainerCause::Unsupported);
    }
    let refs = boxes(
        bytes(dref.payload, 8, dref.payload.len().saturating_sub(8))?,
        dref.start + 8,
    )?;
    let reference = one(&refs, b"url ")?;
    if refs.len() != 1 || reference.payload != [0, 0, 0, 1] {
        return Err(MediaContainerCause::Unsupported);
    }
    let stbl = one(&minf_children, b"stbl")?;
    let tables = boxes(stbl.payload, stbl.start)?;
    match kind {
        TrackKind::Video => only(
            &tables,
            &[
                b"stsd", b"stts", b"stsc", b"stsz", b"stco", b"co64", b"stss", b"ctts",
            ],
        )?,
        // AAC's priming and roll groups (`sgpd`, `sbgp`) name no bytes of the file.
        TrackKind::Audio => only(
            &tables,
            &[
                b"stsd", b"stts", b"stsc", b"stsz", b"stco", b"co64", b"sgpd", b"sbgp",
            ],
        )?,
    }
    if kind == TrackKind::Audio {
        if width != 0 || height != 0 {
            return Err(MediaContainerCause::Dimensions);
        }
        inspect_aac_description(&tables)?;
        sample_count(&tables, media, timebase)?;
        return Ok((None, track_duration));
    }
    dimensions(width, height)?;
    let description = one(&tables, b"stsd")?;
    full_zero(description.payload)?;
    if be32(description.payload, 4)? != 1 {
        return Err(MediaContainerCause::Unsupported);
    }
    let entries = boxes(
        bytes(
            description.payload,
            8,
            description.payload.len().saturating_sub(8),
        )?,
        description.start + 8,
    )?;
    let codec = one(&entries, b"avc1")?;
    if entries.len() != 1
        || codec.payload.len() < 78
        || bytes(codec.payload, 0, 6)? != [0; 6]
        || bytes(codec.payload, 6, 2)? != [0, 1]
        || u32::from(u16::from_be_bytes(
            bytes(codec.payload, 24, 2)?
                .try_into()
                .map_err(|_| MediaContainerCause::Malformed)?,
        )) != width
        || u32::from(u16::from_be_bytes(
            bytes(codec.payload, 26, 2)?
                .try_into()
                .map_err(|_| MediaContainerCause::Malformed)?,
        )) != height
    {
        return Err(MediaContainerCause::Dimensions);
    }
    let codec_children = boxes(
        bytes(codec.payload, 78, codec.payload.len() - 78)?,
        codec.start + 78,
    )?;
    only(&codec_children, &[b"avcC", b"btrt", b"pasp", b"colr"])?;
    let configuration = one(&codec_children, b"avcC")?.payload;
    validate_avcc(configuration)?;
    if codec_children.iter().any(|c| {
        c.kind == b"colr"
            && !((c.payload.len() == 11 && c.payload.starts_with(b"nclx"))
                || (c.payload.len() == 10 && c.payload.starts_with(b"nclc")))
    }) {
        return Err(MediaContainerCause::Unsupported);
    }
    if codec_children.iter().any(|c| {
        c.kind == b"pasp"
            && (c.payload.len() != 8 || be32(c.payload, 0).ok() != be32(c.payload, 4).ok())
    }) {
        return Err(MediaContainerCause::Unsupported);
    }
    let frames = sample_count(&tables, media, timebase)?;
    Ok((
        Some(EncodedMediaFacts::Mp4 {
            width,
            height,
            frames: frames as u64,
            timebase,
        }),
        track_duration,
    ))
}

/// Checks a track's sample tables against `media` (the `mdat` box) and its clock: every sample
/// sized, timed and inside the media, chunks in order; its sample count.
fn sample_count(
    tables: &[IsoBox<'_>],
    media: &IsoBox<'_>,
    timebase: MediaTimebase,
) -> Result<usize, MediaContainerCause> {
    let stsz = one(tables, b"stsz")?.payload;
    full_zero(stsz)?;
    let common_size = be32(stsz, 4)?;
    let frames = usize::try_from(be32(stsz, 8)?).map_err(|_| MediaContainerCause::Bounds)?;
    if frames == 0
        || frames > MAXIMUM_CONTAINER_ENTRIES
        || stsz.len() != 12 + if common_size == 0 { frames * 4 } else { 0 }
    {
        return Err(MediaContainerCause::Bounds);
    }
    let mut sizes = Vec::with_capacity(frames);
    for i in 0..frames {
        let size = if common_size == 0 {
            be32(stsz, 12 + i * 4)?
        } else {
            common_size
        };
        if size == 0 {
            return Err(MediaContainerCause::SampleRange);
        }
        sizes.push(u64::from(size));
    }
    let stts = one(tables, b"stts")?.payload;
    let timing_entries = table_count(stts, 8)?;
    let mut counted_frames = 0u64;
    let mut counted_ticks = 0u64;
    for i in 0..timing_entries {
        let count = u64::from(be32(stts, 8 + i * 8)?);
        let delta = u64::from(be32(stts, 12 + i * 8)?);
        if count == 0 || delta == 0 {
            return Err(MediaContainerCause::Timebase);
        }
        counted_frames = counted_frames
            .checked_add(count)
            .ok_or(MediaContainerCause::Bounds)?;
        counted_ticks = counted_ticks
            .checked_add(
                count
                    .checked_mul(delta)
                    .ok_or(MediaContainerCause::Bounds)?,
            )
            .ok_or(MediaContainerCause::Bounds)?;
    }
    if counted_frames != frames as u64 || counted_ticks != timebase.ticks {
        return Err(MediaContainerCause::Timebase);
    }
    if let Some(ctts) = tables.iter().find(|c| c.kind == b"ctts") {
        one(tables, b"ctts")?;
        let count = table_count(ctts.payload, 8)?;
        let mut samples = 0u64;
        for i in 0..count {
            samples = samples
                .checked_add(u64::from(be32(ctts.payload, 8 + i * 8)?))
                .ok_or(MediaContainerCause::Bounds)?;
            // Composition offsets reorder presentation (B-frames); they change neither the sample
            // count nor the media clock, which are what this inspection checks.
            be32(ctts.payload, 12 + i * 8)?;
        }
        if samples != frames as u64 {
            return Err(MediaContainerCause::Timebase);
        }
    }
    if let Some(stss) = tables.iter().find(|c| c.kind == b"stss") {
        one(tables, b"stss")?;
        let count = table_count(stss.payload, 4)?;
        let mut previous = 0;
        for i in 0..count {
            let sample = be32(stss.payload, 8 + i * 4)?;
            if sample <= previous || sample as usize > frames {
                return Err(MediaContainerCause::SampleRange);
            }
            previous = sample;
        }
    }
    let offsets_box = match (
        tables.iter().find(|c| c.kind == b"stco"),
        tables.iter().find(|c| c.kind == b"co64"),
    ) {
        (Some(value), None) => {
            one(tables, b"stco")?;
            value
        }
        (None, Some(value)) => {
            one(tables, b"co64")?;
            value
        }
        _ => return Err(MediaContainerCause::Malformed),
    };
    let offset_width = if offsets_box.kind == b"stco" { 4 } else { 8 };
    let chunks = table_count(offsets_box.payload, offset_width)?;
    let stsc = one(tables, b"stsc")?.payload;
    let mapping_count = table_count(stsc, 12)?;
    let mut mappings = Vec::with_capacity(mapping_count);
    for i in 0..mapping_count {
        let first = be32(stsc, 8 + i * 12)? as usize;
        let per_chunk = be32(stsc, 12 + i * 12)? as usize;
        if first == 0
            || first > chunks
            || per_chunk == 0
            || per_chunk > frames
            || be32(stsc, 16 + i * 12)? != 1
            || mappings
                .last()
                .is_some_and(|(previous, _)| *previous >= first)
        {
            return Err(MediaContainerCause::SampleRange);
        }
        mappings.push((first, per_chunk));
    }
    if mappings.first().map(|(first, _)| *first) != Some(1) {
        return Err(MediaContainerCause::SampleRange);
    }
    let mut sample_index = 0usize;
    let mut mapping_index = 0usize;
    let mut previous_end = media.start as u64;
    for i in 0..chunks {
        let offset = if offset_width == 4 {
            u64::from(be32(offsets_box.payload, 8 + i * 4)?)
        } else {
            be64(offsets_box.payload, 8 + i * 8)?
        };
        // Sorted first-chunk entries are consumed once, bounding table work linearly.
        while mappings
            .get(mapping_index + 1)
            .is_some_and(|(first, _)| *first <= i + 1)
        {
            mapping_index += 1;
        }
        let per_chunk = mappings[mapping_index].1;
        let end_index = sample_index
            .checked_add(per_chunk)
            .ok_or(MediaContainerCause::Bounds)?;
        let chunk_sizes = sizes
            .get(sample_index..end_index)
            .ok_or(MediaContainerCause::SampleRange)?;
        let length = chunk_sizes.iter().try_fold(0u64, |sum, size| {
            sum.checked_add(*size).ok_or(MediaContainerCause::Bounds)
        })?;
        let end = offset
            .checked_add(length)
            .ok_or(MediaContainerCause::Bounds)?;
        if offset < previous_end || offset < media.start as u64 || end > media.end as u64 {
            return Err(MediaContainerCause::SampleRange);
        }
        previous_end = end;
        sample_index = end_index;
    }
    if sample_index != frames {
        return Err(MediaContainerCause::SampleRange);
    }
    Ok(frames)
}

/// Checks an audio track's one sample description: AAC (`mp4a` with an MPEG-4 audio `esds`).
fn inspect_aac_description(tables: &[IsoBox<'_>]) -> Result<(), MediaContainerCause> {
    let description = one(tables, b"stsd")?;
    full_zero(description.payload)?;
    if be32(description.payload, 4)? != 1 {
        return Err(MediaContainerCause::Unsupported);
    }
    let entries = boxes(
        bytes(
            description.payload,
            8,
            description.payload.len().saturating_sub(8),
        )?,
        description.start + 8,
    )?;
    let codec = one(&entries, b"mp4a")?;
    let entry = codec.payload;
    let channels = u16::from_be_bytes(
        bytes(entry, 16, 2)?
            .try_into()
            .map_err(|_| MediaContainerCause::Malformed)?,
    );
    let sample_rate = be32(entry, 24)?;
    if entries.len() != 1
        || entry.len() < 28
        || bytes(entry, 0, 6)? != [0; 6]
        || bytes(entry, 6, 2)? != [0, 1]
        || bytes(entry, 8, 8)? != [0; 8]
        || !(1..=8).contains(&channels)
        || bytes(entry, 18, 2)? != [0, 16]
        || bytes(entry, 20, 4)? != [0; 4]
        || sample_rate == 0
        || sample_rate & 0xffff != 0
    {
        return Err(MediaContainerCause::Unsupported);
    }
    let codec_children = boxes(bytes(entry, 28, entry.len() - 28)?, codec.start + 28)?;
    only(&codec_children, &[b"esds", b"btrt"])?;
    validate_esds(one(&codec_children, b"esds")?.payload)
}

/// An MPEG-4 elementary stream descriptor naming AAC audio: an `ES_Descriptor` whose
/// `DecoderConfigDescriptor` has object type 0x40 (MPEG-4 audio) and stream type 5 (audio).
fn validate_esds(data: &[u8]) -> Result<(), MediaContainerCause> {
    full_zero(data)?;
    let (tag, stream, _) = descriptor(data, 4)?;
    if tag != ES_DESCRIPTOR_TAG {
        return Err(MediaContainerCause::Unsupported);
    }
    let flags = bytes(stream, 2, 1)?[0];
    let mut position = 3usize;
    if flags & 0x80 != 0 {
        position += 2;
    }
    if flags & 0x40 != 0 {
        position += 1 + usize::from(bytes(stream, position, 1)?[0]);
    }
    if flags & 0x20 != 0 {
        position += 2;
    }
    let (tag, configuration, _) = descriptor(stream, position)?;
    if tag != DECODER_CONFIG_TAG
        || bytes(configuration, 0, 1)? != [MPEG4_AUDIO_OBJECT_TYPE]
        || bytes(configuration, 1, 1)?[0] >> 2 != AUDIO_STREAM_TYPE
    {
        return Err(MediaContainerCause::Unsupported);
    }
    Ok(())
}

/// `esds` descriptor tags and values (ISO/IEC 14496-1).
const ES_DESCRIPTOR_TAG: u8 = 0x03;
const DECODER_CONFIG_TAG: u8 = 0x04;
const MPEG4_AUDIO_OBJECT_TYPE: u8 = 0x40;
const AUDIO_STREAM_TYPE: u8 = 0x05;

/// The descriptor at `position`: its tag, its body and where it ends. Its length is one to four
/// bytes of seven bits each.
fn descriptor(data: &[u8], position: usize) -> Result<(u8, &[u8], usize), MediaContainerCause> {
    let tag = bytes(data, position, 1)?[0];
    let mut length = 0usize;
    let mut cursor = position + 1;
    for index in 0..4 {
        let byte = bytes(data, cursor, 1)?[0];
        cursor += 1;
        length = (length << 7) | usize::from(byte & 0x7f);
        if byte & 0x80 == 0 {
            break;
        }
        if index == 3 {
            return Err(MediaContainerCause::Malformed);
        }
    }
    let body = bytes(data, cursor, length)?;
    Ok((tag, body, cursor + length))
}

fn table_count(data: &[u8], width: usize) -> Result<usize, MediaContainerCause> {
    full_zero(data)?;
    let count = usize::try_from(be32(data, 4)?).map_err(|_| MediaContainerCause::Bounds)?;
    if count == 0 || count > MAXIMUM_CONTAINER_ENTRIES || data.len() != 8 + count * width {
        return Err(MediaContainerCause::Bounds);
    }
    Ok(count)
}

fn validate_avcc(data: &[u8]) -> Result<(), MediaContainerCause> {
    if data.len() < 7
        || data[0] != 1
        || data[4] & 0xfc != 0xfc
        || data[4] & 3 != 3
        || data[5] & 0xe0 != 0xe0
        || data[5] & 0x1f == 0
    {
        return Err(MediaContainerCause::Unsupported);
    }
    let mut position = 6usize;
    for _ in 0..data[5] & 0x1f {
        let length = u16::from_be_bytes(
            bytes(data, position, 2)?
                .try_into()
                .map_err(|_| MediaContainerCause::Malformed)?,
        ) as usize;
        position += 2;
        if length == 0 || bytes(data, position, length)?[0] & 0x1f != 7 {
            return Err(MediaContainerCause::Malformed);
        }
        position += length;
    }
    let count = bytes(data, position, 1)?[0];
    position += 1;
    if count == 0 {
        return Err(MediaContainerCause::Malformed);
    }
    for _ in 0..count {
        let length = u16::from_be_bytes(
            bytes(data, position, 2)?
                .try_into()
                .map_err(|_| MediaContainerCause::Malformed)?,
        ) as usize;
        position += 2;
        if length == 0 || bytes(data, position, length)?[0] & 0x1f != 8 {
            return Err(MediaContainerCause::Malformed);
        }
        position += length;
    }
    // The High profiles may add their chroma format, bit depths and sequence parameter set
    // extensions (ISO/IEC 14496-15, 5.3.3.1.2); no other profile has bytes after the lists.
    if position != data.len() && HIGH_PROFILES.contains(&data[1]) {
        let extension = bytes(data, position, 4)?;
        if extension[0] & 0xfc != 0xfc || extension[1] & 0xf8 != 0xf8 || extension[2] & 0xf8 != 0xf8
        {
            return Err(MediaContainerCause::Unsupported);
        }
        position += 4;
        for _ in 0..extension[3] {
            let length = u16::from_be_bytes(
                bytes(data, position, 2)?
                    .try_into()
                    .map_err(|_| MediaContainerCause::Malformed)?,
            ) as usize;
            position += 2;
            if length == 0 {
                return Err(MediaContainerCause::Malformed);
            }
            bytes(data, position, length)?;
            position += length;
        }
    }
    if position != data.len() {
        return Err(MediaContainerCause::Unsupported);
    }
    Ok(())
}

/// The H.264 profiles whose `avcC` may carry the High extension: High, High 10, High 4:2:2 and
/// the two High 4:4:4 profiles.
const HIGH_PROFILES: [u8; 5] = [100, 110, 122, 144, 244];

#[cfg(test)]
mod media_container_tests;
