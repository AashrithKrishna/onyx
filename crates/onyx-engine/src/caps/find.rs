//! Find in page.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FindOutcome {
    pub matched: bool,
}

pub trait PageFind {
    /// Selects the next (or previous) match for `q`.
    fn find(&self, q: &str, backwards: bool, wrap: bool, done: Box<dyn FnOnce(FindOutcome)>);
    /// Drops the current selection.
    fn clear_find(&self);
    /// How many times `q` appears in the page's text, counting at most `max`.
    fn count_matches(&self, q: &str, max: usize, done: Box<dyn FnOnce(usize)>);
}
