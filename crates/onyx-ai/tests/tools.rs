mod common;
use common::*;
use onyx_ai::*;
use serde_json::{Value, json};
use std::cell::RefCell;

#[test]
fn schemas_match_nook() {
    let names: Vec<_> = ReadOnlyTool::ALL.iter().map(|t| t.name()).collect();
    assert_eq!(
        names,
        [
            "readPageContent",
            "summarizePage",
            "searchInPage",
            "getSelectedText",
            "getTabList"
        ]
    );
    let s = ReadOnlyTool::SearchInPage.schema();
    assert_eq!(s["required"], json!(["query"]));
    let r = ReadOnlyTool::ReadPageContent.schema();
    assert!(r["properties"]["maxLength"].is_object() && r["properties"]["selector"].is_object());
    for t in ReadOnlyTool::ALL {
        assert_eq!(ReadOnlyTool::from_name(t.name()), Some(t));
        assert_eq!(t.schema()["type"], "object");
    }
}

#[test]
fn no_acting_tool_names_resolve() {
    for n in [
        "clickElement",
        "fillField",
        "navigateToURL",
        "switchTab",
        "createTab",
        "executeJavaScript",
        "getInteractiveElements",
        "extractStructuredData",
    ] {
        assert_eq!(ReadOnlyTool::from_name(n), None, "{n}");
    }
}

#[derive(Default)]
struct Host {
    calls: RefCell<Vec<(ReadOnlyTool, Value)>>,
    reply: Option<Result<String, String>>,
    cancel: Option<CancelToken>,
}

impl ToolHost for Host {
    fn call(&self, tool: ReadOnlyTool, args: &Value) -> Result<String, String> {
        self.calls.borrow_mut().push((tool, args.clone()));
        if let Some(c) = &self.cancel {
            c.cancel();
        }
        self.reply
            .clone()
            .unwrap_or_else(|| Ok("page says rust".into()))
    }
}

fn call_stream(name: &str, args: &str) -> String {
    let rec = json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c0","function":{"name":name,"arguments":args}}]},"finish_reason":"tool_calls"}]});
    sse(&[&rec.to_string(), "[DONE]"])
}

fn text_stream(t: &str) -> String {
    let rec = json!({"choices":[{"delta":{"content":t},"finish_reason":"stop"}]});
    sse(&[&rec.to_string(), "[DONE]"])
}

fn run(
    t: &std::sync::Arc<Canned>,
    host: &Host,
    cancel: &CancelToken,
) -> Result<Vec<Message>, Error> {
    client(t).chat_with_tools(
        &cfg(ProviderKind::OpenRouter),
        &[Message::user("find rust")],
        host,
        cancel,
        |_| {},
    )
}

#[test]
fn tool_round_trip() {
    let t = Canned::new(&[
        (200, &call_stream("searchInPage", "{\"query\":\"rust\"}")),
        (200, &text_stream("It mentions rust.")),
    ]);
    let host = Host::default();
    let msgs = run(&t, &host, &CancelToken::new()).unwrap();
    assert_eq!(
        host.calls.borrow().as_slice(),
        [(ReadOnlyTool::SearchInPage, json!({"query":"rust"}))]
    );
    assert_eq!(msgs.len(), 3);
    assert_eq!(msgs[0].tool_calls[0].name, "searchInPage");
    assert_eq!(msgs[1].role, Role::Tool);
    assert_eq!(msgs[1].tool_results[0].content, "page says rust");
    assert_eq!(msgs[2].content, "It mentions rust.");
    let second = t.body(1)["messages"].to_string();
    assert!(second.contains("page says rust") && second.contains("\"tool_call_id\":\"c0\""));
}

#[test]
fn unknown_tool_call_is_error_result_and_host_untouched() {
    let t = Canned::new(&[
        (200, &call_stream("clickElement", "{\"selector\":\"a\"}")),
        (200, &text_stream("sorry")),
    ]);
    let host = Host::default();
    let msgs = run(&t, &host, &CancelToken::new()).unwrap();
    assert!(host.calls.borrow().is_empty());
    assert!(msgs[1].tool_results[0].is_error);
    assert!(msgs[1].tool_results[0].content.contains("Unknown tool"));
}

#[test]
fn host_error_goes_back_as_error_result() {
    let t = Canned::new(&[
        (200, &call_stream("getTabList", "{}")),
        (200, &text_stream("ok")),
    ]);
    let host = Host {
        reply: Some(Err("no page".into())),
        ..Host::default()
    };
    let msgs = run(&t, &host, &CancelToken::new()).unwrap();
    assert!(msgs[1].tool_results[0].is_error);
    assert_eq!(msgs[1].tool_results[0].content, "no page");
}

#[test]
fn long_tool_result_is_capped_on_char_boundary() {
    let t = Canned::new(&[
        (200, &call_stream("summarizePage", "{}")),
        (200, &text_stream("ok")),
    ]);
    let host = Host {
        reply: Some(Ok("é".repeat(MAX_TOOL_RESULT_CHARS + 100))),
        ..Host::default()
    };
    let msgs = run(&t, &host, &CancelToken::new()).unwrap();
    let c = &msgs[1].tool_results[0].content;
    assert!(c.starts_with(&"é".repeat(MAX_TOOL_RESULT_CHARS)) && c.ends_with("[truncated]"));
    assert!(c.chars().count() < MAX_TOOL_RESULT_CHARS + 20);
}

#[test]
fn loop_stops_after_eight_steps_with_too_many_steps() {
    let looping = call_stream("getTabList", "{}");
    let t = Canned::new(&[(200, looping.as_str()); 8]);
    let r = run(&t, &Host::default(), &CancelToken::new());
    assert!(matches!(r, Err(Error::TooManySteps)));
    assert_eq!(t.count(), 8);
}

#[test]
fn cancel_during_tool_loop_returns_cancelled() {
    let t = Canned::new(&[
        (200, &call_stream("getTabList", "{}")),
        (200, &text_stream("never")),
    ]);
    let cancel = CancelToken::new();
    let host = Host {
        cancel: Some(cancel.clone()),
        ..Host::default()
    };
    let r = run(&t, &host, &cancel);
    assert!(matches!(r, Err(Error::Cancelled)));
    assert_eq!(t.count(), 1);
}
