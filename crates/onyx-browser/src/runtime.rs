//! The seam to step 3's per-tab web views: sleep state and memory per tab.
use uuid::Uuid;

/// One tab's measured memory. Tabs sharing a web process share `pid`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryUse {
    pub bytes: u64,
    pub pid: u32,
    /// How many other tabs live in the same process.
    pub shared_with: u32,
}

pub trait TabRuntime {
    fn is_asleep(&self, item: Uuid) -> bool;
    fn memory(&self, item: Uuid) -> Option<MemoryUse>;
    /// Puts a tab to sleep; `false` when the sleeper protects it (audio, capture, dirty form, ...).
    fn sleep(&mut self, item: Uuid) -> bool;
}

/// Used until a real runtime is wired: nothing asleep, nothing measured, sleep refused.
pub struct NoRuntime;

impl TabRuntime for NoRuntime {
    fn is_asleep(&self, _: Uuid) -> bool {
        false
    }
    fn memory(&self, _: Uuid) -> Option<MemoryUse> {
        None
    }
    fn sleep(&mut self, _: Uuid) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_runtime_refuses_sleep() {
        let mut rt = NoRuntime;
        let id = Uuid::new_v4();
        assert!(!rt.sleep(id));
        assert!(!rt.is_asleep(id));
        assert_eq!(rt.memory(id), None);
    }
}
