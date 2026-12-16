//! Mutex locking that survives a panic elsewhere.
//!
//! A std mutex is "poisoned" when a thread panics while holding it, and
//! `lock().unwrap()` then panics in every later caller: one failed
//! background task would take the whole window down with it. The data behind
//! Shellport's locks (terminal screens, sync and sharing state, ...) stays
//! usable after such a panic, so `locked()` hands out the guard either way.

use std::sync::{Mutex, MutexGuard};

pub trait LockExt<T: ?Sized> {
    /// Like `lock().unwrap()`, but a poisoned lock is used anyway.
    fn locked(&self) -> MutexGuard<'_, T>;
}

impl<T: ?Sized> LockExt<T> for Mutex<T> {
    fn locked(&self) -> MutexGuard<'_, T> {
        self.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn a_poisoned_lock_still_works() {
        let m = Arc::new(Mutex::new(1));
        let m2 = m.clone();
        let _ = std::thread::spawn(move || {
            let _guard = m2.lock().unwrap();
            panic!("a background task fails while holding the lock");
        })
        .join();
        assert!(m.is_poisoned());
        *m.locked() += 1;
        assert_eq!(*m.locked(), 2);
    }
}
