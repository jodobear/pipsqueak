//! Frozen signed fixtures, actual caller handlers, actual SDK and managed transport.
use super::*;
use crate::thread::{Command, Session, Update};
use applecider::{
    Filter,
    event::{Event, VerifiedEvent},
    relay::{Nip01Codec, PoolConfig, Relay, RelayFactory, RelayIdentity, RelayPool},
    sdk::Client,
    streams::{Capacity, Driver},
    transport::{
        BoxTransport, ConnectionConfig, ConnectionError, SocketFrame, TransportConnector,
        managed_socket_with_connector,
    },
};
use futures::{FutureExt, Sink, Stream, StreamExt, future::BoxFuture};
use serde_json::json;
use std::{
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context, Poll},
};
use tokio::sync::mpsc;

const URL: &str = "ws://127.0.0.1:39471/";
pub(super) fn fixtures() -> (Value, Value) {
    (
        serde_json::from_str(include_str!("../dev/fixtures/bundle.json")).unwrap(),
        serde_json::from_str(include_str!("../dev/fixtures/i2-thread.json")).unwrap(),
    )
}
pub(super) fn verified(v: &Value) -> VerifiedEvent {
    VerifiedEvent::try_from(serde_json::from_value::<Event>(v.clone()).unwrap()).unwrap()
}
struct Peer {
    input: mpsc::UnboundedReceiver<SocketFrame>,
    commands: mpsc::UnboundedSender<Value>,
}
impl Stream for Peer {
    type Item = std::result::Result<SocketFrame, ConnectionError>;
    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.input.poll_recv(cx).map(|v| v.map(Ok))
    }
}
impl Sink<SocketFrame> for Peer {
    type Error = ConnectionError;
    fn poll_ready(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
    ) -> Poll<std::result::Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }
    fn start_send(
        self: Pin<&mut Self>,
        frame: SocketFrame,
    ) -> std::result::Result<(), Self::Error> {
        if let SocketFrame::Text(text) = frame {
            self.commands
                .send(serde_json::from_str(&text).unwrap())
                .unwrap();
        }
        Ok(())
    }
    fn poll_flush(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
    ) -> Poll<std::result::Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }
    fn poll_close(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
    ) -> Poll<std::result::Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }
}
struct Connector {
    attempts: Arc<Mutex<Vec<String>>>,
    peer: Mutex<Option<Peer>>,
}
impl TransportConnector for Connector {
    fn connect(
        &self,
        url: Arc<str>,
    ) -> BoxFuture<'static, std::result::Result<BoxTransport, ConnectionError>> {
        self.attempts.lock().unwrap().push(url.to_string());
        assert_eq!(&*url, URL, "hint expanded source authority");
        let peer = self
            .peer
            .lock()
            .unwrap()
            .take()
            .expect("only one connection");
        Box::pin(async move { Ok(Box::pin(peer) as BoxTransport) })
    }
}
struct Factory {
    driver: Mutex<Option<Driver>>,
    socket: crate::Socket,
    lookups: Arc<Mutex<Vec<String>>>,
}
impl RelayFactory for Factory {
    type Socket = crate::Socket;
    type Error = std::convert::Infallible;
    fn create(
        &self,
        identity: &RelayIdentity,
        _: &PoolConfig,
    ) -> std::result::Result<(Relay<Self::Socket>, Driver), Self::Error> {
        self.lookups.lock().unwrap().push(identity.as_str().into());
        assert_eq!(identity.as_str(), URL, "unauthorized relay lookup");
        Ok((
            Relay::new(self.socket.clone()),
            self.driver.lock().unwrap().take().unwrap(),
        ))
    }
}
pub(super) fn command(keys: &mut Keys, projection: &Projection, input: &[u8]) {
    assert!(!keys.consume(input, &mut projection.view.borrow_mut()));
    if input == b"\x1b" {
        keys.escape(&mut projection.view.borrow_mut());
    }
}
fn apply_command(
    session: &mut Session,
    receiver: &mut mpsc::Receiver<Command>,
    client: &Client<crate::Socket>,
    relays: &[applecider::relay::PooledRelay<crate::Socket>],
    tx: &mpsc::UnboundedSender<Update>,
) {
    session.command(
        receiver.try_recv().expect("actual caller command"),
        client.clone(),
        relays.to_vec(),
        Duration::from_secs(60),
        tx.clone(),
    );
}
async fn next_command(session: &mut Session, rx: &mut mpsc::UnboundedReceiver<Value>) -> Value {
    tokio::select! { v = rx.recv() => v.unwrap(), () = session.drive() => panic!("thread ended before command") }
}
async fn update(session: &mut Session, rx: &mut mpsc::UnboundedReceiver<Update>) -> Update {
    tokio::select! { v = rx.recv() => v.unwrap(), () = session.drive() => panic!("thread ended before snapshot") }
}
fn frame_input(tx: &mpsc::UnboundedSender<SocketFrame>, id: &str, event: &Value) {
    tx.send(SocketFrame::Text(json!(["EVENT", id, event]).to_string()))
        .unwrap();
}

