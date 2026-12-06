//! One `WKWebExtensionController` per website data store, so profiles never share extension
//! state (one controller shares `chrome.storage` across stores: docs/spikes.md §1). Every
//! controller runs every installed extension; they share the one install registry.
//!
//! Main thread only, like everything WebKit's extension API hands out.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::ptr::NonNull;
use std::rc::Rc;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly};
use objc2_foundation::{NSError, NSString, NSURL};
use objc2_web_kit::{
    WKWebExtension, WKWebExtensionContext, WKWebExtensionContextPermissionStatus,
    WKWebExtensionController, WKWebExtensionControllerConfiguration, WKWebExtensionMatchPattern,
    WKWebsiteDataStore,
};

use crate::port::OnyxExtensionDelegate;
use crate::registry::{Installed, Registry, extensions_dir};

/// Which store a controller serves.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Key {
    /// A persistent store, by its identifier (`None` for WebKit's default store).
    Store(Option<String>),
    /// A private window's throwaway store, by window number.
    Private(u64),
}

struct Inner {
    mtm: MainThreadMarker,
    data_dir: PathBuf,
    registry: Rc<RefCell<Registry>>,
    delegate: Retained<OnyxExtensionDelegate>,
    /// Parsed packages, by extension ID. Filled asynchronously after `new` and `install`.
    extensions: RefCell<HashMap<String, Retained<WKWebExtension>>>,
    controllers: RefCell<HashMap<Key, Retained<WKWebExtensionController>>>,
    /// Called after a package loads or unloads (the toolbar redraws).
    on_change: RefCell<Option<Rc<dyn Fn()>>>,
}

/// The per-store controllers. Cloning shares them.
#[derive(Clone)]
pub struct Controllers {
    inner: Rc<Inner>,
}

/// `webkit-extension://ext-<hex of the ID's bytes>/`: stable across launches, so the
/// extension's storage keeps its origin (Nook's scheme).
pub fn base_url(id: &str) -> String {
    let hex: String = id.bytes().map(|b| format!("{b:02x}")).collect();
    format!("webkit-extension://ext-{hex}/")
}

impl Controllers {
    /// Loads the registry from `data_dir` and starts parsing every installed package.
    pub fn new(mtm: MainThreadMarker, data_dir: PathBuf) -> Controllers {
        let registry = Rc::new(RefCell::new(Registry::load(&data_dir)));
        let delegate = OnyxExtensionDelegate::new(mtm, Rc::clone(&registry));
        let this = Controllers {
            inner: Rc::new(Inner {
                mtm,
                data_dir,
                registry,
                delegate,
                extensions: RefCell::default(),
                controllers: RefCell::default(),
                on_change: RefCell::default(),
            }),
        };
        let installed = this.inner.registry.borrow().extensions.clone();
        for i in &installed {
            this.load_package(i);
        }
        this
    }

    /// The controller for a persistent `store`, made on first use with every loaded extension.
    pub fn controller_for(&self, store: &WKWebsiteDataStore) -> Retained<WKWebExtensionController> {
        // SAFETY: getter on the main thread (we hold `mtm`).
        let id = unsafe { store.identifier() };
        let key = Key::Store(id.as_ref().map(|u| u.UUIDString().to_string()));
        self.get_or_make(key, store, |mtm| match &id {
            // SAFETY: configuration constructors on the main thread with a valid UUID.
            Some(id) => unsafe {
                WKWebExtensionControllerConfiguration::configurationWithIdentifier(id, mtm)
            },
            None => unsafe { WKWebExtensionControllerConfiguration::defaultConfiguration(mtm) },
        })
    }

    /// The controller for private window `window`, whose throwaway store is `store`. Nothing
    /// it does is written to disk. Callers ask only when the user allowed extensions there.
    pub fn controller_for_private(
        &self,
        window: u64,
        store: &WKWebsiteDataStore,
    ) -> Retained<WKWebExtensionController> {
        self.get_or_make(Key::Private(window), store, |mtm| {
            // SAFETY: configuration constructor on the main thread.
            unsafe { WKWebExtensionControllerConfiguration::nonPersistentConfiguration(mtm) }
        })
    }

    /// Forgets private window `window`'s controller.
    pub fn drop_private(&self, window: u64) {
        self.inner
            .controllers
            .borrow_mut()
            .remove(&Key::Private(window));
    }

