//! A loopback proxy in front of the scratch PostgreSQL that forwards one real connection and drops
//! the server's acknowledgement of its COMMIT, then closes it: the transaction is committed on the
//! server and the client never reads the reply (a lost acknowledgement, not a simulated one).

/// Drops the backend COMMIT acknowledgement only after PostgreSQL says COMMIT.
/// The forwarded transaction is real; no application error or fake receipt stands in.
pub async fn lose_commit_ack(
    listener: tokio::net::TcpListener,
    backend_port: u16,
) -> std::io::Result<()> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let (mut frontend, _) = listener.accept().await?;
    let mut backend = tokio::net::TcpStream::connect(("127.0.0.1", backend_port)).await?;
    let startup_len = frontend.read_u32().await?;
    if !(8..=65_536).contains(&startup_len) {
        return Err(std::io::Error::other("startup bound"));
    }
    let mut startup = vec![0; usize::try_from(startup_len - 4).unwrap()];
    frontend.read_exact(&mut startup).await?;
    backend.write_u32(startup_len).await?;
    backend.write_all(&startup).await?;
    let (mut input, mut output) = frontend.into_split();
    let (mut responses, mut commands) = backend.into_split();
    let commit = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let sent = commit.clone();
    let upstream = async move {
        loop {
            let kind = input.read_u8().await?;
            let len = input.read_u32().await?;
            if !(4..=16_777_216).contains(&len) {
                return Err::<(), std::io::Error>(std::io::Error::other("message bound"));
            }
            let mut body = vec![0; usize::try_from(len - 4).unwrap()];
            input.read_exact(&mut body).await?;
            if kind == b'Q' && body == b"COMMIT\0" {
                sent.store(true, std::sync::atomic::Ordering::SeqCst);
            }
            commands.write_u8(kind).await?;
            commands.write_u32(len).await?;
            commands.write_all(&body).await?;
        }
    };
    let downstream = async move {
        loop {
            let kind = responses.read_u8().await?;
            let len = responses.read_u32().await?;
            if !(4..=16_777_216).contains(&len) {
                return Err::<(), std::io::Error>(std::io::Error::other("message bound"));
            }
            let mut body = vec![0; usize::try_from(len - 4).unwrap()];
            responses.read_exact(&mut body).await?;
            if kind == b'C'
                && body == b"COMMIT\0"
                && commit.load(std::sync::atomic::Ordering::SeqCst)
            {
                output.shutdown().await?;
                return Ok::<(), std::io::Error>(());
            }
            output.write_u8(kind).await?;
            output.write_u32(len).await?;
            output.write_all(&body).await?;
        }
    };
    tokio::select! {result=upstream=>result,result=downstream=>result}
}
