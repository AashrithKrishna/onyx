//! Find in page on `WKWebView`.

use std::cell::Cell;
use std::ptr::NonNull;

use block2::RcBlock;
use objc2::MainThreadMarker;
use objc2::runtime::AnyObject;
use objc2_foundation::{NSError, NSNumber, NSString};
use objc2_web_kit::{WKFindConfiguration, WKFindResult};
use onyx_engine::caps::{FindOutcome, PageFind};

use crate::WebKitPage;

/// Counts case-insensitive matches of `q` in the page's text nodes, stopping at `max`.
fn count_script(q: &str, max: usize) -> String {
    let q = serde_json::to_string(q).unwrap_or_else(|_| "\"\"".into());
    format!(
        "(function(q,max){{q=q.toLowerCase();if(!q)return 0;var n=0;\
         var w=document.createTreeWalker(document.body||document.documentElement,NodeFilter.SHOW_TEXT,\
         {{acceptNode:function(t){{var p=t.parentNode&&t.parentNode.nodeName;\
         return(p==='SCRIPT'||p==='STYLE'||p==='NOSCRIPT')?NodeFilter.FILTER_REJECT:NodeFilter.FILTER_ACCEPT}}}});\
         var node;while((node=w.nextNode())){{var s=node.nodeValue.toLowerCase();var i=0;\
         while((i=s.indexOf(q,i))!==-1){{n++;if(n>=max)return n;i+=q.length}}}}return n}})({q},{max})"
    )
}

impl PageFind for WebKitPage {
    fn find(&self, q: &str, backwards: bool, wrap: bool, done: Box<dyn FnOnce(FindOutcome)>) {
        let mtm = MainThreadMarker::from(self.web_view());
        // SAFETY: WebKit initialiser and setters on the main thread.
        let config = unsafe {
            let c = WKFindConfiguration::new(mtm);
            c.setBackwards(backwards);
            c.setWraps(wrap);
            c.setCaseSensitive(false);
            c
        };
        let done = Cell::new(Some(done));
        let block = RcBlock::new(move |r: NonNull<WKFindResult>| {
            // SAFETY: WebKit passes a valid result for the duration of the call.
            let matched = unsafe { r.as_ref().matchFound() };
            if let Some(done) = done.take() {
                done(FindOutcome { matched });
            }
        });
        // SAFETY: the block is retained by WebKit until it runs on the main thread.
        unsafe {
            self.web_view()
                .findString_withConfiguration_completionHandler(
                    &NSString::from_str(q),
                    Some(&config),
                    &block,
                )
        };
    }

    fn clear_find(&self) {
        // WebKit has no public "end find"; dropping the page selection removes the highlight.
        // SAFETY: evaluateJavaScript on the main thread with a constant script.
        unsafe {
            self.web_view().evaluateJavaScript_completionHandler(
                &NSString::from_str("getSelection().removeAllRanges()"),
                None,
            )
        };
    }

    fn count_matches(&self, q: &str, max: usize, done: Box<dyn FnOnce(usize)>) {
        let done = Cell::new(Some(done));
        let block = RcBlock::new(move |r: *mut AnyObject, _e: *mut NSError| {
            // SAFETY: WebKit passes the script's result (an NSNumber here) or nil.
            let n = unsafe { r.as_ref() }
                .and_then(|o| o.downcast_ref::<NSNumber>())
                .map_or(0, |n| n.integerValue().max(0) as usize);
            if let Some(done) = done.take() {
                done(n);
            }
        });
        // SAFETY: the block is retained by WebKit until it runs on the main thread; the query
        // is JSON-escaped into the script.
        unsafe {
            self.web_view().evaluateJavaScript_completionHandler(
                &NSString::from_str(&count_script(q, max)),
                Some(&block),
            )
        };
    }
}

#[cfg(test)]
mod tests {
    use super::count_script;

    #[test]
    fn query_is_json_escaped_into_the_script() {
        let s = count_script("a\"); alert(1); (\"", 5);
        assert!(s.contains(r#""a\"); alert(1); (\"""#));
        assert!(s.ends_with(",5)"));
    }
}
