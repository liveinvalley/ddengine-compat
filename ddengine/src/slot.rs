// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 ddengine-compat contributors
// See LICENSE for terms.

//! The DLL's one current engine and the LockW8 / UnlockW8 bookkeeping
//! (ADR-0013).
//!
//! The contract does not say which thread calls what, so LockW8 / UnlockW8
//! must be safe on any thread while StartW8V2 / StopW8 replace the engine on
//! another. LockW8 therefore keeps, per thread, the *lock guard itself*
//! (`ArcReentrantMutexGuard`), and the guard owns an `Arc` of the lock:
//! - UnlockW8 cannot unlock a different lock than the one that was locked,
//! - the lock cannot be destroyed while it is held,
//! - the guard is not `Send`, so it can only be released on the thread that
//!   took it, and
//! - the engine does not have to outlive UnlockW8; only its lock does.

// clippy asks for a `const` initializer on windows-gnu although HELD has one.
#![allow(clippy::missing_const_for_thread_local)]
#![forbid(unsafe_code)]

use std::cell::RefCell;
use std::sync::Arc;

use parking_lot::{ArcReentrantMutexGuard, Mutex, RawMutex, RawThreadId, ReentrantMutex};

/// The framebuffer lock (LockW8 / the capture thread). Reentrant, so that a
/// nested LockW8 on one thread does not deadlock.
pub type FbLock = ReentrantMutex<()>;
type HeldLock = ArcReentrantMutexGuard<RawMutex, RawThreadId, ()>;

/// What the slot needs from an engine.
pub trait HasFbLock: Send + Sync {
    fn fb_lock(&self) -> &Arc<FbLock>;
}

thread_local! {
    /// Locks this thread has taken with LockW8 and not yet released (LIFO).
    /// `None` records a LockW8 while idle, keeping Lock/Unlock paired.
    /// Shared by all slots (the DLL has exactly one).
    static HELD: RefCell<Vec<Option<HeldLock>>> = const { RefCell::new(Vec::new()) };
}

pub struct EngineSlot<E> {
    cur: Mutex<Option<Arc<E>>>, // held for a pointer copy at most
}

impl<E: HasFbLock> EngineSlot<E> {
    pub const fn new() -> Self {
        Self {
            cur: Mutex::new(None),
        }
    }

    /// The current engine (`None` when idle). The clone keeps it alive while used.
    pub fn current(&self) -> Option<Arc<E>> {
        self.cur.lock().clone()
    }

    /// Like `current`, but gives up instead of waiting for the slot's lock
    /// (DllMain at process exit, where a killed thread may hold it).
    pub fn try_current(&self) -> Option<Arc<E>> {
        self.cur.try_lock().and_then(|g| g.clone())
    }

    /// Installs `next` and returns the engine it replaces.
    pub fn exchange(&self, next: Option<Arc<E>>) -> Option<Arc<E>> {
        std::mem::replace(&mut *self.cur.lock(), next)
    }

    /// LockW8: lock the current engine's framebuffer lock and remember the guard.
    pub fn lock_current(&self) {
        let lock = self.current().map(|e| Arc::clone(e.fb_lock()));
        let guard = lock.map(|l| ReentrantMutex::lock_arc(&l));
        // try_with: during thread teardown the guard is simply dropped (unlocked)
        let _ = HELD.try_with(|h| h.borrow_mut().push(guard));
    }

    /// UnlockW8: release what this thread's most recent `lock_current` took.
    /// Without a matching `lock_current` it does nothing.
    pub fn unlock_as_locked(&self) {
        let guard = HELD
            .try_with(|h| {
                let mut v = h.borrow_mut();
                let g = v.pop();
                if v.is_empty() {
                    *v = Vec::new(); // no allocation left behind on this thread
                }
                g
            })
            .ok()
            .flatten();
        drop(guard); // releases the lock (outside the RefCell borrow)
    }
}

