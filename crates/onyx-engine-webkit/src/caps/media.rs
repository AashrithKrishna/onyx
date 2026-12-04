//! Running a media script in a page, with a time limit.
//!
//! shortcut: the main frame only. A player inside a cross-origin iframe is not reached; the
//! card's hosts (YouTube, Spotify and the like) play in the top frame. Upgrade by having each
//! frame announce itself through a message handler and evaluating in every known frame.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::time::Duration;

use dispatch2::{DispatchQueue, DispatchTime};
use onyx_engine::caps::PageMedia;

use crate::view::WebKitPage;

/// How long a script may take before the answer is `None`.
pub const TIMEOUT: Duration = Duration::from_secs(2);

type Done = Box<dyn FnOnce(Option<String>)>;

thread_local! {
    static NEXT: Cell<u64> = const { Cell::new(0) };
    /// Answers still owed, by number: the timer closure must be `Send`, so it carries the number.
    static WAITING: RefCell<HashMap<u64, Done>> = RefCell::default();
}

/// Gives the answer owed under `id`, once.
fn answer(id: u64, r: Option<String>) {
    if let Some(d) = WAITING.with(|w| w.borrow_mut().remove(&id)) {
        d(r);
    }
}

impl PageMedia for WebKitPage {
    fn run_media_script(&self, script: &str, done: Box<dyn FnOnce(Option<String>)>) {
        let id = NEXT.with(|n| {
            n.set(n.get() + 1);
            n.get()
        });
        WAITING.with(|w| w.borrow_mut().insert(id, done));
        self.eval_in_world(script, None, Box::new(move |r| answer(id, r)));
        let _ = DispatchQueue::main().after(
            DispatchTime::try_from(TIMEOUT).expect("a short delay"),
            move || answer(id, None),
        );
    }
}
