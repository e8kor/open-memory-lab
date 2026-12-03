//! The recall meter's queue and writer (ADR-0071 d2, d8).
//!
//! A recall hands its count to a bounded queue and never waits: one task
//! takes what the queue holds, adds the counts of each account's day, and
//! writes each sum in a transaction of its own under the tenant's row
//! security. So no recall sits behind its account's counter row, and
//! recalls that arrive together are one write. A full queue or a store
//! error loses the counts it names, told to the caller's [`Lost`], which
//! the lead logs as `usage_recall_counts_lost` and counts on its metrics
//! listener; the month's `recalls` then reads low and nothing recomputes
//! it. A graceful stop writes what the queue still holds first
//! ([`PgRecallMeter::flush_at_stop`]) and tells of what it had to leave.
//!
//! Every count handed to the meter is one of three things: written, told
//! as lost, or still `unaccounted`. A stop that cannot wait for the writer
//! tells what is still unaccounted, so the lost counts it and the writer
//! have told sum to at least what was accepted and never written, none
//! twice: a writer still mid-write at the stop can commit rows the stop
//! has already told as lost.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::{mpsc, oneshot};
use uuid::Uuid;

use oml_app::domain::EventTime;
use oml_app::domain::usage::day_of;
use oml_app::ports::{JournalStore as _, RecallMeter};

use crate::PgStore;

/// The queue's bound: past it a count is dropped, never waited for.
pub const QUEUE: usize = 10_000;

/// What the writer tells of the counts a pass lost: how many, and why.
pub type Lost = Arc<dyn Fn(u64, &str) + Send + Sync>;

enum Msg {
    Count {
        tenant_id: Uuid,
        user_root: Uuid,
        day: String,
    },
    Flush(oneshot::Sender<()>),
}

/// The recall meter over PostgreSQL: the queue the app counts into.
pub struct PgRecallMeter {
    queue: mpsc::Sender<Msg>,
    dropped: Arc<AtomicU64>,
    /// Counts handed to the meter that have been neither written nor told
    /// of as lost: queued, dropped by a full queue and not yet told, in the
    /// pass in flight, or refused and not yet told. What a stop that cannot
    /// wait leaves unwritten.
    unaccounted: Arc<AtomicU64>,
    /// Counts the store refused in the pass in flight, by the reason, taken
    /// off `unaccounted` and not yet told: the writer tells one line a reason
    /// when the pass ends, and a stop that cannot wait tells them first.
    refused: Refused,
    lost: Lost,
}

/// The counts a pass's refused sums lost, by the store's reason.
type Refused = Arc<Mutex<BTreeMap<String, u64>>>;

/// How often a writer that has stopped tells the counts handed to it since.
const DEAD_WRITER_TELLS_EVERY: Duration = Duration::from_secs(30);

impl std::fmt::Debug for PgRecallMeter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PgRecallMeter").finish_non_exhaustive()
    }
}

impl PgRecallMeter {
    /// The meter over `store` and the task that writes its queue, telling
    /// `lost` of the counts a pass could not write.
    pub fn spawn(store: PgStore, lost: Lost) -> (Arc<Self>, tokio::task::JoinHandle<()>) {
        let (queue, rx) = mpsc::channel(QUEUE);
        let dropped = Arc::new(AtomicU64::new(0));
        let unaccounted = Arc::new(AtomicU64::new(0));
        let refused = Refused::default();
        let meter = Arc::new(Self {
            queue,
            dropped: Arc::clone(&dropped),
            unaccounted: Arc::clone(&unaccounted),
            refused: Arc::clone(&refused),
            lost: Arc::clone(&lost),
        });
        let writer = tokio::spawn(write(
            store,
            rx,
            Arc::clone(&dropped),
            Arc::clone(&unaccounted),
            refused,
            Arc::clone(&lost),
        ));
        // Returned in the writer's place: it ends when the writer does, and
        // tells while the writer is dead, which the lead would otherwise
        // learn at the stop alone (#342).
        (
            meter,
            tokio::spawn(supervise(
                writer,
                dropped,
                unaccounted,
                lost,
                DEAD_WRITER_TELLS_EVERY,
            )),
        )
    }

