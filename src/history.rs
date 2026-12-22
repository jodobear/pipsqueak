use super::{ReadMode, Result, report};
use applecider::{
    Filter,
    relay::{Nip01Codec, PooledRelay},
    sdk::{PageProgress, WebSocketClient},
    streams::Capacity,
    transport::ManagedSocket,
};
use serde_json::{Value, json};
use std::{collections::BTreeMap, time::Duration};
use tokio::{sync::mpsc::Sender, time::Instant};

#[derive(Debug)]
pub(super) struct Options {
    pub query: Filter,
    size: usize,
    requests: usize,
    deadline: Duration,
    repair: Option<usize>,
}
impl Options {
    pub fn parse(
        mut values: BTreeMap<String, String>,
        relays: &[String],
        mode: ReadMode,
        author: &str,
        restore: bool,
    ) -> Result<Option<Self>> {
        if values.is_empty() {
            return Ok(None);
        }
        fn number(values: &mut BTreeMap<String, String>, key: &str) -> Result<u64> {
            Ok(values
                .remove(key)
                .ok_or_else(|| format!("{key} required with history"))?
                .parse()?)
        }
        let since = number(&mut values, "--history-since")?;
        let until = number(&mut values, "--history-until")?;
        let size = number(&mut values, "--history-page-size")?;
        if restore && !values.is_empty() {
            return Err("restoring history gaps accepts only the original history scope".into());
        }
        let (requests, deadline) = if restore {
            (0, 0)
        } else {
            (
                number(&mut values, "--history-requests")?,
                number(&mut values, "--history-deadline-ms")?,
            )
        };
        if since > until
            || !(1..=1000).contains(&size)
            || (!restore
                && (!(1..=1000).contains(&requests) || !(1..=3_600_000).contains(&deadline)))
        {
            return Err("history requires since <= until, page size/requests 1..=1000, deadline 1..=3600000 ms".into());
        }
        let repair = values
            .remove("--repair-relay")
            .map(|url| -> Result<usize> {
                let canonical = mode.canonical(&url)?;
                relays
                    .iter()
                    .enumerate()
                    .skip(1)
                    .find(|(_, r)| mode.canonical(r).is_ok_and(|r| r == canonical))
                    .map(|(i, _)| i)
                    .ok_or_else(|| {
                        "repair relay must equal a distinct configured non-primary relay".into()
                    })
            })
            .transpose()?;
        Ok(Some(Self {
            query: Filter {
                since: Some(since),
                until: Some(until),
                ..crate::Config::author_filter(author, 1, size as usize)
            },
            size: size as usize,
            requests: requests as usize,
            deadline: Duration::from_millis(deadline),
            repair,
        }))
    }
}

