//! The welcome tour: the bundled page over the main window, its narrow bridge, the two native
//! lessons and the default-browser request. Shown once (and by the "tour" command); a quit
//! resumes it where it was.

pub mod actions;
pub mod default_browser;
pub mod lessons_monitor;
pub mod overlay;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2_app_kit::{NSAlert, NSAlertFirstButtonReturn, NSEvent, NSWorkspace};
use objc2_foundation::NSString;
use onyx_core::shortcuts::SpaceModifier;
use onyx_engine_webkit::local_page::LocalPage;
use onyx_onboarding::lessons::LessonDetector;
use onyx_onboarding::msg::{self, Inbound, Outbound, Scene, StateView};
use onyx_onboarding::presets::{self, TOUCHED_KEYS};
use onyx_onboarding::sources::Source;
use onyx_onboarding::state::{self, OnboardingState};

use super::import::{self, MainOnly};
use crate::context::AppContext;

/// `ONYX_SHOW_TOUR=1` shows the tour even when it was finished.
const FORCE_VAR: &str = "ONYX_SHOW_TOUR";

/// The tour runs on first launch (a fresh `ONYX_DATA_DIR` counts) or when forced.
pub fn should_show_on_launch(state: &OnboardingState, forced: bool) -> bool {
    !state.done || forced
}

pub fn forced() -> bool {
    std::env::var_os(FORCE_VAR).is_some_and(|v| v == "1")
}

pub struct Welcome {
    cx: Rc<AppContext>,
    page: RefCell<Option<LocalPage>>,
    state: RefCell<OnboardingState>,
    replay: bool,
    /// A replay asks once before a preset changes settings again.
    preset_confirmed: Cell<bool>,
    detector: RefCell<LessonDetector>,
    /// The extensions the extensions step offered (the only ids an install may name).
    offered: RefCell<Vec<msg::ExtensionCard>>,
}

thread_local! {
    static WELCOME: RefCell<Option<Rc<Welcome>>> = const { RefCell::new(None) };
}

pub fn current() -> Option<Rc<Welcome>> {
    WELCOME.with(|w| w.borrow().clone())
}

pub fn is_showing() -> bool {
    current().is_some()
}

/// Shows the tour over the normal window. `replay` is the "tour" command: it skips the
/// import scene and asks before a preset changes settings again.
pub fn show(cx: Rc<AppContext>, replay: bool) {
    if is_showing() || cx.controller.borrow().is_private() {
        return;
    }
    let mut st = state::load(&cx.data_dir);
    if replay && st.done {
        st.scene = Scene::Hello;
    }
    let want = space_modifier(&cx);
    let page = LocalPage::new(
        cx.mtm,
        overlay::welcome_dir(),
        "welcome",
        Box::new(|body| {
            // Handled after WebKit returns, so a `finish` can tear the page down safely.
            let body = MainOnly::new(body.to_owned());
            DispatchQueue::main().exec_async(move || receive(&body.take()));
        }),
    );
    overlay::attach(&page, &cx.window);
    page.load("index.html");
    let w = Rc::new(Welcome {
        cx,
        page: RefCell::new(Some(page)),
        state: RefCell::new(st),
        replay,
        preset_confirmed: Cell::new(!replay),
        detector: RefCell::new(LessonDetector::new(want)),
        offered: RefCell::default(),
    });
    WELCOME.with(|s| *s.borrow_mut() = Some(w));
}

/// Takes the tour down: the web view, its handler and its content process go.
pub fn dismiss() {
    if let Some(w) = WELCOME.with(|s| s.borrow_mut().take())
        && let Some(page) = w.page.borrow_mut().take()
    {
        page.destroy();
        w.cx.window.makeFirstResponder(None);
    }
}

fn space_modifier(cx: &AppContext) -> SpaceModifier {
    let value = cx
        .settings
        .borrow()
        .search_hits("")
        .into_iter()
        .find(|h| h.key == "spaces.switch_modifier")
        .map(|h| h.value);
    match value.as_ref().and_then(|v| v.as_str()) {
        Some("control") => SpaceModifier::Control,
        _ => SpaceModifier::Option,
    }
}

/// Handles one page message (also the self-test's way to play the page's part).
pub(crate) fn receive(body: &str) {
    let Some(w) = current() else { return };
    match msg::parse(body) {
        Ok(m) => w.handle(m),
        Err(e) => eprintln!("onyx: tour message refused ({e:?})"),
    }
}

/// Sends `m` to the tour page, if it is still showing.
pub fn post(m: &Outbound) {
    if let Some(w) = current()
        && let Some(p) = w.page.borrow().as_ref()
    {
        p.post(&m.to_js());
    }
}