#[tokio::test(start_paused = true)]
async fn escape_retires_actually_pending_thread_demand_and_late_valid_input() {
    selected_thread_lifecycle(false).await;
}

#[tokio::test(start_paused = true)]
async fn queued_sdk_closed_diagnostic_is_inert_after_escape() {
    selected_thread_lifecycle(true).await;
}

const CLOSED_MARKER: &str = "I2_QUEUED_SDK_CLOSED_DIAGNOSTIC";

pub(super) fn assert_closed_inert(projection: &mut Projection, callback: &Update, phase: &str) {
    let state = |projection: &Projection| {
        let view = projection.view.borrow();
        (
            frame(&view, 120, 28),
            view.page.as_ref().map(crate::ids),
            view.updates,
            view.selected.clone(),
            view.generation,
            view.thread_generation,
            view.thread.as_ref().map(|thread| {
                (
                    thread.page.as_ref().map(crate::ids),
                    thread.status.clone(),
                    thread.selected.clone(),
                    std::ptr::from_ref(thread.as_ref()) as usize,
                )
            }),
        )
    };
    let before = state(projection);
    // Discard preexisting repaint permit, so stale dispatch must not schedule one.
    let _ = projection.changed.notified().now_or_never();
    projection.thread_update(callback.clone()).unwrap();
    assert!(
        !String::from_utf8(frame(&projection.view.borrow(), 120, 28))
            .unwrap()
            .contains(CLOSED_MARKER),
        "retired CLOSED diagnostic rendered after {phase}"
    );
    assert_eq!(
        state(projection),
        before,
        "retired CLOSED callback changed projection after {phase}"
    );
    assert!(
        projection.changed.notified().now_or_never().is_none(),
        "retired CLOSED callback scheduled output after {phase}"
    );
    eprintln!(
        "CLOSED release after {phase}: marker absent, primary IDs/count and projection unchanged, no repaint"
    );
}

