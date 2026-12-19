//! Read-only terminal projection of the same verified SDK timeline and runtime.
use crate::{Config, Result, output::Output};
use applecider::store::{EventStore, Timeline};
use rustix::{
    fs::OFlags,
    termios::{self, OptionalActions, Termios},
};
use serde_json::Value;
use std::{
    cell::RefCell,
    fs::{File, OpenOptions},
    io::{self, IsTerminal, Read, Write},
    os::unix::fs::OpenOptionsExt,
    rc::Rc,
    time::Duration,
};
use tokio::{
    io::unix::AsyncFd,
    sync::{Notify, oneshot},
    time::{Instant, MissedTickBehavior},
};
use unicode_width::UnicodeWidthChar;

const RESTORE: &[u8] = b"\x1b[0m\x1b[?25h\x1b[?7h\x1b[?1049l";

/// Escape terminal controls and directional formatting without interpreting input.
/// Limits inspected characters as well as output allocation. Used for diagnostics too.
pub fn terminal_text(text: &str, limit: usize) -> String {
    let mut safe = String::new();
    for ch in text.chars().take(limit) {
        if ch.is_control()
            || matches!(ch, '\u{061c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
        {
            use std::fmt::Write;
            let _ = write!(safe, "\\u{{{:x}}}", ch as u32);
        } else {
            safe.push(ch);
        }
    }
    if text.chars().nth(limit).is_some() {
        safe.push('…');
    }
    safe
}

#[derive(Default)]
struct View {
    page: Option<Timeline>,
    selected: Option<String>,
    status: String,
    updates: usize,
    generation: u64,
    cached: bool,
}
impl View {
    fn index(&self) -> usize {
        self.page
            .as_ref()
            .and_then(|p| {
                p.events
                    .iter()
                    .position(|e| Some(&e.as_event().id) == self.selected.as_ref())
            })
            .unwrap_or(0)
    }
    fn move_by(&mut self, delta: isize) {
        if let Some(page) = &self.page {
            let i = self
                .index()
                .saturating_add_signed(delta)
                .min(page.events.len().saturating_sub(1));
            self.selected = page.events.get(i).map(|e| e.as_event().id.clone());
            self.generation += 1;
        }
    }
    fn timeline(&mut self, page: &Timeline) {
        if let Some(old) = &self.page {
            self.updates = self.updates.saturating_add(
                page.events
                    .iter()
                    .filter(|e| {
                        !old.events
                            .iter()
                            .any(|o| o.as_event().id == e.as_event().id)
                    })
                    .count(),
            );
        }
        self.page = Some(page.clone());
        if !page
            .events
            .iter()
            .any(|e| Some(&e.as_event().id) == self.selected.as_ref())
        {
            self.selected = page.events.first().map(|e| e.as_event().id.clone());
        }
        self.generation += 1;
    }
}
#[derive(Clone, Default)]
struct Projection {
    view: Rc<RefCell<View>>,
    changed: Rc<Notify>,
    cache_ready: Rc<Notify>,
}
impl Output for Projection {
    fn timeline(&mut self, page: &Timeline) -> Result<()> {
        self.view.borrow_mut().timeline(page);
        self.changed.notify_one();
        Ok(())
    }
    fn emit(&mut self, value: Value) -> Result<()> {
        // These are typed runtime records, never serialized/parsing headless output.
        let kind = value["type"].as_str().unwrap_or("update");
        if kind != "snapshot" && kind != "stopped" {
            let mut view = self.view.borrow_mut();
            view.status = terminal_text(
                &format!(
                    "{} {} {} {}",
                    kind,
                    value["end"].as_str().unwrap_or(""),
                    value["relay"].as_str().unwrap_or(""),
                    value["detail"].as_str().unwrap_or("")
                ),
                256,
            );
            view.generation += 1;
            self.changed.notify_one();
        }
        Ok(())
    }
}

struct Terminal {
    input: AsyncFd<File>,
    output: AsyncFd<File>,
    original: Termios,
}
impl Terminal {
    fn open() -> Result<Self> {
        if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
            return Err("--tui requires terminal stdin and stdout".into());
        }
        let input = OpenOptions::new()
            .read(true)
            .custom_flags(OFlags::NONBLOCK.bits() as i32)
            .open("/proc/self/fd/0")?;
        let output = OpenOptions::new()
            .write(true)
            .custom_flags(OFlags::NONBLOCK.bits() as i32)
            .open("/proc/self/fd/1")?;
        let original = termios::tcgetattr(&input)?;
        // SAFETY: each AsyncFd owns its File and never changes the descriptor.
        let input = unsafe { AsyncFd::register(input) }.map_err(|e| e.into_parts().1)?;
        // SAFETY: same descriptor ownership as input above.
        let output = unsafe { AsyncFd::register(output) }.map_err(|e| e.into_parts().1)?;
        let terminal = Self {
            input,
            output,
            original,
        };
        let mut raw = terminal.original.clone();
        raw.make_raw();
        termios::tcsetattr(terminal.input.get_ref(), OptionalActions::Now, &raw)?;
        Ok(terminal)
    }
    async fn write(&self, bytes: &[u8]) -> Result<()> {
        write_terminal(&self.output, bytes).await
    }
    async fn read(&self, bytes: &mut [u8]) -> Result<usize> {
        loop {
            let mut ready = self.input.readable().await?;
            if let Ok(result) = ready.try_io(|fd| fd.get_ref().read(bytes)) {
                return Ok(result?);
            }
        }
    }
    fn size(&self) -> Result<(usize, usize)> {
        let size = termios::tcgetwinsize(self.output.get_ref())?;
        Ok((
            usize::from(size.ws_col).clamp(1, 240),
            usize::from(size.ws_row).clamp(1, 80),
        ))
    }
}
impl Drop for Terminal {
    fn drop(&mut self) {
        // Best effort fallback for cancellation/panic. Normal exit checks both results.
        let _ = self.output.get_ref().write(RESTORE);
        let _ = termios::tcsetattr(self.input.get_ref(), OptionalActions::Now, &self.original);
    }
}

