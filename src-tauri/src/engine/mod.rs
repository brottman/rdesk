use tokio::io::{AsyncRead, AsyncWrite};

pub mod client;
pub mod discovery;
pub mod host;
pub mod relay;

pub use rdesk_core::{capture, crypto, display, input, protocol};

/// Trait-object form of a bidirectional session stream.
pub trait AsyncStream: AsyncRead + AsyncWrite + Send + Unpin {}

impl<T: AsyncRead + AsyncWrite + Send + Unpin> AsyncStream for T {}

/// A transport-agnostic session stream: either a direct TCP connection or a
/// relayed WebSocket tunnel.
pub type BoxedIo = Box<dyn AsyncStream>;
