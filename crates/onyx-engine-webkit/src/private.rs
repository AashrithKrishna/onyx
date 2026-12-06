//! The only place private WebKit selectors are called. Each call is guarded
//! by `respondsToSelector:` and is a no-op (or `None`) when the selector is missing.

use std::ffi::{c_char, c_void};
use std::ptr::NonNull;

use block2::DynBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Bool, NSObject, NSObjectProtocol, Sel};
use objc2::{msg_send, sel};
use objc2_app_kit::NSEvent;
use objc2_foundation::{NSArray, NSSet, NSString};
use objc2_web_kit::{
    WKPreferences, WKWebView, WKWebpagePreferences, WKWebsiteDataRecord, WKWebsiteDataStore,
};
use onyx_engine::Autoplay;

/// Starts the first web content process early so the first load is faster.
pub fn warm_initial_process(view: &WKWebView) {
    // The plan targets the process pool; its deprecation only means multiple pools no longer differ.
    #[allow(deprecated)]
    // SAFETY: property getters on a live WKWebView.
    let pool = unsafe { view.configuration().processPool() };
    if pool.respondsToSelector(sel!(_warmInitialProcess)) {
        // SAFETY: guarded by respondsToSelector above; `_warmInitialProcess`
        // takes no arguments and returns void.
        let () = unsafe { msg_send![&*pool, _warmInitialProcess] };
    }
}

/// The PID of the WebContent process drawing this view; `None` before it has one.
pub fn web_process_identifier(view: &WKWebView) -> Option<i32> {
    if !view.respondsToSelector(sel!(_webProcessIdentifier)) {
        return None;
    }
    // SAFETY: guarded by respondsToSelector; `_webProcessIdentifier` takes no arguments and
    // returns a pid_t.
    let pid: libc::pid_t = unsafe { msg_send![view, _webProcessIdentifier] };
    (pid > 0).then_some(pid)
}

/// Whether the page is playing sound right now.
pub fn is_playing_audio(view: &WKWebView) -> Option<bool> {
    if !view.respondsToSelector(sel!(_isPlayingAudio)) {
        return None;
    }
    // SAFETY: guarded by respondsToSelector; `_isPlayingAudio` takes no arguments and returns BOOL.
    let playing: bool = unsafe { msg_send![view, _isPlayingAudio] };
    Some(playing)
}

/// `_WKMediaAudioMuted`, the audio bit of `_WKMediaMutedState`.
const MEDIA_AUDIO_MUTED: usize = 1;

/// Mutes or unmutes the sound the page makes, leaving the other bits of `_WKMediaMutedState`
/// (camera and microphone capture) as they are. `false` when WebKit has no such selector.
pub fn set_audio_muted(view: &WKWebView, muted: bool) -> bool {
    if !view.respondsToSelector(sel!(_setPageMuted:)) {
        return false;
    }
    let current = if view.respondsToSelector(sel!(_mediaMutedState)) {
        // SAFETY: guarded by respondsToSelector; returns a `_WKMediaMutedState` bit set.
        let state: usize = unsafe { msg_send![view, _mediaMutedState] };
        state
    } else {
        0
    };
    let state = with_audio_bit(current, muted);
    // SAFETY: guarded by respondsToSelector; `_setPageMuted:` takes a `_WKMediaMutedState`
    // bit set (an NSUInteger) and returns void.
    let () = unsafe { msg_send![view, _setPageMuted: state] };
    true
}

/// `state` with only the audio-muted bit set or cleared.
pub fn with_audio_bit(state: usize, muted: bool) -> usize {
    if muted {
        state | MEDIA_AUDIO_MUTED
    } else {
        state & !MEDIA_AUDIO_MUTED
    }
}

