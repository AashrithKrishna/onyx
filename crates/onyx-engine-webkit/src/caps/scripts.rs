//! Tweak user scripts and the narrow message handler Boosts and social save talk through.
//!
//! The engine knows nothing of Boosts: the app hands over [`UserScriptSpec`]s. Replacing them
//! removes only the scripts the same [`TweakScripts`] table installed (never the page's own
//! script or the ad blocker's).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_foundation::{NSError, NSString};
use objc2_web_kit::{
    WKContentWorld, WKScriptMessage, WKScriptMessageHandler, WKUserContentController, WKUserScript,
    WKUserScriptInjectionTime,
};

use crate::view::WebKitPage;

/// Longest message body the handler passes on.
pub const MAX_MESSAGE_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScriptWorld {
    /// The page's own JS world.
    Page,
    /// A named isolated world.
    Isolated(String),
}

/// One script to install. `id` is the app's own name for it, kept in the table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserScriptSpec {
    pub id: String,
    pub source: String,
    pub world: ScriptWorld,
    pub at_start: bool,
    pub main_frame_only: bool,
}

fn world(mtm: MainThreadMarker, w: &ScriptWorld) -> Retained<WKContentWorld> {
    // SAFETY: class getters on the main thread.
    unsafe {
        match w {
            ScriptWorld::Page => WKContentWorld::pageWorld(mtm),
            ScriptWorld::Isolated(name) => {
                WKContentWorld::worldWithName(&NSString::from_str(name), mtm)
            }
        }
    }
}

type Installed = (String, Retained<WKUserScript>);

/// A page's tweak scripts. Cheap to clone: it holds the page's content controller (which owns
/// scripts, not the page) and the table of what it installed. Make one per page and keep it.
#[derive(Clone)]
pub struct TweakScripts {
    controller: Retained<WKUserContentController>,
    mtm: MainThreadMarker,
    installed: Rc<RefCell<Vec<Installed>>>,
}

impl TweakScripts {
    /// Replaces every script this table installed with `specs`.
    pub fn set(&self, specs: &[UserScriptSpec]) {
        // SAFETY: content controller mutation on the main thread. Scripts that are not ours
        // are put back in their original order.
        unsafe {
            let all = self.controller.userScripts();
            let ours = std::mem::take(&mut *self.installed.borrow_mut());
            let keep: Vec<Retained<WKUserScript>> = all
                .iter()
                .filter(|s| !ours.iter().any(|(_, o)| std::ptr::eq(&**o, &**s)))
                .collect();
            self.controller.removeAllUserScripts();
            for s in &keep {
                self.controller.addUserScript(s);
            }
            let mut table = Vec::with_capacity(specs.len());
            for spec in specs {
                let time = if spec.at_start {
                    WKUserScriptInjectionTime::AtDocumentStart
                } else {
                    WKUserScriptInjectionTime::AtDocumentEnd
                };
                let script =
                    WKUserScript::initWithSource_injectionTime_forMainFrameOnly_inContentWorld(
                        WKUserScript::alloc(self.mtm),
                        &NSString::from_str(&spec.source),
                        time,
                        spec.main_frame_only,
                        &world(self.mtm, &spec.world),
                    );
                self.controller.addUserScript(&script);
                table.push((spec.id.clone(), script));
            }
            *self.installed.borrow_mut() = table;
        }
    }

    /// The ids installed now, in order.
    pub fn ids(&self) -> Vec<String> {
        self.installed
            .borrow()
            .iter()
            .map(|(i, _)| i.clone())
            .collect()
    }
}

/// Whether a message may reach the app: main frame only, from a host the filter accepts, with a
/// string body of a sane size. Anything else is dropped.
pub(crate) fn accept(
    main_frame: bool,
    host: &str,
    filter: &dyn Fn(&str) -> bool,
    body: Option<String>,
) -> Option<String> {
    let body = body?;
    (main_frame && body.len() <= MAX_MESSAGE_BYTES && filter(host)).then_some(body)
}

struct HandlerIvars {
    filter: Rc<dyn Fn(&str) -> bool>,
    on_message: Rc<dyn Fn(String)>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and this class does not implement Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxTweakMessageHandler"]
    #[ivars = HandlerIvars]
    struct TweakHandler;

    // SAFETY: NSObjectProtocol has no extra requirements.
    unsafe impl NSObjectProtocol for TweakHandler {}

