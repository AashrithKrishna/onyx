//! Providers, streaming chat and read-only page tools. Pure Rust; the app supplies a
//! `KeyStore` (Keychain) and a `ToolHost` (the current page), and may swap the `Transport`.

mod client;
mod config;
mod models;
mod stream;
mod tools;
mod transport;
mod types;
mod wire;

pub use client::Client;
pub use config::{KeyStore, MemoryKeyStore, ProviderConfig, ProviderKind};
pub use models::ModelInfo;
pub use tools::{MAX_TOOL_RESULT_CHARS, ReadOnlyTool, ToolHost};
pub use transport::{CancelToken, Method, Request, Response, Transport, UreqTransport};
pub use types::{Delta, Error, FinishReason, Message, Role, ToolCall, ToolResult, Usage};