/// Whether the page's sound is muted; `None` when WebKit has no such selector.
pub fn is_audio_muted(view: &WKWebView) -> Option<bool> {
    if !view.respondsToSelector(sel!(_mediaMutedState)) {
        return None;
    }
    // SAFETY: guarded by respondsToSelector; `_mediaMutedState` takes no arguments and returns a
    // `_WKMediaMutedState` bit set (an NSUInteger).
    let state: usize = unsafe { msg_send![view, _mediaMutedState] };
    Some(state & MEDIA_AUDIO_MUTED != 0)
}

/// Whether the page is capturing the screen or a window.
pub fn is_capturing_display(view: &WKWebView) -> Option<bool> {
    if !view.respondsToSelector(sel!(_displayCaptureState)) {
        return None;
    }
    // SAFETY: guarded by respondsToSelector; `_displayCaptureState` takes no arguments and
    // returns an NSInteger enum where 0 means none.
    let state: isize = unsafe { msg_send![view, _displayCaptureState] };
    Some(state != 0)
}

/// One private `WKPreferences` setter taking an `NSString`: `true` when it ran.
macro_rules! string_pref {
    ($name:ident, $sel:ident) => {
        pub fn $name(prefs: &WKPreferences, value: &str) -> bool {
            if !prefs.respondsToSelector(sel!($sel:)) {
                return false;
            }
            let value = NSString::from_str(value);
            // SAFETY: guarded by respondsToSelector; the setter takes one NSString (copied)
            // and returns void. Called on the thread that owns the preferences.
            let () = unsafe { msg_send![prefs, $sel: &*value] };
            true
        }
    };
}

/// One private `WKPreferences` setter taking an `NSUInteger`: `true` when it ran.
macro_rules! size_pref {
    ($name:ident, $sel:ident) => {
        pub fn $name(prefs: &WKPreferences, value: usize) -> bool {
            if !prefs.respondsToSelector(sel!($sel:)) {
                return false;
            }
            // SAFETY: guarded by respondsToSelector; the setter takes one NSUInteger and
            // returns void.
            let () = unsafe { msg_send![prefs, $sel: value] };
            true
        }
    };
}

string_pref!(set_standard_font_family, _setStandardFontFamily);
string_pref!(set_serif_font_family, _setSerifFontFamily);
string_pref!(set_sans_serif_font_family, _setSansSerifFontFamily);
string_pref!(set_fixed_font_family, _setFixedPitchFontFamily);
size_pref!(set_default_font_size, _setDefaultFontSize);
size_pref!(set_default_fixed_font_size, _setDefaultFixedPitchFontSize);

/// The private font selectors this macOS lacks, by name.
pub fn missing_font_selectors(prefs: &WKPreferences) -> Vec<&'static str> {
    [
        (sel!(_setStandardFontFamily:), "_setStandardFontFamily:"),
        (sel!(_setSerifFontFamily:), "_setSerifFontFamily:"),
        (sel!(_setSansSerifFontFamily:), "_setSansSerifFontFamily:"),
        (sel!(_setFixedPitchFontFamily:), "_setFixedPitchFontFamily:"),
        (sel!(_setDefaultFontSize:), "_setDefaultFontSize:"),
        (
            sel!(_setDefaultFixedPitchFontSize:),
            "_setDefaultFixedPitchFontSize:",
        ),
    ]
    .into_iter()
    .filter(|(s, _)| !prefs.respondsToSelector(*s))
    .map(|(_, n)| n)
    .collect()
}

/// `_WKWebsiteAutoplayPolicy`: 0 default, 2 allow without sound, 3 deny.
fn autoplay_value(policy: Autoplay) -> isize {
    match policy {
        Autoplay::AllowAll => 0,
        Autoplay::StopMediaWithSound => 2,
        Autoplay::Never => 3,
    }
}

/// Sets a navigation's autoplay policy; a no-op where WebKit lacks the selector.
pub fn set_autoplay_policy(prefs: &WKWebpagePreferences, policy: Autoplay) {
    send_autoplay(prefs, autoplay_value(policy));
}

