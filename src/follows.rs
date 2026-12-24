//! Finite, explicitly scoped follow-list preview. No profile or note demand.
use crate::{Config, Filter, Result, Socket, output::Output};
use applecider::{
    event::VerifiedEvent,
    relay::{
        PoolConfig, PooledRelay, PooledRelayError, ReadRelayFactory, RelayIdentity,
        RelayOperationError, RelayPool, RequestEvent,
    },
    store::EventStore,
    streams::Capacity,
};
use futures::{FutureExt, Stream, StreamExt, stream::FuturesUnordered};
use serde_json::{Value, json};
use std::{collections::HashSet, future::Future};
use tokio::time::Instant;

const MESSAGE_BYTES: usize = 16_384;
const AUTHORS: usize = 128;
const REQUEST_BYTES: usize = 9_216;
const FUTURE_SECONDS: u64 = 900;
const PART_AUTHORS: usize = 32;

fn settings(mode: crate::ReadMode) -> PoolConfig {
    let pool = mode.pool_config();
    let mut connection = pool.connection_config().clone();
    connection.websocket.max_message_size = MESSAGE_BYTES;
    connection.websocket.max_frame_size = MESSAGE_BYTES;
    pool.with_connection_config(connection)
        .with_retry_attempts(0)
}

struct Source {
    url: String,
    identity: RelayIdentity,
    received: usize,
    end: &'static str,
    event: Option<VerifiedEvent>,
}
impl Source {
    fn record(&self, index: usize) -> Value {
        json!({"type":"follows-source","source":index,"relay":self.url,
            "received":self.received,"end":self.end,"complete":self.end=="eose"})
    }
}

async fn read(source: &mut Source, relay: PooledRelay<Socket>, query: Filter, deadline: Instant) {
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        source.end = "deadline";
        return;
    }
    let request = relay
        .with_retry_attempts(0)
        .request_with_timeout(vec![query.clone()], remaining)
        .activate();
    consume(source, request, query, deadline).await;
}

async fn consume(
    source: &mut Source,
    mut request: impl Stream<
        Item = std::result::Result<RequestEvent, applecider::client::FetchError<Socket>>,
    > + Unpin,
    query: Filter,
    deadline: Instant,
) {
    loop {
        if Instant::now() >= deadline {
            source.end = "deadline";
            break;
        }
        let outcome = tokio::time::timeout_at(deadline, request.next()).await;
        // timeout_at may poll an already-ready row at the cutoff.
        if Instant::now() >= deadline {
            source.end = "deadline";
            break;
        }
        match outcome {
            Err(_) => {
                source.end = "deadline";
                break;
            }
            Ok(None) => {
                source.end = "incomplete";
                break;
            }
            Ok(Some(Err(error))) => {
                source.end = match error {
                    PooledRelayError::Lagged { .. }
                    | PooledRelayError::Relay(RelayOperationError::Lagged { .. }) => "lagged",
                    PooledRelayError::Relay(RelayOperationError::Timeout { .. }) => "deadline",
                    _ => "failed",
                };
                break;
            }
            Ok(Some(Ok(RequestEvent::Event(event)))) => {
                source.received += 1;
                if source.received > 1 {
                    source.end = "oversend";
                    break;
                }
                if !query.matches(&event) {
                    source.end = "unmatched";
                    break;
                }
                match VerifiedEvent::try_from(event) {
                    Ok(event) => source.event = Some(event),
                    Err(_) => {
                        source.end = "invalid";
                        break;
                    }
                }
            }
            Ok(Some(Ok(RequestEvent::UndecodableEvent(_)))) => {
                source.received += 1;
                source.end = if source.received > 1 {
                    "oversend"
                } else {
                    "unreadable"
                };
                break;
            }
            Ok(Some(Ok(RequestEvent::Eose))) => {
                source.end = "eose";
                break;
            }
            Ok(Some(Ok(RequestEvent::Closed { .. }))) => {
                source.end = "closed";
                break;
            }
            Ok(Some(Ok(_))) => {
                source.end = "unknown";
                break;
            }
        }
    }
    // Dropping the finite request withdraws its original-session interest.
    drop(request);
}

