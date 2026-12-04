//! Running media scripts (play, pause, state) in a page.

pub trait PageMedia {
    /// Evaluates `script` (an expression giving a string or null) in the page and gives `done`
    /// its answer: the string, or `None` for null, an error, or no answer within 2 seconds.
    fn run_media_script(&self, script: &str, done: Box<dyn FnOnce(Option<String>)>);
}
