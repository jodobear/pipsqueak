//! One selected root, bounded direct replies, configured sources only.
use crate::Result;
use applecider::{
    Filter,
    event::VerifiedEvent,
    relay::{PooledRelay, TypedRelaySocket},
    sdk::Client,
    store::Timeline,
    streams::Capacity,
};
use futures::{StreamExt, future::BoxFuture, stream::FuturesUnordered};
use std::time::Duration;
use tokio::sync::mpsc::UnboundedSender;

#[derive(Debug)]
pub(crate) enum Command {
    Open {
        generation: u64,
        root: VerifiedEvent,
    },
    Close,
}
#[derive(Clone)]
pub(crate) enum Update {
    Page(u64, Timeline),
    Status(u64, String),
}

pub(crate) fn filter(root: &str) -> Filter {
    let mut filter = Filter {
        kinds: Some(vec![1]),
        limit: Some(50),
        ..Default::default()
    };
    filter.tags.insert("#e".into(), vec![root.into()]);
    filter
}

pub(crate) fn direct(event: &VerifiedEvent, root: &str) -> bool {
    let tags = &event.as_event().tags;
    // Marked replies take precedence. Legacy unmarked ancestry remains unsupported.
    tags.iter().any(|t| {
        t.first().is_some_and(|t| t == "e")
            && t.get(1).is_some_and(|id| id == root)
            && t.get(3).is_some_and(|m| m == "reply")
    })
}

pub(crate) fn run<S: TypedRelaySocket>(
    client: Client<S>,
    relays: Vec<PooledRelay<S>>,
    root: VerifiedEvent,
    generation: u64,
    timeout: Duration,
    tx: UnboundedSender<Update>,
) -> BoxFuture<'static, ()>
where
    S::ParentEvent: Sync + std::fmt::Debug,
{
    Box::pin(async move {
        let filter = filter(&root.as_event().id);
        let mut snapshots =
            client.observe(filter.clone(), Capacity::new(50).expect("positive bound"));
        let mut requests = FuturesUnordered::new();
        for relay in relays {
            let client = client.clone();
            let filter = filter.clone();
            requests.push(async move { client.refresh(&relay, filter, timeout).await });
        }
        loop {
            let result: Result<()> = tokio::select! {
                page = snapshots.next() => {
                    match page {
                        Some(Ok(mut page)) => {
                            page.events.retain(|event| direct(event, &root.as_event().id));
                            page.events.truncate(49);
                            page.events.insert(0, root.clone());
                            if tx.send(Update::Page(generation, page)).is_err() { break; }
                            Ok(())
                        }
                        Some(Err(e)) => Err(e.into()),
                        None => break,
                    }
                }
                Some(report) = requests.next(), if !requests.is_empty() => {
                    let status = match report {
                        Ok(report) => {
                            let state = match &report.end {
                                Some(applecider::client::FetchEnd::Eose) => "Reply refresh ended".into(),
                                Some(applecider::client::FetchEnd::Closed { message }) => format!("Reply refresh closed: {message}"),
                                Some(applecider::client::FetchEnd::Failed(error)) => format!("Reply refresh failed: {error}"),
                                None => "Reply refresh interrupted".into(),
                            };
                            format!("{state} · {} accepted · {} dropped", report.accepted, report.dropped)
                        }
                        Err(e) => format!("Reply refresh failed: {e}"),
                    };
                    if tx.send(Update::Status(generation, status)).is_err() { break; }
                    Ok(())
                }
            };
            if let Err(e) = result {
                let _ = tx.send(Update::Status(generation, e.to_string()));
                break;
            }
        }
    })
}

#[derive(Default)]
pub(crate) struct Session {
    pending: Option<BoxFuture<'static, ()>>,
}
impl Session {
    pub(crate) fn command<S: TypedRelaySocket>(
        &mut self,
        command: Command,
        client: Client<S>,
        relays: Vec<PooledRelay<S>>,
        timeout: Duration,
        tx: UnboundedSender<Update>,
    ) where
        S::ParentEvent: Sync + std::fmt::Debug,
    {
        self.pending.take();
        if let Command::Open { generation, root } = command {
            self.pending = Some(run(client, relays, root, generation, timeout, tx));
        }
    }
    pub(crate) fn active(&self) -> bool {
        self.pending.is_some()
    }
    pub(crate) async fn drive(&mut self) {
        self.pending.as_mut().expect("active session").await;
        self.pending.take();
    }
}
