//! Apple Intelligence: the on-device model through the Swift bridge
//! (`swift/OnyxIntelligence.swift`, built by `build.rs`). The model runs inside macOS, shared
//! with the system, so Onyx loads no model of its own; nothing leaves the Mac.
//!
//! A build without the bridge (an SDK older than 26) reports [`Status::NotBuilt`] and the
//! assistant works without a model.

/// Whether the model can answer on this Mac.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Available,
    /// This Mac can't run Apple Intelligence (Intel, or not an eligible model).
    DeviceNotEligible,
    /// Apple Intelligence is off in System Settings.
    NotEnabled,
    /// The model is still downloading.
    NotReady,
    Unavailable,
    /// macOS 15: Apple Intelligence's model needs macOS 26.
    OsTooOld,
    /// This copy of Onyx was built without the bridge.
    #[cfg_attr(onyx_intelligence, allow(dead_code))]
    NotBuilt,
}

impl Status {
    fn from_code(code: i32) -> Status {
        match code {
            0 => Status::Available,
            1 => Status::DeviceNotEligible,
            2 => Status::NotEnabled,
            3 => Status::NotReady,
            5 => Status::OsTooOld,
            _ => Status::Unavailable,
        }
    }
}

/// Why a reply failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    Cancelled,
    /// More text than the model's context holds.
    TooLong,
    /// Apple's safety rules stopped the reply.
    Guardrail,
    Language,
    NotReady,
    Busy,
    Refused,
    Unavailable,
    Other(String),
}

impl Failure {
    /// The bridge's error code (`code(_:)` in the Swift file).
    pub fn from_code(code: &str) -> Failure {
        match code {
            "cancelled" => Failure::Cancelled,
            "too_long" => Failure::TooLong,
            "guardrail" => Failure::Guardrail,
            "language" => Failure::Language,
            "not_ready" => Failure::NotReady,
            "busy" => Failure::Busy,
            "refused" => Failure::Refused,
            "unavailable" => Failure::Unavailable,
            other => Failure::Other(other.trim_start_matches("other: ").to_string()),
        }
    }
}

/// A reply in flight, for Stop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Job(u64);

/// The reply so far (each call replaces the last), on a background thread.
pub type OnText = Box<dyn Fn(String) + Send>;
/// The full reply or why it failed, once, on a background thread.
pub type OnDone = Box<dyn FnOnce(Result<String, Failure>) + Send>;

#[cfg(onyx_intelligence)]
mod bridge {
    use std::ffi::{CStr, CString, c_char, c_void};

    use super::{Failure, Job, OnDone, OnText};

    type TextFn = extern "C" fn(*mut c_void, *const c_char);
    type DoneFn = extern "C" fn(*mut c_void, *const c_char, *const c_char);

    unsafe extern "C" {
        fn onyx_intelligence_status() -> i32;
        fn onyx_intelligence_respond(
            instructions: *const c_char,
            prompt: *const c_char,
            ctx: *mut c_void,
            on_text: TextFn,
            on_done: DoneFn,
        ) -> u64;
        fn onyx_intelligence_organize(
            instructions: *const c_char,
            prompt: *const c_char,
            ctx: *mut c_void,
            on_text: TextFn,
            on_done: DoneFn,
        ) -> u64;
        fn onyx_intelligence_cancel(id: u64);
    }

    struct Callbacks {
        text: OnText,
        done: OnDone,
    }

    fn string(p: *const c_char) -> Option<String> {
        // SAFETY: the bridge passes NUL-terminated UTF-8 that lives for the call, or null.
        (!p.is_null()).then(|| unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned())
    }

    extern "C" fn on_text(ctx: *mut c_void, text: *const c_char) {
        // SAFETY: `ctx` is the `Callbacks` box made in `start`; the bridge calls this only
        // before `on_done`, which frees it.
        let cb = unsafe { &*(ctx as *const Callbacks) };
        if let Some(t) = string(text) {
            (cb.text)(t);
        }
    }

    extern "C" fn on_done(ctx: *mut c_void, text: *const c_char, error: *const c_char) {
        // SAFETY: the bridge calls this exactly once per request, last; the box is taken back
        // here and never touched again.
        let cb = unsafe { Box::from_raw(ctx as *mut Callbacks) };
        let result = match (string(text), string(error)) {
            (Some(t), _) => Ok(t),
            (None, Some(e)) => Err(Failure::from_code(&e)),
            (None, None) => Err(Failure::Other(String::new())),
        };
        (cb.done)(result);
    }

    pub fn status() -> i32 {
        // SAFETY: a plain query with no arguments.
        unsafe { onyx_intelligence_status() }
    }

