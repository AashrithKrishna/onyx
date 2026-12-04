use crate::transport::CancelToken;
use crate::types::Error;
use std::io::{BufRead, BufReader, Read};

pub enum Flow {
    Continue,
    Done,
}

const MAX_LINE: usize = 1 << 20;
const MAX_EVENT: usize = 4 << 20;

fn next_line(r: &mut impl BufRead, buf: &mut String) -> Result<bool, Error> {
    buf.clear();
    // Bounded so a server that never sends a newline cannot grow the buffer without limit.
    match r.by_ref().take(MAX_LINE as u64 + 1).read_line(buf) {
        Ok(0) => Ok(false),
        Ok(_) if buf.len() > MAX_LINE => Err(Error::Parse("stream line too long".into())),
        Ok(_) => {
            while buf.ends_with('\n') || buf.ends_with('\r') {
                buf.pop();
            }
            Ok(true)
        }
        Err(e) => Err(Error::Transport(e.to_string())),
    }
}

/// Calls `f` with each SSE event's joined `data:` payload. Returns at EOF or when `f` says Done.
pub fn read_sse(
    body: impl Read,
    cancel: &CancelToken,
    mut f: impl FnMut(&str) -> Result<Flow, Error>,
) -> Result<(), Error> {
    let mut r = BufReader::new(body);
    let (mut line, mut data) = (String::new(), String::new());
    loop {
        if cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        let more = next_line(&mut r, &mut line)?;
        if more && !line.is_empty() {
            if let Some(rest) = line.strip_prefix("data:") {
                if data.len() + rest.len() > MAX_EVENT {
                    return Err(Error::Parse("stream event too large".into()));
                }
                if !data.is_empty() {
                    data.push('\n');
                }
                data.push_str(rest.strip_prefix(' ').unwrap_or(rest));
            }
            continue; // comments (`:`), `event:` and `id:` lines are ignored
        }
        if !data.is_empty() {
            if cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
            let flow = f(&data)?;
            data.clear();
            if matches!(flow, Flow::Done) {
                return Ok(());
            }
        }
        if !more {
            return Ok(());
        }
    }
}

pub fn read_ndjson(
    body: impl Read,
    cancel: &CancelToken,
    mut f: impl FnMut(&str) -> Result<Flow, Error>,
) -> Result<(), Error> {
    let mut r = BufReader::new(body);
    let mut line = String::new();
    loop {
        if cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        if !next_line(&mut r, &mut line)? {
            return Ok(());
        }
        if !line.trim().is_empty() && matches!(f(&line)?, Flow::Done) {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::{Method, Request};

    fn collect_sse(s: &str) -> Vec<String> {
        let mut out = vec![];
        read_sse(s.as_bytes(), &CancelToken::new(), |d| {
            out.push(d.to_string());
            Ok(Flow::Continue)
        })
        .unwrap();
        out
    }

    #[test]
    fn sse_joins_multiline_data_and_skips_comments() {
        let s = ": OPENROUTER PROCESSING\n\nevent: x\nid: 7\ndata: a\r\ndata: b\r\n\r\n\n: ping\ndata:c\n\ndata: last";
        assert_eq!(collect_sse(s), vec!["a\nb", "c", "last"]);
    }

    #[test]
    fn sse_done_stops_reading() {
        let mut out = vec![];
        read_sse(
            "data: 1\n\ndata: stop\n\ndata: 3\n\n".as_bytes(),
            &CancelToken::new(),
            |d| {
                out.push(d.to_string());
                Ok(if d == "stop" {
                    Flow::Done
                } else {
                    Flow::Continue
                })
            },
        )
        .unwrap();
        assert_eq!(out, vec!["1", "stop"]);
    }

    #[test]
    fn oversized_line_and_event_are_errors() {
        let long = format!("data: {}\n\n", "x".repeat(MAX_LINE + 1));
        assert!(read_sse(long.as_bytes(), &CancelToken::new(), |_| Ok(Flow::Continue)).is_err());
        let many = "data: xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx\n".repeat(60_000);
        assert!(read_sse(many.as_bytes(), &CancelToken::new(), |_| Ok(Flow::Continue)).is_err());
    }

    #[test]
    fn ndjson_skips_blank_lines() {
        let mut out = vec![];
        read_ndjson(
            "{\"a\":1}\n\n  \n{\"b\":2}\n".as_bytes(),
            &CancelToken::new(),
            |d| {
                out.push(d.to_string());
                Ok(Flow::Continue)
            },
        )
        .unwrap();
        assert_eq!(out, vec!["{\"a\":1}", "{\"b\":2}"]);
    }

    #[test]
    fn cancel_before_next_record_returns_cancelled() {
        let cancel = CancelToken::new();
        let mut seen = vec![];
        let r = read_sse("data: 1\n\ndata: 2\n\n".as_bytes(), &cancel, |d| {
            seen.push(d.to_string());
            cancel.cancel();
            Ok(Flow::Continue)
        });
        assert!(matches!(r, Err(Error::Cancelled)));
        assert_eq!(seen, vec!["1"]);
    }

    #[test]
    fn request_debug_hides_secret() {
        let req = Request {
            method: Method::Post,
            url: "https://x.test".into(),
            headers: vec![("Authorization".into(), "Bearer sk-test-123".into())],
            body: None,
        };
        let d = format!("{req:?}");
        assert!(!d.contains("sk-test-123") && d.contains("Authorization"));
    }
}
