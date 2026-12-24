//! Explicit home replacement. Resolver cleanup precedes staged note admission.
use crate::{Config, Filter, Live, ReadMode, Result, Socket, author, follows};
use applecider::{
    relay::{
        PoolConfig, PooledRelay, ReadRelayError, ReadRelayFactory, Relay, RelayFactory,
        RelayIdentity, RelayPool,
    },
    sdk::WebSocketClient,
    streams::Driver,
    transport::ConnectionState,
};
use futures::{
    StreamExt,
    future::BoxFuture,
    stream::{BoxStream, FuturesUnordered},
};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicU8, Ordering},
    },
    time::Duration,
};
use tokio::{sync::oneshot, task::JoinHandle, time::Instant};

const PENDING: u8 = 0;
const ADMITTED: u8 = 1;
const WITHDRAWN: u8 = 2;
type States = BoxStream<'static, ConnectionState>;
type StateSlots = Arc<Mutex<Vec<States>>>;
pub(crate) struct Factory {
    inner: author::FeedFactory,
    states: StateSlots,
}
impl RelayFactory for Factory {
    type Socket = Socket;
    type Error = ReadRelayError;
    fn create(
        &self,
        identity: &RelayIdentity,
        config: &PoolConfig,
    ) -> std::result::Result<(Relay<Socket>, Driver), Self::Error> {
        let (relay, driver) = self.inner.create(identity, config)?;
        self.states
            .lock()
            .expect("home observer poisoned")
            .push(relay.socket().inner().state());
        Ok((relay, driver))
    }
}
pub(crate) fn factory(mode: ReadMode, urls: &[String], home: bool) -> Result<Factory> {
    let inner = if mode == ReadMode::Public {
        ReadRelayFactory::public(urls)?
    } else {
        ReadRelayFactory::loopback()
    };
    Ok(Factory {
        inner: author::FeedFactory::new(inner, home),
        states: Arc::default(),
    })
}
pub(crate) fn settings(mode: ReadMode, _home: bool) -> PoolConfig {
    // Keep the mode's idle, connection, frame, message and close limits intact.
    mode.pool_config()
}
async fn drain(mut states: States) {
    let mut next = states.next().await;
    loop {
        match next {
            None
            | Some(
                ConnectionState::Dormant
                | ConnectionState::Stopped
                | ConnectionState::ShuttingDown
                | ConnectionState::BackingOff { .. },
            ) => return,
            Some(ConnectionState::KeepingAlive { .. }) => {
                // Give queued local cleanup an opportunity to run after demand
                // drops. This is not a send completion or peer acknowledgment.
                next = tokio::select! {
                    state = states.next() => state,
                    _ = tokio::time::sleep(Duration::from_millis(100)) => return,
                };
            }
            _ => next = states.next().await,
        }
    }
}
pub(crate) struct Transport {
    pub pool: RelayPool<Factory>,
    pub relays: Vec<PooledRelay<Socket>>,
    network: Option<JoinHandle<Result<()>>>,
    pub(crate) start: Option<oneshot::Sender<()>>,
    states: StateSlots,
    mode: ReadMode,
    pub(crate) released: bool,
}
impl Transport {
    pub(crate) fn new(mode: ReadMode, urls: &[String], home: bool) -> Result<Self> {
        let factory = factory(mode, urls, home)?;
        let states = factory.states.clone();
        let (pool, network) = RelayPool::new(factory, settings(mode, home))?;
        let relays = urls
            .iter()
            .map(|url| pool.relay(url))
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let (start, ready) = oneshot::channel();
        let network = tokio::spawn(async move {
            crate::drive_network_after_start(network, ready)
                .await
                .map_err(Into::into)
        });
        Ok(Self {
            pool,
            relays,
            network: Some(network),
            start: Some(start),
            states,
            mode,
            released: false,
        })
    }
    fn release(&mut self, token: &AtomicU8, deadline: Instant) -> Result<()> {
        if Instant::now() >= deadline
            || token
                .compare_exchange(PENDING, ADMITTED, Ordering::SeqCst, Ordering::SeqCst)
                .is_err()
        {
            return Err("Refresh expired or withdrawn before transport release".into());
        }
        self.start
            .take()
            .ok_or("replacement already released")?
            .send(())
            .map_err(|_| "replacement driver refused start")?;
        self.released = true;
        Ok(())
    }
    pub(crate) async fn finish(mut self) -> Result<()> {
        let deadline = Instant::now()
            + self
                .mode
                .pool_config()
                .connection_config()
                .websocket
                .close_timeout
            + Duration::from_millis(600);
        if self.released {
            let states = std::mem::take(&mut *self.states.lock().expect("home observer poisoned"));
            let mut observers = states
                .into_iter()
                .map(drain)
                .collect::<FuturesUnordered<_>>();
            // At most 600 ms total for all eight peers, then explicit shutdown.
            // Initial/coalesced Dormant and terminal sessions need no healthy
            // retirement claim. Connecting cannot wait indefinitely.
            let _ = tokio::time::timeout(Duration::from_millis(600), async {
                while observers.next().await.is_some() {}
            })
            .await;
        }
        self.pool.shutdown();
        self.start.take();
        let mut network = self.network.take().expect("transport driver");
        if !self.released {
            network.await??;
            return Ok(());
        }
        match tokio::time::timeout_at(deadline, &mut network).await {
            Ok(joined) => {
                joined??;
                Ok(())
            }
            Err(_) => {
                network.abort();
                let joined = network.await;
                match joined {
                    Ok(result) => result,
                    Err(error) if error.is_cancelled() => Err("home transport cleanup exceeded its whole-operation bound; driver joined after cancellation".into()),
                    Err(error) => Err(error.into()),
                }
            }
        }
    }
}
impl Drop for Transport {
    fn drop(&mut self) {
        self.pool.shutdown();
        self.start.take();
    }
}
#[derive(Clone)]
pub(crate) struct Current {
    pub authors: Vec<String>,
    pub event_id: String,
    pub created_at: u64,
    pub source_indices: Vec<usize>,
}
impl Current {
    pub(crate) fn from_selection(selection: &follows::Selection) -> Self {
        Self {
            authors: selection.authors.clone(),
            event_id: selection.event_id.clone(),
            created_at: selection.created_at,
            source_indices: selection.source_indices.clone(),
        }
    }
    fn accepts(&self, next: &follows::Selection) -> bool {
        next.event_id == self.event_id
            || next.created_at > self.created_at
            || (next.created_at == self.created_at && next.event_id < self.event_id)
    }
    fn equivalent(&self, next: &follows::Selection) -> bool {
        self.authors.len() == next.authors.len()
            && self.authors.iter().all(|key| next.authors.contains(key))
    }
}
#[derive(Debug)]
pub(crate) struct Refused(String);
impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Refused {}
fn refused(text: impl Into<String>) -> Box<dyn std::error::Error + Send + Sync> {
    Box::new(Refused(text.into()))
}
pub(crate) struct Prepared {
    pub selected: follows::Selection,
    pub transport: Option<Transport>,
    pub leases: Vec<(usize, Live)>,
    pub page: Option<applecider::store::Timeline>,
    token: Arc<AtomicU8>,
}
impl Prepared {
    pub(crate) fn commit(&mut self) -> Result<()> {
        if self.transport.is_some() && self.page.is_none() {
            return Err(refused("Refresh has no eligible local snapshot"));
        }
        if let Some(transport) = &self.transport
            && !self.selected.authors.is_empty()
            && (self.leases.len() != transport.relays.len()
                || self
                    .leases
                    .iter()
                    .any(|(index, _)| *index >= transport.relays.len())
                || self
                    .leases
                    .iter()
                    .map(|(index, _)| *index)
                    .collect::<std::collections::HashSet<_>>()
                    .len()
                    != self.leases.len())
        {
            return Err(refused(
                "Refresh requires exactly one lease per configured source",
            ));
        }
        if let Some(transport) = self.transport.as_mut().filter(|_| !self.leases.is_empty()) {
            transport.release(&self.token, self.selected.deadline)?;
        } else if Instant::now() >= self.selected.deadline
            || self
                .token
                .compare_exchange(PENDING, ADMITTED, Ordering::SeqCst, Ordering::SeqCst)
                .is_err()
        {
            return Err("Refresh expired or withdrawn before commit".into());
        }
        Ok(())
    }
    pub(crate) async fn abort(mut self) -> Result<()> {
        self.leases.clear();
        if let Some(transport) = self.transport.take() {
            transport.finish().await?;
        }
        Ok(())
    }
}
struct Sink;
impl crate::output::Output for Sink {
    fn emit(&mut self, _: serde_json::Value) -> Result<()> {
        Ok(())
    }
}
#[derive(Debug)]
pub(crate) struct Request {
    pub generation: u64,
    pub deadline: Instant,
    pub token: Arc<AtomicU8>,
}
impl Request {
    pub(crate) fn new(generation: u64, deadline: Instant) -> Self {
        Self {
            generation,
            deadline,
            token: Arc::default(),
        }
    }
    pub(crate) fn withdraw(&self) {
        self.token
            .compare_exchange(PENDING, WITHDRAWN, Ordering::SeqCst, Ordering::SeqCst)
            .ok();
    }
}
pub(crate) type Work = BoxFuture<'static, Result<Prepared>>;
pub(crate) fn prepare(
    config: &Config,
    current: &Current,
    request: &Request,
    client: WebSocketClient,
    mut cancelled: oneshot::Receiver<()>,
) -> Work {
    let config = Config {
        purpose: crate::Purpose::Home,
        home_authors: None,
        home_deadline: None,
        mode: config.mode,
        tui: false,
        draft: None,
        manual_history: false,
        cache: None,
        checkpoint_in: None,
        checkpoint_out: None,
        gaps_in: None,
        gaps_out: None,
        author: config.author.clone(),
        relays: config.relays.clone(),
        timeout: config.timeout,
        history: None,
        secondary: None,
        reconnect_attempts: 0,
    };
    let current = Current {
        authors: current.authors.clone(),
        event_id: current.event_id.clone(),
        created_at: current.created_at,
        source_indices: current.source_indices.clone(),
    };
    let deadline = request.deadline;
    let token = request.token.clone();
    Box::pin(async move {
        let stopped = async {
            let _ = (&mut cancelled).await;
            Ok(())
        };
        let mut selected =
            match follows::resolve_before(&config, &mut Sink, stopped, deadline).await {
                Ok(selected) => selected,
                Err(error) if error.is::<follows::IncompleteList>() => {
                    return Err(refused(error.to_string()));
                }
                Err(error) => return Err(error),
            };
        // resolve_before returns only after its independent pool has joined.
        if token.load(Ordering::SeqCst) != PENDING || Instant::now() >= deadline {
            return Err(refused(
                "Refresh expired or withdrawn after list resolution",
            ));
        }
        if !current.accepts(&selected) {
            return Err(refused("Refresh refused an older list"));
        }
        if current.equivalent(&selected) {
            selected.authors = current.authors;
            return Ok(Prepared {
                selected,
                transport: None,
                page: None,
                leases: vec![],
                token,
            });
        }
        let transport = Transport::new(config.mode, &config.relays, true)?;
        let mut stage = Prepared {
            selected,
            transport: Some(transport),
            page: None,
            leases: vec![],
            token,
        };
        if stage.selected.authors.is_empty() {
            if let Err(error) = first_page(&mut stage, &client, &mut cancelled).await {
                let cleanup = stage.abort().await;
                return match cleanup {
                    Ok(()) => Err(error),
                    Err(cleanup) => Err(format!("{error}; staged cleanup: {cleanup}").into()),
                };
            }
            return Ok(stage);
        }
        let filter = Filter {
            authors: Some(stage.selected.authors.clone()),
            kinds: Some(vec![1]),
            limit: Some(50),
            ..Default::default()
        };
        let mut pending = FuturesUnordered::new();
        for (index, relay) in stage
            .transport
            .as_ref()
            .unwrap()
            .relays
            .iter()
            .cloned()
            .enumerate()
        {
            let client = client.clone();
            let filter = filter.clone();
            pending.push(async move { (index, client.follow(&relay, filter).await) });
        }
        let admission: Result<()> = async {
            loop {
                if Instant::now() >= deadline || stage.token.load(Ordering::SeqCst) != PENDING { return Err(refused("Refresh expired or withdrawn during admission")); }
                tokio::select! { biased;
                    _ = &mut cancelled => return Err(refused("Refresh withdrawn during admission")),
                    _ = tokio::time::sleep_until(deadline) => return Err(refused("Refresh expired during admission")),
                    lease = pending.next() => match lease { Some((index, lease)) => stage.leases.push((index, lease.map_err(|e| refused(format!("Refresh admission refused: {e}")))?)), None => break }
                }
            }
            Ok(())
        }.await;
        drop(pending);
        if let Err(error) = admission {
            let cleanup = stage.abort().await;
            return match cleanup {
                Ok(()) => Err(error),
                Err(cleanup) => Err(format!("{error}; staged cleanup: {cleanup}").into()),
            };
        }
        if let Err(error) = first_page(&mut stage, &client, &mut cancelled).await {
            let cleanup = stage.abort().await;
            return match cleanup {
                Ok(()) => Err(error),
                Err(cleanup) => Err(format!("{error}; staged cleanup: {cleanup}").into()),
            };
        }
        Ok(stage)
    })
}