impl Welcome {
    fn handle(self: &Rc<Self>, m: Inbound) {
        actions::update_state(&mut self.state.borrow_mut(), &m);
        match &m {
            Inbound::Ready => {
                post(&Outbound::State(self.view()));
                post(&Outbound::Capability {
                    name: "bitwarden".into(),
                    available: false,
                });
            }
            Inbound::ApplyPreset(p) => self.apply_preset(*p),
            Inbound::SetTheme(_) | Inbound::SetAppearance(_) => self.apply_theme(),
            Inbound::SetFont(f) => {
                let ok = self
                    .cx
                    .settings
                    .borrow_mut()
                    .set_json("ui.font", f.family().into())
                    .is_ok();
                if ok {
                    crate::features::settings_ui::commit(&self.cx, &["ui.font"], &[]);
                }
            }
            Inbound::SetEngine(e) => {
                let ok = self
                    .cx
                    .settings
                    .borrow_mut()
                    .set_json("bar.search_engine", e.id().into())
                    .is_ok();
                if ok {
                    crate::features::settings_ui::commit(&self.cx, &["bar.search_engine"], &[]);
                }
            }
            Inbound::InstallExtensions(ids) => {
                let names: std::collections::HashMap<String, String> = self
                    .offered
                    .borrow()
                    .iter()
                    .map(|c| (c.id.clone(), c.name.clone()))
                    .collect();
                // Only what was offered: a message can't make Onyx install anything else.
                let ids: Vec<(String, String)> = ids
                    .iter()
                    .filter_map(|id| Some((id.clone(), names.get(id)?.clone())))
                    .collect();
                crate::features::extensions::install_many(
                    ids,
                    Rc::new(|installed, failed| post(&Outbound::ExtensionsDone { installed, failed })),
                );
            }
            Inbound::DetectBrowsers => {
                // Profiles are listed on a worker; the page gets its cards when they are ready.
                import::flow(&self.cx)
                    .load_cards(Box::new(|browsers| post(&Outbound::Browsers { browsers })));
            }
            Inbound::StartImport(_) | Inbound::StartImportProfiles(..) => {
                let (ids, picks): (&[String], &[(String, String)]) = match &m {
                    Inbound::StartImportProfiles(ids, picks) => (ids, picks),
                    Inbound::StartImport(ids) => (ids, &[]),
                    _ => unreachable!(),
                };
                let sources: Vec<Source> = ids.iter().filter_map(|i| Source::from_id(i)).collect();
                let flow = import::flow(&self.cx);
                // Only profiles the app itself listed count; anything else is dropped.
                let mut choice = onyx_onboarding::service::ProfileChoice::new();
                // A source that had picks always gets an entry, even an empty one: picks that
                // don't validate import nothing from it, never every profile.
                for (src, _) in picks {
                    if let Some(source) = Source::from_id(src) {
                        choice.entry(source).or_default();
                    }
                }
                for (src, profile) in picks {
                    if let Some(source @ Source::Browser(kind)) = Source::from_id(src)
                        && sources.contains(&source)
                        && flow.profiles(kind).iter().any(|p| &p.id == profile)
                    {
                        choice.entry(source).or_default().push(profile.clone());
                    }
                }
                flow.start_with(
                    sources,
                    choice,
                    false,
                    Rc::new(|m| {
                        if let Outbound::Extensions { items } = &m
                            && let Some(w) = current()
                        {
                            *w.offered.borrow_mut() = items.clone();
                        }
                        post(&m)
                    }),
                );
            }
            Inbound::InstallBitwarden => post(&Outbound::Unavailable {
                what: "bitwarden".into(),
            }),
            Inbound::OpenAiSetup => post(&Outbound::Unavailable { what: "ai".into() }),
            Inbound::SetDefaultBrowser => post(&Outbound::DefaultBrowser {
                reply: default_browser::request().id().into(),
            }),
            Inbound::Finish { .. } => {}
            Inbound::MarkLesson(_) | Inbound::Goto(_) => {}
        }
        // The import keeps its own record (`imported`); keep it, save the rest.
        let mut st = self.state.borrow_mut();
        let on_disk = state::load(&self.cx.data_dir);
        st.imported = on_disk.imported;
        if !matches!(m, Inbound::Finish { .. }) {
            st.pending_safari = on_disk.pending_safari;
        }
        if state::save(&self.cx.data_dir, &st).is_err() {
            eprintln!("onyx: couldn't save the tour state");
        }
        drop(st);
        if matches!(m, Inbound::Finish { .. }) {
            dismiss();
        }
    }

