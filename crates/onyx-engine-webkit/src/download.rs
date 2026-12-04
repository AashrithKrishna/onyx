//! WKDownload: the host picks the destination (or cancels) and hears how it ended. The engine
//! never opens a downloaded file; the host quarantines it.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use block2::{DynBlock, RcBlock};
use objc2::rc::Retained;
use objc2::runtime::{NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send};
use objc2_foundation::{NSData, NSError, NSString, NSURL, NSURLResponse};
use objc2_web_kit::{WKDownload, WKDownloadDelegate};
use onyx_engine::{DownloadAnswer, DownloadRequest, PageHost};
use uuid::Uuid;

use crate::delegate::{NavigationDelegate, to_url};
use crate::reply::Reply;

pub(crate) struct Ivars {
    host: Rc<dyn PageHost>,
    path: RefCell<Option<PathBuf>>,
    tracker: RefCell<Option<Uuid>>,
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
    fn new(mtm: MainThreadMarker, host: Rc<dyn PageHost>) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(Ivars {
            host,
            path: RefCell::default(),
            tracker: RefCell::default(),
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
        let req = DownloadRequest {
            url,
            suggested_filename: suggested.to_string(),
            mime: response.MIMEType().map(|m| m.to_string()),
            expected_len: u64::try_from(len).ok(),
            clicked,
        };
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
pub(crate) fn attach(delegate: &NavigationDelegate, download: &WKDownload) {
    let Some(host) = delegate.host() else {
        // SAFETY: cancelling a live download on the main thread; no resume data is wanted.
        return unsafe { download.cancel(None) };
    };
    let d = DownloadDelegate::new(delegate.mtm(), host);
    // SAFETY: `d` is kept alive in LIVE until the download ends.
    unsafe { download.setDelegate(Some(ProtocolObject::from_ref(&*d))) };
    LIVE.with(|l| l.borrow_mut().push(d));
}
