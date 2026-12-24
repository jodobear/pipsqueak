use futures::{SinkExt, StreamExt};
use pipsqueak::{Config, load_cache};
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
    time::{timeout, timeout_at},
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
// Harness limits are independent of the application's history/request deadlines.
// One acquisition phase cannot extend its deadline by producing unrelated rows.
const OUTPUT_BYTES: usize = 4 * 1024 * 1024;
const OUTPUT_RECORDS: usize = 8192;
const OUTPUT_LINE: usize = 256 * 1024;
struct Output<R> {
    reader: BufReader<R>,
    deadline: tokio::time::Instant,
    bytes_left: usize,
    records_left: usize,
}
impl<R: tokio::io::AsyncRead + Unpin> Output<R> {
    fn new(reader: R) -> Self {
        Self {
            reader: BufReader::new(reader),
            deadline: tokio::time::Instant::now() + Duration::from_secs(15),
            bytes_left: OUTPUT_BYTES,
            records_left: OUTPUT_RECORDS,
        }
    }
    async fn next(&mut self) -> Result<Value, String> {
        if tokio::time::Instant::now() >= self.deadline {
            return Err("output phase deadline".into());
        }
        if self.records_left == 0 {
            return Err("output record budget".into());
        }
        if self.bytes_left == 0 {
            return Err("output byte budget".into());
        }
        let mut line = Vec::new();
        let limit = OUTPUT_LINE.min(self.bytes_left);
        let deadline = self
            .deadline
            .min(tokio::time::Instant::now() + Duration::from_secs(3));
        let n = timeout_at(
            deadline,
            (&mut self.reader)
                .take(limit as u64 + 1)
                .read_until(b'\n', &mut line),
        )
        .await
        .map_err(|_| "output deadline")?
        .map_err(|e| e.to_string())?;
        if n > self.bytes_left {
            return Err("output byte budget".into());
        }
        if n > OUTPUT_LINE {
            return Err("output line budget".into());
        }
        if n == 0 {
            return Err("unexpected stdout EOF".into());
        }
        if line.last() != Some(&b'\n') {
            return Err("unterminated stdout record".into());
        }
        self.bytes_left -= n;
        self.records_left -= 1;
        serde_json::from_slice(&line).map_err(|e| e.to_string())
    }
    async fn until(&mut self, kind: &str) -> Result<Vec<Value>, String> {
        let mut records = Vec::new();
        loop {
            let record = self.next().await?;
            let done = record["type"] == kind;
            records.push(record);
            if done {
                return Ok(records);
            }
        }
    }
}
struct App<R = ChildStdout> {
    child: Child,
    input: Option<ChildStdin>,
    output: Output<R>,
}
impl App {
    fn start(args: &[String]) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_pipsqueak"));
        command.args(args);
        Self::spawn(command)
    }
    fn spawn(mut command: Command) -> Self {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        Self {
            input: child.stdin.take(),
            output: Output::new(child.stdout.take().unwrap()),
            child,
        }
    }
}
impl<R: tokio::io::AsyncRead + Unpin> App<R> {
    async fn reap_failure(&mut self) -> Result<(), String> {
        self.input.take();
        let kill = self.child.start_kill();
        let wait = timeout(Duration::from_secs(3), self.child.wait()).await;
        kill.map_err(|e| e.to_string())?;
        wait.map_err(|_| "child reap deadline")?
            .map_err(|e| e.to_string())?;
        Ok(())
    }
    async fn observe_failure(
        &mut self,
        phase: &str,
        caller: &str,
        mut diagnostic: Vec<u8>,
    ) -> String {
        // Sample before closing stdin or killing the child can change its status.
        let pid = self.child.id();
        let status = self.child.try_wait();
        // Tokio's child pipe is nonblocking. Read only bytes already available,
        // including any prefix consumed by a finite operation.
        let stderr_state = if let Some(stderr) = &self.child.stderr {
            let mut buf = [0; 512];
            loop {
                let capacity = buf.len().min(4097 - diagnostic.len());
                if capacity == 0 {
                    break "budget";
                }
                match rustix::io::read(stderr, &mut buf[..capacity]) {
                    Ok(0) => break "eof",
                    Ok(n) => diagnostic.extend_from_slice(&buf[..n]),
                    Err(rustix::io::Errno::AGAIN) => break "pending",
                    Err(e) => {
                        eprintln!("finish child pid={pid:?} stderr_read_error={e}");
                        break "read-error";
                    }
                }
            }
        } else {
            "missing"
        };
        let stderr = String::from_utf8_lossy(&diagnostic);
        eprintln!(
            "finish before_cleanup phase={phase} pid={pid:?} caller_error={caller:?} child_status={status:?} stderr_state={stderr_state} stderr={stderr:?}"
        );
        let cleanup = self.reap_failure().await;
        let reaped = self.child.try_wait();
        eprintln!(
            "finish after_cleanup phase={phase} pid={pid:?} cleanup={cleanup:?} reaped={reaped:?}"
        );
        format!(
            "{caller}; phase={phase}; child_status={status:?}; stderr_state={stderr_state}; stderr={stderr:?}; cleanup={cleanup:?}; reaped={reaped:?}"
        )
    }
    async fn try_next(&mut self) -> Result<Value, String> {
        match self.output.next().await {
            Ok(record) => Ok(record),
            Err(error) => Err(self.observe_failure("receive", &error, Vec::new()).await),
        }
    }
    async fn next(&mut self) -> Value {
        self.try_next().await.unwrap()
    }
    async fn try_finish(&mut self, send_stop: bool) -> Result<Vec<Value>, String> {
        self.try_finish_with_exit_timeout(send_stop, Duration::from_secs(3))
            .await
    }
    async fn try_finish_with_exit_timeout(
        &mut self,
        send_stop: bool,
        exit_timeout: Duration,
    ) -> Result<Vec<Value>, String> {
        self.try_finish_observed(
            send_stop,
            exit_timeout,
            if send_stop {
                "finish/stop"
            } else {
                "finish/EOF"
            },
        )
        .await
    }
    async fn try_finish_observed(
        &mut self,
        send_stop: bool,
        exit_timeout: Duration,
        phase: &str,
    ) -> Result<Vec<Value>, String> {
        // One deadline includes stop write, stopped acquisition, exit and stdout EOF.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        self.output.deadline = deadline;
        self.output.bytes_left = OUTPUT_BYTES;
        self.output.records_left = OUTPUT_RECORDS;
        let result = timeout_at(deadline, async {
            if send_stop {
                self.input
                    .as_mut()
                    .ok_or("missing stdin")?
                    .write_all(b"stop\n")
                    .await
                    .map_err(|e| e.to_string())?;
            } else {
                self.input.take();
            }
            let records = self.output.until("stopped").await?;
            // Keep stdin open after stop: shutdown must not wait for EOF.
            let status = timeout(exit_timeout, self.child.wait())
                .await
                .map_err(|_| "finish deadline")?
                .map_err(|e| e.to_string())?;
            if !status.success() {
                return Err(format!("child failed: {status}"));
            }
            // One byte suffices to reject any output after stopped. No unbounded tail.
            let mut tail = [0];
            if self
                .output
                .reader
                .read(&mut tail)
                .await
                .map_err(|e| e.to_string())?
                != 0
            {
                return Err("stopped must be final stdout record".into());
            }
            Ok(records)
        })
        .await
        .unwrap_or_else(|_| Err("finish deadline".into()));
        match result {
            Ok(records) => Ok(records),
            Err(error) => Err(self.observe_failure(phase, &error, Vec::new()).await),
        }
    }
    async fn finish(&mut self, send_stop: bool) -> Vec<Value> {
        self.try_finish(send_stop).await.unwrap()
    }
}

#[tokio::test]
async fn checkpoint_failure_observer_preserves_eof_child_diagnostic_and_phase() {
    let mut command = Command::new("/bin/sh");
    command.args([
        "-c",
        "printf 'controlled checkpoint diagnostic\\n' >&2; exit 23",
    ]);
    let mut app = App::spawn(command);
    // Synchronize on real exit. Do not guess when stderr became available.
    let status = timeout(Duration::from_secs(3), app.child.wait())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(status.code(), Some(23));
    let error = app
        .try_finish_observed(false, Duration::from_secs(3), "controlled/EOF")
        .await
        .unwrap_err();
    assert!(error.starts_with("unexpected stdout EOF;"), "{error}");
    assert!(error.contains("phase=controlled/EOF"), "{error}");
    assert!(error.contains("child_status=Ok(Some("), "{error}");
    assert!(error.contains("stderr_state=eof"), "{error}");
    assert!(
        error.contains("controlled checkpoint diagnostic"),
        "{error}"
    );
    assert!(error.contains("cleanup=Ok(())"), "{error}");
    assert_eq!(app.child.try_wait().unwrap().unwrap().code(), Some(23));
    assert!(app.input.is_none());
}

#[tokio::test]
async fn failure_observer_reaps_live_child_and_releases_listener() {
    use std::os::{fd::OwnedFd, unix::process::ExitStatusExt};
    use tokio::net::TcpStream;

    let socket = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = socket.local_addr().unwrap();
    // Only the child owns the listener. EOF on stdout precedes its exit.
    let mut child = Command::new("/bin/sh")
        .args(["-c", "printf 'still running' >&2; exec 1>&-; exec sleep 30"])
        .stdin(Stdio::from(OwnedFd::from(socket)))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut app = App {
        input: None,
        output: Output::new(child.stdout.take().unwrap()),
        child,
    };
    let connect = || timeout(Duration::from_secs(1), TcpStream::connect(addr));
    drop(connect().await.unwrap().unwrap());
    let error = app.try_next().await.unwrap_err();
    assert!(app.child.id().is_none());
    let status = app.child.try_wait().unwrap().unwrap();
    assert_eq!(status.signal(), Some(9));
    assert_eq!(
        connect().await.unwrap().unwrap_err().kind(),
        std::io::ErrorKind::ConnectionRefused
    );
    assert!(
        error.starts_with("unexpected stdout EOF; phase=receive;"),
        "{error}"
    );
    assert!(error.contains("child_status=Ok(None)"), "{error}");
    assert!(error.contains("stderr_state=pending"), "{error}");
    assert!(error.contains("still running"), "{error}");
    assert!(error.contains("cleanup=Ok(())"), "{error}");
    assert!(
        error.contains(&format!("reaped=Ok(Some({status:?}))")),
        "{error}"
    );
}

#[tokio::test]
async fn failure_observer_records_plain_finish_and_finite_tail() {
    for phase in ["finish/EOF", "follows-end"] {
        let mut command = Command::new("/bin/sh");
        command.args([
            "-c",
            r#"printf '%s\n' '{"type":"follows-end"}' '{}'; printf 'known error' >&2; exit 23"#,
        ]);
        let mut app = App::spawn(command);
        let status = timeout(Duration::from_secs(3), app.child.wait())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(status.code(), Some(23));
        let (error, caller) = if phase == "finish/EOF" {
            (
                app.try_finish(false).await.unwrap_err(),
                "unexpected stdout EOF",
            )
        } else {
            (
                app.finish_preview().await.unwrap_err(),
                "preview terminal must be final",
            )
        };
        assert!(
            error.starts_with(&format!("{caller}; phase={phase};")),
            "{error}"
        );
        assert!(
            error.contains(&format!("child_status=Ok(Some({status:?}))")),
            "{error}"
        );
        assert!(error.contains("stderr_state=eof"), "{error}");
        assert!(error.contains("known error"), "{error}");
        assert!(error.contains("cleanup=Ok(())"), "{error}");
        assert!(
            error.contains(&format!("reaped=Ok(Some({status:?}))")),
            "{error}"
        );
    }
}

#[tokio::test]
async fn harness_record_and_byte_budgets_reject_wrong_records() {
    let wrong = b"{\"type\":\"wrong\"}\n";
    let body = wrong.repeat(16);
    for records in [true, false] {
        let mut output = Output::new(body.as_slice());
        if records {
            output.records_left = 3;
        } else {
            output.bytes_left = wrong.len() * 3;
        }
        let error = output.until("history-end").await.unwrap_err();
        assert_eq!(
            error,
            if records {
                "output record budget"
            } else {
                "output byte budget"
            }
        );
    }
    let body = vec![b'x'; OUTPUT_LINE + 1];
    let mut output = Output::new(body.as_slice());
    assert_eq!(output.next().await.unwrap_err(), "output line budget");
}

#[tokio::test(start_paused = true)]
async fn harness_absolute_deadline_survives_continuous_wrong_records() {
    let wrong = b"{\"type\":\"wrong\"}\n";
    let body = wrong.repeat(16);
    let mut output = Output::new(body.as_slice());
    output.deadline = tokio::time::Instant::now() + Duration::from_secs(1);
    for _ in 0..4 {
        assert_eq!(output.next().await.unwrap()["type"], "wrong");
        tokio::time::advance(Duration::from_millis(250)).await;
    }
    assert_eq!(output.next().await.unwrap_err(), "output phase deadline");
}

#[tokio::test]
async fn harness_valid_history_and_finish_reap_child() {
    let mut command = Command::new("/bin/sh");
    command.args(["-c", "printf '%s\n' '{\"type\":\"history-end\"}'; IFS= read -r stop && [ \"$stop\" = stop ] || exit 7; printf '%s\n' '{\"type\":\"stopped\"}'"]);
    let mut app = App::spawn(command);
    assert_eq!(app.next().await["type"], "history-end");
    assert_eq!(
        app.try_finish(true).await.unwrap().last().unwrap()["type"],
        "stopped"
    );
    assert!(app.child.id().is_none(), "valid child must be reaped");
}

#[tokio::test]
async fn failure_observer_bounds_finite_stderr() {
    let mut command = Command::new("/bin/sh");
    command.args([
        "-c",
        r#"printf '%s\n' '{"type":"follows-end"}'; printf '%04100d' 0 >&2"#,
    ]);
    let mut app = App::spawn(command);
    let error = app.finish_preview().await.unwrap_err();
    assert!(
        error.starts_with("preview diagnostic budget; phase=follows-end;"),
        "{error}"
    );
    assert!(error.contains("stderr_state=budget"), "{error}");
    assert!(
        error.contains(&format!("stderr={:?};", "0".repeat(4097))),
        "{error}"
    );
    assert!(app.child.id().is_none());
}

fn assert_harness_error(error: String, caller: &str, phase: &str) {
    let (actual, detail) = error.split_once("; phase=").unwrap();
    assert_eq!(actual, caller);
    assert!(detail.starts_with(&format!("{phase};")), "{error}");
    assert!(detail.contains("cleanup=Ok(())"), "{error}");
    assert!(detail.contains("reaped=Ok(Some("), "{error}");
}

#[tokio::test]
async fn harness_wrong_records_reap_on_acquisition_and_finish_failure() {
    for finish in [false, true] {
        let mut command = Command::new("/bin/sh");
        command.args([
            "-c",
            "while :; do printf '%s\n' '{\"type\":\"wrong\"}'; done",
        ]);
        let mut app = App::spawn(command);
        if finish {
            // Finish uses its fixed record budget, independent of acquisition.
            assert_harness_error(
                app.try_finish(true).await.unwrap_err(),
                "output record budget",
                "finish/stop",
            );
        } else {
            app.output.records_left = 3;
            for _ in 0..3 {
                app.try_next().await.unwrap();
            }
            assert_harness_error(
                app.try_next().await.unwrap_err(),
                "output record budget",
                "receive",
            );
        }
        assert!(app.child.id().is_none(), "failed child must be reaped");
    }
}

#[tokio::test]
async fn harness_finish_rejects_tail_and_nonzero_exit() {
    for script in [
        "IFS= read -r stop && [ \"$stop\" = stop ] || exit 7; printf '%s\n' '{\"type\":\"stopped\"}' extra",
        "IFS= read -r stop && [ \"$stop\" = stop ] || exit 7; printf '%s\n' '{\"type\":\"stopped\"}'; exit 7",
    ] {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", script]);
        let mut app = App::spawn(command);
        assert!(app.try_finish(true).await.is_err());
        assert!(app.child.id().is_none());
    }
}

#[tokio::test(start_paused = true)]
async fn harness_stalled_record_keeps_per_read_deadline() {
    let (_writer, reader) = tokio::io::duplex(64);
    let mut output = Output::new(reader);
    let start = tokio::time::Instant::now();
    assert_eq!(output.next().await.unwrap_err(), "output deadline");
    assert_eq!(start.elapsed(), Duration::from_secs(3));
}

#[tokio::test]
async fn harness_finish_deadline_reaps_child_waiting_for_more_stdin() {
    let mut command = Command::new("/bin/sh");
    command.args([
        "-c",
        "IFS= read -r stop && [ \"$stop\" = stop ] || exit 7; printf '%s\n' '{\"type\":\"stopped\"}'; read -r again",
    ]);
    let mut app = App::spawn(command);
    assert_harness_error(
        app.try_finish(true).await.unwrap_err(),
        "finish deadline",
        "finish/stop",
    );
    assert!(app.child.id().is_none());
}

#[tokio::test]
async fn harness_missing_terminal_and_unterminated_record_fail() {
    let mut output = Output::new(&b"{\"type\":\"wrong\"}\n"[..]);
    assert_eq!(
        output.until("history-end").await.unwrap_err(),
        "unexpected stdout EOF"
    );
    let mut output = Output::new(&b"{\"type\":\"history-end\"}"[..]);
    assert_eq!(
        output.next().await.unwrap_err(),
        "unterminated stdout record"
    );
}

