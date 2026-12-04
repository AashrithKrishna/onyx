//! Camera and microphone requests: the host decides (stored answer or a prompt), WebKit never
//! shows its own prompt. No host means deny.

use block2::DynBlock;
use objc2_web_kit::{
    WKFrameInfo, WKMediaCaptureType, WKPermissionDecision, WKSecurityOrigin, WKWebView,
};
use onyx_engine::{MediaKind, MediaRequest};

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