    fn view(&self) -> StateView {
        let st = self.state.borrow();
        StateView {
            scene: st.resume_scene().id().into(),
            preset: st.preset.map(|p| p.id().into()),
            theme: st.theme.map(|t| t.id().into()),
            appearance: st.appearance.map(|a| a.id().into()),
            font: st.font.map(|f| f.id().into()),
            engine: st.engine.map(|e| e.id().into()),
            lessons: st.lessons.iter().map(|l| l.id().into()).collect(),
            ticked: st.ticked.clone(),
            imported: st.imported.clone(),
            reduce_motion: NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion(),
            replay: self.replay,
            bitwarden: false,
        }
    }

    fn apply_preset(self: &Rc<Self>, p: msg::PresetId) {
        if self.preset_confirmed.get() {
            let report = presets::apply_preset(&mut self.cx.settings.borrow_mut(), p);
            if !report.not_registered.is_empty() {
                eprintln!(
                    "onyx: {} preset settings wait for later steps",
                    report.not_registered.len()
                );
            }
            crate::features::settings_ui::commit(&self.cx, &TOUCHED_KEYS, &TOUCHED_KEYS);
            return;
        }
        let alert = NSAlert::new(self.cx.mtm);
        alert.setMessageText(&NSString::from_str("Change your settings again?"));
        alert.setInformativeText(&NSString::from_str(
            "This preset replaces the layout and tab settings you have now.",
        ));
        alert.addButtonWithTitle(&NSString::from_str("Change settings"));
        alert.addButtonWithTitle(&NSString::from_str("Keep mine"));
        let me = Rc::clone(self);
        let handler = RcBlock::new(move |response: isize| {
            if response == NSAlertFirstButtonReturn {
                me.preset_confirmed.set(true);
                me.apply_preset(p);
            }
        });
        alert.beginSheetModalForWindow_completionHandler(&self.cx.window, Some(&handler));
    }

    /// The chosen tour theme and appearance on the current space.
    fn apply_theme(&self) {
        let (theme, appearance) = {
            let st = self.state.borrow();
            (st.theme, st.appearance.unwrap_or(msg::Appearance::Auto))
        };
        let mut c = self.cx.controller.borrow_mut();
        let space = c.current_space();
        let next = match theme {
            Some(t) => Some(actions::theme_for(t, appearance)),
            None => c.tree().space(space).and_then(|s| s.theme.clone()).map(|mut t| {
                t.scheme = actions::scheme(appearance);
                t
            }),
        };
        if let Some(t) = next
            && c.set_space_theme(space, Some(t)).is_err()
        {
            eprintln!("onyx: couldn't set the space theme");
        }
    }

    /// A key or scroll during the Spaces or Search lesson. True swallows the event.
    pub fn on_event(&self, event: &NSEvent) -> bool {
        let scene = self.state.borrow().scene;
        if !matches!(scene, Scene::Spaces | Scene::Search) {
            return false;
        }
        let in_window = event
            .window(self.cx.mtm)
            .is_some_and(|w| std::ptr::eq(&*w, &*self.cx.window));
        let Some(input) = lessons_monitor::input(event).filter(|_| in_window) else {
            return false;
        };
        let lesson = self.detector.borrow_mut().feed(input);
        if let Some(l) = lesson {
            self.state.borrow_mut().mark_lesson(l);
            let _ = state::save(&self.cx.data_dir, &self.state.borrow());
            post(&Outbound::LessonDone { lesson: l });
        }
        lessons_monitor::swallow(&input, lesson.is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_show_on_launch_only_when_not_done_or_forced() {
        let fresh = OnboardingState::default();
        let done = OnboardingState {
            done: true,
            ..Default::default()
        };
        assert!(should_show_on_launch(&fresh, false));
        assert!(!should_show_on_launch(&done, false));
        assert!(should_show_on_launch(&done, true));
    }

    #[test]
    fn open_ai_setup_is_always_unavailable_in_v1() {
        // The page may ask; the reply is fixed.
        assert_eq!(
            msg::parse(r#"{"type":"openAISetup"}"#),
            Ok(Inbound::OpenAiSetup)
        );
        let reply = Outbound::Unavailable { what: "ai".into() }.to_js();
        assert!(reply.contains(r#""type":"unavailable""#));
    }

    #[test]
    fn set_font_rejects_anything_outside_the_four() {
        assert!(msg::parse(r#"{"type":"setFont","font":"Comic Sans"}"#).is_err());
    }
}
