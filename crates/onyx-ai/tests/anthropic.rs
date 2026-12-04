mod common;
use common::*;
use onyx_ai::*;
use serde_json::json;

fn cfg_model(model: &str) -> ProviderConfig {
    ProviderConfig::new(ProviderKind::Anthropic, model)
}

fn events(records: &[&str]) -> String {
    // Anthropic sends `event:` lines too; the reader ignores them.
    records
        .iter()
        .map(|r| format!("event: x\ndata: {r}\n\n"))
        .collect()
}

const START: &str = r#"{"type":"message_start","message":{"id":"msg_1","model":"claude-opus-5-5","usage":{"input_tokens":7,"output_tokens":1}}}"#;
const STOP: &str = r#"{"type":"message_stop"}"#;

#[test]
fn text_stream_emits_deltas_and_usage() {
    let body = events(&[
        START,
        r#"{"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":"","signature":""}}"#,
        r#"{"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"sig1"}}"#,
        r#"{"type":"content_block_stop","index":0}"#,
        r#"{"type":"ping"}"#,
        r#"{"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}}"#,
        r#"{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"Hel"}}"#,
        r#"{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"lo"}}"#,
        r#"{"type":"content_block_stop","index":1}"#,
        r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":9}}"#,
        STOP,
    ]);
    let t = Canned::new(&[(200, &body)]);
    let mut deltas = vec![];
    let m = client(&t)
        .chat(
            &cfg_model("claude-opus-5-5"),
            &[Message::system("be brief"), Message::user("hi")],
            &[],
            &CancelToken::new(),
            |d| deltas.push(d),
        )
        .unwrap();
    assert_eq!(
        deltas,
        [Delta::Text("Hel".into()), Delta::Text("lo".into())]
    );
    assert_eq!(m.content, "Hello");
    assert_eq!(m.finish_reason, Some(FinishReason::Stop));
    assert_eq!(
        m.usage,
        Some(Usage {
            prompt_tokens: 7,
            completion_tokens: 9
        })
    );
    // The thinking block is kept, signature and all, for replay.
    let raw = m.provider_content.unwrap();
    assert_eq!(raw[0]["type"], "thinking");
    assert_eq!(raw[0]["signature"], "sig1");
    assert_eq!(raw[1], json!({"type":"text","text":"Hello"}));
}

#[test]
fn request_shape() {
    let t = Canned::new(&[(200, &events(&[START, STOP]))]);
    let mut prior = Message::assistant("");
    prior.tool_calls = vec![ToolCall {
        id: "toolu_1".into(),
        name: "searchInPage".into(),
        arguments: json!({"query":"rust"}),
        thought_signature: None,
    }];
    prior.provider_content = Some(json!([
        {"type":"thinking","thinking":"","signature":"s"},
        {"type":"tool_use","id":"toolu_1","name":"searchInPage","input":{"query":"rust"}}
    ]));
    let results = Message::tool(vec![ToolResult {
        tool_call_id: "toolu_1".into(),
        tool_name: "searchInPage".into(),
        content: "3 matches".into(),
        is_error: false,
    }]);
    let msgs = [
        Message::system("sys"),
        Message::user("find rust"),
        prior,
        results,
    ];
    let _ = client(&t).chat(
        &cfg_model("claude-opus-5-5"),
        &msgs,
        &[ReadOnlyTool::SearchInPage],
        &CancelToken::new(),
        |_| {},
    );
    let req = t.request(0);
    assert_eq!(req.url, "https://api.anthropic.com/v1/messages");
    assert_eq!(req.header("x-api-key"), Some(KEY));
    assert_eq!(req.header("anthropic-version"), Some("2023-06-01"));
    assert_eq!(
        req.header("anthropic-beta"),
        Some("server-side-fallback-2026-07-01")
    );
    let b = t.body(0);
    assert_eq!(b["model"], "claude-opus-5-5");
    assert_eq!(b["stream"], true);
    assert_eq!(b["system"], "sys");
    assert_eq!(b["fallbacks"], "default");
    assert!(b["max_tokens"].as_u64().unwrap() > 0);
    assert!(b.get("temperature").is_none(), "sampling params 400");
    assert_eq!(b["tools"][0]["name"], "searchInPage");
    assert_eq!(b["tools"][0]["input_schema"]["required"][0], "query");
    let m = b["messages"].as_array().unwrap();
    assert_eq!(m.len(), 3);
    assert_eq!(m[0], json!({"role":"user","content":"find rust"}));
    // Replayed unchanged, thinking block included.
    assert_eq!(m[1]["content"][0]["signature"], "s");
    assert_eq!(
        m[2]["content"][0],
        json!({"type":"tool_result","tool_use_id":"toolu_1","content":"3 matches","is_error":false})
    );
}

#[test]
fn no_fallbacks_for_models_without_them() {
    let t = Canned::new(&[(200, &events(&[START, STOP]))]);
    let _ = client(&t).chat(
        &cfg_model("claude-haiku-5-5"),
        &[Message::user("hi")],
        &[],
        &CancelToken::new(),
        |_| {},
    );
    assert!(t.body(0).get("fallbacks").is_none());
    assert_eq!(t.request(0).header("anthropic-beta"), None);
}

