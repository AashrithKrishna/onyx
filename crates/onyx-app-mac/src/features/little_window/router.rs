//! Links that should open in the Little window or a new window. Step 9's link router (the
//! Cmd-Option-click and the context menu) calls these through feature actions, so nothing
//! here edits step 9's files: `little.open_link:<url>` and `window.open_link:<url>`.

use url::Url;

pub const LITTLE: &str = "little.open_link:";
pub const WINDOW: &str = "window.open_link:";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkAction {
    OpenInLittleWindow(Url),
    OpenInNewWindow(Url),
}

/// Reads a link action; only `http` and `https` addresses are accepted.
pub fn parse(action: &str) -> Option<LinkAction> {
    let (make, rest): (fn(Url) -> LinkAction, &str) = if let Some(r) = action.strip_prefix(LITTLE) {
        (LinkAction::OpenInLittleWindow, r)
    } else if let Some(r) = action.strip_prefix(WINDOW) {
        (LinkAction::OpenInNewWindow, r)
    } else {
        return None;
    };
    let url = Url::parse(rest).ok()?;
    matches!(url.scheme(), "http" | "https").then(|| make(url))
}

/// The menu titles step 9's context menu shows.
#[allow(dead_code, reason = "read by step 9's link router once it merges")]
pub const LITTLE_TITLE: &str = "Open link in Little window";
#[allow(dead_code, reason = "read by step 9's link router once it merges")]
pub const WINDOW_TITLE: &str = "Open in new window";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn router_registers_little_window_click_and_context() {
        let u = Url::parse("https://example.com/a").unwrap();
        assert_eq!(
            parse("little.open_link:https://example.com/a"),
            Some(LinkAction::OpenInLittleWindow(u.clone()))
        );
        assert_eq!(
            parse("window.open_link:https://example.com/a"),
            Some(LinkAction::OpenInNewWindow(u))
        );
        // Other schemes and other actions are not link actions.
        assert_eq!(parse("little.open_link:javascript:alert(1)"), None);
        assert_eq!(parse("little.open_link:file:///etc/passwd"), None);
        assert_eq!(parse("little.new"), None);
        assert_eq!(LITTLE_TITLE, "Open link in Little window");
    }
}
