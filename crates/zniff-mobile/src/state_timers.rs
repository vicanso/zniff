//! Event-driven 0 Hz idle timer scheduler for `zniff-mobile` (`mDNS`, prefs debounce, auto-push, toasts).

use std::time::Duration;

use nsh_core::prelude::*;
use nsh_core::time::{Instant, now};

use crate::state::MobileAppState;

const TOAST_TICK_MS: u64 = 80;

impl MobileAppState {
    /// Returns `true` while either a one-shot deadline timer or toast lifecycle interval is armed.
    pub fn has_active_timers(&self) -> bool {
        self.deadline_timer.borrow().is_some() || self.toast_timer.borrow().is_some()
    }

    fn earliest_deadline(&self) -> Option<Instant> {
        [
            *self.mdns_deadline.borrow(),
            self.prefs_dirty_deadline.get(),
            self.next_auto_push_at.get(),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    pub(crate) fn reschedule_deadline_timer(&self) {
        let next = self.earliest_deadline();
        if next == self.scheduled_deadline.get()
            && (next.is_none() || self.deadline_timer.borrow().is_some())
        {
            return;
        }
        self.scheduled_deadline.set(next);
        let prev = self.deadline_timer.borrow_mut().take();
        if let Some(timer) = prev {
            timer.cancel();
        }
        let Some(target) = next else {
            return;
        };
        if !self.root_owner.is_live() {
            return;
        }
        let delay = target.saturating_duration_since(now());
        let st = self.clone();
        let spawned = self.root_owner.run(|| {
            set_timeout(delay, move || {
                st.scheduled_deadline.set(None);
                let _ = st.deadline_timer.borrow_mut().take();
                st.advance_timers_at(now());
            })
        });
        *self.deadline_timer.borrow_mut() = Some(spawned);
    }

    pub(crate) fn sync_toast_timer(&self) {
        if self.toast_manager.borrow().is_empty() {
            let prev = self.toast_timer.borrow_mut().take();
            if let Some(timer) = prev {
                timer.cancel();
            }
            return;
        }
        if self.toast_timer.borrow().is_some() || !self.root_owner.is_live() {
            return;
        }
        let st = self.clone();
        let spawned = self.root_owner.run(|| {
            set_interval(Duration::from_millis(TOAST_TICK_MS), move || {
                st.advance_toasts_at(now());
            })
        });
        *self.toast_timer.borrow_mut() = Some(spawned);
    }

    fn advance_toasts_at(&self, at: Instant) {
        if self.toast_manager.borrow().is_empty() {
            self.sync_toast_timer();
            return;
        }
        let paused = self.toast_expanded.get_untracked();
        let changed = self.toast_manager.borrow_mut().advance(at, paused).changed;
        if changed {
            self.sync_visible_toasts();
        }
        self.sync_toast_timer();
    }

    /// Periodic UI timer tick advancing discovery timeout and toast lifecycle.
    pub fn tick_timers(&self) {
        self.advance_timers_at(now());
    }

    /// Deterministic timer progression entry point shared by the one-shot scheduler and headless tests.
    pub fn advance_timers_at(&self, at: Instant) {
        let mdns_expired = self
            .mdns_deadline
            .borrow()
            .is_some_and(|deadline| at >= deadline);
        if mdns_expired {
            *self.mdns_deadline.borrow_mut() = None;
            if self.mdns_discovering.get_untracked() {
                self.mdns_discovering.set(false);
            }
        }
        self.flush_scheduled_prefs(at);
        if let Some(deadline) = self.next_auto_push_at.get()
            && at >= deadline
        {
            self.next_auto_push_at.set(None);
            #[cfg(not(test))]
            crate::sync_tab::spawn_auto_push_if_needed(self);
        }
        self.reschedule_deadline_timer();
        self.advance_toasts_at(at);
    }
}
