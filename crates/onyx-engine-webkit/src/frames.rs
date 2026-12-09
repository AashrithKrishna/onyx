//! The seam the password manager (and anything else that must not trust the page) uses to know
//! WHICH frame spoke and to answer only that frame: the frame's security origin as WebKit
//! reports it (never the page's own claim), and `callAsyncJavaScript` into one frame in one
//! content world with arguments passed as values, never spliced into the script text.

use std::rc::Rc;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_foundation::{NSDictionary, NSError, NSNumber, NSString};
use objc2_web_kit::{
    WKContentWorld, WKFrameInfo, WKScriptMessage, WKScriptMessageHandler, WKUserContentController,
};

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

/// A message from any frame: its string body (`None` for another type) and the frame that
/// posted it, whose origin the caller reads with [`frame_origin`].
pub struct FrameMessage {
    pub body: Option<String>,
    pub frame: Retained<WKFrameInfo>,
}

struct FrameHandlerIvars {
    on_message: Rc<dyn Fn(FrameMessage)>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and this class does not implement Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxFrameMessageHandler"]
    #[ivars = FrameHandlerIvars]
    struct FrameHandler;

    // SAFETY: NSObjectProtocol has no extra requirements.
    unsafe impl NSObjectProtocol for FrameHandler {}

    // SAFETY: the method signature matches WKScriptMessageHandler.
    unsafe impl WKScriptMessageHandler for FrameHandler {
        #[unsafe(method(userContentController:didReceiveScriptMessage:))]
        fn did_receive(&self, _c: &WKUserContentController, message: &WKScriptMessage) {
            // SAFETY: property getters on a message delivered on the main thread.
            let (frame, body) = unsafe {
                (
                    message.frameInfo(),
                    message
                        .body()
                        .downcast::<NSString>()
                        .ok()
                        .map(|s| s.to_string()),
                )
            };
            (self.ivars().on_message)(FrameMessage { body, frame });
        }
    }
);

impl WebKitPage {
    /// Registers message handler `name` in the isolated content world `world_name` for EVERY
    /// frame of the page (the tweak handler is main-frame only). The caller must take the
    /// origin from `FrameMessage::frame`, never from the body. Replaces an earlier handler of
    /// the same name. Keep `on_message` free of strong references to the page.
    pub fn install_frame_message_handler(
        &self,
        name: &str,
        world_name: &str,
        on_message: Rc<dyn Fn(FrameMessage)>,
    ) {
        let mtm = MainThreadMarker::from(self.web_view());
        let this = FrameHandler::alloc(mtm).set_ivars(FrameHandlerIvars { on_message });
        // SAFETY: NSObject's designated initialiser.
        let handler: Retained<FrameHandler> = unsafe { msg_send![super(this), init] };
        // SAFETY: registration on the main thread; the controller retains the handler.
        unsafe {
            let controller = self.web_view().configuration().userContentController();
            let w = WKContentWorld::worldWithName(&NSString::from_str(world_name), mtm);
            let name = NSString::from_str(name);
            controller.removeScriptMessageHandlerForName_contentWorld(&name, &w);
            controller.addScriptMessageHandler_contentWorld_name(
                ProtocolObject::from_ref(&*handler),
                &w,
                &name,
            );
        }
    }
}
