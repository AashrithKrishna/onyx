mod common;
use common::*;
use onyx_ai::*;

fn run(kind: ProviderKind, body: &str) -> (Result<Message, Error>, Vec<Delta>) {
    let t = Canned::new(&[(200, body)]);
    let mut deltas = vec![];
    let r = client(&t).chat(
        &cfg(kind),
        &[Message::user("hi")],
        &[],
        &CancelToken::new(),
        |d| deltas.push(d),
    );
    (r, deltas)
}

#[test]
fn openai_text_stream_emits_incremental_deltas() {
    let body = format!(
        ": OPENROUTER PROCESSING\n\n{}",
        sse(&[
            r#"{"choices":[{"delta":{"role":"assistant","content":"Hel"}}]}"#,
            r#"{"choices":[{"delta":{"content":"lo"}}]}"#,
            r#"{"choices":[{"delta":{"content":"!"},"finish_reason":"stop"}]}"#,
            r#"{"choices":[],"usage":{"prompt_tokens":5,"completion_tokens":3}}"#,
            "[DONE]",
        ])
    );
    for kind in [ProviderKind::OpenRouter, ProviderKind::OpenAiCompatible] {
        let (r, deltas) = run(kind, &body);
        let m = r.unwrap();
        assert_eq!(
            deltas,
            vec![
                Delta::Text("Hel".into()),
                Delta::Text("lo".into()),
                Delta::Text("!".into())
            ]
        );
        assert_eq!(m.content, "Hello!");
        assert_eq!(
            m.usage,
            Some(Usage {
                prompt_tokens: 5,
                completion_tokens: 3
            })
        );
        assert_eq!(m.finish_reason, Some(FinishReason::Stop));
    }
}

#[test]
fn openai_tool_call_fragments_are_assembled() {
    let body = sse(&[
        r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c0","function":{"name":"searchInPage","arguments":""}},{"index":1,"id":"c1","function":{"name":"getTabList","arguments":""}}]}}]}"#,
        r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"{\"que"}}]}}]}"#,
        r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"ry\":\"rust\"}"}},{"index":1,"function":{"arguments":"{}"}}]}}]}"#,
        r#"{"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#,
        "[DONE]",
    ]);
    let (r, deltas) = run(ProviderKind::OpenRouter, &body);
    let m = r.unwrap();
    assert_eq!(m.tool_calls.len(), 2);
    assert_eq!(m.tool_calls[0].id, "c0");
    assert_eq!(m.tool_calls[0].name, "searchInPage");
    assert_eq!(
        m.tool_calls[0].arguments,
        serde_json::json!({"query":"rust"})
    );
    assert_eq!(m.tool_calls[1].arguments, serde_json::json!({}));
    assert_eq!(m.finish_reason, Some(FinishReason::ToolCalls));
    assert_eq!(
        deltas
            .iter()
            .filter(|d| matches!(d, Delta::ToolCall(_)))
            .count(),
        2
    );
}

#[test]
fn gemini_sse_text_and_function_call_with_thought_signature() {
    let body = sse(&[
        r#"{"candidates":[{"content":{"role":"model","parts":[{"text":"Let me look. "}]}}]}"#,
        r#"{"candidates":[{"content":{"parts":[{"text":"(thinking)","thought":true},{"functionCall":{"name":"readPageContent","args":{"maxLength":100}},"thoughtSignature":"sig-1"}]},"finishReason":"STOP"}],"usageMetadata":{"promptTokenCount":10,"candidatesTokenCount":4}}"#,
    ]);
    let (r, deltas) = run(ProviderKind::Gemini, &body);
    let m = r.unwrap();
    assert_eq!(m.content, "Let me look. ");
    assert_eq!(m.tool_calls[0].name, "readPageContent");
    assert_eq!(m.tool_calls[0].thought_signature.as_deref(), Some("sig-1"));
    assert!(!m.tool_calls[0].id.is_empty());
    assert_eq!(
        m.usage,
        Some(Usage {
            prompt_tokens: 10,
            completion_tokens: 4
        })
    );
    assert_eq!(deltas.len(), 2);
}