// One task, one active page. Both sources use the same SDK store and total budget.
pub(super) async fn run(
    client: WebSocketClient,
    relays: Vec<PooledRelay<Nip01Codec<ManagedSocket>>>,
    urls: Vec<String>,
    gaps: &mut Option<crate::gaps::Gaps>,
    options: Options,
    timeout: Duration,
    output: (
        Sender<Value>,
        tokio::sync::oneshot::Receiver<()>,
        Option<tokio::sync::mpsc::Receiver<()>>,
    ),
) {
    let (tx, start, mut manual) = output;
    let started = start.await.is_ok();
    let filter = options.query;
    if let Some(state) = gaps.as_ref().filter(|g| g.restored) {
        let mut work = Vec::new();
        for &second in &state.seconds {
            let pending = Filter {
                since: Some(second),
                until: Some(second),
                ..filter.clone()
            };
            let job = json!({"second":second,"primary_relay":urls[0],"resolved":false,
                "repair_relay":null,"pending":pending,"status":"restored"});
            if tx
                .send(json!({"type":"history-gap","work":job}))
                .await
                .is_err()
            {
                return;
            }
            work.push(job);
        }
        let _ = tx
            .send(
                json!({"type":"history-end","relay":urls[0],"end":"restored",
            "requests":0,"request_budget":0,"counters":{},"counters_complete":true,
            "primary_pending":null,"unresolved_repairs":work,"complete":false}),
            )
            .await;
        return;
    }
    let size = Capacity::new(options.size).expect("validated history size");
    let mut primary = client.history(&relays[0], filter.clone(), size);
    let deadline = Instant::now() + options.deadline;
    let mut requests = 0;
    let mut repairs = Vec::<Value>::new();
    let mut counters = BTreeMap::<String, u64>::new();
    let mut end = if started {
        "traversal-ended"
    } else {
        "interrupted"
    };
    let mut counters_complete = true;
    while started && let Some(requested) = primary.pending().cloned() {
        if requests == options.requests {
            end = "budget";
            break;
        }
        if Instant::now() >= deadline {
            end = "deadline";
            break;
        }
        if let Some(input) = &mut manual {
            if tx.send(json!({"type":"history-ready","source":"primary","requests":requests,"request_budget":options.requests})).await.is_err() { return; }
            match wait_permit(input, deadline).await {
                Permit::Key => {}
                Permit::Deadline => {
                    end = "deadline";
                    break;
                }
                Permit::Closed => {
                    end = "interrupted";
                    break;
                }
            }
            if Instant::now() >= deadline {
                end = "deadline";
                break;
            }
        }
        requests += 1;
        if tx
            .send(
                json!({"type":"history-request","source":"primary","relay":urls[0],
            "request":requests,"requested":requested}),
            )
            .await
            .is_err()
        {
            return;
        }
        let result = tokio::time::timeout_at(deadline, primary.next_page(timeout)).await;
        let (record, progress) = match result {
            Ok(Ok(Some(page))) => {
                // Capture before yielding to output. A later EOSE can clear the repair cursor.
                if let (PageProgress::Gap(t), Some(state)) = (page.progress, gaps.as_mut()) {
                    state.seconds.insert(t);
                }
                let mut record = report("history-page", &urls[0], &page.report);
                record["progress"] = progress_json(page.progress);
                (record, Some(page.progress))
            }
            other => (
                json!({"type":"history-page","relay":urls[0],"end":"interrupted",
                "progress":{"kind":"interrupted"},"counters_known":false,"detail":format!("{other:?}")}),
                None,
            ),
        };
        counters_complete &= record["counters_known"] != false;
        tally(&mut counters, &record);
        let mut record = record;
        record["source"] = json!("primary");
        record["request"] = json!(requests);
        record["requested"] = json!(requested);
        record["pending"] = json!(primary.pending());
        if tx.send(record).await.is_err() {
            return;
        }
        if let Some(PageProgress::Gap(t)) = progress {
            let second = Filter {
                since: Some(t),
                until: Some(t),
                ..filter.clone()
            };
            let mut work = json!({"second":t,"primary_relay":urls[0],"resolved":false,
                "repair_relay":options.repair.map(|i| &urls[i]),"pending":second,
                "status":if options.repair.is_some() { "pending" } else { "unauthorized" }});
            if tx
                .send(json!({"type":"history-gap","work":work}))
                .await
                .is_err()
            {
                return;
            }
            if let Some(i) = options.repair {
                work["status"] = json!("budget");
                if requests < options.requests && Instant::now() < deadline {
                    let mut repair = client.history(&relays[i], second.clone(), size);
                    requests += 1;
                    if tx
                        .send(
                            json!({"type":"history-request","source":"repair","relay":urls[i],
                        "request":requests,"requested":second}),
                        )
                        .await
                        .is_err()
                    {
                        return;
                    }
                    let result = tokio::time::timeout_at(deadline, repair.next_page(timeout)).await;
                    let mut record = match result {
                        Ok(Ok(Some(page))) => {
                            let mut r = report("history-page", &urls[i], &page.report);
                            r["progress"] = progress_json(page.progress);
                            work["status"] = json!("attempted");
                            work["progress"] = progress_json(page.progress);
                            r
                        }
                        other => {
                            work["status"] = json!("interrupted");
                            json!({"type":"history-page","relay":urls[i],"end":"interrupted",
                                "progress":{"kind":"interrupted"},"counters_known":false,"detail":format!("{other:?}")})
                        }
                    };
                    counters_complete &= record["counters_known"] != false;
                    tally(&mut counters, &record);
                    work["pending"] = json!(repair.pending());
                    record["source"] = json!("repair");
                    record["request"] = json!(requests);
                    record["requested"] = json!(second);
                    record["pending"] = json!(repair.pending());
                    let interrupted = record["progress"]["kind"] == "interrupted"
                        || record["counters_known"] == false;
                    if tx.send(record).await.is_err() {
                        return;
                    }
                    repairs.push(work);
                    if interrupted {
                        end = if Instant::now() >= deadline {
                            "deadline"
                        } else {
                            "interrupted"
                        };
                        break;
                    }
                    continue;
                }
            }
            repairs.push(work);
        }
        match progress {
            Some(PageProgress::Overlap(_) | PageProgress::Gap(_)) => {}
            Some(PageProgress::Empty) => break,
            _ => {
                end = if Instant::now() >= deadline {
                    "deadline"
                } else {
                    "interrupted"
                };
                break;
            }
        }
    }
    let _ = tx
        .send(json!({"type":"history-end","relay":urls[0],"end":end,
        "requests":requests,"request_budget":options.requests,"counters":counters,"counters_complete":counters_complete,
        "primary_pending":primary.pending(),"unresolved_repairs":repairs,"complete":false}))
        .await;
}

fn progress_json(progress: PageProgress) -> Value {
    match progress {
        PageProgress::Overlap(t) => json!({"kind":"overlap","second":t}),
        PageProgress::Gap(t) => json!({"kind":"gap","second":t}),
        PageProgress::Empty => json!({"kind":"empty"}),
        _ => json!({"kind":"interrupted"}),
    }
}
fn tally(counters: &mut BTreeMap<String, u64>, record: &Value) {
    for key in [
        "accepted",
        "dropped",
        "invalid",
        "unmatched",
        "future_dated",
        "undecodable",
    ] {
        *counters.entry(key.into()).or_default() += record[key].as_u64().unwrap_or(0);
    }
}

