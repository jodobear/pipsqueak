//! Headless feed runtime. The SDK owns verification, ordering, and network reads.
mod author;
mod compose;
mod output;
mod refresh;
mod thread;
mod tui;
use applecider::{
    Filter,
    client::{FetchEnd, RelayFetch},
    event::{Event, VerifiedEvent},
    relay::{PoolConfig, PooledRelayError, ReadRelayFactory, RelayOperationError},
    sdk::WebSocketClient,
    store::{EventStore, Timeline},
    streams::Capacity,
    transport::{ConnectionConfig, WebSocketConfig},
};
use futures::{StreamExt, stream::FuturesUnordered};
pub use output::run_stdout;
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    error::Error,
    fs::File,
    io::{BufRead, BufReader, Write},
    net::IpAddr,
    path::PathBuf,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
pub use tui::{run_tui, terminal_text};
use url::{Host, Url};

pub type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;
mod follows;
mod gaps;
mod history;
mod home;
#[cfg(test)]
use applecider::relay::RelayPool;
pub mod offline;
mod pages;
mod ui_command;
type Socket = applecider::relay::Nip01Codec<applecider::transport::ManagedSocket>;
type Live = applecider::sdk::Live<applecider::client::FetchError<Socket>>;

const MAX_RELAYS: usize = 8;
const MAX_CACHE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_LINE_BYTES: usize = 256 * 1024;
const STORE_EVENTS: usize = 65_536;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReadMode {
    Loopback,
    Public,
}

impl ReadMode {
    fn canonical(self, input: &str) -> Result<String> {
        match self {
            Self::Loopback => validate_relay(input),
            Self::Public => Ok(ReadRelayFactory::validate_public(input)?
                .as_str()
                .to_owned()),
        }
    }