// Exercise the same OS pipe adapter used by the raw pressure cases.
#[tokio::test]
async fn harness_pipe_adapter_stall_wrong_records_and_valid_finish() {
    for mode in ["stall", "wrong", "valid"] {
        let script = match mode {
            "stall" => "read -r stop",
            "wrong" => "while :; do printf '%s\n' '{\"type\":\"wrong\"}'; done",
            _ => {
                "printf '%s\n' '{\"type\":\"history-end\"}'; IFS= read -r stop && [ \"$stop\" = stop ] || exit 7; printf '%s\n' '{\"type\":\"stopped\"}'"
            }
        };
        let (reader, writer) = std::io::pipe().unwrap();
        let receiver = tokio::net::unix::pipe::Receiver::from_owned_fd(reader.into()).unwrap();
        let mut child = Command::new("/bin/sh")
            .args(["-c", script])
            .stdin(Stdio::piped())
            .stdout(Stdio::from(writer))
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let mut app = App {
            input: child.stdin.take(),
            child,
            output: Output::new(receiver),
        };
        if mode == "stall" {
            app.output.deadline = tokio::time::Instant::now() + Duration::from_millis(50);
            assert_harness_error(
                app.try_next().await.unwrap_err(),
                "output deadline",
                "receive",
            );
        } else if mode == "wrong" {
            app.output.records_left = 3;
            for _ in 0..3 {
                assert_eq!(app.try_next().await.unwrap()["type"], "wrong");
            }
            assert_harness_error(
                app.try_next().await.unwrap_err(),
                "output record budget",
                "receive",
            );
        } else {
            assert_eq!(app.next().await["type"], "history-end");
            app.try_finish_with_exit_timeout(true, Duration::from_secs(1))
                .await
                .unwrap();
        }
        assert!(app.child.id().is_none(), "{mode}: child must be reaped");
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

fn public_args() -> Vec<String> {
    [
        "--author",
        AUTHOR,
        "--timeout-ms",
        "2000",
        "--public-read",
        "wss://relay.example.org/",
    ]
    .map(str::to_owned)
    .to_vec()
}

#[test]
fn public_read_requires_explicit_isolated_destinations() {
    let base = public_args();
    assert!(Config::parse(base.clone()).is_ok());
    for (flag, value) in [
        ("--relay", "ws://127.0.0.1:12345/"),
        ("--cache", "cache"),
        ("--checkpoint-in", "state"),
        ("--checkpoint-out", "output"),
        ("--reconnect-attempts", "1"),
        ("--public-read", "wss://relay.example.org/"),
        ("--public-read", "ws://127.0.0.1:12345/"),
        ("--public-read", "wss://127.0.0.1/"),
        ("--public-read", "wss://user:pass@relay.example.org/"),
        ("--public-read", "wss://relay.example.org/?secret"),
    ] {
        let mut input = base.clone();
        input.extend([flag.into(), value.into()]);
        assert!(Config::parse(input).is_err(), "{flag} {value}");
    }
    let mut mixed = vec!["--relay".into(), "ws://127.0.0.1:12345/".into()];
    mixed.extend(base.clone());
    assert!(Config::parse(mixed).is_err());
    for draft in [
        &["--draft-author", AUTHOR][..],
        &["--draft-out", "out"],
        &["--draft-author", AUTHOR, "--draft-out", "out"],
    ] {
        let mut save = base.clone();
        save.push("--tui".into());
        save.extend(draft.iter().map(|arg| arg.to_string()));
        assert!(
            Config::parse(save)
                .unwrap_err()
                .to_string()
                .contains("--public-read")
        );
    }
    let cache = Cache::new(NOTE);
    assert!(Config::parse(args(&cache, &["wss://relay.example.org/".into()], 100)).is_err());
    let mut single = base;
    for n in 2..=9 {
        single.extend([
            "--public-read".into(),
            format!("wss://relay{n}.example.org/"),
        ]);
        assert_eq!(Config::parse(single.clone()).is_ok(), n <= 8);
    }
}

#[test]
fn public_read_history_repair_only_targets_an_explicit_secondary_relay() {
    let mut input = public_args();
    input.extend(
        [
            "--tui",
            "--history-manual",
            "--public-read",
            "wss://second.example.org/",
            "--history-since",
            "1",
            "--history-until",
            "10",
            "--history-page-size",
            "2",
            "--history-requests",
            "2",
            "--history-deadline-ms",
            "1000",
            "--repair-relay",
            "wss://second.example.org/",
        ]
        .map(str::to_owned),
    );
    assert!(Config::parse(input.clone()).unwrap().tui());
    for denied in [
        "wss://relay.example.org/",
        "wss://other.example.org/",
        "ws://127.0.0.1:7777/",
    ] {
        *input.last_mut().unwrap() = denied.into();
        assert!(Config::parse(input.clone()).is_err(), "{denied}");
    }
}

#[tokio::test]
async fn public_read_discards_injected_cache_before_first_snapshot() {
    let cache = Cache::new(NOTE);
    let local = Config::parse(args(&cache, &["ws://127.0.0.1:1/".into()], 100)).unwrap();
    for (config, expected) in [
        (Config::parse(public_args()).unwrap(), json!([])),
        (
            Config::parse(args(&cache, &["ws://127.0.0.1:1/".into()], 100)).unwrap(),
            json!([ID]),
        ),
    ] {
        let injected = load_cache(&local).unwrap();
        assert!(injected.get(ID).is_some());
        let mut bytes = Vec::new();
        let (_, mut changes) = injected.changes();
        // Ready stop wins at the initial snapshot gate before any network demand.
        pipsqueak::run(config, injected, &mut bytes, async {
            use futures::FutureExt;
            let retired = matches!(changes.next().now_or_never(), Some(None));
            assert_eq!(retired, expected == json!([]), "injected store lifetime");
            Ok(())
        })
        .await
        .unwrap();
        let records: Vec<Value> = serde_json::Deserializer::from_slice(&bytes)
            .into_iter()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(
            records,
            [
                json!({"type":"snapshot","phase":"cache","ids":expected}),
                json!({"type":"stopped"})
            ]
        );
    }
    let fresh = load_cache(&Config::parse(public_args()).unwrap()).unwrap();
    assert!(fresh.is_empty());
    assert_eq!(fresh.revision(), 0);
}

#[test]
fn public_read_help_names_grants_and_stop_controls() {
    for flag in ["--help", "-h"] {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_pipsqueak"))
            .arg(flag)
            .output()
            .unwrap();
        assert!(output.status.success());
        assert!(output.stderr.is_empty());
        let help = String::from_utf8(output.stdout).unwrap();
        assert!(help.starts_with("pipsqueak --author "));
        for text in [
            "--public-read wss://",
            "--relay ws://",
            "--cache",
            "--tui",
            "stop",
            "q",
            "AUTH",
        ] {
            assert!(help.contains(text), "{text}");
        }
    }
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
        let output = Command::new(env!("CARGO_BIN_EXE_pipsqueak"))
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

async fn redirect_request<R: tokio::io::AsyncRead + Unpin>(reader: &mut R) -> Result<(), String> {
    let mut request = Vec::new();
    while !request.ends_with(b"\r\n\r\n") {
        if request.len() == 4096 {
            return Err("redirect request exceeds 4096 bytes".into());
        }
        let byte = reader
            .read_u8()
            .await
            .map_err(|e| format!("redirect request: {e}"))?;
        request.push(byte);
    }
    let request = String::from_utf8(request).map_err(|e| e.to_string())?;
    if !request.starts_with("GET / HTTP/1.1\r\n")
        || !request
            .to_ascii_lowercase()
            .contains("\r\nupgrade: websocket\r\n")
    {
        return Err(format!("unexpected redirect request: {request:?}"));
    }
    Ok(())
}

struct RedirectPeer {
    url: String,
    destination: TcpListener,
    contacts: std::sync::Arc<AtomicUsize>,
    writes: std::sync::Arc<AtomicUsize>,
    stop: tokio::sync::oneshot::Sender<()>,
    task: tokio::task::JoinHandle<Result<(), String>>,
}
impl RedirectPeer {
    async fn start() -> Self {
        let (redirect, url) = listener().await;
        let (destination, destination_url) = listener().await;
        let contacts = std::sync::Arc::new(AtomicUsize::new(0));
        let writes = std::sync::Arc::new(AtomicUsize::new(0));
        let (stop, mut stopped) = tokio::sync::oneshot::channel();
        let (accepted, written) = (contacts.clone(), writes.clone());
        let start = std::time::Instant::now();
        let task = tokio::spawn(async move {
            loop {
                let (socket, _) = tokio::select! {
                    biased;
                    _ = &mut stopped => return Ok(()),
                    result = redirect.accept() => result.map_err(|e| e.to_string())?,
                };
                let number = accepted.fetch_add(1, Ordering::SeqCst) + 1;
                eprintln!("redirect accept {number} at {:?}", start.elapsed());
                let reply = async {
                    let mut socket = BufReader::new(socket);
                    redirect_request(&mut socket).await?;
                    eprintln!("redirect full request {number} at {:?}", start.elapsed());
                    socket.get_mut().write_all(format!(
                        "HTTP/1.1 302 Found\r\nLocation: {destination_url}\r\nContent-Length: 0\r\n\r\n"
                    ).as_bytes()).await.map_err(|e| e.to_string())?;
                    written.fetch_add(1, Ordering::SeqCst);
                    eprintln!("redirect 302 written {number} at {:?}", start.elapsed());
                    Ok::<(), String>(())
                };
                tokio::select! {
                    biased;
                    _ = &mut stopped => return Ok(()),
                    result = timeout(Duration::from_secs(3), reply) => {
                        result.map_err(|_| "redirect peer IO deadline".to_string())??;
                    }
                }
            }
        });
        Self {
            url,
            destination,
            contacts,
            writes,
            stop,
            task,
        }
    }
    async fn finish(self) -> (usize, usize) {
        let _ = self.stop.send(());
        let peer = self.task.await;
        let destination_contact = timeout(Duration::from_millis(20), self.destination.accept())
            .await
            .is_ok();
        eprintln!("redirect cleanup: peer={peer:?}, destination_contact={destination_contact}");
        peer.unwrap().unwrap();
        assert!(!destination_contact, "redirect destination contacted");
        (
            self.contacts.load(Ordering::SeqCst),
            self.writes.load(Ordering::SeqCst),
        )
    }
}

fn is_302_failure<E>(
    end: &Option<
        applecider::client::FetchEnd<
            applecider::relay::PooledRelayError<applecider::relay::RelayOperationError<E>>,
        >,
    >,
) -> bool {
    use applecider::{
        client::FetchEnd,
        relay::{PooledRelayError, RelayOperationError},
        streams::SendError,
    };
    matches!(end, Some(FetchEnd::Failed(PooledRelayError::Relay(RelayOperationError::Admission(SendError::Failed(detail)))))
        if detail.contains("HTTP error: 302 Found"))
}

#[tokio::test]
async fn redirects_are_not_followed() {
    let peer = RedirectPeer::start().await;
    let cache = Cache::new("");
    // This concurrent profile must expire before the shared 1 s cooldown.
    // The independent finite-first test below retains its strict 1000 ms budget.
    let mut app = App::start(&args(&cache, std::slice::from_ref(&peer.url), 300));
    let start = std::time::Instant::now();
    let observed = async {
        let mut live_302 = false;
        loop {
            let record = app.try_next().await?;
            if matches!(record["type"].as_str(), Some("live" | "profile"))
                && record["relay"].as_str() != Some(peer.url.as_str())
            {
                return Err(format!("redirect report for unexpected relay: {record}"));
            }
            let failed_302 = record["end"] == "failed"
                && record["detail"]
                    .as_str()
                    .is_some_and(|detail| detail.contains("HTTP error: 302 Found"));
            if record["type"] == "live" && failed_302 {
                live_302 = true;
            }
            if record["type"] == "profile" {
                eprintln!(
                    "redirect profile at {:?}: {record}; earlier_live_302={live_302}",
                    start.elapsed()
                );
                return Ok::<_, String>((record, failed_302, live_302));
            }
        }
    }
    .await;
    let finish = app.try_finish(true).await;
    let (contacts, writes) = peer.finish().await;
    eprintln!(
        "redirect app cleanup: finish={:?}, contacts={contacts}, writes={writes}, observed={observed:?}",
        finish.as_ref().map(Vec::len)
    );
    finish.unwrap();
    let (profile, profile_302, earlier_live_302) = observed.unwrap();
    // A timeout is never redirect proof. Only an earlier, explicit live 302
    // plus its sole handshake can establish that the profile awaited cooldown.
    let profile_waited_for_cooldown =
        profile["end"] == "timeout" && earlier_live_302 && contacts == 1 && writes == 1;
    assert!(
        writes > 0 && (profile_302 || profile_waited_for_cooldown),
        "no owning-operation 302 proof: {profile}"
    );
}

#[tokio::test]
async fn redirect_finite_first_reports_302_failure() {
    use applecider::{
        Filter,
        relay::{WebSocketPool, WebSocketRelayFactory},
        sdk::WebSocketClient,
        store::EventStore,
        streams::Capacity,
    };
    let peer = RedirectPeer::start().await;
    let (pool, network) = WebSocketPool::new(WebSocketRelayFactory, Default::default()).unwrap();
    let relay = pool.relay(&peer.url).unwrap();
    let network = tokio::spawn(network);
    let (client, owner) =
        WebSocketClient::open(EventStore::new(), Capacity::new(8).unwrap(), || {
            2_000_000_000
        });
    let owner = tokio::spawn(owner);
    let profile = client
        .refresh(
            &relay,
            Filter {
                authors: Some(vec![AUTHOR.into()]),
                kinds: Some(vec![0]),
                limit: Some(1),
                ..Default::default()
            },
            Duration::from_millis(1000),
        )
        .await;
    client.shutdown();
    let _ = owner.await.unwrap();
    pool.shutdown();
    network.await.unwrap().unwrap();
    let counts = peer.finish().await;
    assert_eq!(counts, (1, 1));
    let profile = profile.unwrap();
    assert_eq!(&profile.relay, relay.identity());
    assert!(
        is_302_failure(&profile.end),
        "finite operation must fail specifically on 302"
    );
}

#[tokio::test(start_paused = true)]
async fn redirect_live_first_leaves_profile_pending_in_cooldown() {
    use applecider::{
        Filter,
        relay::{WebSocketPool, WebSocketRelayFactory},
        sdk::WebSocketClient,
        store::EventStore,
        streams::Capacity,
    };
    // Keep virtual time fixed during real loopback I/O. Bound this guard by
    // real time so a broken handshake cannot leave the test spinning forever.
    let guard = tokio::spawn(async {
        let start = std::time::Instant::now();
        while start.elapsed() < Duration::from_secs(3) {
            tokio::task::yield_now().await;
        }
    });
    let peer = RedirectPeer::start().await;
    let (pool, network) = WebSocketPool::new(WebSocketRelayFactory, Default::default()).unwrap();
    let relay = pool.relay(&peer.url).unwrap();
    let network = tokio::spawn(network);
    let (client, owner) =
        WebSocketClient::open(EventStore::new(), Capacity::new(8).unwrap(), || {
            2_000_000_000
        });
    let owner = tokio::spawn(owner);
    let control = timeout(Duration::from_secs(2), async {
        let mut live = client
            .follow(
                &relay,
                Filter {
                    authors: Some(vec![AUTHOR.into()]),
                    kinds: Some(vec![1]),
                    limit: Some(50),
                    ..Default::default()
                },
            )
            .await?;
        while live.changed().await.is_ok() {}
        let live_302 =
            is_302_failure(&live.report().end) && &live.report().relay == relay.identity();
        drop(live);
        let mut profile = Box::pin(client.refresh(
            &relay,
            Filter {
                authors: Some(vec![AUTHOR.into()]),
                kinds: Some(vec![0]),
                limit: Some(1),
                ..Default::default()
            },
            Duration::from_millis(1000),
        ));
        let initially_pending = futures::poll!(profile.as_mut()).is_pending();
        // Start was queued by that poll. This FIFO SDK command barrier confirms
        // the read's admission acknowledgement before advancing virtual time.
        client
            .timeline(&Filter::default(), Capacity::new(1).unwrap())
            .await?;
        let admitted_pending = futures::poll!(profile.as_mut()).is_pending();
        tokio::time::advance(Duration::from_millis(999)).await;
        let still_pending = futures::poll!(profile.as_mut()).is_pending();
        Ok::<_, applecider::sdk::ReadError>((
            live_302,
            initially_pending,
            admitted_pending,
            still_pending,
        ))
    })
    .await;
    client.shutdown();
    let _ = owner.await.unwrap();
    pool.shutdown();
    network.await.unwrap().unwrap();
    guard.abort();
    let _ = guard.await;
    let counts = peer.finish().await;
    let (live_302, initially_pending, admitted_pending, still_pending) = control.unwrap().unwrap();
    eprintln!(
        "live-first: live302={live_302}, admitted_pending={admitted_pending}, at999ms pending={still_pending}, final contacts/writes={counts:?}"
    );
    assert!(live_302 && initially_pending && admitted_pending && still_pending);
    assert_eq!(counts, (1, 1), "no profile handshake during cooldown");
}

#[tokio::test]
async fn redirect_request_requires_complete_bounded_headers() {
    let (mut writer, mut reader) = tokio::io::duplex(256);
    writer
        .write_all(b"GET / HTTP/1.1\r\nUpgrade: websocket\r\n")
        .await
        .unwrap();
    let request = redirect_request(&mut reader);
    tokio::pin!(request);
    assert!(futures::poll!(request.as_mut()).is_pending());
    writer.write_all(b"\r\n").await.unwrap();
    request.await.unwrap();
    let mut incomplete = &b"GET / HTTP/1.1\r\n"[..];
    assert!(redirect_request(&mut incomplete).await.is_err());
    let oversized = vec![b'x'; 4096];
    assert!(
        redirect_request(&mut oversized.as_slice())
            .await
            .unwrap_err()
            .contains("4096")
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

fn history_args(
    cache: &Cache,
    urls: &[String],
    author: &str,
    budget: usize,
    deadline: u64,
) -> Vec<String> {
    let mut input = args(cache, urls, 500);
    input[3] = author.into();
    for (flag, value) in [
        ("--history-since", "99".into()),
        ("--history-until", "101".into()),
        ("--history-page-size", "4".into()),
        ("--history-requests", budget.to_string()),
        ("--history-deadline-ms", deadline.to_string()),
    ] {
        input.extend([flag.into(), value]);
    }
    input
}

// Records every wire filter and checks that SDK retires every subscription.
async fn history_relay(
    listener: TcpListener,
    rows: Vec<Value>,
    caps: Vec<usize>,
    stall: bool,
    malformed: bool,
    live_note: bool,
) -> Vec<Value> {
    let (stream, _) = listener.accept().await.unwrap();
    let mut ws = accept_async(stream).await.unwrap();
    let mut active = std::collections::HashSet::new();
    let mut requests = Vec::new();
    let mut pages = 0;
    while let Some(message) = ws.next().await {
        let Ok(Message::Text(text)) = message else {
            break;
        };
        let r: Value = serde_json::from_str(&text).unwrap();
        let id = r[1].as_str().unwrap().to_owned();
        if r[0] == "CLOSE" {
            assert!(active.remove(&id));
            continue;
        }
        if r[0] != "REQ" {
            continue;
        }
        assert!(active.insert(id));
        assert_eq!(r[2]["authors"], json!([rows[0]["pubkey"]]));
        requests.push(r[2].clone());
        let history = r[2]["since"].is_number();
        if history {
            assert_eq!(r[2]["kinds"], json!([1]));
            assert_eq!(r[2]["limit"], 4);
            let since = r[2]["since"].as_u64().unwrap();
            let until = r[2]["until"].as_u64().unwrap();
            assert!(since >= 99 && until <= 101 && since <= until);
            for row in rows
                .iter()
                .filter(|row| {
                    let t = row["created_at"].as_u64().unwrap();
                    t >= since && t <= until
                })
                .take(caps[pages.min(caps.len() - 1)])
            {
                ws.send(Message::Text(
                    json!(["EVENT", r[1], row]).to_string().into(),
                ))
                .await
                .unwrap();
            }
            pages += 1;
            if malformed {
                ws.send(Message::Text(
                    json!(["EVENT", r[1], {"bad":true}]).to_string().into(),
                ))
                .await
                .unwrap();
            }
            if stall {
                continue;
            }
        }
        ws.send(Message::Text(json!(["EOSE", r[1]]).to_string().into()))
            .await
            .unwrap();
        if !history && live_note && r[2]["kinds"] == json!([1]) {
            ws.send(Message::Text(
                json!(["EVENT", r[1], rows.last().unwrap()])
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
        }
    }
    // Closing the connection retires every remaining remote subscription.
    // Awaiting this task after stopped also proves no connection stays open.
    requests
}

#[tokio::test]
async fn history_caps_ties_and_explicit_second_source_repair() {
    for authorized in [false, true] {
        let (author, mut rows) = signed_notes(3);
        rows.sort_by_key(|r| r["id"].as_str().unwrap().to_owned());
        let expected: Vec<_> = rows.iter().map(|r| r["id"].clone()).collect();
        let (primary, url) = listener().await;
        let (secondary, second) = listener().await;
        let p = tokio::spawn(history_relay(
            primary,
            rows.clone(),
            vec![1, 2, 2],
            false,
            false,
            false,
        ));
        let s = tokio::spawn(history_relay(secondary, rows, vec![4], false, false, false));
        let cache = Cache::new("");
        let mut input = history_args(&cache, &[url.clone(), second.clone()], &author, 8, 2000);
        if authorized {
            input.extend(["--repair-relay".into(), second.clone()]);
        }
        let mut app = App::start(&input);
        let mut records = Vec::new();
        loop {
            let r = app.next().await;
            let end = r["type"] == "history-end";
            records.push(r);
            if end {
                break;
            }
        }
        // Observation and page reports use independent channels. Flush live rows before stop.
        let n = if authorized { 3 } else { 2 };
        while !records
            .iter()
            .any(|r| r["type"] == "snapshot" && r["ids"].as_array().unwrap().len() == n)
        {
            records.push(app.next().await);
        }
        let final_snapshot = records
            .iter()
            .rev()
            .find(|r| r["type"] == "snapshot")
            .unwrap();
        assert_eq!(final_snapshot["ids"], json!(&expected[..n]));
        let end = records.iter().find(|r| r["type"] == "history-end").unwrap();
        assert_eq!(end["complete"], false);
        assert_eq!(end["primary_pending"], Value::Null);
        assert_eq!(end["unresolved_repairs"][0]["second"], 100);
        assert_eq!(end["unresolved_repairs"][0]["resolved"], false);
        assert!(
            records
                .iter()
                .any(|r| r["type"] == "history-page" && r["progress"]["kind"] == "gap")
        );
        if authorized {
            for record in &records {
                eprintln!("{record}");
            }
        }
        app.finish(true).await;
        let primary = p.await.unwrap();
        let secondary = s.await.unwrap();
        let primary: Vec<_> = primary.iter().filter(|f| f["since"].is_number()).collect();
        assert_eq!(primary.len(), 3);
        assert_eq!(primary[0]["until"], 101);
        assert_eq!(primary[1]["until"], 100);
        assert_eq!(primary[2]["until"], 99);
        let repairs: Vec<_> = secondary
            .iter()
            .filter(|f| f["since"].is_number())
            .collect();
        assert_eq!(repairs.len(), usize::from(authorized));
        if authorized {
            assert_eq!(repairs[0]["since"], 100);
            assert_eq!(repairs[0]["until"], 100);
        }
    }
}

fn history_ready_to_stop(records: &[Value], interrupt: bool) -> bool {
    let live = records.iter().any(|r| {
        r["type"] == "snapshot"
            && r["phase"] == "live"
            && (!interrupt || r["ids"].as_array().unwrap().len() == 2)
    });
    let profile = records
        .iter()
        .any(|r| r["type"] == "profile" && r["end"] == "eose");
    live && profile && (interrupt || records.iter().any(|r| r["type"] == "history-end"))
}

#[test]
fn interrupt_waits_for_both_notes_and_profile_in_either_order() {
    let notes = json!({"type": "snapshot", "phase": "live", "ids": ["a", "b"]});
    let profile = json!({"type": "profile", "end": "eose"});
    let pending = json!({"type": "snapshot", "phase": "live", "ids": ["a"]});
    assert!(!history_ready_to_stop(std::slice::from_ref(&notes), true));
    assert!(!history_ready_to_stop(&[profile.clone(), pending], true));
    let mut ready = [notes, profile];
    assert!(history_ready_to_stop(&ready, true));
    ready.reverse();
    assert!(history_ready_to_stop(&ready, true));
    ready[0]["end"] = json!("interrupted");
    assert!(!history_ready_to_stop(&ready, true));
}

#[tokio::test]
async fn history_budget_timeout_malformed_and_stop_preserve_pending() {
    for mode in [
        "budget",
        "timeout",
        "deadline",
        "malformed",
        "malformed-final",
        "stop",
        "eof",
    ] {
        let (author, rows) = signed_notes(2);
        let (listener, url) = listener().await;
        let stall = matches!(mode, "timeout" | "deadline" | "stop" | "eof");
        let task = tokio::spawn(history_relay(
            listener,
            rows,
            vec![1],
            stall,
            matches!(mode, "malformed" | "malformed-final"),
            true,
        ));
        let cache = Cache::new("");
        let input = history_args(
            &cache,
            &[url],
            &author,
            if matches!(mode, "budget" | "malformed-final") {
                1
            } else {
                8
            },
            if mode == "deadline" { 100 } else { 2000 },
        );
        let mut app = App::start(&input);
        let interrupt = matches!(mode, "stop" | "eof");
        let mut records = Vec::new();
        while !history_ready_to_stop(&records, interrupt) {
            let row = app.next().await;
            if interrupt {
                assert!(
                    !matches!(row["type"].as_str(), Some("history-page" | "history-end")),
                    "{mode}: history finished before shutdown: {row}"
                );
            }
            records.push(row);
        }
        records.extend(app.finish(mode != "eof").await);
        assert!(
            records
                .iter()
                .any(|r| r["type"] == "profile" && r["end"] == "eose"),
            "{mode}"
        );
        assert!(
            records
                .iter()
                .any(|r| r["type"] == "snapshot" && r["phase"] == "live"),
            "{mode}"
        );
        let end = records.iter().find(|r| r["type"] == "history-end").unwrap();
        assert!(end["primary_pending"].is_object(), "{mode}: {end}");
        assert_eq!(end["requests"], 1, "{mode}");
        let page = records
            .iter()
            .find(|r| r["type"] == "history-page")
            .unwrap();
        if interrupt {
            assert_eq!(page["end"], "interrupted", "{mode}: {page}");
            assert_eq!(end["end"], "interrupted", "{mode}: {end}");
        }
        if mode == "budget" {
            assert_eq!(end["end"], "budget");
            assert_eq!(end["primary_pending"]["until"], 100);
        } else {
            assert_eq!(page["progress"]["kind"], "interrupted", "{mode}: {page}");
            assert_eq!(end["primary_pending"]["until"], 101);
            if mode != "deadline" {
                assert_eq!(page["accepted"], 1);
            } else {
                assert_eq!(end["end"], "deadline");
                assert_eq!(end["counters_complete"], false);
                assert_eq!(page["counters_known"], false);
            }
        }
        if matches!(mode, "malformed" | "malformed-final") {
            assert_eq!(end["end"], "interrupted", "{mode}: {end}");
            assert_eq!(page["undecodable"], 1);
        }
        if mode == "timeout" {
            assert_eq!(page["end"], "timeout");
        }
        let requests = task.await.unwrap();
        assert_eq!(
            requests.iter().filter(|r| r["since"].is_number()).count(),
            1
        );
    }
}

#[test]
fn history_cli_rejects_partial_scope_and_unauthorized_repair() {
    let cache = Cache::new("");
    let urls = ["ws://127.0.0.1:1".into(), "ws://127.0.0.1:2".into()];
    let base = history_args(&cache, &urls, AUTHOR, 4, 1000);
    assert!(Config::parse(base.clone()).is_ok());
    for i in (base.len() - 10..base.len()).step_by(2) {
        let mut input = base.clone();
        input.drain(i..i + 2);
        assert!(Config::parse(input).is_err());
    }
    // URL parsing collapses the final dot. The SDK keeps the two routes distinct.
    let route = format!("{}/feed/.", urls[1]);
    let mut path = history_args(&cache, &[urls[0].clone(), route.clone()], AUTHOR, 4, 1000);
    path.extend(["--repair-relay".into(), route]);
    assert!(Config::parse(path.clone()).is_ok());
    *path.last_mut().unwrap() = format!("{}/feed/", urls[1]);
    assert!(Config::parse(path).is_err());
    for repair in [
        "ws://127.0.0.1:1/",
        "ws://127.0.0.1:3",
        "wss://relay.example",
    ] {
        let mut input = base.clone();
        input.extend(["--repair-relay".into(), repair.into()]);
        assert!(Config::parse(input).is_err());
    }
    for (flag, bad) in [
        ("--history-since", "102"),
        ("--history-page-size", "0"),
        ("--history-page-size", "1001"),
        ("--history-requests", "0"),
        ("--history-requests", "1001"),
        ("--history-deadline-ms", "0"),
        ("--history-deadline-ms", "3600001"),
    ] {
        let mut input = base.clone();
        let i = input.iter().position(|s| s == flag).unwrap();
        input[i + 1] = bad.into();
        assert!(Config::parse(input).is_err());
    }
    let mut input = base;
    input.extend(["--history-since".into(), "99".into()]);
    assert!(Config::parse(input).is_err());
}

#[tokio::test]
async fn history_store_refusal_keeps_bounds_and_reports_drop() {
    use applecider::{
        event::{Event, VerifiedEvent},
        store::EventStore,
        streams::Capacity,
    };
    use nostr::prelude::*;
    let keys = Keys::generate();
    let profile: Event = serde_json::from_value(
        serde_json::to_value(
            EventBuilder::new(Kind::Metadata, "{}")
                .custom_created_at(Timestamp::from_secs(100))
                .finalize(&keys)
                .unwrap(),
        )
        .unwrap(),
    )
    .unwrap();
    let mut store = EventStore::new().with_event_capacity(Capacity::new(1).unwrap());
    store.insert(VerifiedEvent::try_from(profile).unwrap(), None, 100);
    let _protected = store.watch_profile(&keys.public_key().to_hex()).unwrap();
    let (author, notes) = signed_notes(1);
    let (listener, url) = listener().await;
    let (done, stopped) = tokio::sync::oneshot::channel();
    let task = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut ws = accept_async(stream).await.unwrap();
        let mut history_id = Value::Null;
        let mut done = Some(done);
        while let Some(Ok(Message::Text(text))) = ws.next().await {
            let r: Value = serde_json::from_str(&text).unwrap();
            if r[0] == "CLOSE"
                && r[1] == history_id
                && let Some(done) = done.take()
            {
                let _ = done.send(());
            }
            if r[0] != "REQ" {
                continue;
            }
            if r[2]["since"].is_number() {
                history_id = r[1].clone();
                ws.send(Message::Text(
                    json!(["EVENT", r[1], notes[0]]).to_string().into(),
                ))
                .await
                .unwrap();
            }
            ws.send(Message::Text(json!(["EOSE", r[1]]).to_string().into()))
                .await
                .unwrap();
        }
    });
    let cache = Cache::new("");
    let config = Config::parse(history_args(&cache, &[url], &author, 4, 1000)).unwrap();
    let mut output = Vec::new();
    pipsqueak::run(config, store, &mut output, async {
        timeout(Duration::from_secs(2), stopped).await??;
        Ok(())
    })
    .await
    .unwrap();
    task.await.unwrap();
    let records: Vec<Value> = String::from_utf8(output)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let page = records
        .iter()
        .find(|r| r["type"] == "history-page")
        .unwrap();
    assert_eq!(page["dropped"], 1);
    assert_eq!(page["accepted"], 0);
    assert_eq!(page["progress"]["kind"], "interrupted");
    assert_eq!(page["requested"], page["pending"]);
    assert!(
        !records
            .iter()
            .any(|r| r["type"] == "snapshot" && r["ids"] != json!([]))
    );
}

#[tokio::test]
async fn repair_budget_and_timeout_leave_primary_and_second_unresolved() {
    for budget in [2, 8] {
        let (author, rows) = signed_notes(3);
        let (primary, url) = listener().await;
        let (secondary, second) = listener().await;
        let p = tokio::spawn(history_relay(
            primary,
            rows.clone(),
            vec![1],
            false,
            false,
            false,
        ));
        let s = tokio::spawn(history_relay(secondary, rows, vec![4], true, false, false));
        let cache = Cache::new("");
        let mut input = history_args(&cache, &[url, second.clone()], &author, budget, 2000);
        input.extend(["--repair-relay".into(), second]);
        let mut app = App::start(&input);
        let mut records = Vec::new();
        loop {
            let r = app.next().await;
            let end = r["type"] == "history-end";
            records.push(r);
            if end {
                break;
            }
        }
        let end = records.last().unwrap();
        assert_eq!(end["primary_pending"]["since"], 99);
        assert_eq!(end["primary_pending"]["until"], 99);
        assert_eq!(end["unresolved_repairs"][0]["pending"]["since"], 100);
        assert_eq!(end["unresolved_repairs"][0]["pending"]["until"], 100);
        assert_eq!(end["unresolved_repairs"][0]["resolved"], false);
        assert!(records.iter().any(|r| r["type"] == "history-gap"));
        if budget == 2 {
            assert_eq!(end["end"], "budget");
            assert_eq!(end["requests"], 2);
        } else {
            assert_eq!(end["end"], "interrupted");
            assert_eq!(end["requests"], 3);
            let repair = records
                .iter()
                .find(|r| r["type"] == "history-page" && r["source"] == "repair")
                .unwrap();
            assert_eq!(repair["end"], "timeout");
            assert_eq!(repair["accepted"], 3);
            assert_eq!(repair["progress"]["kind"], "interrupted");
        }
        app.finish(true).await;
        let primary = p.await.unwrap();
        assert_eq!(primary.iter().filter(|r| r["since"].is_number()).count(), 2);
        let secondary = s.await.unwrap();
        assert_eq!(
            secondary.iter().filter(|r| r["since"].is_number()).count(),
            usize::from(budget != 2)
        );
    }
}

#[test]
fn resilience_options_validate_before_network() {
    let cache = Cache::new("");
    let base = args(&cache, &["ws://127.0.0.1:12345".into()], 100);
    let (secondary, _) = signed_notes(0);
    for extra in [
        vec!["--reconnect-attempts", "0"],
        vec!["--reconnect-attempts", "3"],
        vec!["--secondary-author", &secondary],
    ] {
        let mut input = base.clone();
        input.extend(extra.into_iter().map(str::to_owned));
        assert!(Config::parse(input).is_ok());
    }
    for extra in [
        vec!["--reconnect-attempts", "4"],
        vec!["--reconnect-attempts", "-1"],
        vec!["--secondary-author", AUTHOR],
        vec!["--secondary-author", "bad"],
        vec!["--reconnect-attempts", "1", "--reconnect-attempts", "2"],
    ] {
        let mut input = base.clone();
        input.extend(extra.into_iter().map(str::to_owned));
        assert!(Config::parse(input).is_err());
    }
}

#[tokio::test]
async fn secondary_close_keeps_primary_socket_and_rejects_stale_replies() {
    let (secondary, notes) = signed_notes(2);
    let (listener, url) = listener().await;
    let secondary_filter = secondary.clone();
    let (closed_tx, closed_rx) = tokio::sync::oneshot::channel();
    let task = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut ws = accept_async(stream).await.unwrap();
        let (mut primary, mut other) = (Value::Null, Value::Null);
        let mut closed_tx = Some(closed_tx);
        while let Some(Ok(Message::Text(text))) = ws.next().await {
            let r: Value = serde_json::from_str(&text).unwrap();
            if r[0] == "REQ" {
                if r[2]["authors"] == json!([secondary_filter]) {
                    assert_eq!(
                        r[2],
                        json!({"authors":[secondary_filter],"kinds":[1],"limit":50})
                    );
                    other = r[1].clone();
                    ws.send(Message::Text(
                        json!(["EVENT", other, notes[0]]).to_string().into(),
                    ))
                    .await
                    .unwrap();
                } else if r[2]["kinds"] == json!([1]) {
                    primary = r[1].clone();
                }
                ws.send(Message::Text(json!(["EOSE", r[1]]).to_string().into()))
                    .await
                    .unwrap();
            } else if r[0] == "CLOSE" && r[1] == other {
                assert!(!primary.is_null());
                ws.send(Message::Text(
                    json!(["EVENT", other, notes[1]]).to_string().into(),
                ))
                .await
                .unwrap();
                ws.send(Message::Text(
                    json!(["CLOSED", other, "blocked: stale"])
                        .to_string()
                        .into(),
                ))
                .await
                .unwrap();
                let event: Value = serde_json::from_str(NOTE).unwrap();
                ws.send(Message::Text(
                    json!(["EVENT", primary, event]).to_string().into(),
                ))
                .await
                .unwrap();
                closed_tx.take().unwrap().send(()).unwrap();
            }
        }
    });
    let (other_listener, other_url) = crate::listener().await;
    let other_task = tokio::spawn(async move { relay(other_listener, "eose", false).await });
    let cache = Cache::new("");
    let primary_url = url.clone();
    let mut input = args(&cache, &[url, other_url], 1000);
    input.extend(["--secondary-author".into(), secondary]);
    let mut app = App::start(&input);
    let (mut secondary_visible, mut primary_eose) = (false, false);
    while !secondary_visible || !primary_eose {
        let r = app.next().await;
        secondary_visible |=
            r["type"] == "secondary-snapshot" && r["ids"].as_array().unwrap().len() == 1;
        primary_eose |= r["type"] == "live" && r["relay"] == primary_url && r["end"] == "eose";
    }
    app.input
        .as_mut()
        .unwrap()
        .write_all("close-secondary\n".repeat(4096).as_bytes())
        .await
        .unwrap();
    let mut ack = false;
    loop {
        let r = app.next().await;
        if r["type"] == "secondary-closed" {
            assert!(!ack, "only one acknowledgement");
            ack = true;
        }
        if ack {
            assert_ne!(r["type"], "secondary-snapshot");
            assert_ne!(r["type"], "secondary-live");
        }
        if r["type"] == "snapshot" && r["ids"] == json!([ID]) {
            break;
        }
    }
    assert!(ack);
    timeout(Duration::from_secs(2), closed_rx)
        .await
        .unwrap()
        .unwrap();
    for r in app.finish(true).await {
        assert_ne!(r["type"], "secondary-closed");
        assert_ne!(r["operation"], "secondary-live");
        assert_ne!(r["type"], "secondary-snapshot");
        assert_ne!(r["type"], "secondary-live");
    }
    task.await.unwrap();
    other_task.await.unwrap();
}

#[tokio::test]
async fn reconnect_replays_selector_ties_and_rejects_retired_operation() {
    let (author, rows) = signed_notes(4);
    let expected_rows = rows.clone();
    let (listener, url) = listener().await;
    let task = tokio::spawn(async move {
        let mut original = Value::Null;
        let mut retired = Value::Null;
        for generation in 0..2 {
            let (stream, _) = timeout(Duration::from_secs(2), listener.accept())
                .await
                .unwrap()
                .unwrap();
            let mut ws = accept_async(stream).await.unwrap();
            while let Some(Ok(Message::Text(text))) = ws.next().await {
                let r: Value = serde_json::from_str(&text).unwrap();
                if r[0] != "REQ" {
                    continue;
                }
                if r[2]["kinds"] == json!([0]) {
                    assert_eq!(generation, 0, "profile must not retry");
                    ws.send(Message::Text(json!(["EOSE", r[1]]).to_string().into()))
                        .await
                        .unwrap();
                    continue;
                }
                if generation == 0 {
                    original = r[2].clone();
                    retired = r[1].clone();
                } else {
                    assert_eq!(r[2], original);
                    assert_ne!(r[1], retired);
                    ws.send(Message::Text(
                        json!(["EVENT", retired, rows[2]]).to_string().into(),
                    ))
                    .await
                    .unwrap();
                    ws.send(Message::Text(
                        json!(["CLOSED", retired, "blocked: stale"])
                            .to_string()
                            .into(),
                    ))
                    .await
                    .unwrap();
                }
                ws.send(Message::Text(
                    json!(["EVENT", r[1], rows[0]]).to_string().into(),
                ))
                .await
                .unwrap();
                ws.send(Message::Text(json!(["EOSE", r[1]]).to_string().into()))
                    .await
                    .unwrap();
                if generation == 0 {
                    break;
                }
                ws.send(Message::Text(
                    json!(["EVENT", r[1], rows[1]]).to_string().into(),
                ))
                .await
                .unwrap();
                ws.send(Message::Text(
                    json!(["EVENT", r[1], rows[1]]).to_string().into(),
                ))
                .await
                .unwrap();
            }
        }
        assert!(
            timeout(Duration::from_millis(200), listener.accept())
                .await
                .is_err()
        );
    });
    let (sibling_listener, sibling_url) = crate::listener().await;
    let (release, wait) = tokio::sync::oneshot::channel();
    let mut release = Some(release);
    let sibling_note = expected_rows[3].clone();
    let sibling_task = tokio::spawn(async move {
        let (stream, _) = sibling_listener.accept().await.unwrap();
        let mut ws = accept_async(stream).await.unwrap();
        let mut live_id = Value::Null;
        let mut requests = 0;
        while requests < 2 {
            if let Some(Ok(Message::Text(text))) = ws.next().await {
                let r: Value = serde_json::from_str(&text).unwrap();
                if r[0] != "REQ" {
                    continue;
                }
                requests += 1;
                if r[2]["kinds"] == json!([1]) {
                    live_id = r[1].clone();
                }
                ws.send(Message::Text(json!(["EOSE", r[1]]).to_string().into()))
                    .await
                    .unwrap();
            }
        }
        wait.await.unwrap();
        ws.send(Message::Text(
            json!(["EVENT", live_id, sibling_note]).to_string().into(),
        ))
        .await
        .unwrap();
        while let Some(Ok(_)) = ws.next().await {}
        assert!(
            timeout(Duration::from_millis(200), sibling_listener.accept())
                .await
                .is_err()
        );
    });
    let cache = Cache::new("");
    let mut input = args(&cache, &[url, sibling_url], 1000);
    input[3] = author;
    input.extend(["--reconnect-attempts".into(), "1".into()]);
    let mut app = App::start(&input);
    let mut expected: Vec<_> = [0, 1, 3]
        .into_iter()
        .map(|i| expected_rows[i]["id"].clone())
        .collect();
    expected.sort_by(|a, b| a.as_str().cmp(&b.as_str()));
    let mut retried = false;
    loop {
        let r = app.next().await;
        if r["type"] == "live-retry" {
            retried = true;
            release.take().unwrap().send(()).unwrap();
            assert_eq!(r["attempt"], 1);
            assert_eq!(r["coverage"], "unresolved");
        }
        if r["type"] == "snapshot" && r["ids"] == json!(expected) {
            break;
        }
    }
    assert!(retried);
    for r in app.finish(true).await {
        if r["type"] == "snapshot" {
            assert_eq!(r["ids"], json!(expected));
        }
    }
    task.await.unwrap();
    sibling_task.await.unwrap();
}

#[tokio::test]
async fn retries_lifetime_cap_closed_default_and_stop_in_backoff() {
    for mode in [
        "cap",
        "closed",
        "unprefixed",
        "policy",
        "default",
        "stop",
        "eof",
    ] {
        let (listener, url) = listener().await;
        let connections = if mode == "cap" { 3 } else { 1 };
        let task = tokio::spawn(async move {
            for _ in 0..connections {
                let (stream, _) = timeout(Duration::from_secs(2), listener.accept())
                    .await
                    .unwrap()
                    .unwrap();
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
                        if mode == "closed" || mode == "unprefixed" {
                            let reason = if mode == "closed" {
                                "blocked: local policy"
                            } else {
                                "finished"
                            };
                            ws.send(Message::Text(
                                json!(["CLOSED", r[1], reason]).to_string().into(),
                            ))
                            .await
                            .unwrap();
                            while let Some(Ok(message)) = ws.next().await {
                                if let Message::Text(text) = message {
                                    let next: Value = serde_json::from_str(&text).unwrap();
                                    assert!(
                                        !(next[0] == "CLOSE" && next[1] == r[1]),
                                        "terminal CLOSED needs no redundant CLOSE"
                                    );
                                }
                            }
                        } else if mode == "policy" {
                            ws.send(Message::Close(Some(tokio_tungstenite::tungstenite::protocol::CloseFrame {
                                code: tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode::Policy,
                                reason: "local policy".into(),
                            }))).await.unwrap();
                        }
                        break;
                    }
                }
            }
            assert!(
                timeout(Duration::from_millis(500), listener.accept())
                    .await
                    .is_err(),
                "unexpected reconnect: {mode}"
            );
        });
        let cache = Cache::new("");
        let mut input = args(&cache, &[url], 1000);
        if mode != "default" {
            input.extend(["--reconnect-attempts".into(), "2".into()]);
        }
        let mut app = App::start(&input);
        let mut retries = 0;
        loop {
            let r = app.next().await;
            if r["type"] == "live-retry" {
                retries += 1;
            }
            let done = match mode {
                "cap" | "default" => r["type"] == "live-exhausted",
                "closed" | "unprefixed" | "policy" => r["type"] == "live-ended",
                _ => r["type"] == "live-retry",
            };
            if done {
                let detail = r["detail"].as_str().unwrap_or_default();
                match mode {
                    "closed" => assert!(detail.contains("blocked: local policy"), "{r}"),
                    "unprefixed" => assert!(detail.contains("finished"), "{r}"),
                    "policy" => assert!(
                        detail.contains("1008") && detail.contains("local policy"),
                        "{r}"
                    ),
                    "default" | "cap" => assert!(!detail.is_empty(), "{r}"),
                    _ => {}
                }
                break;
            }
        }
        assert_eq!(
            retries,
            match mode {
                "cap" => 2,
                "stop" | "eof" => 1,
                _ => 0,
            }
        );
        app.finish(mode != "eof").await;
        task.await.unwrap();
    }
}

#[test]
fn secondary_cache_rows_share_store_keep_exact_separate_views() {
    let (secondary, rows) = signed_notes(1);
    let cache = Cache::new(&format!("{NOTE}{}\n", rows[0]));
    let mut input = args(&cache, &["ws://127.0.0.1:12345".into()], 100);
    input.extend(["--secondary-author".into(), secondary.clone()]);
    let store = load_cache(&Config::parse(input).unwrap()).unwrap();
    assert_eq!(store.len(), 2);
    for (author, expected) in [
        (AUTHOR.to_owned(), json!([ID])),
        (secondary, json!([rows[0]["id"]])),
    ] {
        let filter = applecider::Filter {
            authors: Some(vec![author]),
            kinds: Some(vec![1]),
            limit: Some(50),
            ..Default::default()
        };
        let page = store.timeline(&filter, applecider::streams::Capacity::new(50).unwrap());
        let ids: Vec<_> = page
            .events
            .iter()
            .map(|e| e.as_event().id.clone())
            .collect();
        assert_eq!(json!(ids), expected);
    }
}

#[tokio::test]
async fn close_secondary_before_admission_is_local_and_idempotent() {
    let (secondary, _) = signed_notes(0);
    let (listener, url) = listener().await;
    let (ready, stop) = tokio::sync::oneshot::channel();
    let task = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut ws = accept_async(stream).await.unwrap();
        let mut ready = Some(ready);
        let mut requests = 0;
        while let Some(Ok(Message::Text(text))) = ws.next().await {
            let r: Value = serde_json::from_str(&text).unwrap();
            if r[0] == "REQ" {
                assert_eq!(r[2]["authors"], json!([AUTHOR]));
                requests += 1;
                if requests == 2 {
                    ready.take().unwrap().send(()).unwrap();
                }
            }
        }
        assert_eq!(requests, 2);
    });
    let cache = Cache::new("");
    let mut input = args(&cache, &[url], 1000);
    input.extend(["--secondary-author".into(), secondary]);
    let config = Config::parse(input).unwrap();
    let store = load_cache(&config).unwrap();
    let (tx, rx) = tokio::sync::oneshot::channel();
    tx.send(()).unwrap();
    let mut output = Vec::new();
    timeout(
        Duration::from_secs(3),
        pipsqueak::run_with_commands(
            config,
            store,
            &mut output,
            async {
                stop.await?;
                Ok(())
            },
            rx,
        ),
    )
    .await
    .unwrap()
    .unwrap();
    let records: Vec<Value> = String::from_utf8(output)
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    let index = records
        .iter()
        .position(|r| r["type"] == "secondary-closed")
        .unwrap();
    assert_eq!(
        records
            .iter()
            .filter(|r| r["type"] == "secondary-closed")
            .count(),
        1
    );
    assert!(
        records[index + 1..]
            .iter()
            .all(|r| !r["type"].as_str().unwrap().starts_with("secondary-"))
    );
    task.await.unwrap();
}