    fn get_or_make(
        &self,
        key: Key,
        store: &WKWebsiteDataStore,
        configuration: impl FnOnce(MainThreadMarker) -> Retained<WKWebExtensionControllerConfiguration>,
    ) -> Retained<WKWebExtensionController> {
        if let Some(c) = self.inner.controllers.borrow().get(&key) {
            return c.clone();
        }
        let mtm = self.inner.mtm;
        let config = configuration(mtm);
        // SAFETY: WebKit setters and initialisers on the main thread; the delegate is kept
        // alive by `Inner`, which outlives every controller it makes.
        let controller = unsafe {
            config.setDefaultWebsiteDataStore(Some(store));
            let c = WKWebExtensionController::initWithConfiguration(
                WKWebExtensionController::alloc(mtm),
                &config,
            );
            c.setDelegate(Some(objc2::runtime::ProtocolObject::from_ref(
                &*self.inner.delegate,
            )));
            c
        };
        for (id, extension) in self.inner.extensions.borrow().iter() {
            load_into(mtm, &controller, id, extension);
        }
        self.inner
            .controllers
            .borrow_mut()
            .insert(key, controller.clone());
        controller
    }

    /// Picks up a fresh install (already in the registry on disk): replaces any older copy in
    /// every controller.
    pub fn install(&self, installed: &Installed) {
        *self.inner.registry.borrow_mut() = Registry::load(&self.inner.data_dir);
        self.unload(&installed.id);
        self.load_package(installed);
    }

    /// Removes extension `id` from every controller, the registry and the disk.
    pub fn uninstall(&self, id: &str) -> std::io::Result<()> {
        self.unload(id);
        let mut registry = self.inner.registry.borrow_mut();
        if registry.remove(id).is_some() {
            registry.save(&self.inner.data_dir)?;
        }
        if crate::crx::is_valid_id(id) {
            let dir = extensions_dir(&self.inner.data_dir).join(id);
            if dir.exists() {
                std::fs::remove_dir_all(dir)?;
            }
        }
        Ok(())
    }

    /// Extension `id`'s context in `controller`, once its package has loaded.
    pub fn context(
        &self,
        controller: &WKWebExtensionController,
        id: &str,
    ) -> Option<Retained<WKWebExtensionContext>> {
        let extension = self.inner.extensions.borrow().get(id)?.clone();
        // SAFETY: lookup on the main thread.
        unsafe { controller.extensionContextForExtension(&extension) }
    }

    /// Loaded extensions, by ID, sorted by name.
    pub fn extensions(&self) -> Vec<(String, Retained<WKWebExtension>)> {
        let mut list: Vec<_> = self
            .inner
            .extensions
            .borrow()
            .iter()
            .map(|(id, e)| (id.clone(), e.clone()))
            .collect();
        // SAFETY: getter on the main thread.
        list.sort_by_key(|(_, e)| unsafe { e.displayName() }.map(|n| n.to_string()));
        list
    }

    /// Every installed extension, by name (the registry's view, loaded or not).
    pub fn installed(&self) -> Vec<Installed> {
        let mut list = self.inner.registry.borrow().extensions.clone();
        list.sort_by_key(|i| i.name.to_lowercase());
        list
    }

    pub fn is_hidden(&self, id: &str) -> bool {
        self.inner
            .registry
            .borrow()
            .get(id)
            .is_some_and(|i| i.hidden)
    }

    /// Shows or hides `id`'s toolbar button and saves the choice.
    pub fn set_hidden(&self, id: &str, hidden: bool) -> std::io::Result<()> {
        let mut registry = self.inner.registry.borrow_mut();
        if registry.set_hidden(id, hidden) {
            registry.save(&self.inner.data_dir)?;
        }
        drop(registry);
        Controllers::changed(&self.inner);
        Ok(())
    }

    /// The installed package's manifest.
    pub fn manifest(&self, id: &str) -> Option<serde_json::Value> {
        let registry = self.inner.registry.borrow();
        Registry::manifest(&self.inner.data_dir, registry.get(id)?)
    }

    /// Extension `id`'s options page, once it has loaded.
    pub fn options_url(&self, id: &str) -> Option<String> {
        let extension = self.inner.extensions.borrow().get(id)?.clone();
        let controller = self.inner.controllers.borrow().values().next()?.clone();
        // SAFETY: lookup and getter on the main thread.
        let context = unsafe { controller.extensionContextForExtension(&extension) }?;
        // SAFETY: getter on the main thread.
        unsafe { context.optionsPageURL() }?
            .absoluteString()
            .map(|s| s.to_string())
    }

