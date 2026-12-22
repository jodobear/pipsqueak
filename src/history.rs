use super::{ReadMode, Result, report};
use applecider::{
    Filter,
    relay::{Nip01Codec, PooledRelay, RelayIdentity},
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
    pub requests: usize,
    pub deadline: Duration,
    pub selected: Option<(u64, Capacity, usize)>,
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
        let selection = if values.contains_key("--repair-gap")
            || values.contains_key("--repair-page-size")
        {
            if !restore {
                return Err("--repair-gap and --repair-page-size require --history-gaps-in".into());
            }
            let second = number(&mut values, "--repair-gap")?;
            let cap = number(&mut values, "--repair-page-size")?;
            if !(1..=1000).contains(&cap) {
                return Err("--repair-page-size requires 1..=1000".into());
            }
            Some((second, Capacity::new(cap as usize)?))
        } else {
            None
        };
        let read_only = restore && selection.is_none();
        let (requests, deadline) = if read_only {
            if !values.is_empty() {
                return Err("restoring history gaps requires a full repair grant or the original scope alone".into());
            }
            (0, 0)
        } else {
            (
                number(&mut values, "--history-requests")?,
                number(&mut values, "--history-deadline-ms")?,
            )
        };
        if since > until
            || !(1..=1000).contains(&size)
            || (!read_only
                && (!(1..=1000).contains(&requests) || !(1..=3_600_000).contains(&deadline)))
        {
            return Err("history requires since <= until, page size/requests 1..=1000, deadline 1..=3600000 ms".into());
        }
        let repair = values
            .remove("--repair-relay")
            .map(|url| -> Result<usize> {
                let canonical = mode.canonical(&url)?;
                let target = relays
                    .iter()
                    .enumerate()
                    .skip(1)
                    .find(|(_, r)| mode.canonical(r).is_ok_and(|r| r == canonical))
                    .map(|(i, _)| i)
                    .ok_or("repair relay must equal a distinct configured non-primary relay")?;
                // URL parsing and the SDK normalize path segments differently.
                let approved = RelayIdentity::try_new(&url)?;
                if approved != RelayIdentity::try_new(&relays[target])?
                    || approved == RelayIdentity::try_new(&relays[0])?
                {
                    return Err("repair relay must match a distinct configured SDK route".into());
                }
                Ok(target)
            })
            .transpose()?;
        let selected = if let Some((second, cap)) = selection {
            let target = repair.ok_or("--repair-gap requires --repair-relay")?;
            Some((second, cap, target))
        } else {
            None
        };
        Ok(Some(Self {
            selected,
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
                    requests += 1;
                    let Some(record) = repair_page(
                        client.history(&relays[i], second, size),
                        &urls[i],
                        requests,
                        deadline,
                        timeout,
                        &tx,
                    )
                    .await
                    else {
                        return;
                    };
                    if record["counters_known"] == false {
                        work["status"] = json!("interrupted");
                    } else {
                        work["status"] = json!("attempted");
                        work["progress"] = record["progress"].clone();
                    }
                    counters_complete &= record["counters_known"] != false;
                    tally(&mut counters, &record);
                    work["pending"] = record["pending"].clone();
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

// One authorized request. The cursor can finish while its second stays unresolved.
async fn repair_page(
    mut repair: applecider::sdk::History<'_, crate::Socket>,
    url: &str,
    number: usize,
    deadline: Instant,
    timeout: Duration,
    tx: &Sender<Value>,
) -> Option<Value> {
    let requested = repair.pending()?.clone();
    tx.send(
        json!({"type":"history-request","source":"repair","relay":url,
        "request":number,"requested":requested}),
    )
    .await
    .ok()?;
    // Output backpressure can consume the remaining budget.
    let mut record = if Instant::now() >= deadline {
        json!({"type":"history-page","relay":url,"end":"interrupted",
            "progress":{"kind":"interrupted"},"counters_known":false,
            "detail":"deadline elapsed before repair admission"})
    } else {
        match tokio::time::timeout_at(deadline, repair.next_page(timeout)).await {
            Ok(Ok(Some(page))) => {
                let mut r = report("history-page", url, &page.report);
                r["progress"] = progress_json(page.progress);
                r
            }
            other => json!({"type":"history-page","relay":url,"end":"interrupted",
            "progress":{"kind":"interrupted"},"counters_known":false,"detail":format!("{other:?}")}),
        }
    };
    record["source"] = json!("repair");
    record["request"] = json!(number);
    record["requested"] = json!(requested);
    record["pending"] = json!(repair.pending());
    Some(record)
}

pub(crate) struct GapRepair {
    pub primary: String,
    pub target: usize,
    pub url: String,
    pub query: Filter,
    pub size: Capacity,
    pub work: Vec<Value>,
    pub index: usize,
    pub budget: usize,
    pub duration: Duration,
}

impl GapRepair {
    fn summary(&mut self, end: &str, page: Option<&Value>) -> Value {
        let mut counters = BTreeMap::new();
        if let Some(record) = page {
            tally(&mut counters, record);
            self.work[self.index]["progress"] = record["progress"].clone();
        }
        self.work[self.index]["status"] = json!(if end == "attempted" {
            "attempted"
        } else {
            "interrupted"
        });
        json!({"type":"history-end","relay":self.primary,"end":end,
            "requests":usize::from(page.is_some()),"request_budget":self.budget,"counters":counters,
            "counters_complete":page.is_none_or(|r|r["counters_known"] != false),
            "primary_pending":null,"unresolved_repairs":self.work,"complete":false})
    }

    pub fn interrupted(mut self) -> Value {
        self.summary("interrupted", None)
    }

    pub async fn run(
        mut self,
        client: WebSocketClient,
        relays: Vec<PooledRelay<crate::Socket>>,
        timeout: Duration,
        tx: Sender<Value>,
        start: tokio::sync::oneshot::Receiver<()>,
    ) {
        if start.await.is_err() {
            let _ = tx.send(self.interrupted()).await;
            return;
        }
        let deadline = Instant::now() + self.duration;
        let cursor = client.history(&relays[self.target], self.query.clone(), self.size);
        let Some(record) = repair_page(cursor, &self.url, 1, deadline, timeout, &tx).await else {
            return;
        };
        let end = if record["progress"]["kind"] != "interrupted" {
            "attempted"
        } else if Instant::now() >= deadline {
            "deadline"
        } else {
            "interrupted"
        };
        let summary = self.summary(end, Some(&record));
        if tx.send(record).await.is_ok() {
            let _ = tx.send(summary).await;
        }
    }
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