// A key while busy is not permission for a later page.
pub(super) struct Controls {
    permit: Option<tokio::sync::mpsc::Sender<()>>,
    state: ControlState,
}
#[derive(Clone, Copy)]
enum ControlState {
    Starting(bool),
    Idle,
    Busy,
    Done,
}
impl Controls {
    pub(super) fn new(manual: bool) -> (Self, Option<tokio::sync::mpsc::Receiver<()>>) {
        if manual {
            let (tx, rx) = tokio::sync::mpsc::channel(1);
            (
                Self {
                    permit: Some(tx),
                    state: ControlState::Starting(false),
                },
                Some(rx),
            )
        } else {
            (
                Self {
                    permit: None,
                    state: ControlState::Done,
                },
                None,
            )
        }
    }
    pub(super) fn key(&mut self) {
        match self.state {
            ControlState::Starting(_) => self.state = ControlState::Starting(true),
            ControlState::Idle => match self.permit.as_ref().map(|tx| tx.try_send(())) {
                Some(Ok(()) | Err(tokio::sync::mpsc::error::TrySendError::Full(()))) => {
                    self.state = ControlState::Busy
                }
                _ => self.end(),
            },
            ControlState::Busy | ControlState::Done => {}
        }
    }
    pub(super) fn ready(&mut self) {
        if matches!(self.state, ControlState::Done) {
            return;
        }
        let pending = matches!(self.state, ControlState::Starting(true));
        self.state = ControlState::Idle;
        if pending {
            self.key();
        }
    }
    pub(super) fn end(&mut self) {
        self.state = ControlState::Done;
        self.permit.take();
    }
}
#[derive(Debug, PartialEq, Eq)]
enum Permit {
    Key,
    Closed,
    Deadline,
}
async fn wait_permit(rx: &mut tokio::sync::mpsc::Receiver<()>, deadline: Instant) -> Permit {
    if Instant::now() >= deadline {
        return Permit::Deadline;
    }
    tokio::select! {
        biased;
        _ = tokio::time::sleep_until(deadline) => Permit::Deadline,
        key = rx.recv() => if key.is_some() { Permit::Key } else { Permit::Closed },
    }
}
#[cfg(test)]
mod manual_tests {
    use super::*;
    #[test]
    fn busy_history_keys_do_not_queue_later_pages() {
        use tokio::sync::mpsc::error::TryRecvError;
        let (mut control, rx) = Controls::new(true);
        let mut rx = rx.unwrap();
        control.key();
        control.key();
        assert_eq!(
            rx.try_recv(),
            Err(TryRecvError::Empty),
            "history cannot start before admission readiness"
        );
        control.ready();
        assert_eq!(rx.try_recv(), Ok(()));
        for _ in 0..1024 {
            control.key();
        }
        assert_eq!(
            rx.try_recv(),
            Err(TryRecvError::Empty),
            "busy h must not become queued work"
        );
        control.ready();
        assert_eq!(
            rx.try_recv(),
            Err(TryRecvError::Empty),
            "discarded busy keys cannot authorize a page after ready"
        );
        control.key();
        assert_eq!(rx.try_recv(), Ok(()));
        control.end();
        control.ready();
        control.key();
        assert_eq!(
            rx.try_recv(),
            Err(TryRecvError::Disconnected),
            "ended history cannot reopen"
        );
    }
    #[tokio::test(start_paused = true)]
    async fn manual_history_idle_deadline_wakes_and_precedes_late_key() {
        let (tx, mut rx) = tokio::sync::mpsc::channel(1);
        let deadline = Instant::now() + Duration::from_millis(100);
        let task = tokio::spawn(async move { wait_permit(&mut rx, deadline).await });
        tokio::task::yield_now().await;
        tokio::time::advance(Duration::from_millis(100)).await;
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(1), task)
                .await
                .expect("manual idle deadline must wake without key")
                .unwrap(),
            Permit::Deadline
        );
        drop(tx);
        let (tx, mut rx) = tokio::sync::mpsc::channel(1);
        tx.try_send(()).unwrap();
        assert_eq!(
            wait_permit(&mut rx, Instant::now()).await,
            Permit::Deadline,
            "expired budget precedes queued key"
        );
        assert_eq!(
            rx.try_recv(),
            Ok(()),
            "expired key was not consumed as authorization"
        );
    }
    #[tokio::test]
    async fn closing_history_controls_releases_idle_wait() {
        let (mut control, rx) = Controls::new(true);
        let mut rx = rx.unwrap();
        control.ready();
        control.end();
        assert_eq!(
            tokio::time::timeout(
                Duration::from_secs(1),
                wait_permit(&mut rx, Instant::now() + Duration::from_secs(10))
            )
            .await
            .unwrap(),
            Permit::Closed
        );
    }
}
