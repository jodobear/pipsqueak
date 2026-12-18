use applecider_timeline::{Config, load_cache};
use futures::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    process::Stdio,
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    process::{Child, ChildStdin, ChildStdout, Command},
    time::timeout,
};
use tokio_tungstenite::{accept_async, tungstenite::Message};

const NOTE: &str = include_str!("fixtures/nip13.jsonl");
const AUTHOR: &str = "a48380f4cfcc1ad5378294fcac36439770f9c878dd880ffa94bb74ea54a6f243";
const ID: &str = "000006d8c378af1779d2feebc7603a125d99eca0ccf1085959b307f64e5dd358";
static NEXT: AtomicUsize = AtomicUsize::new(0);
struct Cache(PathBuf);
impl Cache {
    fn new(body: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "applecider-e1-{}-{}.jsonl",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::write(&path, body).unwrap();
        Self(path)
    }
}
impl Drop for Cache {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}
fn args(cache: &Cache, urls: &[String], ms: u64) -> Vec<String> {
    let mut args = vec![
        "--cache".into(),
        cache.0.to_str().unwrap().into(),
        "--author".into(),
        AUTHOR.into(),
        "--timeout-ms".into(),
        ms.to_string(),
    ];
    for url in urls {
        args.extend(["--relay".into(), url.clone()]);
    }
    args
}
struct App {
    child: Child,
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
}
impl App {
    fn start(args: &[String]) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_applecider-timeline"))
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        Self {
            input: child.stdin.take(),
            output: BufReader::new(child.stdout.take().unwrap()),
            child,
        }
    }
    async fn next(&mut self) -> Value {
        let mut line = String::new();
        let n = timeout(Duration::from_secs(3), self.output.read_line(&mut line))
            .await
            .expect("output deadline")
            .unwrap();
        assert!(n > 0, "unexpected stdout EOF");
        serde_json::from_str(&line).unwrap()
    }
    async fn finish(&mut self, send_stop: bool) -> Vec<Value> {
        if send_stop {
            self.input
                .as_mut()
                .unwrap()
                .write_all(b"stop\n")
                .await
                .unwrap();
        } else {
            self.input.take();
        }
        let mut records = Vec::new();
        loop {
            let record = self.next().await;
            let stopped = record["type"] == "stopped";
            records.push(record);
            if stopped {
                break;
            }
        }
        // Keep stdin open after stop: shutdown must not wait for EOF.
        assert!(
            timeout(Duration::from_secs(3), self.child.wait())
                .await
                .unwrap()
                .unwrap()
                .success()
        );
        let mut tail = String::new();
        self.output.read_to_string(&mut tail).await.unwrap();
        assert!(tail.is_empty(), "stopped must be final stdout record");
        records
    }
}
async fn listener() -> (TcpListener, String) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    (listener, url)
}
async fn relay(listener: TcpListener, profile: &'static str, notes: bool) {
    let (stream, _) = listener.accept().await.unwrap();
    let mut ws = accept_async(stream).await.unwrap();
    while let Some(Ok(message)) = ws.next().await {
        if let Message::Text(text) = message {
            let request: Value = serde_json::from_str(&text).unwrap();
            if request[0] != "REQ" {
                continue;
            }
            assert_eq!(request[2]["authors"], json!([AUTHOR]));
            let id = &request[1];
            if request[2]["kinds"] == json!([1]) {
                assert_eq!(request[2]["limit"], 50);
                if notes {
                    let event: Value = serde_json::from_str(NOTE).unwrap();
                    let mut tampered = event.clone();
                    tampered["content"] = json!("tampered");
                    ws.send(Message::Text(
                        json!(["EVENT", id, tampered]).to_string().into(),
                    ))
                    .await
                    .unwrap();
                    let mut unmatched = event.clone();
                    unmatched["kind"] = json!(2);
                    ws.send(Message::Text(
                        json!(["EVENT", id, unmatched]).to_string().into(),
                    ))
                    .await
                    .unwrap();
                    for _ in 0..2 {
                        ws.send(Message::Text(
                            json!(["EVENT", id, event]).to_string().into(),
                        ))
                        .await
                        .unwrap();
                    }
                }
                ws.send(Message::Text(json!(["EOSE", id]).to_string().into()))
                    .await
                    .unwrap();
            } else {
                assert_eq!(request[2]["kinds"], json!([0]));
                assert_eq!(request[2]["limit"], 1);
                match profile {
                    "eose" => ws
                        .send(Message::Text(json!(["EOSE", id]).to_string().into()))
                        .await
                        .unwrap(),
                    "closed" => ws
                        .send(Message::Text(
                            json!(["CLOSED", id, "blocked: local test"])
                                .to_string()
                                .into(),
                        ))
                        .await
                        .unwrap(),
                    "failed" => {
                        ws.close(None).await.unwrap();
                        return;
                    }
                    "slow" => {}
                    _ => panic!("unknown profile mode"),
                }
            }
        }
    }
}

