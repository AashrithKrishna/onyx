//! Sparkle, bound by hand. The framework is loaded at run time with `NSBundle` from
//! `Contents/Frameworks`, so nothing links against it at build time and a bundle without it
//! (a dev build) simply has no updater. This is the only file that names Sparkle's classes.

use block2::{Block, RcBlock};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, NSObjectProtocol};
use objc2::{MainThreadMarker, MainThreadOnly, define_class, extern_class, msg_send};
use objc2_foundation::{NSBundle, NSObject, NSString};

define_class!(
    /// Sparkle's updater delegate: when a downloaded update is ready, Onyx asks the person
    /// whether to restart now instead of waiting silently for the next quit.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxUpdaterDelegate"]
    pub struct UpdaterDelegate;

    unsafe impl NSObjectProtocol for UpdaterDelegate {}

    impl UpdaterDelegate {
        #[unsafe(method(updater:willInstallUpdateOnQuit:immediateInstallationBlock:))]
        fn will_install_on_quit(
            &self,
            _updater: &AnyObject,
            item: &AnyObject,
            install_now: &Block<dyn Fn()>,
        ) -> Bool {
            // SAFETY: `displayVersionString` is an NSString property of SUAppcastItem.
            let version: Option<Retained<NSString>> =
                unsafe { msg_send![item, displayVersionString] };
            let version = version.map(|v| v.to_string()).unwrap_or_default();
            let install_now = install_now.copy();
            super::ready_to_install(self.mtm(), &version, install_now);
            Bool::YES
        }
    }
);

impl UpdaterDelegate {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        // SAFETY: NSObject's designated initialiser.
        let this = mtm.alloc::<Self>().set_ivars(());
        unsafe { msg_send![super(this), init] }
    }
}

/// The block Sparkle hands over to install and relaunch at once.
pub type InstallNow = RcBlock<dyn Fn()>;

extern_class!(
    /// `SPUStandardUpdaterController`: Sparkle's standard updater with its standard UI.
    #[unsafe(super(NSObject))]
    #[thread_kind = objc2::MainThreadOnly]
    #[name = "SPUStandardUpdaterController"]
    pub struct SPUStandardUpdaterController;
);

pub struct Sparkle {
    controller: Retained<SPUStandardUpdaterController>,
    // Sparkle keeps a weak reference; this keeps the delegate alive.
    _delegate: Retained<UpdaterDelegate>,
}

/// Info.plist keys a release bundle carries (the build adds them only with a real public key).
const REQUIRED_KEYS: [&str; 2] = ["SUFeedURL", "SUPublicEDKey"];

impl Sparkle {
    /// Loads the embedded framework and makes the controller without starting it (and with no
    /// delegates, so the feed and key come from Info.plist only). `None` when the framework is
    /// missing or the bundle has no update keys.
    pub fn load(mtm: MainThreadMarker) -> Option<Sparkle> {
        let main = NSBundle::mainBundle();
        for key in REQUIRED_KEYS {
            main.objectForInfoDictionaryKey(&NSString::from_str(key))?;
        }
        let frameworks = main.privateFrameworksPath()?;
        let path = NSString::from_str(&format!("{frameworks}/Sparkle.framework"));
        let bundle = NSBundle::bundleWithPath(&path)?;
        // SAFETY: loads the code-signed framework embedded in our own bundle.
        if !unsafe { bundle.load() } {
            return None;
        }
        let delegate = UpdaterDelegate::new(mtm);
        let alloc = mtm.alloc::<SPUStandardUpdaterController>();
        // SAFETY: Sparkle is loaded, so the class exists. This is its documented designated
        // initializer: a BOOL and two nullable delegates, called on the main thread.
        let controller: Retained<SPUStandardUpdaterController> = unsafe {
            msg_send![
                alloc,
                initWithStartingUpdater: Bool::NO,
                updaterDelegate: Some(&*delegate),
                userDriverDelegate: None::<&AnyObject>
            ]
        };
        Some(Sparkle { controller, _delegate: delegate })
    }

    /// Starts the updater: from here Sparkle checks on its own schedule (daily).
    pub fn start(&self) {
        // SAFETY: `startUpdater` takes no arguments and returns void.
        let () = unsafe { msg_send![&*self.controller, startUpdater] };
    }

    /// A quiet check right now (at launch): a found update downloads in the background.
    pub fn check_in_background(&self) {
        let updater = self.updater();
        // SAFETY: `checkForUpdatesInBackground` takes no arguments and returns void.
        let () = unsafe { msg_send![&*updater, checkForUpdatesInBackground] };
    }

    /// "Check for updates...": Sparkle's own dialogs report the outcome.
    pub fn check_now(&self) {
        // SAFETY: `checkForUpdates:` takes an optional sender and returns void.
        let () = unsafe { msg_send![&*self.controller, checkForUpdates: None::<&AnyObject>] };
    }

    pub fn can_check(&self) -> bool {
        let updater = self.updater();
        // SAFETY: `canCheckForUpdates` is a BOOL property on SPUUpdater.
        let ok: Bool = unsafe { msg_send![&*updater, canCheckForUpdates] };
        ok.as_bool()
    }

    pub fn set_automatic(&self, on: bool) {
        let updater = self.updater();
        // SAFETY: `setAutomaticallyChecksForUpdates:` takes a BOOL and returns void.
        let () = unsafe { msg_send![&*updater, setAutomaticallyChecksForUpdates: Bool::new(on)] };
        // Download and install in the background too (Sparkle installs on the next quit).
        // SAFETY: `setAutomaticallyDownloadsUpdates:` takes a BOOL and returns void.
        let () = unsafe { msg_send![&*updater, setAutomaticallyDownloadsUpdates: Bool::new(on)] };
    }

    fn updater(&self) -> Retained<AnyObject> {
        // SAFETY: `updater` is a non-null property of the controller.
        unsafe { msg_send![&*self.controller, updater] }
    }
}