async fn write_terminal(output: &AsyncFd<File>, bytes: &[u8]) -> Result<()> {
    let mut offset = 0;
    while offset < bytes.len() {
        let mut ready = output.writable().await?;
        match ready.try_io(|fd| {
            fd.get_ref()
                .write(&bytes[offset..bytes.len().min(offset + 4096)])
        }) {
            Ok(Ok(0)) => return Err("terminal output closed".into()),
            Ok(Ok(n)) => offset += n,
            Ok(Err(e)) => return Err(e.into()),
            Err(_) => {}
        }
    }
    Ok(())
}

fn clipped(text: &str, columns: usize) -> String {
    let mut used = 0;
    text.chars()
        .take_while(|ch| {
            used += ch.width().unwrap_or(0);
            used <= columns
        })
        .collect()
}
fn frame(view: &View, columns: usize, rows: usize) -> Vec<u8> {
    let mut lines: Vec<(bool, String)> = vec![(false, "Applecider  /  verified feed".into())];
    let count = view.page.as_ref().map_or(0, |p| p.events.len());
    lines.push((
        false,
        format!(
            "{} notes  ·  {} new  ·  {}/{}",
            count,
            view.updates,
            if count == 0 { 0 } else { view.index() + 1 },
            count
        ),
    ));
    let body_rows = rows.saturating_sub(4);
    if let Some(page) = &view.page {
        // Three rows per note, keeping the selected note anchored across updates.
        let slots = (body_rows / 3).max(1);
        let start = view.index().saturating_sub(slots - 1);
        for (index, event) in page.events.iter().enumerate().skip(start).take(slots) {
            let event = event.as_event();
            let selected = index == view.index();
            lines.push((
                selected,
                format!(
                    "{} {}  ·  {}",
                    if selected { ">" } else { " " },
                    &event.pubkey[..12],
                    event.created_at
                ),
            ));
            let content = terminal_text(&event.content, 4096);
            let mut chars = content.chars().peekable();
            for _ in 0..2 {
                let mut line = String::from("  ");
                let mut width = 2;
                while let Some(ch) = chars.peek() {
                    let next = ch.width().unwrap_or(0);
                    if width + next > columns.saturating_sub(1) {
                        break;
                    }
                    line.push(chars.next().expect("peeked character"));
                    width += next;
                }
                if chars.peek().is_some() && width >= columns.saturating_sub(2) {
                    line.push('…');
                }
                lines.push((false, line));
            }
        }
        if page.events.is_empty() {
            lines.push((false, "No cached notes. Waiting for live feed…".into()));
        }
    }
    lines.truncate(rows.saturating_sub(2));
    while lines.len() < rows.saturating_sub(2) {
        lines.push((false, String::new()));
    }
    lines.push((
        false,
        if columns < 35 || rows < 7 {
            "Small terminal · q quit".into()
        } else {
            view.status.clone()
        },
    ));
    lines.push((false, "j/k ↑/↓ move  ·  g newest  ·  q quit".into()));
    let mut out = String::from("\x1b[H\x1b[2J");
    use std::fmt::Write;
    for (row, (selected, text)) in lines.into_iter().take(rows).enumerate() {
        let _ = write!(
            out,
            "\x1b[{};1H{}{}\x1b[0m",
            row + 1,
            if selected {
                "\x1b[7m"
            } else if row == 0 {
                "\x1b[1m"
            } else {
                ""
            },
            clipped(&text, columns.saturating_sub(1))
        );
    }
    out.into_bytes()
}

