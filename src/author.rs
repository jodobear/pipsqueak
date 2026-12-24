//! Explicit live-home author detours. One staged source, shared active store.
use crate::{Filter, Live, ReadMode, Result, STORE_EVENTS, Socket};
use applecider::{
    event::VerifiedEvent,
    relay::{
        PoolConfig, ReadRelayError, ReadRelayFactory, Relay, RelayFactory, RelayIdentity, RelayPool,
    },
    sdk::WebSocketClient,
    store::Timeline,
    streams::{Capacity, Driver},
    transport::{ConnectionConfig, ConnectionState, WebSocketConfig},
};
use futures::{StreamExt, stream::BoxStream};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use tokio::{
    sync::{mpsc::Sender, oneshot},
    task::JoinHandle,
    time::Instant,
};

const IDLE_RETIRE: std::time::Duration = std::time::Duration::from_millis(100);
const RETIRE_LIMIT: std::time::Duration = std::time::Duration::from_millis(500);
type States = BoxStream<'static, ConnectionState>;
struct ObservedFactory {
    inner: ReadRelayFactory,
    states: Arc<Mutex<Option<States>>>,
}
impl RelayFactory for ObservedFactory {
    type Socket = Socket;
    type Error = ReadRelayError;
    fn create(
        &self,
        identity: &RelayIdentity,
        config: &PoolConfig,
    ) -> std::result::Result<(Relay<Socket>, Driver), Self::Error> {
        let (relay, driver) = self.inner.create(identity, config)?;
        // This watches latest state only. It owns no socket demand, frame
        // subscription or send path. The original read-only codec is unchanged.
        let states = relay.socket().inner().state();
        let mut slot = self.states.lock().expect("author state observer poisoned");
        if slot.is_some() {
            return Err(ReadRelayError::Denied);
        }
        *slot = Some(states);
        Ok((relay, driver))
    }
}
async fn retire(states: &mut States) -> Result<()> {
    tokio::time::timeout(RETIRE_LIMIT, async {
        while let Some(state) = states.next().await {
            match state {
                ConnectionState::Dormant
                | ConnectionState::BackingOff { .. }
                | ConnectionState::ShuttingDown
                | ConnectionState::Stopped => return Ok(()),
                ConnectionState::Open
                | ConnectionState::KeepingAlive { .. }
                | ConnectionState::Connecting { .. } => {}
            }
        }
        Err("author state observer ended before retirement".into())
    })
    .await
    .map_err(|_| "author demand retirement timed out after 500 ms")?
}

pub(crate) enum Update {
    Page(u64, String, Timeline),
    Status(u64, String),
    Ended(u64, String),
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
                return Some(Update::Ended(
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
    let states = Arc::new(Mutex::new(None));
    let factory = ObservedFactory {
        inner: factory,
        states: states.clone(),
    };
    let config = mode.pool_config().with_connection_config(ConnectionConfig {
        idle_timeout: IDLE_RETIRE,
        websocket: WebSocketConfig {
            max_message_size: 65_536,
            max_frame_size: 65_536,
            close_timeout: std::time::Duration::from_millis(250),
            ..Default::default()
        },
        ..Default::default()
    });
    let (pool, network) = RelayPool::new(factory, config)?;
    let relay = pool.relay(&url)?;
    let mut states = states
        .lock()
        .expect("author state observer poisoned")
        .take()
        .ok_or("missing author state observer")?;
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
                    let text = format!("Author source {label} {detail}");
                    let update = if changed.is_err() {
                        Update::Ended(generation, text)
                    } else {
                        Update::Status(generation, text)
                    };
                    if !send(&tx, update, &mut stopped).await || changed.is_err() {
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
    // KeepingAlive is not an acknowledgment. Let this dedicated socket retire
    // naturally after its final demand drops, then stop and join the whole pool.
    let retired = retire(&mut states).await;
    pool.shutdown();
    let drained = network.await;
    let outcome = match (outcome, retired) {
        (Err(body), Err(retirement)) => Err(format!("{body}; {retirement}").into()),
        (Ok(()), Err(retirement)) => Err(retirement),
        (result, Ok(())) => result,
    };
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

#[cfg(test)]
pub(crate) async fn retirement_trial(mut states: States) -> Result<()> {
    retire(&mut states).await
}
#[cfg(test)]
pub(crate) async fn blocked_send_trial() {
    let (tx, _rx) = tokio::sync::mpsc::channel(1);
    tx.send(Update::Status(1, "queued".into())).await.unwrap();
    let (stop, mut stopped) = oneshot::channel();
    let mut pending = Box::pin(send(&tx, Update::Status(1, "blocked".into()), &mut stopped));
    assert!(futures::poll!(&mut pending).is_pending());
    stop.send(()).unwrap();
    assert!(
        !pending.await,
        "blocked author output prevented cancellation"
    );
}