/// The autoplay value set on `prefs`, where WebKit has the getter.
pub fn autoplay_policy(prefs: &WKWebpagePreferences) -> Option<isize> {
    if !prefs.respondsToSelector(sel!(_autoplayPolicy)) {
        return None;
    }
    // SAFETY: guarded by respondsToSelector; `_autoplayPolicy` takes no arguments and returns
    // an NSInteger enum.
    Some(unsafe { msg_send![prefs, _autoplayPolicy] })
}

fn send_autoplay(obj: &NSObject, value: isize) {
    if obj.respondsToSelector(sel!(_setAutoplayPolicy:)) {
        // SAFETY: guarded by respondsToSelector; `_setAutoplayPolicy:` takes an NSInteger enum
        // and returns void.
        let () = unsafe { msg_send![obj, _setAutoplayPolicy: value] };
    }
}

/// Opens the Web Inspector for `view`; `false` where WebKit lacks the private selectors.
pub fn show_inspector(view: &WKWebView) -> bool {
    show_inspector_of(view)
}

fn show_inspector_of(obj: &NSObject) -> bool {
    if !obj.respondsToSelector(sel!(_inspector)) {
        return false;
    }
    // SAFETY: guarded by respondsToSelector; `_inspector` takes no arguments and returns an
    // optional `_WKInspector` object (unretained getter, retained by the Retained wrapper).
    let inspector: Option<Retained<NSObject>> = unsafe { msg_send![obj, _inspector] };
    let Some(inspector) = inspector else {
        return false;
    };
    if !inspector.respondsToSelector(sel!(show)) {
        return false;
    }
    // SAFETY: guarded by respondsToSelector; `-[_WKInspector show]` takes no arguments and
    // returns void.
    let () = unsafe { msg_send![&*inspector, show] };
    true
}

/// Switches WebKit's network-connection-integrity protection (the "advanced tracking and
/// fingerprinting protection" family) for a navigation. False, without calling anything, when
/// this macOS lacks the setter.
pub fn set_network_integrity(prefs: &WKWebpagePreferences, on: bool) -> bool {
    if !prefs.respondsToSelector(sel!(_setNetworkConnectionIntegrityEnabled:)) {
        return false;
    }
    // SAFETY: guarded by respondsToSelector; the setter takes one BOOL and returns void.
    let () = unsafe { msg_send![prefs, _setNetworkConnectionIntegrityEnabled: on] };
    true
}

/// Whether this macOS has the network-connection-integrity setter at all.
pub fn network_integrity_available(prefs: &WKWebpagePreferences) -> bool {
    prefs.respondsToSelector(sel!(_setNetworkConnectionIntegrityEnabled:))
}

/// What WebKit reports for a record's disk use, in bytes. `None` where this macOS lacks the
/// private size selectors or answers with an unexpected type: shown as "Unknown", never zero.
pub fn record_size(record: &WKWebsiteDataRecord) -> Option<u64> {
    let data_size = sel!(_dataSize);
    let total = sel!(totalSize);
    if !record.respondsToSelector(data_size) {
        return None;
    }
    // The selector must return an object ('@'); anything else is not the type we know.
    let returns_object = record
        .class()
        .instance_method(data_size)
        .is_some_and(|m| m.return_type().to_bytes().first() == Some(&b'@'));
    if !returns_object {
        return None;
    }
    // SAFETY: guarded by respondsToSelector and the return-type check; `_dataSize` takes no
    // arguments and returns an object (or nil).
    let size: Option<Retained<AnyObject>> = unsafe { msg_send![record, _dataSize] };
    let size = size?;
    size.class().instance_method(total)?;
    // SAFETY: guarded by respondsToSelector; `totalSize` takes no arguments and returns an
    // unsigned long long.
    let bytes: u64 = unsafe { msg_send![&*size, totalSize] };
    Some(bytes)
}

