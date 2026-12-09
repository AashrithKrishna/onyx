//! Phase 0 checks for the password manager: the test server's login pages load, a POST body
//! arrives (also one over 8 KB), and the second listener is a different origin.

use super::steps::{eval, got, open};
use super::*;

const F: &str = "passwords skeleton";

pub fn steps() -> Vec<Step> {
    vec![
        step(F, "the plain login form loads with a password field", 1500, || {
            open("/login-form", "Sign in");
            pass("opened")
        }),
        step(F, "the page reports its password fields", 1500, || {
            eval("pw-form", "document.querySelectorAll('input[type=password]').length + ':' + document.title");
            pass("asked")
        }),
        step(F, "the form has one password field", 600, || {
            let g = got("pw-form");
            expect(g == "1:Sign in", g.clone(), format!("got {g:?}"))
        }),
        step(F, "submitting the form sends its body to /login-post", 100, || {
            clear_hits();
            eval("pw-submit", "document.querySelector('[name=username]').value='ash'; document.querySelector('[name=password]').value='pw-test-1'; document.getElementById('f').submit(); 'ok'");
            pass("submitted")
        }),
        step(F, "the POST body arrived and the success page shows", 1500, || {
            let hits = hits_for("/login-post");
            let body = hits.first().map(|h| String::from_utf8_lossy(&h.body).to_string()).unwrap_or_default();
            let post = hits.first().is_some_and(|h| h.method == "POST");
            expect(
                post && body == "username=ash&password=pw-test-1",
                "POST with its body",
                format!("hits {}, post {post}, body {body:?}", hits.len()),
            )
        }),
        step(F, "a POST body over 8 KB is read in full", 100, || {
            clear_hits();
            eval("pw-big", "fetch('/login-post',{method:'POST',headers:{'Content-Type':'text/plain'},body:'x'.repeat(30000)}).then(r=>r.status).then(String)");
            pass("sent")
        }),
        step(F, "all 30000 bytes arrived", 1500, || {
            let n = hits_for("/login-post").first().map_or(0, |h| h.body.len());
            expect(n == 30000, "30000 bytes", format!("{n} bytes"))
        }),
        step(F, "the cross-origin iframe page loads the other listener's form", 100, || {
            clear_hits();
            let port2 = with(|r| r.port2);
            open(&format!("/login-iframe?p={port2}"), "Framed sign in");
            pass("opened")
        }),
        step(F, "the iframe's form was served by the second port and is cross-origin", 2000, || {
            let (port, port2) = with(|r| (r.port, r.port2));
            let served = hits_for("/login-form").iter().any(|h| h.port == port2);
            eval("pw-cross", "(() => { try { frames[0].document.title; return 'same' } catch (e) { return 'cross' } })()");
            expect(served && port != port2, "served by the second listener", format!("served {served}, ports {port} {port2}"))
        }),
        step(F, "the parent cannot read the iframe", 600, || {
            let g = got("pw-cross");
            expect(g == "cross", "cross-origin", format!("got {g:?}"))
        }),
        step(F, "the hidden-field trap page has one visible form and three hidden password fields", 100, || {
            open("/hidden-trap", "Hidden trap");
            pass("opened")
        }),
        step(F, "the page reports its password fields and which are visible", 1500, || {
            eval("pw-trap", "document.querySelectorAll('input[type=password]').length + ':' + [...document.querySelectorAll('input[type=password]')].filter(e => e.offsetWidth > 0 && e.offsetHeight > 0 && getComputedStyle(e).opacity > 0 && e.getBoundingClientRect().left >= 0).length");
            pass("asked")
        }),
        step(F, "four password inputs, one visible", 600, || {
            let g = got("pw-trap");
            expect(g == "4:1", g.clone(), format!("got {g:?}"))
        }),
    ]
}