    pub fn start(
        organize: bool,
        instructions: &str,
        prompt: &str,
        text: OnText,
        done: OnDone,
    ) -> Option<Job> {
        // Interior NULs would cut the text short; they carry nothing for the model.
        let clean = |s: &str| CString::new(s.replace('\0', "")).unwrap_or_default();
        let (instructions, prompt) = (clean(instructions), clean(prompt));
        let ctx = Box::into_raw(Box::new(Callbacks { text, done })) as *mut c_void;
        // SAFETY: the strings outlive the call (the bridge copies them); `ctx` is freed by
        // `on_done`, which the bridge calls exactly once, also when it returns 0.
        let id = unsafe {
            let f = if organize {
                onyx_intelligence_organize
            } else {
                onyx_intelligence_respond
            };
            f(instructions.as_ptr(), prompt.as_ptr(), ctx, on_text, on_done)
        };
        (id != 0).then_some(Job(id))
    }

    pub fn cancel(job: Job) {
        // SAFETY: an id the bridge returned; unknown ids are ignored.
        unsafe { onyx_intelligence_cancel(job.0) }
    }
}

/// Whether the model can answer now.
pub fn status() -> Status {
    #[cfg(onyx_intelligence)]
    {
        Status::from_code(bridge::status())
    }
    #[cfg(not(onyx_intelligence))]
    {
        let _ = (Status::from_code, Failure::from_code);
        Status::NotBuilt
    }
}

/// Streams a reply to `prompt` under `instructions`. `done` is always called once, also when
/// the model can't run (then this returns `None`).
pub fn respond(instructions: &str, prompt: &str, text: OnText, done: OnDone) -> Option<Job> {
    #[cfg(onyx_intelligence)]
    {
        bridge::start(false, instructions, prompt, text, done)
    }
    #[cfg(not(onyx_intelligence))]
    {
        let _ = (instructions, prompt, text);
        done(Err(Failure::Unavailable));
        None
    }
}

/// Labels each numbered tab in `prompt` with its folder, as the JSON `organize::parse_labels`
/// reads.
/// `done` is always called once.
pub fn organize(instructions: &str, prompt: &str, done: OnDone) -> Option<Job> {
    #[cfg(onyx_intelligence)]
    {
        bridge::start(true, instructions, prompt, Box::new(|_| {}), done)
    }
    #[cfg(not(onyx_intelligence))]
    {
        let _ = (instructions, prompt);
        done(Err(Failure::Unavailable));
        None
    }
}

