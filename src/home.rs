//! Finite selected-author note page. No ongoing follow or profile demand.
use crate::{Config, Filter, Result, Socket, output::Output};
use applecider::{
    event::VerifiedEvent,
    relay::{
        PooledRelayError, ReadRelayFactory, RelayIdentity, RelayOperationError, RelayPool,
        RequestEvent,
    },
    store::EventStore,
    streams::Capacity,
};
use futures::{FutureExt, Stream, StreamExt, stream::FuturesUnordered};
use serde_json::json;
use std::future::Future;
use tokio::time::Instant;
const PAGE: usize = 50;
const MESSAGE_BYTES: usize = 65_536;
struct Source {
    url: String,
    identity: RelayIdentity,
    received: usize,
    rejected: usize,
    dropped: usize,
    activated: bool,
    end: &'static str,
    events: Vec<VerifiedEvent>,
}
async fn read<S>(
    source: &mut Source,
    make_request: impl Future<Output = S>,
    filter: Filter,
    deadline: Instant,
) where
    S: Stream<Item = std::result::Result<RequestEvent, applecider::client::FetchError<Socket>>>
        + Unpin,
{
    if Instant::now() >= deadline {
        source.end = "deadline";
        return;
    }
    // Construction can finish after the budget. Activation is still lazy.
    let request = make_request.await;
    consume(source, request, filter, deadline).await;
}

