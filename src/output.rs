//! CLI output ownership. No blocking output worker survives shutdown.
use crate::{Config, Result};
use applecider::store::EventStore;
use rustix::fs::OFlags;
use serde_json::Value;
use std::{
    cell::RefCell,
    collections::VecDeque,
    fs::File,
    future::Future,
    io::{self, Write},
    os::unix::fs::OpenOptionsExt,
    rc::Rc,
    time::Duration,
};
use tokio::{io::unix::AsyncFd, sync::Notify, time::Instant};

const BUFFER_BYTES: usize = 1024 * 1024;
// Linux PIPE_BUF. A single nonblocking write <= this size either succeeds in
// full or returns EAGAIN/EPIPE, even when another descriptor writes the pipe.
const PIPE_RECORD_BYTES: usize = 4096;
const DRAIN_TIME: Duration = Duration::from_millis(100);
fn stdout_error(error: impl std::fmt::Display) -> String {
    let error = error.to_string();
    if error.starts_with("stdout: ") {
        error
    } else {
        format!("stdout: {error}")
    }
}

#[derive(Default)]
struct State {
    rows: VecDeque<(Option<String>, Vec<u8>, u64)>,
    bytes: usize,
    error: Option<String>,
    deadline: Option<Instant>,
    done: bool,
}

fn drain_timeout() -> io::Error {
    io::Error::new(
        io::ErrorKind::TimedOut,
        format!(
            "stdout: shutdown drain timed out after {} ms; required output incomplete",
            DRAIN_TIME.as_millis()
        ),
    )
}

impl State {
    fn check_deadline(&self) -> io::Result<()> {
        if self
            .deadline
            .is_some_and(|deadline| Instant::now() >= deadline)
        {
            return Err(drain_timeout());
        }
        Ok(())
    }
}

#[derive(Clone, Default)]
struct Shared {
    state: Rc<RefCell<State>>,
    changed: Rc<Notify>,
}
impl Shared {
    fn fail(&self, error: impl std::fmt::Display) {
        self.state
            .borrow_mut()
            .error
            .get_or_insert_with(|| stdout_error(error));
        self.changed.notify_waiters();
    }
    fn stopping(&self) {
        self.state
            .borrow_mut()
            .deadline
            .get_or_insert_with(|| Instant::now() + DRAIN_TIME);
        self.changed.notify_waiters();
    }
    async fn failed(&self) -> Result<()> {
        loop {
            let notified = self.changed.notified();
            if let Some(error) = &self.state.borrow().error {
                return Err(error.clone().into());
            }
            notified.await;
        }
    }
    async fn cache_ready(&self) -> Result<()> {
        loop {
            let notified = self.changed.notified();
            {
                let state = self.state.borrow();
                if let Some(error) = &state.error {
                    return Err(error.clone().into());
                }
                if state.rows.is_empty() {
                    return Ok(());
                }
            }
            notified.await;
        }
    }
}
pub(crate) trait Output {
    fn refresh_accepts(&self, _generation: u64) -> bool {
        false
    }
    fn home_current(&self) -> Option<crate::refresh::Current> {
        None
    }
    fn refresh_update(&mut self, _update: crate::refresh::Update) -> Result<()> {
        Ok(())
    }
    fn profile(&mut self, _view: &applecider::store::ProfileView) -> Result<()> {
        Ok(())
    }

    fn thread_commands(&mut self) -> Option<tokio::sync::mpsc::Receiver<crate::thread::Command>> {
        None
    }
    fn ui_commands(&mut self) -> Option<tokio::sync::mpsc::Receiver<crate::ui_command::Command>> {
        None
    }
    fn secondary_timeline(
        &mut self,
        _generation: u64,
        _page: &applecider::store::Timeline,
    ) -> Result<()> {
        Ok(())
    }
    fn author_update(&mut self, _update: crate::author::Update) -> Result<()> {
        Ok(())
    }
    fn thread_update(&mut self, _update: crate::thread::Update) -> Result<()> {
        Ok(())
    }

    fn timeline(&mut self, _page: &applecider::store::Timeline) -> Result<()> {
        Ok(())
    }
    fn emit(&mut self, value: Value) -> Result<()>;
}

pub(crate) struct Sync<'a, W>(pub &'a mut W);
impl<W: Write> Output for Sync<'_, W> {
    fn emit(&mut self, value: Value) -> Result<()> {
        serde_json::to_writer(&mut *self.0, &value)?;
        self.0.write_all(b"\n")?;
        self.0.flush()?;
        Ok(())
    }
}

