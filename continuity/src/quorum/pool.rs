//! A bounded worker per pinned position. Workers see only opaque records.
//! A slow RPC can outlive its round. CAS still applies, and a late reply
//! has no route into the next round's fresh response channel.
use super::*;
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    thread,
    time::Instant,
};

pub(super) enum Op {
    Read,
    Write(Option<Head>, Record),
}
pub(super) enum Reply {
    Loaded(Option<Record>),
    Stored(Record),
}

struct Job {
    deadline: Instant,
    op: Op,
    tx: mpsc::Sender<(usize, Result<Reply>)>,
}

struct Worker {
    jobs: mpsc::SyncSender<Job>,
    busy: Arc<AtomicBool>,
}

impl Worker {
    // Reserve the position until the RPC actually finishes, even when its
    // caller has timed out. Never enqueue behind a stalled transport.
    fn try_submit(&self, job: Job) -> bool {
        if self.busy.swap(true, Ordering::AcqRel) {
            return false;
        }
        if self.jobs.try_send(job).is_err() {
            self.busy.store(false, Ordering::Release);
            return false;
        }
        true
    }
}

pub(super) struct Pool {
    workers: Vec<Worker>,
    timeout: Duration,
}

impl Pool {
    pub(super) fn new(
        keys: &[Credentials],
        nodes: Vec<Box<dyn Witness + Send>>,
        timeout: Duration,
    ) -> Result<Self> {
        if timeout.is_zero() || Instant::now().checked_add(timeout).is_none() {
            return Err(Error::Invalid);
        }
        let workers = nodes
            .into_iter()
            .zip(keys)
            .enumerate()
            .map(|(i, (node, key))| Self::spawn(i, key, node))
            .collect::<Result<Vec<_>>>()?;
        Ok(Self { workers, timeout })
    }

    fn spawn(i: usize, key: &Credentials, mut node: Box<dyn Witness + Send>) -> Result<Worker> {
        let db = key.db();
        let handle = key.handle();
        let (send, recv) = mpsc::sync_channel::<Job>(1);
        let worker = Worker {
            jobs: send,
            busy: Arc::new(AtomicBool::new(false)),
        };
        let busy = Arc::clone(&worker.busy);
        thread::Builder::new()
            .name(format!("raspel-witness-{i}"))
            .spawn(move || {
                while let Ok(job) = recv.recv() {
                    if Instant::now() >= job.deadline {
                        busy.store(false, Ordering::Release);
                        continue;
                    }
                    let result = match job.op {
                        Op::Read => match node.load(db, handle) {
                            Ok(r) => Ok(Reply::Loaded(Some(r))),
                            Err(Error::Missing) => Ok(Reply::Loaded(None)),
                            Err(e) => Err(e),
                        },
                        Op::Write(old, next) => node
                            .commit(db, handle, old, &next)
                            .map(|()| Reply::Stored(next)),
                    };
                    // Release before replying so the next phase can
                    // dispatch immediately once it receives this vote.
                    busy.store(false, Ordering::Release);
                    let _ = job.tx.send((i, result));
                }
            })
            .map_err(|_| Error::Unavailable)?;
        Ok(worker)
    }

    pub(super) fn reconnect(
        &mut self,
        i: usize,
        key: &Credentials,
        node: Box<dyn Witness + Send>,
    ) -> Result<()> {
        // An expired round can still have an RPC in flight. Do not start
        // another transport for that member until the old call returns.
        let worker = &mut self.workers[i];
        if worker.busy.load(Ordering::Acquire) {
            return Err(Error::Unavailable);
        }
        *worker = Self::spawn(i, key, node)?;
        Ok(())
    }

    pub(super) fn run(&self, jobs: Vec<(usize, Op)>) -> Result<Vec<(usize, Reply)>> {
        let deadline = Instant::now()
            .checked_add(self.timeout)
            .ok_or(Error::Invalid)?;
        let (tx, rx) = mpsc::channel();
        for (i, op) in jobs {
            self.workers[i].try_submit(Job {
                deadline,
                op,
                tx: tx.clone(),
            });
        }
        drop(tx);
        let mut replies = Vec::new();
        while let Ok((i, result)) =
            rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
        {
            if Instant::now() > deadline {
                break;
            }
            if let Ok(reply) = result {
                replies.push((i, reply));
            }
        }
        Ok(replies)
    }
}

