//! Website data stores: one persistent store per profile (its logins and cookies), and one
//! throwaway store per private window. This is the single place that knows the store list.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ptr::NonNull;

use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::{AnyThread, MainThreadMarker};
use objc2_foundation::{NSArray, NSError, NSString, NSUUID};
use objc2_web_kit::WKWebsiteDataStore;
use uuid::Uuid;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StoreChoice {
    Profile(Uuid),
    /// A private window, by its number.
    Private(u64),
}

pub struct DataStores {
    mtm: MainThreadMarker,
    profiles: RefCell<HashMap<Uuid, Retained<WKWebsiteDataStore>>>,
    private: RefCell<HashMap<u64, Retained<WKWebsiteDataStore>>>,
}

/// Wraps a value that is only touched on the main queue, so it may cross `exec_async`.
struct MainOnly<T>(T);
impl<T> MainOnly<T> {
    fn into_inner(self) -> T {
        self.0
    }
}
// SAFETY: the value is created on the main thread and only used inside a block that runs on
// the main queue again.
unsafe impl<T> Send for MainOnly<T> {}

/// Runs `f` on the main thread: now if already there, else on the main queue.
fn on_main(f: impl FnOnce() + 'static) {
    if MainThreadMarker::new().is_some() {
        f();
    } else {
        let f = MainOnly(f);
        DispatchQueue::main().exec_async(move || (f.into_inner())());
    }
}

fn ns_uuid(id: Uuid) -> Retained<NSUUID> {
    NSUUID::initWithUUIDString(NSUUID::alloc(), &NSString::from_str(&id.to_string()))
        .expect("a formatted UUID parses")
}

impl DataStores {
    pub fn new(mtm: MainThreadMarker) -> DataStores {
        DataStores {
            mtm,
            profiles: RefCell::default(),
            private: RefCell::default(),
        }
    }

    /// The store for `choice`, created on first use and cached.
    pub fn get(&self, choice: &StoreChoice) -> Retained<WKWebsiteDataStore> {
        // SAFETY: store constructors on the main thread (`self.mtm`); the identifier is a
        // valid non-nil UUID (random or taken from the tree).
        match *choice {
            StoreChoice::Profile(id) => self
                .profiles
                .borrow_mut()
                .entry(id)
                .or_insert_with(|| unsafe {
                    WKWebsiteDataStore::dataStoreForIdentifier(&ns_uuid(id), self.mtm)
                })
                .clone(),
            StoreChoice::Private(window) => self
                .private
                .borrow_mut()
                .entry(window)
                .or_insert_with(|| unsafe { WKWebsiteDataStore::nonPersistentDataStore(self.mtm) })
                .clone(),
        }
    }

    /// Forgets a private window's store; its cookies and cache go with it.
    pub fn drop_private(&self, window: u64) {
        self.private.borrow_mut().remove(&window);
    }

    /// Profile stores created so far.
    pub fn profiles(&self) -> Vec<Uuid> {
        self.profiles.borrow().keys().copied().collect()
    }

    /// Every persistent store identifier WebKit knows, on the main thread.
    pub fn fetch_all(&self, done: Box<dyn FnOnce(Vec<Uuid>)>) {
        let done = RefCell::new(Some(done));
        let block = RcBlock::new(move |ids: NonNull<NSArray<NSUUID>>| {
            // SAFETY: WebKit passes a valid array for the duration of the call.
            let list = unsafe { ids.as_ref() };
            let ids: Vec<Uuid> = (0..list.count())
                .filter_map(|i| {
                    Uuid::parse_str(&list.objectAtIndex(i).UUIDString().to_string()).ok()
                })
                .collect();
            if let Some(done) = done.borrow_mut().take() {
                on_main(move || done(ids));
            }
        });
        // SAFETY: class method on the main thread with a valid block.
        unsafe { WKWebsiteDataStore::fetchAllDataStoreIdentifiers(&block, self.mtm) };
    }

    /// Deletes a persistent store. Pages using it must be gone first. `done(true)` on success.
    pub fn remove(&self, id: Uuid, done: Box<dyn FnOnce(bool)>) {
        self.profiles.borrow_mut().remove(&id);
        let done = RefCell::new(Some(done));
        let block = RcBlock::new(move |error: *mut NSError| {
            let ok = error.is_null();
            if let Some(done) = done.borrow_mut().take() {
                on_main(move || done(ok));
            }
        });
        // SAFETY: class method on the main thread with a valid identifier and block.
        unsafe {
            WKWebsiteDataStore::removeDataStoreForIdentifier_completionHandler(
                &ns_uuid(id),
                &block,
                self.mtm,
            );
        }
    }
}