#[test]
fn tool_use_json_fragments_are_assembled() {
    let body = events(&[
        START,
        r#"{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_9","name":"searchInPage","input":{}}}"#,
        r#"{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"que"}}"#,
        r#"{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"ry\":\"rust\"}"}}"#,
        r#"{"type":"content_block_stop","index":0}"#,
        r#"{"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":3}}"#,
        STOP,
    ]);
    let t = Canned::new(&[(200, &body)]);
    let mut calls = 0;
    let m = client(&t)
        .chat(
            &cfg_model("claude-opus-5-5"),
            &[Message::user("hi")],
            &[ReadOnlyTool::SearchInPage],
            &CancelToken::new(),
            |d| calls += matches!(d, Delta::ToolCall(_)) as usize,
        )
        .unwrap();
    assert_eq!(calls, 1);
    assert_eq!(m.tool_calls[0].id, "toolu_9");
    assert_eq!(m.tool_calls[0].arguments, json!({"query":"rust"}));
    assert_eq!(m.finish_reason, Some(FinishReason::ToolCalls));
    assert_eq!(
        m.provider_content.unwrap()[0]["input"],
        json!({"query":"rust"})
    );
}

#[test]
fn mid_output_fallback_drops_declined_thinking_and_tool_use() {
    let body = events(&[
        START,
        r#"{"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":"","signature":"a"}}"#,
        r#"{"type":"content_block_stop","index":0}"#,
        r#"{"type":"content_block_start","index":1,"content_block":{"type":"text","text":"Part"}}"#,
        r#"{"type":"content_block_stop","index":1}"#,
        r#"{"type":"content_block_start","index":2,"content_block":{"type":"tool_use","id":"t1","name":"getTabList","input":{}}}"#,
        r#"{"type":"content_block_stop","index":2}"#,
        r#"{"type":"content_block_start","index":3,"content_block":{"type":"fallback","from":{"model":"a"},"to":{"model":"b"}}}"#,
        r#"{"type":"content_block_stop","index":3}"#,
        r#"{"type":"content_block_start","index":4,"content_block":{"type":"text","text":"ial"}}"#,
        r#"{"type":"content_block_stop","index":4}"#,
        r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":3}}"#,
        STOP,
    ]);
    let t = Canned::new(&[(200, &body)]);
    let m = client(&t)
        .chat(
            &cfg_model("claude-opus-5-5"),
            &[Message::user("hi")],
            &[],
            &CancelToken::new(),
            |_| {},
        )
        .unwrap();
    assert!(
        m.tool_calls.is_empty(),
        "the declined attempt's call never runs"
    );
    let types: Vec<String> = m
        .provider_content
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["type"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(types, ["text", "fallback", "text"]);
}

#[test]
fn refusal_is_a_provider_error() {
    let body = events(&[
        START,
        r#"{"type":"message_delta","delta":{"stop_reason":"refusal"},"usage":{"output_tokens":0}}"#,
        STOP,
    ]);
    let t = Canned::new(&[(200, &body)]);
    let r = client(&t).chat(
        &cfg_model("claude-opus-5-5"),
        &[Message::user("hi")],
        &[],
        &CancelToken::new(),
        |_| {},
    );
    assert!(matches!(r, Err(Error::Provider(_))));
}

#[test]
fn error_event_and_truncation() {
    let t = Canned::new(&[(
        200,
        &events(&[
            START,
            r#"{"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#,
        ]),
    )]);
    let r = client(&t).chat(
        &cfg_model("claude-opus-5-5"),
        &[Message::user("hi")],
        &[],
        &CancelToken::new(),
        |_| {},
    );
    assert!(matches!(r, Err(Error::Provider(m)) if m == "Overloaded"));
    let t = Canned::new(&[(200, &events(&[START]))]);
    let r = client(&t).chat(
        &cfg_model("claude-opus-5-5"),
        &[Message::user("hi")],
        &[],
        &CancelToken::new(),
        |_| {},
    );
    assert!(matches!(r, Err(Error::Truncated)));
}

#[test]
fn missing_key_makes_no_request() {
    let t = Canned::new(&[]);
    let r = client_without_keys(&t).chat(
        &cfg_model("claude-opus-5-5"),
        &[Message::user("hi")],
        &[],
        &CancelToken::new(),
        |_| {},
    );
    assert!(matches!(r, Err(Error::MissingApiKey)));
    assert_eq!(t.count(), 0);
}

#[test]
fn model_list_uses_display_names() {
    let t = Canned::new(&[(
        200,
        r#"{"data":[{"id":"claude-sonnet-5-5","display_name":"Claude Sonnet 5.5"},{"id":"claude-opus-5-5","display_name":"Claude Opus 5.5"}],"has_more":false}"#,
    )]);
    let m = client(&t).list_models(&cfg_model("x")).unwrap();
    assert_eq!(m[0].id, "claude-opus-5-5");
    assert_eq!(m[0].name, "Claude Opus 5.5");
    assert_eq!(
        t.request(0).url,
        "https://api.anthropic.com/v1/models?limit=1000"
    );
    assert_eq!(t.request(0).header("x-api-key"), Some(KEY));
    assert_eq!(t.request(0).header("anthropic-version"), Some("2023-06-01"));
}
