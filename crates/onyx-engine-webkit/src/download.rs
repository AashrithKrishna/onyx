//! WKDownload: the host picks the destination (or cancels) and hears how it ended. The engine
//! never opens a downloaded file; the host quarantines it.

use std::cell::RefCell;
use std::path::PathBuf;
use std::ptr::NonNull;
use std::rc::Rc;

use block2::{DynBlock, RcBlock};
use objc2::rc::Retained;
use objc2::runtime::{NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send};
use objc2_foundation::{NSArray, NSData, NSError, NSHTTPCookie, NSString, NSURL, NSURLResponse};
use objc2_web_kit::{WKDownload, WKDownloadDelegate};
use onyx_engine::{DownloadAnswer, DownloadContext, DownloadRequest, PageHost};
use uuid::Uuid;

use crate::delegate::{NavigationDelegate, to_url};
use crate::reply::Reply;

pub(crate) struct Ivars {
    host: Rc<dyn PageHost>,
    path: RefCell<Option<PathBuf>>,
    tracker: RefCell<Option<Uuid>>,
    /// Option was held on the click that started this download.
    option_click: bool,
}

thread_local! {
    /// WKDownload holds its delegate weakly: each lives here until its download ends.
    static LIVE: RefCell<Vec<Retained<DownloadDelegate>>> = const { RefCell::new(Vec::new()) };
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and this class does not implement Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxDownloadDelegate"]
    #[ivars = Ivars]
    pub(crate) struct DownloadDelegate;

    // SAFETY: NSObjectProtocol has no extra requirements.
    unsafe impl NSObjectProtocol for DownloadDelegate {}

    // SAFETY: the method signatures match the WKDownloadDelegate protocol.
    unsafe impl WKDownloadDelegate for DownloadDelegate {
        #[unsafe(method(download:decideDestinationUsingResponse:suggestedFilename:completionHandler:))]
        fn decide(
            &self,
            download: &WKDownload,
            response: &NSURLResponse,
            suggested: &NSString,
            handler: &DynBlock<dyn Fn(*mut NSURL)>,
        ) {
            self.decide_destination(download, response, suggested, handler.copy());
        }

        #[unsafe(method(downloadDidFinish:))]
        fn did_finish(&self, _download: &WKDownload) {
            self.end(Ok(()));
        }

        #[unsafe(method(download:didFailWithError:resumeData:))]
        fn did_fail(&self, _download: &WKDownload, error: &NSError, _resume: Option<&NSData>) {
            self.end(Err(error.localizedDescription().to_string()));
        }
    }
);