    /// The lead's graceful stop: writes the counts the queue holds, then
    /// answers. Unlike [`RecallMeter::flush`], which a read calls and which
    /// never waits for queue room, this waits up to `within` for the
    /// writer. When the writer does not answer in time the counts accepted
    /// and neither written nor yet told of as lost, the ones a full queue
    /// dropped and the ones the store refused in the pass in flight
    /// included once the writer has told of them, are told to the meter's
    /// [`Lost`] and returned: they end with the process. The writer tells
    /// of a refused sum as it fails, so those are not counted again here.
    ///
    /// # Errors
    /// The number of counts this stop told as lost. It is not the run's
    /// total: counts the writer told earlier, as dropped by a full queue or
    /// refused by the store, were told then and are not in it.
    pub async fn flush_at_stop(&self, within: Duration) -> Result<(), u64> {
        let (done, wait) = oneshot::channel();
        let written = tokio::time::timeout(within, async {
            self.queue.send(Msg::Flush(done)).await.is_ok() && wait.await.is_ok()
        })
        .await;
        // Counts the store refused in a pass this stop interrupts, taken off
        // `unaccounted` and not yet told: told here, so none ends untold.
        tell_refused(&self.refused, &self.lost);
        // Claims what the writer has not told of; a late writer then finds
        // nothing of these to tell a second time. After an answered flush
        // this is what a drop that landed after the pass's `dropped` swap
        // left, neither written nor told: the stop tells it too, so it never
        // returns `Ok` over counts that were lost.
        self.dropped.swap(0, Ordering::Relaxed);
        let unwritten = self.unaccounted.swap(0, Ordering::Relaxed);
        if unwritten > 0 {
            (self.lost)(
                unwritten,
                if written == Ok(true) {
                    "the queue dropped them after the writer's last pass"
                } else {
                    "the lead stopped before the writer had written them"
                },
            );
        }
        if unwritten == 0 && written == Ok(true) {
            Ok(())
        } else {
            Err(unwritten)
        }
    }
}

impl RecallMeter for PgRecallMeter {
    fn count(&self, tenant_id: Uuid, user_root: Uuid, at: &EventTime) {
        let msg = Msg::Count {
            tenant_id,
            user_root,
            day: day_of(at).to_owned(),
        };
        // Unaccounted before it is queued, so the writer never takes a count
        // the stop does not know of; a dropped one stays so until the writer
        // tells of it.
        self.unaccounted.fetch_add(1, Ordering::Relaxed);
        if self.queue.try_send(msg).is_err() {
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn flush(&self) -> std::pin::Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(async move {
            // Never waits for queue room: a full queue means the writer is
            // behind, and the caller is a read.
            let (done, wait) = oneshot::channel();
            if self.queue.try_send(Msg::Flush(done)).is_ok() {
                let _ = wait.await;
            }
        })
    }
}

/// Takes up to `n` counts off the unaccounted total and returns how many it
/// took: fewer than `n` when a stop has already claimed them and told of
/// them, so a count is told of once.
fn account(unaccounted: &AtomicU64, n: u64) -> u64 {
    let before = unaccounted
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |u| {
            Some(u.saturating_sub(n))
        })
        .unwrap_or_default();
    before.min(n)
}

/// Writes the queue until every sender is gone: each pass takes what is
/// queued now, sums it by account and day, writes each sum, and then
/// answers the flushes it took.
async fn write(
    store: PgStore,
    mut queue: mpsc::Receiver<Msg>,
    dropped: Arc<AtomicU64>,
    unaccounted: Arc<AtomicU64>,
    refused: Refused,
    tell: Lost,
) {
    while let Some(first) = queue.recv().await {
        let mut counts: BTreeMap<(Uuid, Uuid, String), u64> = BTreeMap::new();
        let mut flushes = Vec::new();
        let mut next = Some(first);
        while let Some(msg) = next {
            match msg {
                Msg::Count {
                    tenant_id,
                    user_root,
                    day,
                } => *counts.entry((tenant_id, user_root, day)).or_default() += 1,
                Msg::Flush(done) => flushes.push(done),
            }
            next = queue.try_recv().ok();
        }
        let full = dropped.swap(0, Ordering::Relaxed);
        if full > 0 {
            let taken = account(&unaccounted, full);
            if taken > 0 {
                tell(taken, "the queue was full");
            }
        }
        for ((tenant_id, user_root, day), count) in counts {
            // Written, or told of as lost as it fails: no longer the stop's
            // to name.
            match store.meter_recalls(tenant_id, user_root, &day, count).await {
                Ok(()) => {
                    account(&unaccounted, count);
                }
                Err(e) => {
                    let taken = account(&unaccounted, count);
                    if taken > 0 {
                        *refused
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .entry(e.to_string())
                            .or_default() += taken;
                    }
                }
            }
        }
        // One line a reason for the pass, not one per account's day: a store
        // that fails fast would otherwise log a line per active account per
        // pass (#342).
        tell_refused(&refused, &tell);
        for done in flushes {
            let _ = done.send(());
        }
    }
}

/// Tells each reason's total of the counts the store refused, once, and
/// forgets them.
fn tell_refused(refused: &Refused, tell: &Lost) {
    let taken = std::mem::take(
        &mut *refused
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
    );
    for (reason, count) in taken {
        tell(count, &reason);
    }
}

