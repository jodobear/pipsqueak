use super::*;
use tokio::time::{Instant, timeout};
use tokio_tungstenite::{accept_async, tungstenite::Message};
const OWNER: &str = "79be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798";
fn authors() -> Vec<String> {
    use nostr::prelude::{Keys, SecretKey};
    let authors = [2, 3]
        .map(|n| {
            Keys::new(SecretKey::from_hex(&format!("{n:064x}")).unwrap())
                .public_key()
                .to_hex()
        })
        .to_vec();
    for key in &authors {
        assert_eq!(key.len(), 64);
        assert_ne!(key, OWNER);
        nostr::prelude::PublicKey::from_hex(key).unwrap();
    }
    assert_ne!(authors[0], authors[1]);
    authors
}
fn config(urls: &[String]) -> Config {
    let mut args = vec![
        "--home".to_owned(),
        OWNER.into(),
        "--timeout-ms".into(),
        "1000".into(),
    ];
    for url in urls {
        args.extend(["--relay".into(), url.clone()]);
    }
    let mut config = Config::parse(args).unwrap();
    config.home_authors = Some(authors());
    config.home_deadline = Some(Instant::now() + Duration::from_secs(1));
    config
}
struct Rows {
    rows: Vec<Value>,
    ui: Option<tokio::sync::mpsc::Receiver<ui_command::Command>>,
}
impl output::Output for Rows {
    fn emit(&mut self, row: Value) -> Result<()> {
        self.rows.push(row);
        Ok(())
    }
    fn ui_commands(&mut self) -> Option<tokio::sync::mpsc::Receiver<ui_command::Command>> {
        self.ui.take()
    }
    fn profile(&mut self, _: &applecider::store::ProfileView) -> Result<()> {
        Err("home must not watch owner metadata".into())
    }
}
#[tokio::test]
async fn live_home_expired_admission_has_no_read_or_contact() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let (pool, network) = RelayPool::new(
        ReadRelayFactory::loopback(),
        ReadMode::Loopback.pool_config(),
    )
    .unwrap();
    let relay = pool.relay(&url).unwrap();
    let network = tokio::spawn(network);
    let (client, owner) = WebSocketClient::open(EventStore::new(), Capacity::new(1).unwrap(), now);
    let owner = tokio::spawn(owner);
    let filter = config(std::slice::from_ref(&url)).filter(1, 50);
    let result = timeout(
        Duration::from_secs(3),
        admit(
            &url,
            client.clone(),
            &relay,
            filter,
            Duration::ZERO,
            Some(Instant::now()),
        ),
    )
    .await;
    let refused = result.is_ok_and(|(_, result)| result.is_err());
    client.shutdown();
    let owner_result = timeout(Duration::from_secs(3), owner).await;
    pool.shutdown();
    let network_result = timeout(Duration::from_secs(3), network).await;
    assert!(refused, "expired home admission was accepted or hung");
    owner_result.unwrap().unwrap();
    network_result.unwrap().unwrap().unwrap();
    assert!(
        timeout(Duration::from_millis(1), listener.accept())
            .await
            .is_err()
    );
}
#[tokio::test(start_paused = true)]
async fn live_home_stalled_selected_frame_keeps_original_deadline() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let config = config(&[url]);
    let store = Recovered::start(&config, EventStore::new()).unwrap();
    let (_ui, rx) = tokio::sync::mpsc::channel(256);
    let mut rows = Rows {
        rows: Vec::new(),
        ui: Some(rx),
    };
    let (_close, close) = tokio::sync::oneshot::channel();
    let result = timeout(
        Duration::from_secs(3),
        run_inner(
            config,
            store,
            &mut rows,
            std::future::pending(),
            close,
            std::future::pending(),
        ),
    )
    .await;
    assert_eq!(
        result.unwrap().unwrap_err().to_string(),
        "home startup deadline elapsed before the selected feed frame"
    );
    assert!(rows.rows.iter().all(|row| row["type"] == "snapshot"));
    assert!(
        timeout(Duration::from_millis(1), listener.accept())
            .await
            .is_err()
    );
}
#[tokio::test]
async fn live_home_runtime_uses_selected_authors_without_owner_profiles() {
    use std::sync::Arc;
    let barrier = Arc::new(tokio::sync::Barrier::new(3));
    let mut peers = Vec::new();
    let mut urls = Vec::new();
    for _ in 0..2 {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        urls.push(format!("ws://{}", listener.local_addr().unwrap()));
        let barrier = barrier.clone();
        peers.push(tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let mut ws = accept_async(socket).await.unwrap();
            let request: Value =
                serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
            assert_eq!(request[0], "REQ");
            assert_eq!(request.as_array().unwrap().len(), 3);
            assert_eq!(
                request[2],
                json!({"authors":authors(),"kinds":[1],"limit":50})
            );
            barrier.wait().await;
            let mut closes = 0;
            while let Some(Ok(Message::Text(text))) = ws.next().await {
                assert_eq!(
                    serde_json::from_str::<Value>(&text).unwrap(),
                    json!(["CLOSE", request[1]])
                );
                closes += 1;
            }
            assert!(
                timeout(Duration::from_millis(1), listener.accept())
                    .await
                    .is_err()
            );
            closes
        }));
    }
    let config = config(&urls);
    let mut injected = EventStore::new();
    let event: Event = serde_json::from_str(include_str!("../tests/fixtures/nip13.jsonl")).unwrap();
    injected.insert(VerifiedEvent::try_from(event).unwrap(), None, now());
    let store = Recovered::start(&config, injected).unwrap();
    let (_ui, rx) = tokio::sync::mpsc::channel(256);
    let mut rows = Rows {
        rows: Vec::new(),
        ui: Some(rx),
    };
    let (_close, close) = tokio::sync::oneshot::channel();
    let stop = async {
        barrier.wait().await;
        Ok(())
    };
    let result = timeout(
        Duration::from_secs(3),
        run_inner(config, store, &mut rows, stop, close, async { Ok(()) }),
    )
    .await;
    eprintln!("live home internal runtime outcome={result:?}");
    let mut receipts = Vec::new();
    let mut failed = false;
    for mut peer in peers {
        match timeout(Duration::from_secs(3), &mut peer).await {
            Ok(Ok(receipt)) => receipts.push(receipt),
            Ok(Err(error)) => {
                eprintln!("home peer error={error}");
                failed = true;
            }
            Err(_) => {
                peer.abort();
                let _ = peer.await;
                failed = true;
            }
        }
    }
    assert!(!failed, "home peers failed after cleanup");
    assert_eq!(receipts, vec![1, 1]);
    let store = result.unwrap().unwrap();
    assert!(store.store.is_empty());
    assert_eq!(
        rows.rows[0],
        json!({"type":"snapshot","phase":"cache","ids":[]})
    );
    assert!(rows.rows.iter().all(|row| row["type"] != "profile"));
}

