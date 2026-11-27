//! Local stream transport: a named pipe on Windows, a Unix socket elsewhere.

use std::io;
use std::pin::Pin;
use std::task::{Context, Poll};

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf, ReadHalf, WriteHalf};

#[cfg(windows)]
use crate::windows as platform;

/// Where the service listens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    path: String,
}

impl Endpoint {
    /// The installed service's endpoint.
    #[must_use]
    pub fn service() -> Self {
        #[cfg(windows)]
        let path = r"\\.\pipe\overlan-service";
        #[cfg(not(windows))]
        let path = "/run/overlan/service.sock";
        Self::at(path)
    }

    /// A custom endpoint: a full pipe name (`\\.\pipe\…`) on Windows or a
    /// socket path elsewhere.
    #[must_use]
    pub fn at(path: impl Into<String>) -> Self {
        Self { path: path.into() }
    }

    /// The platform path.
    #[must_use]
    pub fn path(&self) -> &str {
        &self.path
    }
}

/// One connected stream, on either side.
#[derive(Debug)]
pub struct Connection {
    inner: Inner,
}

#[derive(Debug)]
enum Inner {
    #[cfg(windows)]
    PipeServer(tokio::net::windows::named_pipe::NamedPipeServer),
    #[cfg(windows)]
    PipeClient(tokio::net::windows::named_pipe::NamedPipeClient),
    #[cfg(unix)]
    Unix(tokio::net::UnixStream),
}

/// Reading side of a [`Connection`].
pub type Reader = crate::MessageReader<ReadHalf<Connection>>;
/// Writing side of a [`Connection`].
pub type Writer = crate::MessageWriter<WriteHalf<Connection>>;

impl Connection {
    /// Splits into a message reader and writer.
    #[must_use]
    pub fn into_messages(self) -> (Reader, Writer) {
        let (read, write) = tokio::io::split(self);
        (crate::MessageReader::new(read), crate::MessageWriter::new(write))
    }
}

macro_rules! delegate {
    ($self:ident, $s:ident => $call:expr) => {
        match &mut $self.get_mut().inner {
            #[cfg(windows)]
            Inner::PipeServer($s) => $call,
            #[cfg(windows)]
            Inner::PipeClient($s) => $call,
            #[cfg(unix)]
            Inner::Unix($s) => $call,
        }
    };
}

impl AsyncRead for Connection {
    fn poll_read(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        delegate!(self, s => Pin::new(s).poll_read(cx, buf))
    }
}

impl AsyncWrite for Connection {
    fn poll_write(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        delegate!(self, s => Pin::new(s).poll_write(cx, buf))
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        delegate!(self, s => Pin::new(s).poll_flush(cx))
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        delegate!(self, s => Pin::new(s).poll_shutdown(cx))
    }
}

/// Accepts connections from local clients.
#[derive(Debug)]
pub struct Listener {
    endpoint: Endpoint,
    #[cfg(windows)]
    next: tokio::net::windows::named_pipe::NamedPipeServer,
    #[cfg(unix)]
    listener: tokio::net::UnixListener,
}

impl Listener {
    /// Starts listening.
    ///
    /// On Windows the pipe is created as the first instance (so another
    /// process cannot have squatted on the name), rejects remote clients and
    /// is only accessible to SYSTEM, administrators and interactive users.
    /// On Unix the socket is made accessible to local users; the containing
    /// directory decides who can reach it.
    ///
    /// # Errors
    ///
    /// The endpoint is in use or cannot be created.
    pub fn bind(endpoint: &Endpoint) -> io::Result<Self> {
        #[cfg(windows)]
        {
            let next = platform::create_pipe(endpoint.path(), true)?;
            Ok(Self {
                endpoint: endpoint.clone(),
                next,
            })
        }
        #[cfg(unix)]
        {
            let listener = unix::bind(endpoint.path())?;
            Ok(Self {
                endpoint: endpoint.clone(),
                listener,
            })
        }
    }

    /// The endpoint this listener serves.
    #[must_use]
    pub fn endpoint(&self) -> &Endpoint {
        &self.endpoint
    }

    /// Waits for the next client.
    ///
    /// # Errors
    ///
    /// Operating system failures.
    pub async fn accept(&mut self) -> io::Result<Connection> {
        #[cfg(windows)]
        {
            self.next.connect().await?;
            let fresh = platform::create_pipe(self.endpoint.path(), false)?;
            let connected = std::mem::replace(&mut self.next, fresh);
            Ok(Connection {
                inner: Inner::PipeServer(connected),
            })
        }
        #[cfg(unix)]
        {
            let (stream, _) = self.listener.accept().await?;
            Ok(Connection {
                inner: Inner::Unix(stream),
            })
        }
    }
}

#[cfg(unix)]
impl Drop for Listener {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(self.endpoint.path());
    }
}

/// Connects to a listening endpoint.
///
/// # Errors
///
/// [`io::ErrorKind::NotFound`] when nothing listens there (the service is not
/// running), or other operating system failures.
pub(crate) async fn connect(endpoint: &Endpoint) -> io::Result<Connection> {
    #[cfg(windows)]
    {
        let client = platform::open_pipe(endpoint.path()).await?;
        Ok(Connection {
            inner: Inner::PipeClient(client),
        })
    }
    #[cfg(unix)]
    {
        let stream = tokio::net::UnixStream::connect(endpoint.path()).await?;
        Ok(Connection {
            inner: Inner::Unix(stream),
        })
    }
}

#[cfg(unix)]
mod unix {
    use std::io;
    use std::os::unix::fs::PermissionsExt;

    /// Socket permissions: any local user may connect.
    const SOCKET_MODE: u32 = 0o666;

    pub(super) fn bind(path: &str) -> io::Result<tokio::net::UnixListener> {
        match std::os::unix::net::UnixStream::connect(path) {
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::AddrInUse,
                    "another instance is listening",
                ));
            }
            Err(e) if e.kind() == io::ErrorKind::ConnectionRefused => std::fs::remove_file(path)?,
            Err(_) => {}
        }
        let listener = tokio::net::UnixListener::bind(path)?;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(SOCKET_MODE))?;
        Ok(listener)
    }
}