/// Whether the store can compute record sizes (the private fetch-with-options selector).
pub fn can_fetch_sizes(store: &WKWebsiteDataStore) -> bool {
    store.respondsToSelector(sel!(_fetchDataRecordsOfTypes:withOptions:completionHandler:))
}

/// `fetchDataRecordsOfTypes` that also asks WebKit to compute sizes (option bit 1,
/// `_WKWebsiteDataStoreFetchOptionComputeSizes`). False, without calling anything, when the
/// selector is missing; the caller then uses the public fetch and reports sizes as unknown.
pub fn fetch_records_with_sizes(
    store: &WKWebsiteDataStore,
    types: &NSSet<NSString>,
    handler: &DynBlock<dyn Fn(NonNull<NSArray<WKWebsiteDataRecord>>)>,
) -> bool {
    if !can_fetch_sizes(store) {
        return false;
    }
    // SAFETY: guarded by respondsToSelector; the method takes an NSSet, an NSUInteger option
    // mask and a completion block, and returns void.
    let () = unsafe {
        msg_send![store, _fetchDataRecordsOfTypes: types, withOptions: 1usize, completionHandler: handler]
    };
    true
}

/// Sets spell checking while typing for the whole app. WebKit has a toggle (the Edit menu's)
/// but no setter or getter, and its state at launch is not the saved one; this testing selector
/// is the only way to set it outright. `false` when this macOS lacks it.
pub fn set_continuous_spell_checking(view: &WKWebView, on: bool) -> bool {
    if !view.respondsToSelector(sel!(_setContinuousSpellCheckingEnabledForTesting:)) {
        return false;
    }
    // SAFETY: guarded by respondsToSelector; the setter takes one BOOL and returns void.
    let () = unsafe { msg_send![view, _setContinuousSpellCheckingEnabledForTesting: on] };
    true
}

// ---- Memory ---------------------------------------------------------------------------

/// Whether the experiment named `name` is switched off by `ONYX_MEM_OFF` (a comma list). A
/// development aid for measuring one memory setting at a time; unset in normal use.
pub fn mem_off(name: &str) -> bool {
    std::env::var("ONYX_MEM_OFF").is_ok_and(|v| v.split(',').any(|n| n == name))
}

thread_local! {
    static POOL: std::cell::RefCell<Option<Retained<objc2_web_kit::WKProcessPool>>> =
        const { std::cell::RefCell::new(None) };
}

/// The one process pool every web view shares, made lean: WebKit keeps the process of a released
/// page cached for a while (100 to 280 MB each) to make its next navigation faster, and a tab
/// that sleeps does not need that; a spare process is not started ahead (Onyx makes its own
/// spare page); and processes are suspended hard under memory pressure. `None` where this macOS
/// lacks the private configuration (the default pool is used then).
pub fn lean_process_pool() -> Option<Retained<objc2_web_kit::WKProcessPool>> {
    if let Some(p) = POOL.with(|p| p.borrow().clone()) {
        return Some(p);
    }
    let config_class = objc2::runtime::AnyClass::get(c"_WKProcessPoolConfiguration")?;
    let pool_class = objc2::runtime::AnyClass::get(c"WKProcessPool")?;
    // SAFETY: private `_WKProcessPoolConfiguration` BOOL setters, each guarded by
    // `respondsToSelector:`, and `-[WKProcessPool _initWithConfiguration:]` (checked with
    // `respondsToSelector:` on a pool made the public way).
    let pool = unsafe {
        let config: Retained<AnyObject> = msg_send![config_class, new];
        if !mem_off("cache") && config.respondsToSelector(sel!(setUsesWebProcessCache:)) {
            let () = msg_send![&*config, setUsesWebProcessCache: false];
        }
        if !mem_off("prewarm") && config.respondsToSelector(sel!(setPrewarmsProcessesAutomatically:)) {
            let () = msg_send![&*config, setPrewarmsProcessesAutomatically: false];
        }
        if !mem_off("bfcache") && config.respondsToSelector(sel!(setPageCacheEnabled:)) {
            let () = msg_send![&*config, setPageCacheEnabled: false];
        }
        if !mem_off("aggressive")
            && config.respondsToSelector(sel!(setSuspendsWebProcessesAggressivelyOnMemoryPressure:))
        {
            let () = msg_send![&*config, setSuspendsWebProcessesAggressivelyOnMemoryPressure: true];
        }
        if !objc2_web_kit::WKProcessPool::new().respondsToSelector(sel!(_initWithConfiguration:)) {
            return None;
        }
        let alloc: objc2::rc::Allocated<objc2_web_kit::WKProcessPool> = msg_send![pool_class, alloc];
        let pool: Option<Retained<objc2_web_kit::WKProcessPool>> =
            msg_send![alloc, _initWithConfiguration: &*config];
        pool?
    };
    POOL.with(|p| *p.borrow_mut() = Some(pool.clone()));
    Some(pool)
}

