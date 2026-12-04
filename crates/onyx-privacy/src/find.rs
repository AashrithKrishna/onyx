//! Find-in-page state and the counter text.

pub const MAX_MATCHES: usize = 1000;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FindState {
    pub query: String,
    pub count: usize,
    /// The current match, zero-based.
    pub index: usize,
    pub searching: bool,
    pub capped: bool,
}

pub fn counter_text(s: &FindState) -> String {
    if s.query.is_empty() {
        String::new()
    } else if s.searching {
        "Searching…".into()
    } else if s.count == 0 {
        "No matches".into()
    } else if s.capped {
        format!("{MAX_MATCHES}+ matches")
    } else {
        format!("{} of {}", s.index + 1, s.count)
    }
}

impl FindState {
    /// A new query clears the counter until a result arrives.
    pub fn set_query(&mut self, q: &str) {
        self.query = q.to_owned();
        self.count = 0;
        self.index = 0;
        self.capped = false;
        self.searching = !q.is_empty();
    }

    pub fn set_result(&mut self, count: usize, capped: bool) {
        self.count = count.min(MAX_MATCHES);
        self.capped = capped || count > MAX_MATCHES;
        self.index = 0;
        self.searching = false;
    }

    pub fn next(&mut self) {
        if self.count > 0 {
            self.index = (self.index + 1) % self.count;
        }
    }

    pub fn previous(&mut self) {
        if self.count > 0 {
            self.index = (self.index + self.count - 1) % self.count;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(n: usize) -> FindState {
        let mut s = FindState::default();
        s.set_query("x");
        s.set_result(n, false);
        s
    }

    #[test]
    fn counter_text_variants() {
        assert_eq!(counter_text(&found(12)), "1 of 12");
        assert_eq!(counter_text(&found(0)), "No matches");
        let mut s = FindState::default();
        s.set_query("x");
        assert_eq!(counter_text(&s), "Searching…");
    }

    #[test]
    fn next_previous_wrap() {
        let mut s = found(3);
        s.previous();
        assert_eq!(counter_text(&s), "3 of 3");
        s.next();
        assert_eq!(counter_text(&s), "1 of 3");
        let mut none = found(0);
        none.next();
        none.previous();
        assert_eq!(none.index, 0);
    }

    #[test]
    fn cap_reports_plus() {
        let mut s = FindState::default();
        s.set_query("x");
        s.set_result(5000, false);
        assert_eq!(counter_text(&s), "1000+ matches");
        assert_eq!(s.count, 1000);
    }

    #[test]
    fn empty_query_clears_counter() {
        let mut s = found(4);
        s.set_query("");
        assert_eq!(counter_text(&s), "");
        assert!(!s.searching);
    }
}
