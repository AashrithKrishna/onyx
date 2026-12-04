mod common;
use common::*;
use onyx_ai::*;

fn list(kind: ProviderKind, body: &str) -> (Result<Vec<ModelInfo>, Error>, std::sync::Arc<Canned>) {
    let t = Canned::new(&[(200, body)]);
    (client(&t).list_models(&cfg(kind)), t)
}

fn ids(m: Vec<ModelInfo>) -> Vec<String> {
    m.into_iter().map(|m| m.id).collect()
}

#[test]
fn gemini_keeps_generate_content_models_and_strips_prefix() {
    let (r, t) = list(
        ProviderKind::Gemini,
        r#"{"models":[
          {"name":"models/gemini-b","displayName":"B","supportedGenerationMethods":["generateContent"]},
          {"name":"models/embed-1","displayName":"Embed","supportedGenerationMethods":["embedContent"]},
          {"name":"models/gemini-a","displayName":"A","supportedGenerationMethods":["generateContent","countTokens"]}]}"#,
    );
    assert_eq!(ids(r.unwrap()), ["gemini-a", "gemini-b"]);
    assert_eq!(
        t.request(0).url,
        "https://generativelanguage.googleapis.com/v1beta/models?pageSize=1000"
    );
    assert_eq!(t.request(0).header("x-goog-api-key"), Some(KEY));
}

#[test]
fn openrouter_and_compatible_read_data_array() {
    for kind in [ProviderKind::OpenRouter, ProviderKind::OpenAiCompatible] {
        let (r, t) = list(
            kind,
            r#"{"data":[{"id":"z/model","name":"Zed"},{"id":"a/model"}]}"#,
        );
        let m = r.unwrap();
        assert_eq!(
            m[0],
            ModelInfo {
                id: "a/model".into(),
                name: "a/model".into()
            }
        );
        assert_eq!(m[1].name, "Zed");
        assert!(t.request(0).url.ends_with("/models"));
    }
}

#[test]
fn ollama_reads_tags_without_auth() {
    let (r, t) = list(
        ProviderKind::Ollama,
        r#"{"models":[{"name":"qwen3:8b"},{"name":"llama3.2:3b"}]}"#,
    );
    assert_eq!(ids(r.unwrap()), ["llama3.2:3b", "qwen3:8b"]);
    assert_eq!(t.request(0).url, "http://localhost:11434/api/tags");
    assert!(t.request(0).header("authorization").is_none());
}

#[test]
fn list_models_missing_key_is_error_without_request() {
    let t = Canned::new(&[]);
    let r = client_without_keys(&t).list_models(&cfg(ProviderKind::OpenRouter));
    assert!(matches!(r, Err(Error::MissingApiKey)));
    assert_eq!(t.count(), 0);
}

#[test]
fn bad_json_is_parse_error_and_http_error_is_reported() {
    assert!(matches!(
        list(ProviderKind::Ollama, "<html>").0,
        Err(Error::Parse(_))
    ));
    assert!(matches!(
        list(ProviderKind::Ollama, r#"{"nope":1}"#).0,
        Err(Error::Parse(_))
    ));
    let t = Canned::new(&[(401, "denied")]);
    assert!(matches!(
        client(&t).list_models(&cfg(ProviderKind::OpenRouter)),
        Err(Error::Http { status: 401, .. })
    ));
}