impl<E: HasFbLock> Default for EngineSlot<E> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Weak;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread;

    struct FakeEngine {
        lock: Arc<FbLock>,
    }
    impl HasFbLock for FakeEngine {
        fn fb_lock(&self) -> &Arc<FbLock> {
            &self.lock
        }
    }
    fn engine() -> Arc<FakeEngine> {
        Arc::new(FakeEngine {
            lock: Arc::new(FbLock::new(())),
        })
    }
    fn held_len() -> usize {
        HELD.with(|h| h.borrow().len())
    }

    #[test]
    fn es_01_idle_lock_then_unlock_is_a_no_op_even_if_an_engine_is_installed_in_between() {
        let slot = EngineSlot::new();
        slot.lock_current(); // idle
        let e = engine();
        slot.exchange(Some(Arc::clone(&e)));
        assert!(!e.lock.is_locked());
        slot.unlock_as_locked(); // must not touch e (it was never locked)
        assert!(!e.lock.is_locked());
        assert_eq!(held_len(), 0);
    }

    #[test]
    fn es_02_unlock_without_lock_does_nothing() {
        let slot = EngineSlot::new();
        let e = engine();
        slot.exchange(Some(Arc::clone(&e)));
        slot.unlock_as_locked();
        assert!(!e.lock.is_locked());
    }

    #[test]
    fn es_03_unlock_goes_to_the_lock_that_was_locked_after_replacement() {
        let slot = EngineSlot::new();
        let (a, b) = (engine(), engine());
        slot.exchange(Some(Arc::clone(&a)));
        slot.lock_current(); // locks a
        slot.exchange(Some(Arc::clone(&b))); // StartW8V2 replaces a with b
        assert!(a.lock.is_owned_by_current_thread());
        slot.unlock_as_locked(); // must unlock a, not b
        assert!(!a.lock.is_locked());
        assert!(!b.lock.is_locked());
    }

    #[test]
    fn es_04_a_lock_held_while_its_engine_is_dropped_lives_until_unlocked() {
        // The engine itself may go; only its lock has to live until unlocked.
        let slot = EngineSlot::new();
        let weak_lock: Weak<FbLock>;
        {
            let a = engine();
            weak_lock = Arc::downgrade(&a.lock);
            slot.exchange(Some(a));
        }
        slot.lock_current();
        drop(slot.exchange(None)); // StopW8: the engine itself is gone now
        assert!(weak_lock.upgrade().is_some_and(|l| l.is_locked()));
        slot.unlock_as_locked(); // last owner of the lock
        assert!(weak_lock.upgrade().is_none());
    }

    #[test]
    fn es_05_nested_lock_unlock_pair_up_lifo() {
        let slot = EngineSlot::new();
        let (a, b) = (engine(), engine());
        slot.exchange(Some(Arc::clone(&a)));
        slot.lock_current(); // a
        slot.exchange(Some(Arc::clone(&b)));
        slot.lock_current(); // b
        slot.unlock_as_locked(); // b
        assert!(!b.lock.is_locked());
        assert!(a.lock.is_locked());
        slot.unlock_as_locked(); // a
        assert!(!a.lock.is_locked());
    }

    #[test]
    fn es_05b_reentrant_lock_on_the_same_engine() {
        let slot = EngineSlot::new();
        let a = engine();
        slot.exchange(Some(Arc::clone(&a)));
        slot.lock_current();
        slot.lock_current(); // FbLock is reentrant
        slot.unlock_as_locked();
        assert!(a.lock.is_locked());
        slot.unlock_as_locked();
        assert!(!a.lock.is_locked());
    }

    #[test]
    fn es_06_lock_unlock_on_another_thread_racing_1000_exchanges() {
        let slot = Arc::new(EngineSlot::<FakeEngine>::new());
        let done = Arc::new(AtomicBool::new(false));
        let locker = {
            let (slot, done) = (Arc::clone(&slot), Arc::clone(&done));
            thread::spawn(move || {
                let mut n = 0u64;
                while !done.load(Ordering::Relaxed) {
                    slot.lock_current();
                    slot.unlock_as_locked();
                    n += 1;
                }
                assert_eq!(held_len(), 0);
                n
            })
        };
        let mut locks = Vec::new();
        for _ in 0..1000 {
            let e = engine();
            locks.push(Arc::downgrade(&e.lock));
            slot.exchange(Some(e));
        }
        slot.exchange(None);
        done.store(true, Ordering::Relaxed);
        locker.join().unwrap();
        // every lock was released and freed: no guard outlived its UnlockW8
        assert!(locks.iter().all(|w| w.upgrade().is_none()));
    }
}
