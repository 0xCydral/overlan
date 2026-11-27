//! Local protocol between the Overlan GUI and the background service.
//!
//! The service owns everything privileged (keys, the virtual adapter, the
//! network engine). The GUI is an unprivileged client that sends
//! [`Request`]s and receives [`ServiceMessage`]s over a local stream:
//! newline-delimited JSON on a named pipe (Windows) or a Unix socket.
//!
//! On connect the service sends [`ServiceMessage::Hello`]; [`connect`]
//! checks the protocol version before handing the stream to the caller.

mod framing;
mod messages;
mod transport;
#[cfg(windows)]
mod windows;

pub use framing::{MAX_MESSAGE_LEN, MessageReader, MessageWriter};
pub use messages::*;
pub use transport::{Connection, Endpoint, Listener, Reader, Writer};

/// IPC failures.
#[derive(Debug, thiserror::Error)]
pub enum IpcError {
    /// Operating system I/O failure.
    #[error(transparent)]
    Io(#[from] std::io::Error),
    /// A message could not be encoded or decoded.
    #[error("malformed message: {0}")]
    Json(#[from] serde_json::Error),
    /// A message exceeded [`MAX_MESSAGE_LEN`].
    #[error("message too long")]
    TooLong,
    /// The stream ended in the middle of a message.
    #[error("stream ended mid-message")]
    Truncated,
    /// The peer closed the connection.
    #[error("connection closed")]
    Closed,
    /// The service speaks a different protocol version.
    #[error("service protocol version {service} is not supported (expected {IPC_VERSION})")]
    VersionMismatch {
        /// Version announced by the service.
        service: u32,
    },
    /// The service did not greet first.
    #[error("unexpected greeting")]
    UnexpectedGreeting,
}

/// Connects to the service and validates its greeting.
///
/// # Errors
///
/// The service is not running ([`std::io::ErrorKind::NotFound`]), closed the
/// connection, or speaks another protocol version.
pub async fn connect(endpoint: &Endpoint) -> Result<(Reader, Writer), IpcError> {
    let (mut reader, writer) = transport::connect(endpoint).await?.into_messages();
    match reader.read::<ServiceMessage>().await? {
        Some(ServiceMessage::Hello { version }) if version == IPC_VERSION => Ok((reader, writer)),
        Some(ServiceMessage::Hello { version }) => Err(IpcError::VersionMismatch { service: version }),
        Some(_) => Err(IpcError::UnexpectedGreeting),
        None => Err(IpcError::Closed),
    }
}

/// Accepts the next client and greets it.
///
/// # Errors
///
/// Operating system failures while accepting or greeting.
pub async fn accept(listener: &mut Listener) -> Result<(Reader, Writer), IpcError> {
    let (reader, mut writer) = listener.accept().await?.into_messages();
    writer
        .write(&ServiceMessage::Hello { version: IPC_VERSION })
        .await?;
    Ok((reader, writer))
}