async fn first_page(
    stage: &mut Prepared,
    client: &WebSocketClient,
    cancelled: &mut oneshot::Receiver<()>,
) -> Result<()> {
    let filter = Filter {
        authors: Some(stage.selected.authors.clone()),
        kinds: Some(vec![1]),
        limit: None,
        ..Default::default()
    };
    let mut pages = client.observe(
        filter,
        applecider::streams::Capacity::new(crate::STORE_EVENTS)?,
    );
    let deadline = stage.selected.deadline;
    if Instant::now() >= deadline || stage.token.load(Ordering::SeqCst) != PENDING {
        return Err(refused("Refresh expired before local projection"));
    }
    let page = tokio::select! { biased;
        _ = cancelled => return Err(refused("Refresh withdrawn before local projection")),
        _ = tokio::time::sleep_until(deadline) => return Err(refused("Refresh expired before local projection")),
        page = pages.next() => page.ok_or("home local observation ended during staging")??,
    };
    if Instant::now() >= deadline || stage.token.load(Ordering::SeqCst) != PENDING {
        return Err(refused("Refresh expired after local projection"));
    }
    stage.page = Some(page);
    Ok(())
}

pub(crate) fn commit(
    out: &impl crate::output::Output,
    request: &Request,
    prepared: &mut Prepared,
) -> Result<()> {
    if !out.refresh_accepts(request.generation) {
        request.withdraw();
        return Err(refused("Refresh withdrawn before commit"));
    }
    prepared.commit()
}

