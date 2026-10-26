//! Transport abstraction shared by direct TCP, relay tunnels, and the service
//! agent's named pipe.

use tokio::io::{AsyncRead, AsyncWrite};

/// Trait-object form of a bidirectional session stream.
pub trait AsyncStream: AsyncRead + AsyncWrite + Send + Unpin {}

impl<T: AsyncRead + AsyncWrite + Send + Unpin> AsyncStream for T {}

/// A transport-agnostic session stream: a direct TCP connection, a relayed
/// WebSocket tunnel, or a named pipe from the service.
pub type BoxedIo = Box<dyn AsyncStream>;