fn authors(event: &VerifiedEvent, now: u64) -> std::result::Result<Vec<String>, &'static str> {
    if event.as_event().created_at > now.saturating_add(FUTURE_SECONDS) {
        return Err("future");
    }
    let mut found = HashSet::new();
    let mut ordered = Vec::new();
    for tag in &event.as_event().tags {
        if tag.first().map(String::as_str) != Some("p") {
            continue;
        }
        let key = tag.get(1).ok_or("malformed-p")?;
        crate::validate_author(key).map_err(|_| "malformed-p")?;
        nostr::key::PublicKey::from_hex(key)
            .and_then(|key| key.xonly())
            .map_err(|_| "malformed-p")?;
        if found.insert(key.clone()) {
            if ordered.len() == AUTHORS {
                return Err("too-many-authors");
            }
            ordered.push(key.clone());
        }
    }
    // Bound the later home request independently of the author count.
    let query = Filter {
        authors: Some(ordered.clone()),
        kinds: Some(vec![1]),
        limit: Some(50),
        ..Default::default()
    };
    let request =
        serde_json::to_vec(&json!(["REQ", "s".repeat(64), query])).map_err(|_| "request-size")?;
    if request.len() > REQUEST_BYTES {
        return Err("request-size");
    }
    Ok(ordered)
}

pub(crate) struct Selection {
    pub authors: Vec<String>,
    pub event_id: String,
    pub created_at: u64,
    pub source_indices: Vec<usize>,
    pub deadline: Instant,
}

// Construct only after a complete incomplete-list terminal was emitted.
#[derive(Debug)]
pub(crate) struct IncompleteList;
impl std::fmt::Display for IncompleteList {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("follow-list preview incomplete")
    }
}
impl std::error::Error for IncompleteList {}

pub(crate) async fn run(
    config: Config,
    out: &mut impl Output,
    stop: impl Future<Output = Result<()>>,
) -> Result<()> {
    resolve(&config, out, stop).await.map(|_| ())
}