pub(crate) async fn finish_pending(work: Option<Work>) -> Result<()> {
    match work {
        None => Ok(()),
        Some(work) => match work.await {
            Ok(prepared) => prepared.abort().await,
            Err(error) if error.is::<Refused>() => Ok(()),
            Err(error) => Err(error),
        },
    }
}
pub(crate) fn with_cleanup(body: Result<()>, cleanup: Result<()>) -> Result<()> {
    match (body, cleanup) {
        (Ok(()), result) | (result, Ok(())) => result,
        (Err(body), Err(cleanup)) => Err(format!("{body}; home refresh cleanup: {cleanup}").into()),
    }
}

pub(crate) enum Update {
    Failed(u64, String),
    Committed(
        u64,
        follows::Selection,
        bool,
        bool,
        Option<applecider::store::Timeline>,
    ),
    Ready,
}
pub(crate) type Watch = BoxFuture<
    'static,
    (
        String,
        Live,
        std::result::Result<(), applecider::sdk::ReadError>,
    ),
>;
pub(crate) fn watch(url: String, mut lease: Live) -> Watch {
    Box::pin(async move {
        let changed = lease.changed().await;
        (url, lease, changed)
    })
}

pub(crate) fn bind_sources<T>(
    urls: &[String],
    leases: Vec<(usize, T)>,
) -> Result<Vec<(String, T)>> {
    if leases.len() != urls.len()
        || leases.iter().any(|(index, _)| *index >= urls.len())
        || leases
            .iter()
            .map(|(index, _)| *index)
            .collect::<std::collections::HashSet<_>>()
            .len()
            != leases.len()
    {
        return Err(refused(
            "Refresh source attribution is incomplete or duplicated",
        ));
    }
    Ok(leases
        .into_iter()
        .map(|(index, lease)| (urls[index].clone(), lease))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn empty_page() -> applecider::store::Timeline {
        applecider::store::EventStore::new().timeline(
            &Filter::default(),
            applecider::streams::Capacity::new(crate::STORE_EVENTS).unwrap(),
        )
    }
    fn selected(
        authors: Vec<String>,
        time: u64,
        id: &str,
        deadline: Instant,
    ) -> follows::Selection {
        follows::Selection {
            authors,
            event_id: id.into(),
            created_at: time,
            source_indices: vec![1, 3],
            deadline,
        }
    }
    #[test]
    fn refresh_winner_rank_and_membership_preserve_order_and_sources() {
        let current = Current {
            authors: vec!["b".into(), "a".into()],
            event_id: "bb".into(),
            created_at: 10,
            source_indices: vec![0],
        };
        let equal = selected(vec!["a".into(), "b".into()], 11, "cc", Instant::now());
        assert!(current.accepts(&equal));
        assert!(current.equivalent(&equal));
        assert!(!current.accepts(&selected(vec![], 9, "aa", Instant::now())));
        assert!(current.accepts(&selected(vec![], 10, "aa", Instant::now())));
        assert!(!current.accepts(&selected(vec![], 10, "cc", Instant::now())));
        let next = Current::from_selection(&equal);
        assert_eq!(next.source_indices, [1, 3]);
        assert_eq!(next.created_at, 11);
    }
    #[tokio::test(start_paused = true)]
    async fn refresh_admission_cutoff_and_withdrawal_never_rearm() {
        for (advance, withdrawn, accepted) in [
            (0, false, true),
            (999, false, true),
            (1000, false, false),
            (1001, false, false),
            (0, true, false),
        ] {
            let deadline = Instant::now() + Duration::from_millis(1000);
            let request = Request::new(7, deadline);
            let mut prepared = Prepared {
                selected: selected(vec![], 1, "aa", deadline),
                transport: None,
                page: None,
                leases: vec![],
                token: request.token.clone(),
            };
            if withdrawn {
                request.withdraw();
            }
            tokio::time::advance(Duration::from_millis(advance)).await;
            assert_eq!(prepared.commit().is_ok(), accepted, "{advance} {withdrawn}");
            request.withdraw();
            assert!(
                prepared.commit().is_err(),
                "accepted or withdrawn state rearmed"
            );
        }
    }
    #[tokio::test]
    async fn refresh_empty_and_incomplete_stages_never_start_a_socket() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let urls = vec![format!("ws://{}", listener.local_addr().unwrap())];
        for empty in [true, false] {
            let request = Request::new(1, Instant::now() + Duration::from_secs(1));
            let transport = Transport::new(ReadMode::Loopback, &urls, true).unwrap();
            let authors = if empty { vec![] } else { vec!["a".into()] };
            let mut stage = Prepared {
                selected: selected(authors, 1, "aa", request.deadline),
                transport: Some(transport),
                page: Some(empty_page()),
                leases: vec![],
                token: request.token.clone(),
            };
            assert_eq!(stage.commit().is_ok(), empty);
            assert!(stage.transport.as_ref().unwrap().start.is_some());
            assert!(!stage.transport.as_ref().unwrap().released);
            stage.abort().await.unwrap();
        }
        assert!(
            tokio::time::timeout(Duration::from_millis(10), listener.accept())
                .await
                .is_err()
        );
    }
    #[tokio::test(start_paused = true)]
    async fn refresh_local_retirement_handles_coalesced_idle_and_connecting() {
        for states in [
            vec![ConnectionState::Dormant],
            vec![
                ConnectionState::Open,
                ConnectionState::KeepingAlive {
                    until: Instant::now() + Duration::from_secs(60),
                },
                ConnectionState::Dormant,
            ],
            vec![
                ConnectionState::Connecting { attempt: 1 },
                ConnectionState::Stopped,
            ],
        ] {
            drain(Box::pin(futures::stream::iter(states))).await;
        }
        let (tx, rx) = tokio::sync::mpsc::channel(1);
        tx.send(ConnectionState::KeepingAlive {
            until: Instant::now() + Duration::from_secs(60),
        })
        .await
        .unwrap();
        let started = Instant::now();
        drain(Box::pin(futures::stream::unfold(rx, |mut rx| async move {
            rx.recv().await.map(|item| (item, rx))
        })))
        .await;
        assert_eq!(Instant::now() - started, Duration::from_millis(100));
        drop(tx);
    }
    #[test]
    fn refresh_pool_keeps_original_mode_limits_and_session_policy() {
        for mode in [ReadMode::Loopback, ReadMode::Public] {
            assert_eq!(
                format!("{:?}", settings(mode, true).connection_config()),
                format!("{:?}", mode.pool_config().connection_config())
            );
            assert_eq!(
                format!("{:?}", settings(mode, false).connection_config()),
                format!("{:?}", mode.pool_config().connection_config())
            );
        }
    }
    #[test]
    fn refresh_reverse_grants_keep_exact_source_outcomes() {
        let urls = vec!["first".to_owned(), "second".to_owned()];
        let grants = vec![(1, ("eose", 2)), (0, ("closed", 7))];
        assert_eq!(
            bind_sources(&urls, grants).unwrap(),
            [
                ("second".into(), ("eose", 2)),
                ("first".into(), ("closed", 7))
            ]
        );
        assert!(bind_sources(&urls, vec![(0, 1), (0, 2)]).is_err());
        assert!(bind_sources(&urls, vec![(1, 1)]).is_err());
    }
    #[tokio::test(start_paused = true)]
    async fn refresh_late_or_withdrawn_queued_grants_make_zero_contact() {
        use futures::Future;
        for withdrawn in [false, true] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let urls = vec![format!("ws://{}", listener.local_addr().unwrap())];
            let transport = Transport::new(ReadMode::Loopback, &urls, true).unwrap();
            let (client, owner) = WebSocketClient::open(
                applecider::store::EventStore::new(),
                applecider::streams::Capacity::new(26).unwrap(),
                crate::now,
            );
            let request = Request::new(1, Instant::now() + Duration::from_secs(1));
            let filter = Filter {
                authors: Some(vec![
                    "79be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798".into(),
                ]),
                kinds: Some(vec![1]),
                limit: Some(50),
                ..Default::default()
            };
            let (lease, owner) = {
                let admission = client.follow(&transport.relays[0], filter);
                tokio::pin!(admission);
                let pending = futures::future::poll_fn(|cx| {
                    std::task::Poll::Ready(admission.as_mut().poll(cx).is_pending())
                })
                .await;
                assert!(pending, "held owner unexpectedly granted a lease");
                if withdrawn {
                    request.withdraw();
                } else {
                    tokio::time::advance(Duration::from_secs(1)).await;
                }
                let owner = tokio::spawn(owner);
                (admission.await.unwrap(), owner)
            };
            let mut prepared = Prepared {
                selected: selected(vec!["author".into()], 1, "aa", request.deadline),
                transport: Some(transport),
                page: Some(empty_page()),
                leases: vec![(0, lease)],
                token: request.token.clone(),
            };
            let accepted = prepared.commit().is_ok();
            prepared.abort().await.unwrap();
            client.shutdown();
            owner.await.unwrap();
            assert!(
                !accepted,
                "late or withdrawn local grant released transport"
            );
            assert!(
                tokio::time::timeout(Duration::from_millis(1), listener.accept())
                    .await
                    .is_err()
            );
        }
    }
    #[tokio::test]
    async fn refresh_healthy_close_and_closed_source_keep_original_thread_session() {
        use futures::SinkExt;
        use serde_json::{Value, json};
        use tokio_tungstenite::{accept_async, tungstenite::Message};
        let mut listeners = Vec::new();
        for _ in 0..2 {
            listeners.push(tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap());
        }
        let urls = listeners
            .iter()
            .map(|listener| format!("ws://{}", listener.local_addr().unwrap()))
            .collect::<Vec<_>>();
        let transport = Transport::new(ReadMode::Loopback, &urls, true).unwrap();
        let (client, owner) = WebSocketClient::open(
            applecider::store::EventStore::new(),
            applecider::streams::Capacity::new(26).unwrap(),
            crate::now,
        );
        let owner = tokio::spawn(owner);
        let key = "79be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798";
        let filter = Filter {
            authors: Some(vec![key.into()]),
            kinds: Some(vec![1]),
            limit: Some(50),
            ..Default::default()
        };
        let request = Request::new(1, Instant::now() + Duration::from_secs(5));
        let mut leases = Vec::new();
        for index in [1, 0] {
            leases.push((
                index,
                client
                    .follow(&transport.relays[index], filter.clone())
                    .await
                    .unwrap(),
            ));
        }
        let mut prepared = Prepared {
            selected: selected(vec![key.into()], 1, "aa", request.deadline),
            transport: Some(transport),
            page: Some(empty_page()),
            leases,
            token: request.token.clone(),
        };
        let mut peers = Vec::new();
        for (index, listener) in listeners.into_iter().enumerate() {
            let key = key.to_owned();
            peers.push(tokio::spawn(async move {
                let (tcp, _) = listener.accept().await.unwrap();
                let mut ws = accept_async(tcp).await.unwrap();
                let mut requests = Vec::<Value>::new();
                let mut closes = Vec::<String>::new();
                while let Some(message) = ws.next().await {
                    match message.unwrap() {
                        Message::Text(text) => {
                            let row: Value = serde_json::from_str(&text).unwrap();
                            if row[0] == "REQ" {
                                requests.push(row.clone());
                                if index == 0 && requests.len() == 1 {
                                    ws.send(Message::Text(
                                        json!(["CLOSED", row[1], "test source closed"])
                                            .to_string()
                                            .into(),
                                    ))
                                    .await
                                    .unwrap();
                                } else {
                                    ws.send(Message::Text(
                                        json!(["EOSE", row[1]]).to_string().into(),
                                    ))
                                    .await
                                    .unwrap();
                                }
                            } else if row[0] == "CLOSE" {
                                closes.push(row[1].as_str().unwrap().to_owned());
                            } else {
                                panic!("unexpected request: {row}");
                            }
                        }
                        Message::Close(_) => {
                            let _ = ws.flush().await;
                            break;
                        }
                        _ => {}
                    }
                }
                assert_eq!(
                    requests[0][2],
                    json!({"authors":[key],"kinds":[1],"limit":50})
                );
                assert_eq!(closes.len(), 1);
                if index == 0 {
                    assert_eq!(requests.len(), 2);
                    assert_eq!(
                        requests[1][2],
                        json!({"#e":["aa".repeat(32)],"kinds":[1],"limit":50})
                    );
                    assert_eq!(closes[0], requests[1][1]);
                } else {
                    assert_eq!(requests.len(), 1);
                    assert_eq!(closes[0], requests[0][1]);
                }
                // No second TCP session may have been created by the thread.
                assert!(
                    tokio::time::timeout(Duration::from_millis(10), listener.accept())
                        .await
                        .is_err()
                );
            }));
        }
        prepared.commit().unwrap();
        for (index, lease) in &mut prepared.leases {
            while lease.report().end.is_none() {
                if tokio::time::timeout(Duration::from_secs(2), lease.changed())
                    .await
                    .unwrap()
                    .is_err()
                {
                    break;
                }
            }
            if *index == 0 {
                assert!(matches!(
                    lease.report().end,
                    Some(applecider::client::FetchEnd::Closed { .. })
                ));
            } else {
                assert!(matches!(
                    lease.report().end,
                    Some(applecider::client::FetchEnd::Eose)
                ));
            }
        }
        // A CLOSED subscription on an otherwise open primary must retain the
        // original 60-second idle session. This exceeds the rejected 100ms policy.
        tokio::time::sleep(Duration::from_millis(220)).await;
        let thread_filter = Filter {
            tags: [("#e".into(), vec!["aa".repeat(32)])].into(),
            kinds: Some(vec![1]),
            limit: Some(50),
            ..Default::default()
        };
        let result = client
            .refresh(
                &prepared.transport.as_ref().unwrap().relays[0],
                thread_filter,
                Duration::from_secs(1),
            )
            .await;
        let thread_eose = result
            .is_ok_and(|report| matches!(report.end, Some(applecider::client::FetchEnd::Eose)));
        prepared.leases.clear();
        prepared.transport.take().unwrap().finish().await.unwrap();
        client.shutdown();
        owner.await.unwrap();
        for peer in peers {
            tokio::time::timeout(Duration::from_secs(2), peer)
                .await
                .unwrap()
                .unwrap();
        }
        assert!(
            thread_eose,
            "CLOSED source lost its still-open original thread session"
        );
    }
    #[tokio::test]
    async fn refresh_finish_distinguishes_withdrawal_from_real_cleanup_errors() {
        assert!(finish_pending(None).await.is_ok());
        assert!(
            finish_pending(Some(Box::pin(async {
                Err(refused("ordinary withdrawal"))
            })))
            .await
            .is_ok()
        );
        let error = finish_pending(Some(Box::pin(async {
            Err("known resolver cleanup failure".into())
        })))
        .await
        .unwrap_err();
        assert_eq!(error.to_string(), "known resolver cleanup failure");
        let request = Request::new(1, Instant::now() + Duration::from_secs(1));
        let prepared = Prepared {
            selected: selected(vec![], 1, "aa", request.deadline),
            transport: None,
            leases: vec![],
            page: None,
            token: request.token,
        };
        finish_pending(Some(Box::pin(async { Ok(prepared) })))
            .await
            .unwrap();
    }
    #[test]
    fn refresh_body_and_cleanup_failures_survive_alone_and_together() {
        for (body, cleanup) in [(false, false), (true, false), (false, true), (true, true)] {
            let body_result = if body {
                Err("known body failure".into())
            } else {
                Ok(())
            };
            let cleanup_result = if cleanup {
                Err("known driver cleanup failure".into())
            } else {
                Ok(())
            };
            let result = with_cleanup(body_result, cleanup_result);
            assert_eq!(result.is_err(), body || cleanup);
            if let Err(error) = result {
                let text = error.to_string();
                assert_eq!(text.contains("known body failure"), body);
                assert_eq!(text.contains("known driver cleanup failure"), cleanup);
            }
        }
    }
    #[test]
    fn refresh_final_actor_guard_precedes_admission_and_cannot_rearm() {
        struct CurrentGeneration;
        impl crate::output::Output for CurrentGeneration {
            fn emit(&mut self, _: serde_json::Value) -> Result<()> {
                Ok(())
            }
            fn refresh_accepts(&self, generation: u64) -> bool {
                generation == 2
            }
        }
        for generation in [1, 2] {
            let request = Request::new(generation, Instant::now() + Duration::from_secs(1));
            let mut prepared = Prepared {
                selected: selected(vec![], 1, "aa", request.deadline),
                transport: None,
                leases: vec![],
                page: None,
                token: request.token.clone(),
            };
            assert_eq!(
                commit(&CurrentGeneration, &request, &mut prepared).is_ok(),
                generation == 2
            );
            assert_eq!(
                request.token.load(Ordering::SeqCst),
                if generation == 2 { ADMITTED } else { WITHDRAWN }
            );
            assert!(commit(&CurrentGeneration, &request, &mut prepared).is_err());
        }
    }
}