#[tokio::test]
async fn sender_drop_and_absent_secondary_do_not_ack_or_stop() {
    for (configured, send) in [(true, false), (false, false), (false, true)] {
        let (secondary, _) = signed_notes(0);
        let (listener, url) = listener().await;
        let (ready, stop) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = accept_async(stream).await.unwrap();
            let mut ready = Some(ready);
            let expected = if configured { 3 } else { 2 };
            let mut requests = 0;
            while let Some(Ok(Message::Text(text))) = ws.next().await {
                let r: Value = serde_json::from_str(&text).unwrap();
                if r[0] == "REQ" {
                    requests += 1;
                    ws.send(Message::Text(json!(["EOSE", r[1]]).to_string().into()))
                        .await
                        .unwrap();
                    if requests == expected {
                        ready.take().unwrap().send(()).unwrap();
                    }
                }
            }
            assert_eq!(requests, expected);
        });
        let cache = Cache::new("");
        let mut input = args(&cache, &[url], 1000);
        if configured {
            input.extend(["--secondary-author".into(), secondary]);
        }
        let config = Config::parse(input).unwrap();
        let store = load_cache(&config).unwrap();
        let (tx, rx) = tokio::sync::oneshot::channel();
        if send {
            tx.send(()).unwrap();
        } else {
            drop(tx);
        }
        let mut output = Vec::new();
        timeout(
            Duration::from_secs(3),
            pipsqueak::run_with_commands(
                config,
                store,
                &mut output,
                async {
                    stop.await?;
                    Ok(())
                },
                rx,
            ),
        )
        .await
        .unwrap()
        .unwrap();
        let records: Vec<Value> = String::from_utf8(output)
            .unwrap()
            .lines()
            .map(|r| serde_json::from_str(r).unwrap())
            .collect();
        assert!(records.iter().all(|r| r["type"] != "secondary-closed"));
        if !configured {
            assert!(
                records
                    .iter()
                    .all(|r| !r["type"].as_str().unwrap().starts_with("secondary-")
                        && r["operation"] != "secondary-live")
            );
        }
        assert_eq!(records.last().unwrap()["type"], "stopped");
        task.await.unwrap();
    }
}

