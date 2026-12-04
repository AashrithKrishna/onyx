//! Reads a page's own name for pinned-tab auto-naming. Evaluated in the main frame, read-only.

use std::cell::Cell;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_foundation::{NSError, NSString};
use objc2_web_kit::WKWebView;

/// `og:site_name`, else `application-name`, else `null`.
const SCRIPT: &str = r#"(() => {
  const meta = (k) => {
    const el = document.querySelector(`meta[property="${k}" i], meta[name="${k}" i]`);
    return el && el.content ? el.content.trim() : "";
  };
  return meta("og:site_name") || meta("application-name") || null;
})()"#;

pub(crate) fn read(view: &Retained<WKWebView>, done: Box<dyn FnOnce(Option<String>)>) {
    let done = Cell::new(Some(done));
    let block = RcBlock::new(move |result: *mut AnyObject, _err: *mut NSError| {
        // SAFETY: WebKit passes the script's result (an NSString here, NSNull for null) or nil.
        let name = unsafe { result.as_ref() }
            .and_then(|o| o.downcast_ref::<NSString>())
            .map(|s| s.to_string());
        if let Some(done) = done.take() {
            done(name);
        }
    });
    // SAFETY: the block is retained by WebKit until it runs on the main thread.
    unsafe { view.evaluateJavaScript_completionHandler(&NSString::from_str(SCRIPT), Some(&block)) };
}

#[cfg(test)]
mod tests {
    use super::SCRIPT;

    #[test]
    fn script_prefers_og_site_name_then_application_name() {
        let og = SCRIPT.find(r#"meta("og:site_name")"#).unwrap();
        let app = SCRIPT.find(r#"meta("application-name")"#).unwrap();
        assert!(og < app);
        assert!(SCRIPT.ends_with("null;\n})()"));
    }
}
