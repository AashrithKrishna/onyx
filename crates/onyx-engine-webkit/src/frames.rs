//! The seam the password manager (and anything else that must not trust the page) uses to know
//! WHICH frame spoke and to answer only that frame: the frame's security origin as WebKit
//! reports it (never the page's own claim), and `callAsyncJavaScript` into one frame in one
//! content world with arguments passed as values, never spliced into the script text.

use block2::RcBlock;
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_foundation::{NSDictionary, NSError, NSNumber, NSString};
use objc2_web_kit::{WKContentWorld, WKFrameInfo, WKScriptMessage};

use crate::WebKitPage;

/// A frame's security origin as WebKit reports it. `port` is 0 for the scheme's default.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrameOrigin {
    pub scheme: String,
    pub host: String,
    pub port: i64,
    pub is_main_frame: bool,
}

/// Anything that knows the origin of the frame it came from.
pub trait OriginSource {
    fn frame_origin(&self) -> FrameOrigin;
}

/// The origin of `frame` (main thread).
pub fn frame_origin(frame: &WKFrameInfo) -> FrameOrigin {
    // SAFETY: property getters on live frame info, on the main thread.
    unsafe {
        let o = frame.securityOrigin();
        FrameOrigin {
            scheme: o.protocol().to_string(),
            host: o.host().to_string(),
            port: o.port() as i64,
            is_main_frame: frame.isMainFrame(),
        }
    }
}

impl OriginSource for WKScriptMessage {
    /// The security origin of the frame that posted this message.
    fn frame_origin(&self) -> FrameOrigin {
        // SAFETY: a property getter on a message delivered on the main thread.
        let frame = unsafe { self.frameInfo() };
        frame_origin(&frame)
    }
}

/// A value passed to a script as an argument.
#[derive(Clone, Debug, PartialEq)]
pub enum JsArg {
    Str(String),
    Bool(bool),
    Num(f64),
}

impl JsArg {
    fn to_object(&self) -> Retained<AnyObject> {
        match self {
            JsArg::Str(s) => Retained::into_super(Retained::into_super(NSString::from_str(s))),
            JsArg::Bool(b) => Retained::into_super(Retained::into_super(Retained::into_super(
                NSNumber::new_bool(*b),
            ))),
            JsArg::Num(n) => Retained::into_super(Retained::into_super(Retained::into_super(
                NSNumber::new_f64(*n),
            ))),
        }
    }
}

impl WebKitPage {
    /// Runs `body` as an async function (it may `await` and `return`) in `frame` only, in the
    /// content world named `world`, with `args` available as variables. Hands the result, as a
    /// JSON string, to `done`; `None` on a script error or `undefined`. Build `body` from a
    /// constant: values go in `args`.
    pub fn call_async_js_in_frame(
        &self,
        frame: &WKFrameInfo,
        world: &str,
        body: &str,
        args: &[(&str, JsArg)],
        done: Box<dyn FnOnce(Option<String>)>,
    ) {
        let wrapped = format!("return JSON.stringify(await (async () => {{ {body}\n}})());");
        let done = std::cell::Cell::new(Some(done));
        let block = RcBlock::new(move |r: *mut AnyObject, _e: *mut NSError| {
            // SAFETY: WebKit passes the script's result (an NSString) or nil.
            let text = unsafe { r.as_ref() }
                .and_then(|o| o.downcast_ref::<NSString>())
                .map(|s| s.to_string());
            if let Some(done) = done.take() {
                done(text);
            }
        });
        let keys: Vec<Retained<NSString>> =
            args.iter().map(|(k, _)| NSString::from_str(k)).collect();
        let key_refs: Vec<&NSString> = keys.iter().map(|k| &**k).collect();
        let values: Vec<Retained<AnyObject>> = args.iter().map(|(_, v)| v.to_object()).collect();
        let value_refs: Vec<&AnyObject> = values.iter().map(|v| &**v).collect();
        let dict = NSDictionary::<NSString, AnyObject>::from_slices(&key_refs, &value_refs);
        let view = self.web_view();
        // SAFETY: the block is retained by WebKit until it runs on the main thread.
        unsafe {
            view.callAsyncJavaScript_arguments_inFrame_inContentWorld_completionHandler(
                &NSString::from_str(&wrapped),
                Some(&dict),
                Some(frame),
                &WKContentWorld::worldWithName(
                    &NSString::from_str(world),
                    MainThreadMarker::from(view),
                ),
                Some(&block),
            )
        };
    }
}