/// Watches the writer. It ends when the writer does, the queue's senders
/// gone. When the writer stops any other way (a panic), its queue is closed
/// and every later count is dropped, so this tells the counts handed over
/// and not written at once and again every `every` while the lead runs, not
/// only at the stop.
async fn supervise(
    writer: tokio::task::JoinHandle<()>,
    dropped: Arc<AtomicU64>,
    unaccounted: Arc<AtomicU64>,
    tell: Lost,
    every: Duration,
) {
    let Err(why) = writer.await else { return };
    loop {
        dropped.swap(0, Ordering::Relaxed);
        let lost = unaccounted.swap(0, Ordering::Relaxed);
        if lost > 0 {
            tell(lost, &format!("the recall meter's writer stopped ({why})"));
        }
        tokio::time::sleep(every).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type Told = Arc<Mutex<Vec<(u64, String)>>>;

    fn teller() -> (Lost, Told) {
        let told: Told = Arc::default();
        let heard = Arc::clone(&told);
        (
            Arc::new(move |n, why| heard.lock().expect("lock").push((n, why.to_owned()))),
            told,
        )
    }

    #[tokio::test]
    async fn a_writer_that_panics_is_told_as_lost_while_the_lead_runs_not_only_at_the_stop() {
        let (tell, told) = teller();
        let unaccounted = Arc::new(AtomicU64::new(3));
        let writer = tokio::spawn(async { panic!("the writer died") });
        let watch = tokio::spawn(supervise(
            writer,
            Arc::new(AtomicU64::new(0)),
            Arc::clone(&unaccounted),
            tell,
            Duration::from_millis(20),
        ));
        tokio::time::sleep(Duration::from_millis(60)).await;
        assert_eq!(
            told.lock().expect("lock").len(),
            1,
            "told at once, and once"
        );
        // Counts handed to the dead queue after it: told on the next round.
        unaccounted.fetch_add(2, Ordering::Relaxed);
        tokio::time::sleep(Duration::from_millis(60)).await;
        let heard = told.lock().expect("lock").clone();
        assert_eq!(
            heard.iter().map(|(n, _)| n).sum::<u64>(),
            5,
            "every count is told, none twice: {heard:?}"
        );
        assert!(
            heard.iter().all(|(_, why)| why.contains("writer stopped")),
            "{heard:?}"
        );
        watch.abort();
    }

    #[tokio::test]
    async fn a_writer_that_ends_because_every_sender_is_gone_is_told_of_nothing() {
        let (tell, told) = teller();
        let writer = tokio::spawn(async {});
        supervise(
            writer,
            Arc::default(),
            Arc::new(AtomicU64::new(4)),
            tell,
            Duration::from_millis(5),
        )
        .await;
        assert!(told.lock().expect("lock").is_empty());
    }

    /// A meter with no store: a task answers flushes and writes nothing, as a
    /// writer does that has taken every count it was handed.
    fn meter_with_a_flush_answerer() -> (PgRecallMeter, Told) {
        let (tell, told) = teller();
        let (queue, mut rx) = mpsc::channel(8);
        tokio::spawn(async move {
            while let Some(msg) = rx.recv().await {
                if let Msg::Flush(done) = msg {
                    let _ = done.send(());
                }
            }
        });
        let meter = PgRecallMeter {
            queue,
            dropped: Arc::default(),
            unaccounted: Arc::default(),
            refused: Refused::default(),
            lost: tell,
        };
        (meter, told)
    }

    #[tokio::test]
    async fn a_stop_whose_flush_answers_tells_a_count_dropped_after_the_writers_last_pass() {
        let (meter, told) = meter_with_a_flush_answerer();
        // A drop that landed after the pass's `dropped.swap(0)`: accepted,
        // neither written nor told, and the flush then answers.
        meter.unaccounted.fetch_add(1, Ordering::Relaxed);
        meter.dropped.fetch_add(1, Ordering::Relaxed);
        assert_eq!(meter.flush_at_stop(Duration::from_secs(1)).await, Err(1));
        assert_eq!(
            told.lock().expect("lock").clone(),
            vec![(
                1,
                "the queue dropped them after the writer's last pass".to_owned()
            )]
        );
    }

    #[tokio::test]
    async fn a_stop_whose_flush_answers_with_nothing_outstanding_is_ok_and_tells_nothing() {
        let (meter, told) = meter_with_a_flush_answerer();
        assert_eq!(meter.flush_at_stop(Duration::from_secs(1)).await, Ok(()));
        assert!(told.lock().expect("lock").is_empty());
    }

    #[tokio::test]
    async fn refused_sums_are_told_as_one_line_a_reason_and_a_stop_tells_them_first() {
        let (tell, told) = teller();
        let refused = Refused::default();
        for (reason, n) in [("store down", 3_u64), ("store down", 4), ("row refused", 1)] {
            *refused
                .lock()
                .expect("lock")
                .entry(reason.to_owned())
                .or_default() += n;
        }
        tell_refused(&refused, &tell);
        assert_eq!(
            told.lock().expect("lock").clone(),
            vec![(1, "row refused".to_owned()), (7, "store down".to_owned())]
        );
        tell_refused(&refused, &tell);
        assert_eq!(told.lock().expect("lock").len(), 2, "told once");
    }
}
