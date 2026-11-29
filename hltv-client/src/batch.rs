//! Drain a queue of pages through a [`GuardedClient`] with up to
//! `concurrency` connections. A stop, a spent budget or a store failure ends
//! the whole batch; any other failure is counted and the next page goes on
//! (the failed one is not retried).

use crate::{
    guard::{GuardError, GuardedClient, Page},
    stop::StopRecord,
};
use async_trait::async_trait;
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};
use tokio::task::JoinSet;

/// Receives what the batch fetched.
#[async_trait]
pub trait PageSink<J: Send + Sync>: Send + Sync {
    async fn page(&self, job: &J, page: Page);
    async fn failed(&self, _job: &J, _error: &GuardError) {}
}

#[derive(Debug, Default)]
pub struct BatchReport {
    pub jobs: usize,
    /// Pages handed to the sink (any status that did not stop collection).
    pub fetched: usize,
    /// Pages that failed without ending the batch (transport, path, redirect).
    pub failed: usize,
    /// Jobs left undone because the batch ended: the ones never started and
    /// the ones that met the stop, the spent budget or the store failure.
    pub not_attempted: usize,
    /// HTTP requests charged for the fetched pages.
    pub requests: u32,
    pub stopped: Option<StopRecord>,
    pub budget_exhausted: bool,
    /// The store could not be read or written; the batch ended.
    pub store_error: Option<String>,
}

struct Shared<J> {
    queue: VecDeque<(String, J)>,
    report: BatchReport,
    ended: bool,
}

pub async fn run_batch<J: Send + Sync + 'static>(
    client: Arc<GuardedClient>,
    jobs: Vec<(String, J)>,
    sink: Arc<dyn PageSink<J>>,
) -> BatchReport {
    let workers = client.config().concurrency.min(jobs.len()).max(1);
    let shared = Arc::new(Mutex::new(Shared {
        report: BatchReport {
            jobs: jobs.len(),
            ..Default::default()
        },
        queue: jobs.into(),
        ended: false,
    }));
    let mut set = JoinSet::new();
    for _ in 0..workers {
        let (client, sink, shared) = (client.clone(), sink.clone(), shared.clone());
        set.spawn(async move {
            loop {
                let Some((url, job)) = ({
                    let mut s = shared.lock().unwrap();
                    if s.ended { None } else { s.queue.pop_front() }
                }) else {
                    break;
                };
                match client.fetch(&url).await {
                    Ok(page) => {
                        {
                            let mut s = shared.lock().unwrap();
                            s.report.fetched += 1;
                            s.report.requests += page.requests;
                        }
                        sink.page(&job, page).await;
                    }
                    Err(e) => {
                        sink.failed(&job, &e).await;
                        let mut s = shared.lock().unwrap();
                        let ends_batch = match e {
                            GuardError::Stopped(stop) => {
                                s.report.stopped.get_or_insert(stop);
                                true
                            }
                            GuardError::BudgetExhausted { .. } => {
                                s.report.budget_exhausted = true;
                                true
                            }
                            GuardError::Store(err) => {
                                s.report.store_error.get_or_insert(err.0);
                                true
                            }
                            GuardError::Disallowed(_)
                            | GuardError::BadRedirect(_)
                            | GuardError::Transport(_) => {
                                s.report.failed += 1;
                                false
                            }
                        };
                        if ends_batch {
                            s.ended = true;
                            s.report.not_attempted += 1;
                            break;
                        }
                    }
                }
            }
        });
    }
    while set.join_next().await.is_some() {}
    let mut s = shared.lock().unwrap();
    s.report.not_attempted += s.queue.len();
    std::mem::take(&mut s.report)
}