pub(crate) async fn resolve(
    config: &Config,
    out: &mut impl Output,
    stop: impl Future<Output = Result<()>>,
) -> Result<Selection> {
    let now = crate::now();
    let deadline = Instant::now() + config.timeout;
    resolve_at(config, out, stop, now, deadline).await
}
pub(crate) async fn resolve_before(
    config: &Config,
    out: &mut impl Output,
    stop: impl Future<Output = Result<()>>,
    deadline: Instant,
) -> Result<Selection> {
    resolve_at(config, out, stop, crate::now(), deadline).await
}
async fn resolve_at(
    config: &Config,
    out: &mut impl Output,
    stop: impl Future<Output = Result<()>>,
    now: u64,
    deadline: Instant,
) -> Result<Selection> {
    let query = config.filter(3, 1);
    let mut sources = config
        .relays
        .iter()
        .map(|url| {
            Ok(Source {
                url: url.clone(),
                identity: RelayIdentity::try_new(url)?,
                received: 0,
                end: "pending",
                event: None,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let mut identities = HashSet::new();
    for source in &sources {
        if !identities.insert(source.identity.clone()) {
            return Err("duplicate preview SDK route".into());
        }
    }
    // Ensure structural source metadata fits one atomic pipe record before contact.
    for (index, source) in sources.iter().enumerate() {
        let mut record = source.record(index);
        record["received"] = json!(2);
        record["end"] = json!("incomplete");
        if serde_json::to_vec(&record)?.len() + 1 > 4096 {
            return Err("follow-list source metadata exceeds output row bound".into());
        }
    }
    crate::emit(
        out,
        json!({"type":"follows-start","owner":config.author,"sources":sources.len(),
        "request":query,"future_seconds":FUTURE_SECONDS,"message_bytes":MESSAGE_BYTES,
        "frame_bytes":MESSAGE_BYTES,"candidates_per_source":1,"max_authors":AUTHORS,
        "max_request_bytes":REQUEST_BYTES,"timeout_ms":config.timeout.as_millis(),"at":now}),
    )?;
    tokio::pin!(stop);
    let mut cancelled = false;
    if Instant::now() >= deadline {
        for source in &mut sources {
            source.end = "deadline";
        }
    } else if let Some(result) = stop.as_mut().now_or_never() {
        result?;
        cancelled = true;
        for source in &mut sources {
            source.end = "cancelled";
        }
    } else {
        let factory = if config.public_read() {
            ReadRelayFactory::public(&config.relays)?
        } else {
            ReadRelayFactory::loopback()
        };
        let settings = settings(config.mode);
        let (pool, network) = RelayPool::new(factory, settings)?;
        let relays = config
            .relays
            .iter()
            .map(|url| pool.relay(url))
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let network = tokio::spawn(network);
        let mut workers = sources
            .iter_mut()
            .zip(relays)
            .map(|(source, relay)| read(source, relay, query.clone(), deadline))
            .collect::<FuturesUnordered<_>>();
        let mut stopped = None;
        while !workers.is_empty() {
            tokio::select! {
                biased;
                result = &mut stop => { stopped = Some(result); break; }
                _ = workers.next() => {}
            }
        }
        drop(workers);
        for source in &mut sources {
            if source.end == "pending" {
                source.end = "cancelled";
            }
        }
        pool.shutdown();
        network.await??;
        if let Some(result) = stopped {
            result?;
            cancelled = true;
        }
    }
    let mut complete = !cancelled && sources.iter().all(|source| source.end == "eose");
    let mut store = EventStore::new().with_event_capacity(Capacity::new(crate::MAX_RELAYS)?);
    for source in &sources {
        if let Some(event) = &source.event {
            let before = store.len();
            let result = store.insert(event.clone(), Some(source.identity.clone()), now);
            if result.dropped
                || result.future_dated
                || store.len() != before + usize::from(result.stored)
            {
                complete = false;
            }
        }
    }
    let selected = store
        .timeline(&query, Capacity::new(1)?)
        .events
        .into_iter()
        .next();
    let mut status = if complete { "ready" } else { "partial" };
    let selection = if let Some(event) = selected {
        let keys = match authors(&event, now) {
            Ok(found) => found,
            Err(reason) => {
                status = reason;
                complete = false;
                Vec::new()
            }
        };
        let event = event.as_event();
        let mut source_indices = Vec::new();
        if let Some(seen) = store.seen_on(&event.id) {
            source_indices = sources
                .iter()
                .enumerate()
                .filter(|(_, s)| seen.contains(&s.identity))
                .map(|(i, _)| i)
                .collect();
        }
        if complete && keys.is_empty() {
            status = "empty";
        }
        Some(Selection {
            authors: keys,
            event_id: event.id.clone(),
            created_at: event.created_at,
            source_indices,
            deadline,
        })
    } else {
        status = if complete { "missing" } else { "partial" };
        complete = false;
        None
    };
    for (index, source) in sources.iter().enumerate() {
        crate::emit(out, source.record(index))?;
    }
    let (id, created_at, keys, source_indices) = match &selection {
        Some(selected) => (
            Some(&selected.event_id),
            Some(selected.created_at),
            selected.authors.as_slice(),
            selected.source_indices.as_slice(),
        ),
        None => (None, None, &[] as &[String], &[] as &[usize]),
    };
    for (part, authors) in keys.chunks(PART_AUTHORS).enumerate() {
        crate::emit(
            out,
            json!({"type":"follows-part","owner":config.author,"event_id":id,
            "part":part,"authors":authors}),
        )?;
    }
    crate::emit(
        out,
        json!({"type":"follows-end","owner":config.author,"event_id":id,
        "created_at":created_at,"status":status,
        "parts":keys.len().div_ceil(PART_AUTHORS),"authors":keys.len(),"sources":source_indices,
        "complete":complete,"at":now}),
    )?;
    if !complete {
        return Err(IncompleteList.into());
    }
    selection.ok_or_else(|| "missing selected list".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use nostr::prelude::{EventBuilder, FinalizeEvent, Keys, Kind, SecretKey, Tag, Timestamp};
    fn key(n: usize) -> Keys {
        Keys::new(SecretKey::from_hex(&format!("{n:064x}")).unwrap())
    }
    fn list(second: u64, tags: Vec<Vec<String>>) -> VerifiedEvent {
        let tags = tags
            .into_iter()
            .map(|tag| Tag::parse(tag).unwrap())
            .collect::<Vec<_>>();
        let event = EventBuilder::new(Kind::ContactList, "opaque, not JSON")
            .tags(tags)
            .custom_created_at(Timestamp::from_secs(second))
            .finalize(&key(1))
            .unwrap();
        let raw: applecider::event::Event =
            serde_json::from_value(serde_json::to_value(event).unwrap()).unwrap();
        VerifiedEvent::try_from(raw).unwrap()
    }
    #[tokio::test]
    async fn resolver_returns_exact_winner_timestamp_and_source_indices() {
        use futures::SinkExt;
        use std::time::Duration;
        use tokio_tungstenite::{accept_async, tungstenite::Message};

        let owner = key(1).public_key().to_hex();
        let [(first, first_author), (second, second_author), (older, _)] =
            [(100, 2), (100, 3), (99, 4)].map(|(time, n)| {
                let author = key(n).public_key().to_hex();
                (list(time, vec![vec!["p".into(), author.clone()]]), author)
            });
        let (winner, loser, winner_author) = if first.as_event().id < second.as_event().id {
            (first, second, first_author)
        } else {
            (second, first, second_author)
        };

        let mut args = vec![
            "--follows-preview".into(),
            owner.clone(),
            "--timeout-ms".into(),
            "2000".into(),
        ];
        let mut peers = Vec::new();
        for event in [&loser, &winner, &older, &winner] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            args.extend([
                "--relay".into(),
                format!("ws://{}", listener.local_addr().unwrap()),
            ]);
            let expected_filter = json!({"authors":[owner],"kinds":[3],"limit":1});
            peers.push(async move {
                let (stream, _) = listener.accept().await.unwrap();
                let mut ws = accept_async(stream).await.unwrap();
                let req: Value =
                    serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap())
                        .unwrap();
                assert_eq!(req, json!(["REQ", req[1], expected_filter]));
                ws.send(Message::Text(
                    json!(["EVENT", req[1], event.as_event()])
                        .to_string()
                        .into(),
                ))
                .await
                .unwrap();
                ws.send(Message::Text(json!(["EOSE", req[1]]).to_string().into()))
                    .await
                    .unwrap();
                let mut closes = 0;
                while let Some(Ok(Message::Text(text))) = ws.next().await {
                    assert_eq!(
                        serde_json::from_str::<Value>(&text).unwrap(),
                        json!(["CLOSE", req[1]])
                    );
                    closes += 1;
                }
                assert_eq!(closes, 1);
            });
        }

        let config = Config::parse(args).unwrap();
        let deadline = Instant::now() + config.timeout;
        let mut rows = Vec::new();
        let selected = tokio::time::timeout(Duration::from_secs(5), async {
            let mut output = crate::output::Sync(&mut rows);
            let (resolved, _) = tokio::join!(
                resolve_at(&config, &mut output, std::future::pending(), 100, deadline),
                futures::future::join_all(peers),
            );
            resolved
        })
        .await
        .unwrap()
        .unwrap();
        assert_eq!(selected.event_id, winner.as_event().id);
        assert_eq!(selected.created_at, 100);
        assert_eq!(selected.source_indices, [1, 3]);
        assert_eq!(selected.authors, [winner_author]);
        assert_eq!(selected.deadline, deadline);

        let output = String::from_utf8(rows).unwrap();
        let terminal: Value = serde_json::from_str(output.lines().last().unwrap()).unwrap();
        assert_eq!(
            terminal,
            json!({"type":"follows-end","owner":owner,"event_id":winner.as_event().id,
                "created_at":100,"status":"ready","parts":1,"authors":1,"sources":[1,3],
                "complete":true,"at":100})
        );
    }

    #[tokio::test(start_paused = true)]
    async fn buffered_preview_eose_cannot_complete_at_the_shared_cutoff() {
        for elapsed in [999, 1000, 1001] {
            let deadline = Instant::now() + std::time::Duration::from_millis(1000);
            let mut source = Source {
                url: "ws://127.0.0.1:1".into(),
                identity: RelayIdentity::try_new("ws://127.0.0.1:1").unwrap(),
                received: 0,
                end: "pending",
                event: None,
            };
            tokio::time::advance(std::time::Duration::from_millis(elapsed)).await;
            let buffered = futures::stream::iter([Ok(RequestEvent::Eose)]);
            consume(&mut source, buffered, Filter::default(), deadline).await;
            assert_eq!(source.end, if elapsed < 1000 { "eose" } else { "deadline" });
            assert_eq!(source.received, 0);
        }
    }

    #[test]
    fn follow_keys_are_strict_ordered_bounded_and_do_not_route_hints() {
        let b = key(2).public_key().to_hex();
        let c = key(3).public_key().to_hex();
        let event = list(
            100,
            vec![
                vec![
                    "p".into(),
                    b.clone(),
                    "ws://127.0.0.1:1".into(),
                    "ignored".into(),
                ],
                vec!["p".into(), c.clone()],
                vec!["p".into(), b.clone()],
                vec!["x".into(), "short".into()],
            ],
        );
        assert_eq!(authors(&event, 100).unwrap(), [b, c]);
        for tag in [
            vec!["p".into()],
            vec!["p".into(), "short".into()],
            vec!["p".into(), "f".repeat(64)],
            vec!["p".into(), key(2).public_key().to_hex().to_uppercase()],
        ] {
            assert_eq!(authors(&list(100, vec![tag]), 100), Err("malformed-p"));
        }
        for n in [0, 1, 128, 129] {
            let tags = (2..n + 2)
                .map(|i| vec!["p".into(), key(i).public_key().to_hex()])
                .collect();
            let result = authors(&list(100, tags), 100);
            if n == 129 {
                assert_eq!(result, Err("too-many-authors"));
            } else {
                assert_eq!(result.unwrap().len(), n);
            }
        }
    }
    #[test]
    fn follow_future_cutoff_is_inclusive_and_refuses_selected_future() {
        assert!(authors(&list(1000, vec![]), 100).unwrap().is_empty());
        assert_eq!(authors(&list(1001, vec![]), 100), Err("future"));
    }
    // Append inside follows::tests only after the frozen first check completes.
    #[tokio::test(start_paused = true)]
    async fn preview_eose_ready_during_poll_cannot_win_the_cutoff() {
        use std::sync::{
            Arc, Mutex,
            atomic::{AtomicBool, AtomicUsize, Ordering},
        };
        use std::task::{Poll, Waker};
        let deadline = Instant::now() + std::time::Duration::from_secs(1);
        let ready = Arc::new(AtomicBool::new(false));
        let delivered = Arc::new(AtomicUsize::new(0));
        let wake = Arc::new(Mutex::new(None::<Waker>));
        let (start, started) = tokio::sync::oneshot::channel();
        let mut start = Some(start);
        let stream = futures::stream::poll_fn({
            let ready = ready.clone();
            let delivered = delivered.clone();
            let wake = wake.clone();
            move |cx| {
                if ready.load(Ordering::SeqCst) {
                    delivered.fetch_add(1, Ordering::SeqCst);
                    Poll::Ready(Some(Ok(RequestEvent::Eose)))
                } else {
                    *wake.lock().unwrap() = Some(cx.waker().clone());
                    if let Some(start) = start.take() {
                        start.send(()).unwrap();
                    }
                    Poll::Pending
                }
            }
        });
        let clock = tokio::spawn(async move {
            started.await.unwrap();
            ready.store(true, Ordering::SeqCst);
            tokio::time::advance(std::time::Duration::from_secs(1)).await;
            if let Some(wake) = wake.lock().unwrap().take() {
                wake.wake();
            }
        });
        let mut source = Source {
            url: "ws://127.0.0.1:1".into(),
            identity: RelayIdentity::try_new("ws://127.0.0.1:1").unwrap(),
            received: 0,
            end: "pending",
            event: None,
        };
        consume(&mut source, stream, Filter::default(), deadline).await;
        clock.await.unwrap();
        assert_eq!(
            delivered.load(Ordering::SeqCst),
            1,
            "source was ready when timeout_at polled it at cutoff"
        );
        assert_eq!(source.end, "deadline");
    }

    #[tokio::test]
    async fn preview_lag_and_pending_eof_cannot_be_successful_eose() {
        for lag in [0, 1, 2] {
            let deadline = Instant::now() + std::time::Duration::from_secs(1);
            let mut source = Source {
                url: "ws://127.0.0.1:1".into(),
                identity: RelayIdentity::try_new("ws://127.0.0.1:1").unwrap(),
                received: 0,
                end: "pending",
                event: None,
            };
            let rows = if lag != 0 {
                vec![
                    if lag == 1 {
                        Err(PooledRelayError::Lagged { missed: 1 })
                    } else {
                        Err(PooledRelayError::Relay(RelayOperationError::Lagged {
                            missed: 1,
                        }))
                    },
                    Ok(RequestEvent::Eose),
                ]
            } else {
                vec![]
            };
            consume(
                &mut source,
                futures::stream::iter(rows),
                Filter::default(),
                deadline,
            )
            .await;
            assert_eq!(source.end, if lag != 0 { "lagged" } else { "incomplete" });
        }
    }

    #[tokio::test]
    async fn preview_ready_stop_does_not_contact() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        let config = Config::parse(
            [
                "--follows-preview",
                "79be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798",
                "--relay",
                &url,
                "--timeout-ms",
                "1000",
            ]
            .map(str::to_owned),
        )
        .unwrap();
        let mut rows = Vec::new();
        let result = run(config, &mut crate::output::Sync(&mut rows), async {
            Ok(())
        })
        .await;
        assert!(result.is_err());
        let records = String::from_utf8(rows)
            .unwrap()
            .lines()
            .map(|row| serde_json::from_str::<Value>(row).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(records[1]["end"], "cancelled");
        assert_eq!(records.last().unwrap()["complete"], false);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(1), listener.accept())
                .await
                .is_err()
        );
    }

    #[test]
    fn preview_limits_preserve_source_policy_and_disable_retries() {
        for mode in [crate::ReadMode::Loopback, crate::ReadMode::Public] {
            let before = mode.pool_config();
            let actual = settings(mode);
            assert_eq!(actual.connection_config().websocket.max_message_size, 16384);
            assert_eq!(actual.connection_config().websocket.max_frame_size, 16384);
            assert_eq!(
                actual.connection_config().websocket.close_timeout,
                before.connection_config().websocket.close_timeout
            );
            assert_eq!(actual.retry_attempts(), 0);
        }
    }

    #[tokio::test]
    async fn preview_library_terminal_route_refuses_before_terminal_setup() {
        let config = Config::parse(
            [
                "--follows-preview",
                "79be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798",
                "--relay",
                "ws://127.0.0.1:1",
                "--timeout-ms",
                "1000",
            ]
            .map(str::to_owned),
        )
        .unwrap();
        let error = crate::run_tui(config, EventStore::new()).await.unwrap_err();
        assert_eq!(
            error.to_string(),
            "follow-list preview has no terminal view"
        );
    }
}