async fn selected_thread_lifecycle(closed: bool) {
    let (bundle, extra) = fixtures();
    let config = Config::parse(
        [
            "--tui",
            "--cache",
            "unused",
            "--author",
            bundle["author"].as_str().unwrap(),
            "--relay",
            URL,
            "--timeout-ms",
            "60000",
        ]
        .map(str::to_owned),
    )
    .unwrap();
    assert_eq!(crate::validate_relay(&config.relays[0]).unwrap(), URL);
    let (frames, input) = mpsc::unbounded_channel();
    let (commands, mut wire) = mpsc::unbounded_channel();
    let attempts = Arc::new(Mutex::new(Vec::new()));
    let lookups = Arc::new(Mutex::new(Vec::new()));
    let (socket, network) = managed_socket_with_connector(
        URL,
        ConnectionConfig::default(),
        Arc::new(Connector {
            attempts: attempts.clone(),
            peer: Mutex::new(Some(Peer { input, commands })),
        }),
    )
    .unwrap();
    let network: Driver = Box::pin(async move {
        network
            .await
            .map_err(applecider::streams::DriverError::from)
    });
    let (pool, pool_driver) = RelayPool::new(
        Factory {
            driver: Mutex::new(Some(network)),
            socket: Nip01Codec::new(socket),
            lookups: lookups.clone(),
        },
        PoolConfig::default(),
    )
    .unwrap();
    let pool_driver = tokio::spawn(pool_driver);
    let relay = pool.relay(&config.relays[0]).unwrap();
    let relays = vec![relay.clone()];
    let mut store = EventStore::new();
    store.insert(verified(&bundle["root"]), None, u64::MAX);
    let (client, owner) = Client::open(store, Capacity::new(8).unwrap(), || 2_000_000_000);
    let owner = tokio::spawn(owner);
    let outcome = std::panic::AssertUnwindSafe(async {
    let primary_filter: Filter =
        serde_json::from_value(json!({"authors":[bundle["author"]],"kinds":[1],"limit":50}))
            .unwrap();
    let mut feed = client.observe(primary_filter.clone(), Capacity::new(50).unwrap());
    let mut primary = client.follow(&relay, primary_filter).await.unwrap();
    let primary_req = wire.recv().await.unwrap();
    let primary_id = primary_req[1].as_str().unwrap().to_owned();
    let mut projection = Projection::default();
    let initial = feed.next().await.unwrap().unwrap();
    projection.timeline(&initial).unwrap();
    let (caller_tx, mut caller_rx) = mpsc::channel(256);
    projection.view.borrow_mut().commands = Some(caller_tx);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut session = Session::default();
    let mut keys = Keys::default();
    command(&mut keys, &projection, b"\r");
    apply_command(&mut session, &mut caller_rx, &client, &relays, &tx);
    let req = next_command(&mut session, &mut wire).await;
    let mut a_id = req[1].as_str().unwrap().to_owned();
    assert_eq!(
        req[2],
        json!({"kinds":[1],"limit":50,"#e":[bundle["root"]["id"]]})
    );
    assert_ne!(a_id, primary_id);
    // Capture actual scheduled callback before caller dispatch.
    let mut queued = vec![update(&mut session, &mut rx).await];
    let mut held_closed = None;
    let mut invalid = bundle["reply"].clone();
    invalid["content"] = json!("UNVERIFIED");
    frame_input(&frames, &a_id, &bundle["reply"]);
    loop {
        let u = update(&mut session, &mut rx).await;
        let done = matches!(&u, Update::Page(_, p) if p.events.len() == 2);
        projection.thread_update(u).unwrap();
        if done {
            break;
        }
    }
    for event in [
        &bundle["unrelated"],
        &invalid,
        &extra["events"]["cross"],
        &extra["events"]["hostile"],
    ] {
        frame_input(&frames, &a_id, event);
    }
    loop {
        let u = update(&mut session, &mut rx).await;
        let complete = matches!(&u, Update::Page(_, p) if p.events.len() == 4);
        if complete {
            queued.push(u);
            break;
        }
        projection.thread_update(u).unwrap();
    }

    // Capture status produced by actual completed SDK request, not synthetic callback.
    frames
        .send(SocketFrame::Text(if closed { json!(["CLOSED", a_id, CLOSED_MARKER]).to_string() } else { json!(["EOSE", a_id]).to_string() }))
        .unwrap();
    loop {
        let u = update(&mut session, &mut rx).await;
        let done = matches!(&u, Update::Status(_, _));
        if closed && done {
            let Update::Status(generation, status) = &u else { unreachable!() };
            assert_eq!(*generation, projection.view.borrow().thread_generation);
            assert_eq!(status, &format!("Reply refresh closed: {CLOSED_MARKER} · 3 accepted · 0 dropped"), "must capture exact real SDK CLOSED diagnostic before dispatch");
            assert!(!projection.view.borrow().thread.as_ref().unwrap().status.contains(CLOSED_MARKER));
            eprintln!("captured actual SDK status before dispatch: generation={generation} id={a_id} status={status}");
            // Positive control dispatches a clone of that actual SDK callback while A
            // remains active. Keep original callback held through Escape and B.
            projection.thread_update(u.clone()).unwrap();
            assert_eq!(&projection.view.borrow().thread.as_ref().unwrap().status, status);
            assert!(String::from_utf8(frame(&projection.view.borrow(), 120, 28)).unwrap().contains(CLOSED_MARKER));
            eprintln!("active CLOSED control rendered exact diagnostic");
            held_closed = Some(u);
        } else { queued.push(u); }
        if done { break; }
    }
    // CLOSED already retires the relay request. EOSE still requires local CLOSE.
    if closed { assert!(wire.try_recv().is_err()); }
    else { assert_eq!(wire.recv().await.unwrap(), json!(["CLOSE", a_id])); }
    command(&mut keys, &projection, b"\x1b");
    apply_command(&mut session, &mut caller_rx, &client, &relays, &tx);
    command(&mut keys, &projection, b"\r");
    apply_command(&mut session, &mut caller_rx, &client, &relays, &tx);
    let pending_req = next_command(&mut session, &mut wire).await;
    a_id = pending_req[1].as_str().unwrap().to_owned();
    // Actual pending generation also has a captured retained-page callback.
    queued.push(update(&mut session, &mut rx).await);
    assert!(
        !String::from_utf8(frame(&projection.view.borrow(), 120, 28))
            .unwrap()
            .contains("\x1b]52")
    );
    // All wire completion paths held. Paused time cannot reach deadline here.
    let instant = Instant::now();
    assert!(session.active());
    eprintln!(
        "pending witness id={a_id}; time paused; EOSE/CLOSED/errors/input held; no prequeued CLOSE"
    );
    assert!(
        session.drive().now_or_never().is_none(),
        "actual future must remain pending"
    );
    assert!(wire.try_recv().is_err(), "no prequeued CLOSE");
    command(&mut keys, &projection, b"\x1b");
    apply_command(&mut session, &mut caller_rx, &client, &relays, &tx);
    assert!(!session.active(), "Escape must drop actual pending demand");
    eprintln!("Escape handler retired pending session id={a_id}");
    assert_eq!(
        Instant::now(),
        instant,
        "autonomous deadline advanced through Escape"
    );
    assert_eq!(wire.recv().await.unwrap(), json!(["CLOSE", a_id]));
    // Establish complete post-admission baseline, including legitimate same-author reply.
    let all = client.observe(Filter::default(), Capacity::new(50).unwrap());
    tokio::pin!(all);
    let baseline = all.next().await.unwrap().unwrap();
    assert_eq!(baseline.events.len(), 4);
    let expected: std::collections::BTreeSet<_> = [
        &bundle["root"],
        &bundle["reply"],
        &extra["events"]["cross"],
        &extra["events"]["hostile"],
    ]
    .map(|v| v["id"].as_str().unwrap().to_owned())
    .into_iter()
    .collect();
    assert_eq!(
        crate::ids(&baseline)
            .into_iter()
            .collect::<std::collections::BTreeSet<_>>(),
        expected
    );
    command(&mut keys, &projection, b"g");
    apply_command(&mut session, &mut caller_rx, &client, &relays, &tx);
    frame_input(&frames, &primary_id, &bundle["unrelated"]);
    primary.changed().await.unwrap();
    loop {
        let p = feed.next().await.unwrap().unwrap();
        projection.timeline(&p).unwrap();
        if p.events
            .iter()
            .any(|v| v.as_event().id == bundle["unrelated"]["id"])
        {
            break;
        }
    }
    command(&mut keys, &projection, b"g");
    apply_command(&mut session, &mut caller_rx, &client, &relays, &tx);
    command(&mut keys, &projection, b"\r");
    apply_command(&mut session, &mut caller_rx, &client, &relays, &tx);
    let b_req = next_command(&mut session, &mut wire).await;
    let b_id = b_req[1].as_str().unwrap().to_owned();
    frame_input(&frames, &b_id, &extra["events"]["second"]);
    loop {
        let u = update(&mut session, &mut rx).await;
        let done = matches!(&u, Update::Page(_,p) if p.events.len()==2);
        projection.thread_update(u).unwrap();
        if done {
            break;
        }
    }
    let baseline = all.next().await.unwrap().unwrap();
    let b_frame = frame(&projection.view.borrow(), 120, 28);
    eprintln!("release {} captured callbacks after B active", queued.len());
    for u in queued.clone() {
        projection.thread_update(u).unwrap();
    }
    assert_eq!(
        frame(&projection.view.borrow(), 120, 28),
        b_frame,
        "old A callback changed B"
    );
    if let Some(callback) = &held_closed {
        assert!(session.active());
        assert!(session.drive().now_or_never().is_none());
        assert_closed_inert(&mut projection, callback, "B active");
        assert!(session.active(), "B session lost pending operation");
    }
    assert!(wire.try_recv().is_err(), "old callback acquired demand");
    assert!(caller_rx.try_recv().is_err(), "old callback scheduled work");
    eprintln!("release unseen valid old-ID frame id={a_id}");
    frame_input(&frames, &a_id, &extra["events"]["late"]);
    // Same connection FIFO control on B proves old frame processed before snapshot query.
    frames
        .send(SocketFrame::Text(json!(["EOSE", b_id]).to_string()))
        .unwrap();
    loop {
        if matches!(update(&mut session, &mut rx).await, Update::Status(_, _)) {
            break;
        }
    }
    if closed { assert_eq!(wire.recv().await.unwrap(), json!(["CLOSE", b_id])); }
    let mut current = client.observe(Filter::default(), Capacity::new(50).unwrap());
    let after = current.next().await.unwrap().unwrap();
    assert_eq!(
        after.revision, baseline.revision,
        "retired unseen valid frame changed store"
    );
    assert_eq!(crate::ids(&after), crate::ids(&baseline));
    assert!(
        !crate::ids(&after).contains(&extra["events"]["late"]["id"].as_str().unwrap().to_owned())
    );
    command(&mut keys, &projection, b"\x1b");
    apply_command(&mut session, &mut caller_rx, &client, &relays, &tx);
    let old = frame(&projection.view.borrow(), 120, 28);
    for u in queued.clone() {
        projection.thread_update(u).unwrap();
    }
    assert_eq!(frame(&projection.view.borrow(), 120, 28), old);
    if let Some(callback) = &held_closed {
        assert_closed_inert(&mut projection, callback, "feed return");
        assert!(!session.active());
        assert!(wire.try_recv().is_err(), "feed callback acquired demand");
        assert!(caller_rx.try_recv().is_err(), "feed callback scheduled work");
    }
    frame_input(&frames, &primary_id, &extra["events"]["duringSecond"]);
    loop {
        primary.changed().await.unwrap();
        if primary.report().accepted == 2 {
            break;
        }
    }
    loop {
        let p = feed.next().await.unwrap().unwrap();
        if p.events
            .iter()
            .any(|v| v.as_event().id == extra["events"]["duringSecond"]["id"])
        {
            projection.timeline(&p).unwrap();
            break;
        }
    }
    assert!(keys.consume(b"q", &mut projection.view.borrow_mut()));
    projection.view.borrow_mut().close_thread();
    if closed { apply_command(&mut session, &mut caller_rx, &client, &relays, &tx); }
    let stopped = frame(&projection.view.borrow(), 120, 28);
    for u in queued {
        projection.thread_update(u).unwrap();
    }
    assert_eq!(frame(&projection.view.borrow(), 120, 28), stopped);
    if let Some(callback) = &held_closed {
        assert_closed_inert(&mut projection, callback, "stop");
        assert!(!session.active());
        assert!(wire.try_recv().is_err(), "stopped callback acquired demand");
        assert!(caller_rx.try_recv().is_err(), "stopped callback scheduled work");
    }
    assert_eq!(*attempts.lock().unwrap(), vec![URL.to_owned()]);
    assert_eq!(*lookups.lock().unwrap(), vec![URL.to_owned()]);
    drop(primary);
    drop(feed);
    drop(current);
    (baseline, after, a_id, primary_id, b_id)
    }).catch_unwind().await;
    // Mutation/assertion failures unwind the scenario, retiring held demand and
    // observers. Always join both owners before propagating that failure.
    client.shutdown();
    let stopped = owner.await;
    pool.shutdown();
    let network_stopped = pool_driver.await;
    let store = stopped.unwrap();
    network_stopped.unwrap().unwrap();
    eprintln!("cleanup: SDK and pool/managed transport owners joined");
    let (baseline, after, a_id, primary_id, b_id) = match outcome {
        Ok(value) => value,
        Err(panic) => std::panic::resume_unwind(panic),
    };
    assert!(store.revision() > baseline.revision);
    assert!(
        !crate::ids(&store.timeline(&Filter::default(), Capacity::new(50).unwrap()))
            .contains(&extra["events"]["late"]["id"].as_str().unwrap().to_owned())
    );

    eprintln!(
        "pending={a_id} primary={primary_id} B={b_id} baseline_revision={} retired_revision={} final_revision={} sources={URL}",
        baseline.revision,
        after.revision,
        store.revision()
    );
    eprintln!(
        "baseline_ids={:?} retired_ids={:?}",
        crate::ids(&baseline),
        crate::ids(&after)
    );
}

#[test]
fn escape_then_latest_in_same_read_preserves_feed_selection() {
    let (bundle, _) = fixtures();
    let mut store = EventStore::new();
    store.insert(verified(&bundle["root"]), None, u64::MAX);
    store.insert(verified(&bundle["unrelated"]), None, u64::MAX);
    let mut view = View::default();
    view.timeline(&store.timeline(&Filter::default(), Capacity::new(50).unwrap()));
    view.move_by(1);
    let mut keys = Keys::default();
    keys.consume(b"\r", &mut view);
    assert!(view.thread.is_some());
    keys.consume(b"\x1bg", &mut view);
    assert!(view.thread.is_none());
    assert_eq!(view.index(), 0);
    assert_eq!(view.updates, 0);
}
