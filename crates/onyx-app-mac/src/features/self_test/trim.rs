//! Lazy panels: the Library and the certificate interstitial are built when first wanted, and a
//! shut Library is freed again. The pictures are looked at in the PNGs these steps write.

use onyx_core::library::LibraryTab;
use onyx_engine::{CertErrorKind, PageEvent};

use super::steps::ctl;
use super::*;

pub fn steps() -> Vec<Step> {
    vec![
        step("lazy panels", "the main window", 300, || {
            shot("lazy-main-window");
            pass("shot lazy-main-window")
        }),
        step("lazy panels", "a shut Library is not built", 300, || {
            crate::features::library::test_reset_pulled();
            crate::features::library::close();
            expect(!crate::features::library::test_is_built(), "not built", "built while shut")
        }),
        step("lazy panels", "opening builds it", 600, || {
            crate::features::library::open(Some(LibraryTab::History));
            let ok = crate::features::library::test_is_built() && crate::features::library::is_open();
            shot("lazy-library-history");
            expect(ok, "built and open", "did not open")
        }),
        step("lazy panels", "closing frees it and it comes back on the section it showed", 600, || {
            crate::features::library::close();
            let freed = !crate::features::library::test_is_built();
            crate::features::library::open(None);
            let tab = crate::features::library::test_search_state().map(|(_, t)| t);
            crate::features::library::close();
            expect(freed && tab == Some(LibraryTab::History), "freed, rebuilt on History", format!("freed {freed}, tab {tab:?}"))
        }),
        step("lazy panels", "a certificate error builds and shows the interstitial", 600, || {
            let Some(cx) = crate::context::context() else { return fail("no context") };
            let Some(tab) = ctl().borrow().selected() else { return fail("no tab") };
            let url = url::Url::parse("https://expired.example/").expect("url");
            crate::features::dispatch_page_event_for_test(&cx, tab, &PageEvent::CertificateError { url, kind: CertErrorKind::Expired });
            shot("lazy-interstitial");
            pass("shot lazy-interstitial")
        }),
        step("lazy panels", "loading again clears it", 300, || {
            let Some(cx) = crate::context::context() else { return fail("no context") };
            let Some(tab) = ctl().borrow().selected() else { return fail("no tab") };
            crate::features::dispatch_page_event_for_test(&cx, tab, &PageEvent::LoadStarted);
            shot("lazy-interstitial-cleared");
            pass("cleared")
        }),
    ]
}