#[test]
fn live_home_has_explicit_terminal_opt_in_and_preview_remains_finite() {
    let mut args = vec![
        "--home".to_owned(),
        OWNER.into(),
        "--relay".into(),
        "ws://127.0.0.1:1".into(),
        "--timeout-ms".into(),
        "1000".into(),
    ];
    assert!(!Config::parse(args.clone()).unwrap().tui());
    args.push("--tui".into());
    let home = Config::parse(args.clone()).unwrap();
    assert!(home.home());
    assert!(home.tui());
    args[0] = "--follows-preview".into();
    assert!(Config::parse(args).is_err());
}

#[tokio::test]
async fn live_home_late_local_grant_never_releases_note_transport() {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let urls = vec![url];
    let config = config(&urls);
    let (pool, network) = RelayPool::new(
        ReadRelayFactory::loopback(),
        ReadMode::Loopback.pool_config(),
    )
    .unwrap();
    let relays = vec![pool.relay(&urls[0]).unwrap()];
    let (client, owner) = WebSocketClient::open(EventStore::new(), Capacity::new(1).unwrap(), now);
    let (start, ready) = tokio::sync::oneshot::channel();
    let mut start = Some(start);
    let started = Arc::new(AtomicBool::new(false));
    let witness = started.clone();
    let network = tokio::spawn(async move {
        let _ = ready.await;
        witness.store(true, Ordering::SeqCst);
        network.await
    });
    tokio::time::pause();
    let deadline = Instant::now() + Duration::from_secs(1);
    let mut admission = Box::pin(admit_home(
        &urls,
        &relays,
        client.clone(),
        config.filter(1, 50),
        deadline,
        &mut start,
    ));
    assert!(futures::poll!(&mut admission).is_pending());
    tokio::time::advance(Duration::from_millis(1001)).await;
    let owner = tokio::spawn(owner);
    // FIFO owner reply proves Start was processed while admission stayed unpolled.
    client
        .timeline(&Filter::default(), Capacity::new(1).unwrap())
        .await
        .unwrap();
    tokio::task::yield_now().await;
    let premature_driver = started.load(Ordering::SeqCst);
    let rejected = admission.await.is_err();
    client.shutdown();
    pool.shutdown();
    start.take();
    tokio::time::resume();
    timeout(Duration::from_secs(3), owner)
        .await
        .unwrap()
        .unwrap();
    timeout(Duration::from_secs(3), network)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let contact = timeout(Duration::from_millis(1), listener.accept())
        .await
        .is_ok();
    assert!(rejected, "late SDK grant accepted");
    assert!(
        !premature_driver,
        "note transport started before timely admission"
    );
    assert!(!contact, "late grant created a socket");
}

