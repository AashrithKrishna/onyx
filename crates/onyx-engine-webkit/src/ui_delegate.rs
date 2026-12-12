//! Camera and microphone requests: the host decides (stored answer or a prompt), WebKit never
//! shows its own prompt. No host means deny.

use block2::DynBlock;
use objc2::Message;
use objc2::rc::Retained;
use objc2_foundation::{NSArray, NSString, NSURL};
use objc2_web_kit::{
    WKFrameInfo, WKMediaCaptureType, WKOpenPanelParameters, WKPermissionDecision, WKSecurityOrigin,
    WKWebView,
};
use onyx_engine::{FilePick, JsDialog, JsDialogKind, MediaKind, MediaRequest};

use crate::delegate::{NavigationDelegate, to_url};
use crate::reply::Reply;

pub(crate) fn media_capture(
    delegate: &NavigationDelegate,
    web_view: &WKWebView,
    origin: &WKSecurityOrigin,
    _frame: &WKFrameInfo,
    kind: WKMediaCaptureType,
    handler: &DynBlock<dyn Fn(WKPermissionDecision)>,
) {
    let Some(host) = delegate.host() else {
        return handler.call((WKPermissionDecision::Deny,));
    };
    let handler = handler.copy();
    // SAFETY: property getters on live objects, on the main thread.
    let (origin_host, top) = unsafe {
        (
            origin.host().to_string(),
            web_view.URL().and_then(|u| to_url(&u)),
        )
    };
    let req = MediaRequest {
        origin_host,
        top,
        kind: media_kind(kind),
    };
    // Dropped unanswered (a closed tab, a host that forgot) means deny, never an abort.
    let reply = Reply::new(false, move |grant| {
        handler.call((if grant {
            WKPermissionDecision::Grant
        } else {
            WKPermissionDecision::Deny
        },))
    });
    host.media_capture(req, Box::new(move |grant| reply.answer(grant)));
}

/// A file input: the host shows the panel. Cancel (nil) when there is no host or no answer.
pub(crate) fn open_panel(
    delegate: &NavigationDelegate,
    params: &WKOpenPanelParameters,
    handler: &DynBlock<dyn Fn(*mut NSArray<NSURL>)>,
) {
    let handler = handler.copy();
    let reply = Reply::new(None, move |files: Option<Vec<std::path::PathBuf>>| {
        let urls: Option<Retained<NSArray<NSURL>>> = files.map(|files| {
            let urls: Vec<_> = files
                .iter()
                .map(|f| NSURL::fileURLWithPath(&NSString::from_str(&f.to_string_lossy())))
                .collect();
            NSArray::from_retained_slice(&urls)
        });
        handler.call((urls
            .as_ref()
            .map_or(std::ptr::null_mut(), |a| Retained::as_ptr(a).cast_mut()),));
    });
    let Some(host) = delegate.host() else {
        return reply.answer(None);
    };
    // SAFETY: property getters on live parameters, on the main thread.
    let req = unsafe {
        FilePick {
            multiple: params.allowsMultipleSelection(),
            directories: params.allowsDirectories(),
        }
    };
    host.pick_files(req, Box::new(move |files| reply.answer(files)));
}

/// `alert`, `confirm` and `prompt`. `answer` gets `None` for Cancel and `Some(text)` for OK. The
/// dialog is dismissed (Cancel) when there is no host or the host never answers.
pub(crate) fn js_dialog(
    delegate: &NavigationDelegate,
    frame: &WKFrameInfo,
    message: &NSString,
    kind: JsDialogKind,
    answer: impl FnOnce(Option<String>) + 'static,
) {
    let open = delegate.retain();
    open.dialogs_open().set(open.dialogs_open().get() + 1);
    let answer = move |a| {
        open.dialogs_open()
            .set(open.dialogs_open().get().saturating_sub(1));
        answer(a)
    };
    let reply = Reply::new(None, answer);
    let Some(host) = delegate.host() else {
        return reply.answer(None);
    };
    // SAFETY: property getters on a live frame, on the main thread.
    let origin = unsafe { frame.securityOrigin().host().to_string() };
    let dialog = JsDialog {
        origin,
        message: message.to_string(),
        kind,
    };
    host.js_dialog(dialog, Box::new(move |a| reply.answer(a)));
}

/// An unknown capture type is treated as the strictest: both devices.
pub(crate) fn media_kind(kind: WKMediaCaptureType) -> MediaKind {
    match kind {
        WKMediaCaptureType::Camera => MediaKind::Camera,
        WKMediaCaptureType::Microphone => MediaKind::Microphone,
        _ => MediaKind::CameraAndMicrophone,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_type_maps_to_media_kind() {
        assert_eq!(media_kind(WKMediaCaptureType::Camera), MediaKind::Camera);
        assert_eq!(
            media_kind(WKMediaCaptureType::Microphone),
            MediaKind::Microphone
        );
        assert_eq!(
            media_kind(WKMediaCaptureType::CameraAndMicrophone),
            MediaKind::CameraAndMicrophone
        );
        assert_eq!(
            media_kind(WKMediaCaptureType(99)),
            MediaKind::CameraAndMicrophone
        );
    }
}