async fn consume(
    source: &mut Source,
    mut request: impl Stream<
        Item = std::result::Result<RequestEvent, applecider::client::FetchError<Socket>>,
    > + Unpin,
    filter: Filter,
    deadline: Instant,
) {
    loop {
        if Instant::now() >= deadline {
            source.end = "deadline";
            break;
        }
        let next = futures::future::poll_fn(|cx| {
            if !source.activated && Instant::now() >= deadline {
                return std::task::Poll::Ready(None);
            }
            source.activated = true;
            std::pin::Pin::new(&mut request).poll_next(cx)
        });
        let row = tokio::time::timeout_at(deadline, next).await;
        if Instant::now() >= deadline {
            source.end = "deadline";
            break;
        }
        match row {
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
                if source.received > PAGE {
                    source.end = "oversend";
                    break;
                }
                if !filter.matches(&event) {
                    source.rejected += 1;
                    continue;
                }
                match VerifiedEvent::try_from(event) {
                    Ok(event) => source.events.push(event),
                    Err(_) => source.rejected += 1,
                }
            }
            Ok(Some(Ok(RequestEvent::UndecodableEvent(_)))) => {
                source.received += 1;
                source.rejected += 1;
                if source.received > PAGE {
                    source.end = "oversend";
                    break;
                }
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
}
pub(crate) async fn run(
    config: Config,
    out: &mut impl Output,
    stop: impl Future<Output = Result<()>>,
) -> Result<()> {
    for (index, url) in config.relays.iter().enumerate() {
        let largest = json!({"type":"home-source","source":index,"relay":url,"received":51,"rejected":51,"verified":50,"local_activated":false,"dropped":50,"end":"incomplete","complete":false});
        if serde_json::to_vec(&largest)?.len() + 1 > 4096 {
            return Err("home source metadata exceeds output row bound".into());
        }
    }
    tokio::pin!(stop);
    let selected = match crate::follows::resolve(&config, out, &mut stop).await {
        Ok(selected) => selected,
        Err(error) if error.is::<crate::follows::IncompleteList>() => {
            crate::emit(
                out,
                json!({"type":"home-end","owner":config.author,"status":"blocked-list","complete":false,"local_activated":0,"retained":0,"ids":[]}),
            )?;
            return Err(error);
        }
        Err(error) => return Err(error),
    };
    let filter = Filter {
        authors: Some(selected.authors.clone()),
        kinds: Some(vec![1]),
        limit: Some(PAGE),
        ..Default::default()
    };
    if selected.authors.is_empty() || Instant::now() >= selected.deadline {
        let empty = selected.authors.is_empty();
        crate::emit(
            out,
            json!({"type":"home-end","owner":config.author,"list_id":selected.event_id,"status":if empty {"empty-list"}else{"deadline"},"complete":empty,"local_activated":0,"retained":0,"ids":[]}),
        )?;
        return if empty {
            Ok(())
        } else {
            Err("finite home deadline elapsed before note admission".into())
        };
    }
    crate::emit(
        out,
        json!({"type":"home-start","owner":config.author,"list_id":selected.event_id,"request":{"kinds":[1],"limit":PAGE},"author_scope":"preceding-follows-parts","authors":selected.authors.len(),"message_bytes":MESSAGE_BYTES,"max_received_per_source":PAGE,"retained_limit":PAGE*crate::MAX_RELAYS}),
    )?;
    if Instant::now() >= selected.deadline {
        crate::emit(
            out,
            json!({"type":"home-end","owner":config.author,"list_id":selected.event_id,"status":"deadline","complete":false,"local_activated":0,"retained":0,"ids":[]}),
        )?;
        return Err("finite home deadline elapsed before note admission".into());
    }
    if let Some(result) = stop.as_mut().now_or_never() {
        result?;
        crate::emit(
            out,
            json!({"type":"home-end","owner":config.author,"list_id":selected.event_id,"status":"cancelled","complete":false,"local_activated":0,"retained":0,"ids":[]}),
        )?;
        return Err("finite home cancelled".into());
    }
    let factory = if config.public_read() {
        ReadRelayFactory::public(&config.relays)?
    } else {
        ReadRelayFactory::loopback()
    };
    let pool_settings = config.mode.pool_config();
    let mut connection = pool_settings.connection_config().clone();
    connection.websocket.max_message_size = MESSAGE_BYTES;
    connection.websocket.max_frame_size = MESSAGE_BYTES;
    let (pool, network) = RelayPool::new(
        factory,
        pool_settings
            .with_connection_config(connection)
            .with_retry_attempts(0),
    )?;
    let mut sources = config
        .relays
        .iter()
        .map(|url| {
            Ok(Source {
                url: url.clone(),
                identity: RelayIdentity::try_new(url)?,
                received: 0,
                rejected: 0,
                dropped: 0,
                activated: false,
                end: "pending",
                events: Vec::new(),
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let relays = config
        .relays
        .iter()
        .map(|url| pool.relay(url))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let network = tokio::spawn(network);
    let mut workers = sources
        .iter_mut()
        .zip(relays)
        .map(|(source, relay)| {
            let filter = filter.clone();
            let query = filter.clone();
            let deadline = selected.deadline;
            let make = async move {
                relay
                    .with_retry_attempts(0)
                    .request_with_timeout(
                        vec![query],
                        deadline.saturating_duration_since(Instant::now()),
                    )
                    .activate()
            };
            read(source, make, filter, deadline)
        })
        .collect::<FuturesUnordered<_>>();
    let mut stopped = None;
    while !workers.is_empty() {
        tokio::select! {biased; result=&mut stop=>{stopped=Some(result);break;} _=workers.next()=>{}}
    }
    drop(workers);
    for source in &mut sources {
        if source.end == "pending" {
            source.end = "cancelled";
        }
    }
    pool.shutdown();
    network.await??;
    if let Some(Err(error)) = stopped {
        return Err(error);
    }
    let mut complete = sources
        .iter()
        .all(|source| source.end == "eose" && source.rejected == 0);
    let mut store = EventStore::new().with_event_capacity(Capacity::new(PAGE * crate::MAX_RELAYS)?);
    for source in &mut sources {
        for event in &source.events {
            let before = store.len();
            let result = store.insert(event.clone(), Some(source.identity.clone()), crate::now());
            if result.dropped
                || result.future_dated
                || store.len() != before + usize::from(result.stored)
            {
                source.dropped += 1;
                complete = false;
            }
        }
    }
    for (index, source) in sources.iter().enumerate() {
        crate::emit(
            out,
            json!({"type":"home-source","source":index,"relay":source.url,"received":source.received,"rejected":source.rejected,"verified":source.events.len(),"dropped":source.dropped,"local_activated":source.activated,"end":source.end,"complete":source.end=="eose"&&source.rejected==0&&source.dropped==0}),
        )?;
    }
    let mut all_filter = filter.clone();
    all_filter.limit = None;
    let retained = store.timeline(&all_filter, Capacity::new(PAGE * crate::MAX_RELAYS)?);
    for event in &retained.events {
        let raw = event.as_event();
        let witnesses = store
            .seen_on(&raw.id)
            .map(|seen| {
                sources
                    .iter()
                    .enumerate()
                    .filter(|(_, source)| seen.contains(&source.identity))
                    .map(|(index, _)| index)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        crate::emit(
            out,
            json!({"type":"home-note","id":raw.id,"author":raw.pubkey,"created_at":raw.created_at,"sources":witnesses}),
        )?;
    }
    let page = store.timeline(&filter, Capacity::new(PAGE)?);
    let ids = page
        .events
        .iter()
        .map(|event| event.as_event().id.clone())
        .collect::<Vec<_>>();
    crate::emit(
        out,
        json!({"type":"home-end","owner":config.author,"list_id":selected.event_id,"status":if complete {if ids.is_empty(){"no-notes"}else{"ready"}}else{"partial"},"complete":complete,"local_activated":sources.iter().filter(|source|source.activated).count(),"retained":store.len(),"ids":ids}),
    )?;
    if !complete {
        return Err("finite home note results incomplete".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    const OWNER: &str = "79be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798";
    fn args() -> Vec<String> {
        [
            "--home",
            OWNER,
            "--relay",
            "ws://127.0.0.1:1",
            "--timeout-ms",
            "1000",
        ]
        .map(str::to_owned)
        .to_vec()
    }
    #[test]
    fn home_refuses_other_modes_and_keeps_an_empty_store() {
        let config = Config::parse(args()).unwrap();
        assert!(config.home());
        assert!(!config.preview());
        assert!(crate::load_cache(&config).unwrap().is_empty());
        for extra in [
            vec!["--author", OWNER],
            vec!["--follows-preview", OWNER],
            vec!["--tui"],
            vec!["--cache", "never-read"],
            vec!["--checkpoint-out", "never-written"],
            vec!["--secondary-author", OWNER],
            vec!["--history-manual"],
            vec!["--reconnect-attempts", "0"],
        ] {
            let mut input = args();
            input.extend(extra.into_iter().map(str::to_owned));
            assert!(Config::parse(input).is_err());
        }
    }
    #[tokio::test]
    async fn home_ready_cancel_has_no_note_interest() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut input = args();
        input[3] = format!("ws://{}", listener.local_addr().unwrap());
        let mut bytes = Vec::new();
        let result = run(
            Config::parse(input).unwrap(),
            &mut crate::output::Sync(&mut bytes),
            async { Ok(()) },
        )
        .await;
        assert!(result.is_err());
        let rows = String::from_utf8(bytes)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(rows.last().unwrap()["type"], "home-end");
        assert_eq!(rows.last().unwrap()["local_activated"], 0);
        assert_eq!(rows.last().unwrap()["complete"], false);
        assert!(
            rows.iter()
                .all(|row| row["type"] != "home-start" && row["type"] != "home-note")
        );
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(1), listener.accept())
                .await
                .is_err()
        );
    }
    #[tokio::test]
    async fn finite_home_library_terminal_route_refuses_before_setup() {
        let error = crate::run_tui(Config::parse(args()).unwrap(), EventStore::new())
            .await
            .unwrap_err();
        assert_eq!(error.to_string(), "finite home has no terminal view");
    }
    fn source() -> Source {
        Source {
            url: "ws://127.0.0.1:1".into(),
            identity: RelayIdentity::try_new("ws://127.0.0.1:1").unwrap(),
            received: 0,
            rejected: 0,
            dropped: 0,
            activated: true,
            end: "pending",
            events: Vec::new(),
        }
    }
    #[tokio::test]
    async fn home_received_budget_counts_duplicates_before_retention() {
        let event: applecider::event::Event =
            serde_json::from_str(include_str!("../tests/fixtures/nip13.jsonl")).unwrap();
        for count in [50, 51] {
            let rows = (0..count)
                .map(|_| Ok(RequestEvent::Event(event.clone())))
                .chain(std::iter::once(Ok(RequestEvent::Eose)));
            let mut source = source();
            consume(
                &mut source,
                futures::stream::iter(rows),
                Filter::default(),
                Instant::now() + std::time::Duration::from_secs(1),
            )
            .await;
            assert_eq!(source.received, count);
            assert_eq!(source.events.len(), 50);
            assert_eq!(source.rejected, 0);
            assert_eq!(source.end, if count == 50 { "eose" } else { "oversend" });
        }
    }
    #[tokio::test]
    async fn home_lag_and_pending_eof_remain_partial() {
        for lag in [0, 1, 2] {
            let mut source = source();
            let rows = if lag == 0 {
                vec![]
            } else {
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
            };
            consume(
                &mut source,
                futures::stream::iter(rows),
                Filter::default(),
                Instant::now() + std::time::Duration::from_secs(1),
            )
            .await;
            assert_eq!(source.end, if lag == 0 { "incomplete" } else { "lagged" });
            assert_eq!(source.received, 0);
            assert!(source.events.is_empty());
        }
    }
    #[tokio::test(start_paused = true)]
    async fn home_buffered_eose_cannot_complete_at_deadline() {
        for elapsed in [999, 1000, 1001] {
            let deadline = Instant::now() + std::time::Duration::from_millis(1000);
            tokio::time::advance(std::time::Duration::from_millis(elapsed)).await;
            let mut source = source();
            consume(
                &mut source,
                futures::stream::iter([Ok(RequestEvent::Eose)]),
                Filter::default(),
                deadline,
            )
            .await;
            assert_eq!(source.end, if elapsed < 1000 { "eose" } else { "deadline" });
            assert_eq!(source.received, 0);
        }
    }
    #[tokio::test(start_paused = true)]
    async fn home_eose_ready_during_poll_cannot_win_the_cutoff() {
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
        let mut source = source();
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
    async fn home_output_delay_cannot_refresh_the_initial_admission_deadline() {
        use futures::SinkExt;
        use nostr::prelude::{EventBuilder, FinalizeEvent, Keys, Kind, Tag};
        use tokio_tungstenite::{accept_async, tungstenite::Message};
        struct HeldOutput {
            rows: Vec<serde_json::Value>,
            advanced: bool,
        }
        impl Output for HeldOutput {
            fn emit(&mut self, value: serde_json::Value) -> Result<()> {
                if value["type"] == "home-start" {
                    // Resolution and its driver joins used the real clock/IO.
                    // Only this synchronous output boundary advances virtual time.
                    tokio::time::pause();
                    let before = Instant::now();
                    let mut advance =
                        Box::pin(tokio::time::advance(std::time::Duration::from_secs(2)));
                    let mut context = std::task::Context::from_waker(std::task::Waker::noop());
                    // Apply the clock advance without blocking on its cooperative yield.
                    let _ = std::future::Future::poll(advance.as_mut(), &mut context);
                    assert!(Instant::now() >= before + std::time::Duration::from_secs(2));
                    self.advanced = true;
                }
                self.rows.push(value);
                Ok(())
            }
        }
        let owner = Keys::generate();
        let author = Keys::generate().public_key().to_hex();
        let event = serde_json::to_value(
            EventBuilder::new(Kind::ContactList, "inert")
                .tag(Tag::parse(["p", author.as_str()]).unwrap())
                .finalize(&owner)
                .unwrap(),
        )
        .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        let owner_hex = owner.public_key().to_hex();
        let expected_owner = owner_hex.clone();
        let peer = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let mut ws = accept_async(socket).await.unwrap();
            let request: serde_json::Value =
                serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
            assert_eq!(request[0], "REQ");
            assert_eq!(request.as_array().unwrap().len(), 3);
            assert_eq!(
                request[2],
                json!({"authors":[expected_owner],"kinds":[3],"limit":1})
            );
            ws.send(Message::Text(
                json!(["EVENT", request[1], event]).to_string().into(),
            ))
            .await
            .unwrap();
            ws.send(Message::Text(
                json!(["EOSE", request[1]]).to_string().into(),
            ))
            .await
            .unwrap();
            let mut closes = 0;
            while let Some(Ok(Message::Text(text))) = ws.next().await {
                assert_eq!(
                    serde_json::from_str::<serde_json::Value>(&text).unwrap(),
                    json!(["CLOSE", request[1]])
                );
                closes += 1;
            }
            (closes, listener)
        });
        let config = Config::parse([
            "--home".to_owned(),
            owner_hex,
            "--relay".into(),
            url,
            "--timeout-ms".into(),
            "1000".into(),
        ])
        .unwrap();
        let mut output = HeldOutput {
            rows: Vec::new(),
            advanced: false,
        };
        let outcome = tokio::time::timeout(
            std::time::Duration::from_secs(3),
            run(config, &mut output, std::future::pending()),
        )
        .await;
        if output.advanced {
            tokio::time::resume();
        }
        eprintln!("home delayed-output outcome={outcome:?}");
        let mut peer = peer;
        let (closes, listener) =
            match tokio::time::timeout(std::time::Duration::from_secs(3), &mut peer).await {
                Ok(receipt) => receipt.unwrap(),
                Err(_) => {
                    peer.abort();
                    let _ = peer.await;
                    panic!("home bootstrap peer did not retire");
                }
            };
        assert_eq!(closes, 1);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(1), listener.accept())
                .await
                .is_err()
        );
        assert!(output.advanced);
        assert_eq!(
            outcome.unwrap().unwrap_err().to_string(),
            "finite home deadline elapsed before note admission"
        );
        let end = output.rows.last().unwrap();
        assert_eq!(end["type"], "home-end");
        assert_eq!(end["status"], "deadline");
        assert_eq!(end["complete"], false);
        assert_eq!(end["local_activated"], 0);
        assert_eq!(end["ids"], json!([]));
        assert!(
            output
                .rows
                .iter()
                .all(|row| row["type"] != "home-source" && row["type"] != "home-note")
        );
    }
    #[tokio::test(start_paused = true)]
    async fn home_local_activation_requires_an_actual_before_deadline_poll() {
        use std::cell::Cell;
        for (before, during) in [(0, 999), (0, 1000), (0, 1001), (1000, 0)] {
            let deadline = Instant::now() + std::time::Duration::from_millis(1000);
            let mut source = source();
            source.activated = false;
            let polls = Cell::new(0);
            let constructions = Cell::new(0);
            tokio::time::advance(std::time::Duration::from_millis(before)).await;
            let poll_count = &polls;
            let construction_count = &constructions;
            let make = async move {
                construction_count.set(construction_count.get() + 1);
                tokio::time::advance(std::time::Duration::from_millis(during)).await;
                futures::stream::poll_fn(move |_| {
                    poll_count.set(poll_count.get() + 1);
                    std::task::Poll::Ready(Some(Ok(RequestEvent::Eose)))
                })
            };
            // Same entry point constructs the real SDK activation in production.
            read(&mut source, make, Filter::default(), deadline).await;
            let expected = before + during < 1000;
            assert_eq!(constructions.get(), usize::from(before < 1000));
            assert_eq!(polls.get(), usize::from(expected));
            assert_eq!(
                source.activated, expected,
                "construction cannot claim activation before an actual poll"
            );
            assert_eq!(source.end, if expected { "eose" } else { "deadline" });
        }
    }

    #[tokio::test]
    async fn home_partial_writer_failure_never_attempts_a_blocked_list_terminal() {
        struct RecoverOnce {
            bytes: Vec<u8>,
            failed: bool,
            after_failure: usize,
            flushes: usize,
        }
        impl std::io::Write for RecoverOnce {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                if self.failed {
                    self.after_failure += 1;
                } else if !self.bytes.is_empty() {
                    self.failed = true;
                    return Err(std::io::Error::other("controlled partial JSONL failure"));
                }
                self.bytes.extend_from_slice(bytes);
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                self.flushes += 1;
                Ok(())
            }
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut input = args();
        input[3] = format!("ws://{}", listener.local_addr().unwrap());
        let mut writer = RecoverOnce {
            bytes: Vec::new(),
            failed: false,
            after_failure: 0,
            flushes: 0,
        };
        let result = run(
            Config::parse(input).unwrap(),
            &mut crate::output::Sync(&mut writer),
            std::future::pending(),
        )
        .await;
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("controlled partial JSONL failure")
        );
        assert!(writer.failed);
        assert!(
            !writer.bytes.is_empty(),
            "must exercise a partial original row"
        );
        assert_eq!(
            writer.after_failure, 0,
            "a recovered writer must not receive a new terminal after an interrupted row"
        );
        assert_eq!(writer.flushes, 0);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(1), listener.accept())
                .await
                .is_err()
        );
    }
}
