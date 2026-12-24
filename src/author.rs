//! Explicit live-home author detours. One staged source, shared active store.
use crate::{Filter, Live, ReadMode, Result, STORE_EVENTS};
use applecider::{
    event::VerifiedEvent,
    relay::{ReadRelayFactory, RelayPool},
    sdk::WebSocketClient,
    store::Timeline,
    streams::Capacity,
};
use futures::StreamExt;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use tokio::{
    sync::{mpsc::Sender, oneshot},
    task::JoinHandle,
    time::Instant,
};

pub(crate) enum Update {
    Page(u64, String, Timeline),
    Status(u64, String),
}
struct Request {
    generation: u64,
    note: VerifiedEvent,
    deadline: Instant,
}
#[derive(Default)]
pub(crate) struct Session {
    generation: u64,
    job_generation: u64,
    key: Option<String>,
    pending: Option<Request>,
    job: Option<JoinHandle<Result<Option<String>>>>,
    stop: Option<oneshot::Sender<()>>,
    admitted: Arc<AtomicBool>,
}
impl Session {
    pub(crate) fn command(
        &mut self,
        generation: u64,
        note: Option<VerifiedEvent>,
        deadline: Instant,
    ) {
        self.generation = generation;
        self.admitted.store(false, Ordering::SeqCst);
        self.admitted = Arc::default();
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        self.key = note.as_ref().map(|n| n.as_event().pubkey.clone());
        self.pending = note.map(|note| Request {
            generation,
            note,
            deadline,
        });
    }
    pub(crate) fn accepts(&self, generation: u64, note: &VerifiedEvent) -> bool {
        self.generation == generation
            && self.admitted.load(Ordering::SeqCst)
            && self.key.as_deref() == Some(note.as_event().pubkey.as_str())
    }
    pub(crate) fn active(&self) -> bool {
        self.job.is_some() || self.pending.is_some()
    }
    pub(crate) async fn drive(
        &mut self,
        mode: ReadMode,
        url: &str,
        client: WebSocketClient,
        tx: Sender<Update>,
    ) -> Option<Update> {
        // A replacement cannot create a pool until the previous driver joined.
        if let Some(job) = &mut self.job {
            let result = job.await;
            self.job.take();
            self.stop.take();
            self.admitted.store(false, Ordering::SeqCst);
            let error = match result {
                Ok(Ok(status)) => status,
                Ok(Err(e)) => Some(e.to_string()),
                Err(e) => Some(e.to_string()),
            };
            if let Some(error) = error {
                return Some(Update::Status(
                    self.job_generation,
                    format!("Author source failed: {error}"),
                ));
            }
        } else if let Some(request) = self.pending.take() {
            self.job_generation = request.generation;
            let (stop, stopped) = oneshot::channel();
            self.stop = Some(stop);
            let admitted = self.admitted.clone();
            self.job = Some(tokio::spawn(run(
                mode,
                url.to_owned(),
                client,
                request,
                stopped,
                admitted,
                tx,
            )));
        }
        None
    }
    pub(crate) async fn finish(&mut self) -> Result<()> {
        self.pending.take();
        self.admitted.store(false, Ordering::SeqCst);
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(job) = self.job.take() {
            let _ = job.await??;
        }
        Ok(())
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
    }
}
struct Admission(Arc<AtomicBool>);
impl Drop for Admission {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}
async fn run(
    mode: ReadMode,
    url: String,
    client: WebSocketClient,
    request: Request,
    mut stopped: oneshot::Receiver<()>,
    admitted: Arc<AtomicBool>,
    tx: Sender<Update>,
) -> Result<Option<String>> {
    let _admission = Admission(admitted.clone());
    let Request {
        generation,
        note,
        deadline,
    } = request;
    let key = note.as_event().pubkey.clone();
    if Instant::now() >= deadline {
        return Ok(Some("Author attempt expired before admission".into()));
    }
    let factory = match mode {
        ReadMode::Public => ReadRelayFactory::public(std::slice::from_ref(&url))?,
        ReadMode::Loopback => ReadRelayFactory::loopback(),
    };
    let (pool, network) = RelayPool::new(factory, mode.pool_config())?;
    let relay = pool.relay(&url)?;
    let filter = Filter {
        authors: Some(vec![key.clone()]),
        kinds: Some(vec![1]),
        limit: Some(50),
        ..Default::default()
    };
    let lease = tokio::select! { biased;
        _ = &mut stopped => return Ok(None),
        _ = tokio::time::sleep_until(deadline) => return Ok(Some("Author attempt expired before contact".into())),
        lease = client.follow(&relay, filter.clone()) => lease,
    };
    let mut lease: Live = match lease {
        Ok(lease) => lease,
        Err(error) => {
            return Ok(Some(format!(
                "Author attempt refused before contact: {error}"
            )));
        }
    };
    if !matches!(stopped.try_recv(), Err(oneshot::error::TryRecvError::Empty)) {
        drop(lease);
        return Ok(None);
    }
    if Instant::now() >= deadline {
        drop(lease);
        return Ok(Some("Author attempt expired before contact".into()));
    }
    // No await separates the last cancellation/deadline check from release.
    admitted.store(true, Ordering::SeqCst);
    let network = tokio::spawn(network);
    let mut local = filter;
    local.limit = None;
    let mut pages = client.observe(local, Capacity::new(STORE_EVENTS)?);
    let outcome: Result<()> = async {
        if !send(
            &tx,
            Update::Status(
                generation,
                "Author active on first configured source · waiting for EOSE".into(),
            ),
            &mut stopped,
        )
        .await
        {
            return Ok(());
        }
        loop {
            enum Event {
                Changed(std::result::Result<(), applecider::sdk::ReadError>),
                Page(Option<std::result::Result<Timeline, applecider::sdk::ReadError>>),
            }
            let event = tokio::select! { biased;
                _ = &mut stopped => break,
                event = async { tokio::select! {
                    changed = lease.changed() => Event::Changed(changed),
                    page = pages.next() => Event::Page(page),
                }} => event,
            };
            match event {
                Event::Changed(changed) => {
                    let report = lease.report();
                    let record = crate::report("author-live", &url, &report);
                    let label = record["end"].as_str().unwrap_or("pending");
                    let detail = record["detail"].as_str().unwrap_or("");
                    if !send(
                        &tx,
                        Update::Status(generation, format!("Author source {label} {detail}")),
                        &mut stopped,
                    )
                    .await
                        || changed.is_err()
                    {
                        break;
                    }
                }
                Event::Page(page) => {
                    let page = page.ok_or("author observation ended")??;
                    if !send(
                        &tx,
                        Update::Page(generation, key.clone(), page),
                        &mut stopped,
                    )
                    .await
                    {
                        break;
                    }
                }
            }
        }
        Ok(())
    }
    .await;
    admitted.store(false, Ordering::SeqCst);
    drop(pages);
    drop(lease);
    pool.shutdown();
    let drained = network.await;
    match (outcome, drained) {
        (Err(body), Err(cleanup)) => Err(format!("{body}; author cleanup: {cleanup}").into()),
        (Err(body), Ok(Err(cleanup))) => Err(format!("{body}; author cleanup: {cleanup}").into()),
        (Err(body), _) => Ok(Some(format!("Author observation failed: {body}"))),
        (Ok(()), Err(cleanup)) => Err(cleanup.into()),
        (Ok(()), Ok(result)) => result.map(|()| None).map_err(Into::into),
    }
}

async fn send(tx: &Sender<Update>, update: Update, stopped: &mut oneshot::Receiver<()>) -> bool {
    tokio::select! { biased;
        _ = stopped => false,
        result = tx.send(update) => result.is_ok(),
    }
}

#[cfg(test)]
pub(crate) fn old_admission_cannot_authorize_reopened_generation(note: VerifiedEvent) {
    let mut session = Session::default();
    session.command(1, Some(note.clone()), Instant::now());
    let retired = session.admitted.clone();
    session.command(2, None, Instant::now());
    session.command(3, Some(note.clone()), Instant::now());
    retired.store(true, Ordering::SeqCst);
    assert!(
        !session.accepts(3, &note),
        "old local grant revived after A→B→A"
    );
}
#[cfg(test)]
pub(crate) async fn admission_trial(
    client: WebSocketClient,
    url: String,
    note: VerifiedEvent,
    deadline: Instant,
    stopped: oneshot::Receiver<()>,
) -> Result<Option<String>> {
    let (tx, _rx) = tokio::sync::mpsc::channel(1);
    run(
        ReadMode::Loopback,
        url,
        client,
        Request {
            generation: 1,
            note,
            deadline,
        },
        stopped,
        Arc::default(),
        tx,
    )
    .await
}