    fn pool_config(self) -> PoolConfig {
        match self {
            Self::Loopback => PoolConfig::default(),
            Self::Public => PoolConfig::default().with_connection_config(ConnectionConfig {
                websocket: WebSocketConfig {
                    max_message_size: 65_536,
                    max_frame_size: 65_536,
                    close_timeout: Duration::from_millis(250),
                    ..Default::default()
                },
                ..Default::default()
            }),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Purpose {
    Author,
    FollowsPreview,
    Home,
}

#[derive(Debug)]
pub struct Config {
    purpose: Purpose,
    home_authors: Option<Vec<String>>,
    home_deadline: Option<tokio::time::Instant>,
    mode: ReadMode,
    tui: bool,
    draft: Option<compose::Options>,
    manual_history: bool,
    cache: Option<PathBuf>,
    checkpoint_in: Option<PathBuf>,
    checkpoint_out: Option<PathBuf>,
    gaps_in: Option<PathBuf>,
    gaps_out: Option<PathBuf>,
    author: String,
    relays: Vec<String>,
    timeout: Duration,
    history: Option<history::Options>,
    secondary: Option<String>,
    reconnect_attempts: usize,
}

impl Config {
    pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Self> {
        let mut args = args.into_iter();
        let mut tui = false;
        let mut purpose = Purpose::Author;
        let (mut draft_author, mut draft_out) = (None, None);
        let mut manual_history = false;
        let (mut cache, mut author, mut timeout) = (None, None, None);
        let (mut secondary, mut reconnect_attempts) = (None, None);
        let (mut checkpoint_in, mut checkpoint_out) = (None, None);
        let mut relays = Vec::new();
        let mut mode = None;
        let (mut gaps_in, mut gaps_out) = (None, None);
        let mut history_options = std::collections::BTreeMap::new();
        let mut seen = HashSet::new();
        while let Some(flag) = args.next() {
            if flag == "--history-manual" {
                if manual_history {
                    return Err("repeated option: --history-manual".into());
                }
                manual_history = true;
                continue;
            }
            if flag == "--tui" {
                if tui {
                    return Err("repeated option: --tui".into());
                }
                tui = true;
                continue;
            }
            let value = args
                .next()
                .ok_or_else(|| format!("missing value for {flag}"))?;
            match flag.as_str() {
                "--draft-author" if draft_author.is_none() => draft_author = Some(value),
                "--draft-out" if draft_out.is_none() => draft_out = Some(PathBuf::from(value)),
                "--cache" if cache.is_none() => cache = Some(PathBuf::from(value)),
                "--checkpoint-in" if checkpoint_in.is_none() => {
                    checkpoint_in = Some(PathBuf::from(value))
                }
                "--checkpoint-out" if checkpoint_out.is_none() => {
                    checkpoint_out = Some(PathBuf::from(value))
                }
                "--author" if author.is_none() => author = Some(value),
                "--home" if author.is_none() => {
                    author = Some(value);
                    purpose = Purpose::Home;
                }
                "--follows-preview" if author.is_none() => {
                    author = Some(value);
                    purpose = Purpose::FollowsPreview;
                }
                "--timeout-ms" if timeout.is_none() => {
                    let ms: u64 = value.parse()?;
                    if !(1..=3_600_000).contains(&ms) {
                        return Err("timeout must be 1..=3600000 milliseconds".into());
                    }
                    timeout = Some(Duration::from_millis(ms));
                }
                "--secondary-author" if secondary.is_none() => secondary = Some(value),
                "--reconnect-attempts" if reconnect_attempts.is_none() => {
                    let n: usize = value.parse()?;
                    if n > 3 {
                        return Err("reconnect attempts must be 0..=3".into());
                    }
                    reconnect_attempts = Some(n);
                }
                "--relay" | "--public-read" => {
                    let requested = if flag == "--public-read" {
                        ReadMode::Public
                    } else {
                        ReadMode::Loopback
                    };
                    if *mode.get_or_insert(requested) != requested {
                        return Err("--relay and --public-read cannot be combined".into());
                    }
                    if !seen.insert(requested.canonical(&value)?) {
                        return Err("duplicate relay".into());
                    }
                    relays.push(value);
                    if relays.len() > MAX_RELAYS {
                        return Err("at most 8 relays allowed".into());
                    }
                }
                "--history-gaps-in" if gaps_in.is_none() => gaps_in = Some(PathBuf::from(value)),
                "--history-gaps-out" if gaps_out.is_none() => gaps_out = Some(PathBuf::from(value)),
                "--history-since"
                | "--history-until"
                | "--history-page-size"
                | "--history-requests"
                | "--history-deadline-ms"
                | "--repair-gap"
                | "--repair-page-size"
                | "--repair-relay" => {
                    if history_options.insert(flag.clone(), value).is_some() {
                        return Err(format!("repeated option: {flag}").into());
                    }
                }
                _ => return Err(format!("unknown or repeated option: {flag}").into()),
            }
        }
        if matches!(purpose, Purpose::FollowsPreview | Purpose::Home)
            && ((tui && purpose == Purpose::FollowsPreview)
                || cache.is_some()
                || checkpoint_in.is_some()
                || checkpoint_out.is_some()
                || gaps_in.is_some()
                || gaps_out.is_some()
                || draft_author.is_some()
                || draft_out.is_some()
                || secondary.is_some()
                || reconnect_attempts.is_some()
                || manual_history
                || !history_options.is_empty())
        {
            return Err(if purpose == Purpose::Home {
                "finite home accepts only its owner, explicit sources and timeout".into()
            } else {
                "follow-list preview accepts only its owner, explicit sources and timeout".into()
            });
        }
        let author = read_author(&author.ok_or("--author required")?)?;
        let secondary = secondary.as_deref().map(read_author).transpose()?;
        if let Some(other) = &secondary
            && other == &author
        {
            return Err("secondary author must differ from primary".into());
        }
        let mode = mode.ok_or("at least one --relay or --public-read required")?;
        if gaps_in.is_some() && (checkpoint_in.is_none() || manual_history) {
            return Err(
                "--history-gaps-in requires --checkpoint-in and no manual traversal".into(),
            );
        }
        if gaps_out.is_some() && checkpoint_out.is_none() {
            return Err("--history-gaps-out requires --checkpoint-out".into());
        }
        let history =
            history::Options::parse(history_options, &relays, mode, &author, gaps_in.is_some())?;
        if history.is_none() && (gaps_in.is_some() || gaps_out.is_some()) {
            return Err("history gaps require the original history scope".into());
        }
        if manual_history && (!tui || history.is_none()) {
            return Err("--history-manual requires --tui and complete history options".into());
        }
        if mode == ReadMode::Public {
            if cache.is_some()
                || checkpoint_in.is_some()
                || checkpoint_out.is_some()
                || draft_author.is_some()
                || draft_out.is_some()
            {
                return Err("--public-read requires an empty session without cache, checkpoint or draft options".into());
            }
            if reconnect_attempts.unwrap_or(0) != 0 {
                return Err("--public-read does not retry connections".into());
            }
        } else if purpose == Purpose::Author && cache.is_some() == checkpoint_in.is_some() {
            return Err("exactly one of --cache or --checkpoint-in required".into());
        }
        let draft = compose::Options::parse(tui, draft_author, draft_out)?;
        if let (Some(draft), Some(checkpoint)) = (&draft, &checkpoint_out) {
            draft.check_destination(checkpoint)?;
        }
        if let (Some(dir), Some(path)) = (&gaps_out, &checkpoint_out) {
            if let Some(draft) = &draft {
                draft.check_destination(dir)?;
            }
            let mut staging = path.as_os_str().to_owned();
            staging.push(".tmp");
            if same_destination(dir, path)? || same_destination(dir, staging.as_ref())? {
                return Err("history gaps must differ from checkpoint and staging paths".into());
            }
        }
        Ok(Self {
            purpose,
            home_authors: None,
            home_deadline: None,
            mode,
            tui,
            draft,
            manual_history,
            secondary,
            reconnect_attempts: reconnect_attempts.unwrap_or(0),
            history,
            cache,
            checkpoint_in,
            checkpoint_out,
            gaps_in,
            gaps_out,
            author,
            relays,
            timeout: timeout.ok_or("--timeout-ms required")?,
        })
    }

    /// Whether the CLI should open the interactive terminal feed.
    pub fn tui(&self) -> bool {
        self.tui
    }

    /// Whether this invocation requests a finite follow-list preview.
    pub fn preview(&self) -> bool {
        self.purpose == Purpose::FollowsPreview
    }

    /// Whether this session uses only explicitly granted public WSS relays.
    pub fn public_read(&self) -> bool {
        self.mode == ReadMode::Public
    }

    /// Whether this invocation requests finite machine home results.
    pub fn home(&self) -> bool {
        self.purpose == Purpose::Home
    }

    fn filter(&self, kind: u64, limit: usize) -> Filter {
        let mut filter = Self::author_filter(&self.author, kind, limit);
        if kind == 1
            && let Some(authors) = &self.home_authors
        {
            filter.authors = Some(authors.clone());
        }
        filter
    }

    fn author_filter(author: &str, kind: u64, limit: usize) -> Filter {
        Filter {
            authors: Some(vec![author.to_owned()]),
            kinds: Some(vec![kind]),
            limit: Some(limit),
            ..Default::default()
        }
    }
}

fn read_author(value: &str) -> Result<String> {
    use nostr::{
        key::PublicKey,
        nips::nip19::{FromBech32, ToBech32},
    };
    if value.starts_with("npub1") && value.len() == 63 {
        let key = PublicKey::from_bech32(value).map_err(|_| "invalid npub public key")?;
        if key.to_bech32().map_err(|_| "invalid npub public key")? != value {
            return Err("noncanonical npub public key".into());
        }
        return Ok(key.to_hex());
    }
    validate_author(value)?;
    Ok(value.to_owned())
}

fn validate_author(author: &str) -> Result<()> {
    if author.len() != 64
        || !author
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err("author must be 64 lowercase hex characters".into());
    }
    Ok(())
}

fn validate_relay(input: &str) -> Result<String> {
    let url = Url::parse(input)?;
    // Inspect the raw authority too: URL parsers normalize legacy IPv4 forms.
    let authority = input
        .strip_prefix("ws://")
        .ok_or("relay must use ws://")?
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default();
    let raw_host = if authority.starts_with('[') {
        authority
            .split_once(']')
            .map(|(h, _)| &h[1..])
            .ok_or("invalid IPv6")?
    } else {
        authority.split(':').next().unwrap_or_default()
    };
    let ip: IpAddr = raw_host
        .parse()
        .map_err(|_| "relay requires explicit loopback IP")?;
    if url.scheme() != "ws"
        || !ip.is_loopback()
        || !matches!(url.host(), Some(Host::Ipv4(_)) | Some(Host::Ipv6(_)))
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return Err("relay requires ws:// loopback IP, no credentials or fragment".into());
    }
    Ok(url.to_string())
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

// Checkpoint metadata is trusted state, unlike untrusted signed cache rows.
// Callers must own and trust the entire path, including its ancestors.
fn private_checkpoint_parent(path: &std::path::Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let absolute = std::path::absolute(path)?;
    let parent = absolute
        .parent()
        .ok_or("checkpoint needs a parent directory")?;
    let metadata = std::fs::metadata(parent)?;
    if !metadata.is_dir() || metadata.permissions().mode() & 0o077 != 0 {
        return Err("checkpoint requires a trusted private parent directory".into());
    }
    Ok(())
}

fn same_destination(a: &std::path::Path, b: &std::path::Path) -> Result<bool> {
    use std::os::unix::fs::MetadataExt;
    let parent = |path: &std::path::Path| -> Result<_> {
        let absolute = std::path::absolute(path)?;
        let meta = std::fs::metadata(absolute.parent().ok_or("output needs a directory")?)?;
        Ok((meta.dev(), meta.ino()))
    };
    Ok(a.file_name() == b.file_name() && parent(a)? == parent(b)?)
}

#[derive(Debug)]
struct Recovered {
    store: EventStore,
    gaps: Option<gaps::Gaps>,
}

impl Recovered {
    fn start(config: &Config, store: EventStore) -> Result<Self> {
        let gaps = gaps::Gaps::start(config, store.revision())?;
        Ok(Self { store, gaps })
    }
}

async fn save_checkpoint(path: Option<PathBuf>, recovered: Recovered) -> Result<()> {
    if let Some(path) = path {
        tokio::task::spawn_blocking(move || -> Result<()> {
            private_checkpoint_parent(&path)?;
            let Recovered { store, gaps } = recovered;
            if let Some(gaps) = gaps
                && let Some(dir) = &gaps.output
            {
                gaps.save(dir, &path, &store)?;
            } else {
                store.save_checkpoint(&path, MAX_CACHE_BYTES as usize)?;
            }
            Ok(())
        })
        .await??;
    }
    Ok(())
}

fn fresh_file(path: &std::path::Path, purpose: &str) -> Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let last = path
        .as_os_str()
        .as_bytes()
        .rsplit(|b| *b == b'/')
        .next()
        .unwrap_or_default();
    if matches!(last, b"" | b"." | b"..") {
        return Err(
            format!("{purpose} output needs a fresh filename, not a directory spelling").into(),
        );
    }
    private_checkpoint_parent(path)?;
    match std::fs::symlink_metadata(path) {
        Ok(_) => return Err(format!("{purpose} output must be a fresh path").into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    Ok(())
}

fn fresh_store() -> Result<EventStore> {
    Ok(EventStore::new().with_event_capacity(Capacity::new(STORE_EVENTS)?))
}

/// Load verified JSONL or a bounded trusted checkpoint before starting either driver.
/// Public reads use a fresh in-memory store. Every run entry point discards
/// any supplied store in this mode before reading snapshots or opening relays.
/// Also validates checkpoint destinations. With checkpoint options, callers must
/// use `Config::parse`, then `load_cache(&config)`, then a `run*` entry point.
/// Supplying an unrelated store bypasses startup validation and is unsupported
/// for checkpoint configurations. Save rechecks the private parent as well.
pub fn load_cache(config: &Config) -> Result<EventStore> {
    if config.public_read() || config.preview() || config.home() {
        return fresh_store();
    }
    if let Some(input) = &config.gaps_in {
        use std::os::unix::fs::MetadataExt;
        let dir = std::fs::metadata(input)?;
        for path in [
            config.checkpoint_out.as_deref(),
            config.gaps_out.as_deref(),
            config.draft.as_ref().map(compose::Options::destination),
        ]
        .into_iter()
        .flatten()
        {
            let absolute = std::path::absolute(path)?;
            let parent = std::fs::metadata(absolute.parent().ok_or("missing output parent")?)?;
            if (dir.dev(), dir.ino()) == (parent.dev(), parent.ino()) {
                return Err("outputs cannot change the input history gap directory".into());
            }
        }
    }
    if let Some(dir) = &config.gaps_out {
        fresh_file(dir, "history gaps")?;
    }
    if let Some(path) = &config.checkpoint_out {
        fresh_file(path, "checkpoint")?;
    }
    if let Some(path) = &config.checkpoint_in {
        private_checkpoint_parent(path)?;
        let store = EventStore::load_checkpoint(path, MAX_CACHE_BYTES as usize)?;
        if store.len() > STORE_EVENTS {
            return Err("checkpoint exceeds 65536 retained events".into());
        }
        return Ok(store.with_event_capacity(Capacity::new(STORE_EVENTS)?));
    }
    let file = File::open(config.cache.as_ref().ok_or("--cache required")?)?;
    if file.metadata()?.len() > MAX_CACHE_BYTES {
        return Err("cache exceeds 16 MiB".into());
    }
    let mut reader = BufReader::new(file);
    let mut store = fresh_store()?;
    let mut row = Vec::new();
    let mut total = 0_u64;
    let mut number = 0;
    loop {
        row.clear();
        let n = std::io::Read::take(&mut reader, (MAX_LINE_BYTES + 1) as u64)
            .read_until(b'\n', &mut row)?;
        if n == 0 {
            break;
        }
        number += 1;
        total += n as u64;
        if n > MAX_LINE_BYTES || total > MAX_CACHE_BYTES {
            return Err(format!("cache line {number}: size limit exceeded").into());
        }
        let event: Event =
            serde_json::from_slice(&row).map_err(|e| format!("cache line {number}: {e}"))?;
        if event.kind != 1 {
            return Err(format!("cache line {number}: expected kind 1").into());
        }
        let event = VerifiedEvent::try_from(event)
            .map_err(|e| format!("cache line {number}: verification failed: {e}"))?;
        // Verify all rows, even outside the selected author. Retain selected rows only.
        if event.as_event().pubkey == config.author
            || config.secondary.as_ref() == Some(&event.as_event().pubkey)
        {
            store.insert(event, None, now());
        }
    }
    Ok(store)
}

fn emit(out: &mut impl output::Output, value: Value) -> Result<()> {
    out.emit(value)
}

fn ids(page: &Timeline) -> Vec<String> {
    page.events
        .iter()
        .map(|e| e.as_event().id.clone())
        .collect()
}

fn report<E: std::fmt::Debug>(
    kind: &str,
    relay: &str,
    r: &RelayFetch<PooledRelayError<RelayOperationError<E>>>,
) -> Value {
    let end = match &r.end {
        Some(FetchEnd::Eose) => "eose",
        Some(FetchEnd::Closed { .. }) => "closed",
        Some(FetchEnd::Failed(PooledRelayError::Relay(RelayOperationError::Timeout {
            ..
        }))) => "timeout",
        Some(FetchEnd::Failed(_)) => "failed",
        None if kind == "profile" || kind == "history-page" => "interrupted",
        None => "pending",
    };
    json!({"type":kind,"relay":relay,"end":end,"accepted":r.accepted,
        "dropped":r.dropped,"invalid":r.invalid,"unmatched":r.unmatched,
        "future_dated":r.future_dated,"undecodable":r.undecodable,
        "detail":format!("{:?}",r.end)})
}

fn emit_report<E: std::fmt::Debug>(
    out: &mut impl output::Output,
    kind: &str,
    relay: &str,
    r: &RelayFetch<PooledRelayError<RelayOperationError<E>>>,
) -> Result<()> {
    let record = report(kind, relay, r);
    emit(out, record.clone())?;
    if matches!(r.end, Some(FetchEnd::Closed { .. } | FetchEnd::Failed(_))) {
        emit(
            out,
            json!({"type":"error","operation":kind,"relay":relay,
            "end":record["end"],"detail":record["detail"]}),
        )?;
    }
    Ok(())
}

/// Drive a selected feed until the supplied stop future resolves.
/// Output writes are flushed; callers should provide a promptly draining writer.
/// A blocked synchronous write/flush cannot be interrupted by the stop future.
pub async fn run(
    config: Config,
    store: EventStore,
    out: &mut impl Write,
    stop: impl Future<Output = Result<()>>,
) -> Result<()> {
    let (_tx, rx) = tokio::sync::oneshot::channel();
    run_with_commands(config, store, out, stop, rx).await
}

/// Run with one close-secondary signal. Sender drop alone does not close or stop.
/// As with [`run`], synchronous writers must drain promptly.
pub async fn run_with_commands(
    config: Config,
    store: EventStore,
    out: &mut impl Write,
    stop: impl Future<Output = Result<()>>,
    close_secondary: tokio::sync::oneshot::Receiver<()>,
) -> Result<()> {
    if config.home() {
        return home::run(config, &mut output::Sync(out), stop).await;
    }
    if config.preview() {
        return follows::run(config, &mut output::Sync(out), stop).await;
    }
    let checkpoint = config.checkpoint_out.clone();
    let mut writer = output::Sync(out);
    let store = Recovered::start(&config, store)?;
    let store = run_inner(config, store, &mut writer, stop, close_secondary, async {
        Ok(())
    })
    .await?;
    save_checkpoint(checkpoint, store).await?;
    emit(&mut writer, json!({"type":"stopped"}))
}

async fn run_inner(
    mut config: Config,
    Recovered {
        mut store,
        mut gaps,
    }: Recovered,
    out: &mut impl output::Output,
    stop: impl Future<Output = Result<()>>,
    mut close_secondary: tokio::sync::oneshot::Receiver<()>,
    cache_ready: impl Future<Output = Result<()>>,
) -> Result<Recovered> {
    // Library callers can inject a store. Even an empty one may retain private rank history.
    if config.public_read() || config.home_authors.is_some() {
        store = fresh_store()?;
    }
    tokio::pin!(stop);
    let mut ui_commands = out.ui_commands();
    // Config's flag selects the CLI entry point. Public callers select their
    // writer independently, so only the actual UI receiver grants UI behavior.
    let interactive = ui_commands.is_some();
    if config.manual_history && !interactive {
        return Err("manual history requires interactive terminal".into());
    }
    let (mut history_controls, manual_receiver) = history::Controls::new(config.manual_history);
    let mut pending_secondary = None;
    let size = Capacity::new(50)?;
    let filter = config.filter(1, 50);
    let mut local_filter = filter.clone();
    let local_size = if interactive {
        local_filter.limit = None;
        Capacity::new(STORE_EVENTS)?
    } else {
        size
    };
    let cached = store.timeline(&local_filter, local_size);
    out.timeline(&cached)?;
    let mut last_ids = ids(&cached);
    emit(
        out,
        json!({"type":"snapshot","phase":"cache","ids":last_ids}),
    )?;
    let secondary_filter = config.secondary.as_ref().map(|author| Filter {
        authors: Some(vec![author.clone()]),
        kinds: Some(vec![1]),
        limit: Some(50),
        ..Default::default()
    });
    let local_secondary = secondary_filter.clone().map(|mut f| {
        if interactive {
            f.limit = None;
        }
        f
    });
    let secondary_cached = local_secondary
        .as_ref()
        .map(|f| store.timeline(f, local_size));
    let mut secondary_ids = secondary_cached.as_ref().map(ids).unwrap_or_default();
    if let Some(page) = &secondary_cached
        && interactive
    {
        out.secondary_timeline(0, page)?;
    }
    if secondary_filter.is_some() {
        emit(
            out,
            json!({"type":"secondary-snapshot","phase":"cache","ids":secondary_ids}),
        )?;
    }
    let retry = if let Some(state) = gaps.as_ref().filter(|g| g.restored) {
        // Take the original query out of the traversal path, even during repair.
        let scope = config.history.take().ok_or("missing history scope")?;
        state.report(out, &config.relays, scope)?
    } else {
        None
    };
    let mut thread_commands = out.thread_commands();
    let mut pending_thread = None;
    tokio::pin!(cache_ready);
    // Before contact is allowed, retire local commands and retain only latest open.
    // This keeps bounded input draining while the first cache frame is stalled.
    // CLI must physically flush both cache records before contacting any relay.
    loop {
        tokio::select! {
            biased;
            result = &mut stop => {
                result?;
                if let Some(retry) = retry {
                    emit(out, retry.interrupted())?;
                }
                return Ok(Recovered {store, gaps});
            }
            result = &mut cache_ready => { result?; break; }
            () = async {
                if let Some(deadline) = config.home_deadline.filter(|_| config.home_authors.as_ref().is_none_or(|authors| !authors.is_empty())) { tokio::time::sleep_until(deadline).await; }
                else { std::future::pending().await }
            } => return Err("home startup deadline elapsed before the selected feed frame".into()),
            command = async { ui_commands.as_mut().unwrap().recv().await }, if ui_commands.is_some() => {
                match command {
                    Some(crate::ui_command::Command::Secondary { generation, open }) => pending_secondary = Some((generation, open)),
                    Some(crate::ui_command::Command::History) => history_controls.key(),
                    Some(crate::ui_command::Command::Refresh { request }) => {
                        request.withdraw();
                        out.refresh_update(refresh::Update::Failed(request.generation, "Refresh failed: initial feed frame is still pending".into()))?;
                    }
                    Some(crate::ui_command::Command::Author { .. }) => {},
                    None => { ui_commands.take(); }
                }
            }
            command = async { thread_commands.as_mut().unwrap().recv().await }, if thread_commands.is_some() => {
                match command {
                    Some(command @ thread::Command::Open { .. }) => pending_thread = Some(command),
                    Some(thread::Command::AuthorOpen { .. }) => {},
                    Some(thread::Command::Close) => pending_thread = None,
                    None => { thread_commands.take(); }
                }
            }
        }
    }
    if config.home_authors.as_ref().is_none_or(|a| !a.is_empty())
        && config
            .home_deadline
            .is_some_and(|deadline| tokio::time::Instant::now() >= deadline)
    {
        return Err("home startup deadline elapsed before note admission".into());
    }
    let mut transport = Some(refresh::Transport::new(
        config.mode,
        &config.relays,
        config.home_authors.is_some(),
    )?);
    let mut relays = transport.as_ref().unwrap().relays.clone();
    // Each relay may hold a feed, a profile refresh and a thread refresh.
    // One history page and one explicit secondary may also use the first peer.
    let reads = Capacity::new(MAX_RELAYS * 3 + 2)?;
    let (client, owner) = WebSocketClient::open(store, reads, now);
    let owner = tokio::spawn(owner);
    // A home lease must be granted and observed before the original cutoff.
    // The inert pool cannot turn an unobserved late SDK grant into wire demand.
    if config.home_deadline.is_none() {
        transport
            .as_mut()
            .unwrap()
            .start
            .take()
            .unwrap()
            .send(())
            .map_err(|_| "note transport refused start")?;
    }
    let (thread_tx, mut thread_rx) = tokio::sync::mpsc::unbounded_channel();
    let mut thread = thread::Session::default();
    if let Some(command) = pending_thread {
        thread.command(
            command,
            client.clone(),
            relays.clone(),
            config.timeout,
            thread_tx.clone(),
        );
    }
    let mut snapshots = client.observe(local_filter, local_size);
    let mut secondary_generation = pending_secondary.map_or(0, |(generation, _)| generation);
    let secondary_active = !interactive || pending_secondary.is_some_and(|(_, open)| open);
    let mut secondary_snapshots = local_secondary
        .as_ref()
        .filter(|_| secondary_active)
        .map(|f| client.observe(f.clone(), local_size));
    let active_secondary_relay = secondary_filter.as_ref().map(|_| relays[0].clone());
    let mut secondary_admission = secondary_filter
        .as_ref()
        .filter(|_| secondary_active)
        .map(|f| {
            follow_owned(
                client.clone(),
                active_secondary_relay.as_ref().unwrap().clone(),
                f.clone(),
            )
        });
    let mut secondary_live: Option<Live> = None;
    let mut close_pending = config.secondary.is_some();
    let mut retries = std::collections::HashMap::<String, usize>::new();
    let mut follows = FuturesUnordered::new();
    let mut profiles = FuturesUnordered::new();
    for (relay, url) in relays.iter().zip(&config.relays) {
        let follow_client = client.clone();
        let filter = filter.clone();
        if config.home_deadline.is_none() {
            follows.push(admit_owned(
                url.clone(),
                follow_client,
                relay.clone(),
                filter,
                Duration::ZERO,
            ));
        }
        if config.home_authors.is_none() {
            let client = client.clone();
            let profile = config.filter(0, 1);
            let url = url.clone();
            let relay = relay.clone();
            let timeout = config.timeout;
            profiles.push(async move { (url, client.refresh(&relay, profile, timeout).await) });
        }
    }
    let (history_tx, mut history_rx) = tokio::sync::mpsc::channel(1);
    let (history_start_tx, history_start_rx) = tokio::sync::oneshot::channel();
    let mut history_start_tx = Some(history_start_tx);
    let history_client = client.clone();
    let history_relays = relays.clone();
    let history_urls = config.relays.clone();
    let history_timeout = config.timeout;
    let history_options = config.history.take();
    let history_task = tokio::spawn(async move {
        if let Some(retry) = retry {
            retry
                .run(
                    history_client,
                    history_relays,
                    history_timeout,
                    history_tx,
                    history_start_rx,
                )
                .await;
        } else if let Some(options) = history_options {
            history::run(
                history_client,
                history_relays,
                history_urls,
                &mut gaps,
                options,
                history_timeout,
                (history_tx, history_start_rx, manual_receiver),
            )
            .await;
        }
        gaps
    });
    let (author_tx, mut author_rx) = tokio::sync::mpsc::channel(1);
    let mut author = author::Session::default();
    let mut ended_primary = HashSet::new();
    let mut current_home = out.home_current();
    let mut refresh_error = None;
    let mut refresh_work: Option<refresh::Work> = None;
    let mut refresh_request: Option<refresh::Request> = None;
    let mut refresh_cancel = None;
    let mut retiring: Option<futures::future::BoxFuture<'static, Result<()>>> = None;
    let mut replacement_live: FuturesUnordered<refresh::Watch> = FuturesUnordered::new();
    let mut active_relays = relays.clone();
    let mut live = FuturesUnordered::new();
    let outcome: Result<()> = async {
        if let Some(deadline) = config.home_deadline.filter(|_| config.home_authors.as_ref().is_some_and(|a| !a.is_empty())) {
            let admitted = tokio::select! { biased;
                result = &mut stop => { result?; return Ok(()); }
                result = admit_home(&config.relays, &relays, client.clone(), filter.clone(), deadline, &mut transport.as_mut().unwrap().start) => result?,
            };
            transport.as_mut().unwrap().released = true;
            for (url, lease) in admitted {
                emit_report(out, "live", url, &lease.report())?;
                live.push(watch_live(url, lease));
            }
        }
        if config.home_authors.is_some() { relays.clear(); }
        // Local watch grants no network demand. Keep unreadable current metadata visible.
        let mut profile_watch = if interactive && config.home_authors.is_none() {
            Some(tokio::select! {
                biased;
                result = &mut stop => { result?; return Ok(()); }
                view = client.watch_profile(&config.author) => view?,
            })
        } else {
            None
        };
        loop {
            tokio::select! {
                biased;
                result = &mut stop => { result?; break; }
                command = async { ui_commands.as_mut().unwrap().recv().await }, if ui_commands.is_some() => {
                    match command {
                        Some(crate::ui_command::Command::Refresh { request }) => {
                            if interactive && config.home_authors.is_some() && refresh_work.is_none() && retiring.is_none() && !author.active() && !thread.active() {
                                if let Some(current) = &current_home {
                                    let (cancel, cancelled) = tokio::sync::oneshot::channel();
                                    refresh_work = Some(refresh::prepare(&config, current, &request, client.clone(), cancelled));
                                    refresh_cancel = Some(cancel);
                                    refresh_request = Some(request);
                                }
                            } else {
                                request.withdraw();
                                out.refresh_update(refresh::Update::Failed(request.generation, "Refresh failed: previous work is still retiring".into()))?;
                            }
                        }
                        Some(crate::ui_command::Command::History) => history_controls.key(),
                        Some(crate::ui_command::Command::Author { generation, note, deadline }) => {
                            if interactive && config.home_authors.is_some() && refresh_work.is_none() && retiring.is_none() {
                                author.command(generation, note, deadline);
                            }
                        }
                        Some(crate::ui_command::Command::Secondary { generation, open }) => {
                            secondary_generation = generation;
                            secondary_admission.take();secondary_live.take();secondary_snapshots.take();
                            if open {
                                secondary_snapshots = local_secondary.as_ref().map(|f| client.observe(f.clone(), local_size));
                                secondary_admission = secondary_filter.as_ref().map(|f| follow_owned(client.clone(), active_secondary_relay.as_ref().unwrap().clone(), f.clone()));
                            } else if secondary_filter.is_some() {
                                emit(out, json!({"type":"secondary-closed","scope":"secondary","local_cancelled":true}))?;
                            }
                        }
                        None => { ui_commands.take(); }
                    }
                }
                command = async { thread_commands.as_mut().unwrap().recv().await }, if thread_commands.is_some() => {
                    if let Some(command) = command {
                        match command {
                            thread::Command::AuthorOpen { generation, author_generation, root, nested } => {
                                if config.home_authors.is_some() && !ended_primary.contains(&config.relays[0]) && refresh_work.is_none() && retiring.is_none() && author.accepts(author_generation, &root) {
                                    thread.command(thread::Command::Open { generation, root, nested }, client.clone(), vec![active_relays[0].clone()], config.timeout, thread_tx.clone());
                                } else {
                                    let detail = if ended_primary.contains(&config.relays[0]) { "Author thread unavailable: original first source ended" } else { "Author request is not active" };
                                    out.thread_update(thread::Update::Status(generation, detail.into()))?;
                                }
                            }
                            ordinary => {
                                if matches!(ordinary, thread::Command::Close) || (refresh_work.is_none() && retiring.is_none()) {
                                    thread.command(ordinary, client.clone(), active_relays.clone(), config.timeout, thread_tx.clone());
                                }
                            }
                        }
                    } else { thread_commands.take(); }
                }
                result = async { refresh_work.as_mut().unwrap().await }, if refresh_work.is_some() => {
                    refresh_work.take();
                    refresh_cancel.take();
                    let request = refresh_request.take().unwrap();
                    match result {
                        Ok(mut prepared) => {
                            let commit = if out.refresh_accepts(request.generation) { prepared.commit() } else { Err("Refresh withdrawn before commit".into()) };
                            match commit {
                                Err(error) => {
                                    request.withdraw();
                                    let cleanup = prepared.abort().await;
                                    out.refresh_update(refresh::Update::Failed(request.generation, format!("Refresh expired: {error}")))?;
                                    cleanup?;
                                }
                                Ok(()) => {
                                    let replaced = prepared.transport.is_some();
                                    current_home = Some(refresh::Current::from_selection(&prepared.selected));
                                    if replaced {
                                        // No old callback is polled beyond this commit. Drop
                                        // leases before retiring their transport; retain one store.
                                        live.clear();
                                        replacement_live.clear();
                                        snapshots = client.observe(Filter { authors: Some(prepared.selected.authors.clone()), kinds: Some(vec![1]), limit: None, ..Default::default() }, local_size);
                                        last_ids.clear();
                                        ended_primary.clear();
                                        let old = transport.replace(prepared.transport.take().unwrap()).unwrap();
                                        active_relays = transport.as_ref().unwrap().relays.clone();
                                        retiring = Some(Box::pin(old.finish()));
                                    }
                                    out.refresh_update(refresh::Update::Committed(request.generation, prepared.selected, replaced, retiring.is_some(), prepared.page.take()))?;
                                    let leases = std::mem::take(&mut prepared.leases);
                                    let source_leases = if leases.is_empty() { Vec::new() } else { refresh::bind_sources(&config.relays, leases)? };
                                    for (url, lease) in source_leases {
                                        emit_report(out, "live", &url, &lease.report())?;
                                        replacement_live.push(refresh::watch(url, lease));
                                    }
                                }
                            }
                        }
                        Err(error) => {
                            request.withdraw();
                            if !error.is::<refresh::Refused>() { refresh_error.get_or_insert_with(|| error.to_string()); }
                            out.refresh_update(refresh::Update::Failed(request.generation, format!("Refresh failed: {error}")))?;
                        }
                    }
                }
                result = async { retiring.as_mut().unwrap().await }, if retiring.is_some() => {
                    retiring.take();
                    result?;
                    out.refresh_update(refresh::Update::Ready)?;
                }
                update = author.drive(config.mode, &config.relays[0], client.clone(), author_tx.clone()), if author.active() => {
                    if let Some(update) = update { out.author_update(update)?; }
                }
                update = thread_rx.recv() => {
                    if let Some(update) = update { out.thread_update(update)?; }
                }
                () = thread.drive(), if thread.active() => {}
                result = &mut close_secondary, if close_pending => {
                    close_pending = false;
                    if result.is_ok() {
                        secondary_admission.take();
                        secondary_live.take();
                        secondary_snapshots.take();
                        emit(out, json!({"type":"secondary-closed","scope":"secondary","local_cancelled":true}))?;
                    }
                }
                result = async {
                    // Cancellation has priority; data sources retain fair polling.
                    tokio::select! {
                        Some((url, lease, changed)) = replacement_live.next(), if !replacement_live.is_empty() => {
                            let report = lease.report();
                            emit_report(out, "live", &url, &report)?;
                            if changed.is_ok() { replacement_live.push(refresh::watch(url, lease)); }
                            else {
                                ended_primary.insert(url.clone());
                                let detail = live_end(&report).0;
                                let interrupted = live_end(&report).1;
                                drop(lease);
                                emit(out, json!({"type":"live-ended","relay":url,"detail":detail}))?;
                                if interrupted {
                                    emit(out, json!({"type":"live-interrupted","relay":url,"scope":"primary-live","coverage":"unresolved"}))?;
                                    let used = retries.entry(url.clone()).or_default();
                                    if *used < config.reconnect_attempts {
                                        *used += 1;
                                        let delay = Duration::from_millis(100 * (1 << (*used - 1)));
                                        emit(out, json!({"type":"live-retry","relay":url,"scope":"primary-live","attempt":*used,"limit":config.reconnect_attempts,"backoff_ms":delay.as_millis(),"filter":filter,"coverage":"unresolved"}))?;
                                        let index = config.relays.iter().position(|r| r == &url).expect("configured source");
                                        follows.push(admit_owned(url, client.clone(), active_relays[index].clone(), filter.clone(), delay));
                                    } else {
                                        emit(out, json!({"type":"live-exhausted","relay":url,"detail":detail,"scope":"primary-live","attempts":*used,"limit":config.reconnect_attempts,"coverage":"unresolved"}))?;
                                    }
                                }
                            }
                        }
                        update = author_rx.recv() => {
                            if let Some(update) = update { out.author_update(update)?; }
                        }
                        result = async { secondary_admission.as_mut().unwrap().await }, if secondary_admission.is_some() => {
                            secondary_admission.take();
                            match result {
                                Ok(lease) => {
                                    emit_report(out, "secondary-live", &config.relays[0], &lease.report())?;
                                    secondary_live = Some(lease);
                                }
                                Err(e) => emit(out, json!({"type":"secondary-error","detail":e.to_string()}))?,
                            }
                        }
                        changed = async { secondary_live.as_mut().unwrap().changed().await }, if secondary_live.is_some() => {
                            let report = secondary_live.as_ref().unwrap().report();
                            emit_report(out, "secondary-live", &config.relays[0], &report)?;
                            if changed.is_err() {
                                secondary_live.take();
                                emit(out, json!({"type":"secondary-live-ended","relay":config.relays[0],"detail":live_end(&report).0}))?;
                            }
                        }
                        page = async { secondary_snapshots.as_mut().unwrap().next().await }, if secondary_snapshots.is_some() => {
                            let page = page.ok_or("secondary observation ended unexpectedly")??;
                            if interactive { out.secondary_timeline(secondary_generation, &page)?; }
                            let current = ids(&page);
                            if current != secondary_ids {
                                emit(out, json!({"type":"secondary-snapshot","phase":"live","ids":current,"revision":page.revision}))?;
                                secondary_ids = current;
                            }
                        }
                        view = async { profile_watch.as_mut().unwrap().next().await }, if profile_watch.is_some() => {
                            out.profile(&view.ok_or("profile observation ended unexpectedly")?)?;
                        }
                        Some(record) = history_rx.recv() => {
                            match record["type"].as_str() {
                                Some("history-ready") => history_controls.ready(),
                                Some("history-end") => history_controls.end(),
                                _ => {}
                            }
                            emit(out, record)?;
                        }
                        Some((url, result)) = follows.next(), if !follows.is_empty() => {
                            match result {
                                Ok(lease) => {
                                    emit_report(out, "live", &url, &lease.report())?;
                                    replacement_live.push(refresh::watch(url, lease));
                                }
                                Err(e) => emit(out, json!({"type":"error","operation":"follow","relay":url,"detail":e.to_string()}))?,
                            }
                            // Live admission finishes before history starts. No remote EOSE needed.
                            if follows.is_empty() && let Some(start) = history_start_tx.take() {
                                let _ = start.send(());
                            }
                        }
                        Some((url, result)) = profiles.next(), if !profiles.is_empty() => {
                            match result {
                                Ok(r) => emit_report(out, "profile", &url, &r)?,
                                Err(e) => emit(out, json!({"type":"profile","relay":url,"end":"failed","accepted":0,"dropped":0,"detail":e.to_string()}))?,
                            }
                        }
                        Some((url, lease, changed)) = live.next(), if !live.is_empty() => {
                            let report = lease.report();
                            emit_report(out, "live", url, &report)?;
                            if changed.is_ok() { live.push(watch_live(url, lease)); }
                            else {
                                ended_primary.insert(url.to_owned());
                                let (detail, interrupted) = live_end(&report);
                                drop(lease);
                                emit(out, json!({"type":"live-ended","relay":url,"detail":detail}))?;
                                if interrupted {
                                    let used = retries.entry(url.to_owned()).or_default();
                                    emit(out, json!({"type":"live-interrupted","relay":url,"scope":"primary-live","coverage":"unresolved"}))?;
                                    if *used < config.reconnect_attempts {
                                        *used += 1;
                                        let delay = Duration::from_millis(100 * (1 << (*used - 1)));
                                        emit(out, json!({"type":"live-retry","relay":url,"scope":"primary-live","attempt":*used,"limit":config.reconnect_attempts,"backoff_ms":delay.as_millis(),"filter":filter,"coverage":"unresolved"}))?;
                                        let index = config.relays.iter().position(|r| r == url).expect("configured source");
                                        follows.push(admit_owned(url.to_owned(), client.clone(), active_relays[index].clone(), filter.clone(), delay));
                                    } else {
                                        emit(out, json!({"type":"live-exhausted","relay":url,"detail":detail,"scope":"primary-live","attempts":*used,"limit":config.reconnect_attempts,"coverage":"unresolved"}))?;
                                    }
                                }
                            }
                        }
                        page = snapshots.next() => {
                            let page = page.ok_or("SDK observation ended unexpectedly")??;
                            out.timeline(&page)?;
                            let current = ids(&page);
                            if current != last_ids {
                                emit(out, json!({"type":"snapshot","phase":"live","ids":current,"revision":page.revision}))?;
                                last_ids = current;
                            }
                        }
                    }
                    Ok::<(), Box<dyn Error + Send + Sync>>(())
                } => { result?; }
            }
        }
        Ok(())
    }.await;
    // Signal both owners even when output or observation fails. Refresh futures stay
    // polled through SDK shutdown so partial counts can be reported accurately.
    if let Some(request) = &refresh_request {
        request.withdraw();
    }
    if let Some(cancel) = refresh_cancel.take() {
        let _ = cancel.send(());
    }
    let mut refresh_cleanup = Ok(());
    if let Some(work) = refresh_work.take() {
        match work.await {
            Ok(prepared) => refresh_cleanup = prepared.abort().await,
            Err(error) if error.is::<refresh::Refused>() => {}
            Err(error) => refresh_cleanup = Err(error),
        }
    }
    if let Some(retiring) = retiring.take()
        && let Err(error) = retiring.await
    {
        refresh_cleanup = Err(error);
    }
    replacement_live.clear();
    drop(thread);
    let author_end = author.finish().await;
    let mut author_output: Result<()> = Ok(());
    while let Ok(update) = author_rx.try_recv() {
        if author_output.is_ok() {
            author_output = out.author_update(update);
        }
    }
    drop(secondary_admission);
    drop(secondary_live);
    drop(secondary_snapshots);
    drop(follows);
    drop(history_start_tx);
    history_controls.end();
    drop(live);
    drop(snapshots);
    client.shutdown();
    let stopped = owner.await;
    // Drain bounded history output after SDK shutdown settles admitted pages.
    let mut history_cleanup = Ok(());
    while let Some(record) = history_rx.recv().await {
        if outcome.is_ok()
            && let Err(e) = emit(out, record)
        {
            history_cleanup = Err(e);
        }
    }
    let history_stopped = history_task.await;
    let mut cleanup: Result<()> = Ok(());
    while let Some((url, result)) = profiles.next().await {
        if outcome.is_ok() {
            match result {
                Ok(r) => {
                    if let Err(e) = emit_report(out, "profile", &url, &r) {
                        cleanup = Err(e);
                    }
                }
                Err(e) => {
                    if let Err(e) = emit(
                        out,
                        json!({"type":"profile","relay":url,"end":"interrupted","accepted":0,"dropped":0,"detail":e.to_string()}),
                    ) {
                        cleanup = Err(e);
                    }
                }
            }
        }
    }
    let drained = transport.take().unwrap().finish().await;
    outcome?;
    refresh_cleanup?;
    if let Some(error) = refresh_error {
        return Err(error.into());
    }
    author_output?;
    author_end?;
    let gaps = history_stopped?;
    history_cleanup?;
    let store = stopped?;
    drained?;
    cleanup?;
    Ok(Recovered { store, gaps })
}

fn follow_owned(
    client: WebSocketClient,
    relay: applecider::relay::PooledRelay<Socket>,
    filter: Filter,
) -> futures::future::BoxFuture<'static, Result<Live>> {
    Box::pin(async move { client.follow(&relay, filter).await.map_err(Into::into) })
}
async fn admit_owned(
    url: String,
    client: WebSocketClient,
    relay: applecider::relay::PooledRelay<Socket>,
    filter: Filter,
    delay: Duration,
) -> (String, Result<Live>) {
    let (_, result) = admit(&url, client, &relay, filter, delay, None).await;
    (url, result)
}
async fn watch_live<E: Clone>(
    url: &str,
    mut lease: applecider::sdk::Live<E>,
) -> (
    &str,
    applecider::sdk::Live<E>,
    std::result::Result<(), applecider::sdk::ReadError>,
) {
    let changed = lease.changed().await;
    (url, lease, changed)
}

// Report the final cause and decide retryability from the same typed outcome.
fn live_end(r: &RelayFetch<applecider::client::FetchError<Socket>>) -> (String, bool) {
    use applecider::transport::{ConnectionError, ConnectionEvent, ManagedSocketEvent};
    let cause = match &r.end {
        Some(FetchEnd::Failed(PooledRelayError::Relay(RelayOperationError::Transport(
            ManagedSocketEvent::Connection(ConnectionEvent::Disconnected { cause, .. }),
        )))) => cause,
        Some(FetchEnd::Closed { message }) => return (format!("CLOSED {message}"), false),
        Some(FetchEnd::Failed(error)) => return (error.to_string(), false),
        _ => return ("report stream ended".into(), false),
    };
    let interrupted = match cause.as_ref() {
        ConnectionError::Read(_)
        | ConnectionError::Write(_)
        | ConnectionError::RemoteClosed(_)
        | ConnectionError::ConnectTimeout => true,
        ConnectionError::RemoteClose { code, .. } => {
            matches!(code, 1000 | 1001 | 1006 | 1011 | 1012 | 1013)
        }
        // Handshake rejection can be policy. Never infer retryability from diagnostic text.
        _ => false,
    };
    (cause.to_string(), interrupted)
}

async fn drive_network_after_start<E>(
    network: impl Future<Output = std::result::Result<(), E>>,
    ready: tokio::sync::oneshot::Receiver<()>,
) -> std::result::Result<(), E> {
    if ready.await.is_err() {
        // Dropping the inert SDK pool driver retires its unpolled operations.
        return Ok(());
    }
    network.await
}

async fn admit_home<'a>(
    urls: &'a [String],
    relays: &[applecider::relay::PooledRelay<Socket>],
    client: WebSocketClient,
    filter: Filter,
    deadline: tokio::time::Instant,
    network_start: &mut Option<tokio::sync::oneshot::Sender<()>>,
) -> Result<Vec<(&'a str, Live)>> {
    let mut pending = FuturesUnordered::new();
    for (url, relay) in urls.iter().zip(relays) {
        pending.push(admit(
            url,
            client.clone(),
            relay,
            filter.clone(),
            Duration::ZERO,
            Some(deadline),
        ));
    }
    let mut admitted = Vec::with_capacity(urls.len());
    while let Some((url, result)) = pending.next().await {
        admitted.push((url, result?));
    }
    if tokio::time::Instant::now() >= deadline {
        return Err("home startup deadline elapsed before starting note transport".into());
    }
    network_start
        .take()
        .ok_or("home note transport already started")?
        .send(())
        .map_err(|_| "home note transport refused start")?;
    Ok(admitted)
}

async fn admit<'a>(
    url: &'a str,
    client: WebSocketClient,
    relay: &applecider::relay::PooledRelay<Socket>,
    filter: Filter,
    delay: Duration,
    deadline: Option<tokio::time::Instant>,
) -> (&'a str, Result<Live>) {
    if !delay.is_zero() {
        tokio::time::sleep(delay).await;
    }
    let result = if let Some(deadline) = deadline {
        if tokio::time::Instant::now() >= deadline {
            Err("home startup deadline elapsed before note admission".into())
        } else {
            match tokio::time::timeout_at(deadline, client.follow(relay, filter)).await {
                Ok(result) if tokio::time::Instant::now() < deadline => result.map_err(Into::into),
                _ => Err("home startup deadline elapsed during note admission".into()),
            }
        }
    } else {
        client.follow(relay, filter).await.map_err(Into::into)
    };
    (url, result)
}

