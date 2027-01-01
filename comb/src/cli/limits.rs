use std::time::Duration;

pub(super) const CAPABILITIES: Duration = Duration::from_secs(10);
pub(super) const REQUEST: Duration = Duration::from_secs(60);
/// How long a command waits while somebody else has the root open, and how long a page does.
pub(super) const OPENING: Duration = Duration::from_secs(2);
pub(super) const PAGE_OPENING: Duration = Duration::from_secs(10);
pub(super) const SHUTDOWN: Duration = Duration::from_millis(500);

pub(super) const WORKER_THREADS: usize = 2;