impl DownloadDelegate {
    fn new(mtm: MainThreadMarker, host: Rc<dyn PageHost>, option_click: bool) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(Ivars {
            host,
            path: RefCell::default(),
            tracker: RefCell::default(),
            option_click,
        });
        // SAFETY: NSObject's designated initialiser.
        unsafe { msg_send![super(this), init] }
    }

    fn decide_destination(
        &self,
        download: &WKDownload,
        response: &NSURLResponse,
        suggested: &NSString,
        handler: RcBlock<dyn Fn(*mut NSURL)>,
    ) {
        // SAFETY: property getters on live objects, on the main thread.
        let (url, clicked) = unsafe {
            (
                download.originalRequest().and_then(|r| r.URL()),
                download.isUserInitiated(),
            )
        };
        let Some(url) = url
            .and_then(|u| to_url(&u))
            .or_else(|| response.URL().and_then(|u| to_url(&u)))
        else {
            self.forget();
            return handler.call((std::ptr::null_mut(),));
        };
        let len = response.expectedContentLength();
        let final_url = response
            .URL()
            .and_then(|u| to_url(&u))
            .filter(|f| *f != url);
        let option_click = self.ivars().option_click;
        // SAFETY: property getters on live objects, on the main thread.
        let (method, referrer, page_url, web_view) = unsafe {
            let original = download.originalRequest();
            (
                original
                    .as_ref()
                    .and_then(|r| r.HTTPMethod())
                    .map(|m| m.to_string())
                    .unwrap_or_default(),
                original
                    .as_ref()
                    .and_then(|r| r.valueForHTTPHeaderField(&NSString::from_str("Referer")))
                    .map(|r| r.to_string()),
                download
                    .originatingFrame()
                    .request()
                    .URL()
                    .and_then(|u| to_url(&u)),
                download.webView(),
            )
        };
        let user_agent = web_view
            .as_ref()
            // SAFETY: a property getter on a live web view, on the main thread.
            .and_then(|w| unsafe { w.customUserAgent() })
            .map(|u| u.to_string())
            .filter(|u| !u.is_empty())
            .unwrap_or_else(crate::caps::fetch::document_user_agent);
        let req = DownloadRequest {
            url,
            suggested_filename: suggested.to_string(),
            mime: response.MIMEType().map(|m| m.to_string()),
            expected_len: u64::try_from(len).ok(),
            clicked,
            context: DownloadContext {
                method,
                referrer,
                page_url,
                final_url,
                user_agent: Some(user_agent),
                cookies: None,
                final_url_cookies: None,
                option_click,
            },
        };
        let me = self.retain();
        let dl = download.retain();
        let Some(web_view) = web_view else {
            return me.ask(&dl, req, handler);
        };
        // The cookies the page itself sent, so a download behind a login works elsewhere too.
        let pending = RefCell::new(Some((me, dl, req, handler)));
        let block = RcBlock::new(move |cookies: NonNull<NSArray<NSHTTPCookie>>| {
            let Some((me, dl, mut req, handler)) = pending.borrow_mut().take() else {
                return;
            };
            // SAFETY: WebKit passes a valid array for the duration of the call.
            let cookies: Vec<Retained<NSHTTPCookie>> = unsafe { cookies.as_ref() }.iter().collect();
            req.context.cookies = cookie_header(&cookies, &req.url);
            req.context.final_url_cookies = req
                .context
                .final_url
                .as_ref()
                .filter(|f| f.host_str() != req.url.host_str())
                .and_then(|f| cookie_header(&cookies, f));
            me.ask(&dl, req, handler);
        });
        // SAFETY: main thread; WebKit retains the block until it runs.
        unsafe {
            web_view
                .configuration()
                .websiteDataStore()
                .httpCookieStore()
                .getAllCookies(&block);
        }
    }

    /// Asks the host where `req` goes and answers WebKit.
    fn ask(
        &self,
        download: &WKDownload,
        req: DownloadRequest,
        handler: RcBlock<dyn Fn(*mut NSURL)>,
    ) {
        let me = self.retain();
        let (dl, watch_url, expected) = (download.retain(), req.url.clone(), req.expected_len);
        // Dropped unanswered means cancel, never an abort.
        let reply = Reply::new(DownloadAnswer::Cancel, move |answer| match answer {
            DownloadAnswer::Save(path) => {
                let file = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
                *me.ivars().tracker.borrow_mut() = crate::caps::download_progress::begin(
                    &dl,
                    &watch_url,
                    &name.unwrap_or_default(),
                    expected,
                );
                *me.ivars().path.borrow_mut() = Some(path);
                handler.call((Retained::as_ptr(&file).cast_mut(),));
            }
            DownloadAnswer::Cancel => {
                me.forget();
                handler.call((std::ptr::null_mut(),));
            }
        });
        self.ivars()
            .host
            .download(req, Box::new(move |answer| reply.answer(answer)));
    }

    /// Reports the end of a download the host chose a file for, then lets the delegate go.
    fn end(&self, result: Result<(), String>) {
        let path = self.ivars().path.borrow_mut().take();
        if let Some(id) = self.ivars().tracker.borrow_mut().take() {
            let result = match (&result, &path) {
                (Ok(()), Some(p)) => Ok(p.clone()),
                (Ok(()), None) => Err("The file went missing.".to_string()),
                (Err(e), _) => Err(e.clone()),
            };
            crate::caps::download_progress::end(id, result);
        }
        if let Some(path) = path {
            self.ivars().host.download_finished(&path, result);
        }
        self.forget();
    }

    fn forget(&self) {
        LIVE.with(|l| l.borrow_mut().retain(|d| !std::ptr::eq(&**d, self)));
    }
}

/// Gives a download its delegate. Without a host there is nobody to ask, so it is cancelled.
pub(crate) fn attach(delegate: &NavigationDelegate, download: &WKDownload, option_click: bool) {
    let Some(host) = delegate.host() else {
        // SAFETY: cancelling a live download on the main thread; no resume data is wanted.
        return unsafe { download.cancel(None) };
    };
    let d = DownloadDelegate::new(delegate.mtm(), host, option_click);
    // SAFETY: `d` is kept alive in LIVE until the download ends.
    unsafe { download.setDelegate(Some(ProtocolObject::from_ref(&*d))) };
    LIVE.with(|l| l.borrow_mut().push(d));
}

/// The `Cookie` header `cookies` give a request to `url`, or `None` when none match.
fn cookie_header(cookies: &[Retained<NSHTTPCookie>], url: &url::Url) -> Option<String> {
    let host = url.host_str()?;
    let pairs: Vec<String> = cookies
        .iter()
        .filter(|c| {
            crate::caps::fetch::cookie_matches(
                &c.domain().to_string(),
                &c.path().to_string(),
                c.isSecure(),
                host,
                url.path(),
                url.scheme() == "https",
            )
        })
        .map(|c| format!("{}={}", c.name(), c.value()))
        .collect();
    (!pairs.is_empty()).then(|| pairs.join("; "))
}