#[test]
fn input_validation_and_verified_cache() {
    let cache = Cache::new(&format!("{NOTE}{NOTE}"));
    let base = args(&cache, &["ws://127.0.0.1:12345".into()], 100);
    let config = Config::parse(base.clone()).unwrap();
    let store = load_cache(&config).unwrap();
    assert_eq!(store.len(), 1);
    assert!(store.get(ID).is_some());
    for url in [
        "wss://127.0.0.1:1",
        "ws://localhost:1",
        "ws://192.0.2.1:1",
        "ws://127.1:1",
        "ws://2130706433:1",
        "ws://user@127.0.0.1:1",
        "ws://127.0.0.1/#fragment",
        "ws://[::ffff:127.0.0.1]:1",
    ] {
        assert!(
            Config::parse(args(&cache, &[url.into()], 100)).is_err(),
            "{url}"
        );
    }
    assert!(Config::parse(args(&cache, &["ws://[::1]:1".into()], 100)).is_ok());
    for bad in ["", "npub1", &"A".repeat(64)] {
        let mut input = base.clone();
        input[3] = bad.into();
        assert!(Config::parse(input).is_err());
    }
    assert!(Config::parse(args(&cache, &["ws://127.0.0.1:1".into()], 0)).is_err());
    assert!(Config::parse(args(&cache, &[], 100)).is_err());
    assert!(
        Config::parse(args(
            &cache,
            &["ws://127.0.0.1:1".into(), "ws://127.0.0.1:1/".into()],
            100
        ))
        .is_err()
    );
    let mut other_args = base;
    other_args[3] = "0".repeat(64);
    let other = Config::parse(other_args).unwrap();
    assert!(load_cache(&other).unwrap().is_empty());
}

#[tokio::test]
async fn invalid_cache_never_contacts_relay() {
    let (listener, url) = listener().await;
    for body in [
        "{broken".to_string(),
        NOTE.replace("mining", "tampered"),
        format!("{NOTE}\n"),
    ] {
        let cache = Cache::new(&body);
        let output = Command::new(env!("CARGO_BIN_EXE_applecider-timeline"))
            .args(args(&cache, std::slice::from_ref(&url), 100))
            .output()
            .await
            .unwrap();
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        assert!(!output.stderr.is_empty());
        assert!(
            timeout(Duration::from_millis(20), listener.accept())
                .await
                .is_err()
        );
    }
}

#[tokio::test]
async fn cache_snapshot_flushes_before_network_and_eof_stops() {
    let (listener, url) = listener().await;
    let cache = Cache::new(&format!("{NOTE}{NOTE}"));
    let mut app = App::start(&args(&cache, &[url], 1000));
    let first = app.next().await;
    assert_eq!(first, json!({"type":"snapshot","phase":"cache","ids":[ID]}));
    // No handshake response. EOF must cancel an active connection promptly.
    let _ = listener.accept().await.unwrap();
    app.finish(false).await;
}

#[tokio::test]
async fn fast_live_and_profile_progress_while_sibling_slow() {
    let (fast, fast_url) = listener().await;
    let (slow, slow_url) = listener().await;
    let fast_task = tokio::spawn(relay(fast, "eose", true));
    let slow_task = tokio::spawn(relay(slow, "slow", false));
    let cache = Cache::new("");
    let mut app = App::start(&args(&cache, &[fast_url.clone(), slow_url.clone()], 5000));
    assert_eq!(
        app.next().await,
        json!({"type":"snapshot","phase":"cache","ids":[]})
    );
    let (mut snapshot, mut profile, mut verified) = (false, false, false);
    while !snapshot || !profile || !verified {
        let record = app.next().await;
        if record["type"] == "snapshot" {
            assert_eq!(record["ids"], json!([ID]));
            snapshot = true;
        }
        if record["type"] == "live" && record["accepted"] == 2 {
            assert_eq!(record["invalid"], 1);
            assert_eq!(record["unmatched"], 1);
            verified = true;
        }
        if record["type"] == "profile" {
            assert_eq!(record["relay"], fast_url);
            assert_eq!(record["end"], "eose");
            profile = true;
        }
    }
    let final_records = app.finish(true).await;
    assert!(
        final_records
            .iter()
            .any(|r| r["type"] == "profile" && r["relay"] == slow_url && r["end"] == "interrupted")
    );
    assert!(!final_records.iter().any(|r| r["type"] == "snapshot"));
    fast_task.await.unwrap();
    slow_task.await.unwrap();
}