#[derive(Default)]
struct Keys(u8);
impl Keys {
    fn consume(&mut self, bytes: &[u8], view: &mut View) -> bool {
        for &byte in bytes {
            // Stop keys work even after incomplete/unknown escape sequences.
            if matches!(byte, b'q' | 3 | 4) {
                return true;
            }
            match (self.0, byte) {
                (0, 27) => self.0 = 1,
                (1, b'[' | b'O') => self.0 = 2,
                (2, b'A') => {
                    view.move_by(-1);
                    self.0 = 0;
                }
                (2, b'B') => {
                    view.move_by(1);
                    self.0 = 0;
                }
                (0, b'j') => view.move_by(1),
                (0, b'k') => view.move_by(-1),
                (0, b'g') => {
                    view.move_by(isize::MIN);
                    view.updates = 0;
                }
                _ => self.0 = 0,
            }
        }
        false
    }
}

async fn interact(terminal: &Terminal, projection: &Projection) -> Result<()> {
    let mut interrupt = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())?;
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    let mut hangup = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::hangup())?;
    let mut keys = Keys::default();
    let mut bytes = [0; 256];
    let mut tick = tokio::time::interval(Duration::from_millis(50));
    tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut rendered = None;
    let mut pending: Option<Vec<u8>> = Some(b"\x1b[?1049h\x1b[?25l\x1b[?7l".to_vec());
    loop {
        {
            let write = async {
                if let Some(frame) = &pending {
                    terminal.write(frame).await
                } else {
                    std::future::pending().await
                }
            };
            tokio::pin!(write);
            // Never cancel a partially written frame for updates. Coalesce in View.
            loop {
                tokio::select! {
                    biased;
                    n = terminal.read(&mut bytes) => {
                        let n = n?;
                        if n == 0 || keys.consume(&bytes[..n], &mut projection.view.borrow_mut()) { return Ok(()); }
                        tokio::task::yield_now().await;
                    }
                    _ = interrupt.recv() => return Ok(()),
                    _ = terminate.recv() => return Ok(()),
                    _ = hangup.recv() => return Ok(()),
                    result = &mut write => { result?; break; }
                    _ = tick.tick(), if pending.is_none() => break,
                    _ = projection.changed.notified(), if pending.is_none() => break,
                }
            }
        }
        {
            if pending.take().is_some() && !projection.view.borrow().cached && rendered.is_some() {
                projection.view.borrow_mut().cached = true;
                projection.cache_ready.notify_one();
            }
            let size = terminal.size()?;
            let generation = projection.view.borrow().generation;
            if rendered != Some((size, generation)) {
                pending = Some(frame(&projection.view.borrow(), size.0, size.1));
                rendered = Some((size, generation));
            }
        }
    }
}

