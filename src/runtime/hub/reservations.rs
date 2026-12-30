//! Hand a committed reservation to a cancellable caller. An abandoned
//! acknowledgement must release the reservation even on the writer thread.
use super::{Core, Error, Hub, Job, Result, closed, mpsc, oneshot};

type Release = Box<dyn FnOnce(&mut Core) -> Result<()> + Send>;

pub(in crate::runtime) struct Reservation {
    cleanup: Option<(mpsc::OwnedPermit<Job>, Release)>,
    reason: Option<&'static str>,
}
impl Reservation {
    pub(in crate::runtime) fn submitted(&mut self) {
        // A cancelled or uncertain write may have reached the service.
        self.reason = None;
    }
    pub(in crate::runtime) fn refused(&mut self, code: &'static str) {
        self.reason = Some(code);
    }
}
impl Drop for Reservation {
    fn drop(&mut self) {
        let (Some(code), Some((slot, release))) = (self.reason, self.cleanup.take()) else {
            return;
        };
        // The writer owns this follow-up until commit. Never wait here: the
        // failed handoff can itself be running inside a batch acknowledgement.
        drop(slot.send(Job {
            queued: crate::observability::timing::Timer::start(),
            apply: Box::new(move |core| {
                let result = core.atomic(release);
                Box::new(move |commit| {
                    if let Err(error) = crate::observability::settle(result, commit, "comb_release")
                    {
                        tracing::warn!(name:"federation.local_comb_release_failed",
                            code=code, error=&error as &(dyn std::error::Error+'static),
                            decision="retain_reservation");
                    }
                })
            }),
        }));
    }
}

fn reservation_job<T: Send + 'static>(
    slot: mpsc::OwnedPermit<Job>,
    acquire: impl FnOnce(&mut Core) -> Result<T> + Send + 'static,
    release: impl FnOnce(&mut Core, T) -> Result<()> + Send + 'static,
) -> (Job, oneshot::Receiver<Result<Reservation>>) {
    Job::mapped(acquire, (), move |value| Reservation {
        cleanup: Some((slot, Box::new(move |core| release(core, value)))),
        reason: Some("unsubmitted"),
    })
}

impl Hub {
    pub(in crate::runtime) async fn reserving<T: Send + 'static>(
        &self,
        acquire: impl FnOnce(&mut Core) -> Result<T> + Send + 'static,
        release: impl FnOnce(&mut Core, T) -> Result<()> + Send + 'static,
    ) -> Result<Reservation> {
        // Each hosted Comb call can hold at most one of the writer's 256
        // slots for cleanup. There are at most 64 calls at a time.
        let slot = self.sender.clone().try_reserve_owned().map_err(|cause| {
            match cause {
                mpsc::error::TrySendError::Full(_) => {
                    Error::daemon_busy("Remote queue is full. Retry with the same request ID.")
                }
                mpsc::error::TrySendError::Closed(_) => closed(),
            }
            .with_try_send_source(cause)
        })?;
        let (job, rx) = reservation_job(slot, acquire, release);
        self.sender
            .send(job)
            .await
            .map_err(|cause| closed().with_send_source(cause))?;
        rx.await.map_err(|cause| closed().with_source(cause))?
    }
}

#[test]
fn cancellation_owns_one_cleanup_on_either_side_of_commit_handoff() {
    use crate::runtime::test_support::CoreBuilder;
    let tmp = crate::runtime::test_directory();
    let mut core = CoreBuilder::new(&tmp.path().join("db")).build();
    let (sender, mut jobs) = mpsc::channel(1);
    let reserve = || {
        reservation_job(
            sender.clone().try_reserve_owned().unwrap(),
            |_| Ok(42),
            |_, key| {
                assert_eq!(key, 42);
                Ok(())
            },
        )
    };
    let (job, ack) = reserve();
    let commit = (job.apply)(&mut core);
    drop(ack);
    commit(Ok(()));
    (jobs.try_recv().unwrap().apply)(&mut core)(Ok(()));
    for (submitted, refused) in [(false, false), (true, false), (true, true)] {
        let (job, mut ack) = reserve();
        (job.apply)(&mut core)(Ok(()));
        let mut guard = ack.try_recv().unwrap().unwrap();
        if submitted {
            guard.submitted();
        }
        if refused {
            guard.refused("forbidden");
        }
        drop(guard);
        if !submitted || refused {
            (jobs.try_recv().unwrap().apply)(&mut core)(Ok(()));
        }
        assert!(jobs.is_empty());
    }
    let (job, ack) = reserve();
    drop(ack);
    (job.apply)(&mut core)(Err(closed()));
    assert!(jobs.is_empty());
    assert_eq!(sender.capacity(), 1);
}
