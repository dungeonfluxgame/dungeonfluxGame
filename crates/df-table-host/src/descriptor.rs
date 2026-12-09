//! The placed host's start (`planning/hosted-placement.md` 2.3, 2.4; slice note
//! `planning/placement-slices/H1-host-production-start.md`): the custody check, then the stdin
//! frame, read to its end within a deadline and at most 64 KiB, then the checks only this host
//! can make. It owns the order of those steps and the typed way each one fails; it never reads a
//! key from the environment or a file, and it never prints a value of the frame.
//!
//! `df_campaign::table_link::descriptor` owns the frame's schema and its own refusals. This
//! module maps every refusal to the `StartExit` the supervisor reads from the exit code.

use std::fmt;
use std::io::{ErrorKind, Write};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt};
use zeroize::Zeroizing;

use df_campaign::secrets::{hex, random_identity};
use df_campaign::table_link::SecretBuffer;
use df_campaign::table_link::descriptor::{
    DescriptorCause, DescriptorError, ExpectedPlacement, MAXIMUM_FRAME_BYTES, StartDescriptor,
};
use df_campaign::table_link::status::StartExit;

use crate::custody::{self, CustodyMode, CustodyOutcome, CustodyPaths, CustodyRefusal};
use crate::options::PlacedOptions;

/// How long the placer has to deliver the whole frame and close the pipe. A placer that never
/// closes it leaves the host with no descriptor, which is a refusal, not a wait.
pub const FRAME_DEADLINE: Duration = Duration::from_secs(10);

/// The bytes read from stdin at a time; the chunk is wiped when the read ends. It is larger than
/// the standard library's own stdin buffer (8 KiB), so a read goes straight into the chunk and no
/// unwiped copy of the frame is left in that buffer.
const READ_CHUNK_BYTES: usize = 16 * 1024;

/// Stdin of the process, read on a thread of its own into wiped chunks and handed over a channel.
/// A read of a pipe cannot be cancelled: when the frame's deadline passes, the host stops the
/// process (`main`), which ends that thread with it.
pub struct StdinPipe {
    chunks: tokio::sync::mpsc::Receiver<std::io::Result<Zeroizing<Vec<u8>>>>,
    pending: Zeroizing<Vec<u8>>,
    at: usize,
}

/// Starts reading this process's stdin.
pub fn stdin_pipe() -> StdinPipe {
    let (sender, chunks) = tokio::sync::mpsc::channel(2);
    // A thread that cannot be started leaves a pipe that reads as empty: the frame is refused.
    let _ = std::thread::Builder::new()
        .name("df-stdin".to_owned())
        .spawn(move || {
            use std::io::Read;
            let mut stdin = std::io::stdin().lock();
            loop {
                let mut chunk = Zeroizing::new(vec![0_u8; READ_CHUNK_BYTES]);
                match stdin.read(&mut chunk) {
                    Ok(0) => return,
                    Ok(read) => {
                        chunk.truncate(read);
                        if sender.blocking_send(Ok(chunk)).is_err() {
                            return;
                        }
                    }
                    Err(error) => {
                        let _ = sender.blocking_send(Err(error));
                        return;
                    }
                }
            }
        });
    StdinPipe {
        chunks,
        pending: Zeroizing::new(Vec::new()),
        at: 0,
    }
}

impl AsyncRead for StdinPipe {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        context: &mut std::task::Context<'_>,
        buffer: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        use std::task::Poll;
        loop {
            if self.at < self.pending.len() {
                let take = buffer.remaining().min(self.pending.len() - self.at);
                let at = self.at;
                buffer.put_slice(&self.pending[at..at + take]);
                self.at += take;
                return Poll::Ready(Ok(()));
            }
            match self.chunks.poll_recv(context) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(None) => return Poll::Ready(Ok(())),
                Poll::Ready(Some(Ok(chunk))) => {
                    self.pending = chunk;
                    self.at = 0;
                }
                Poll::Ready(Some(Err(error))) => return Poll::Ready(Err(error)),
            }
        }
    }
}

/// Why the frame could not be read as a descriptor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameError {
    /// The frame was read and refused (size, schema, version, placement, providers).
    Refused(DescriptorError),
    /// Reading stdin failed.
    Unreadable(ErrorKind),
    /// The pipe was not closed within [`FRAME_DEADLINE`].
    TimedOut,
}

