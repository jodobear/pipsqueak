//! One selected root, bounded marked replies, configured sources only.
use crate::Result;
use applecider::{
    Filter,
    event::{VerifiedEvent, note_ancestry},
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
        nested: bool,
    },
    AuthorOpen {
        generation: u64,
        author_generation: u64,
        root: VerifiedEvent,
        nested: bool,
    },
    Close,
}
#[derive(Clone)]
pub(crate) enum Update {
    Page(u64, Timeline),
    Nested(u64, Timeline, Vec<usize>, Option<Notice>),
    Status(u64, String),
}

const WINDOW: usize = 50;

pub(crate) fn filter(root: &str) -> Filter {
    let mut filter = Filter {
        kinds: Some(vec![1]),
        limit: Some(WINDOW),
        ..Default::default()
    };
    filter.tags.insert("#e".into(), vec![root.into()]);
    filter
}

// A feed may select a reply. Its children can name the original root
// and selected parent separately. A lone reply marker still names a
// direct child, even when the selected note is itself a reply.
fn original(selected: &VerifiedEvent) -> Option<&str> {
    Some(
        note_ancestry(selected)
            .ok()?
            .map_or(&selected.as_event().id, |c| c.root),
    )
}

fn parent_in_thread<'a>(event: &'a VerifiedEvent, selected: &str, root: &str) -> Option<&'a str> {
    let claim = note_ancestry(event).ok()??;
    if claim.root == root
        || (claim.root == selected
            && claim.parent == selected
            && event
                .as_event()
                .tags
                .iter()
                .filter(|t| t[0] == "e" && t.get(3).is_some_and(|s| s == "reply" || s == "root"))
                .count()
                == 1)
    {
        Some(claim.parent)
    } else {
        None
    }
}

pub(crate) fn direct(event: &VerifiedEvent, selected: &VerifiedEvent) -> bool {
    let id = &selected.as_event().id;
    original(selected).and_then(|root| parent_in_thread(event, id, root)) == Some(id.as_str())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Notice {
    MissingParent,
    BoundedPage,
    BoundedView,
}

// Reachability from the selected root, not an e-tag match, determines visibility.
// One bounded page, no extra lookups. Keep sibling order from the SDK and
// visit parents first so a truncated page never strands a child.
pub(crate) fn conversation(
    root: &VerifiedEvent,
    page: &mut Timeline,
) -> (Vec<usize>, Option<Notice>) {
    let root_id = &root.as_event().id;
    let original = original(root);
    let mut children = std::collections::HashMap::<&str, Vec<&VerifiedEvent>>::new();
    for note in &page.events {
        if let Some(parent) = original.and_then(|id| parent_in_thread(note, root_id, id))
            && note.as_event().id != *root_id
        {
            children.entry(parent).or_default().push(note);
        }
    }
    // A mention of a selected reply cannot establish that an absent
    // parent belongs below it. Only the original root scopes the whole tree.
    let ids: std::collections::HashSet<_> = page
        .events
        .iter()
        .map(|note| note.as_event().id.as_str())
        .collect();
    let missing = original == Some(root_id.as_str())
        && children
            .keys()
            .any(|&parent| parent != root_id && !ids.contains(parent));
    let mut notice = if !missing {
        None
    } else if page.events.len() == WINDOW {
        Some(Notice::BoundedPage)
    } else {
        Some(Notice::MissingParent)
    };
    let mut events = Vec::new();
    let mut depths = Vec::new();
    let mut stack = vec![(root, 0)];
    while let Some((note, depth)) = stack.pop() {
        events.push(note.clone());
        depths.push(depth);
        if events.len() == WINDOW {
            if !stack.is_empty() || children.contains_key(note.as_event().id.as_str()) {
                notice = Some(Notice::BoundedView);
            }
            break;
        }
        if let Some(replies) = children.remove(note.as_event().id.as_str()) {
            stack.extend(replies.into_iter().rev().map(|child| (child, depth + 1)));
        }
    }
    page.events = events;
    (depths, notice)
}

pub(crate) fn run<S: TypedRelaySocket>(
    client: Client<S>,
    relays: Vec<PooledRelay<S>>,
    root: VerifiedEvent,
    generation: u64,
    nested: bool,
    timeout: Duration,
    tx: UnboundedSender<Update>,
) -> BoxFuture<'static, ()>
where
    S::ParentEvent: Sync + std::fmt::Debug,
{
    Box::pin(async move {
        let filter = filter(&root.as_event().id);
        let mut snapshots = client.observe(
            filter.clone(),
            Capacity::new(WINDOW).expect("positive bound"),
        );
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
                        Some(Ok(mut page)) if nested => {
                            let (depths, notice) = conversation(&root, &mut page);
                            if tx.send(Update::Nested(generation, page, depths, notice)).is_err() { break; }
                            Ok(())
                        }
                        Some(Ok(mut page)) => {
                            page.events.retain(|event| direct(event, &root));
                            page.events.truncate(WINDOW - 1);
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
        if let Command::Open {
            generation,
            root,
            nested,
        } = command
        {
            self.pending = Some(run(client, relays, root, generation, nested, timeout, tx));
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