// Private to one admission. Each position has at most one outstanding RPC.
// Advancing a phase never extends the expiry of an already dispatched RPC.
pub(super) struct Attempt {
    tx: mpsc::Sender<(usize, Result<Reply>)>,
    rx: mpsc::Receiver<(usize, Result<Reply>)>,
    pending: [Option<Instant>; MAX_MEMBERS],
    deadline: Instant,
    timeout: Duration,
}

impl Pool {
    pub(super) fn attempt(&self) -> Result<Attempt> {
        let (tx, rx) = mpsc::channel();
        Ok(Attempt {
            tx,
            rx,
            pending: [None; MAX_MEMBERS],
            deadline: Instant::now()
                .checked_add(self.timeout)
                .ok_or(Error::Invalid)?,
            timeout: self.timeout,
        })
    }
}

impl Attempt {
    pub(super) fn advance(&mut self) -> Result<()> {
        self.deadline = Instant::now()
            .checked_add(self.timeout)
            .ok_or(Error::Invalid)?;
        Ok(())
    }

    pub(super) fn send(&mut self, pool: &Pool, i: usize, op: Op) -> Result<()> {
        if self.pending[i].is_some() {
            return Err(Error::Integrity);
        }
        if pool.workers[i].try_submit(Job {
            deadline: self.deadline,
            op,
            tx: self.tx.clone(),
        }) {
            self.pending[i] = Some(self.deadline);
        }
        Ok(())
    }

    pub(super) fn next(&mut self) -> Result<(usize, Reply)> {
        while let Some(end) = self.pending.iter().flatten().max().copied() {
            let (i, reply) = self
                .rx
                .recv_timeout(end.saturating_duration_since(Instant::now()))
                .map_err(|_| Error::NoQuorum)?;
            let deadline = self.pending[i].take().ok_or(Error::Integrity)?;
            if Instant::now() <= deadline {
                if let Ok(reply) = reply {
                    return Ok((i, reply));
                }
            }
        }
        Err(Error::NoQuorum)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Handle, WitnessId};

    struct Gate {
        entered: mpsc::Sender<()>,
        release: mpsc::Receiver<()>,
    }
    impl Witness for Gate {
        fn load(&mut self, _: WitnessId, _: Handle) -> Result<Record> {
            self.entered.send(()).unwrap();
            self.release.recv_timeout(Duration::from_secs(5)).unwrap();
            Err(Error::Missing)
        }
        fn commit(&mut self, _: WitnessId, _: Handle, _: Option<Head>, _: &Record) -> Result<()> {
            unreachable!()
        }
    }

    #[test]
    fn stalled_worker_skips_new_jobs_until_its_late_reply() {
        let timeout = Duration::from_secs(5);
        let keys = [Credentials::generate([1; 32]).unwrap()];
        let (entered, wait) = mpsc::channel();
        let (go, release) = mpsc::channel();
        let pool = Pool::new(&keys, vec![Box::new(Gate { entered, release })], timeout).unwrap();
        let request = |tx| Job {
            deadline: Instant::now() + timeout,
            op: Op::Read,
            tx,
        };
        let (old, late) = mpsc::channel();
        assert!(pool.workers[0].try_submit(request(old)));
        wait.recv_timeout(timeout).unwrap();
        // Simulate a caller that stopped waiting for this reply.
        let (new, rx) = mpsc::channel();
        assert!(!pool.workers[0].try_submit(request(new)));
        assert!(matches!(
            rx.try_recv(),
            Err(mpsc::TryRecvError::Disconnected)
        ));
        go.send(()).unwrap();
        assert!(matches!(
            late.recv_timeout(timeout),
            Ok((0, Ok(Reply::Loaded(None))))
        ));
        let (new, rx) = mpsc::channel();
        assert!(pool.workers[0].try_submit(request(new)));
        wait.recv_timeout(timeout).unwrap();
        assert!(matches!(rx.try_recv(), Err(mpsc::TryRecvError::Empty)));
        go.send(()).unwrap();
        assert!(matches!(
            rx.recv_timeout(timeout),
            Ok((0, Ok(Reply::Loaded(None))))
        ));
    }
}