/// Throws away what WebKit keeps cached of released web processes. A no-op where the selector is
/// missing.
pub fn clear_web_process_cache(view: &WKWebView) {
    // SAFETY: property getter on a live view; the pool selector is guarded below.
    #[allow(deprecated)]
    let pool = unsafe { view.configuration().processPool() };
    if pool.respondsToSelector(sel!(_clearWebProcessCache)) {
        // SAFETY: guarded by respondsToSelector; takes no arguments and returns void.
        let () = unsafe { msg_send![&*pool, _clearWebProcessCache] };
    }
}

/// How many released web processes the pool is holding cached (`None` if WebKit cannot say).
pub fn web_process_cache_size(view: &WKWebView) -> Option<usize> {
    // SAFETY: as above.
    #[allow(deprecated)]
    let pool = unsafe { view.configuration().processPool() };
    if !pool.respondsToSelector(sel!(_processCacheSize)) {
        return None;
    }
    // SAFETY: guarded by respondsToSelector; returns an NSUInteger.
    Some(unsafe { msg_send![&*pool, _processCacheSize] })
}

/// Hidden pages' timers run at most once a second at first and ever less often after that, and a
/// hidden page's process may be suspended: WebKit's page-visibility throttling, on for every
/// page. Each setter is guarded.
pub fn throttle_hidden_pages(prefs: &WKPreferences) {
    if mem_off("throttle") {
        return;
    }
    // SAFETY: each private BOOL setter is guarded by respondsToSelector and returns void.
    unsafe {
        if prefs.respondsToSelector(sel!(_setHiddenPageDOMTimerThrottlingEnabled:)) {
            let () = msg_send![prefs, _setHiddenPageDOMTimerThrottlingEnabled: true];
        }
        if prefs.respondsToSelector(sel!(_setHiddenPageDOMTimerThrottlingAutoIncreases:)) {
            let () = msg_send![prefs, _setHiddenPageDOMTimerThrottlingAutoIncreases: true];
        }
        if prefs.respondsToSelector(sel!(_setPageVisibilityBasedProcessSuppressionEnabled:)) {
            let () = msg_send![prefs, _setPageVisibilityBasedProcessSuppressionEnabled: true];
        }
    }
}

// ---- Navigation gestures --------------------------------------------------------------

type WheelImp = extern "C-unwind" fn(&NSObject, Sel, &WKWebView, &NSEvent);
type GestureBeginImp = extern "C-unwind" fn(&NSObject, Sel, &WKWebView);
type GestureEndImp = extern "C-unwind" fn(&NSObject, Sel, &WKWebView, Option<&AnyObject>);

unsafe extern "C" {
    fn class_addMethod(
        cls: *const AnyClass,
        name: Sel,
        imp: *const c_void,
        types: *const c_char,
    ) -> Bool;
}

