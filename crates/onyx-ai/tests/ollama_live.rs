//! Talks to a real Ollama on this Mac. Ignored by default (it needs Ollama running with a model
//! pulled); run with `cargo test -p onyx-ai --test ollama_live -- --ignored`.

use std::sync::Arc;

use onyx_ai::{
    CancelToken, Client, Delta, MemoryKeyStore, Message, ProviderConfig, ProviderKind,
    UreqTransport,
};

#[test]
#[ignore = "needs Ollama running on localhost with a model pulled"]
fn lists_models_and_streams_a_reply() {
    let client = Client::new(
        Arc::new(UreqTransport::new()),
        Arc::new(MemoryKeyStore::new()),
    );
    let list = ProviderConfig::new(ProviderKind::Ollama, "list");
    let models = client.list_models(&list).expect("Ollama lists its models");
    let first = models.first().expect("at least one model is pulled");
    let cfg = ProviderConfig::new(ProviderKind::Ollama, first.id.clone());
    let mut streamed = String::new();
    let reply = client
        .chat(
            &cfg,
            &[Message::user("Reply with the single word: ready")],
            &[],
            &CancelToken::new(),
            |d| {
                if let Delta::Text(t) = d {
                    streamed.push_str(&t);
                }
            },
        )
        .expect("a reply");
    assert!(!reply.content.trim().is_empty());
    assert_eq!(streamed.trim(), reply.content.trim());
}