#[test]
fn ollama_ndjson_text_and_tool_call() {
    let body = ndjson(&[
        r#"{"message":{"role":"assistant","content":"Sure"},"done":false}"#,
        r#"{"message":{"role":"assistant","content":"","tool_calls":[{"function":{"name":"searchInPage","arguments":{"query":"x"}}}]},"done":false}"#,
        r#"{"message":{"role":"assistant","content":""},"done":true,"done_reason":"stop","prompt_eval_count":7,"eval_count":2}"#,
    ]);
    let (r, _) = run(ProviderKind::Ollama, &body);
    let m = r.unwrap();
    assert_eq!(m.content, "Sure");
    assert_eq!(m.tool_calls[0].arguments, serde_json::json!({"query":"x"}));
    assert_eq!(
        m.usage,
        Some(Usage {
            prompt_tokens: 7,
            completion_tokens: 2
        })
    );
}

fn convo_with_tool_turn() -> Vec<Message> {
    let call = ToolCall {
        id: "c0".into(),
        name: "searchInPage".into(),
        arguments: serde_json::json!({"query":"rust"}),
        thought_signature: Some("sig-1".into()),
    };
    let mut asst = Message::assistant("");
    asst.tool_calls = vec![call];
    let result = ToolResult {
        tool_call_id: "c0".into(),
        tool_name: "searchInPage".into(),
        content: "found".into(),
        is_error: false,
    };
    vec![
        Message::system("be brief"),
        Message::user("hi"),
        asst,
        Message::tool(vec![result]),
    ]
}

#[test]
fn request_bodies() {
    let kinds = [
        ProviderKind::Gemini,
        ProviderKind::OpenRouter,
        ProviderKind::OpenAiCompatible,
        ProviderKind::Ollama,
    ];
    for kind in kinds {
        let t = Canned::new(&[(200, "")]);
        let _ = client(&t).chat(
            &cfg(kind),
            &convo_with_tool_turn(),
            &ReadOnlyTool::ALL,
            &CancelToken::new(),
            |_| {},
        );
        let (req, b) = (t.request(0), t.body(0));
        let s = b.to_string();
        for tool in ReadOnlyTool::ALL {
            assert!(s.contains(tool.name()), "{kind:?} lacks {}", tool.name());
        }
        match kind {
            ProviderKind::Gemini => {
                assert_eq!(
                    req.url,
                    "https://generativelanguage.googleapis.com/v1beta/models/test-model:streamGenerateContent?alt=sse"
                );
                assert_eq!(req.header("x-goog-api-key"), Some(KEY));
                assert_eq!(b["system_instruction"]["parts"][0]["text"], "be brief");
                assert_eq!(
                    b["contents"][1]["parts"][0]["functionCall"]["name"],
                    "searchInPage"
                );
                assert_eq!(b["contents"][1]["parts"][0]["thoughtSignature"], "sig-1");
                assert_eq!(
                    b["contents"][2]["parts"][0]["functionResponse"]["response"]["content"],
                    "found"
                );
                // no-argument tools omit empty `parameters`
                let decls = b["tools"][0]["function_declarations"].as_array().unwrap();
                assert!(
                    decls
                        .iter()
                        .find(|d| d["name"] == "getTabList")
                        .unwrap()
                        .get("parameters")
                        .is_none()
                );
            }
            ProviderKind::OpenRouter | ProviderKind::OpenAiCompatible => {
                let base = if kind == ProviderKind::OpenRouter {
                    "https://openrouter.ai/api/v1"
                } else {
                    "https://llm.example.com/v1"
                };
                assert_eq!(req.url, format!("{base}/chat/completions"));
                assert_eq!(req.header("authorization"), Some("Bearer sk-test-123"));
                assert_eq!(b["stream"], true);
                assert_eq!(
                    b["messages"][2]["tool_calls"][0]["function"]["arguments"],
                    "{\"query\":\"rust\"}"
                );
                assert_eq!(b["messages"][3]["role"], "tool");
                assert_eq!(b["messages"][3]["tool_call_id"], "c0");
                assert_eq!(b["tools"][0]["type"], "function");
            }
            ProviderKind::Ollama => {
                assert_eq!(req.url, "http://localhost:11434/api/chat");
                assert!(req.header("authorization").is_none());
                assert_eq!(b["stream"], true);
                assert_eq!(
                    b["messages"][2]["tool_calls"][0]["function"]["arguments"]["query"],
                    "rust"
                );
                assert_eq!(b["messages"][3]["role"], "tool");
                assert_eq!(b["messages"][3]["tool_name"], "searchInPage");
            }
            ProviderKind::Anthropic => unreachable!("covered in tests/anthropic.rs"),
        }
    }
}