impl FrameError {
    /// The exit the host stops with.
    pub fn exit(&self) -> StartExit {
        match self {
            Self::Refused(error) => error.exit(),
            Self::Unreadable(_) | Self::TimedOut => StartExit::DescriptorRejected,
        }
    }
}

impl fmt::Display for FrameError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused(error) => error.fmt(formatter),
            Self::Unreadable(_) => formatter.write_str("the start frame could not be read"),
            Self::TimedOut => formatter.write_str("the start frame did not arrive in time"),
        }
    }
}

/// Which of the host's two listeners failed to bind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BindRole {
    /// `--bind`: the player listener behind the edge.
    Players,
    /// `--control`: the control listener.
    Control,
}

impl BindRole {
    /// The word the message carries.
    pub fn key(self) -> &'static str {
        match self {
            Self::Players => "players",
            Self::Control => "control",
        }
    }
}

/// Which of the two checks of the served client refused it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackSource {
    /// The package loader (`manifest.json` and the files it lists).
    Package,
    /// `release.json`, which the verified package is checked against.
    Release,
}

/// Why a placed host did not start. It never carries any part of the frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlacedError {
    /// The custody check refused the machine.
    Custody(CustodyRefusal),
    /// The frame was not a descriptor for this placement.
    Frame(FrameError),
    /// The enforced mode needs an `https` origin.
    OriginScheme,
    /// The system could not supply an invocation id.
    Entropy,
    /// The start and its entry point disagree: a placed start (`--expect-placement`) reads its
    /// frame in `run_placed`, and a plain one does not take the placed options.
    PlacedEntry,
    /// A listener could not be bound.
    Bind(BindRole, ErrorKind),
    /// The control listener stopped while the host served: the portal can no longer ask it its
    /// status, so the host stops (exit 68, the listener's code).
    ControlLost,
    /// The client package or its `release.json` was refused (exit 72).
    PackInvalid(PackSource),
    /// A host built with the developer API does not run placed.
    DevelopmentBuild,
}

impl PlacedError {
    /// The typed exit, when the cause is one of `StartExit` (`None` for the rest, which exit 1 and
    /// which the supervisor reads as an early exit).
    pub fn exit(&self) -> Option<StartExit> {
        match self {
            Self::Frame(error) => Some(error.exit()),
            Self::OriginScheme => Some(StartExit::DescriptorRejected),
            Self::Bind(..) | Self::ControlLost => Some(StartExit::BindFailed),
            Self::Custody(_) => Some(StartExit::CustodyRefused),
            Self::PackInvalid(_) => Some(StartExit::PackInvalid),
            Self::Entropy | Self::PlacedEntry | Self::DevelopmentBuild => None,
        }
    }

    /// The process exit code: 64 to 74 when typed, else 1.
    pub fn exit_code(&self) -> u8 {
        self.exit().map_or(1, StartExit::code)
    }
}

impl fmt::Display for PlacedError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Custody(refusal) => refusal.fmt(formatter),
            Self::Frame(error) => error.fmt(formatter),
            Self::OriginScheme => formatter.write_str("the public origin must be https"),
            Self::Entropy => formatter.write_str("the system supplied no randomness"),
            Self::ControlLost => formatter.write_str("the control listener stopped"),
            Self::PlacedEntry => {
                formatter.write_str("a placed start must be started through its own entry point")
            }
            Self::Bind(role, kind) => {
                write!(formatter, "cannot bind the {} listener: {kind}", role.key())
            }
            Self::DevelopmentBuild => {
                formatter.write_str("a build with the developer API does not run placed")
            }
            Self::PackInvalid(PackSource::Package) => {
                formatter.write_str("the client package was refused")
            }
            Self::PackInvalid(PackSource::Release) => {
                formatter.write_str("the client does not match its release.json")
            }
        }
    }
}

impl std::error::Error for PlacedError {}

