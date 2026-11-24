//! The global-block guard and its confirm-or-revert timer.

use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GlobalState {
    Off,
    On,
    PendingConfirm(Instant),
}

/// Tracks whether the global block is active and whether it still waits for a confirmation.
///
/// Enforcement is ALREADY applied in `PendingConfirm`; the timer only decides whether to keep it.
#[derive(Debug, Clone)]
pub struct GlobalGuard {
    state: GlobalState,
}

impl Default for GlobalGuard {
    fn default() -> Self {
        Self::new()
    }
}

impl GlobalGuard {
    pub fn new() -> Self {
        Self {
            state: GlobalState::Off,
        }
    }

    pub fn state(&self) -> GlobalState {
        self.state
    }

    /// `true` in `On` and in `PendingConfirm`.
    pub fn is_on(&self) -> bool {
        !matches!(self.state, GlobalState::Off)
    }

    pub fn pending_deadline(&self) -> Option<Instant> {
        match self.state {
            GlobalState::PendingConfirm(deadline) => Some(deadline),
            _ => None,
        }
    }

    /// `None` goes straight to `On`; `Some` boots `PendingConfirm` (or RESETS its deadline).
    /// From `On` nothing changes and no timer is armed.
    pub fn enable(&mut self, now: Instant, confirm_within: Option<Duration>) {
        match (self.state, confirm_within) {
            (GlobalState::On, _) => {}
            (_, Some(delay)) => self.state = GlobalState::PendingConfirm(now + delay),
            (_, None) => self.state = GlobalState::On,
        }
    }

    pub fn confirm(&mut self) {
        if matches!(self.state, GlobalState::PendingConfirm(_)) {
            self.state = GlobalState::On;
        }
    }

    pub fn disable(&mut self) {
        self.state = GlobalState::Off;
    }

    /// `true` means the pending block was reverted to `Off`.
    pub fn on_deadline(&mut self, now: Instant) -> bool {
        if let GlobalState::PendingConfirm(deadline) = self.state {
            if now >= deadline {
                self.state = GlobalState::Off;
                return true;
            }
        }
        false
    }
}
