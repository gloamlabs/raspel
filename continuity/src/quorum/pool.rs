//! A bounded worker per pinned position. Workers see only opaque records.
//! A slow RPC can outlive its round. CAS still applies, and a late reply
//! has no route into the next round's fresh response channel.
use super::*;
use std::{sync::mpsc, thread, time::Instant};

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
pub(super) struct Pool {
    workers: Vec<mpsc::SyncSender<Job>>,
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
        let mut workers = Vec::with_capacity(keys.len());
        for (i, (mut node, key)) in nodes.into_iter().zip(keys).enumerate() {
            let db = key.db();
            let handle = key.handle();
            let (send, recv) = mpsc::sync_channel::<Job>(1);
            thread::Builder::new()
                .name(format!("raspel-witness-{i}"))
                .spawn(move || {
                    while let Ok(job) = recv.recv() {
                        if Instant::now() >= job.deadline {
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
                        let _ = job.tx.send((i, result));
                    }
                })
                .map_err(|_| Error::Unavailable)?;
            workers.push(send);
        }
        Ok(Self { workers, timeout })
    }

    pub(super) fn run(&self, jobs: Vec<(usize, Op)>) -> Result<Vec<(usize, Reply)>> {
        let deadline = Instant::now()
            .checked_add(self.timeout)
            .ok_or(Error::Invalid)?;
        let (tx, rx) = mpsc::channel();
        for (i, op) in jobs {
            let _ = self.workers[i].try_send(Job {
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