#[tokio::test]
async fn regular_stdin_repeated_close_yields_to_stop_and_eof() {
    for stop in [true, false] {
        let (secondary, _) = signed_notes(0);
        let cache = Cache::new("");
        let commands = Cache::new(&format!(
            "{}{}",
            "close-secondary\n".repeat(8192),
            if stop { "stop\n" } else { "" }
        ));
        let (_listener, url) = listener().await;
        let mut input = args(&cache, &[url], 1000);
        input.extend(["--secondary-author".into(), secondary]);
        let output = timeout(
            Duration::from_secs(3),
            Command::new(env!("CARGO_BIN_EXE_pipsqueak"))
                .args(input)
                .stdin(std::fs::File::open(&commands.0).unwrap())
                .kill_on_drop(true)
                .output(),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let records: Vec<Value> = String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .map(|r| serde_json::from_str(r).unwrap())
            .collect();
        assert!(records.iter().all(|r| r["type"] != "secondary-closed"));
        assert_eq!(records.last().unwrap()["type"], "stopped");
    }
}

#[tokio::test]
async fn cli_repeated_close_without_secondary_keeps_primary_silent_of_secondary() {
    let cache = Cache::new("");
    let (listener, url) = listener().await;
    let task = tokio::spawn(relay(listener, "eose", true));
    let mut app = App::start(&args(&cache, &[url], 1000));
    let mut records = vec![app.next().await];
    app.input
        .as_mut()
        .unwrap()
        .write_all("close-secondary\n".repeat(4096).as_bytes())
        .await
        .unwrap();
    loop {
        let r = app.next().await;
        let visible = r["type"] == "snapshot" && r["ids"] == json!([ID]);
        records.push(r);
        if visible {
            break;
        }
    }
    records.extend(app.finish(true).await);
    assert!(
        records
            .iter()
            .all(|r| !r["type"].as_str().unwrap().starts_with("secondary-")
                && r["operation"] != "secondary-live")
    );
    task.await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn blocked_stdout_stop_and_eof_retire_active_socket_before_drain() {
    blocked_stdout_case(false).await;
}

#[tokio::test]
async fn checkpoint_blocked_stdout_preserves_drain_error_and_cleanup() {
    blocked_stdout_case(true).await;
}

async fn blocked_stdout_case(checkpoint: bool) {
    use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};
    use std::io::Write;
    for stop in [true, false] {
        let cache = Cache::new("");
        let (listener, url) = listener().await;
        let (read, write) = std::io::pipe().unwrap();
        let mut filler = write.try_clone().unwrap();
        if !stop {
            let flags = fcntl_getfl(&filler).unwrap();
            fcntl_setfl(&filler, flags | OFlags::NONBLOCK).unwrap();
        }
        let inherited = fcntl_getfl(&filler).unwrap();
        let directory = CheckpointDir::new();
        let path = directory.0.join("pressure");
        let mut options = args(&cache, &[url], 30000);
        if checkpoint {
            options.extend(["--checkpoint-out".into(), path.to_str().unwrap().into()]);
        }
        let mut child = Command::new(env!("CARGO_BIN_EXE_pipsqueak"))
            .args(options)
            .stdin(Stdio::piped())
            .stdout(Stdio::from(write))
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        let reader = tokio::net::unix::pipe::Receiver::from_owned_fd(read.into()).unwrap();
        let mut app = App {
            child,
            input: None,
            output: Output::new(reader),
        };
        assert_eq!(app.next().await["phase"], "cache");
        let (stream, _) = timeout(Duration::from_secs(2), listener.accept())
            .await
            .unwrap()
            .unwrap();
        let mut ws = accept_async(stream).await.unwrap();
        let mut requests = Vec::new();
        while requests.len() < 2 {
            let message = timeout(Duration::from_secs(2), ws.next())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            if let Message::Text(text) = message {
                let request: Value = serde_json::from_str(&text).unwrap();
                if request[0] == "REQ" {
                    requests.push(request);
                }
            }
        }
        fcntl_setfl(&filler, inherited | OFlags::NONBLOCK).unwrap();
        let padding = format!("{}{{}}\n", " ".repeat(4093));
        loop {
            match filler.write(padding.as_bytes()) {
                Ok(n) => assert_eq!(n, 4096),
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                other => panic!("fill {other:?}"),
            }
        }
        fcntl_setfl(&filler, inherited).unwrap();
        // Finite refresh completes behind a full stdout pipe. Keep live active.
        for request in &requests {
            ws.send(Message::Text(
                json!(["EOSE", request[1]]).to_string().into(),
            ))
            .await
            .unwrap();
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
        let start = tokio::time::Instant::now();
        if stop {
            input.write_all(b"stop\n").await.unwrap();
        } else {
            drop(input);
        }
        let status = match timeout(Duration::from_millis(1000), app.child.wait()).await {
            Ok(Ok(status)) => status,
            result => {
                let error = format!("must exit BEFORE stdout rescue drain: {result:?}");
                panic!(
                    "{}",
                    app.observe_failure("blocked/exit", &error, Vec::new())
                        .await
                );
            }
        };
        assert!(!status.success());
        assert!(start.elapsed() < Duration::from_millis(1000));
        assert_eq!(
            fcntl_getfl(&filler).unwrap(),
            inherited,
            "stdout flags shared with parent must stay unchanged"
        );
        let mut stderr = String::new();
        app.child
            .stderr
            .take()
            .unwrap()
            .read_to_string(&mut stderr)
            .await
            .unwrap();
        assert_eq!(
            stderr,
            "pipsqueak: stdout: shutdown drain timed out after 100 ms; required output incomplete\n"
        );
        timeout(Duration::from_secs(1), async {
            while let Some(message) = ws.next().await {
                if message.is_err() || matches!(message, Ok(Message::Close(_))) {
                    break;
                }
            }
        })
        .await
        .expect("socket retired before drain");
        if checkpoint {
            eprintln!(
                "checkpoint pressure stop={stop} published={}",
                path.exists()
            );
            if path.exists() {
                let store = applecider::store::EventStore::load_checkpoint(&path, 16 * 1024 * 1024)
                    .unwrap();
                assert!(store.is_empty());
            }
        }
        drop(filler);
        let mut tail = String::new();
        timeout(
            Duration::from_secs(3),
            (&mut app.output.reader)
                .take(OUTPUT_BYTES as u64 + 1)
                .read_to_string(&mut tail),
        )
        .await
        .expect("stdout rescue deadline")
        .unwrap();
        assert!(tail.len() <= OUTPUT_BYTES, "stdout rescue byte budget");
        for row in tail.lines() {
            let value: Value = serde_json::from_str(row).expect("no partial JSONL record");
            assert_ne!(value["type"], "stopped");
        }
    }
}

#[tokio::test]
async fn cli_broken_stdout_reports_failure_without_network_contact() {
    let cache = Cache::new("");
    let (listener, url) = listener().await;
    let (read, write) = std::io::pipe().unwrap();
    drop(read);
    let output = timeout(
        Duration::from_secs(1),
        Command::new(env!("CARGO_BIN_EXE_pipsqueak"))
            .args(args(&cache, &[url], 30000))
            .stdin(Stdio::piped())
            .stdout(Stdio::from(write))
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap()
            .wait_with_output(),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(!output.status.success());
    assert!(
        String::from_utf8(output.stderr)
            .unwrap()
            .contains("stdout:")
    );
    assert!(
        timeout(Duration::from_millis(30), listener.accept())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn cli_oversized_status_keeps_healthy_sibling_and_stops() {
    for detail in ["x".repeat(8192), "\\\"\n\u{0001}".repeat(3000)] {
        let cache = Cache::new("");
        let (listener, url) = listener().await;
        let task = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = accept_async(stream).await.unwrap();
            while let Some(Ok(Message::Text(text))) = ws.next().await {
                let request: Value = serde_json::from_str(&text).unwrap();
                if request[0] == "REQ" && request[2]["kinds"] == json!([1]) {
                    ws.send(Message::Text(
                        json!(["CLOSED", request[1], "blocked: ".to_owned() + &detail])
                            .to_string()
                            .into(),
                    ))
                    .await
                    .unwrap();
                }
            }
        });
        let (healthy, healthy_url) = crate::listener().await;
        let sibling = tokio::spawn(relay(healthy, "eose", true));
        let mut app = App::start(&args(&cache, &[url.clone(), healthy_url.clone()], 30000));
        let (mut omitted, mut visible, mut error_seen) = (false, false, false);
        while !omitted || !visible || !error_seen {
            let record = app.next().await;
            if record["relay"] == url && record["detail_omitted"] == true {
                assert_eq!(record["detail"], "");
                assert!(record["detail_bytes"].as_u64().unwrap() >= 8192);
                if record["type"] == "live" {
                    assert_eq!(record["end"], "closed");
                    assert_eq!(record["accepted"], 0);
                    omitted = true;
                }
                error_seen |= record["type"] == "error";
            }
            visible |= record["type"] == "snapshot" && record["ids"] == json!([ID]);
        }
        assert!(app.child.try_wait().unwrap().is_none());
        app.finish(true).await;
        let mut stderr = String::new();
        app.child
            .stderr
            .take()
            .unwrap()
            .read_to_string(&mut stderr)
            .await
            .unwrap();
        assert!(stderr.is_empty(), "{stderr}");
        timeout(Duration::from_secs(1), task)
            .await
            .unwrap()
            .unwrap();
        timeout(Duration::from_secs(1), sibling)
            .await
            .unwrap()
            .unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pipe_pressure_recovers_exact_latest_fifty_for_both_views() {
    pipe_pressure_case(false).await;
}

#[tokio::test]
async fn output_gap_pipe_recovery_keeps_latest_views_then_delivers_unmarked_update() {
    pipe_pressure_case(true).await;
}

fn check_output_gap(record: &Value) {
    if let Some(gap) = record.get("output_gap") {
        assert_eq!(record["phase"], "live");
        assert!(matches!(
            record["type"].as_str(),
            Some("snapshot" | "secondary-snapshot")
        ));
        assert!(
            gap["replaced_snapshots"]
                .as_u64()
                .is_some_and(|count| count > 0)
        );
        assert_eq!(gap["recovery"], "latest_view_only");
        assert_eq!(gap["coverage"], "unresolved");
    }
}

async fn pipe_pressure_case(recovery: bool) {
    use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};
    use std::io::Write;
    let (primary, mut primary_rows) = signed_notes(if recovery { 121 } else { 120 });
    let followup = if recovery {
        primary_rows.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
        Some(primary_rows.remove(0)) // smallest tie ID changes the bounded page after recovery
    } else {
        None
    };
    let (secondary, secondary_rows) = signed_notes(120);
    let mut expected = Vec::new();
    for rows in [&primary_rows, &secondary_rows] {
        let mut ids: Vec<_> = rows
            .iter()
            .map(|r| r["id"].as_str().unwrap().to_owned())
            .collect();
        ids.sort();
        ids.truncate(50);
        expected.push(json!(ids));
    }
    let cache = Cache::new("");
    let (listener, url) = listener().await;
    let mut input = args(&cache, &[url], 30000);
    input[3] = primary;
    input.extend(["--secondary-author".into(), secondary.clone()]);
    let (reader, writer) = std::io::pipe().unwrap();
    let mut filler = writer.try_clone().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_pipsqueak"))
        .args(input)
        .stdin(Stdio::piped())
        .stdout(Stdio::from(writer))
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let receiver = tokio::net::unix::pipe::Receiver::from_owned_fd(reader.into()).unwrap();
    let mut app = App {
        input: child.stdin.take(),
        child,
        output: Output::new(receiver),
    };
    assert_eq!(app.next().await["phase"], "cache");
    assert_eq!(app.next().await["phase"], "cache");
    let (stream, _) = timeout(Duration::from_secs(2), listener.accept())
        .await
        .unwrap()
        .unwrap();
    let mut ws = timeout(Duration::from_secs(2), accept_async(stream))
        .await
        .unwrap()
        .unwrap();
    let flags = fcntl_getfl(&filler).unwrap();
    fcntl_setfl(&filler, flags | OFlags::NONBLOCK).unwrap();
    let padding = format!("{}{{}}\n", " ".repeat(4093));
    loop {
        match filler.write(padding.as_bytes()) {
            Ok(n) => assert_eq!(n, 4096),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
            other => panic!("{other:?}"),
        }
    }
    let mut requests = 0;
    let mut primary_subscription = None;
    while requests < 3 {
        let message = timeout(Duration::from_secs(2), ws.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let Message::Text(text) = message else {
            continue;
        };
        let request: Value = serde_json::from_str(&text).unwrap();
        if request[0] != "REQ" {
            continue;
        }
        requests += 1;
        if request[2]["kinds"] == json!([1]) {
            let rows = if request[2]["authors"] == json!([secondary]) {
                &secondary_rows
            } else {
                primary_subscription = Some(request[1].clone());
                &primary_rows
            };
            for note in rows {
                ws.send(Message::Text(
                    json!(["EVENT", request[1], note]).to_string().into(),
                ))
                .await
                .unwrap();
            }
        }
        ws.send(Message::Text(
            json!(["EOSE", request[1]]).to_string().into(),
        ))
        .await
        .unwrap();
    }
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(app.child.try_wait().unwrap().is_none());
    drop(filler);
    let mut seen = [false; 2];
    let mut markers = Vec::new();
    while !seen.iter().all(|s| *s) {
        let record = app.next().await;
        check_output_gap(&record);
        if let Some(gap) = record.get("output_gap") {
            markers.push(gap.clone());
        }
        for (i, kind) in ["snapshot", "secondary-snapshot"].iter().enumerate() {
            if record["type"] == *kind && record["ids"] == expected[i] {
                seen[i] = true;
            }
        }
    }
    if let Some(note) = followup {
        let mut latest: Vec<String> = primary_rows
            .iter()
            .map(|row| row["id"].as_str().unwrap().into())
            .collect();
        latest.push(note["id"].as_str().unwrap().into());
        latest.sort();
        latest.truncate(50);
        ws.send(Message::Text(
            json!(["EVENT", primary_subscription.unwrap(), note])
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
        loop {
            let record = app.next().await;
            check_output_gap(&record);
            if record["type"] == "snapshot" && record["ids"] == json!(latest) {
                assert!(
                    record.get("output_gap").is_none(),
                    "already-written view has no pending predecessor"
                );
                break;
            }
        }
        eprintln!("actual pipe recovery markers observed: {markers:?}; next snapshot unmarked");
    }
    app.try_finish_with_exit_timeout(true, Duration::from_secs(1))
        .await
        .unwrap();
    timeout(Duration::from_secs(1), async {
        while let Some(message) = ws.next().await {
            if message.is_err() || matches!(message, Ok(Message::Close(_))) {
                break;
            }
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn regular_stdout_preserves_shared_offset_and_append_flags() {
    use std::io::{Read, Seek, Write};
    for append in [false, true] {
        let cache = Cache::new("");
        let output_file = Cache::new("{}\n");
        let (listener, url) = listener().await;
        let mut file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .append(append)
            .open(&output_file.0)
            .unwrap();
        file.seek(std::io::SeekFrom::End(0)).unwrap();
        let before = rustix::fs::fcntl_getfl(&file).unwrap();
        let stop = Cache::new("stop\n");
        let output = Command::new(env!("CARGO_BIN_EXE_pipsqueak"))
            .args(args(&cache, &[url], 30000))
            .stdin(Stdio::from(std::fs::File::open(&stop.0).unwrap()))
            .stdout(Stdio::from(file.try_clone().unwrap()))
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap()
            .wait_with_output()
            .await
            .unwrap();
        assert!(output.status.success(), "{:?}", output.stderr);
        assert_eq!(rustix::fs::fcntl_getfl(&file).unwrap(), before);
        let end = file.stream_position().unwrap();
        assert_eq!(
            end,
            file.metadata().unwrap().len(),
            "child advances inherited shared file offset"
        );
        file.write_all(b"{}\n").unwrap();
        file.rewind().unwrap();
        let mut body = String::new();
        file.read_to_string(&mut body).unwrap();
        let rows: Vec<Value> = body
            .lines()
            .map(|row| serde_json::from_str(row).unwrap())
            .collect();
        assert_eq!(rows.first().unwrap(), &json!({}));
        assert_eq!(rows[rows.len() - 2]["type"], "stopped");
        assert_eq!(rows.last().unwrap(), &json!({}));
        drop(listener);
    }
}

#[tokio::test]
async fn history_continuation_reconstructs_synchronous_sixteen_gap_summary() {
    use nostr::prelude::*;
    use std::io::Write;
    struct EndWriter {
        bytes: Vec<u8>,
        start: usize,
        end: Option<tokio::sync::oneshot::Sender<()>>,
    }
    impl Write for EndWriter {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.bytes.extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            let value: Value = serde_json::from_slice(&self.bytes[self.start..]).unwrap();
            self.start = self.bytes.len();
            if value["type"] == "history-end"
                && let Some(end) = self.end.take()
            {
                let _ = end.send(());
            }
            Ok(())
        }
    }
    for seconds in [2, 16] {
        let keys = Keys::generate();
        let notes: Vec<Value> = (100..100 + seconds)
            .rev()
            .map(|t| {
                serde_json::to_value(
                    EventBuilder::new(Kind::TextNote, format!("t{t}"))
                        .custom_created_at(Timestamp::from_secs(t))
                        .finalize(&keys)
                        .unwrap(),
                )
                .unwrap()
            })
            .collect();
        let (listener, url) = listener().await;
        let relay = tokio::spawn(async move {
            for _ in 0..2 {
                let (stream, _) = listener.accept().await.unwrap();
                let mut ws = accept_async(stream).await.unwrap();
                while let Some(Ok(Message::Text(text))) = ws.next().await {
                    let q: Value = serde_json::from_str(&text).unwrap();
                    if q[0] != "REQ" {
                        continue;
                    }
                    if let (Some(since), Some(until)) =
                        (q[2]["since"].as_u64(), q[2]["until"].as_u64())
                        && let Some(note) = notes.iter().find(|n| {
                            let t = n["created_at"].as_u64().unwrap();
                            t >= since && t <= until
                        })
                    {
                        ws.send(Message::Text(
                            json!(["EVENT", q[1], note]).to_string().into(),
                        ))
                        .await
                        .unwrap();
                    }
                    ws.send(Message::Text(json!(["EOSE", q[1]]).to_string().into()))
                        .await
                        .unwrap();
                }
            }
        });
        let cache = Cache::new("");
        let mut input = args(&cache, &[url], 1000);
        input[3] = keys.public_key().to_hex();
        input.extend([
            "--history-since".into(),
            "100".into(),
            "--history-until".into(),
            (99 + seconds).to_string(),
            "--history-page-size".into(),
            "1".into(),
            "--history-requests".into(),
            (seconds * 2).to_string(),
            "--history-deadline-ms".into(),
            "5000".into(),
        ]);
        let config = Config::parse(input.clone()).unwrap();
        let store = load_cache(&config).unwrap();
        let (tx, rx) = tokio::sync::oneshot::channel();
        let mut control = EndWriter {
            bytes: Vec::new(),
            start: 0,
            end: Some(tx),
        };
        timeout(
            Duration::from_secs(6),
            pipsqueak::run(config, store, &mut control, async {
                rx.await?;
                Ok(())
            }),
        )
        .await
        .unwrap()
        .unwrap();
        let control: Vec<Value> = String::from_utf8(control.bytes)
            .unwrap()
            .lines()
            .map(|s| serde_json::from_str(s).unwrap())
            .collect();
        let expected = control.iter().find(|v| v["type"] == "history-end").unwrap();
        assert_eq!(expected["requests"], seconds * 2);
        assert_eq!(
            expected["unresolved_repairs"].as_array().unwrap().len(),
            seconds as usize
        );
        let mut app = App::start(&input);
        let mut records = Vec::new();
        let mut repairs = Vec::new();
        loop {
            let record = app.next().await;
            let terminal = record["type"] == "history-end" || record["type"] == "history-end-parts";
            assert!(serde_json::to_vec(&record).unwrap().len() < 4096);
            if record["type"] == "history-repair-part" {
                assert_eq!(record["group"], 1);
                assert_eq!(record["index"], repairs.len());
                repairs.push(record["work"].clone());
            }
            records.push(record.clone());
            if terminal {
                let mut rebuilt = record;
                if seconds == 16 {
                    assert!(serde_json::to_vec(expected).unwrap().len() + 1 > 4096);
                    assert_eq!(rebuilt["type"], "history-end-parts");
                    assert_eq!(rebuilt["repair_count"], repairs.len());
                    rebuilt.as_object_mut().unwrap().remove("repair_count");
                    rebuilt.as_object_mut().unwrap().remove("group");
                    rebuilt["type"] = "history-end".into();
                    rebuilt["unresolved_repairs"] = json!(repairs);
                } else {
                    assert!(repairs.is_empty());
                }
                assert_eq!(&rebuilt, expected);
                break;
            }
        }
        records.extend(app.finish(true).await);
        if seconds == 16 {
            let sample = std::env::var_os("E2C_SAMPLE_PATH");
            if let Some(path) = sample {
                let body: String = records.iter().map(|v| format!("{v}\n")).collect();
                std::fs::write(path, body).unwrap();
            }
        }
        timeout(Duration::from_secs(1), relay)
            .await
            .unwrap()
            .unwrap();
    }
}

#[tokio::test]
async fn tui_rejects_invalid_cache_before_terminal_setup_and_network() {
    let (listener, url) = listener().await;
    let cache = Cache::new(&NOTE.replace("mining", "tampered"));
    let mut input = args(&cache, &[url], 100);
    input.push("--tui".into());
    let output = Command::new(env!("CARGO_BIN_EXE_pipsqueak"))
        .args(input)
        .output()
        .await
        .unwrap();
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("verification failed"));
    assert!(
        timeout(Duration::from_millis(20), listener.accept())
            .await
            .is_err()
    );
}

#[test]
fn tui_optional_modes_rejected_headless_modes_preserved() {
    let cache = Cache::new("");
    let base = args(&cache, &["ws://127.0.0.1:12345".into()], 100);
    assert!(!Config::parse(base.clone()).unwrap().tui());
    let mut tui = base.clone();
    tui.insert(0, "--tui".into());
    assert!(Config::parse(tui.clone()).unwrap().tui());
    tui.push("--tui".into());
    assert!(Config::parse(tui).is_err());
    for attempts in ["0", "1", "3"] {
        let mut input = base.clone();
        input.extend([
            "--tui".into(),
            "--reconnect-attempts".into(),
            attempts.into(),
        ]);
        assert!(Config::parse(input).unwrap().tui());
    }
    {
        let options = vec!["--secondary-author".into(), "0".repeat(64)];
        let mut input = base.clone();
        input.extend(options);
        assert!(Config::parse(input.clone()).is_ok());
        input.push("--tui".into());
        assert!(Config::parse(input.clone()).unwrap().tui());
        input.extend(["--secondary-author".into(), "1".repeat(64)]);
        assert!(Config::parse(input).is_err());
        let mut malformed = base.clone();
        malformed.extend([
            "--tui".into(),
            "--secondary-author".into(),
            "not-an-author".into(),
        ]);
        assert!(Config::parse(malformed).is_err());
    }
}

#[tokio::test]
async fn tui_stderr_preserves_append_and_shared_regular_file_offset() {
    use std::io::{Read, Seek, Write};
    for append in [true, false] {
        let cache = Cache::new("previous lines\n");
        let mut file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .append(append)
            .open(&cache.0)
            .unwrap();
        file.seek(std::io::SeekFrom::End(0)).unwrap();
        let previous = file.stream_position().unwrap();
        let status = Command::new(env!("CARGO_BIN_EXE_pipsqueak"))
            .args(["--tui", "--unknown\x1b]52;attack\x07", "bad"])
            .stderr(Stdio::from(file.try_clone().unwrap()))
            .stdout(Stdio::null())
            .stdin(Stdio::null())
            .status()
            .await
            .unwrap();
        assert!(!status.success());
        let position = file.stream_position().unwrap();
        assert!(
            position > previous,
            "stderr must advance inherited shared offset"
        );
        file.write_all(b"after diagnostic\n").unwrap();
        file.rewind().unwrap();
        let mut body = String::new();
        file.read_to_string(&mut body).unwrap();
        assert!(
            body.starts_with("previous lines\n"),
            "stderr overwrote earlier file bytes"
        );
        assert!(body.ends_with("after diagnostic\n"));
        assert_eq!(body.matches("pipsqueak:").count(), 1);
        assert!(body.contains("\\u{1b}]52;attack\\u{7}"));
        assert!(!body.contains('\x1b'));
        assert!(!body.contains('\x07'));
    }
}

#[tokio::test]
async fn tui_stderr_full_pipe_does_not_block_or_change_shared_flags() {
    use std::{io::Write, os::fd::OwnedFd};
    let (_reader, writer) = std::io::pipe().unwrap();
    let mut file = std::fs::File::from(OwnedFd::from(writer));
    let flags = rustix::fs::fcntl_getfl(&file).unwrap();
    rustix::fs::fcntl_setfl(&file, flags | rustix::fs::OFlags::NONBLOCK).unwrap();
    loop {
        match file.write(&[b'x'; 4096]) {
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
            Err(e) => panic!("{e}"),
        }
    }
    rustix::fs::fcntl_setfl(&file, flags).unwrap();
    let status = timeout(
        Duration::from_secs(1),
        Command::new(env!("CARGO_BIN_EXE_pipsqueak"))
            .args(["--tui", "--unknown", "bad"])
            .kill_on_drop(true)
            .stderr(Stdio::from(file.try_clone().unwrap()))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .status(),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(!status.success());
    assert_eq!(rustix::fs::fcntl_getfl(&file).unwrap(), flags);
}

#[tokio::test]
async fn tui_owned_pty_restores_once_on_quit_and_signals() {
    use rustix::{
        fs::OFlags,
        pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt},
    };
    use std::{
        io::{Read, Write},
        os::unix::{ffi::OsStrExt, fs::OpenOptionsExt},
    };
    use tokio::io::unix::AsyncFd;
    const RESTORE: &[u8] = b"\x1b[0m\x1b[?25h\x1b[?7h\x1b[?1049l";
    for signal in [None, Some("-INT"), Some("-TERM"), Some("-HUP")] {
        let master =
            openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY | OpenptFlags::CLOEXEC).unwrap();
        grantpt(&master).unwrap();
        unlockpt(&master).unwrap();
        let name = ptsname(&master, Vec::new()).unwrap();
        let slave = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(OFlags::NOCTTY.bits() as i32)
            .open(std::ffi::OsStr::from_bytes(name.to_bytes()))
            .unwrap();
        rustix::termios::tcsetwinsize(
            &slave,
            rustix::termios::Winsize {
                ws_row: 24,
                ws_col: 100,
                ws_xpixel: 0,
                ws_ypixel: 0,
            },
        )
        .unwrap();
        let saved = rustix::termios::tcgetattr(&slave).unwrap();
        let master = std::fs::File::from(master);
        let flags = rustix::fs::fcntl_getfl(&master).unwrap();
        rustix::fs::fcntl_setfl(&master, flags | OFlags::NONBLOCK).unwrap();
        // SAFETY: AsyncFd owns master; descriptor never replaced.
        let master = unsafe { AsyncFd::register(master) }
            .map_err(|e| e.into_parts().1)
            .unwrap();
        let (listener, url) = listener().await;
        let server = tokio::spawn(relay(listener, "slow", false));
        let cache = Cache::new(NOTE);
        let mut input = args(&cache, &[url], 1000);
        input.push("--tui".into());
        let mut child = Command::new(env!("CARGO_BIN_EXE_pipsqueak"))
            .args(input)
            .stdin(Stdio::from(slave.try_clone().unwrap()))
            .stdout(Stdio::from(slave.try_clone().unwrap()))
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let mut output = Vec::new();
        timeout(Duration::from_secs(3), async {
            loop {
                let mut ready = master.readable().await.unwrap();
                let mut bytes = [0; 8192];
                if let Ok(result) = ready.try_io(|fd| fd.get_ref().read(&mut bytes)) {
                    let n = result.unwrap();
                    assert!(n > 0);
                    output.extend_from_slice(&bytes[..n]);
                    assert!(output.len() < 256 * 1024);
                    if output
                        .windows(b"It's just me mining my own business".len())
                        .any(|w| w == b"It's just me mining my own business")
                    {
                        break;
                    }
                }
            }
        })
        .await
        .unwrap();
        // Require live relay work before stop; ensures normal driver cleanup runs.
        // Observe the first relay report in UI bytes, without parsing any JSONL.
        timeout(Duration::from_secs(3), async {
            while !output
                .windows(b"live eose".len())
                .any(|w| w == b"live eose")
            {
                let mut ready = master.readable().await.unwrap();
                let mut bytes = [0; 8192];
                if let Ok(result) = ready.try_io(|fd| fd.get_ref().read(&mut bytes)) {
                    let n = result.unwrap();
                    assert!(n > 0);
                    output.extend_from_slice(&bytes[..n]);
                    assert!(output.len() < 256 * 1024);
                }
            }
        })
        .await
        .unwrap();
        if let Some(signal) = signal {
            assert!(
                Command::new("/bin/kill")
                    .args([signal, &child.id().unwrap().to_string()])
                    .status()
                    .await
                    .unwrap()
                    .success()
            );
        } else {
            master.get_ref().write_all(b"q").unwrap();
        }
        assert!(
            timeout(Duration::from_secs(2), child.wait())
                .await
                .unwrap()
                .unwrap()
                .success()
        );
        timeout(Duration::from_secs(1), server)
            .await
            .unwrap()
            .unwrap();
        loop {
            let mut bytes = [0; 8192];
            match master.get_ref().read(&mut bytes) {
                Ok(0) => break,
                Ok(n) => output.extend_from_slice(&bytes[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(e) => panic!("{e}"),
            }
        }
        assert_eq!(
            output
                .windows(RESTORE.len())
                .filter(|w| *w == RESTORE)
                .count(),
            1,
            "successful terminal exit must restore once"
        );
        let restored = rustix::termios::tcgetattr(&slave).unwrap();
        assert_eq!(restored.input_modes, saved.input_modes);
        assert_eq!(restored.output_modes, saved.output_modes);
        assert_eq!(restored.control_modes, saved.control_modes);
        assert_eq!(restored.local_modes, saved.local_modes);
        assert_eq!(
            format!("{:?}", restored.special_codes),
            format!("{:?}", saved.special_codes)
        );
    }
}

#[tokio::test]
async fn tui_signal_during_stalled_startup_exits_and_restores_termios() {
    use rustix::{
        fs::OFlags,
        pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt},
        termios::{self, LocalModes},
    };
    use std::{
        io::Write,
        os::unix::{ffi::OsStrExt, fs::OpenOptionsExt},
    };
    for signal in ["-INT", "-TERM", "-HUP"] {
        let master =
            openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY | OpenptFlags::CLOEXEC).unwrap();
        grantpt(&master).unwrap();
        unlockpt(&master).unwrap();
        let name = ptsname(&master, Vec::new()).unwrap();
        let mut slave = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(OFlags::NOCTTY.bits() as i32)
            .open(std::ffi::OsStr::from_bytes(name.to_bytes()))
            .unwrap();
        termios::tcsetwinsize(
            &slave,
            termios::Winsize {
                ws_row: 24,
                ws_col: 100,
                ws_xpixel: 0,
                ws_ypixel: 0,
            },
        )
        .unwrap();
        let mut saved = termios::tcgetattr(&slave).unwrap();
        // Keep IXON off before suspending output. Raw entry must not resume it
        // merely by disabling software input flow control.
        saved.input_modes.remove(termios::InputModes::IXON);
        termios::tcsetattr(&slave, termios::OptionalActions::Now, &saved).unwrap();
        termios::tcflow(&slave, termios::Action::OOff).unwrap();
        let flags = rustix::fs::fcntl_getfl(&slave).unwrap();
        rustix::fs::fcntl_setfl(&slave, flags | OFlags::NONBLOCK).unwrap();
        loop {
            match slave.write(&[b'x'; 4096]) {
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(e) => panic!("{e}"),
            }
        }
        rustix::fs::fcntl_setfl(&slave, flags).unwrap();
        let (listener, url) = listener().await;
        let cache = Cache::new(NOTE);
        let mut input = args(&cache, &[url], 1000);
        input.push("--tui".into());
        let mut child = Command::new(env!("CARGO_BIN_EXE_pipsqueak"))
            .args(input)
            .stdin(Stdio::from(slave.try_clone().unwrap()))
            .stdout(Stdio::from(slave.try_clone().unwrap()))
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        // Observe raw entry, leave master entirely undrained, then signal immediately.
        timeout(Duration::from_secs(1), async {
            while termios::tcgetattr(&slave)
                .unwrap()
                .local_modes
                .contains(LocalModes::ECHO)
            {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .unwrap();
        assert!(
            Command::new("/bin/kill")
                .args([signal, &child.id().unwrap().to_string()])
                .status()
                .await
                .unwrap()
                .success()
        );
        // Saturated output cannot promise terminal escape restoration. Exit must remain bounded.
        let status = timeout(Duration::from_secs(2), child.wait())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            status.code(),
            Some(1),
            "blocked restoration must report failure"
        );
        let restored = termios::tcgetattr(&slave).unwrap();
        assert_eq!(format!("{restored:?}"), format!("{saved:?}"));
        assert!(
            timeout(Duration::from_millis(10), listener.accept())
                .await
                .is_err()
        );
        termios::tcflow(&slave, termios::Action::OOn).unwrap();
        drop(master);
    }
}

struct CheckpointDir(PathBuf);
impl CheckpointDir {
    fn new() -> Self {
        Self::under(&std::env::temp_dir()).unwrap()
    }

    // Successful gap and two-process round trips use real pipes and the same 100 ms
    // drain bound. Avoid making that success depend on persistent-disk fsync
    // latency when Linux tmpfs is available. All GapRestart cases, including
    // conflicts, share this fixture. Ordinary-disk and failure controls still use
    // the ordinary temporary directory. This is not a durability or
    // scheduling guarantee; unsupported or unavailable tmpfs falls back.
    fn gap_fixture() -> Self {
        Self::gap_fixture_at(std::path::Path::new("/dev/shm"))
    }

    fn gap_fixture_at(preferred: &std::path::Path) -> Self {
        const TMPFS_MAGIC: u64 = 0x0102_1994;
        if rustix::fs::statfs(preferred).is_ok_and(|stat| stat.f_type as u64 == TMPFS_MAGIC)
            && let Ok(directory) = Self::under(preferred)
        {
            return directory;
        }
        Self::new()
    }

    fn under(root: &std::path::Path) -> std::io::Result<Self> {
        use std::os::unix::fs::DirBuilderExt;
        let p = root.join(format!(
            "timeline-restart-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::DirBuilder::new().mode(0o700).create(&p)?;
        Ok(Self(p))
    }
}
impl Drop for CheckpointDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn gap_fixture_is_private_distinct_and_removed() {
    use std::os::unix::fs::PermissionsExt;
    // Prove the preferred branch is used, rather than merely accepting fallback.
    let shared = std::path::Path::new("/dev/shm");
    if rustix::fs::statfs(shared).is_ok_and(|stat| stat.f_type as u64 == 0x0102_1994)
        && let Ok(probe) = CheckpointDir::under(shared)
    {
        let selected = CheckpointDir::gap_fixture_at(&probe.0);
        assert_eq!(selected.0.parent(), Some(probe.0.as_path()));
        assert_eq!(
            std::fs::symlink_metadata(&selected.0)
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
        let child = selected.0.clone();
        let parent = probe.0.clone();
        drop(selected);
        assert!(!child.exists());
        drop(probe);
        assert!(!parent.exists());
    }
    let first = CheckpointDir::gap_fixture();
    let second = CheckpointDir::gap_fixture();
    assert_ne!(first.0, second.0);
    assert_eq!(
        std::fs::symlink_metadata(&first.0)
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
    let path = first.0.clone();
    std::fs::write(path.join("owned"), b"fixture").unwrap();
    drop(first);
    assert!(!path.exists());
    assert!(second.0.is_dir());
}

#[test]
fn gap_fixture_falls_back_without_changing_ordinary_checkpoint_root() {
    let ordinary = CheckpointDir::new();
    let fallback = CheckpointDir::gap_fixture_at(&ordinary.0.join("absent"));
    assert_eq!(ordinary.0.parent(), Some(std::env::temp_dir().as_path()));
    assert_eq!(fallback.0.parent(), ordinary.0.parent());
    assert_ne!(fallback.0, ordinary.0);
}

#[tokio::test]
async fn checkpoint_two_process_live_restore_keeps_sources_and_fresh_scope() {
    // This checks restored sources/scope, not persistent-disk sync latency.
    let directory = CheckpointDir::gap_fixture();
    let saved = directory.0.join("saved");
    let cache = Cache::new("");
    let (first, old_url) = listener().await;
    let peer = tokio::spawn(relay(first, "eose", true));
    let mut options = args(&cache, std::slice::from_ref(&old_url), 1000);
    options.extend(["--checkpoint-out".into(), saved.to_str().unwrap().into()]);
    let mut app = App::start(&options);
    eprintln!(
        "checkpoint phase=A pid={:?} action=start-save",
        app.child.id()
    );
    loop {
        let r = app.next().await;
        if r["type"] == "snapshot" && r["ids"] == json!([ID]) {
            break;
        }
    }
    eprintln!(
        "checkpoint phase=A pid={:?} action=stop-save",
        app.child.id()
    );
    app.try_finish_observed(true, Duration::from_secs(3), "A/save")
        .await
        .unwrap();
    eprintln!("checkpoint phase=A action=stopped-save");
    timeout(Duration::from_secs(3), peer)
        .await
        .unwrap()
        .unwrap();
    let image: Value = serde_json::from_slice(&std::fs::read(&saved).unwrap()).unwrap();
    assert_eq!(
        image["rows"][0]["seen_on"],
        json!([url::Url::parse(&old_url).unwrap().to_string()])
    );
    let (second, new_url) = listener().await;
    let peer = tokio::spawn(relay(second, "eose", false));
    let mut options = args(&cache, &[new_url], 1000);
    options[0] = "--checkpoint-in".into();
    options[1] = saved.to_str().unwrap().into();
    let mut app = App::start(&options);
    eprintln!(
        "checkpoint phase=B pid={:?} action=start-restore",
        app.child.id()
    );
    assert_eq!(
        app.next().await,
        json!({"type":"snapshot","phase":"cache","ids":[ID]})
    );
    // Await current demand rather than treating restored rows as permission to skip it.
    loop {
        let r = app.next().await;
        if r["type"] == "live" && r["end"] == "eose" {
            break;
        }
    }
    eprintln!(
        "checkpoint phase=B pid={:?} action=eof-restore",
        app.child.id()
    );
    app.try_finish_observed(false, Duration::from_secs(3), "B/restore")
        .await
        .unwrap();
    eprintln!("checkpoint phase=B action=stopped-restore");
    timeout(Duration::from_secs(3), peer)
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn checkpoint_invalid_input_refuses_before_contact_and_save_failure_has_no_stopped() {
    let dir = CheckpointDir::new();
    let saved = dir.0.join("saved");
    std::fs::write(&saved, b"{truncated").unwrap();
    let cache = Cache::new(NOTE);
    let (socket, url) = listener().await;
    let mut options = args(&cache, std::slice::from_ref(&url), 1000);
    options[0] = "--checkpoint-in".into();
    options[1] = saved.to_str().unwrap().into();
    let output = timeout(
        Duration::from_secs(3),
        Command::new(env!("CARGO_BIN_EXE_pipsqueak"))
            .args(&options)
            .output(),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert!(
        timeout(Duration::from_millis(50), socket.accept())
            .await
            .is_err()
    );
    // Existing destinations are refused before any contact.
    let mut options = args(&cache, std::slice::from_ref(&url), 1000);
    options.extend(["--checkpoint-out".into(), saved.to_str().unwrap().into()]);
    let output = timeout(
        Duration::from_secs(3),
        Command::new(env!("CARGO_BIN_EXE_pipsqueak"))
            .args(&options)
            .output(),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert!(
        timeout(Duration::from_millis(50), socket.accept())
            .await
            .is_err()
    );
    // Atomic SDK no-clobber remains authoritative against a conflict AFTER admission.
    let conflict = dir.0.join("late-conflict");
    let peer = tokio::spawn(relay(socket, "eose", false));
    let mut options = args(&cache, &[url], 1000);
    options.extend(["--checkpoint-out".into(), conflict.to_str().unwrap().into()]);
    let mut app = App::start(&options);
    loop {
        let row = app.next().await;
        if row["type"] == "live" && row["end"] == "eose" {
            break;
        }
    }
    let original = b"external generation after admission";
    std::fs::write(&conflict, original).unwrap();
    app.input.take();
    let mut stdout = Vec::new();
    timeout(
        Duration::from_secs(3),
        app.output.reader.read_to_end(&mut stdout),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(
        !timeout(Duration::from_secs(3), app.child.wait())
            .await
            .unwrap()
            .unwrap()
            .success()
    );
    assert!(
        !stdout
            .windows(b"\"stopped\"".len())
            .any(|w| w == b"\"stopped\"")
    );
    assert_eq!(std::fs::read(conflict).unwrap(), original);
    timeout(Duration::from_secs(3), peer)
        .await
        .unwrap()
        .unwrap();
}

#[test]
fn checkpoint_loader_preserves_hidden_profile_rank_and_private_bounds() {
    use applecider::{
        event::{Event, VerifiedEvent},
        store::EventStore,
        streams::Capacity,
    };
    use nostr::prelude::*;
    let alice = Keys::generate();
    let bob = Keys::generate();
    let profile = |keys: &Keys, stamp| {
        let v = serde_json::to_value(
            EventBuilder::new(Kind::Metadata, "{\"name\":\"restart\"}")
                .custom_created_at(Timestamp::from_secs(stamp))
                .finalize(keys)
                .unwrap(),
        )
        .unwrap();
        VerifiedEvent::try_from(serde_json::from_value::<Event>(v).unwrap()).unwrap()
    };
    let dir = CheckpointDir::new();
    let path = dir.0.join("rank");
    let mut original = EventStore::new().with_event_capacity(Capacity::new(1).unwrap());
    assert!(
        original
            .insert(profile(&alice, 42), None, 100)
            .profile_changed
    );
    assert!(
        original
            .insert(profile(&bob, 50), None, 100)
            .profile_changed
    );
    original.save_checkpoint(&path, 16 * 1024 * 1024).unwrap();
    let mut image: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    image["capacity"] = json!(65537);
    std::fs::write(&path, serde_json::to_vec(&image).unwrap()).unwrap();
    let cache = Cache::new("");
    let mut options = args(&cache, &["ws://127.0.0.1:12345".into()], 100);
    options[0] = "--checkpoint-in".into();
    options[1] = path.to_str().unwrap().into();
    let mut restored = load_cache(&Config::parse(options.clone()).unwrap()).unwrap();
    assert_eq!(restored.revision(), original.revision());
    let reexport = dir.0.join("bounded");
    restored
        .save_checkpoint(&reexport, 16 * 1024 * 1024)
        .unwrap();
    let image: Value = serde_json::from_slice(&std::fs::read(reexport).unwrap()).unwrap();
    assert_eq!(image["capacity"], 65536);
    assert_eq!(
        restored
            .profile(&bob.public_key().to_hex())
            .unwrap()
            .current()
            .unwrap()
            .as_event()
            .created_at,
        50
    );
    assert!(
        restored
            .profile(&alice.public_key().to_hex())
            .and_then(|p| p.current())
            .is_none()
    );
    assert!(
        !restored
            .insert(profile(&alice, 41), None, 100)
            .profile_changed
    );
    // Retaining just rows and rebuilding current slots would incorrectly accept rank 41.
    assert!(
        restored
            .profile(&alice.public_key().to_hex())
            .and_then(|p| p.current())
            .is_none()
    );
    let file = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
    file.set_len(16 * 1024 * 1024 + 1).unwrap();
    assert!(load_cache(&Config::parse(options.clone()).unwrap()).is_err());
    options.extend(["--cache".into(), cache.0.to_str().unwrap().into()]);
    assert!(Config::parse(options).is_err());
}

#[tokio::test]
async fn checkpoint_stop_before_admission_saves_without_contact() {
    let dir = CheckpointDir::new();
    let saved = dir.0.join("initial");
    let cache = Cache::new(NOTE);
    let (socket, url) = listener().await;
    let mut options = args(&cache, &[url], 1000);
    options.extend(["--checkpoint-out".into(), saved.to_str().unwrap().into()]);
    let config = Config::parse(options).unwrap();
    let store = load_cache(&config).unwrap();
    let mut output = Vec::new();
    pipsqueak::run(config, store, &mut output, async { Ok(()) })
        .await
        .unwrap();
    let records: Vec<Value> = output
        .split(|b| *b == b'\n')
        .filter(|r| !r.is_empty())
        .map(|r| serde_json::from_slice(r).unwrap())
        .collect();
    assert_eq!(records.last().unwrap()["type"], "stopped");
    assert!(
        applecider::store::EventStore::load_checkpoint(&saved, 16 * 1024 * 1024)
            .unwrap()
            .get(ID)
            .is_some()
    );
    assert!(
        timeout(Duration::from_millis(50), socket.accept())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn checkpoint_output_preflight_refuses_existing_nonprivate_and_directory_spellings() {
    use std::os::unix::fs::PermissionsExt;
    let dir = CheckpointDir::new();
    let cache = Cache::new(NOTE);
    let existing = dir.0.join("existing");
    std::fs::write(&existing, b"keep").unwrap();
    let public = dir.0.join("public");
    std::fs::create_dir(&public).unwrap();
    std::fs::set_permissions(&public, std::fs::Permissions::from_mode(0o755)).unwrap();
    let (socket, url) = listener().await;
    for path in [
        existing.to_string_lossy().into_owned(),
        format!("{}/next/", dir.0.display()),
        format!("{}/next/.", dir.0.display()),
        public.join("fresh").to_string_lossy().into_owned(),
    ] {
        let mut options = args(&cache, std::slice::from_ref(&url), 1000);
        options.extend(["--checkpoint-out".into(), path]);
        let output = timeout(
            Duration::from_secs(3),
            Command::new(env!("CARGO_BIN_EXE_pipsqueak"))
                .args(options)
                .kill_on_drop(true)
                .output(),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        assert!(
            timeout(Duration::from_millis(50), socket.accept())
                .await
                .is_err()
        );
    }
    assert_eq!(std::fs::read(existing).unwrap(), b"keep");
}

#[tokio::test]
async fn checkpoint_save_rechecks_parent_after_startup_preflight() {
    use std::os::unix::fs::PermissionsExt;
    let dir = CheckpointDir::new();
    let saved = dir.0.join("changed-parent");
    let cache = Cache::new(NOTE);
    let (socket, url) = listener().await;
    let mut options = args(&cache, &[url], 1000);
    options.extend(["--checkpoint-out".into(), saved.to_str().unwrap().into()]);
    let config = Config::parse(options).unwrap();
    let store = load_cache(&config).unwrap();
    std::fs::set_permissions(&dir.0, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut output = Vec::new();
    let error = pipsqueak::run(config, store, &mut output, async { Ok(()) })
        .await
        .unwrap_err();
    assert!(error.to_string().contains("trusted private parent"));
    assert!(!saved.exists());
    assert!(!String::from_utf8(output).unwrap().contains("stopped"));
    assert!(
        timeout(Duration::from_millis(50), socket.accept())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn synchronous_public_apis_keep_fifty_ids_with_tui_config_and_ready_stop() {
    let (author, mut primary) = signed_notes(56);
    let (secondary, mut other) = signed_notes(56);
    primary.sort_by_key(|event| event["id"].as_str().unwrap().to_owned());
    other.sort_by_key(|event| event["id"].as_str().unwrap().to_owned());
    let cache = Cache::new(
        &primary
            .iter()
            .chain(&other)
            .map(|event| format!("{event}\n"))
            .collect::<String>(),
    );
    let peer = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    peer.set_nonblocking(true).unwrap();
    for commands in [false, true] {
        let mut input = args(
            &cache,
            &[format!("ws://{}", peer.local_addr().unwrap())],
            1000,
        );
        let index = input.iter().position(|value| value == "--author").unwrap() + 1;
        input[index] = author.clone();
        input.extend([
            "--tui".into(),
            "--secondary-author".into(),
            secondary.clone(),
        ]);
        let config = Config::parse(input).unwrap();
        let store = load_cache(&config).unwrap();
        let mut output = Vec::new();
        if commands {
            let (_tx, rx) = tokio::sync::oneshot::channel();
            pipsqueak::run_with_commands(config, store, &mut output, async { Ok(()) }, rx)
                .await
                .unwrap();
        } else {
            pipsqueak::run(config, store, &mut output, async { Ok(()) })
                .await
                .unwrap();
        }
        let records = String::from_utf8(output)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(records.first().unwrap()["type"], "snapshot");
        assert_eq!(records.last().unwrap()["type"], "stopped");
        for (kind, rows) in [("snapshot", &primary), ("secondary-snapshot", &other)] {
            let record = records
                .iter()
                .find(|record| record["type"] == kind)
                .unwrap();
            assert_eq!(record["phase"], "cache");
            assert_eq!(
                record["ids"],
                json!(
                    rows[..50]
                        .iter()
                        .map(|event| event["id"].clone())
                        .collect::<Vec<_>>()
                ),
                "synchronous writer must retain newest-50 contract despite tui config"
            );
        }
        assert_eq!(
            peer.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
}

struct StopAfterSecondary {
    bytes: Vec<u8>,
    fresh: Value,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
}
impl std::io::Write for StopAfterSecondary {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if self.bytes.len().saturating_add(bytes.len()) > OUTPUT_BYTES {
            return Err(std::io::Error::other("public writer test byte budget"));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        let last = self
            .bytes
            .split(|byte| *byte == b'\n')
            .rfind(|line| !line.is_empty());
        if let Some(last) = last {
            let record: Value = serde_json::from_slice(last)?;
            if record["type"] == "secondary-snapshot"
                && record["phase"] == "live"
                && record["ids"]
                    .as_array()
                    .is_some_and(|ids| ids.contains(&self.fresh))
                && let Some(stop) = self.stop.take()
            {
                let _ = stop.send(());
            }
        }
        Ok(())
    }
}

#[tokio::test]
async fn synchronous_public_apis_follow_configured_secondary_despite_tui_config() {
    let (author, primary) = signed_notes(56);
    let (secondary, other) = signed_notes(56);
    let fresh = other
        .iter()
        .min_by_key(|event| event["id"].as_str().unwrap())
        .unwrap()
        .clone();
    let cache = Cache::new(
        &primary
            .iter()
            .chain(other.iter().filter(|event| event["id"] != fresh["id"]))
            .map(|event| format!("{event}\n"))
            .collect::<String>(),
    );
    for commands in [false, true] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        let expected = vec![
            json!({"authors":[author],"kinds":[1],"limit":50}),
            json!({"authors":[author],"kinds":[0],"limit":1}),
            json!({"authors":[secondary],"kinds":[1],"limit":50}),
        ];
        let expected_peer = expected.clone();
        let note = fresh.clone();
        let peer = tokio::spawn(async move {
            timeout(Duration::from_secs(3), async {
                let (stream, _) = listener.accept().await.map_err(|error| error.to_string())?;
                let mut socket = accept_async(stream)
                    .await
                    .map_err(|error| error.to_string())?;
                let mut queries = Vec::new();
                let mut ids = Vec::new();
                while let Some(message) = socket.next().await {
                    let message = message.map_err(|error| error.to_string())?;
                    if message.is_close() {
                        break;
                    }
                    if !message.is_text() {
                        continue;
                    }
                    let record: Value = serde_json::from_str(message.to_text().unwrap())
                        .map_err(|error| error.to_string())?;
                    if record[0] == "REQ" {
                        if record.as_array().map(Vec::len) != Some(3)
                            || !expected_peer.contains(&record[2])
                            || queries.contains(&record[2])
                        {
                            return Err("public API selector changed or duplicated".to_owned());
                        }
                        queries.push(record[2].clone());
                        ids.push(record[1].clone());
                        if record[2] == expected_peer[2] {
                            socket
                                .send(Message::Text(
                                    json!(["EVENT", record[1], note]).to_string().into(),
                                ))
                                .await
                                .map_err(|error| error.to_string())?;
                        }
                    } else if record[0] != "CLOSE" || !ids.contains(&record[1]) {
                        return Err("public API peer received unexpected command".to_owned());
                    }
                }
                Ok::<_, String>(queries)
            })
            .await
            .map_err(|_| "public API peer cleanup deadline".to_owned())?
        });
        let mut input = args(&cache, &[url], 1000);
        let index = input.iter().position(|value| value == "--author").unwrap() + 1;
        input[index] = author.clone();
        input.extend([
            "--tui".into(),
            "--secondary-author".into(),
            secondary.clone(),
        ]);
        let config = Config::parse(input).unwrap();
        let store = load_cache(&config).unwrap();
        let (tx, rx) = tokio::sync::oneshot::channel();
        let mut writer = StopAfterSecondary {
            bytes: Vec::new(),
            fresh: fresh["id"].clone(),
            stop: Some(tx),
        };
        let stop = async {
            timeout(Duration::from_secs(2), rx)
                .await
                .map_err(|_| "configured secondary follow missing in synchronous API")??;
            Ok(())
        };
        let run = async {
            if commands {
                let (_tx, rx) = tokio::sync::oneshot::channel();
                pipsqueak::run_with_commands(config, store, &mut writer, stop, rx).await
            } else {
                pipsqueak::run(config, store, &mut writer, stop).await
            }
        };
        let result = timeout(Duration::from_secs(5), run).await;
        let peer = timeout(Duration::from_secs(3), peer).await;
        assert!(
            result.unwrap().is_ok(),
            "configured secondary follow missing in synchronous API"
        );
        let queries = peer.unwrap().unwrap().unwrap();
        assert_eq!(queries.len(), expected.len());
        assert!(expected.iter().all(|query| queries.contains(query)));
        let records = String::from_utf8(writer.bytes)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(records.last().unwrap()["type"], "stopped");
        for record in records.iter().filter(|record| {
            matches!(
                record["type"].as_str(),
                Some("snapshot" | "secondary-snapshot")
            )
        }) {
            assert_eq!(
                record["ids"].as_array().unwrap().len(),
                50,
                "public JSON writer projection bound changed"
            );
        }
    }
}

struct GapRestart {
    directory: CheckpointDir,
    primary: std::net::TcpListener,
    repair: std::net::TcpListener,
    rows: Vec<Value>,
    restore: Vec<String>,
}

impl GapRestart {
    fn peer(socket: &std::net::TcpListener) -> TcpListener {
        TcpListener::from_std(socket.try_clone().unwrap()).unwrap()
    }

    fn url(&self) -> String {
        format!("ws://{}", self.primary.local_addr().unwrap())
    }

    fn no_contact(&self) {
        for socket in [&self.primary, &self.repair] {
            assert_eq!(
                socket.accept().unwrap_err().kind(),
                std::io::ErrorKind::WouldBlock
            );
        }
    }

    async fn saved() -> Self {
        use nostr::prelude::*;
        let keys = Keys::generate();
        let mut rows: Vec<Value> = [100, 100, 100, 99, 99, 98]
            .into_iter()
            .enumerate()
            .map(|(i, t)| {
                serde_json::to_value(
                    EventBuilder::new(Kind::TextNote, format!("tie {i}"))
                        .custom_created_at(Timestamp::from_secs(t))
                        .finalize(&keys)
                        .unwrap(),
                )
                .unwrap()
            })
            .collect();
        rows.sort_by_key(|r| {
            (
                std::cmp::Reverse(r["created_at"].as_u64().unwrap()),
                r["id"].as_str().unwrap().to_owned(),
            )
        });

        let directory = CheckpointDir::gap_fixture();
        let (socket, url) = listener().await;
        let primary = socket.into_std().unwrap();
        let (socket, other) = listener().await;
        let repair = socket.into_std().unwrap();
        let cache = Cache::new("");
        let mut writer = history_args(&cache, &[url], &keys.public_key().to_hex(), 6, 4000);
        let mut restore = writer.clone();
        restore.truncate(
            restore
                .iter()
                .position(|s| s == "--history-requests")
                .unwrap(),
        );
        let store = directory.0.join("state").to_str().unwrap().to_owned();
        let bundle = directory.0.join("gaps").to_str().unwrap().to_owned();
        restore[0] = "--checkpoint-in".into();
        restore[1] = store.clone();
        restore.extend(["--history-gaps-in".into(), bundle.clone()]);
        writer.extend([
            "--relay".into(),
            other.clone(),
            "--repair-relay".into(),
            other,
            "--checkpoint-out".into(),
            store,
            "--history-gaps-out".into(),
            bundle,
        ]);
        let p = tokio::spawn(history_relay(
            Self::peer(&primary),
            rows.clone(),
            vec![2, 1],
            false,
            false,
            false,
        ));
        let r = tokio::spawn(history_relay(
            Self::peer(&repair),
            rows.clone(),
            vec![0],
            false,
            false,
            false,
        ));
        let mut app = App::start(&writer);
        let end = loop {
            let record = app.next().await;
            if record["type"] == "history-end" {
                break record;
            }
        };
        app.try_finish_observed(true, Duration::from_secs(3), "gap/save")
            .await
            .unwrap();
        let finite = |requests: Vec<Value>| {
            requests
                .into_iter()
                .filter(|f| f["since"].is_number())
                .map(|f| (f["since"].as_u64().unwrap(), f["until"].as_u64().unwrap()))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            finite(timeout(Duration::from_secs(3), p).await.unwrap().unwrap()),
            [(99, 101), (99, 100), (99, 99), (99, 99)]
        );
        assert_eq!(
            finite(timeout(Duration::from_secs(3), r).await.unwrap().unwrap()),
            [(100, 100), (99, 99)]
        );
        assert_eq!(end["requests"], 6);
        let work = end["unresolved_repairs"].as_array().unwrap();
        assert_eq!(work.len(), 2);
        for (job, second) in work.iter().zip([100, 99]) {
            assert_eq!(job["second"], second);
            assert_eq!(job["progress"]["kind"], "empty");
            assert_eq!(job["resolved"], false);
        }
        let case = Self {
            directory,
            primary,
            repair,
            rows,
            restore,
        };
        case.no_contact();
        case
    }

    async fn refused(&self, options: &[String]) -> String {
        let output = timeout(
            Duration::from_secs(3),
            Command::new(env!("CARGO_BIN_EXE_pipsqueak"))
                .args(options)
                .kill_on_drop(true)
                .output(),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(output.status.code(), Some(1));
        assert!(output.stdout.is_empty() && !output.stderr.is_empty());
        self.no_contact();
        String::from_utf8(output.stderr).unwrap()
    }
}

#[tokio::test]
async fn checkpoint_history_gaps_restore_after_empty_repair_without_replay() {
    use std::{fs, os::unix::fs::PermissionsExt};
    let case = GapRestart::saved().await;
    let dir = &case.directory.0;
    let original = || {
        ["state", "gaps/index.json", "gaps/99.json", "gaps/100.json"]
            .map(|name| fs::read(dir.join(name)).unwrap())
    };
    let before = original();
    let mut args = case.restore.clone();
    args.extend([
        "--checkpoint-out".into(),
        dir.join("next").to_str().unwrap().into(),
        "--history-gaps-out".into(),
        dir.join("next-gaps").to_str().unwrap().into(),
    ]);
    let peer = tokio::spawn(history_relay(
        GapRestart::peer(&case.primary),
        case.rows.clone(),
        vec![0],
        false,
        false,
        false,
    ));
    let mut app = App::start(&args);
    let mut records = Vec::new();
    loop {
        let row = app.next().await;
        records.push(row);
        if ["live", "profile"].iter().all(|kind| {
            records
                .iter()
                .any(|r| r["type"] == *kind && r["end"] == "eose")
        }) {
            break;
        }
    }
    records.extend(app.finish(false).await);
    let mut requests = timeout(Duration::from_secs(3), peer)
        .await
        .unwrap()
        .unwrap();
    requests.sort_by_key(|f| f["kinds"][0].as_u64());
    let author = &case.rows[0]["pubkey"];
    assert_eq!(
        json!(requests),
        json!([
            {"authors":[author],"kinds":[0],"limit":1},
            {"authors":[author],"kinds":[1],"limit":50}
        ])
    );
    case.no_contact();
    let expected = [0, 1, 3].map(|i| &case.rows[i]["id"]);
    let cached = records
        .iter()
        .find(|r| r["type"] == "snapshot" && r["phase"] == "cache")
        .unwrap();
    assert_eq!(cached["ids"], json!(expected));
    let primary = applecider::relay::RelayIdentity::try_new(case.url()).unwrap();
    let mut gaps: Vec<_> = records
        .iter()
        .filter(|r| r["type"] == "history-gap")
        .map(|r| &r["work"])
        .collect();
    gaps.sort_by_key(|w| w["second"].as_u64());
    assert_eq!(gaps.len(), 2);
    for (w, t) in gaps.iter().zip([99, 100]) {
        assert_eq!(w["second"], t);
        assert_eq!(w["status"], "restored");
        assert_eq!(
            applecider::relay::RelayIdentity::try_new(w["primary_relay"].as_str().unwrap())
                .unwrap(),
            primary
        );
        assert_eq!(w["repair_relay"], Value::Null);
        assert_eq!(w["resolved"], false);
        assert_eq!(
            w["pending"],
            json!({"authors":[author],"kinds":[1],"since":t,"until":t,"limit":4})
        );
    }
    let ends: Vec<_> = records
        .iter()
        .filter(|r| r["type"] == "history-end")
        .collect();
    assert_eq!(ends.len(), 1);
    let end = ends[0];
    assert_eq!(end["end"], "restored");
    assert_eq!(end["requests"], 0);
    assert_eq!(end["complete"], false);
    assert_eq!(end["primary_pending"], Value::Null);
    let unresolved = end["unresolved_repairs"].as_array().unwrap();
    assert_eq!(unresolved.len(), 2);
    assert!(gaps.into_iter().all(|w| unresolved.contains(w)));
    assert!(
        records
            .iter()
            .all(|r| r["type"] != "history-request" && r["type"] != "history-page")
    );
    assert_eq!(original(), before);
    assert_eq!(fs::read(dir.join("next")).unwrap(), before[0]);
    let query = serde_json::from_value(
        json!({"authors":[author],"kinds":[1],"since":99,"until":101,"limit":4}),
    )
    .unwrap();
    for name in ["gaps", "next-gaps"] {
        let path = dir.join(name);
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o077, 0);
        assert!(path.join("index.json").is_file());
        for second in [99, 100] {
            let file = path.join(format!("{second}.json"));
            let gap =
                applecider::sdk::HistoryGap::load(&file, 16 * 1024, &primary, &query).unwrap();
            assert_eq!(gap.second(), second);
        }
    }
}

#[tokio::test]
async fn checkpoint_history_gaps_reject_stale_state_and_scope_before_contact() {
    use std::fs;
    let case = GapRestart::saved().await;
    let args = &case.restore;
    let dir = &case.directory.0;
    for (flag, replacement) in [
        ("--author", AUTHOR.to_owned()),
        ("--relay", format!("{}/other", case.url())),
        ("--history-since", "98".to_owned()),
        ("--history-until", "102".to_owned()),
        ("--history-page-size", "5".to_owned()),
    ] {
        let mut changed = args.clone();
        changed[args.iter().position(|s| s == flag).unwrap() + 1] = replacement;
        case.refused(&changed).await;
    }
    // Same name and revision, different checkpoint inode.
    fs::rename(dir.join("state"), dir.join("prior")).unwrap();
    fs::copy(dir.join("prior"), dir.join("state")).unwrap();
    case.refused(args).await;
    fs::rename(dir.join("prior"), dir.join("state")).unwrap();
    for name in ["gaps/99.json", "gaps/index.json"] {
        let file = dir.join(name);
        let original = fs::read(&file).unwrap();
        fs::rename(&file, dir.join("held")).unwrap();
        case.refused(args).await;
        fs::rename(dir.join("held"), &file).unwrap();
        fs::write(&file, b"{").unwrap();
        case.refused(args).await;
        fs::write(&file, original).unwrap();
    }
    // Both records independently satisfy the original query.
    fs::copy(dir.join("gaps/100.json"), dir.join("gaps/99.json")).unwrap();
    case.refused(args).await;
    let mut tui = args.clone();
    tui.push("--tui".into());
    assert!(
        case.refused(&tui)
            .await
            .contains("wrong history gap second")
    );
}

#[tokio::test]
async fn checkpoint_history_gaps_save_conflict_preserves_prior_generation() {
    use std::{fs, os::unix::fs::DirBuilderExt};
    let case = GapRestart::saved().await;
    let dir = &case.directory.0;
    let original = fs::read(dir.join("state")).unwrap();
    let next = dir.join("next");
    let conflict = dir.join("claimed");
    let mut args = case.restore.clone();
    args.extend([
        "--checkpoint-out".into(),
        next.to_str().unwrap().into(),
        "--history-gaps-out".into(),
        conflict.to_str().unwrap().into(),
    ]);
    let config = Config::parse(args.clone()).unwrap();
    let store = load_cache(&config).unwrap();
    // Another writer claims the output after preflight, before a ready stop.
    fs::DirBuilder::new().mode(0o700).create(&conflict).unwrap();
    fs::write(conflict.join("index.json"), b"keep").unwrap();
    let mut out = Vec::new();
    assert!(
        pipsqueak::run(config, store, &mut out, async { Ok(()) })
            .await
            .is_err()
    );
    assert!(!String::from_utf8(out).unwrap().contains("stopped"));
    case.refused(&args).await;
    assert!(!next.exists());
    assert_eq!(fs::read(conflict.join("index.json")).unwrap(), b"keep");
    assert_eq!(fs::read_dir(conflict).unwrap().count(), 1);

    let partial = dir.join("partial");
    *args.last_mut().unwrap() = partial.to_str().unwrap().into();
    let config = Config::parse(args).unwrap();
    let store = load_cache(&config).unwrap();
    fs::write(dir.join("next.tmp"), b"occupied").unwrap();
    let mut out = Vec::new();
    let error = pipsqueak::run(config, store, &mut out, async { Ok(()) })
        .await
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("history gaps written without index")
    );
    assert!(!String::from_utf8(out).unwrap().contains("stopped"));
    assert!(!next.exists() && !partial.join("index.json").exists());
    assert!(partial.join("99.json").is_file() && partial.join("100.json").is_file());
    assert_eq!(fs::read(dir.join("next.tmp")).unwrap(), b"occupied");
    case.no_contact();
    assert_eq!(fs::read(dir.join("state")).unwrap(), original);
}

#[tokio::test]
async fn checkpoint_history_gaps_protect_inputs_and_require_explicit_paths() {
    use std::{fs, os::unix::fs::symlink};
    let case = GapRestart::saved().await;
    let dir = &case.directory.0;
    let input = dir.join("gaps");
    let alias = dir.join("alias");
    symlink(&input, &alias).unwrap();
    let flag = |path: PathBuf| path.to_str().unwrap().to_owned();
    let output = flag(dir.join("new"));
    for extra in [
        vec![
            "--history-requests".into(),
            "1".into(),
            "--history-deadline-ms".into(),
            "1000".into(),
        ],
        vec!["--history-gaps-out".into(), output.clone()],
        vec!["--checkpoint-out".into(), flag(alias.join("extra"))],
        vec![
            "--checkpoint-out".into(),
            output.clone(),
            "--history-gaps-out".into(),
            flag(input.join("extra")),
        ],
        vec![
            "--checkpoint-out".into(),
            output.clone(),
            "--history-gaps-out".into(),
            output.clone(),
        ],
        vec![
            "--checkpoint-out".into(),
            output.clone(),
            "--history-gaps-out".into(),
            format!("{output}.tmp"),
        ],
        vec![
            "--tui".into(),
            "--draft-author".into(),
            case.rows[0]["pubkey"].as_str().unwrap().into(),
            "--draft-out".into(),
            flag(input.join("extra")),
        ],
    ] {
        let mut args = case.restore.clone();
        args.extend(extra);
        assert!(Config::parse(args).and_then(|c| load_cache(&c)).is_err());
    }

    let extra = input.join("other");
    fs::write(&extra, b"unexpected").unwrap();
    case.refused(&case.restore).await;
    fs::remove_file(extra).unwrap();
    let index = input.join("index.json");
    let bytes = fs::read(&index).unwrap();
    fs::write(&index, vec![b' '; 65537]).unwrap();
    case.refused(&case.restore).await;
    fs::write(&index, bytes).unwrap();
    let record = input.join("99.json");
    fs::rename(&record, dir.join("held")).unwrap();
    symlink(dir.join("held"), &record).unwrap();
    case.refused(&case.restore).await;
}

// GapRestart::saved() signs [100, 100, 100, 99, 99, 98]. The final note is
// outside the original 99..=101 history query and arrives only on live demand.
#[tokio::test]
async fn checkpoint_history_gaps_survive_eviction_of_every_tied_note() {
    use applecider::streams::Capacity;

    let case = GapRestart::saved().await;
    let fresh = case.rows.last().unwrap();
    assert_eq!(fresh["created_at"], 98);
    let only = json!([fresh["id"]]);
    let serve = |live| {
        tokio::spawn(history_relay(
            GapRestart::peer(&case.primary),
            case.rows.clone(),
            vec![0],
            false,
            false,
            live,
        ))
    };
    let live_only = |mut filters: Vec<Value>| {
        filters.sort_by_key(|f| f["kinds"][0].as_u64());
        assert_eq!(
            json!(filters),
            json!([
                {"authors":[fresh["pubkey"]],"kinds":[0],"limit":1},
                {"authors":[fresh["pubkey"]],"kinds":[1],"limit":50}
            ])
        );
        case.no_contact();
    };
    let next = case.directory.0.join("evicted");
    let gaps = case.directory.0.join("evicted-gaps");
    let mut args = case.restore.clone();
    args.extend([
        "--checkpoint-out".into(),
        next.to_str().unwrap().into(),
        "--history-gaps-out".into(),
        gaps.to_str().unwrap().into(),
    ]);
    let config = Config::parse(args).unwrap();
    let store = load_cache(&config).unwrap();
    let revision = store.revision();
    assert_eq!(store.len(), 3);
    for i in [0, 1, 3] {
        assert!(store.get(case.rows[i]["id"].as_str().unwrap()).is_some());
    }
    // Shrinking takes effect on the next admission, not during load.
    let store = store.with_event_capacity(Capacity::new(1).unwrap());
    assert_eq!((store.len(), store.revision()), (3, revision));
    let (writer, reader) = std::os::unix::net::UnixStream::pair().unwrap();
    writer.set_nonblocking(true).unwrap();
    let mut writer = std::io::BufWriter::new(writer);
    reader.set_nonblocking(true).unwrap();
    let mut output = Output::new(tokio::net::UnixStream::from_std(reader).unwrap());
    let ready = |rows: &[Value]| {
        rows.iter().any(|r| r["type"] == "history-end")
            && ["live", "profile"]
                .iter()
                .all(|k| rows.iter().any(|r| r["type"] == *k && r["end"] == "eose"))
    };
    let peer = serve(true);
    pipsqueak::run(config, store, &mut writer, async {
        let mut rows = Vec::new();
        let mut evicted = false;
        while !evicted || !ready(&rows) {
            let row = output.next().await?;
            if row["type"] == "snapshot" && row["phase"] == "live" && row["ids"] == only {
                assert_eq!(row["revision"], revision + 1);
                evicted = true;
            }
            rows.push(row);
        }
        Ok(())
    })
    .await
    .unwrap();
    output.until("stopped").await.unwrap();
    live_only(
        timeout(Duration::from_secs(3), peer)
            .await
            .unwrap()
            .unwrap(),
    );

    let mut reopen = case.restore.clone();
    for (flag, path) in [("--checkpoint-in", next), ("--history-gaps-in", gaps)] {
        let i = reopen.iter().position(|s| s == flag).unwrap();
        reopen[i + 1] = path.to_str().unwrap().into();
    }
    let restored = load_cache(&Config::parse(reopen.clone()).unwrap()).unwrap();
    assert_eq!((restored.len(), restored.revision()), (1, revision + 1));
    assert!(restored.get(fresh["id"].as_str().unwrap()).is_some());
    let peer = serve(false);
    let mut app = App::start(&reopen);
    let mut rows = Vec::new();
    while !ready(&rows) {
        rows.push(app.next().await);
    }
    rows.extend(app.finish(false).await);
    live_only(
        timeout(Duration::from_secs(3), peer)
            .await
            .unwrap()
            .unwrap(),
    );
    let cached = rows
        .iter()
        .find(|r| r["type"] == "snapshot" && r["phase"] == "cache")
        .unwrap();
    assert_eq!(cached["ids"], only);
    let end = rows.iter().find(|r| r["type"] == "history-end").unwrap();
    assert_eq!(end["end"], "restored");
    assert_eq!(end["requests"], 0);
    assert_eq!(end["complete"], false);
    let jobs = end["unresolved_repairs"].as_array().unwrap();
    assert_eq!(jobs.len(), 2);
    for second in [99, 100] {
        let job = jobs.iter().find(|w| w["second"] == second).unwrap();
        assert_eq!(job["status"], "restored");
        assert_eq!(job["resolved"], false);
        assert_eq!(
            job["pending"],
            json!({
                "authors":[fresh["pubkey"]],"kinds":[1],"since":second,"until":second,"limit":4
            })
        );
    }
}

#[tokio::test]
async fn checkpoint_history_gaps_ready_stop_reports_before_stopped_without_contact() {
    let case = GapRestart::saved().await;
    let config = Config::parse(case.restore.clone()).unwrap();
    let store = load_cache(&config).unwrap();
    let mut output = Vec::new();
    pipsqueak::run(config, store, &mut output, async { Ok(()) })
        .await
        .unwrap();
    case.no_contact();
    let rows: Vec<Value> = std::str::from_utf8(&output)
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    assert_eq!(
        rows.iter()
            .map(|v| v["type"].as_str().unwrap())
            .collect::<Vec<_>>(),
        [
            "snapshot",
            "history-gap",
            "history-gap",
            "history-end",
            "stopped"
        ]
    );
    assert_eq!(rows[3]["end"], "restored");
    assert_eq!(rows[3]["requests"], 0);
    assert_eq!(
        rows[3]["unresolved_repairs"],
        json!([rows[1]["work"], rows[2]["work"]])
    );
}

#[tokio::test]
async fn checkpoint_history_gaps_retry_only_the_granted_second() {
    use tokio::sync::oneshot;
    // Match the whole request and signal a withheld repair only once it reaches the wire.
    async fn serve(
        socket: TcpListener,
        mut expected: Vec<Value>,
        stall: bool,
        ready: oneshot::Sender<()>,
    ) {
        let mut ready = Some(ready);
        let (stream, _) = socket.accept().await.unwrap();
        let mut ws = accept_async(stream).await.unwrap();
        while let Some(Ok(Message::Text(text))) = ws.next().await {
            let msg: Value = serde_json::from_str(&text).unwrap();
            if msg[0] == "CLOSE" {
                continue;
            }
            assert_eq!(msg[0], "REQ");
            assert_eq!(msg.as_array().unwrap().len(), 3);
            let i = expected.iter().position(|q| *q == msg[2]).unwrap();
            expected.swap_remove(i);
            if !stall || !msg[2]["since"].is_number() {
                let eose = json!(["EOSE", msg[1]]).to_string();
                ws.send(Message::Text(eose.into())).await.unwrap();
            }
            if expected.is_empty() {
                ready.take().unwrap().send(()).unwrap();
            }
        }
        assert!(expected.is_empty());
    }

    let wait = Duration::from_secs(3);
    let case = GapRestart::saved().await;
    let prior = || {
        ["state", "gaps/index.json", "gaps/99.json", "gaps/100.json"]
            .map(|name| std::fs::read(case.directory.0.join(name)).unwrap())
    };
    let before = prior();
    let (socket, target) = listener().await;
    let socket = socket.into_std().unwrap();
    let unused = || {
        use std::io::ErrorKind::WouldBlock;
        case.no_contact();
        assert_eq!(socket.accept().unwrap_err().kind(), WouldBlock);
    };
    let grant = |second: &str, size: &str, relay: &str| {
        let mut args = case.restore.clone();
        let i = args.iter().position(|s| s == "--timeout-ms").unwrap();
        args[i + 1] = "15000".into();
        for (key, val) in [
            ("--relay", target.as_str()),
            ("--repair-relay", relay),
            ("--repair-gap", second),
            ("--repair-page-size", size),
            ("--history-requests", "3"),
            ("--history-deadline-ms", "10000"),
        ] {
            args.extend([key.to_owned(), val.to_owned()]);
        }
        args
    };
    let start = case.restore.len();
    let args = grant("100", "2", &target);
    let config = Config::parse(args.clone()).unwrap();
    let store = load_cache(&config).unwrap();
    let mut out = Vec::new();
    pipsqueak::run(config, store, &mut out, async { Ok(()) })
        .await
        .unwrap();
    unused();
    let summary = std::str::from_utf8(&out)
        .unwrap()
        .lines()
        .map(|row| serde_json::from_str::<Value>(row).unwrap())
        .find(|row| row["type"] == "history-end")
        .unwrap();
    assert_eq!(summary["requests"], 0);
    assert_eq!(summary["end"], "interrupted");
    assert_eq!(summary["unresolved_repairs"][1]["status"], "interrupted");
    for i in (start..args.len()).step_by(2) {
        let mut missing = args.clone();
        missing.drain(i..i + 2);
        case.refused(&missing).await;
    }
    let old = format!("ws://{}", case.repair.local_addr().unwrap());
    for size in ["0", "1001"] {
        case.refused(&grant("100", size, &target)).await;
    }
    let mut changed_path = grant("100", "2", &format!("{target}/feed/"));
    changed_path[start + 1] = format!("{target}/feed/.");
    assert!(Config::parse(changed_path.clone()).is_err());
    case.refused(&changed_path).await;
    let alias = format!("{}//", case.url());
    let mut same = grant("100", "2", &alias);
    same[start + 1] = alias;
    case.refused(&same).await;
    case.refused(&grant("101", "2", &target)).await;
    case.refused(&grant("100", "2", &old)).await;
    case.refused(&grant("100", "2", &case.url())).await;
    unused();
    assert_eq!(prior(), before);
    let author = &case.rows[0]["pubkey"];
    for (second, sibling, size, limit, until) in [
        (100, 99, "2", 2, "history-end"),
        (99, 100, "7", 4, "history-request"),
    ] {
        let stall = until == "history-request";
        let args = grant(&second.to_string(), size, &target);
        let mut queries = vec![
            json!({"authors":[author],"kinds":[0],"limit":1}),
            json!({"authors":[author],"kinds":[1],"limit":50}),
        ];
        let (p, r) = (GapRestart::peer(&case.primary), GapRestart::peer(&socket));
        let (tx, a) = oneshot::channel();
        let primary = tokio::spawn(serve(p, queries.clone(), false, tx));
        let exact =
            json!({"authors":[author],"kinds":[1],"since":second,"until":second,"limit":limit});
        queries.push(exact.clone());
        let (tx, b) = oneshot::channel();
        let repair = tokio::spawn(serve(r, queries, stall, tx));
        let mut app = App::start(&args);
        let mut rows = Vec::new();
        while rows.last().is_none_or(|r: &Value| r["type"] != until) {
            rows.push(app.next().await);
        }
        for signal in [a, b] {
            timeout(wait, signal).await.unwrap().unwrap();
        }
        rows.extend(app.finish(true).await);
        for task in [primary, repair] {
            timeout(wait, task).await.unwrap().unwrap();
        }
        unused();
        assert_eq!(prior(), before);
        let one = |kind: &str| {
            let mut found = rows.iter().filter(|r| r["type"] == kind);
            let row = found.next().unwrap();
            assert!(found.next().is_none());
            row
        };
        let request = one("history-request");
        assert_eq!(request["source"], "repair");
        assert_eq!(request["relay"], target);
        assert_eq!(request["requested"], exact);
        let announced = rows.iter().take_while(|r| r["type"] != "history-request");
        assert!(announced.filter(|r| r["type"] == "history-gap").any(|r| {
            let w = &r["work"];
            w["status"] == "pending" && w["second"] == second && w["pending"] == exact
        }));
        let end = one("history-end");
        assert_eq!(end["requests"], 1);
        assert_eq!(end["request_budget"], 3);
        assert_eq!(end["complete"], false);
        assert_eq!(end["primary_pending"], Value::Null);
        let jobs = end["unresolved_repairs"].as_array().unwrap();
        assert_eq!(jobs.len(), 2);
        let job = jobs.iter().find(|j| j["second"] == second).unwrap();
        let other = jobs.iter().find(|j| j["second"] == sibling).unwrap();
        assert_eq!(other["status"], "restored");
        assert_eq!(other["repair_relay"], Value::Null);
        assert_eq!(job["repair_relay"], target);
        assert_eq!(job["pending"], exact);
        assert!(jobs.iter().all(|j| j["resolved"] == false));
        if stall {
            assert_eq!(job["status"], "interrupted");
            assert_eq!(end["end"], "interrupted");
        } else {
            assert_eq!(end["end"], "attempted");
            assert_eq!(job["status"], "attempted");
            assert_eq!(job["progress"]["kind"], "empty");
            assert_eq!(one("history-page")["end"], "eose");
            assert_eq!(one("history-page")["accepted"], 0);
        }
    }
}

#[test]
fn npub_read_selectors_normalize_without_changing_draft_grammar() {
    use nostr::{key::PublicKey, nips::nip19::ToBech32};
    let encoded = PublicKey::from_hex(AUTHOR).unwrap().to_bech32().unwrap();
    assert_eq!(
        encoded,
        "npub15jpcpax0esdd2duzjn72cdjrjac0njrcmkyql755hd6w549x7fpsl7wxdd"
    );
    let hex = public_args();
    let mut bech = hex.clone();
    bech[1] = encoded.clone();
    assert_eq!(
        format!("{:?}", Config::parse(hex.clone()).unwrap()),
        format!("{:?}", Config::parse(bech.clone()).unwrap())
    );
    for (a, b) in [(AUTHOR, encoded.as_str()), (encoded.as_str(), AUTHOR)] {
        let mut input = hex.clone();
        input[1] = a.into();
        input.extend(["--secondary-author".into(), b.into()]);
        assert!(
            Config::parse(input)
                .unwrap_err()
                .to_string()
                .contains("must differ")
        );
    }
    for bad in [
        encoded.to_uppercase(),
        encoded.replace("npub", "nsec"),
        encoded.replace("npub", "note"),
        format!("{}q", &encoded[..62]),
        encoded[..62].into(),
        format!("{encoded}q"),
    ] {
        let mut input = hex.clone();
        input[1] = bad.clone();
        let error = Config::parse(input).unwrap_err().to_string();
        assert!(!error.contains(&bad));
    }
    let other = "79be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798";
    let other_npub = PublicKey::from_hex(other).unwrap().to_bech32().unwrap();
    let mut secondary_hex = hex.clone();
    secondary_hex.extend(["--secondary-author".into(), other.into()]);
    let mut secondary_npub = bech.clone();
    secondary_npub.extend(["--secondary-author".into(), other_npub]);
    assert_eq!(
        format!("{:?}", Config::parse(secondary_hex).unwrap()),
        format!("{:?}", Config::parse(secondary_npub).unwrap())
    );
    for extra in [
        vec!["--author", AUTHOR],
        vec!["--relay", "ws://127.0.0.1:1"],
    ] {
        let mut repeated = bech.clone();
        repeated.extend(extra.into_iter().map(str::to_owned));
        assert!(Config::parse(repeated).is_err());
    }
    let cache = Cache::new("");
    let history_hex = history_args(&cache, &["ws://127.0.0.1:1".into()], AUTHOR, 3, 1000);
    let mut history_npub = history_hex.clone();
    history_npub[3] = encoded.clone();
    assert_eq!(
        format!("{:?}", Config::parse(history_hex).unwrap()),
        format!("{:?}", Config::parse(history_npub).unwrap())
    );
    let mut draft = args(&cache, &["ws://127.0.0.1:1".into()], 100);
    draft.extend([
        "--tui".into(),
        "--draft-author".into(),
        encoded,
        "--draft-out".into(),
        cache.0.with_extension("draft").to_str().unwrap().into(),
    ]);
    assert!(
        Config::parse(draft)
            .unwrap_err()
            .to_string()
            .contains("lowercase hex")
    );
}

#[tokio::test]
async fn npub_primary_preserves_two_peer_wire_filters_and_cached_ids() {
    use nostr::{key::PublicKey, nips::nip19::ToBech32};
    let encoded = PublicKey::from_hex(AUTHOR).unwrap().to_bech32().unwrap();
    for selector in [AUTHOR.to_owned(), encoded] {
        let cache = Cache::new(NOTE);
        let (first, a) = listener().await;
        let (second, b) = listener().await;
        let tasks = [
            tokio::spawn(relay(first, "eose", true)),
            tokio::spawn(relay(second, "eose", true)),
        ];
        let mut input = args(&cache, &[a, b], 1000);
        input[3] = selector;
        let mut app = App::start(&input);
        let cached = app.next().await;
        assert_eq!(cached["type"], "snapshot");
        assert_eq!(cached["phase"], "cache");
        assert_eq!(cached["ids"], json!([ID]));
        let mut ended = 0;
        while ended < 4 {
            let row = app.next().await;
            if (row["type"] == "live" || row["type"] == "profile") && row["end"] == "eose" {
                ended += 1;
            }
            if row["type"] == "snapshot" {
                assert_eq!(row["ids"], json!([ID]));
            }
        }
        app.finish(true).await;
        for task in tasks {
            timeout(Duration::from_secs(3), task)
                .await
                .unwrap()
                .unwrap();
        }
    }
}

impl App {
    async fn finish_preview(&mut self) -> Result<(Vec<Value>, i32, String), String> {
        self.finish_finite("follows-end").await
    }
    async fn finish_finite(&mut self, terminal: &str) -> Result<(Vec<Value>, i32, String), String> {
        // EOF precedes the finite operation, unlike the live stop contract.
        self.input.take();
        let mut stderr = self.child.stderr.take();
        let mut diagnostic = Vec::new();
        let result: Result<_, String> = async {
            let rows = self.output.until(terminal).await?;
            let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
            let stderr = stderr.as_mut().ok_or("missing stderr")?;
            let mut stderr = stderr.take(4097);
            let mut tail = [0];
            let (status, bytes, _) = timeout_at(deadline, async {
                tokio::try_join!(
                    self.child.wait(),
                    self.output.reader.read(&mut tail),
                    stderr.read_to_end(&mut diagnostic)
                )
            })
            .await
            .map_err(|_| "preview finish deadline")?
            .map_err(|e| e.to_string())?;
            if bytes != 0 {
                return Err("preview terminal must be final".into());
            }
            if diagnostic.len() > 4096 {
                return Err("preview diagnostic budget".into());
            }
            Ok((
                rows,
                status.code().unwrap_or(-1),
                std::str::from_utf8(&diagnostic)
                    .map_err(|e| e.to_string())?
                    .to_owned(),
            ))
        }
        .await;
        match result {
            Ok(finished) => Ok(finished),
            Err(error) => {
                self.child.stderr = stderr;
                Err(self.observe_failure(terminal, &error, diagnostic).await)
            }
        }
    }
}

#[tokio::test]
async fn follows_preview_selects_verified_list_with_exact_sources_and_no_note_demand() {
    use nostr::prelude::{EventBuilder, FinalizeEvent, Keys, Kind, Tag, Timestamp, ToBech32};
    use std::sync::Arc;
    use tokio::sync::{Barrier, oneshot};
    let keys = Keys::generate();
    let owner = keys.public_key().to_hex();
    let npub = keys.public_key().to_bech32().unwrap();
    let b = Keys::generate().public_key().to_hex();
    let c = Keys::generate().public_key().to_hex();
    let clock = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let sentinel = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    sentinel.set_nonblocking(true).unwrap();
    let hint = format!("ws://{}", sentinel.local_addr().unwrap());
    let signed = |second, tags: Vec<Vec<String>>| {
        let tags = tags
            .into_iter()
            .map(|t| Tag::parse(t).unwrap())
            .collect::<Vec<_>>();
        serde_json::to_value(
            EventBuilder::new(Kind::ContactList, "opaque, not JSON")
                .tags(tags)
                .custom_created_at(Timestamp::from_secs(second))
                .finalize(&keys)
                .unwrap(),
        )
        .unwrap()
    };
    let older = signed(clock - 2, vec![vec!["p".into(), b.clone()]]);
    let ceiling = (0..129)
        .map(|_| Keys::generate().public_key().to_hex())
        .collect::<Vec<_>>();
    for outcome in [
        "ready",
        "empty",
        "malformed-p",
        "future",
        "ceiling",
        "too-many-authors",
        "duplicate-winner",
        "newer-first",
        "tie",
    ] {
        let tags = match outcome {
            "empty" => vec![],
            "ceiling" | "too-many-authors" => ceiling
                [..if outcome == "ceiling" { 128 } else { 129 }]
                .iter()
                .map(|key| vec!["p".into(), key.clone()])
                .collect(),
            "malformed-p" => vec![vec!["p".into(), "short".into()]],
            _ => vec![
                vec!["p".into(), b.clone(), hint.clone(), "petname".into()],
                vec!["p".into(), c.clone()],
                vec!["p".into(), b.clone()],
                vec!["x".into(), "short".into()],
            ],
        };
        let newer = signed(
            if outcome == "future" {
                clock + 3600
            } else {
                clock - 1
            },
            tags,
        );
        let first = match outcome {
            "duplicate-winner" | "newer-first" => newer.clone(),
            "tie" => signed(clock - 1, vec![vec!["p".into(), c.clone()]]),
            _ => older.clone(),
        };
        let first_wins =
            outcome == "tie" && first["id"].as_str().unwrap() < newer["id"].as_str().unwrap();
        let expected_id = if first_wins {
            first["id"].clone()
        } else {
            newer["id"].clone()
        };
        let expected_sources = if outcome == "duplicate-winner" {
            json!([0, 1])
        } else if first_wins || outcome == "newer-first" {
            json!([0])
        } else {
            json!([1])
        };
        let expected_status = if matches!(
            outcome,
            "ceiling" | "duplicate-winner" | "newer-first" | "tie"
        ) {
            "ready"
        } else {
            outcome
        };
        let expected_keys = match outcome {
            "ceiling" => ceiling[..128].to_vec(),
            "ready" | "duplicate-winner" | "newer-first" => vec![b.clone(), c.clone()],
            "tie" => {
                if first_wins {
                    vec![c.clone()]
                } else {
                    vec![b.clone(), c.clone()]
                }
            }
            _ => vec![],
        };
        let second = if outcome == "newer-first" {
            older.clone()
        } else {
            newer.clone()
        };
        for reverse in [false, true] {
            let mut urls = Vec::new();
            let mut tasks = Vec::new();
            let barrier = Arc::new(Barrier::new(2));
            let (tx, rx) = oneshot::channel();
            let mut tx = Some(tx);
            let mut rx = Some(rx);
            for (index, event) in [first.clone(), second.clone()].into_iter().enumerate() {
                let (socket, url) = listener().await;
                urls.push(url);
                let owner = owner.clone();
                let barrier = barrier.clone();
                let first = (index == 0) != reverse;
                let signal = if first { tx.take() } else { None };
                let wait = if !first { rx.take() } else { None };
                tasks.push(tokio::spawn(async move {
                    let (stream, _) = socket.accept().await.unwrap();
                    let mut ws = accept_async(stream).await.unwrap();
                    let req: Value =
                        serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap())
                            .unwrap();
                    assert_eq!(req.as_array().unwrap().len(), 3);
                    assert_eq!(req[0], "REQ");
                    assert_eq!(req[2], json!({"authors":[owner],"kinds":[3],"limit":1}));
                    barrier.wait().await;
                    if let Some(wait) = wait {
                        wait.await.unwrap();
                    }
                    ws.send(Message::Text(
                        json!(["EVENT", req[1], event]).to_string().into(),
                    ))
                    .await
                    .unwrap();
                    ws.send(Message::Text(json!(["EOSE", req[1]]).to_string().into()))
                        .await
                        .unwrap();
                    if let Some(signal) = signal {
                        signal.send(()).unwrap();
                    }
                    let mut closes = 0;
                    while let Some(Ok(Message::Text(text))) = ws.next().await {
                        assert_eq!(
                            serde_json::from_str::<Value>(&text).unwrap(),
                            json!(["CLOSE", req[1]])
                        );
                        closes += 1;
                    }
                    assert_eq!(closes, 1);
                }));
            }
            let mut input = vec![
                "--follows-preview".into(),
                if reverse { npub.clone() } else { owner.clone() },
                "--timeout-ms".into(),
                "2000".into(),
            ];
            for url in &urls {
                input.extend(["--relay".into(), url.clone()]);
            }
            let mut app = App::start(&input);
            let result = app.finish_preview().await;
            if let Err(error) = &result {
                eprintln!("preview process failure: {error:?}");
            }
            let mut peer_errors = Vec::new();
            for mut task in tasks {
                match timeout(Duration::from_secs(3), &mut task).await {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => peer_errors.push(error.to_string()),
                    Err(_) => {
                        task.abort();
                        let _ = task.await;
                        peer_errors.push("peer retirement deadline".into());
                    }
                }
            }
            eprintln!("preview peer retirement errors: {peer_errors:?}");
            assert!(peer_errors.is_empty());
            assert_eq!(
                sentinel.accept().unwrap_err().kind(),
                std::io::ErrorKind::WouldBlock
            );
            let (rows, exit, stderr) = result.unwrap();
            assert_eq!(rows[0]["owner"], owner);
            assert_eq!(
                rows[0]["request"],
                json!({"authors":[owner],"kinds":[3],"limit":1})
            );
            let end = rows.last().unwrap();
            assert_eq!(end["type"], "follows-end");
            assert_eq!(end["event_id"], expected_id);
            assert_eq!(end["sources"], expected_sources);
            assert_eq!(end["status"], expected_status);
            let complete = matches!(expected_status, "ready" | "empty");
            assert_eq!(end["complete"], complete);
            assert_eq!(exit, if complete { 0 } else { 1 });
            assert_eq!(stderr.is_empty(), complete);
            let authors = rows
                .iter()
                .filter(|r| r["type"] == "follows-part")
                .flat_map(|r| r["authors"].as_array().unwrap().clone())
                .collect::<Vec<_>>();
            assert_eq!(json!(authors), json!(expected_keys));
            let parts = rows
                .iter()
                .filter(|r| r["type"] == "follows-part")
                .collect::<Vec<_>>();
            assert_eq!(end["parts"], expected_keys.len().div_ceil(32));
            assert_eq!(parts.len(), expected_keys.len().div_ceil(32));
            for (part, row) in parts.iter().enumerate() {
                assert_eq!(row["part"], part);
                assert_eq!(row["event_id"], expected_id);
                assert_eq!(row["owner"], owner);
                assert_eq!(
                    row["authors"],
                    json!(&expected_keys[part * 32..((part + 1) * 32).min(expected_keys.len())])
                );
            }
            for (index, row) in rows
                .iter()
                .filter(|r| r["type"] == "follows-source")
                .enumerate()
            {
                assert_eq!(
                    row,
                    &json!({"type":"follows-source","source":index,"relay":urls[index],"received":1,"end":"eose","complete":true})
                );
            }
            assert_eq!(end["authors"], authors.len());
            assert_eq!(
                rows.iter()
                    .filter(|r| r["type"] == "follows-source")
                    .count(),
                2
            );
            for row in rows {
                assert!(serde_json::to_vec(&row).unwrap().len() < 4096);
                assert!(!matches!(
                    row["type"].as_str(),
                    Some("snapshot" | "profile" | "live" | "stopped")
                ));
            }
        }
    }
}

#[tokio::test]
async fn follows_preview_native_limit_counts_16384_original_bytes() {
    use nostr::prelude::{EventBuilder, FinalizeEvent, Keys, Kind, Tag};
    let keys = Keys::generate();
    let owner = keys.public_key().to_hex();
    let followed = Keys::generate().public_key().to_hex();
    let event = serde_json::to_value(
        EventBuilder::new(Kind::ContactList, "opaque")
            .tag(Tag::parse(["p", followed.as_str()]).unwrap())
            .finalize(&keys)
            .unwrap(),
    )
    .unwrap();
    for (extra, fragmented) in [(0, false), (1, false), (0, true), (1, true)] {
        let (peer, url) = listener().await;
        let offered = event.clone();
        let expected_owner = owner.clone();
        let task = tokio::spawn(async move {
            let (stream, _) = peer.accept().await.unwrap();
            let mut ws = accept_async(stream).await.unwrap();
            let request: Value =
                serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
            assert_eq!(request.as_array().unwrap().len(), 3);
            assert_eq!(request[0], "REQ");
            assert_eq!(
                request[2],
                json!({"authors":[expected_owner],"kinds":[3],"limit":1})
            );
            let mut payload = json!(["EVENT", request[1], offered]).to_string();
            assert!(payload.len() < 16384);
            payload.push_str(&" ".repeat(16384 + extra - payload.len()));
            let wire_bytes = payload.len();
            assert_eq!(wire_bytes, 16384 + extra);
            if fragmented {
                use tokio_tungstenite::tungstenite::protocol::frame::{
                    Frame,
                    coding::{Data, OpCode},
                };
                let bytes = payload.into_bytes();
                ws.send(Message::Frame(Frame::message(
                    bytes[..8192].to_vec(),
                    OpCode::Data(Data::Text),
                    false,
                )))
                .await
                .unwrap();
                ws.send(Message::Frame(Frame::message(
                    bytes[8192..].to_vec(),
                    OpCode::Data(Data::Continue),
                    true,
                )))
                .await
                .unwrap();
            } else {
                ws.send(Message::Text(payload.into())).await.unwrap();
            }
            eprintln!("preview original message bytes={wire_bytes} fragmented={fragmented}");
            let _ = ws
                .send(Message::Text(
                    json!(["EOSE", request[1]]).to_string().into(),
                ))
                .await;
            let mut closes = 0;
            while let Some(message) = ws.next().await {
                match message {
                    Ok(Message::Text(text)) => {
                        assert_eq!(
                            serde_json::from_str::<Value>(&text).unwrap(),
                            json!(["CLOSE", request[1]])
                        );
                        closes += 1;
                    }
                    Ok(Message::Close(_)) | Err(_) => break,
                    _ => {}
                }
            }
            (wire_bytes, closes)
        });
        let mut app = App::start(&[
            "--follows-preview".into(),
            owner.clone(),
            "--relay".into(),
            url,
            "--timeout-ms".into(),
            "1000".into(),
        ]);
        let result = app.finish_preview().await;
        if let Err(error) = &result {
            eprintln!("native byte control +{extra} process failed: {error}");
        }
        let mut task = task;
        let peer_result = match timeout(Duration::from_secs(3), &mut task).await {
            Ok(result) => result.unwrap(),
            Err(_) => {
                task.abort();
                let _ = task.await;
                panic!("native byte control peer not retired");
            }
        };
        let (rows, exit, diagnostic) = result.unwrap();
        let end = rows.last().unwrap();
        assert_eq!(peer_result.0, 16384 + extra);
        assert_eq!(rows[0]["message_bytes"], 16384);
        assert_eq!(rows[0]["frame_bytes"], 16384);
        assert_eq!(exit, if extra == 0 { 0 } else { 1 }, "{diagnostic}");
        assert_eq!(end["complete"], extra == 0);
        let source = rows
            .iter()
            .find(|row| row["type"] == "follows-source")
            .unwrap();
        if extra == 0 {
            assert_eq!(peer_result.1, 1);
            assert_eq!(source["end"], "eose");
            assert_eq!(source["received"], 1);
            assert_eq!(end["event_id"], event["id"]);
            assert!(diagnostic.is_empty());
        } else {
            // A failed transport cannot promise a wire CLOSE. It must retire.
            assert!(peer_result.1 <= 1);
            assert_eq!(source["received"], 0);
            assert_eq!(source["complete"], false);
            assert_eq!(end["event_id"], Value::Null);
            assert!(!diagnostic.is_empty());
        }
    }
}

#[tokio::test]
async fn follows_preview_full_and_closed_stdout_retire_the_finite_reader() {
    use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};
    use std::io::{Read, Write};
    for closed in [false, true] {
        let (listener, url) = listener().await;
        let (read, write) = std::io::pipe().unwrap();
        let mut read = Some(read);
        let mut filler = write.try_clone().unwrap();
        let flags = fcntl_getfl(&filler).unwrap();
        fcntl_setfl(&filler, flags | OFlags::NONBLOCK).unwrap();
        let mut filled = 0;
        loop {
            match filler.write(&[b' '; 4096]) {
                Ok(n) => {
                    assert_eq!(n, 4096);
                    filled += n;
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => break,
                other => panic!("fill preview stdout: {other:?}"),
            }
        }
        assert!(filled >= 4096);
        fcntl_setfl(&filler, flags).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_pipsqueak"))
            .args([
                "--follows-preview",
                AUTHOR,
                "--relay",
                &url,
                "--timeout-ms",
                "2000",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::from(write))
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let result: Result<_, String> = async {
            let (stream, _) = timeout(Duration::from_secs(2), listener.accept())
                .await
                .map_err(|_| "preview admission timeout")?
                .map_err(|e| e.to_string())?;
            let mut ws = accept_async(stream).await.map_err(|e| e.to_string())?;
            let request = timeout(Duration::from_secs(1), ws.next())
                .await
                .map_err(|_| "preview REQ timeout")?
                .ok_or("preview disconnected")?
                .map_err(|e| e.to_string())?;
            let request: Value =
                serde_json::from_str(request.to_text().map_err(|e| e.to_string())?)
                    .map_err(|e| e.to_string())?;
            assert_eq!(request[0], "REQ");
            assert_eq!(
                request[2],
                json!({"authors":[AUTHOR],"kinds":[3],"limit":1})
            );
            if closed {
                drop(read.take());
            } else {
                ws.send(Message::Text(
                    json!(["EOSE", request[1]]).to_string().into(),
                ))
                .await
                .map_err(|e| e.to_string())?;
            }
            let mut closes = 0;
            timeout(Duration::from_secs(1), async {
                while let Some(message) = ws.next().await {
                    match message {
                        Ok(Message::Text(text)) => {
                            assert_eq!(
                                serde_json::from_str::<Value>(&text).unwrap(),
                                json!(["CLOSE", request[1]])
                            );
                            closes += 1;
                        }
                        Ok(Message::Close(_)) | Err(_) => break,
                        _ => {}
                    }
                }
            })
            .await
            .map_err(|_| "preview reader did not retire")?;
            let status = timeout(Duration::from_secs(1), child.wait())
                .await
                .map_err(|_| "preview must exit before rescue")?
                .map_err(|e| e.to_string())?;
            let mut diagnostic = String::new();
            child
                .stderr
                .take()
                .unwrap()
                .take(4097)
                .read_to_string(&mut diagnostic)
                .await
                .map_err(|e| e.to_string())?;
            if !closed {
                drop(filler);
                let mut bytes = Vec::new();
                // The writer has exited. A blocking read must reach EOF without rescue.
                let mut read = read.take().unwrap();
                Read::read_to_end(&mut read, &mut bytes).map_err(|e| e.to_string())?;
                assert_eq!(bytes.len(), filled);
            }
            Ok((status, diagnostic, closes))
        }
        .await;
        if result.is_err() {
            let _ = child.start_kill();
            let _ = timeout(Duration::from_secs(1), child.wait()).await;
        }
        let (status, diagnostic, closes) = result.unwrap();
        assert!(
            !status.success(),
            "required output cannot be reported successful"
        );
        assert_eq!(
            closes, 1,
            "finite interest withdrawn on its original session"
        );
        assert!(diagnostic.contains("stdout:"), "{diagnostic}");
        if !closed {
            assert!(
                diagnostic.contains("shutdown drain timed out after 100 ms"),
                "{diagnostic}"
            );
        }
    }
}

#[tokio::test]
async fn follows_preview_refuses_other_modes_before_contact_or_files() {
    let (peer, url) = listener().await;
    let directory = CheckpointDir::new();
    let destination = directory.0.join("must-not-exist");
    let path = destination.to_str().unwrap();
    let mut cases = vec![
        vec!["--tui"],
        vec!["--cache", path],
        vec!["--checkpoint-in", path],
        vec!["--checkpoint-out", path],
        vec!["--draft-author", AUTHOR, "--draft-out", path],
        vec!["--secondary-author", AUTHOR],
        vec!["--reconnect-attempts", "0"],
        vec!["--history-manual"],
        vec!["--history-gaps-in", path],
        vec!["--history-since", "100"],
        vec!["--author", AUTHOR],
        vec!["--follows-preview", AUTHOR],
        vec!["--public-read", "wss://127.0.0.1:1"],
    ];
    cases.push(vec!["--timeout-ms", "0"]);
    for extra in cases {
        let mut args = vec![
            "--follows-preview",
            AUTHOR,
            "--relay",
            url.as_str(),
            "--timeout-ms",
            "1000",
        ];
        args.extend(extra);
        let output = timeout(
            Duration::from_secs(3),
            Command::new(env!("CARGO_BIN_EXE_pipsqueak"))
                .args(&args)
                .stdin(Stdio::null())
                .kill_on_drop(true)
                .output(),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(output.status.code(), Some(1), "{args:?}");
        assert!(output.stdout.is_empty(), "{args:?}");
        assert!(!output.stderr.is_empty());
        assert!(!destination.exists(), "{args:?}");
        assert!(
            timeout(Duration::from_millis(1), peer.accept())
                .await
                .is_err(),
            "refusal made contact: {args:?}"
        );
    }
}

#[tokio::test]
async fn follows_preview_incomplete_sources_never_become_successful_selection() {
    use nostr::prelude::{EventBuilder, FinalizeEvent, Keys, Kind, Tag};
    let keys = Keys::generate();
    let owner = keys.public_key().to_hex();
    let followed = Keys::generate().public_key().to_hex();
    let valid = serde_json::to_value(
        EventBuilder::new(Kind::ContactList, "opaque")
            .tag(Tag::parse(["p", followed.as_str()]).unwrap())
            .finalize(&keys)
            .unwrap(),
    )
    .unwrap();
    for mode in [
        "missing",
        "invalid",
        "unmatched",
        "oversend",
        "deadline",
        "closed",
        "foreign-closed",
    ] {
        let (peer, url) = listener().await;
        let event = valid.clone();
        let expected_owner = owner.clone();
        let task = tokio::spawn(async move {
            let (socket, _) = peer.accept().await.unwrap();
            let mut ws = accept_async(socket).await.unwrap();
            let request: Value =
                serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
            assert_eq!(request[0], "REQ");
            assert_eq!(request.as_array().unwrap().len(), 3);
            assert_eq!(
                request[2],
                json!({"authors":[expected_owner],"kinds":[3],"limit":1})
            );
            if mode == "foreign-closed" {
                let foreign = json!(["CLOSED", "foreign-subscription", "inert"]);
                assert_ne!(request[1], "foreign-subscription");
                eprintln!("preview source={mode} server_frame={foreign}");
                ws.send(Message::Text(foreign.to_string().into()))
                    .await
                    .unwrap();
            }
            if mode == "closed" {
                eprintln!(
                    "preview source={mode} server_frame={}",
                    json!(["CLOSED", request[1], "inert"])
                );
            }
            match mode {
                "missing" | "foreign-closed" => ws
                    .send(Message::Text(
                        json!(["EOSE", request[1]]).to_string().into(),
                    ))
                    .await
                    .unwrap(),
                "closed" => ws
                    .send(Message::Text(
                        json!(["CLOSED", request[1], "inert"]).to_string().into(),
                    ))
                    .await
                    .unwrap(),
                _ => {
                    let mut offered = event;
                    if mode == "invalid" {
                        let sig = offered["sig"].as_str().unwrap();
                        offered["sig"] = json!(format!(
                            "{}{}",
                            if sig.starts_with('0') { "1" } else { "0" },
                            &sig[1..]
                        ));
                    }
                    if mode == "unmatched" {
                        offered = serde_json::from_str(NOTE).unwrap();
                    }
                    ws.send(Message::Text(
                        json!(["EVENT", request[1], offered]).to_string().into(),
                    ))
                    .await
                    .unwrap();
                    if mode == "oversend" {
                        ws.send(Message::Text(
                            json!(["EVENT", request[1], offered]).to_string().into(),
                        ))
                        .await
                        .unwrap();
                    }
                    // No EOSE: deadline must not be replaced by a successful candidate.
                }
            }
            let mut closes = 0;
            while let Some(Ok(Message::Text(text))) = ws.next().await {
                eprintln!("preview source={mode} client_frame={text}");
                assert_eq!(
                    serde_json::from_str::<Value>(&text).unwrap(),
                    json!(["CLOSE", request[1]])
                );
                closes += 1;
            }
            eprintln!("preview source={mode} wire_closes={closes}");
            assert_eq!(closes, if mode == "closed" { 0 } else { 1 });
            closes
        });
        let mut app = App::start(&[
            "--follows-preview".into(),
            owner.clone(),
            "--relay".into(),
            url.clone(),
            "--timeout-ms".into(),
            "1000".into(),
        ]);
        let result = app.finish_preview().await;
        eprintln!("preview source={mode} raw_process_outcome={result:?}");
        if let Err(error) = &result {
            eprintln!("preview {mode} failure before semantic assertions: {error}");
        }
        let mut task = task;
        let peer_result = match timeout(Duration::from_secs(3), &mut task).await {
            Ok(result) => result,
            Err(_) => {
                task.abort();
                let _ = task.await;
                panic!("preview {mode} peer not retired");
            }
        };
        assert_eq!(peer_result.unwrap(), if mode == "closed" { 0 } else { 1 });
        let (rows, exit, diagnostic) = result.unwrap();
        assert_eq!(exit, 1, "{mode}");
        assert!(
            diagnostic.contains("follow-list preview incomplete"),
            "{mode}: {diagnostic}"
        );
        let source = rows
            .iter()
            .find(|row| row["type"] == "follows-source")
            .unwrap();
        let end = rows.last().unwrap();
        assert_eq!(end["complete"], false);
        assert_eq!(
            end["status"],
            if matches!(mode, "missing" | "foreign-closed") {
                "missing"
            } else {
                "partial"
            }
        );
        assert_eq!(
            source["end"],
            if matches!(mode, "missing" | "foreign-closed") {
                "eose"
            } else {
                mode
            }
        );
        assert_eq!(
            source["complete"],
            matches!(mode, "missing" | "foreign-closed")
        );
        assert_eq!(
            source["received"],
            match mode {
                "missing" | "closed" | "foreign-closed" => 0,
                "oversend" => 2,
                _ => 1,
            }
        );
        let has_candidate = matches!(mode, "oversend" | "deadline");
        assert_eq!(
            end["event_id"],
            if has_candidate {
                valid["id"].clone()
            } else {
                Value::Null
            }
        );
        assert_eq!(end["authors"], usize::from(has_candidate));
        assert_eq!(
            end["sources"],
            if has_candidate { json!([0]) } else { json!([]) }
        );
        assert!(rows.iter().all(|row| !matches!(
            row["type"].as_str(),
            Some("snapshot" | "profile" | "live" | "stopped")
        )));
    }
}

#[tokio::test]
async fn finite_home_scopes_two_peers_counts_candidates_and_retains_exact_notes() {
    use nostr::prelude::{EventBuilder, FinalizeEvent, Keys, Kind, Tag, Timestamp};
    let owner = Keys::generate();
    let authors = [Keys::generate(), Keys::generate()];
    let outsider = Keys::generate();
    let author_keys = authors
        .iter()
        .map(|k| k.public_key().to_hex())
        .collect::<Vec<_>>();
    let list = serde_json::to_value(
        EventBuilder::new(Kind::ContactList, "inert")
            .tags(
                author_keys
                    .iter()
                    .chain(author_keys.iter().take(1))
                    .map(|key| Tag::parse(["p", key.as_str()]).unwrap()),
            )
            .finalize(&owner)
            .unwrap(),
    )
    .unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let notes = authors
        .iter()
        .enumerate()
        .map(|(source, key)| {
            (0..25)
                .map(|i| {
                    serde_json::to_value(
                        EventBuilder::new(Kind::TextNote, format!("source-{source}-note-{i}"))
                            .custom_created_at(Timestamp::from_secs(now - 5 - i / 3))
                            .finalize(key)
                            .unwrap(),
                    )
                    .unwrap()
                })
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    let unrelated = serde_json::to_value(
        EventBuilder::new(Kind::TextNote, "outside scope")
            .finalize(&outsider)
            .unwrap(),
    )
    .unwrap();
    let mut ordered = notes.iter().flatten().cloned().collect::<Vec<_>>();
    ordered.sort_by(|a, b| {
        b["created_at"]
            .as_u64()
            .unwrap()
            .cmp(&a["created_at"].as_u64().unwrap())
            .then_with(|| a["id"].as_str().unwrap().cmp(b["id"].as_str().unwrap()))
    });
    let expected_ids = ordered
        .iter()
        .map(|row| row["id"].clone())
        .collect::<Vec<_>>();
    for mode in ["ready", "invalid", "oversend", "closed"] {
        let expected_ids = if mode == "closed" {
            ordered
                .iter()
                .filter(|row| row["pubkey"] == author_keys[0])
                .map(|row| row["id"].clone())
                .collect::<Vec<_>>()
        } else {
            expected_ids.clone()
        };
        let mut urls = Vec::new();
        let mut tasks = Vec::new();
        for source in 0..2 {
            let (peer, url) = listener().await;
            urls.push(url);
            let owner_hex = owner.public_key().to_hex();
            let keys = author_keys.clone();
            let list = list.clone();
            let offered = notes[source].clone();
            let shared = notes[0][0].clone();
            let unrelated = unrelated.clone();
            tasks.push(tokio::spawn(async move {
                let mut requests = Vec::new();
                let mut closes = Vec::new();
                for phase in 0..2 {
                    let (socket, _) = peer.accept().await.unwrap();
                    let mut ws = accept_async(socket).await.unwrap();
                    let request: Value =
                        serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap())
                            .unwrap();
                    assert_eq!(request[0], "REQ");
                    assert_eq!(request.as_array().unwrap().len(), 3);
                    let expected = if phase == 0 {
                        json!({"authors":[owner_hex],"kinds":[3],"limit":1})
                    } else {
                        json!({"authors":keys,"kinds":[1],"limit":50})
                    };
                    assert_eq!(request[2], expected);
                    let mut events = if phase == 0 {
                        vec![list.clone()]
                    } else {
                        offered.clone()
                    };
                    if phase == 1 {
                        events.push(shared.clone());
                        if mode == "invalid" {
                            events.push(unrelated.clone());
                        }
                        if mode == "oversend" {
                            events.resize(51, shared.clone());
                        }
                    }
                    let server_closed = phase == 1 && source == 1 && mode == "closed";
                    if server_closed {
                        events.clear();
                    }
                    for event in events {
                        ws.send(Message::Text(
                            json!(["EVENT", request[1], event]).to_string().into(),
                        ))
                        .await
                        .unwrap();
                    }
                    let terminal = if server_closed {
                        json!(["CLOSED", request[1], "inert"])
                    } else {
                        json!(["EOSE", request[1]])
                    };
                    ws.send(Message::Text(terminal.to_string().into()))
                        .await
                        .unwrap();
                    let mut phase_closes = 0;
                    while let Some(Ok(Message::Text(text))) = ws.next().await {
                        assert_eq!(
                            serde_json::from_str::<Value>(&text).unwrap(),
                            json!(["CLOSE", request[1]])
                        );
                        phase_closes += 1;
                    }
                    requests.push(request);
                    closes.push(phase_closes);
                }
                assert!(
                    timeout(Duration::from_millis(1), peer.accept())
                        .await
                        .is_err()
                );
                (requests, closes)
            }));
        }
        let mut input = vec![
            "--home".into(),
            owner.public_key().to_hex(),
            "--timeout-ms".into(),
            "2000".into(),
        ];
        for url in &urls {
            input.extend(["--relay".into(), url.clone()]);
        }
        let mut app = App::start(&input);
        let outcome = app.finish_finite("home-end").await;
        eprintln!("home mode={mode} raw_process_outcome={outcome:?}");
        let mut receipts = Vec::new();
        let mut failed = false;
        for mut task in tasks {
            match timeout(Duration::from_secs(3), &mut task).await {
                Ok(receipt) => match receipt {
                    Ok(receipt) => receipts.push(receipt),
                    Err(error) => {
                        eprintln!("home peer failed: {error}");
                        failed = true;
                    }
                },
                Err(_) => {
                    task.abort();
                    let _ = task.await;
                    failed = true;
                }
            }
        }
        assert!(!failed, "home peer failure after cleanup");
        for (source, (requests, closes)) in receipts.into_iter().enumerate() {
            assert_eq!(requests.len(), 2);
            assert_eq!(
                closes,
                vec![1, usize::from(!(mode == "closed" && source == 1))]
            );
        }
        let (rows, exit, diagnostic) = outcome.unwrap();
        assert_eq!(exit, if mode == "ready" { 0 } else { 1 }, "{diagnostic}");
        assert_eq!(diagnostic.is_empty(), mode == "ready");
        let terminal = rows.last().unwrap();
        assert_eq!(terminal["complete"], mode == "ready");
        assert_eq!(
            terminal["status"],
            if mode == "ready" { "ready" } else { "partial" }
        );
        assert_eq!(terminal["retained"], expected_ids.len());
        assert_eq!(terminal["ids"], json!(expected_ids));
        assert_eq!(terminal["local_activated"], 2);
        let retained = rows
            .iter()
            .filter(|row| row["type"] == "home-note")
            .collect::<Vec<_>>();
        assert_eq!(retained.len(), expected_ids.len());
        assert_eq!(
            retained
                .iter()
                .map(|row| row["id"].clone())
                .collect::<Vec<_>>(),
            expected_ids
        );
        for row in retained {
            let original = notes
                .iter()
                .flatten()
                .find(|note| note["id"] == row["id"])
                .unwrap();
            assert_eq!(row["author"], original["pubkey"]);
            assert_eq!(row["created_at"], original["created_at"]);
            let source = usize::from(original["pubkey"] == author_keys[1]);
            assert_eq!(
                row["sources"],
                if row["id"] == notes[0][0]["id"] && mode != "closed" {
                    json!([0, 1])
                } else {
                    json!([source])
                }
            );
        }
        let sources = rows
            .iter()
            .filter(|row| row["type"] == "home-source")
            .collect::<Vec<_>>();
        assert_eq!(sources.len(), 2);
        for (index, row) in sources.iter().enumerate() {
            assert_eq!(row["relay"], urls[index]);
            if mode == "closed" && index == 1 {
                assert_eq!(row["received"], 0);
                assert_eq!(row["verified"], 0);
                assert_eq!(row["rejected"], 0);
                assert_eq!(row["end"], "closed");
                assert_eq!(row["complete"], false);
                assert_eq!(row["local_activated"], true);
                continue;
            }
            assert_eq!(
                row["received"],
                if mode == "oversend" {
                    51
                } else if mode == "invalid" {
                    27
                } else {
                    26
                }
            );
            assert_eq!(row["verified"], if mode == "oversend" { 50 } else { 26 });
            assert_eq!(row["rejected"], usize::from(mode == "invalid"));
            assert_eq!(row["dropped"], 0);
            assert_eq!(
                row["end"],
                if mode == "oversend" {
                    "oversend"
                } else {
                    "eose"
                }
            );
        }
        assert!(rows.iter().all(|row| !matches!(
            row["type"].as_str(),
            Some("snapshot" | "profile" | "live" | "stopped")
        )));
    }
}

#[tokio::test]
async fn finite_home_empty_or_incomplete_list_never_starts_note_requests() {
    use nostr::prelude::{EventBuilder, FinalizeEvent, Keys, Kind, Tag};
    let owner = Keys::generate();
    let selected = Keys::generate().public_key().to_hex();
    for mode in ["empty", "malformed", "deadline", "closed"] {
        let builder = EventBuilder::new(Kind::ContactList, "inert");
        let builder = if mode == "empty" {
            builder
        } else {
            builder.tag(
                Tag::parse([
                    "p",
                    if mode == "malformed" {
                        "short"
                    } else {
                        selected.as_str()
                    },
                ])
                .unwrap(),
            )
        };
        let event = serde_json::to_value(builder.finalize(&owner).unwrap()).unwrap();
        let (peer, url) = listener().await;
        let owner_hex = owner.public_key().to_hex();
        let expected_owner = owner_hex.clone();
        let task = tokio::spawn(async move {
            let (socket, _) = peer.accept().await.unwrap();
            let mut ws = accept_async(socket).await.unwrap();
            let request: Value =
                serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
            assert_eq!(request[0], "REQ");
            assert_eq!(request.as_array().unwrap().len(), 3);
            assert_eq!(
                request[2],
                json!({"authors":[expected_owner],"kinds":[3],"limit":1})
            );
            if mode == "closed" {
                ws.send(Message::Text(
                    json!(["CLOSED", request[1], "inert"]).to_string().into(),
                ))
                .await
                .unwrap();
            } else {
                ws.send(Message::Text(
                    json!(["EVENT", request[1], event]).to_string().into(),
                ))
                .await
                .unwrap();
                if mode != "deadline" {
                    ws.send(Message::Text(
                        json!(["EOSE", request[1]]).to_string().into(),
                    ))
                    .await
                    .unwrap();
                }
            }
            let mut closes = 0;
            while let Some(Ok(Message::Text(text))) = ws.next().await {
                assert_eq!(
                    serde_json::from_str::<Value>(&text).unwrap(),
                    json!(["CLOSE", request[1]])
                );
                closes += 1;
            }
            let extra = timeout(Duration::from_millis(100), peer.accept())
                .await
                .is_ok();
            (closes, extra)
        });
        let mut app = App::start(&[
            "--home".into(),
            owner_hex,
            "--relay".into(),
            url,
            "--timeout-ms".into(),
            "1000".into(),
        ]);
        let outcome = app.finish_finite("home-end").await;
        eprintln!("home list={mode} raw_process_outcome={outcome:?}");
        let mut task = task;
        let receipt = match timeout(Duration::from_secs(3), &mut task).await {
            Ok(receipt) => receipt.unwrap(),
            Err(_) => {
                task.abort();
                let _ = task.await;
                panic!("home list={mode} peer did not retire");
            }
        };
        assert_eq!(receipt, (usize::from(mode != "closed"), false));
        let (rows, exit, diagnostic) = outcome.unwrap();
        assert_eq!(exit, if mode == "empty" { 0 } else { 1 }, "{diagnostic}");
        assert_eq!(diagnostic.is_empty(), mode == "empty");
        let end = rows.last().unwrap();
        assert_eq!(end["type"], "home-end");
        assert_eq!(end["complete"], mode == "empty");
        assert_eq!(
            end["status"],
            if mode == "empty" {
                "empty-list"
            } else {
                "blocked-list"
            }
        );
        assert_eq!(end["retained"], 0);
        assert_eq!(end["ids"], json!([]));
        assert_eq!(end["local_activated"], 0);
        assert!(rows.iter().all(|row| !matches!(
            row["type"].as_str(),
            Some("home-start" | "home-note" | "home-source" | "profile" | "live" | "snapshot")
        )));
    }
}

#[tokio::test]
async fn finite_home_native_note_limit_counts_65536_original_bytes() {
    use nostr::prelude::{EventBuilder, FinalizeEvent, Keys, Kind, Tag};
    let owner = Keys::generate();
    let author = Keys::generate();
    let author_hex = author.public_key().to_hex();
    let list = serde_json::to_value(
        EventBuilder::new(Kind::ContactList, "inert")
            .tag(Tag::parse(["p", author_hex.as_str()]).unwrap())
            .finalize(&owner)
            .unwrap(),
    )
    .unwrap();
    let note = serde_json::to_value(
        EventBuilder::new(Kind::TextNote, "small signed note")
            .finalize(&author)
            .unwrap(),
    )
    .unwrap();
    for (extra, fragmented) in [(0, false), (1, false), (0, true), (1, true)] {
        let (peer, url) = listener().await;
        let expected_owner = owner.public_key().to_hex();
        let expected_author = author_hex.clone();
        let offered_list = list.clone();
        let offered_note = note.clone();
        let task = tokio::spawn(async move {
            let mut closes = Vec::new();
            let mut wire_bytes = 0;
            for phase in 0..2 {
                let (socket, _) = peer.accept().await.unwrap();
                let mut ws = accept_async(socket).await.unwrap();
                let request: Value =
                    serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap())
                        .unwrap();
                assert_eq!(request[0], "REQ");
                assert_eq!(request.as_array().unwrap().len(), 3);
                assert_eq!(
                    request[2],
                    if phase == 0 {
                        json!({"authors":[expected_owner],"kinds":[3],"limit":1})
                    } else {
                        json!({"authors":[expected_author],"kinds":[1],"limit":50})
                    }
                );
                let mut payload = json!([
                    "EVENT",
                    request[1],
                    if phase == 0 {
                        offered_list.clone()
                    } else {
                        offered_note.clone()
                    }
                ])
                .to_string();
                if phase == 1 {
                    assert!(payload.len() < 65536);
                    payload.push_str(&" ".repeat(65536 + extra - payload.len()));
                    wire_bytes = payload.len();
                }
                if phase == 1 && fragmented {
                    use tokio_tungstenite::tungstenite::protocol::frame::{
                        Frame,
                        coding::{Data, OpCode},
                    };
                    let bytes = payload.into_bytes();
                    ws.send(Message::Frame(Frame::message(
                        bytes[..32768].to_vec(),
                        OpCode::Data(Data::Text),
                        false,
                    )))
                    .await
                    .unwrap();
                    ws.send(Message::Frame(Frame::message(
                        bytes[32768..].to_vec(),
                        OpCode::Data(Data::Continue),
                        true,
                    )))
                    .await
                    .unwrap();
                } else {
                    ws.send(Message::Text(payload.into())).await.unwrap();
                }
                let _ = ws
                    .send(Message::Text(
                        json!(["EOSE", request[1]]).to_string().into(),
                    ))
                    .await;
                let mut count = 0;
                while let Some(message) = ws.next().await {
                    match message {
                        Ok(Message::Text(text)) => {
                            assert_eq!(
                                serde_json::from_str::<Value>(&text).unwrap(),
                                json!(["CLOSE", request[1]])
                            );
                            count += 1;
                        }
                        Ok(Message::Close(_)) | Err(_) => break,
                        _ => {}
                    }
                }
                closes.push(count);
            }
            assert!(
                timeout(Duration::from_millis(1), peer.accept())
                    .await
                    .is_err()
            );
            (wire_bytes, closes)
        });
        let mut app = App::start(&[
            "--home".into(),
            owner.public_key().to_hex(),
            "--relay".into(),
            url,
            "--timeout-ms".into(),
            "1000".into(),
        ]);
        let outcome = app.finish_finite("home-end").await;
        eprintln!(
            "home note bytes={} fragmented={fragmented} process={:?}",
            65536 + extra,
            outcome
                .as_ref()
                .map(|(rows, exit, diagnostic)| (rows.len(), exit, diagnostic))
        );
        let mut task = task;
        let receipt = match timeout(Duration::from_secs(3), &mut task).await {
            Ok(receipt) => receipt.unwrap(),
            Err(_) => {
                task.abort();
                let _ = task.await;
                panic!("home original-byte peer not retired");
            }
        };
        assert_eq!(receipt.0, 65536 + extra);
        assert_eq!(receipt.1[0], 1);
        let (rows, exit, diagnostic) = outcome.unwrap();
        let start = rows.iter().find(|row| row["type"] == "home-start").unwrap();
        assert_eq!(start["message_bytes"], 65536);
        let source = rows
            .iter()
            .find(|row| row["type"] == "home-source")
            .unwrap();
        let end = rows.last().unwrap();
        assert_eq!(exit, if extra == 0 { 0 } else { 1 }, "{diagnostic}");
        assert_eq!(end["complete"], extra == 0);
        assert_eq!(source["complete"], extra == 0);
        if extra == 0 {
            assert_eq!(receipt.1[1], 1);
            assert_eq!(source["end"], "eose");
            assert_eq!(source["received"], 1);
            assert_eq!(source["verified"], 1);
            assert_eq!(end["ids"], json!([note["id"]]));
            assert!(diagnostic.is_empty());
        } else {
            assert!(receipt.1[1] <= 1);
            assert_eq!(source["end"], "failed");
            assert_eq!(source["received"], 0);
            assert_eq!(source["verified"], 0);
            assert_eq!(end["ids"], json!([]));
            assert!(!diagnostic.is_empty());
        }
    }
}

#[tokio::test]
async fn finite_home_note_deadline_and_caller_cancel_retire_pending_demand() {
    use nostr::prelude::{EventBuilder, FinalizeEvent, Keys, Kind, Tag};
    for cancel in [false, true] {
        let owner = Keys::generate();
        let author = Keys::generate().public_key().to_hex();
        let list = serde_json::to_value(
            EventBuilder::new(Kind::ContactList, "inert")
                .tag(Tag::parse(["p", author.as_str()]).unwrap())
                .finalize(&owner)
                .unwrap(),
        )
        .unwrap();
        let owner_hex = owner.public_key().to_hex();
        let (peer, url) = listener().await;
        let config = Config::parse([
            "--home".to_owned(),
            owner_hex.clone(),
            "--relay".into(),
            url.clone(),
            "--timeout-ms".into(),
            "1000".into(),
        ])
        .unwrap();
        let (admitted, note_ready) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let mut admitted = Some(admitted);
            let mut closes = Vec::new();
            for phase in 0..2 {
                let (socket, _) = peer.accept().await.unwrap();
                let mut ws = accept_async(socket).await.unwrap();
                let request: Value =
                    serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap())
                        .unwrap();
                assert_eq!(request[0], "REQ");
                assert_eq!(request.as_array().unwrap().len(), 3);
                assert_eq!(
                    request[2],
                    if phase == 0 {
                        json!({"authors":[owner_hex],"kinds":[3],"limit":1})
                    } else {
                        json!({"authors":[author],"kinds":[1],"limit":50})
                    }
                );
                if phase == 0 {
                    ws.send(Message::Text(
                        json!(["EVENT", request[1], list]).to_string().into(),
                    ))
                    .await
                    .unwrap();
                    ws.send(Message::Text(
                        json!(["EOSE", request[1]]).to_string().into(),
                    ))
                    .await
                    .unwrap();
                } else {
                    admitted.take().unwrap().send(()).unwrap();
                }
                let mut count = 0;
                while let Some(Ok(Message::Text(text))) = ws.next().await {
                    assert_eq!(
                        serde_json::from_str::<Value>(&text).unwrap(),
                        json!(["CLOSE", request[1]])
                    );
                    count += 1;
                }
                closes.push(count);
            }
            assert!(
                timeout(Duration::from_millis(1), peer.accept())
                    .await
                    .is_err()
            );
            closes
        });
        let stop = async move {
            if cancel {
                note_ready.await?;
                Ok(())
            } else {
                std::future::pending::<pipsqueak::Result<()>>().await
            }
        };
        let mut bytes = Vec::new();
        let outcome = timeout(
            Duration::from_secs(3),
            pipsqueak::run(
                config,
                applecider::store::EventStore::new(),
                &mut bytes,
                stop,
            ),
        )
        .await;
        eprintln!("home note cancel={cancel} caller_result={outcome:?}");
        let mut task = task;
        let receipt = match timeout(Duration::from_secs(3), &mut task).await {
            Ok(receipt) => receipt.unwrap(),
            Err(_) => {
                task.abort();
                let _ = task.await;
                panic!("home pending peer not retired");
            }
        };
        assert_eq!(receipt, vec![1, 1]);
        let error = outcome.unwrap().unwrap_err();
        assert_eq!(error.to_string(), "finite home note results incomplete");
        let rows = String::from_utf8(bytes)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .collect::<Vec<_>>();
        let source = rows
            .iter()
            .find(|row| row["type"] == "home-source")
            .unwrap();
        assert_eq!(source["end"], if cancel { "cancelled" } else { "deadline" });
        assert_eq!(source["local_activated"], true);
        assert_eq!(source["received"], 0);
        assert_eq!(source["verified"], 0);
        assert_eq!(source["complete"], false);
        let end = rows.last().unwrap();
        assert_eq!(end["type"], "home-end");
        assert_eq!(end["status"], "partial");
        assert_eq!(end["complete"], false);
        assert_eq!(end["ids"], json!([]));
        assert_eq!(end["retained"], 0);
        assert_eq!(end["local_activated"], 1);
    }
}

#[tokio::test]
async fn finite_home_rejects_matched_bad_signature_and_undecodable_rows_with_a_valid_sibling() {
    use nostr::prelude::{EventBuilder, FinalizeEvent, Keys, Kind, Tag};
    let owner = Keys::generate();
    let author = Keys::generate();
    let author_hex = author.public_key().to_hex();
    let list = serde_json::to_value(
        EventBuilder::new(Kind::ContactList, "inert")
            .tag(Tag::parse(["p", author_hex.as_str()]).unwrap())
            .finalize(&owner)
            .unwrap(),
    )
    .unwrap();
    let valid = serde_json::to_value(
        EventBuilder::new(Kind::TextNote, "VALID_HOME_SIBLING")
            .finalize(&author)
            .unwrap(),
    )
    .unwrap();
    let mut bad = serde_json::to_value(
        EventBuilder::new(Kind::TextNote, "INVALID_HOME_SIGNATURE")
            .finalize(&author)
            .unwrap(),
    )
    .unwrap();
    let signature = bad["sig"].as_str().unwrap();
    bad["sig"] = json!(format!(
        "{}{}",
        if signature.starts_with('0') { "1" } else { "0" },
        &signature[1..]
    ));
    assert_ne!(bad["id"], valid["id"]);
    let (peer, url) = listener().await;
    let owner_hex = owner.public_key().to_hex();
    let expected_owner = owner_hex.clone();
    let expected_note = valid.clone();
    let task = tokio::spawn(async move {
        let mut closes = Vec::new();
        for phase in 0..2 {
            let (socket, _) = peer.accept().await.unwrap();
            let mut ws = accept_async(socket).await.unwrap();
            let request: Value =
                serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
            assert_eq!(request[0], "REQ");
            assert_eq!(request.as_array().unwrap().len(), 3);
            assert_eq!(
                request[2],
                if phase == 0 {
                    json!({"authors":[expected_owner],"kinds":[3],"limit":1})
                } else {
                    json!({"authors":[author_hex],"kinds":[1],"limit":50})
                }
            );
            if phase == 0 {
                ws.send(Message::Text(
                    json!(["EVENT", request[1], list]).to_string().into(),
                ))
                .await
                .unwrap();
            } else {
                ws.send(Message::Text(
                    json!(["EVENT", request[1], bad]).to_string().into(),
                ))
                .await
                .unwrap();
                let mut broken = expected_note.clone();
                broken["content"] = json!("CORRELATED_UNDECODABLE_CONTENT");
                let wire = json!(["EVENT", request[1], broken])
                    .to_string()
                    .replace("\"CORRELATED_UNDECODABLE_CONTENT\"", r#""\ud800""#);
                assert!(wire.contains(r#"\ud800"#));
                assert!(serde_json::from_str::<Value>(&wire).is_err());
                ws.send(Message::Text(wire.into())).await.unwrap();
                ws.send(Message::Text(
                    json!(["EVENT", request[1], expected_note])
                        .to_string()
                        .into(),
                ))
                .await
                .unwrap();
            }
            ws.send(Message::Text(
                json!(["EOSE", request[1]]).to_string().into(),
            ))
            .await
            .unwrap();
            let mut count = 0;
            while let Some(Ok(Message::Text(text))) = ws.next().await {
                assert_eq!(
                    serde_json::from_str::<Value>(&text).unwrap(),
                    json!(["CLOSE", request[1]])
                );
                count += 1;
            }
            closes.push(count);
        }
        assert!(
            timeout(Duration::from_millis(1), peer.accept())
                .await
                .is_err()
        );
        closes
    });
    let mut app = App::start(&[
        "--home".into(),
        owner_hex,
        "--relay".into(),
        url,
        "--timeout-ms".into(),
        "1000".into(),
    ]);
    let outcome = app.finish_finite("home-end").await;
    eprintln!(
        "home rejected-row sibling outcome={:?}",
        outcome
            .as_ref()
            .map(|(rows, exit, diagnostic)| (rows.len(), exit, diagnostic))
    );
    let mut task = task;
    let receipt = match timeout(Duration::from_secs(3), &mut task).await {
        Ok(receipt) => receipt.unwrap(),
        Err(_) => {
            task.abort();
            let _ = task.await;
            panic!("home sibling peer did not retire");
        }
    };
    assert_eq!(receipt, vec![1, 1]);
    let (rows, exit, diagnostic) = outcome.unwrap();
    assert_eq!(exit, 1);
    assert!(diagnostic.contains("finite home note results incomplete"));
    let source = rows
        .iter()
        .find(|row| row["type"] == "home-source")
        .unwrap();
    assert_eq!(source["end"], "eose");
    assert_eq!(source["received"], 3);
    assert_eq!(source["verified"], 1);
    assert_eq!(source["rejected"], 2);
    assert_eq!(source["complete"], false);
    let notes = rows
        .iter()
        .filter(|row| row["type"] == "home-note")
        .collect::<Vec<_>>();
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0]["id"], valid["id"]);
    assert_eq!(notes[0]["author"], valid["pubkey"]);
    assert_eq!(notes[0]["sources"], json!([0]));
    let end = rows.last().unwrap();
    assert_eq!(end["type"], "home-end");
    assert_eq!(end["complete"], false);
    assert_eq!(end["status"], "partial");
    assert_eq!(end["retained"], 1);
    assert_eq!(end["ids"], json!([valid["id"]]));
}