#[tokio::test]
async fn live_home_timely_grant_keeps_interest_after_startup_deadline() {
    use futures::SinkExt;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let urls = vec![format!("ws://{}", listener.local_addr().unwrap())];
    let config = config(&urls);
    let (release, released) = tokio::sync::oneshot::channel();
    let peer = tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        let mut ws = accept_async(socket).await.unwrap();
        let request: Value =
            serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
        released.await.unwrap();
        ws.send(Message::text(json!(["EOSE", request[1]]).to_string()))
            .await
            .unwrap();
        let mut closes = 0;
        while let Some(Ok(row)) = ws.next().await {
            if row.is_close() {
                break;
            }
            if row.is_text() {
                let row: Value = serde_json::from_str(row.to_text().unwrap()).unwrap();
                assert_eq!(row, json!(["CLOSE", request[1]]));
                closes += 1;
            }
        }
        closes
    });
    let (pool, network) = RelayPool::new(
        ReadRelayFactory::loopback(),
        ReadMode::Loopback.pool_config(),
    )
    .unwrap();
    let relays = vec![pool.relay(&urls[0]).unwrap()];
    let (client, owner) = WebSocketClient::open(EventStore::new(), Capacity::new(1).unwrap(), now);
    let owner = tokio::spawn(owner);
    let (start, ready) = tokio::sync::oneshot::channel();
    let mut start = Some(start);
    let network = tokio::spawn(drive_network_after_start(network, ready));
    tokio::time::pause();
    let deadline = Instant::now() + Duration::from_secs(1);
    let leases = admit_home(
        &urls,
        &relays,
        client.clone(),
        config.filter(1, 50),
        deadline,
        &mut start,
    )
    .await
    .unwrap();
    assert!(start.is_none());
    tokio::time::advance(Duration::from_millis(1001)).await;
    tokio::time::resume();
    release.send(()).unwrap();
    let mut lease = leases.into_iter().next().unwrap().1;
    timeout(Duration::from_secs(3), async {
        while !matches!(lease.report().end, Some(FetchEnd::Eose)) {
            lease.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
    drop(lease);
    client.shutdown();
    timeout(Duration::from_secs(3), owner)
        .await
        .unwrap()
        .unwrap();
    pool.shutdown();
    timeout(Duration::from_secs(3), network)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(
        timeout(Duration::from_secs(3), peer)
            .await
            .unwrap()
            .unwrap(),
        1
    );
}

#[tokio::test]
async fn live_home_withdrawn_transport_start_cannot_contact() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let (pool, network) = RelayPool::new(
        ReadRelayFactory::loopback(),
        ReadMode::Loopback.pool_config(),
    )
    .unwrap();
    let relay = pool.relay(&url).unwrap();
    let (client, owner) = WebSocketClient::open(EventStore::new(), Capacity::new(1).unwrap(), now);
    let mut admission =
        Box::pin(client.follow(&relay, config(std::slice::from_ref(&url)).filter(1, 50)));
    assert!(futures::poll!(&mut admission).is_pending());
    let (start, ready) = tokio::sync::oneshot::channel();
    drop(start);
    // No affirmative start, even though a Start command is already queued.
    let network = tokio::spawn(drive_network_after_start(network, ready));
    let owner = tokio::spawn(owner);
    let result = timeout(Duration::from_secs(3), &mut admission).await;
    let granted = result.is_ok_and(|result| result.is_ok());
    drop(admission);
    client.shutdown();
    timeout(Duration::from_secs(3), owner)
        .await
        .unwrap()
        .unwrap();
    timeout(Duration::from_secs(3), network)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let contacted = timeout(Duration::from_millis(1), listener.accept())
        .await
        .is_ok();
    eprintln!("withdrawn transport start: locally_granted={granted} contacted={contacted}");
    assert!(!contacted);
}

#[tokio::test]
async fn live_home_verified_store_keeps_exact_current_source_sets() {
    let fixture: Value = serde_json::from_str(include_str!("../dev/fixtures/home.json")).unwrap();
    let dual = fixture["notes"][0].clone();
    let single = fixture["notes"][1].clone();
    let unrelated = fixture["unrelated"].clone();
    let expected = vec![
        dual["id"].as_str().unwrap().to_owned(),
        single["id"].as_str().unwrap().to_owned(),
    ];
    let mut urls = Vec::new();
    let mut peers = Vec::new();
    for index in 0..2 {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        urls.push(format!("ws://{}", listener.local_addr().unwrap()));
        let dual = dual.clone();
        let single = single.clone();
        let unrelated = unrelated.clone();
        let authors = fixture["authors"].clone();
        peers.push(tokio::spawn(async move {
            use futures::SinkExt;
            let (socket, _) = listener.accept().await.unwrap();
            let mut ws = accept_async(socket).await.unwrap();
            let request: Value =
                serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
            assert_eq!(
                request[2],
                json!({"authors":authors,"kinds":[1],"limit":50})
            );
            ws.send(Message::text(
                json!(["EVENT", request[1], dual]).to_string(),
            ))
            .await
            .unwrap();
            if index == 0 {
                for row in [single, unrelated] {
                    ws.send(Message::text(json!(["EVENT", request[1], row]).to_string()))
                        .await
                        .unwrap();
                }
            }
            ws.send(Message::text(json!(["EOSE", request[1]]).to_string()))
                .await
                .unwrap();
            let mut closes = 0;
            while let Some(Ok(message)) = ws.next().await {
                if message.is_close() {
                    break;
                }
                if message.is_text() {
                    let row: Value = serde_json::from_str(message.to_text().unwrap()).unwrap();
                    assert_eq!(row, json!(["CLOSE", request[1]]));
                    closes += 1;
                }
            }
            closes
        }));
    }
    struct IngestRows {
        expected: Vec<String>,
        eose: std::collections::BTreeSet<String>,
        ids: Vec<String>,
        done: std::sync::Arc<tokio::sync::Notify>,
        ui: Option<tokio::sync::mpsc::Receiver<ui_command::Command>>,
    }
    impl output::Output for IngestRows {
        fn ui_commands(&mut self) -> Option<tokio::sync::mpsc::Receiver<ui_command::Command>> {
            self.ui.take()
        }
        fn emit(&mut self, row: Value) -> Result<()> {
            if row["type"] == "live" && row["end"] == "eose" {
                self.eose.insert(row["relay"].as_str().unwrap().to_owned());
            }
            if row["type"] == "snapshot" && row["phase"] == "live" {
                self.ids = row["ids"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|id| id.as_str().unwrap().to_owned())
                    .collect();
            }
            if self.eose.len() == 2 && self.ids == self.expected {
                self.done.notify_one();
            }
            Ok(())
        }
        fn profile(&mut self, _: &applecider::store::ProfileView) -> Result<()> {
            Err("unexpected home profile".into())
        }
    }
    let done = std::sync::Arc::new(tokio::sync::Notify::new());
    let (_ui, ui) = tokio::sync::mpsc::channel(256);
    let mut rows = IngestRows {
        expected: expected.clone(),
        eose: Default::default(),
        ids: Vec::new(),
        done: done.clone(),
        ui: Some(ui),
    };
    let mut config = config(&urls);
    config.author = fixture["owner"].as_str().unwrap().into();
    config.home_authors = Some(
        fixture["authors"]
            .as_array()
            .unwrap()
            .iter()
            .map(|key| key.as_str().unwrap().into())
            .collect(),
    );
    let store = Recovered::start(&config, EventStore::new()).unwrap();
    let (_close, close) = tokio::sync::oneshot::channel();
    let outcome = timeout(
        Duration::from_secs(3),
        run_inner(
            config,
            store,
            &mut rows,
            async {
                done.notified().await;
                Ok(())
            },
            close,
            async { Ok(()) },
        ),
    )
    .await;
    let mut counts = Vec::new();
    for mut peer in peers {
        match timeout(Duration::from_secs(3), &mut peer).await {
            Ok(Ok(count)) => counts.push(count),
            Ok(Err(error)) => {
                eprintln!("home source peer failed after completion: {error}");
            }
            Err(error) => {
                eprintln!("home source peer still pending: {error}");
                peer.abort();
                let _ = peer.await;
            }
        }
    }
    assert_eq!(counts, vec![1, 1]);
    let store = outcome.unwrap().unwrap().store;
    assert_eq!(store.len(), 2);
    let primary = applecider::relay::RelayIdentity::try_new(&urls[0]).unwrap();
    let sibling = applecider::relay::RelayIdentity::try_new(&urls[1]).unwrap();
    let dual_sources = store.seen_on(&expected[0]).unwrap();
    assert_eq!(dual_sources.len(), 2);
    assert!(dual_sources.contains(&primary) && dual_sources.contains(&sibling));
    let single_sources = store.seen_on(&expected[1]).unwrap();
    assert_eq!(single_sources.len(), 1);
    assert!(single_sources.contains(&primary));
    assert!(store.seen_on(unrelated["id"].as_str().unwrap()).is_none());
}
