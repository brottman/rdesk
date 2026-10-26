use tokio::io::{AsyncRead, AsyncWrite};

pub mod capture;
pub mod client;
pub mod crypto;
pub mod discovery;
pub mod display;
pub mod host;
pub mod input;
pub mod protocol;
pub mod relay;

/// Trait-object form of a bidirectional session stream.
pub trait AsyncStream: AsyncRead + AsyncWrite + Send + Unpin {}

impl<T: AsyncRead + AsyncWrite + Send + Unpin> AsyncStream for T {}

/// A transport-agnostic session stream: either a direct TCP connection or a
/// relayed WebSocket tunnel.
pub type BoxedIo = Box<dyn AsyncStream>;
