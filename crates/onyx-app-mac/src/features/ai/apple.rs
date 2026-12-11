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
            count: i32,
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

    /// `organize` is the number of items to label (the reply lists exactly that many), or
    /// `None` for a plain reply.
    pub fn start(
        organize: Option<usize>,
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
            match organize {
                Some(count) => onyx_intelligence_organize(
                    instructions.as_ptr(),
                    prompt.as_ptr(),
                    i32::try_from(count).unwrap_or(i32::MAX),
                    ctx,
                    on_text,
                    on_done,
                ),
                None => onyx_intelligence_respond(instructions.as_ptr(), prompt.as_ptr(), ctx, on_text, on_done),
            }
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
        bridge::start(None, instructions, prompt, text, done)
    }
    #[cfg(not(onyx_intelligence))]
    {
        let _ = (instructions, prompt, text);
        done(Err(Failure::Unavailable));
        None
    }
}

/// Labels each of the `count` numbered tabs in `prompt` with its folder, as the JSON
/// `organize::topics` reads (the reply always lists exactly `count`, so the model can't run on).
/// `done` is always called once.
pub fn organize(instructions: &str, prompt: &str, count: usize, done: OnDone) -> Option<Job> {
    #[cfg(onyx_intelligence)]
    {
        bridge::start(Some(count), instructions, prompt, Box::new(|_| {}), done)
    }
    #[cfg(not(onyx_intelligence))]
    {
        let _ = (instructions, prompt, count);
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
            4,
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
            super::organize(&m[0].content, &m[1].content, tabs.len(), Box::new(move |r| tx.send(r).unwrap()));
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

    /// Bookmarks with a folder already in use, and a list long enough for two batches.
    /// `cargo test -p onyx-app-mac live_bookmarks -- --ignored --nocapture`.
    #[test]
    #[ignore = "needs Apple Intelligence turned on"]
    fn live_bookmarks_in_batches() {
        use super::super::model::ORGANIZE_TABS;
        use onyx_ai::organize::{self, TabLine};
        use std::sync::mpsc;
        assert_eq!(status(), Status::Available, "Apple Intelligence is off");
        let kinds: Vec<(&str, &str)> = vec![
            ("IB Biology HL: genetics and inheritance notes", "savemyexams.com"),
            ("Photosynthesis explained", "khanacademy.org"),
            ("Derivatives of trig functions", "khanacademy.org"),
            ("IB Math AA past papers", "revisionvillage.com"),
            ("SAT practice test 4 answers", "collegeboard.org"),
            ("Bluebook digital SAT app", "bluebook.collegeboard.org"),
            ("Common App essay prompts 2026", "commonapp.org"),
            ("MIT admissions blog", "mitadmissions.org"),
            ("Elden Ring boss guide", "fextralife.com"),
            ("Dark Souls Remastered weapons tier list", "reddit.com"),
            ("Minecraft redstone clock tutorial", "minecraft.wiki"),
            ("Steam winter sale", "store.steampowered.com"),
            ("Lunar Client mods", "lunarclient.com"),
            ("Butter chicken recipe", "bbcgoodfood.com"),
            ("Easy naan bread", "seriouseats.com"),
            ("Overnight oats 5 ways", "budgetbytes.com"),
            ("Rust book: ownership", "doc.rust-lang.org"),
            ("objc2 NSStackView docs", "docs.rs"),
            ("onyx repository", "github.com"),
            ("Swift FoundationModels guide", "developer.apple.com"),
            ("LeetCode two sum", "leetcode.com"),
            ("Python pandas cheat sheet", "pandas.pydata.org"),
            ("Spotify Wrapped", "spotify.com"),
            ("Lofi hip hop radio", "youtube.com"),
            ("Taylor Swift tour dates", "ticketmaster.com"),
            ("Nike Air Max 90", "nike.com"),
            ("Mechanical keyboard deals", "amazon.com"),
            ("AirPods Pro 3 review", "theverge.com"),
            ("Flights Hyderabad to Boston", "google.com"),
            ("Boston hotels near MIT", "booking.com"),
            ("Things to do in Boston", "lonelyplanet.com"),
            ("Gmail", "mail.google.com"),
            ("Google Calendar", "calendar.google.com"),
            ("Notion workspace", "notion.so"),
            ("Fusion 360 tutorial: sketch basics", "autodesk.com"),
            ("3D printing tolerances guide", "prusa3d.com"),
            ("CondenSense project notes", "docs.google.com"),
            ("Premier League table", "bbc.com"),
            ("Champions League highlights", "youtube.com"),
            ("NBA scores", "espn.com"),
            ("Weather Hyderabad", "weather.com"),
            ("Chess puzzles", "lichess.org"),
            ("Duolingo Spanish", "duolingo.com"),
            ("Khan Academy: limits", "khanacademy.org"),
            ("Zoom meeting link", "zoom.us"),
        ];
        let lines: Vec<TabLine> =
            kinds.iter().map(|(t, h)| TabLine { title: (*t).into(), host: (*h).into() }).collect();
        let existing = vec!["School".to_string()];
        let label = |items: &[TabLine]| {
            let m = organize::label_messages(items, "", "");
            let (tx, rx) = mpsc::channel();
            organize(&m[0].content, &m[1].content, items.len(), Box::new(move |r| tx.send(r).unwrap()));
            organize::topics(&rx.recv().unwrap().expect("labels"), items).expect("topics")
        };
        let mut acc = vec![];
        for start in (0..lines.len()).step_by(ORGANIZE_TABS) {
            let end = (start + ORGANIZE_TABS).min(lines.len());
            organize::merge_topics(&mut acc, label(&lines[start..end]), start);
        }
        // Second try for the leftovers, together.
        let left = organize::unlabelled(&acc, lines.len());
        println!("  leftovers after the first pass: {}", left.len());
        for chunk in left.chunks(ORGANIZE_TABS) {
            let items: Vec<TabLine> = chunk.iter().map(|&i| lines[i].clone()).collect();
            for mut g in label(&items) {
                g.tabs = g.tabs.iter().map(|&k| chunk[k]).collect();
                organize::merge_topics(&mut acc, vec![g], 0);
            }
        }
        println!("  before tidying: {:?}", acc.iter().map(|g| g.name.as_str()).collect::<Vec<_>>());
        let m = organize::merge_messages(&acc, &lines, &existing);
        let (tx, rx) = mpsc::channel();
        organize(&m[0].content, &m[1].content, acc.len(), Box::new(move |r| tx.send(r).unwrap()));
        let proposed = organize::renames(&rx.recv().unwrap().expect("names"), &acc, &lines).expect("renames");
        let accepted: Vec<(usize, String)> = proposed
            .iter()
            .filter(|(k, name)| {
                let m = organize::rename_check_messages(&acc, *k, name, &proposed, &lines);
                let (tx, rx) = mpsc::channel();
                respond(&m[0].content, &m[1].content, Box::new(|_| {}), Box::new(move |r| tx.send(r).unwrap()));
                let yes = organize::is_yes(&rx.recv().unwrap().expect("check"));
                println!("  {} -> {name}: {yes}", acc[*k].name);
                yes
            })
            .cloned()
            .collect();
        let acc = organize::apply_renames(acc, &accepted);
        let plan = organize::plan_from_topics(acc, "");
        let placed: usize = plan.folders.iter().map(|f| f.tabs.len()).sum();
        for f in &plan.folders {
            let titles: Vec<&str> = f.tabs.iter().map(|&i| kinds[i].0).collect();
            println!("  {} ({}): {titles:?}", f.name, f.tabs.len());
        }
        println!("  placed {placed} of {}", lines.len());
        assert!(placed > lines.len() / 2, "most bookmarks get a folder");
        assert!(plan.folders.iter().any(|f| f.tabs.iter().any(|&i| i >= ORGANIZE_TABS)));
    }
}