#[tokio::test]
async fn profile_end_reasons_remain_distinct() {
    for (mode, end) in [
        ("eose", "eose"),
        ("closed", "closed"),
        ("slow", "timeout"),
        ("failed", "failed"),
    ] {
        let (listener, url) = listener().await;
        let task = tokio::spawn(relay(listener, mode, false));
        let cache = Cache::new("");
        let mut app = App::start(&args(&cache, &[url], 300));
        app.next().await;
        loop {
            let r = app.next().await;
            if r["type"] == "profile" {
                assert_eq!(r["end"], end, "{r}");
                break;
            }
        }
        app.finish(true).await;
        task.await.unwrap();
    }
}

#[tokio::test]
async fn redirects_are_not_followed() {
    let (redirect, url) = listener().await;
    let (destination, destination_url) = listener().await;
    let task = tokio::spawn(async move {
        let (mut stream, _) = redirect.accept().await.unwrap();
        let mut request = [0; 4096];
        let _ = stream.read(&mut request).await.unwrap();
        stream
            .write_all(
                format!(
                    "HTTP/1.1 302 Found\r\nLocation: {destination_url}\r\nContent-Length: 0\r\n\r\n"
                )
                .as_bytes(),
            )
            .await
            .unwrap();
    });
    let cache = Cache::new("");
    let mut app = App::start(&args(&cache, &[url], 1000));
    loop {
        let r = app.next().await;
        if r["type"] == "profile" {
            assert_eq!(r["end"], "failed");
            break;
        }
    }
    app.finish(true).await;
    task.await.unwrap();
    assert!(
        timeout(Duration::from_millis(20), destination.accept())
            .await
            .is_err()
    );
}

fn signed_notes(count: usize) -> (String, Vec<Value>) {
    use nostr::prelude::*;
    let keys = Keys::generate();
    let rows = (0..count)
        .map(|i| {
            serde_json::to_value(
                EventBuilder::new(Kind::TextNote, format!("test {i}"))
                    .custom_created_at(Timestamp::from_secs(100))
                    .finalize(&keys)
                    .unwrap(),
            )
            .unwrap()
        })
        .collect();
    (keys.public_key().to_hex(), rows)
}

#[tokio::test]
async fn cache_ties_over_fifty_deduplicate_boundary() {
    let (author, mut rows) = signed_notes(65);
    rows.sort_by_key(|r| r["id"].as_str().unwrap().to_owned());
    let body: String = rows
        .iter()
        .rev()
        .chain([&rows[49], &rows[50]])
        .map(|r| format!("{r}\n"))
        .collect();
    let cache = Cache::new(&body);
    let (listener, url) = listener().await;
    let mut input = args(&cache, &[url], 100);
    input[3] = author;
    let mut app = App::start(&input);
    let expected: Vec<_> = rows.iter().take(50).map(|r| r["id"].clone()).collect();
    assert_eq!(app.next().await["ids"], json!(expected));
    let _ = listener.accept().await.unwrap();
    app.finish(false).await;
}

#[tokio::test]
async fn malformed_and_new_note_after_live_eose() {
    let (author, rows) = signed_notes(1);
    let expected = rows[0]["id"].clone();
    let (listener, url) = listener().await;
    let task = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut ws = accept_async(stream).await.unwrap();
        while let Some(Ok(Message::Text(text))) = ws.next().await {
            let r: Value = serde_json::from_str(&text).unwrap();
            if r[0] != "REQ" {
                continue;
            }
            ws.send(Message::Text(json!(["EOSE", r[1]]).to_string().into()))
                .await
                .unwrap();
            if r[2]["kinds"] == json!([1]) {
                ws.send(Message::Text(
                    json!(["EVENT", r[1], {"bad":true}]).to_string().into(),
                ))
                .await
                .unwrap();
                ws.send(Message::Text(
                    json!(["EVENT", r[1], rows[0]]).to_string().into(),
                ))
                .await
                .unwrap();
            }
        }
    });
    let cache = Cache::new("");
    let mut input = args(&cache, &[url], 1000);
    input[3] = author;
    let mut app = App::start(&input);
    let (mut visible, mut counted) = (false, false);
    while !visible || !counted {
        let r = app.next().await;
        if r["type"] == "snapshot" && r["phase"] == "live" {
            assert_eq!(r["ids"], json!([expected]));
            visible = true;
        }
        if r["type"] == "live" && r["accepted"] == 1 {
            assert_eq!(r["undecodable"], 1);
            counted = true;
        }
    }
    app.finish(true).await;
    task.await.unwrap();
}

