use crate::types::Error;
use std::fmt;
use std::io::Read;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
}

#[derive(Clone)]
pub struct Request {
    pub method: Method,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
}

impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

// Header values carry API keys, so Debug prints names only.
impl fmt::Debug for Request {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names: Vec<&str> = self.headers.iter().map(|(k, _)| k.as_str()).collect();
        f.debug_struct("Request")
            .field("method", &self.method)
            .field("url", &self.url)
            .field("headers", &names)
            .field("body_len", &self.body.as_ref().map(Vec::len))
            .finish()
    }
}

pub struct Response {
    pub status: u16,
    pub body: Box<dyn Read + Send>,
}

/// Blocking HTTP. Tests inject canned responses; the app uses [`UreqTransport`].
pub trait Transport: Send + Sync {
    fn send(&self, req: &Request) -> Result<Response, Error>;
}

/// Shared cancel flag. Checked between stream records, so a read blocked in the socket is not
/// interrupted until the next bytes (or the server) arrive.
#[derive(Clone, Default, Debug)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

pub struct UreqTransport {
    agent: ureq::Agent,
}

impl UreqTransport {
    pub fn new() -> Self {
        let agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            // A redirect could carry the key header to another origin; 3xx comes back as an HTTP error.
            .max_redirects(0)
            .timeout_connect(Some(Duration::from_secs(15)))
            // Platform TLS (Security.framework / Schannel): no C toolchain, uses the system trust store.
            .tls_config(
                ureq::tls::TlsConfig::builder()
                    .provider(ureq::tls::TlsProvider::NativeTls)
                    .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                    .build(),
            )
            .build()
            .into();
        UreqTransport { agent }
    }
}

impl Default for UreqTransport {
    fn default() -> Self {
        Self::new()
    }
}

impl Transport for UreqTransport {
    fn send(&self, req: &Request) -> Result<Response, Error> {
        let net = |e: ureq::Error| Error::Transport(e.to_string());
        let resp = match (req.method, &req.body) {
            (Method::Get, _) => {
                let mut r = self.agent.get(&req.url);
                for (k, v) in &req.headers {
                    r = r.header(k, v);
                }
                r.call().map_err(net)?
            }
            (Method::Post, body) => {
                let mut r = self.agent.post(&req.url);
                for (k, v) in &req.headers {
                    r = r.header(k, v);
                }
                r.send(body.as_deref().unwrap_or_default()).map_err(net)?
            }
        };
        let status = resp.status().as_u16();
        Ok(Response {
            status,
            body: Box::new(resp.into_body().into_reader()),
        })
    }
}