/// Reads stdin to its end, at most [`MAXIMUM_FRAME_BYTES`], into a buffer that is wiped on drop.
async fn read_frame(mut reader: impl AsyncRead + Unpin) -> Result<SecretBuffer, FrameError> {
    let mut frame = SecretBuffer::with_limit(MAXIMUM_FRAME_BYTES);
    let mut chunk = Zeroizing::new([0_u8; READ_CHUNK_BYTES]);
    loop {
        let read = reader
            .read(&mut chunk[..])
            .await
            .map_err(|error| FrameError::Unreadable(error.kind()))?;
        if read == 0 {
            return Ok(frame);
        }
        if frame.write_all(&chunk[..read]).is_err() {
            return Err(FrameError::Refused(DescriptorError {
                cause: DescriptorCause::TooLarge,
            }));
        }
    }
}

/// Reads the descriptor for `expected` from `reader` within [`FRAME_DEADLINE`].
pub async fn read_descriptor(
    reader: impl AsyncRead + Unpin,
    expected: &ExpectedPlacement,
) -> Result<StartDescriptor, FrameError> {
    let frame = tokio::time::timeout(FRAME_DEADLINE, read_frame(reader))
        .await
        .map_err(|_| FrameError::TimedOut)??;
    StartDescriptor::from_frame(frame.as_bytes(), expected).map_err(FrameError::Refused)
}

/// The span of the host's start, in the portal's trace (`hosted-placement.md` 11).
pub const START_SPAN: &str = "table_host.start";

/// The context the start span is begun with: the portal's W3C `traceparent` from the descriptor
/// (the shared instrumentation starts a new root when it is absent or malformed) and this build.
pub fn start_context(descriptor: &StartDescriptor) -> df_observe::OperationContext {
    df_observe::OperationContext {
        trace_parent: descriptor.trace_parent.clone().unwrap_or_default(),
        build: env!("CARGO_PKG_VERSION").to_owned(),
    }
}

/// The trace id of a well-formed W3C `traceparent` (`00-<32 hex>-<16 hex>-<2 hex>`, neither id
/// all zero), which the start line carries so the host's records join the portal's trace even
/// where no tracer is installed; `None` for anything else.
pub fn trace_id_of(trace_parent: &str) -> Option<&str> {
    let mut parts = trace_parent.split('-');
    let (version, trace, parent, flags) =
        (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
    let hex = |text: &str, length: usize| {
        text.len() == length
            && text
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    };
    let nonzero = |text: &str| text.bytes().any(|byte| byte != b'0');
    (parts.next().is_none()
        && version == "00"
        && hex(trace, 32)
        && hex(parent, 16)
        && hex(flags, 2)
        && nonzero(trace)
        && nonzero(parent))
    .then_some(trace)
}

/// A placed host that passed its start checks: the descriptor, this process's invocation id and
/// what the custody check found.
#[derive(Debug)]
pub struct PlacedStart {
    /// The portal's descriptor: the only source of keys and of the table's identity.
    pub descriptor: StartDescriptor,
    /// Tells this process from a restart of the placement (32 hexadecimal digits).
    pub invocation_id: String,
    /// Whether the custody checks were made.
    pub custody: CustodyOutcome,
}

impl PlacedStart {
    /// The start checks in their order: custody (before any secret is read), the frame, then the
    /// origin's scheme (`https` unless the custody checks are relaxed for a local run) and the
    /// invocation id.
    pub async fn begin(
        reader: impl AsyncRead + Unpin,
        options: &PlacedOptions,
        paths: CustodyPaths,
    ) -> Result<Self, PlacedError> {
        let mode = options.custody();
        // Blocking file reads, off the async workers. A task that did not finish read nothing.
        let custody = tokio::task::spawn_blocking(move || custody::verify(mode, &paths))
            .await
            .unwrap_or(Err(CustodyRefusal {
                cause: custody::CustodyCause::Swap,
            }))
            .map_err(PlacedError::Custody)?;
        let descriptor = read_descriptor(reader, options.expected())
            .await
            .map_err(PlacedError::Frame)?;
        if mode == CustodyMode::Enforced && !descriptor.public_origin.starts_with("https://") {
            return Err(PlacedError::OriginScheme);
        }
        let invocation_id = random_identity()
            .map(|bytes| hex(&bytes))
            .map_err(|_| PlacedError::Entropy)?;
        Ok(Self {
            descriptor,
            invocation_id,
            custody,
        })
    }
}