    /// Calls `f` whenever the set of loaded extensions changes.
    pub fn set_on_change(&self, f: Rc<dyn Fn()>) {
        *self.inner.on_change.borrow_mut() = Some(f);
    }

    fn changed(inner: &Inner) {
        let f = inner.on_change.borrow().clone();
        if let Some(f) = f {
            f();
        }
    }

    /// Whether the registry says `id` came from the Chrome Web Store.
    pub fn store_verified(&self, id: &str) -> bool {
        self.inner.registry.borrow().store_verified(id)
    }

    fn unload(&self, id: &str) {
        let Some(extension) = self.inner.extensions.borrow_mut().remove(id) else {
            return;
        };
        for controller in self.inner.controllers.borrow().values() {
            // SAFETY: main-thread calls on live objects.
            unsafe {
                if let Some(context) = controller.extensionContextForExtension(&extension)
                    && let Err(e) = controller.unloadExtensionContext_error(&context)
                {
                    eprintln!(
                        "onyx extensions: unloading {id}: {}",
                        e.localizedDescription()
                    );
                }
            }
        }
        Controllers::changed(&self.inner);
    }

    /// Parses `installed`'s package, then loads it into every controller.
    fn load_package(&self, installed: &Installed) {
        let dir = Registry::package_dir(&self.inner.data_dir, installed);
        let url =
            NSURL::fileURLWithPath_isDirectory(&NSString::from_str(&dir.to_string_lossy()), true);
        let weak = Rc::downgrade(&self.inner);
        let id = installed.id.clone();
        let done = RcBlock::new(move |extension: *mut WKWebExtension, error: *mut NSError| {
            // WebKit calls back on the main thread (the API is main-actor bound).
            let Some(mtm) = MainThreadMarker::new() else {
                return;
            };
            let Some(inner) = weak.upgrade() else { return };
            let Some(extension) = NonNull::new(extension) else {
                // SAFETY: WebKit passes a valid error when it passes no extension.
                let why = unsafe { error.as_ref() }.map(|e| e.localizedDescription().to_string());
                eprintln!(
                    "onyx extensions: {id} didn't load: {}",
                    why.unwrap_or_default()
                );
                return;
            };
            // SAFETY: a valid, autoreleased extension; retaining keeps it.
            let extension = unsafe { Retained::retain(extension.as_ptr()) }.expect("non-null");
            for controller in inner.controllers.borrow().values() {
                load_into(mtm, controller, &id, &extension);
            }
            inner.extensions.borrow_mut().insert(id.clone(), extension);
            Controllers::changed(&inner);
        });
        // SAFETY: class method on the main thread with a file URL and a valid block.
        unsafe {
            WKWebExtension::extensionWithResourceBaseURL_completionHandler(
                &url,
                &done,
                self.inner.mtm,
            )
        };
    }
}

/// A context for `extension` in `controller`, with its stable identity and every permission
/// it asks for granted (without them `chrome.storage` is undefined: docs/spikes.md §1).
fn load_into(
    mtm: MainThreadMarker,
    controller: &WKWebExtensionController,
    id: &str,
    extension: &WKWebExtension,
) {
    let granted = WKWebExtensionContextPermissionStatus::GrantedExplicitly;
    // SAFETY: WebKit initialisers, getters and setters on the main thread.
    let loaded = unsafe {
        let context =
            WKWebExtensionContext::initForExtension(WKWebExtensionContext::alloc(mtm), extension);
        context.setUniqueIdentifier(&NSString::from_str(id));
        if let Some(url) = NSURL::URLWithString(&NSString::from_str(&base_url(id))) {
            context.setBaseURL(&url);
        }
        for permission in extension.requestedPermissions().iter() {
            context.setPermissionStatus_forPermission(granted, &permission);
        }
        for pattern in extension.requestedPermissionMatchPatterns().iter() {
            context.setPermissionStatus_forMatchPattern(granted, &pattern);
        }
        context.setPermissionStatus_forMatchPattern(
            granted,
            &WKWebExtensionMatchPattern::allURLsMatchPattern(mtm),
        );
        #[cfg(debug_assertions)]
        context.setInspectable(true);
        controller.loadExtensionContext_error(&context)
    };
    if let Err(e) = loaded {
        eprintln!(
            "onyx extensions: {id} failed to start: {}",
            e.localizedDescription()
        );
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn base_url_is_hex_of_id() {
        assert_eq!(super::base_url("ab"), "webkit-extension://ext-6162/");
    }
}