// Bound serialization before allocating a large escaped diagnostic/structural row.
struct Record {
    bytes: Vec<u8>,
    limit: usize,
}
impl Write for Record {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.bytes.len() + bytes.len() > self.limit {
            return Err(io::Error::other("pipe record too large"));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
fn encode(value: &Value) -> Option<Vec<u8>> {
    let mut row = Record {
        bytes: Vec::new(),
        limit: PIPE_RECORD_BYTES - 1,
    };
    serde_json::to_writer(&mut row, value).ok()?;
    row.bytes.push(b'\n');
    Some(row.bytes)
}
fn omit_debug(value: &mut Value) {
    match value {
        Value::Object(fields) => {
            if let Some(Value::String(detail)) = fields.get("detail") {
                // Account for JSON escaping, not just the original UTF-8 length.
                let mut row = Record {
                    bytes: Vec::new(),
                    limit: 1024,
                };
                if serde_json::to_writer(&mut row, detail).is_err() {
                    let bytes = detail.len();
                    fields.insert("detail".into(), Value::String(String::new()));
                    fields.insert("detail_omitted".into(), Value::Bool(true));
                    fields.insert("detail_bytes".into(), bytes.into());
                }
            }
            for value in fields.values_mut() {
                omit_debug(value);
            }
        }
        Value::Array(values) => {
            for value in values {
                omit_debug(value);
            }
        }
        _ => {}
    }
}
fn records(mut value: Value, budget: usize) -> Result<Vec<Vec<u8>>> {
    if let Some(row) = encode(&value) {
        return Ok(vec![row]);
    }
    omit_debug(&mut value);
    if let Some(row) = encode(&value) {
        return Ok(vec![row]);
    }
    if value["type"] == "history-end" {
        let repairs = value
            .as_object_mut()
            .unwrap()
            .remove("unresolved_repairs")
            .and_then(|v| {
                if let Value::Array(values) = v {
                    Some(values)
                } else {
                    None
                }
            })
            .ok_or("stdout: malformed history repairs")?;
        value["type"] = "history-end-parts".into();
        value["group"] = 1.into();
        value["repair_count"] = repairs.len().into();
        let terminal =
            encode(&value).ok_or("stdout: history terminal structural fields exceed 4096 bytes")?;
        let mut rows = Vec::new();
        let mut bytes = terminal.len();
        for (index, work) in repairs.into_iter().enumerate() {
            let part = serde_json::json!({"type":"history-repair-part","group":1,"index":index,"work":work});
            let row = encode(&part)
                .ok_or("stdout: single history repair structural fields exceed 4096 bytes")?;
            bytes += row.len();
            if bytes > budget {
                return Err(
                    "stdout: output queue full; required history continuation cannot be retained"
                        .into(),
                );
            }
            rows.push(row);
        }
        rows.push(terminal);
        return Ok(rows);
    }
    Err("stdout: structural fields exceed 4096 byte atomic pipe record limit".into())
}
struct Queued {
    shared: Shared,
}
impl Output for Queued {
    fn emit(&mut self, mut value: Value) -> Result<()> {
        let key = if value["phase"] == "live"
            && matches!(
                value["type"].as_str(),
                Some("snapshot" | "secondary-snapshot")
            ) {
            value["type"].as_str().map(str::to_owned)
        } else {
            None
        };
        let (budget, replaced_index, prior_replacements) = {
            let state = self.shared.state.borrow();
            let index = key.as_ref().and_then(|key| {
                state
                    .rows
                    .iter()
                    .rposition(|(k, _, _)| k.as_ref() == Some(key))
            });
            let replaced = index.map_or(0, |index| state.rows[index].1.len());
            (
                BUFFER_BYTES - state.bytes + replaced,
                index,
                index.map(|i| state.rows[i].2),
            )
        };
        let replacements = match prior_replacements {
            Some(prior) => match prior.checked_add(1) {
                Some(count) => count,
                None => {
                    self.shared.fail("snapshot replacement count overflow");
                    return Err("stdout: snapshot replacement count overflow".into());
                }
            },
            None => 0,
        };
        if replacements > 0 {
            value["output_gap"] = serde_json::json!({
                "replaced_snapshots": replacements,
                "recovery": "latest_view_only",
                "coverage": "unresolved"
            });
        }
        let rows = match records(value, budget) {
            Ok(rows) => rows,
            Err(error) => {
                self.shared.fail(&error);
                return Err(error);
            }
        };
        let bytes: usize = rows.iter().map(Vec::len).sum();
        if bytes > budget {
            let error =
                "stdout: output queue exceeds 1048576 bytes; required status cannot be retained";
            self.shared.fail(error);
            return Err(error.into());
        }
        let mut state = self.shared.state.borrow_mut();
        if let Some(error) = &state.error {
            return Err(error.clone().into());
        }
        // Value encoding cannot reenter this queue; no await occurs before reuse.
        if let Some(index) = replaced_index {
            let (_, old, _) = state.rows.remove(index).expect("located snapshot");
            state.bytes -= old.len();
        }
        debug_assert!(state.bytes + bytes <= BUFFER_BYTES);
        state.bytes += bytes;
        state
            .rows
            .extend(rows.into_iter().map(|row| (key.clone(), row, replacements)));
        self.shared.changed.notify_waiters();
        Ok(())
    }
}
impl Drop for Queued {
    fn drop(&mut self) {
        self.shared.state.borrow_mut().done = true;
        self.shared.stopping();
    }
}

async fn drain(file: File, shared: Shared) -> Result<()> {
    // SAFETY: File owns its descriptor and never replaces it while registered.
    let fd = unsafe { AsyncFd::register(file) }.map_err(|error| error.into_parts().1)?;
    loop {
        let notified = shared.changed.notified();
        let (done, empty, deadline) = {
            let state = shared.state.borrow();
            if let Some(error) = &state.error {
                return Err(error.clone().into());
            }
            (state.done, state.rows.is_empty(), state.deadline)
        };
        if done && empty {
            return Ok(());
        }
        let attempt = async {
            if empty {
                notified.await;
                return Ok::<(), io::Error>(());
            }
            let mut ready = fd.writable().await?;
            let result = ready.try_io(|fd| {
                let mut state = shared.state.borrow_mut();
                // Readiness may win the select at the cutoff. Stop may also
                // have set a deadline while this write waited for space.
                state.check_deadline()?;
                let row = &state.rows.front().expect("queued row").1;
                let n = fd.get_ref().write(row)?;
                if n != row.len() {
                    return Err(io::Error::other("non-atomic pipe write"));
                }
                state.bytes -= n;
                state.rows.pop_front();
                Ok(())
            });
            if let Ok(result) = result {
                result?;
                shared.changed.notify_waiters();
            }
            Ok(())
        };
        tokio::select! {
            result = attempt => result?,
            _ = shared.changed.notified(), if !empty => {},
            _ = async { if let Some(deadline) = deadline.filter(|_| !empty) { tokio::time::sleep_until(deadline).await } else { std::future::pending().await } } => {
                return Err(drain_timeout().into());
            }
        }
    }
}

/// Run the Linux CLI with bounded, atomic pipe records and interruptible output.
/// Oversized history uses repair continuations; oversized debug detail is marked omitted.
/// Non-pipe outputs retain the synchronous writer contract without interruption guarantees.
pub async fn run_stdout(
    config: Config,
    store: EventStore,
    stop: impl Future<Output = Result<()>>,
    close_secondary: tokio::sync::oneshot::Receiver<()>,
) -> Result<()> {
    // Reopen, never dup + F_SETFL: O_NONBLOCK belongs to the open file
    // description and changing a dup would also change inherited/shared stdout.
    let kind = rustix::fs::FileType::from_raw_mode(
        rustix::fs::fstat(std::io::stdout())
            .map_err(stdout_error)?
            .st_mode,
    );
    if !kind.is_fifo() {
        // Non-pipe writers retain the existing synchronous contract, including
        // shared offsets, append flags, terminals and /dev/null. No device
        // interruption guarantee is made.
        return crate::run_with_commands(
            config,
            store,
            &mut std::io::stdout(),
            stop,
            close_secondary,
        )
        .await;
    }
    let file = std::fs::OpenOptions::new()
        .write(true)
        .custom_flags(OFlags::NONBLOCK.bits() as i32)
        .open("/proc/self/fd/1")
        .map_err(stdout_error)?;
    let shared = Shared::default();
    let output = shared.clone();
    let checkpoint = config.checkpoint_out.clone();
    let runtime = async {
        let mut writer = Queued {
            shared: shared.clone(),
        };
        let stop = async {
            let result =
                tokio::select! { result = stop => result, result = shared.failed() => result };
            shared.stopping();
            result
        };
        if config.home() {
            return crate::home::run(config, &mut writer, stop).await;
        }
        if config.preview() {
            return crate::follows::run(config, &mut writer, stop).await;
        }
        let store = crate::Recovered::start(&config, store)?;
        let store = crate::run_inner(
            config,
            store,
            &mut writer,
            stop,
            close_secondary,
            shared.cache_ready(),
        )
        .await?;
        let checkpoint_requested = checkpoint.is_some();
        crate::save_checkpoint(checkpoint, store).await?;
        // File work may finish after the pipe deadline even when it was empty.
        // Never turn a late checkpoint completion into successful required output.
        if checkpoint_requested {
            shared.state.borrow().check_deadline()?;
        }
        crate::emit(&mut writer, serde_json::json!({"type":"stopped"}))
    };
    let driver = async {
        let result = drain(file, output.clone()).await;
        if let Err(error) = &result {
            output.fail(error);
        }
        result
    };
    let (runtime, output) = tokio::join!(runtime, driver);
    finish_pipe(runtime, output)
}

fn finish_pipe(runtime: Result<()>, output: Result<()>) -> Result<()> {
    let Err(error) = output else {
        return runtime;
    };
    let output = stdout_error(error);
    // The runtime may echo the pipe failure through Shared::failed.
    // A separate save error can mean the checkpoint already exists.
    if let Err(error) = runtime
        && error.to_string() != output
    {
        return Err(format!("{output}; {error}").into());
    }
    Err(output.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::Read, os::fd::OwnedFd};

    fn pipe() -> (std::io::PipeReader, File) {
        let (read, write) = std::io::pipe().unwrap();
        let file = File::from(OwnedFd::from(write));
        let flags = rustix::fs::fcntl_getfl(&file).unwrap();
        rustix::fs::fcntl_setfl(&file, flags | OFlags::NONBLOCK).unwrap();
        (read, file)
    }
    fn queue(shared: &Shared) -> Queued {
        Queued {
            shared: shared.clone(),
        }
    }
    fn send(writer: &mut Queued, value: Value) {
        crate::emit(writer, value).unwrap();
    }
    fn fill(mut file: &File) -> usize {
        let mut bytes = 0;
        loop {
            match file.write(&[b' '; 4096]) {
                Ok(n) => bytes += n,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return bytes,
                other => panic!("fill: {other:?}"),
            }
        }
    }
    #[test]
    fn pipe_failure_preserves_a_distinct_checkpoint_error() {
        let checkpoint = "checkpoint published but finalization failed: directory sync failed";
        let timeout = "stdout: shutdown drain timed out after 100 ms; required output incomplete";
        let message = |runtime, output| finish_pipe(runtime, output).unwrap_err().to_string();
        assert_eq!(
            message(Err(checkpoint.into()), Err(drain_timeout().into())),
            format!("{timeout}; {checkpoint}")
        );
        assert_eq!(message(Err(checkpoint.into()), Ok(())), checkpoint);
        assert_eq!(message(Ok(()), Err(drain_timeout().into())), timeout);
        assert_eq!(
            message(Err(timeout.into()), Err(drain_timeout().into())),
            timeout
        );
        assert_eq!(
            message(Err(checkpoint.into()), Err("Broken pipe".into())),
            format!("stdout: Broken pipe; {checkpoint}")
        );
        finish_pipe(Ok(()), Ok(())).unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn stopped_requires_pipe_space_before_the_deadline() {
        // Keep the deadline between timer ticks. Readiness can be observed
        // at the cutoff before the timer wakes the drain task.
        tokio::time::advance(Duration::from_micros(500)).await;
        for elapsed in [99, 100] {
            let (mut reader, file) = pipe();
            let filled = fill(&file);
            let shared = Shared::default();
            let mut writer = queue(&shared);
            send(&mut writer, serde_json::json!({"type":"stopped"}));
            let start = Instant::now();
            drop(writer);
            let mut drain = Box::pin(drain(file, shared));
            assert!(futures::poll!(&mut drain).is_pending());
            let delay = Duration::from_millis(elapsed);
            tokio::time::advance(delay).await;
            reader.read_exact(&mut vec![0; filled]).unwrap();
            let result = drain.await;
            let mut tail = String::new();
            reader.read_to_string(&mut tail).unwrap();
            if elapsed == 99 {
                result.unwrap();
                assert_eq!(tail, "{\"type\":\"stopped\"}\n");
            } else {
                assert!(tail.is_empty(), "late output {tail:?}");
                assert_eq!(
                    result.unwrap_err().to_string(),
                    "stdout: shutdown drain timed out after 100 ms; required output incomplete"
                );
            }
            assert_eq!(start.elapsed(), delay);
        }
    }
    #[tokio::test]
    async fn full_pipe_shutdown_fails_before_any_drain() {
        let (_reader, file) = pipe();
        assert!(fill(&file) > 0);
        let shared = Shared::default();
        let mut writer = queue(&shared);
        send(
            &mut writer,
            serde_json::json!({"type":"profile","end":"eose"}),
        );
        shared.stopping();
        drop(writer);
        let start = Instant::now();
        let error = drain(file, shared).await.unwrap_err();
        assert!(
            error
                .to_string()
                .contains("stdout: shutdown drain timed out after 100 ms;")
        );
        assert!(start.elapsed() < Duration::from_millis(1000));
    }
    #[tokio::test]
    async fn broken_pipe_fails_without_stopped() {
        let (reader, file) = pipe();
        drop(reader);
        let shared = Shared::default();
        let mut writer = queue(&shared);
        send(
            &mut writer,
            serde_json::json!({"type":"profile","end":"eose"}),
        );
        drop(writer);
        assert!(
            drain(file, shared)
                .await
                .unwrap_err()
                .to_string()
                .contains("Broken pipe")
        );
    }
    #[test]
    fn output_gap_counts_pending_replacements_per_view_and_keeps_status_fifo() {
        let shared = Shared::default();
        let mut writer = queue(&shared);
        let snapshot = |kind: &str, n: u64| serde_json::json!({"type":kind,"phase":"live","ids":[format!("{n:064x}")],"revision":n});
        send(
            &mut writer,
            serde_json::json!({"type":"snapshot","phase":"cache","ids":[]}),
        );
        send(&mut writer, snapshot("snapshot", 1));
        send(&mut writer, snapshot("secondary-snapshot", 1));
        send(
            &mut writer,
            serde_json::json!({"type":"profile","end":"eose"}),
        );
        send(&mut writer, snapshot("snapshot", 2));
        send(&mut writer, snapshot("snapshot", 3));
        send(&mut writer, snapshot("secondary-snapshot", 2));
        send(&mut writer, serde_json::json!({"type":"live","end":"eose"}));
        let state = shared.state.borrow();
        let rows: Vec<Value> = state
            .rows
            .iter()
            .map(|(_, row, _)| serde_json::from_slice(row).unwrap())
            .collect();
        assert_eq!(rows.len(), 5);
        assert_eq!(
            rows.iter()
                .map(|v| v["type"].as_str().unwrap())
                .collect::<Vec<_>>(),
            [
                "snapshot",
                "profile",
                "snapshot",
                "secondary-snapshot",
                "live"
            ]
        );
        assert!(
            rows[0].get("output_gap").is_none()
                && rows[1].get("output_gap").is_none()
                && rows[4].get("output_gap").is_none()
        );
        for (row, count, id) in [(&rows[2], 2, 3), (&rows[3], 1, 2)] {
            assert_eq!(
                row["output_gap"],
                serde_json::json!({"replaced_snapshots":count,"recovery":"latest_view_only","coverage":"unresolved"})
            );
            assert_eq!(row["ids"], serde_json::json!([format!("{id:064x}")]));
        }
        assert_eq!(
            state.bytes,
            state
                .rows
                .iter()
                .map(|(_, row, _)| row.len())
                .sum::<usize>()
        );
    }

    #[tokio::test]
    async fn output_gap_written_then_next_delivery_is_unmarked() {
        let (mut reader, file) = pipe();
        let shared = Shared::default();
        let mut writer = queue(&shared);
        for n in 0..3 {
            send(
                &mut writer,
                serde_json::json!({"type":"snapshot","phase":"live","ids":[format!("{n:064x}")]}),
            );
        }
        let write = async {
            shared.cache_ready().await.unwrap(); // first marked row actually left queue
            send(
                &mut writer,
                serde_json::json!({"type":"snapshot","phase":"live","ids":[format!("{:064x}",3)]}),
            );
            drop(writer);
        };
        let (result, ()) = tokio::join!(drain(file, shared.clone()), write);
        result.unwrap();
        let mut bytes = String::new();
        reader.read_to_string(&mut bytes).unwrap();
        let rows: Vec<Value> = bytes
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["output_gap"]["replaced_snapshots"], 2);
        assert!(rows[1].get("output_gap").is_none());
        assert_eq!(rows[1]["ids"], serde_json::json!([format!("{:064x}", 3)]));
    }

    #[test]
    fn output_gap_maximum_count_and_fifty_ids_fit_and_overflow_fails_closed() {
        let shared = Shared::default();
        let mut writer = queue(&shared);
        let ids: Vec<_> = (0..50).map(|n| format!("{n:064x}")).collect();
        let value =
            serde_json::json!({"type":"snapshot","phase":"live","ids":ids,"revision":u64::MAX});
        send(&mut writer, value.clone());
        shared.state.borrow_mut().rows.front_mut().unwrap().2 = u64::MAX - 1;
        send(&mut writer, value.clone());
        let state = shared.state.borrow();
        let bytes = state.rows.front().unwrap().1.clone();
        assert!(bytes.len() <= PIPE_RECORD_BYTES);
        let row: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(row["ids"], value["ids"]);
        assert_eq!(row["output_gap"]["replaced_snapshots"], u64::MAX);
        let budget = state.bytes;
        drop(state);
        assert!(
            writer
                .emit(value)
                .unwrap_err()
                .to_string()
                .contains("replacement count overflow")
        );
        let state = shared.state.borrow();
        assert_eq!(state.bytes, budget);
        assert_eq!(state.rows.front().unwrap().1, bytes);
        assert!(
            state
                .error
                .as_ref()
                .unwrap()
                .contains("replacement count overflow")
        );
        drop(state);
        assert!(writer.emit(serde_json::json!({"type":"stopped"})).is_err());
    }

    #[test]
    fn output_gap_required_metadata_cannot_silently_exceed_full_queue() {
        let shared = Shared::default();
        let mut writer = queue(&shared);
        let value = serde_json::json!({"type":"snapshot","phase":"live","ids":["old"]});
        send(&mut writer, value.clone());
        let overhead = serde_json::to_vec(&serde_json::json!({"type":"error","relay":""}))
            .unwrap()
            .len()
            + 1;
        while BUFFER_BYTES - shared.state.borrow().bytes >= PIPE_RECORD_BYTES {
            send(
                &mut writer,
                serde_json::json!({"type":"error","relay":"x".repeat(PIPE_RECORD_BYTES-overhead)}),
            );
        }
        let remaining = BUFFER_BYTES - shared.state.borrow().bytes;
        send(
            &mut writer,
            serde_json::json!({"type":"error","relay":"x".repeat(remaining-overhead)}),
        );
        assert_eq!(shared.state.borrow().bytes, BUFFER_BYTES);
        let old = shared.state.borrow().rows.front().unwrap().1.clone();
        assert!(
            writer.emit(value).is_err(),
            "first marker needs real encoded bytes"
        );
        let state = shared.state.borrow();
        assert_eq!(state.bytes, BUFFER_BYTES);
        assert_eq!(state.rows.front().unwrap().1, old);
        assert!(state.error.is_some());
    }

    #[tokio::test]
    async fn output_gap_blocked_shutdown_keeps_deadline_and_no_terminal() {
        let (mut reader, file) = pipe();
        let filled = fill(&file);
        let shared = Shared::default();
        let mut writer = queue(&shared);
        for n in 0..3 {
            send(
                &mut writer,
                serde_json::json!({"type":"snapshot","phase":"live","ids":[format!("{n:064x}")]}),
            );
        }
        send(&mut writer, serde_json::json!({"type":"stopped"}));
        drop(writer);
        let error = drain(file, shared).await.unwrap_err();
        assert_eq!(
            error.to_string(),
            "stdout: shutdown drain timed out after 100 ms; required output incomplete"
        );
        let mut padding = vec![0; filled];
        reader.read_exact(&mut padding).unwrap();
        let mut tail = Vec::new();
        reader.read_to_end(&mut tail).unwrap();
        assert!(
            tail.is_empty(),
            "blocked marker cannot turn into partial or stopped output"
        );
    }

    #[test]
    fn snapshots_coalesce_after_status_and_oversized_records_fail_before_enqueue() {
        let shared = Shared::default();
        let mut writer = queue(&shared);
        send(
            &mut writer,
            serde_json::json!({"type":"snapshot","phase":"live","ids":["old"]}),
        );
        send(
            &mut writer,
            serde_json::json!({"type":"profile","end":"eose"}),
        );
        send(
            &mut writer,
            serde_json::json!({"type":"snapshot","phase":"live","ids":["new"]}),
        );
        assert_eq!(shared.state.borrow().rows.len(), 2);
        let rows: Vec<Value> = shared
            .state
            .borrow()
            .rows
            .iter()
            .map(|(_, row, _)| serde_json::from_slice(row).unwrap())
            .collect();
        assert_eq!(rows[0]["type"], "profile");
        assert_eq!(rows[1]["ids"], serde_json::json!(["new"]));
        assert!(
            records(
                serde_json::json!({"type":"error","relay":"x".repeat(4096)}),
                BUFFER_BYTES
            )
            .is_err()
        );
    }
    #[test]
    fn view_replacement_preserves_status_order_and_full_queue_budget() {
        let snapshot =
            |kind: &str, id: &str| serde_json::json!({"type":kind,"phase":"live","ids":[id]});
        let shared = Shared::default();
        let mut writer = queue(&shared);
        let profile = serde_json::json!({"type":"profile","end":"eose"});
        let live = serde_json::json!({"type":"live","end":"closed"});
        send(&mut writer, snapshot("snapshot", "old"));
        send(&mut writer, profile.clone());
        send(&mut writer, snapshot("secondary-snapshot", "old"));
        send(&mut writer, live.clone());
        send(&mut writer, snapshot("snapshot", "new"));
        send(&mut writer, snapshot("secondary-snapshot", "new"));
        let mut expected = vec![
            profile,
            live,
            snapshot("snapshot", "new"),
            snapshot("secondary-snapshot", "new"),
        ];
        for value in &mut expected[2..] {
            value["output_gap"] = serde_json::json!({"replaced_snapshots":1,"recovery":"latest_view_only","coverage":"unresolved"});
        }
        let state = shared.state.borrow();
        let actual: Vec<Value> = state
            .rows
            .iter()
            .map(|(_, row, _)| serde_json::from_slice(row).unwrap())
            .collect();
        assert_eq!(actual, expected);
        assert_eq!(
            state.bytes,
            expected
                .iter()
                .map(|v| serde_json::to_vec(v).unwrap().len() + 1)
                .sum::<usize>()
        );
        drop(state);

        let shared = Shared::default();
        let mut writer = queue(&shared);
        send(&mut writer, snapshot("snapshot", "old"));
        send(&mut writer, snapshot("snapshot", "old")); // marker already budgeted

        let overhead = serde_json::to_vec(&serde_json::json!({"type":"error","relay":""}))
            .unwrap()
            .len()
            + 1;
        while BUFFER_BYTES - shared.state.borrow().bytes >= PIPE_RECORD_BYTES {
            send(
                &mut writer,
                serde_json::json!({"type":"error","relay":"x".repeat(PIPE_RECORD_BYTES - overhead)}),
            );
        }
        let remaining = BUFFER_BYTES - shared.state.borrow().bytes;
        send(
            &mut writer,
            serde_json::json!({"type":"error","relay":"x".repeat(remaining - overhead)}),
        );
        assert_eq!(shared.state.borrow().bytes, BUFFER_BYTES);
        send(&mut writer, snapshot("snapshot", "new"));
        let rows = shared.state.borrow().rows.len();
        assert_eq!(shared.state.borrow().bytes, BUFFER_BYTES);
        assert!(writer.emit(snapshot("secondary-snapshot", "new")).is_err());
        let state = shared.state.borrow();
        assert_eq!(state.rows.len(), rows);
        assert_eq!(state.bytes, BUFFER_BYTES);
        assert_eq!(state.rows.back().unwrap().0.as_deref(), Some("snapshot"));
        assert_eq!(
            serde_json::from_slice::<Value>(&state.rows.back().unwrap().1).unwrap()["ids"],
            serde_json::json!(["new"])
        );
    }

    #[test]
    fn debug_omission_counts_utf8_before_escaping_and_keeps_small_rows_exact() {
        for detail in ["x".repeat(8192), "é\n\"\\\u{0001}".repeat(400)] {
            let original = serde_json::json!({"type":"error","operation":"live","relay":"ws://127.0.0.1:1","end":"closed","detail":detail});
            let rows = records(original.clone(), BUFFER_BYTES).unwrap();
            assert_eq!(rows.len(), 1);
            let mut value: Value = serde_json::from_slice(&rows[0]).unwrap();
            assert_eq!(value["detail_bytes"], detail.len());
            assert_eq!(value["detail_omitted"], true);
            assert_eq!(value["detail"], "");
            value.as_object_mut().unwrap().remove("detail_bytes");
            value.as_object_mut().unwrap().remove("detail_omitted");
            value["detail"] = detail.into();
            assert_eq!(value, original);
        }
        let value = serde_json::json!({"type":"error","detail":"small\n\"é"});
        let mut expected = serde_json::to_vec(&value).unwrap();
        expected.push(b'\n');
        assert_eq!(records(value, BUFFER_BYTES).unwrap(), vec![expected]);
    }
    fn large_history() -> Value {
        let work = serde_json::json!({"second":100,"primary_relay":"ws://127.0.0.1:12345","repair_relay":null,"resolved":false,"pending":{"authors":["a".repeat(64)],"kinds":[1],"limit":1,"since":100,"until":100},"status":"unauthorized"});
        serde_json::json!({"type":"history-end","end":"budget","requests":32,"request_budget":32,"relay":"ws://127.0.0.1:12345","counters":{},"counters_complete":true,"primary_pending":null,"unresolved_repairs":vec![work;16],"complete":false})
    }
    #[test]
    fn restored_history_terminals_match_the_documented_end_values() {
        let schema: Value =
            serde_json::from_str(include_str!("../docs/output.schema.json")).unwrap();
        for (count, kind) in [(1, "history-end"), (16, "history-end-parts")] {
            let mut summary = large_history();
            summary["end"] = "restored".into();
            summary["requests"] = 0.into();
            summary["request_budget"] = 0.into();
            let work = summary["unresolved_repairs"].as_array_mut().unwrap();
            work.truncate(count);
            for (i, job) in work.iter_mut().enumerate() {
                let i = 1_700_000_000 + i;
                job["status"] = "restored".into();
                job["second"] = i.into();
                job["pending"]["since"] = i.into();
                job["pending"]["until"] = i.into();
            }
            let rows = records(summary, BUFFER_BYTES).unwrap();
            let end: Value = serde_json::from_slice(rows.last().unwrap()).unwrap();
            assert_eq!(end["type"], kind);
            assert_eq!(end["end"], "restored");
            let rule = schema["oneOf"]
                .as_array()
                .unwrap()
                .iter()
                .find(|rule| rule["properties"]["type"]["const"] == kind)
                .unwrap();
            assert!(
                rule["properties"]["end"]["enum"]
                    .as_array()
                    .unwrap()
                    .contains(&serde_json::json!("attempted")),
                "{kind}"
            );
            assert!(
                rule["properties"]["end"]["enum"]
                    .as_array()
                    .unwrap()
                    .contains(&end["end"]),
                "{kind}"
            );
        }
    }

    #[tokio::test]
    async fn continuation_pressure_leaves_incomplete_group_without_terminal_or_stopped() {
        let (mut reader, file) = pipe();
        let filled = fill(&file);
        let mut slot = [0; 4096];
        reader.read_exact(&mut slot).unwrap();
        let shared = Shared::default();
        let mut writer = queue(&shared);
        send(&mut writer, large_history());
        send(&mut writer, serde_json::json!({"type":"stopped"}));
        drop(writer);
        let error = drain(file, shared).await.unwrap_err();
        assert_eq!(
            error.to_string(),
            "stdout: shutdown drain timed out after 100 ms; required output incomplete"
        );
        let mut padding = vec![0; filled - 4096];
        reader.read_exact(&mut padding).unwrap();
        let mut tail = String::new();
        reader.read_to_string(&mut tail).unwrap();
        let rows: Vec<Value> = tail
            .lines()
            .map(|s| serde_json::from_str(s).unwrap())
            .collect();
        assert!(!rows.is_empty());
        assert!(rows.len() < 16);
        for (index, row) in rows.iter().enumerate() {
            assert_eq!(row["type"], "history-repair-part");
            assert_eq!(row["index"], index);
        }
    }
    #[test]
    fn continuation_limits_single_structural_fields_before_enqueuing() {
        let mut summary = large_history();
        summary["unresolved_repairs"][0]["primary_relay"] = "x".repeat(4096).into();
        let shared = Shared::default();
        let mut writer = queue(&shared);
        assert!(
            crate::emit(&mut writer, summary)
                .unwrap_err()
                .to_string()
                .contains("single history repair structural fields")
        );
        assert!(shared.state.borrow().rows.is_empty());
    }
    #[test]
    fn exact_pipe_limit_accepts_whole_record_and_queue_overload_fails_visibly() {
        let base = serde_json::json!({"type":"error", "relay":""});
        let overhead = serde_json::to_vec(&base).unwrap().len() + 1;
        let value =
            serde_json::json!({"type":"error", "relay":"x".repeat(PIPE_RECORD_BYTES - overhead)});
        let shared = Shared::default();
        let mut writer = queue(&shared);
        for _ in 0..BUFFER_BYTES / PIPE_RECORD_BYTES {
            send(&mut writer, value.clone());
        }
        assert_eq!(shared.state.borrow().bytes, BUFFER_BYTES);
        let runtime = crate::emit(&mut writer, value);
        let state = shared.state.borrow();
        assert_eq!(state.bytes, BUFFER_BYTES);
        let output = state.error.clone().unwrap();
        assert_eq!(runtime.as_ref().unwrap_err().to_string(), output);
        assert_eq!(
            finish_pipe(runtime, Err(output.into()))
                .unwrap_err()
                .to_string(),
            "stdout: output queue exceeds 1048576 bytes; required status cannot be retained"
        );
        assert!(
            state
                .rows
                .iter()
                .all(|(_, row, _)| row.len() == PIPE_RECORD_BYTES && row.last() == Some(&b'\n'))
        );
    }

    #[tokio::test]
    async fn temporary_pressure_resumes_whole_records_with_exact_latest_ids() {
        let (mut reader, file) = pipe();
        let filled = fill(&file);
        let shared = Shared::default();
        let mut writer = queue(&shared);
        for n in 0..1000 {
            send(
                &mut writer,
                serde_json::json!({"type":"snapshot","phase":"live","ids":[n.to_string()]}),
            );
        }
        send(&mut writer, serde_json::json!({"type":"stopped"}));
        drop(writer);
        let drain = drain(file, shared);
        let read = async {
            tokio::time::sleep(Duration::from_millis(20)).await;
            let flags = rustix::fs::fcntl_getfl(&reader).unwrap();
            rustix::fs::fcntl_setfl(&reader, flags | OFlags::NONBLOCK).unwrap();
            let mut bytes = vec![0; filled];
            reader.read_exact(&mut bytes).unwrap();
            let mut tail = Vec::new();
            loop {
                let mut bytes = [0; 4096];
                match reader.read(&mut bytes) {
                    Ok(0) => break,
                    Ok(n) => tail.extend_from_slice(&bytes[..n]),
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                        tokio::task::yield_now().await
                    }
                    Err(e) => panic!("{e}"),
                }
            }
            let rows: Vec<Value> = tail
                .split(|b| *b == b'\n')
                .filter(|r| !r.is_empty())
                .map(|r| serde_json::from_slice(r).unwrap())
                .collect();
            assert_eq!(rows.len(), 2);
            assert_eq!(rows[0]["ids"], serde_json::json!(["999"]));
            assert_eq!(
                rows[0]["output_gap"],
                serde_json::json!({"replaced_snapshots":999,"recovery":"latest_view_only","coverage":"unresolved"})
            );
            assert_eq!(rows[1]["type"], "stopped");
        };
        let (result, ()) = tokio::join!(drain, read);
        result.unwrap();
    }
}