#[cfg(test)]
mod interactive_tests {
    use super::*;
    #[test]
    fn public_read_has_bounded_frames_messages_and_no_pool_retries() {
        let pool = ReadMode::Public.pool_config();
        let ws = &pool.connection_config().websocket;
        assert_eq!(ws.max_frame_size, 65_536);
        assert_eq!(ws.max_message_size, 65_536);
        assert_eq!(ws.close_timeout, Duration::from_millis(250));
        assert_eq!(pool.retry_attempts(), 0);
    }

    fn arguments(relay: String) -> Vec<String> {
        let event: Event =
            serde_json::from_str(include_str!("../tests/fixtures/nip13.jsonl").trim()).unwrap();
        vec![
            "--cache".into(),
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures/nip13.jsonl")
                .to_string_lossy()
                .into_owned(),
            "--author".into(),
            event.pubkey,
            "--relay".into(),
            relay,
            "--timeout-ms".into(),
            "1000".into(),
        ]
    }
    fn grant(args: &mut Vec<String>) {
        args.extend(
            [
                "--history-since",
                "0",
                "--history-until",
                "1700005000",
                "--history-page-size",
                "1",
                "--history-requests",
                "2",
                "--history-deadline-ms",
                "1000",
            ]
            .map(str::to_owned),
        );
    }
    #[test]
    fn manual_history_requires_tui_complete_grants_and_unique_flag() {
        let base = arguments("ws://127.0.0.1:9".into());
        let mut args = base.clone();
        args.push("--history-manual".into());
        assert!(Config::parse(args).is_err());
        let mut args = base.clone();
        args.extend(["--tui".into(), "--history-manual".into()]);
        assert!(Config::parse(args).is_err());
        let mut args = base.clone();
        grant(&mut args);
        args.push("--history-manual".into());
        assert!(Config::parse(args).is_err());
        let mut args = base;
        grant(&mut args);
        args.extend(["--tui".into(), "--history-manual".into()]);
        assert!(Config::parse(args.clone()).unwrap().manual_history);
        args.push("--history-manual".into());
        assert!(Config::parse(args).is_err());
    }
    #[tokio::test]
    async fn manual_history_rejects_sync_writer_before_contact() {
        let peer = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        peer.set_nonblocking(true).unwrap();
        let mut args = arguments(format!("ws://{}", peer.local_addr().unwrap()));
        grant(&mut args);
        args.extend(["--tui".into(), "--history-manual".into()]);
        let config = Config::parse(args).unwrap();
        let store = load_cache(&config).unwrap();
        let mut output = Vec::new();
        let result = tokio::time::timeout(
            Duration::from_secs(1),
            run(
                config,
                store,
                &mut output,
                std::future::pending::<Result<()>>(),
            ),
        )
        .await
        .unwrap();
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("manual history requires interactive terminal")
        );
        assert!(output.is_empty());
        assert_eq!(
            peer.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
}

#[cfg(test)]
mod home_live_tests;
