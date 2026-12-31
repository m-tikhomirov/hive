//! Bound repeated diagnostics without hiding a change in the failed step.
use super::Error;
use std::time::{Duration, Instant};

#[derive(Default)]
pub(crate) struct Attempts {
    pub count: u64,
    reported: Option<(&'static str, &'static str, Option<i32>)>,
    transition: Option<Instant>,
    last_failure: Option<Instant>,
}
impl Attempts {
    pub fn report(&mut self, phase: &'static str, error: Option<&Error>) -> bool {
        self.sample(phase, error, Instant::now(), false)
    }
    pub(crate) fn report_after_quiet(&mut self, phase: &'static str, error: &Error) -> bool {
        self.sample(phase, Some(error), Instant::now(), true)
    }
    pub(super) fn sample(
        &mut self,
        phase: &'static str,
        error: Option<&Error>,
        now: Instant,
        reset_after_quiet: bool,
    ) -> bool {
        if reset_after_quiet
            && self
                .last_failure
                .is_some_and(|t| now.saturating_duration_since(t) >= Duration::from_secs(60))
        {
            *self = Self::default();
        }
        self.last_failure = Some(now);
        self.count = self.count.saturating_add(1);
        let reason = (
            phase,
            error.map_or("", Error::code),
            error.and_then(Error::io_raw_os_error),
        );
        let changed = self.reported.is_some_and(|previous| previous != reason);
        let report_change = changed
            && self
                .transition
                .is_none_or(|t| now.saturating_duration_since(t) >= Duration::from_secs(5));
        if !self.count.is_power_of_two() && !report_change {
            return false;
        }
        if changed {
            self.transition = Some(now);
        }
        self.reported = Some(reason);
        true
    }
}

#[test]
fn transitions_are_visible_without_unbounded_alternating_warnings() {
    let now = Instant::now();
    let mut counter = Attempts::default();
    for n in 1_u64..=8 {
        assert_eq!(
            counter.sample("connect", None, now, true),
            n.is_power_of_two()
        );
    }
    assert!(counter.sample("roster_mismatch", None, now, true));
    for _ in 10..16 {
        assert!(!counter.sample("connect", None, now, true));
    }
    assert!(counter.sample("connect", None, now + Duration::from_secs(60), true));
    assert_eq!(counter.count, 1);
}

#[test]
fn repeated_collection_outages_start_fresh_after_a_quiet_minute() {
    let now = Instant::now();
    let mut counter = Attempts::default();
    let error = super::invalid();
    for _ in 0..1100 {
        counter.sample("collect", Some(&error), now, true);
    }
    assert!(!counter.sample("collect", Some(&error), now + Duration::from_secs(59), true));
    assert!(counter.sample(
        "collect",
        Some(&error),
        now + Duration::from_secs(119),
        true
    ));
    assert_eq!(counter.count, 1);
}