pub fn cancel(job: Job) {
    #[cfg(onyx_intelligence)]
    bridge::cancel(job);
    #[cfg(not(onyx_intelligence))]
    let _ = job;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bridge_codes_map_to_statuses_and_failures() {
        assert_eq!(Status::from_code(0), Status::Available);
        assert_eq!(Status::from_code(2), Status::NotEnabled);
        assert_eq!(Status::from_code(5), Status::OsTooOld);
        assert_eq!(Status::from_code(99), Status::Unavailable);
        assert_eq!(Failure::from_code("too_long"), Failure::TooLong);
        assert_eq!(Failure::from_code("cancelled"), Failure::Cancelled);
        assert_eq!(
            Failure::from_code("other: boom"),
            Failure::Other("boom".into())
        );
    }

    /// Talks to the real model; needs Apple Intelligence on. Run with
    /// `cargo test -p onyx-app-mac apple -- --ignored`.
    #[test]
    #[ignore = "needs Apple Intelligence turned on"]
    fn the_model_answers_and_organizes() {
        use std::sync::mpsc;
        assert_eq!(status(), Status::Available, "Apple Intelligence is off");
        let (tx, rx) = mpsc::channel();
        let tx2 = tx.clone();
        respond(
            "Reply with one word.",
            "Say: ready",
            Box::new(|_| {}),
            Box::new(move |r| tx.send(r).unwrap()),
        );
        let reply = rx.recv().unwrap().expect("a reply");
        assert!(!reply.trim().is_empty());
        organize(
            "You sort browser tabs into folders.",
            "Tabs:\n1. Rust book — doc.rust-lang.org\n2. Cargo guide — doc.rust-lang.org\n3. Pasta recipe — bbcgoodfood.com\n4. Pizza dough — bbcgoodfood.com",
            Box::new(move |r| tx2.send(r).unwrap()),
        );
        let json = rx.recv().unwrap().expect("a plan");
        let tabs: Vec<_> = ["Rust book", "Cargo guide", "Pasta recipe", "Pizza dough"]
            .iter()
            .map(|t| onyx_ai::organize::TabLine { title: (*t).into(), host: String::new() })
            .collect();
        let plan = onyx_ai::organize::parse_labels(&json, &tabs, "").expect("valid plan");
        assert!(!plan.folders.is_empty());
    }

    /// The assistant's real instructions on real-looking reading and tabs. Prints each reply.
    /// `cargo test -p onyx-app-mac live_assistant -- --ignored --nocapture`.
    #[test]
    #[ignore = "needs Apple Intelligence turned on"]
    fn live_assistant_recall_and_organize() {
        use super::super::model;
        use onyx_ai::library::Source;
        use onyx_ai::organize::{self, TabLine};
        use std::sync::mpsc;
        assert_eq!(status(), Status::Available, "Apple Intelligence is off");
        let ask = |instructions: &str, prompt: &str| {
            let (tx, rx) = mpsc::channel();
            respond(instructions, prompt, Box::new(|_| {}), Box::new(move |r| tx.send(r).unwrap()));
            rx.recv().unwrap().expect("a reply")
        };
        let src = |title: &str, url: &str, text: &str| Source {
            title: title.into(),
            url: url.into(),
            open_url: url.into(),
            text: text.into(),
        };
        let read = vec![
            src("PFAS-eating enzyme found", "https://www.nature.com/articles/pfas",
                "Researchers at the University of Washington found that an enzyme from soil bacteria, \
                 called LadeA, can break the carbon-fluorine bonds in PFAS chemicals. The team said \
                 the enzyme destroyed 60 percent of the PFAS in a sample within 48 hours."),
            src("Best budget headphones 2026", "https://www.theverge.com/headphones",
                "Our pick for budget noise-cancelling headphones is the Soundcore Space Q45 at $99, \
                 with 50 hours of battery life."),
            src("Sourdough starter guide", "https://www.kingarthurbaking.com/starter",
                "Feed your starter twice a day with equal weights of flour and water, and keep it \
                 at about 24 degrees Celsius."),
        ];
        for q in [
            "what was that enzyme that eats pfas",
            "which headphones did I read about and how much were they",
            "how often do I feed the sourdough starter",
            "what's the capital of Australia",
        ] {
            let (prompt, kept) = model::recall_prompt(q, read.clone());
            let reply = ask(model::RECALL_RULES, &prompt);
            let cited: Vec<_> = model::cited_sources(&reply, &kept).into_iter().map(|s| s.label).collect();
            println!("\nQ: {q}\nA: {reply}\n   no answer: {}  cited: {cited:?}", model::is_no_answer(&reply));
        }
        let tabs: Vec<TabLine> = [
            ("Pull request #412: fix swipe", "github.com"),
            ("onyx/crates at main", "github.com"),
            ("objc2 docs: NSStackView", "docs.rs"),
            ("Cheap flights to Tokyo", "google.com"),
            ("Shinjuku hotels", "booking.com"),
            ("Tokyo 5 day itinerary", "lonelyplanet.com"),
            ("Inbox (3)", "mail.google.com"),
            ("Lofi beats to study to", "youtube.com"),
            ("Chicken tikka masala recipe", "bbcgoodfood.com"),
            ("Naan bread recipe", "seriouseats.com"),
            ("Rust async book", "rust-lang.github.io"),
            ("Calendar - Week of Dec 7", "calendar.google.com"),
        ]
        .iter()
        .map(|(t, h)| TabLine { title: (*t).into(), host: (*h).into() })
        .collect();
        for request in [
            "",
            "split work and personal",
            "close the cooking tabs",
            "close my tokyo trip tabs",
        ] {
            let m = organize::label_messages(&tabs, request, "");
            let (tx, rx) = mpsc::channel();
            super::organize(&m[0].content, &m[1].content, Box::new(move |r| tx.send(r).unwrap()));
            let json = rx.recv().unwrap().expect("a plan");
            let plan = if organize::asks_to_close(request) {
                let groups = organize::close_groups(&json, &tabs).expect("groups");
                let m = organize::close_messages(&groups, &tabs, request);
                let reply = ask(&m[0].content, &m[1].content);
                let chosen: Vec<usize> = organize::chosen_groups(&reply, &groups)
                    .into_iter()
                    .filter(|&k| {
                        let m = organize::confirm_messages(&groups[k], &tabs, request);
                        let yes = organize::is_yes(&ask(&m[0].content, &m[1].content));
                        println!("  check {}: {yes}", groups[k].name);
                        yes
                    })
                    .collect();
                organize::close_plan(&chosen, &groups)
            } else {
                organize::parse_labels(&json, &tabs, request).expect("valid plan")
            };
            println!("\nOrganize ({request:?}):");
            for f in &plan.folders {
                let names: Vec<_> = f.tabs.iter().map(|&i| tabs[i].title.as_str()).collect();
                println!("  {}: {names:?}", f.name);
            }
            let closed: Vec<_> = plan.close.iter().map(|&i| tabs[i].title.as_str()).collect();
            println!("  close: {closed:?}");
            assert!(!plan.is_empty());
        }
    }
}
