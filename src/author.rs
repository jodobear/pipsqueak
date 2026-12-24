//! Explicit live-home author detours. One staged source, shared active store.
use crate::{Filter, Live, ReadMode, Result, STORE_EVENTS, Socket};
use applecider::relay::TypedRelaySocket;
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
    atomic::{AtomicU8, Ordering},
};
use tokio::{
    sync::{mpsc::Sender, oneshot},
    task::JoinHandle,
    time::Instant,
};

const IDLE_RETIRE: std::time::Duration = std::time::Duration::from_millis(100);
const RETIRE_LIMIT: std::time::Duration = std::time::Duration::from_millis(500);
type States = BoxStream<'static, ConnectionState>;
const PENDING: u8 = 0;
const ADMITTED: u8 = 1;
const WITHDRAWN: u8 = 2;
pub(crate) struct FeedFactory {
    inner: ReadRelayFactory,
    session_bound: bool,
}
impl FeedFactory {
    pub(crate) fn new(inner: ReadRelayFactory, session_bound: bool) -> Self {
        Self {
            inner,
            session_bound,
        }
    }
}
impl RelayFactory for FeedFactory {
    type Socket = Socket;
    type Error = ReadRelayError;
    fn create(
        &self,
        identity: &RelayIdentity,
        config: &PoolConfig,
    ) -> std::result::Result<(Relay<Socket>, Driver), Self::Error> {
        let (relay, driver) = self.inner.create(identity, config)?;
        if !self.session_bound {
            return Ok((relay, driver));
        }
        // Home has no reconnect permission. Keep all later finite requests on
        // the originally granted session, including a terminal racing with n.
        let socket = relay.socket().operation_socket();
        Ok((Relay::with_config(socket, config.relay_config()), driver))
    }
}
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

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Phase {
    Pending,
    Eose,
    Ended,
}
pub(crate) enum Update {
    Page(u64, String, Timeline),
    Ended(u64, String),
    Report(u64, Phase, usize, String),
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
    admitted: Arc<AtomicU8>,
    cleanup_error: Option<String>,
}
impl Session {
    pub(crate) fn command(
        &mut self,
        generation: u64,
        note: Option<VerifiedEvent>,
        deadline: Instant,
    ) {
        self.generation = generation;
        self.admitted.store(WITHDRAWN, Ordering::SeqCst);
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
            && self.admitted.load(Ordering::SeqCst) == ADMITTED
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
            let status = match result {
                Ok(Ok(status)) => status,
                Ok(Err(error)) => {
                    let error = format!("Author cleanup failed: {error}");
                    self.cleanup_error.get_or_insert(error.clone());
                    Some(error)
                }
                Err(error) => {
                    let error = format!("Author task failed: {error}");
                    self.cleanup_error.get_or_insert(error.clone());
                    Some(error)
                }
            };
            if let Some(status) = status {
                return Some(Update::Ended(self.job_generation, status));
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
        self.admitted.store(WITHDRAWN, Ordering::SeqCst);
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(job) = self.job.take() {
            let error = match job.await {
                Ok(Ok(_)) => None,
                Ok(Err(error)) => Some(error.to_string()),
                Err(error) => Some(error.to_string()),
            };
            if let Some(error) = error {
                if let Some(previous) = self.cleanup_error.take() {
                    return Err(format!("{previous}; author cleanup: {error}").into());
                }
                return Err(error.into());
            }
        }
        if let Some(error) = self.cleanup_error.take() {
            return Err(error.into());
        }
        Ok(())
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        self.admitted.store(WITHDRAWN, Ordering::SeqCst);
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
    }
}
struct Admission(Arc<AtomicU8>);
impl Drop for Admission {
    fn drop(&mut self) {
        self.0.store(WITHDRAWN, Ordering::SeqCst);
    }
}
async fn run(
    mode: ReadMode,
    url: String,
    client: WebSocketClient,
    request: Request,
    mut stopped: oneshot::Receiver<()>,
    admitted: Arc<AtomicU8>,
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
    if !commit(&admitted) {
        drop(lease);
        return Ok(None);
    }
    let network = tokio::spawn(drive_author_network(network, admitted.clone()));
    let mut local = filter;
    local.limit = None;
    let mut pages = client.observe(local, Capacity::new(STORE_EVENTS)?);
    let outcome: Result<()> = async {
        if !send(
            &tx,
            Update::Report(
                generation,
                Phase::Pending,
                0,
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
                    let phase = if changed.is_err()
                        || matches!(
                            report.end,
                            Some(
                                applecider::client::FetchEnd::Closed { .. }
                                    | applecider::client::FetchEnd::Failed(_)
                            )
                        ) {
                        Phase::Ended
                    } else if report.is_complete() {
                        Phase::Eose
                    } else {
                        Phase::Pending
                    };
                    let skipped = report
                        .dropped
                        .saturating_add(report.invalid)
                        .saturating_add(report.unmatched)
                        .saturating_add(report.future_dated)
                        .saturating_add(report.undecodable);
                    let text = match &report.end {
                        Some(applecider::client::FetchEnd::Eose) => "Author source eose".into(),
                        Some(applecider::client::FetchEnd::Closed { message }) => {
                            format!("Author source closed {message}")
                        }
                        Some(applecider::client::FetchEnd::Failed(error)) => {
                            format!("Author source failed {error}")
                        }
                        None => "Author source pending".into(),
                    };
                    let update = Update::Report(generation, phase, skipped, text);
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
    admitted.store(WITHDRAWN, Ordering::SeqCst);
    drop(pages);
    drop(lease);
    // KeepingAlive is not an acknowledgment. Let this dedicated socket retire
    // naturally after its final demand drops, then stop and join the whole pool.
    let retired = retire(&mut states).await;
    pool.shutdown();
    let drained = network.await;
    let cleanup = match (retired, drained) {
        (Ok(()), Ok(Ok(()))) => None,
        (Err(retired), Ok(Ok(()))) => Some(retired.to_string()),
        (Ok(()), Err(error)) => Some(error.to_string()),
        (Ok(()), Ok(Err(error))) => Some(error.to_string()),
        (Err(retired), Err(error)) => Some(format!("{retired}; {error}")),
        (Err(retired), Ok(Err(error))) => Some(format!("{retired}; {error}")),
    };
    match (outcome, cleanup) {
        (Err(body), Some(cleanup)) => Err(format!("{body}; author cleanup: {cleanup}").into()),
        (Ok(()), Some(cleanup)) => Err(cleanup.into()),
        (Err(body), None) => Ok(Some(format!("Author observation failed: {body}"))),
        (Ok(()), None) => Ok(None),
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
    retired.store(ADMITTED, Ordering::SeqCst);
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
    tx.send(Update::Report(1, Phase::Pending, 0, "queued".into()))
        .await
        .unwrap();
    let (stop, mut stopped) = oneshot::channel();
    let mut pending = Box::pin(send(
        &tx,
        Update::Report(1, Phase::Pending, 0, "blocked".into()),
        &mut stopped,
    ));
    assert!(futures::poll!(&mut pending).is_pending());
    stop.send(()).unwrap();
    assert!(
        !pending.await,
        "blocked author output prevented cancellation"
    );
}

fn commit(admission: &AtomicU8) -> bool {
    admission
        .compare_exchange(PENDING, ADMITTED, Ordering::SeqCst, Ordering::SeqCst)
        .is_ok()
}
async fn drive_author_network<E>(
    network: impl std::future::Future<Output = std::result::Result<(), E>>,
    admission: Arc<AtomicU8>,
) -> std::result::Result<(), E> {
    if admission.load(Ordering::SeqCst) != ADMITTED {
        return Ok(());
    }
    network.await
}
#[cfg(test)]
pub(crate) async fn cancellation_competes_with_admission() {
    let admission = Arc::new(AtomicU8::new(PENDING));
    admission.store(WITHDRAWN, Ordering::SeqCst);
    assert!(
        !commit(&admission),
        "withdrawn stage rearmed at final admission"
    );
    let admission = Arc::new(AtomicU8::new(PENDING));
    assert!(commit(&admission));
    admission.store(WITHDRAWN, Ordering::SeqCst);
    let polled = Arc::new(AtomicU8::new(0));
    let witness = polled.clone();
    drive_author_network(
        async move {
            witness.store(1, Ordering::SeqCst);
            Ok::<(), std::io::Error>(())
        },
        admission,
    )
    .await
    .unwrap();
    assert_eq!(
        polled.load(Ordering::SeqCst),
        0,
        "withdrawn driver was polled"
    );
    let admission = Arc::new(AtomicU8::new(PENDING));
    let raced = admission.clone();
    let barrier = Arc::new(std::sync::Barrier::new(2));
    let ready = barrier.clone();
    let grant = std::thread::spawn(move || {
        ready.wait();
        commit(&raced)
    });
    barrier.wait();
    let withdrawn = admission
        .compare_exchange(PENDING, WITHDRAWN, Ordering::SeqCst, Ordering::SeqCst)
        .is_ok();
    assert_ne!(
        grant.join().unwrap(),
        withdrawn,
        "grant and withdrawal must have exactly one winner"
    );
}
#[cfg(test)]
pub(crate) async fn prior_cleanup_error_survives_replacement(note: VerifiedEvent) {
    let mut session = Session::default();
    session.cleanup_error = Some("first author cleanup failed".into());
    session.command(3, Some(note), Instant::now());
    session.command(4, None, Instant::now());
    assert_eq!(
        session.finish().await.unwrap_err().to_string(),
        "first author cleanup failed"
    );
}
