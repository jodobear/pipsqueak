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
    rows: VecDeque<(Option<String>, Vec<u8>)>,
    bytes: usize,
    error: Option<String>,
    deadline: Option<Instant>,
    done: bool,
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
struct Queued {
    shared: Shared,
    record: Vec<u8>,
    limit: usize,
}
impl Write for Queued {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.record.len() + bytes.len() > self.limit {
            let error = format!(
                "record exceeds {} byte output limit; no bytes of this record written",
                self.limit
            );
            self.shared.fail(&error);
            return Err(io::Error::other(format!("stdout: {error}")));
        }
        self.record.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        let value: Value = serde_json::from_slice(&self.record)?;
        let key = if value["phase"] == "live"
            && matches!(
                value["type"].as_str(),
                Some("snapshot" | "secondary-snapshot")
            ) {
            value["type"].as_str().map(str::to_owned)
        } else {
            None
        };
        let mut state = self.shared.state.borrow_mut();
        if let Some(error) = &state.error {
            return Err(io::Error::other(error.clone()));
        }
        if let Some(key) = &key
            && let Some(index) = state.rows.iter().position(|(k, _)| k.as_ref() == Some(key))
        {
            let (_, old) = state.rows.remove(index).expect("located snapshot");
            state.bytes -= old.len();
        }
        if state.bytes + self.record.len() > BUFFER_BYTES {
            drop(state);
            self.shared
                .fail("output queue exceeds 1048576 bytes; required status cannot be retained");
            return Err(io::Error::other("stdout: output queue full"));
        }
        state.bytes += self.record.len();
        state
            .rows
            .push_back((key, std::mem::take(&mut self.record)));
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
                return Err("stdout: shutdown drain timed out after 100 ms; required output incomplete".into());
            }
        }
    }
}

/// Run the Linux CLI with bounded, atomic pipe records and interruptible output.
/// Pipe records over 4096 bytes fail before writing any part of that record.
/// Non-pipe outputs retain the synchronous writer contract without interruption guarantees.
pub async fn run_stdout(
    config: Config,
    store: EventStore,
    stop: impl Future<Output = Result<()>>,
    close_secondary: tokio::sync::oneshot::Receiver<()>,
) -> Result<()> {
    // Reopen, never dup + F_SETFL: O_NONBLOCK belongs to the open file
    // description and changing a dup would also change inherited/shared stdout.
    let kind = rustix::fs::FileType::from_raw_mode(rustix::fs::fstat(std::io::stdout())?.st_mode);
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
        .map_err(|error| format!("stdout: {error}"))?;
    let shared = Shared::default();
    let output = shared.clone();
    let runtime = async {
        let mut writer = Queued {
            shared: shared.clone(),
            record: Vec::new(),
            limit: PIPE_RECORD_BYTES,
        };
        let stop = async {
            let result =
                tokio::select! { result = stop => result, result = shared.failed() => result };
            shared.stopping();
            result
        };
        crate::run_inner(
            config,
            store,
            &mut writer,
            stop,
            close_secondary,
            shared.cache_ready(),
        )
        .await
    };
    let driver = async {
        let result = drain(file, output.clone()).await;
        if let Err(error) = &result {
            output.fail(error);
        }
        result
    };
    let (runtime, output) = tokio::join!(runtime, driver);
    output.map_err(stdout_error)?;
    runtime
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
            record: Vec::new(),
            limit: PIPE_RECORD_BYTES,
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
            .map(|(_, row)| serde_json::from_slice(row).unwrap())
            .collect();
        assert_eq!(rows[0]["type"], "profile");
        assert_eq!(rows[1]["ids"], serde_json::json!(["new"]));
        for kind in ["error", "history-end"] {
            let shared = Shared::default();
            let mut writer = queue(&shared);
            assert!(
                crate::emit(
                    &mut writer,
                    serde_json::json!({"type":kind,"detail":"x".repeat(4096)})
                )
                .is_err()
            );
            assert!(shared.state.borrow().rows.is_empty());
        }
    }
    #[test]
    fn exact_pipe_limit_accepts_whole_record_and_queue_overload_fails_visibly() {
        let base = serde_json::json!({"type":"error", "detail":""});
        let overhead = serde_json::to_vec(&base).unwrap().len() + 1;
        let value =
            serde_json::json!({"type":"error", "detail":"x".repeat(PIPE_RECORD_BYTES - overhead)});
        let shared = Shared::default();
        let mut writer = queue(&shared);
        for _ in 0..BUFFER_BYTES / PIPE_RECORD_BYTES {
            send(&mut writer, value.clone());
        }
        assert_eq!(shared.state.borrow().bytes, BUFFER_BYTES);
        assert!(crate::emit(&mut writer, value).is_err());
        let state = shared.state.borrow();
        assert_eq!(state.bytes, BUFFER_BYTES);
        assert!(
            state
                .error
                .as_ref()
                .unwrap()
                .contains("required status cannot be retained")
        );
        assert!(
            state
                .rows
                .iter()
                .all(|(_, row)| row.len() == PIPE_RECORD_BYTES && row.last() == Some(&b'\n'))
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
            assert_eq!(rows[1]["type"], "stopped");
        };
        let (result, ()) = tokio::join!(drain, read);
        result.unwrap();
    }
}