extern "C-unwind" fn did_not_handle_wheel(
    this: &NSObject,
    _: Sel,
    view: &WKWebView,
    event: &NSEvent,
) {
    if let Some(d) = this.downcast_ref::<crate::delegate::NavigationDelegate>() {
        crate::gestures::unhandled_wheel(d, view, event);
    }
}

extern "C-unwind" fn did_begin_gesture(this: &NSObject, _: Sel, _view: &WKWebView) {
    if let Some(d) = this.downcast_ref::<crate::delegate::NavigationDelegate>() {
        crate::gestures::began(d);
    }
}

extern "C-unwind" fn did_end_gesture(
    this: &NSObject,
    _: Sel,
    view: &WKWebView,
    item: Option<&AnyObject>,
) {
    if let (Some(d), Some(_)) = (
        this.downcast_ref::<crate::delegate::NavigationDelegate>(),
        item,
    ) {
        crate::gestures::ended(d, view);
    }
}

/// Teaches the navigation delegate class the three private `WKUIDelegatePrivate` callbacks the
/// swipe gestures need: wheel events the page did not use (swipe back to the opener tab), and
/// the start and end of WebKit's own back/forward swipe. WebKit calls each only if the
/// delegate responds to it, so a macOS without them simply never calls ours. Once per process.
pub(crate) fn install_gesture_callbacks(class: &AnyClass) {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let wheel: WheelImp = did_not_handle_wheel;
        let begin: GestureBeginImp = did_begin_gesture;
        let end: GestureEndImp = did_end_gesture;
        // SAFETY: adds methods to our own class before any instance exists; each IMP's
        // signature matches its type encoding (object, selector, then the arguments).
        unsafe {
            class_addMethod(
                class,
                sel!(_webView:didNotHandleWheelEvent:),
                wheel as *const c_void,
                c"v@:@@".as_ptr(),
            );
            class_addMethod(
                class,
                sel!(_webViewDidBeginNavigationGesture:),
                begin as *const c_void,
                c"v@:@".as_ptr(),
            );
            class_addMethod(
                class,
                sel!(_webViewDidEndNavigationGesture:withNavigationToBackForwardListItem:),
                end as *const c_void,
                c"v@:@@".as_ptr(),
            );
        }
    });
}

/// Whether WebKit still covers the page with its swipe snapshot.
pub fn showing_gesture_snapshot(view: &WKWebView) -> bool {
    if !view.respondsToSelector(sel!(_isShowingNavigationGestureSnapshot)) {
        return false;
    }
    // SAFETY: guarded by respondsToSelector; takes no arguments and returns BOOL.
    unsafe { msg_send![view, _isShowingNavigationGestureSnapshot] }
}

/// Removes WebKit's swipe snapshot (a testing selector, but the only way to do it).
pub fn reset_gesture_state(view: &WKWebView) {
    if view.respondsToSelector(sel!(_resetNavigationGestureStateForTesting)) {
        // SAFETY: guarded by respondsToSelector; takes no arguments and returns void.
        let () = unsafe { msg_send![view, _resetNavigationGestureStateForTesting] };
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn unmuting_clears_only_the_audio_bit() {
        // Bit 0 is audio; the camera and microphone capture bits stay as they were.
        assert_eq!(super::with_audio_bit(0b1011, false), 0b1010);
        assert_eq!(super::with_audio_bit(0b1010, true), 0b1011);
        assert_eq!(super::with_audio_bit(0, false), 0);
    }

    use super::*;

    #[test]
    fn missing_inspector_selector_is_a_no_op() {
        assert!(!show_inspector_of(&NSObject::new()));
    }

    #[test]
    fn autoplay_policy_values() {
        assert_eq!(autoplay_value(Autoplay::AllowAll), 0);
        assert_eq!(autoplay_value(Autoplay::StopMediaWithSound), 2);
        assert_eq!(autoplay_value(Autoplay::Never), 3);
    }

    #[test]
    fn missing_selector_is_a_no_op() {
        send_autoplay(&NSObject::new(), 3);
    }
}