#[test]
fn cancelled_stream_returns_cancelled_and_keeps_earlier_deltas() {
    let body = sse(&[
        r#"{"choices":[{"delta":{"content":"one"}}]}"#,
        r#"{"choices":[{"delta":{"content":"two"}}]}"#,
        "[DONE]",
    ]);
    let t = Canned::new(&[(200, &body)]);
    let cancel = CancelToken::new();
    let mut seen = vec![];
    let r = client(&t).chat(
        &cfg(ProviderKind::OpenRouter),
        &[Message::user("hi")],
        &[],
        &cancel,
        |d| {
            seen.push(d);
            cancel.cancel();
        },
    );
    assert!(matches!(r, Err(Error::Cancelled)));
    assert_eq!(seen, vec![Delta::Text("one".into())]);
}

#[test]
fn already_cancelled_makes_no_request() {
    let t = Canned::new(&[]);
    let cancel = CancelToken::new();
    cancel.cancel();
    let r = client(&t).chat(&cfg(ProviderKind::Ollama), &[], &[], &cancel, |_| {});
    assert!(matches!(r, Err(Error::Cancelled)));
    assert_eq!(t.count(), 0);
}

#[test]
fn truncated_stream_is_error() {
    let body = sse(&[r#"{"choices":[{"delta":{"content":"par"}}]}"#]);
    assert!(matches!(
        run(ProviderKind::OpenRouter, &body).0,
        Err(Error::Truncated)
    ));
    let body = ndjson(&[r#"{"message":{"content":"par"},"done":false}"#]);
    assert!(matches!(
        run(ProviderKind::Ollama, &body).0,
        Err(Error::Truncated)
    ));
    let body = sse(&[r#"{"candidates":[{"content":{"parts":[{"text":"par"}]}}]}"#]);
    assert!(matches!(
        run(ProviderKind::Gemini, &body).0,
        Err(Error::Truncated)
    ));
}

#[test]
fn mid_stream_error_record_is_provider_error() {
    let body = sse(&[
        r#"{"choices":[{"delta":{"content":"a"}}]}"#,
        r#"{"error":{"message":"context length exceeded","code":400}}"#,
    ]);
    let (r, deltas) = run(ProviderKind::OpenRouter, &body);
    assert!(matches!(r, Err(Error::Provider(m)) if m.contains("context length")));
    assert_eq!(deltas.len(), 1);
    let (r, _) = run(
        ProviderKind::Ollama,
        &ndjson(&[r#"{"error":"model not found"}"#]),
    );
    assert!(matches!(r, Err(Error::Provider(m)) if m == "model not found"));
}

#[test]
fn garbage_record_is_parse_error() {
    assert!(matches!(
        run(ProviderKind::OpenRouter, "data: {nope\n\n").0,
        Err(Error::Parse(_))
    ));
}

#[test]
fn status_429_is_rate_limited() {
    let t = Canned::new(&[(429, "slow down")]);
    let r = client(&t).chat(
        &cfg(ProviderKind::Gemini),
        &[],
        &[],
        &CancelToken::new(),
        |_| {},
    );
    assert!(matches!(r, Err(Error::RateLimited)));
}

#[test]
fn status_500_body_is_truncated_and_key_free() {
    let long = format!("bad key {KEY} {}", "x".repeat(2000));
    let t = Canned::new(&[(500, &long)]);
    let r = client(&t).chat(
        &cfg(ProviderKind::OpenRouter),
        &[],
        &[],
        &CancelToken::new(),
        |_| {},
    );
    match r {
        Err(Error::Http { status: 500, body }) => {
            assert!(body.chars().count() <= 500);
            assert!(!body.contains(KEY) && body.contains("***"));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn missing_key_makes_no_request() {
    for kind in [ProviderKind::Gemini, ProviderKind::OpenRouter] {
        let t = Canned::new(&[]);
        let r = client_without_keys(&t).chat(&cfg(kind), &[], &[], &CancelToken::new(), |_| {});
        assert!(matches!(r, Err(Error::MissingApiKey)));
        assert_eq!(t.count(), 0);
    }
}

#[test]
fn keyless_providers_send_no_auth_header() {
    let t = Canned::new(&[(200, "")]);
    let _ = client_without_keys(&t).chat(
        &cfg(ProviderKind::OpenAiCompatible),
        &[],
        &[],
        &CancelToken::new(),
        |_| {},
    );
    assert!(t.request(0).header("authorization").is_none());
}

#[test]
fn insecure_base_url_makes_no_request() {
    let t = Canned::new(&[]);
    let mut c = cfg(ProviderKind::OpenAiCompatible);
    c.base_url = Some("http://example.com/v1".into());
    let r = client(&t).chat(&c, &[], &[], &CancelToken::new(), |_| {});
    assert!(matches!(r, Err(Error::InsecureUrl(_))));
    assert_eq!(t.count(), 0);
}

#[test]
fn reasoning_model_400_is_retried_without_the_rejected_param() {
    let reject_max = r#"{"error":{"message":"Unsupported parameter","param":"max_tokens"}}"#;
    let reject_temp = r#"{"error":{"message":"Unsupported value","param":"temperature"}}"#;
    let ok = sse(&[
        r#"{"choices":[{"delta":{"content":"ok"},"finish_reason":"stop"}]}"#,
        "[DONE]",
    ]);
    let t = Canned::new(&[(400, reject_max), (400, reject_temp), (200, &ok)]);
    let mut c = cfg(ProviderKind::OpenAiCompatible);
    c.max_tokens = Some(256);
    let m = client(&t)
        .chat(&c, &[Message::user("hi")], &[], &CancelToken::new(), |_| {})
        .unwrap();
    assert_eq!(m.content, "ok");
    assert_eq!(t.count(), 3);
    let b = t.body(2);
    assert_eq!(b["max_completion_tokens"], 256);
    assert!(b.get("max_tokens").is_none() && b.get("temperature").is_none());
}

#[test]
fn other_400_is_an_http_error() {
    let t = Canned::new(&[(400, r#"{"error":{"message":"bad","param":"model"}}"#)]);
    let r = client(&t).chat(
        &cfg(ProviderKind::OpenAiCompatible),
        &[],
        &[],
        &CancelToken::new(),
        |_| {},
    );
    assert!(matches!(r, Err(Error::Http { status: 400, .. })));
}

#[test]
fn length_finish_drops_incomplete_tool_call_and_reports_max_tokens() {
    let body = sse(&[
        r#"{"choices":[{"delta":{"content":"hm","tool_calls":[{"index":0,"id":"c0","function":{"name":"searchInPage","arguments":"{\"query\":\"ru"}}]}}]}"#,
        r#"{"choices":[{"delta":{},"finish_reason":"length"}]}"#,
        "[DONE]",
    ]);
    let m = run(ProviderKind::OpenRouter, &body).0.unwrap();
    assert_eq!(m.finish_reason, Some(FinishReason::MaxTokens));
    assert!(m.tool_calls.is_empty());
    assert_eq!(m.content, "hm");
}

#[test]
fn gemini_keeps_every_system_message() {
    let t = Canned::new(&[(200, "")]);
    let msgs = [
        Message::system("Be brief"),
        Message::system("Answer in French"),
        Message::user("hi"),
    ];
    let _ = client(&t).chat(
        &cfg(ProviderKind::Gemini),
        &msgs,
        &[],
        &CancelToken::new(),
        |_| {},
    );
    let parts = &t.body(0)["system_instruction"]["parts"];
    assert_eq!(parts.as_array().unwrap().len(), 2);
}

#[test]
fn provider_error_message_never_contains_the_key() {
    let body = sse(&[&format!(r#"{{"error":{{"message":"bad key {KEY}"}}}}"#)]);
    match run(ProviderKind::OpenRouter, &body).0 {
        Err(Error::Provider(m)) => assert!(!m.contains(KEY) && m.contains("***")),
        other => panic!("{other:?}"),
    }
}