/// Open a raw alternate-screen feed. Cache must already have passed `load_cache`.
/// Reuses the headless runtime's verified ingestion, driver ownership and shutdown.
/// Frames coalesce; terminal writes never block the runtime. Exit drains for 200 ms.
pub async fn run_tui(config: Config, store: EventStore) -> Result<()> {
    let terminal = Terminal::open()?;
    let projection = Projection::default();
    projection.view.borrow_mut().status = "Cache verified · connecting after first frame".into();
    let (stop_tx, stop_rx) = oneshot::channel();
    let (_, close_rx) = oneshot::channel();
    let mut output = projection.clone();
    let runtime = crate::run_inner(
        config,
        store,
        &mut output,
        async { stop_rx.await? },
        close_rx,
        async {
            projection.cache_ready.notified().await;
            Ok(())
        },
    );
    let ui = async {
        let result = interact(&terminal, &projection).await;
        let _ = stop_tx.send(result);
    };
    tokio::pin!(runtime);
    let runtime = tokio::select! {
        result = &mut runtime => result,
        () = ui => runtime.await,
    };
    let restored = tokio::time::timeout_at(
        Instant::now() + Duration::from_millis(200),
        terminal.write(RESTORE),
    )
    .await;
    let attrs = termios::tcsetattr(
        terminal.input.get_ref(),
        OptionalActions::Now,
        &terminal.original,
    );
    runtime?;
    restored.map_err(|_| "terminal restoration output timed out after 200 ms")??;
    attrs?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use applecider::{
        Filter,
        event::{Event, VerifiedEvent},
        streams::Capacity,
    };
    use futures::{SinkExt, StreamExt};
    use serde_json::json;
    const NOTE: &str = include_str!("../tests/fixtures/nip13.jsonl");
    fn page(notes: &[VerifiedEvent]) -> Timeline {
        let mut store = EventStore::new();
        for event in notes {
            store.insert(event.clone(), None, u64::MAX);
        }
        store.timeline(&Filter::default(), Capacity::new(50).unwrap())
    }
    fn notes() -> Vec<VerifiedEvent> {
        use nostr::prelude::{EventBuilder, FinalizeEvent, Kind, Timestamp};
        let keys = nostr::prelude::Keys::generate();
        (0..4)
            .map(|i| {
                let note = EventBuilder::new(Kind::TextNote, format!("Readable note {i}"))
                    .custom_created_at(Timestamp::from_secs(100 + i))
                    .finalize(&keys)
                    .unwrap();
                VerifiedEvent::try_from(
                    serde_json::from_value::<applecider::event::Event>(
                        serde_json::to_value(note).unwrap(),
                    )
                    .unwrap(),
                )
                .unwrap()
            })
            .collect()
    }
    #[tokio::test]
    async fn slow_terminal_output_remains_pending_without_blocking_stop_and_reports_closed_output()
    {
        use std::os::fd::OwnedFd;
        let (reader, writer) = std::io::pipe().unwrap();
        let mut file = File::from(OwnedFd::from(writer));
        rustix::fs::fcntl_setfl(&file, OFlags::NONBLOCK | OFlags::WRONLY).unwrap();
        loop {
            match file.write(&[b'x'; 4096]) {
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) => panic!("{e}"),
            }
        }
        // SAFETY: the registered file remains owned and unchanged.
        let output = unsafe { AsyncFd::register(file) }
            .map_err(|e| e.into_parts().1)
            .unwrap();
        let write = write_terminal(&output, b"frame");
        tokio::pin!(write);
        assert!(futures::poll!(&mut write).is_pending());
        // Timer and cancellation must run while output is completely full.
        assert!(
            tokio::time::timeout(Duration::from_millis(10), &mut write)
                .await
                .is_err()
        );
        drop(reader);
        assert!(
            tokio::time::timeout(Duration::from_secs(1), write)
                .await
                .unwrap()
                .is_err()
        );
    }
    #[test]
    fn navigation_selection_survives_newest_insert_and_resize() {
        let notes = notes();
        let mut view = View::default();
        view.timeline(&page(&notes[..3]));
        let mut keys = Keys::default();
        let initial = frame(&view, 100, 24);
        for i in 0..3 {
            assert!(String::from_utf8_lossy(&initial).contains(&format!("Readable note {i}")));
        }
        assert!(!keys.consume(b"j", &mut view));
        assert_eq!(view.index(), 1);
        let selected = view.selected.clone();
        assert_ne!(initial, frame(&view, 100, 24));
        keys.consume(b"\x1b[", &mut view);
        keys.consume(b"A", &mut view);
        assert_eq!(view.index(), 0);
        keys.consume(b"\x1b[B", &mut view);
        assert_eq!(view.selected, selected);
        view.timeline(&page(&notes));
        assert_eq!(view.selected, selected);
        assert_eq!(view.index(), 2);
        assert_eq!(view.updates, 1);
        for (w, h) in [(40, 8), (20, 4), (100, 24), (1, 1), (240, 80)] {
            let output = frame(&view, w, h);
            assert!(output.len() < 100_000);
            assert_eq!(view.selected, selected);
        }
        assert!(String::from_utf8_lossy(&frame(&view, 100, 24)).contains("Readable note 3"));
        keys.consume(b"g", &mut view);
        assert_eq!(view.index(), 0);
        assert_eq!(view.updates, 0);
        for stop in [b"q".as_slice(), &[3], &[4], b"\x1b[q"] {
            assert!(keys.consume(stop, &mut view));
        }
    }
    #[test]
    fn untrusted_text_and_diagnostics_escape_controls_preserve_surroundings() {
        let attack =
            "prefix\x1b]52;c;attack\x07\x1b[2J\x1bPbad\x1b\\\r\n\t\x08\u{009b}\u{202e}suffix";
        let safe = terminal_text(attack, 4096);
        assert!(safe.starts_with("prefix"));
        assert!(safe.ends_with("suffix"));
        assert!(!safe.chars().any(char::is_control));
        assert!(!safe.contains('\u{202e}'));
        assert!(safe.contains("\\u{1b}]52"));
        for ch in (0..=159)
            .filter_map(char::from_u32)
            .filter(|c| c.is_control())
        {
            assert!(!terminal_text(&ch.to_string(), 1).contains(ch));
        }
        assert_eq!(terminal_text("αβγ", 2), "αβ…");
        assert_eq!(clipped("a界b", 3), "a界");
        assert_eq!(clipped("a界b", 2), "a");
        let mut projection = Projection::default();
        projection
            .emit(json!({"type":"error","detail":attack}))
            .unwrap();
        assert!(!projection.view.borrow().status.contains('\x1b'));
        let mut signed = notes();
        // Projection only accepts verified events; malicious content is signed using the test library.
        use nostr::prelude::{EventBuilder, FinalizeEvent, Kind, Timestamp};
        let event = EventBuilder::new(Kind::TextNote, attack)
            .custom_created_at(Timestamp::from_secs(200))
            .finalize(&nostr::prelude::Keys::generate())
            .unwrap();
        signed.push(
            VerifiedEvent::try_from(
                serde_json::from_value::<applecider::event::Event>(
                    serde_json::to_value(event).unwrap(),
                )
                .unwrap(),
            )
            .unwrap(),
        );
        projection.timeline(&page(&signed)).unwrap();
        let output = String::from_utf8(frame(&projection.view.borrow(), 100, 24)).unwrap();
        assert!(output.contains("prefix"));
        assert!(output.contains("suffix"));
        assert!(!output.contains("\x1b]52"));
        assert!(!output.contains('\u{009b}'));
    }
    #[tokio::test]
    async fn runtime_delivers_verified_cache_before_network_gate() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let event: Event = serde_json::from_str(NOTE).unwrap();
        let config = Config::parse([
            "--tui".into(),
            "--cache".into(),
            "unused".into(),
            "--author".into(),
            event.pubkey.clone(),
            "--relay".into(),
            format!("ws://{}", listener.local_addr().unwrap()),
            "--timeout-ms".into(),
            "100".into(),
        ])
        .unwrap();
        let mut store = EventStore::new();
        store.insert(VerifiedEvent::try_from(event).unwrap(), None, u64::MAX);
        let mut output = Projection::default();
        let observed = output.clone();
        let stop = async {
            assert!(observed.view.borrow().page.is_some());
            assert!(
                String::from_utf8_lossy(&frame(&observed.view.borrow(), 100, 24))
                    .contains("It's just me mining my own business")
            );
            assert!(
                tokio::time::timeout(Duration::from_millis(10), listener.accept())
                    .await
                    .is_err()
            );
            Ok(())
        };
        let (_, rx) = oneshot::channel();
        tokio::time::timeout(
            Duration::from_secs(1),
            crate::run_inner(config, store, &mut output, stop, rx, std::future::pending()),
        )
        .await
        .unwrap()
        .unwrap();
    }
    #[tokio::test]
    async fn verified_cache_and_live_after_eose_use_same_projection_while_profile_pending() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        let note: Event = serde_json::from_str(NOTE).unwrap();
        let author = note.pubkey.clone();
        let cache =
            std::env::temp_dir().join(format!("tui-projection-{}.jsonl", std::process::id()));
        std::fs::write(&cache, NOTE).unwrap();
        let config = Config::parse([
            "--tui".into(),
            "--cache".into(),
            cache.to_str().unwrap().into(),
            "--author".into(),
            author,
            "--relay".into(),
            url,
            "--timeout-ms".into(),
            "5000".into(),
        ])
        .unwrap();
        let mut store = crate::load_cache(&config).unwrap();
        let projection = Projection::default();
        projection
            .view
            .borrow_mut()
            .timeline(&store.timeline(&config.filter(1, 50), Capacity::new(50).unwrap()));
        assert!(
            String::from_utf8_lossy(&frame(&projection.view.borrow(), 100, 24))
                .contains("It's just me mining my own business")
        );
        // Restart from empty verified cache for a distinct live transition.
        std::fs::write(&cache, "").unwrap();
        store = crate::load_cache(&config).unwrap();
        let server = async {
            let (socket, _) = listener.accept().await.unwrap();
            let mut socket = tokio_tungstenite::accept_async(socket).await.unwrap();
            let mut feed = None;
            let mut profile = false;
            while feed.is_none() || !profile {
                let msg = socket.next().await.unwrap().unwrap();
                if let tokio_tungstenite::tungstenite::Message::Text(text) = msg {
                    let v: Value = serde_json::from_str(&text).unwrap();
                    if v[0] == "REQ" {
                        if v[2]["kinds"][0] == 1 {
                            feed = Some(v[1].clone());
                        } else {
                            profile = true;
                        }
                    }
                }
            }
            let id = feed.unwrap();
            socket
                .send(tokio_tungstenite::tungstenite::Message::Text(
                    json!(["EOSE", id]).to_string().into(),
                ))
                .await
                .unwrap();
            socket
                .send(tokio_tungstenite::tungstenite::Message::Text(
                    json!(["EVENT", id, serde_json::from_str::<Value>(NOTE).unwrap()])
                        .to_string()
                        .into(),
                ))
                .await
                .unwrap();
            while let Some(msg) = socket.next().await {
                if msg.is_err() {
                    break;
                }
            }
        };
        let mut output = Projection::default();
        let observed = output.clone();
        let stop = async {
            loop {
                let changed = observed.changed.notified();
                if observed
                    .view
                    .borrow()
                    .page
                    .as_ref()
                    .is_some_and(|p| !p.events.is_empty())
                {
                    let frame = frame(&observed.view.borrow(), 100, 24);
                    assert!(
                        String::from_utf8_lossy(&frame)
                            .contains("It's just me mining my own business")
                    );
                    assert!(!observed.view.borrow().status.contains("profile"));
                    return Ok(());
                }
                changed.await;
            }
        };
        let (_, rx) = oneshot::channel();
        let runtime = crate::run_inner(config, store, &mut output, stop, rx, async { Ok(()) });
        tokio::time::timeout(Duration::from_secs(3), async {
            let (result, ()) = tokio::join!(runtime, server);
            result.unwrap();
        })
        .await
        .unwrap();
        std::fs::remove_file(cache).unwrap();
    }
}