    // SAFETY: the method signature matches WKScriptMessageHandler.
    unsafe impl WKScriptMessageHandler for TweakHandler {
        #[unsafe(method(userContentController:didReceiveScriptMessage:))]
        fn did_receive(&self, _c: &WKUserContentController, message: &WKScriptMessage) {
            // SAFETY: property getters on a message delivered on the main thread.
            let (main, host, body) = unsafe {
                let frame = message.frameInfo();
                (
                    frame.isMainFrame(),
                    frame.securityOrigin().host().to_string(),
                    message
                        .body()
                        .downcast::<NSString>()
                        .ok()
                        .map(|s| s.to_string()),
                )
            };
            let ivars = self.ivars();
            if let Some(body) = accept(main, &host, &*ivars.filter, body) {
                (ivars.on_message)(body);
            }
        }
    }
);

impl TweakHandler {
    fn new(
        mtm: MainThreadMarker,
        filter: Rc<dyn Fn(&str) -> bool>,
        on_message: Rc<dyn Fn(String)>,
    ) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(HandlerIvars { filter, on_message });
        // SAFETY: NSObject's designated initialiser.
        unsafe { msg_send![super(this), init] }
    }
}

impl WebKitPage {
    /// A fresh, empty table of tweak scripts for this page. Keep it: it remembers what it
    /// installed, so a later `set` replaces only that.
    pub fn tweak_scripts(&self) -> TweakScripts {
        TweakScripts {
            // SAFETY: property getter on the main thread.
            controller: unsafe { self.web_view().configuration().userContentController() },
            mtm: MainThreadMarker::from(self.web_view()),
            installed: Rc::default(),
        }
    }

    /// Registers message handler `name` in the content world `world_name`. Only messages from
    /// the main frame, from a host `filter` accepts, with a string body, reach `on_message`.
    /// Keep `on_message` free of strong references to the page (the controller holds it).
    pub fn install_message_handler(
        &self,
        name: &str,
        world_name: &str,
        filter: Rc<dyn Fn(&str) -> bool>,
        on_message: Rc<dyn Fn(String)>,
    ) {
        let mtm = MainThreadMarker::from(self.web_view());
        let handler = TweakHandler::new(mtm, filter, on_message);
        // SAFETY: registration on the main thread; the controller retains the handler.
        unsafe {
            let controller = self.web_view().configuration().userContentController();
            let w = world(mtm, &ScriptWorld::Isolated(world_name.into()));
            let name = NSString::from_str(name);
            controller.removeScriptMessageHandlerForName_contentWorld(&name, &w);
            controller.addScriptMessageHandler_contentWorld_name(
                ProtocolObject::from_ref(&*handler),
                &w,
                &name,
            );
        }
    }

    /// Evaluates `source` in the main frame of the named isolated world (`None`: the page's
    /// world) and gives `done` its string result (`None` for an error or a non-string).
    pub fn eval_in_world(
        &self,
        source: &str,
        world_name: Option<&str>,
        done: Box<dyn FnOnce(Option<String>)>,
    ) {
        let mtm = MainThreadMarker::from(self.web_view());
        let w = world(
            mtm,
            &world_name.map_or(ScriptWorld::Page, |n| ScriptWorld::Isolated(n.into())),
        );
        let done = Cell::new(Some(done));
        let block = RcBlock::new(move |r: *mut AnyObject, _e: *mut NSError| {
            // SAFETY: WebKit passes the result object or nil.
            let s = unsafe { r.as_ref() }
                .and_then(|o| o.downcast_ref::<NSString>())
                .map(|s| s.to_string());
            if let Some(done) = done.take() {
                done(s);
            }
        });
        // SAFETY: the block is retained by WebKit until it runs on the main thread.
        unsafe {
            self.web_view()
                .evaluateJavaScript_inFrame_inContentWorld_completionHandler(
                    &NSString::from_str(source),
                    None,
                    &w,
                    Some(&block),
                )
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accept_requires_main_frame_host_and_string() {
        let any = |_: &str| true;
        let only_a = |h: &str| h == "a.test";
        assert_eq!(
            accept(true, "a.test", &only_a, Some("x".into())),
            Some("x".into())
        );
        assert_eq!(accept(false, "a.test", &any, Some("x".into())), None);
        assert_eq!(accept(true, "b.test", &only_a, Some("x".into())), None);
        assert_eq!(accept(true, "a.test", &any, None), None);
        let big = "x".repeat(MAX_MESSAGE_BYTES + 1);
        assert_eq!(accept(true, "a.test", &any, Some(big)), None);
    }
}
