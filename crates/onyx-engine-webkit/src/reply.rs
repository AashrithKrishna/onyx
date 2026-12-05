//! WebKit aborts the app when a completion or decision handler is dropped without being
//! called. A `Reply` answers exactly once: with the value it is given, or with its safe default
//! when it is dropped unanswered (a host that discards its callback, a closed tab).

type Pending<T> = (T, Box<dyn FnOnce(T)>);

pub(crate) struct Reply<T> {
    inner: Option<Pending<T>>,
}

impl<T> Reply<T> {
    /// `fallback` is what `send` gets if this is dropped first.
    pub(crate) fn new(fallback: T, send: impl FnOnce(T) + 'static) -> Self {
        Reply {
            inner: Some((fallback, Box::new(send))),
        }
    }

    pub(crate) fn answer(mut self, value: T) {
        if let Some((_, send)) = self.inner.take() {
            send(value);
        }
    }
}

impl<T> Drop for Reply<T> {
    fn drop(&mut self) {
        if let Some((fallback, send)) = self.inner.take() {
            send(fallback);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    #[test]
    fn answers_once_with_the_value_or_the_fallback() {
        let seen = Rc::new(RefCell::new(Vec::new()));
        let s = seen.clone();
        Reply::new(0, move |v| s.borrow_mut().push(v)).answer(7);
        let s = seen.clone();
        drop(Reply::new(1, move |v| s.borrow_mut().push(v)));
        assert_eq!(*seen.borrow(), vec![7, 1]);
    }
}
