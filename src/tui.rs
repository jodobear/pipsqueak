//! Verified timeline projection with optional local draft export.
#[path = "editor.rs"]
mod editor;
#[path = "mouse.rs"]
mod mouse;
use crate::{Config, Result, output::Output};
use applecider::{
    event::VerifiedEvent,
    store::{EventStore, Timeline},
};
use editor::Editor;
use rustix::{
    fs::OFlags,
    termios::{self, OptionalActions, Termios},
};
use serde_json::Value;
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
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

const MOUSE_OFF: &[u8] = b"\x1b[?1006l\x1b[?1000l";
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

#[derive(PartialEq, Eq)]
struct ProfileLabel {
    author: String,
    name: Option<String>,
    unreadable: bool,
}

struct HomeContext {
    selection: Option<crate::refresh::Current>,
    sources: BTreeSet<String>,
    owner: String,
    list_id: Option<String>,
    authors: usize,
    pending: BTreeSet<String>,
    list_sources: BTreeMap<usize, String>,
    skipped: BTreeSet<String>,
    deadline: Instant,
    deadline_seen: bool,
}
struct SelectionIntent {
    note: VerifiedEvent,
    anchor: Option<VerifiedEvent>,
    row: usize,
}
#[derive(Default)]
struct View {
    home: Option<HomeContext>,
    refresh_generation: u64,
    refresh_pending: bool,
    refresh_failure: String,
    offline: Option<crate::offline::Info>,
    editor: Option<Editor>,
    page: Option<Timeline>,
    pages: crate::pages::Pages,
    secondary_author: Option<String>,
    selected_author: Option<String>,
    author_ended: bool,
    author_pending: bool,
    author_admitted: bool,
    author_skipped: usize,
    navigation_notice: String,
    selection_intent: Option<SelectionIntent>,
    viewport_row: Option<usize>,
    viewport_size: (usize, usize),
    author_timeout: Duration,
    secondary_cache: Option<Timeline>,
    secondary: Option<Box<View>>,
    secondary_generation: u64,
    secondary_continuity: String,
    ui_sender: Option<tokio::sync::mpsc::Sender<crate::ui_command::Command>>,
    manual_history: bool,
    selected: Option<String>,
    root_id: Option<String>,
    full_note: bool,
    note_offset: usize,
    note_layout: RefCell<Option<CachedNote>>,
    pending_scroll: Vec<isize>,
    #[cfg(test)]
    note_builds: std::cell::Cell<usize>,
    depths: Option<Vec<usize>>,
    thread_notice: Option<crate::thread::Notice>,
    status: String,
    ended_sources: BTreeSet<String>,
    retry_exhausted: bool,
    updates: usize,
    generation: u64,
    cached: bool,
    continuity: String,
    history: String,
    history_ended: bool,
    history_gaps: usize,
    profile: Option<ProfileLabel>,
    thread: Option<Box<View>>,
    thread_generation: u64,
    commands: Option<tokio::sync::mpsc::Sender<crate::thread::Command>>,
}
impl View {
    fn refresh_home_deadline(&mut self) {
        if let Some(home) = &mut self.home
            && home.list_id.is_some()
            && home.authors > 0
            && !home.pending.is_empty()
            && !home.deadline_seen
            && Instant::now() >= home.deadline
        {
            home.deadline_seen = true;
            self.generation += 1;
        }
    }
    fn active_child(&self) -> Option<&Self> {
        self.thread.as_deref().or(self.secondary.as_deref())
    }

    fn local_status(&mut self, status: &str) {
        if let Some(child) = &mut self.thread {
            child.status = status.into();
        } else if let Some(child) = &mut self.secondary {
            child.status = status.into();
        } else {
            self.status = status.into();
        }
        self.generation += 1;
    }
    fn ui_command(&self, command: crate::ui_command::Command) {
        if let Some(tx) = &self.ui_sender
            && let Err(error) = tx.try_send(command)
        {
            assert!(
                matches!(error, tokio::sync::mpsc::error::TrySendError::Closed(_)),
                "input admission reserves UI command capacity"
            );
        }
    }
    fn capture_selection(&mut self, note: &VerifiedEvent) {
        self.pages.pin();
        let (columns, rows) = if self.viewport_size.1 > 0 {
            self.viewport_size
        } else {
            (80, 24)
        };
        let body = rows.saturating_sub(5);
        let slots = if columns >= 120 && rows >= 12 {
            ((body + 3) / 5).max(1)
        } else {
            (body / 3).max(1)
        };
        let step = if columns >= 120 && rows >= 12 { 5 } else { 3 };
        let slot = self
            .viewport_row
            .map(|row| (row + step / 2) / step)
            .unwrap_or(slots - 1)
            .min(slots - 1)
            .min(self.index());
        self.selection_intent = Some(SelectionIntent {
            note: note.clone(),
            anchor: self.pages.anchor_note(),
            row: slot * step,
        });
        self.viewport_row = Some(slot * step);
    }
    fn rebase_selection(&mut self) {
        let chosen = self
            .page
            .as_ref()
            .and_then(|page| {
                self.selected
                    .as_ref()
                    .and_then(|id| page.events.iter().find(|n| &n.as_event().id == id))
            })
            .cloned();
        if let Some(note) = chosen {
            self.capture_selection(&note);
        } else {
            self.selection_intent = None;
            self.viewport_row = None;
        }
    }
    fn request_refresh(&mut self) {
        if self.home.as_ref().is_none_or(|h| h.list_id.is_none())
            || self.refresh_pending
            || self.thread.is_some()
            || self.secondary.is_some()
            || self.full_note
        {
            return;
        }
        self.refresh_generation += 1;
        self.refresh_pending = true;
        self.refresh_failure.clear();
        self.status = "Refresh pending · current home remains active".into();
        self.ui_command(crate::ui_command::Command::Refresh {
            request: crate::refresh::Request::new(
                self.refresh_generation,
                Instant::now() + self.author_timeout,
            ),
        });
        self.generation += 1;
    }
    fn open_author(&mut self) {
        if self.home.is_none()
            || self.thread.is_some()
            || self.secondary.is_some()
            || self.full_note
            || self.refresh_pending
        {
            self.local_status("Author view requires a selected live-home note");
            return;
        }
        let Some(note) = self
            .page
            .as_ref()
            .and_then(|p| {
                self.selected
                    .as_ref()
                    .and_then(|id| p.events.iter().find(|event| &event.as_event().id == id))
            })
            .cloned()
        else {
            self.local_status("Select a verified live-home note before opening its author");
            return;
        };
        self.capture_selection(&note);
        self.secondary_generation += 1;
        self.selected_author = Some(note.as_event().pubkey.clone());
        self.author_ended = false;
        self.author_pending = true;
        self.author_admitted = false;
        self.author_skipped = 0;
        let mut child = View {
            selected: Some(note.as_event().id.clone()),
            status: "Author attempt pending on first configured source".into(),
            ..Default::default()
        };
        if let Some(page) = self.pages.for_author(&note.as_event().pubkey) {
            child.retained_timeline(&page);
        }
        self.secondary = Some(Box::new(child));
        self.ui_command(crate::ui_command::Command::Author {
            generation: self.secondary_generation,
            note: Some(note),
            deadline: Instant::now() + self.author_timeout,
        });
        self.generation += 1;
    }
    fn open_secondary(&mut self) {
        if self.secondary_author.is_none() {
            self.local_status("Secondary author not configured");
            return;
        }
        if self.thread.is_some() {
            self.close_thread();
        }
        if self.secondary.is_some() {
            return;
        }
        self.secondary_generation += 1;
        let mut child = View {
            status: "Cached secondary author · connecting".into(),
            continuity: self.secondary_continuity.clone(),
            ..Default::default()
        };
        if let Some(page) = &self.secondary_cache {
            child.retained_timeline(page);
        }
        self.secondary = Some(Box::new(child));
        self.ui_command(crate::ui_command::Command::Secondary {
            generation: self.secondary_generation,
            open: true,
        });
        self.generation += 1;
    }
    fn retire_secondary(&mut self) {
        self.secondary_generation += 1;
        self.secondary = None;
        self.generation += 1;
    }
    fn close_secondary(&mut self) {
        if self.secondary.is_none() {
            return;
        }
        let author = self.selected_author.take().is_some();
        if author {
            let chosen = self
                .page
                .as_ref()
                .and_then(|page| {
                    self.selected
                        .as_ref()
                        .and_then(|id| page.events.iter().find(|event| &event.as_event().id == id))
                })
                .cloned();
            self.selection_intent = chosen.map(|note| SelectionIntent {
                note,
                anchor: self.pages.anchor_note(),
                row: self.viewport_row.unwrap_or(0),
            });
        }
        self.retire_secondary();
        self.ui_command(if author {
            crate::ui_command::Command::Author {
                generation: self.secondary_generation,
                note: None,
                deadline: Instant::now(),
            }
        } else {
            crate::ui_command::Command::Secondary {
                generation: self.secondary_generation,
                open: false,
            }
        });
    }
    fn back(&mut self) {
        if self.thread.is_some() {
            self.close_thread();
        } else if self.secondary.is_some() {
            self.close_secondary();
        } else {
            self.close_thread();
        }
    }
    fn request_history(&mut self) {
        if self.offline.is_some() {
            self.local_status("History unavailable offline");
            return;
        }
        if self.history_ended {
            return;
        }
        if !self.manual_history {
            self.local_status("Manual history requires --history-manual and history options");
            return;
        }
        self.ui_command(crate::ui_command::Command::History);
        self.local_status("Primary history requested");
    }
    fn retire_thread(&mut self) {
        self.thread_generation += 1;
        self.thread = None;
        self.generation += 1;
    }
    fn close_thread(&mut self) {
        self.retire_thread();
        if let Some(tx) = &self.commands
            && let Err(error) = tx.try_send(crate::thread::Command::Close)
        {
            assert!(
                matches!(error, tokio::sync::mpsc::error::TrySendError::Closed(_)),
                "input admission reserves command capacity"
            );
        }
    }
    fn open_thread(&mut self) {
        self.open_replies(false);
    }
    fn open_replies(&mut self, nested: bool) {
        if self.offline.is_some() {
            self.local_status("Conversations unavailable offline");
            return;
        }
        if self.thread.is_some() || self.refresh_pending {
            return;
        }
        let source = self.secondary.as_deref().unwrap_or(self);
        let Some(root) = source
            .page
            .as_ref()
            .and_then(|p| {
                if self.selected_author.is_some() {
                    source
                        .selected
                        .as_ref()
                        .and_then(|id| p.events.iter().find(|event| &event.as_event().id == id))
                } else {
                    p.events.get(source.index())
                }
            })
            .cloned()
        else {
            return;
        };
        self.thread_generation += 1;
        self.generation += 1;
        self.thread = Some(Box::new(View {
            root_id: Some(root.as_event().id.clone()),
            depths: nested.then(Vec::new),
            status: if nested {
                "Loading nested replies…"
            } else {
                "Loading direct replies…"
            }
            .into(),
            ..Default::default()
        }));
        if let Some(tx) = &self.commands
            && let Err(error) = tx.try_send(if self.selected_author.is_some() {
                crate::thread::Command::AuthorOpen {
                    generation: self.thread_generation,
                    author_generation: self.secondary_generation,
                    root,
                    nested,
                }
            } else {
                crate::thread::Command::Open {
                    generation: self.thread_generation,
                    root,
                    nested,
                }
            })
        {
            assert!(
                matches!(error, tokio::sync::mpsc::error::TrySendError::Closed(_)),
                "input admission reserves command capacity"
            );
        }
    }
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
    fn leave_active_note(&mut self) -> bool {
        if let Some(child) = &mut self.thread {
            if child.leave_note() {
                self.generation += 1;
                return true;
            }
            false
        } else if let Some(child) = &mut self.secondary {
            if child.leave_note() {
                self.generation += 1;
                return true;
            }
            false
        } else {
            self.leave_note()
        }
    }
    fn with_note<R>(&self, columns: usize, f: impl FnOnce(&NoteLayout) -> R) -> Option<R> {
        let event = self.page.as_ref()?.events.get(self.index())?.as_event();
        let indent = self.content_indent(&event.id, columns);
        let mut cached = self.note_layout.borrow_mut();
        if cached.as_ref().is_none_or(|note| {
            note.id != event.id || note.columns != columns || note.indent != indent
        }) {
            *cached = Some(CachedNote {
                id: event.id.clone(),
                columns,
                indent,
                layout: NoteLayout::new(&event.content, columns.saturating_sub(indent + 1).max(1)),
            });
            #[cfg(test)]
            self.note_builds.set(self.note_builds.get() + 1);
        }
        Some(f(&cached.as_ref().expect("initialized note").layout))
    }
    fn content_indent(&self, id: &str, columns: usize) -> usize {
        let preferred: usize = if self.root_id.as_ref().is_some_and(|root| root != id) {
            4
        } else {
            2
        };
        preferred.min(columns.saturating_sub(2))
    }
    fn apply_scroll(&mut self, columns: usize) {
        if self.pending_scroll.is_empty() {
            return;
        }
        if !self.full_note {
            self.pending_scroll.clear();
            return;
        }
        let max = self
            .with_note(columns, |layout| layout.lines.saturating_sub(1))
            .unwrap_or(0);
        let old = self.note_offset;
        self.note_offset = self.note_offset.min(max);
        for delta in self.pending_scroll.drain(..) {
            self.note_offset = self.note_offset.saturating_add_signed(delta).min(max);
        }
        if self.note_offset != old {
            self.generation += 1;
        }
    }
    #[cfg(test)]
    fn scroll_note(&mut self, delta: isize, columns: usize) {
        self.pending_scroll.push(delta);
        self.apply_scroll(columns);
    }
    fn leave_note(&mut self) -> bool {
        if !self.full_note {
            return false;
        }
        self.full_note = false;
        self.note_offset = 0;
        self.pending_scroll.clear();
        self.generation += 1;
        true
    }
    fn move_by(&mut self, delta: isize) {
        if let Some(page) = &self.page {
            let i = self
                .index()
                .saturating_add_signed(delta)
                .min(page.events.len().saturating_sub(1));
            let selected = page.events.get(i).map(|e| e.as_event().id.clone());
            if selected != self.selected {
                self.selection_intent = None;
                self.viewport_row = None;
                self.navigation_notice.clear();
                self.note_offset = 0;
                self.pending_scroll.clear();
            }
            self.selected = selected;
            self.generation += 1;
        }
    }
    fn recheck_editor(&mut self) {
        if let Some(mut editor) = self.editor.take() {
            editor.recheck(self);
            self.editor = Some(editor);
        }
    }

    fn retained_timeline(&mut self, page: &Timeline) {
        if self.home.is_some()
            && self.selected.is_none()
            && !page.events.is_empty()
            && self.navigation_notice == "selection evicted · no retained notes"
        {
            self.navigation_notice.clear();
        }
        let desired = self
            .selection_intent
            .as_ref()
            .map(|intent| intent.note.as_event().id.as_str())
            .or(self.selected.as_deref());
        let (window, added) = self.pages.update(page, desired);
        self.updates = self.updates.saturating_add(added);
        let restored = self
            .selection_intent
            .as_ref()
            .and_then(|intent| self.pages.restore(&intent.note, intent.anchor.as_ref()));
        if let Some((window, selected, notice)) = restored {
            if self.selected != selected {
                self.note_offset = 0;
                self.pending_scroll.clear();
                self.note_layout.get_mut().take();
            }
            self.selected = selected;
            if self.selected_author.is_some() || !notice.is_empty() {
                self.navigation_notice = notice.into();
            }
            self.viewport_row = self.selection_intent.as_ref().map(|intent| intent.row);
            self.set_page(&window, false);
        } else {
            self.set_page(&window, false);
        }
    }
    fn page_by(&mut self, older: bool) {
        if let Some(page) = self.pages.step(older) {
            self.selection_intent = None;
            self.viewport_row = None;
            self.navigation_notice.clear();
            self.selected = None;
            self.set_page(&page, false);
        }
        self.generation += 1;
    }
    fn newest_page(&mut self) {
        self.selection_intent = None;
        self.viewport_row = None;
        self.navigation_notice.clear();
        if let Some(page) = self.pages.newest() {
            self.selected = None;
            self.set_page(&page, false);
        }
    }
    fn timeline(&mut self, page: &Timeline) {
        self.set_page(page, true);
    }
    fn set_page(&mut self, page: &Timeline, count_new: bool) {
        if count_new && let Some(old) = &self.page {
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
            self.note_offset = 0;
            self.pending_scroll.clear();
            self.note_layout.get_mut().take();
            self.selected = page.events.first().map(|e| e.as_event().id.clone());
        }
        self.recheck_editor();
        self.generation += 1;
    }
}
#[derive(Clone, Default)]
struct Projection {
    view: Rc<RefCell<View>>,
    changed: Rc<Notify>,
    cache_ready: Rc<Notify>,
    commands: Rc<RefCell<Option<tokio::sync::mpsc::Receiver<crate::thread::Command>>>>,
    ui_commands: Rc<RefCell<Option<tokio::sync::mpsc::Receiver<crate::ui_command::Command>>>>,
}
impl Output for Projection {
    fn refresh_accepts(&self, generation: u64) -> bool {
        let view = self.view.borrow();
        view.home.is_some() && view.refresh_pending && view.refresh_generation == generation
    }
    fn home_current(&self) -> Option<crate::refresh::Current> {
        self.view.borrow().home.as_ref()?.selection.clone()
    }
    fn refresh_update(&mut self, update: crate::refresh::Update) -> Result<()> {
        let mut view = self.view.borrow_mut();
        match update {
            crate::refresh::Update::Failed(generation, error) => {
                if generation != view.refresh_generation {
                    return Ok(());
                }
                view.refresh_pending = false;
                view.refresh_failure = terminal_text(&error, 256);
            }
            crate::refresh::Update::Committed(generation, selected, replaced, retiring, page) => {
                if generation != view.refresh_generation {
                    return Err("stale home refresh commit".into());
                }
                if replaced {
                    let chosen = view
                        .page
                        .as_ref()
                        .and_then(|page| {
                            view.selected.as_ref().and_then(|id| {
                                page.events.iter().find(|note| &note.as_event().id == id)
                            })
                        })
                        .cloned();
                    let page = page
                        .or_else(|| view.pages.for_authors(&selected.authors))
                        .ok_or("missing eligible home snapshot")?;
                    if page.events.iter().any(|note| {
                        note.as_event().kind != 1
                            || !selected.authors.contains(&note.as_event().pubkey)
                    }) {
                        return Err("home replacement snapshot scope mismatch".into());
                    }
                    let (window, chosen_id, notice) =
                        view.pages.replace_scope(&page, chosen.as_ref());
                    if view.selected != chosen_id {
                        view.note_offset = 0;
                        view.pending_scroll.clear();
                        view.note_layout.get_mut().take();
                    }
                    view.selected = chosen_id;
                    view.navigation_notice = notice.into();
                    view.set_page(&window, false);
                    // Existing pinned author/page context may persist. A free
                    // primary stays free; refresh itself never invents an anchor.
                    if view.selection_intent.is_some() {
                        view.rebase_selection();
                    }
                    view.recheck_editor();
                }
                let home = view.home.as_mut().ok_or("home refresh without context")?;
                home.selection = Some(crate::refresh::Current::from_selection(&selected));
                home.list_id = Some(selected.event_id);
                home.authors = selected.authors.len();
                if replaced {
                    home.pending = if selected.authors.is_empty() {
                        BTreeSet::new()
                    } else {
                        home.sources.clone()
                    };
                    home.skipped.clear();
                    home.deadline = selected.deadline;
                    home.deadline_seen = false;
                    view.ended_sources.clear();
                    view.retry_exhausted = false;
                }
                view.refresh_pending = retiring;
                view.refresh_failure.clear();
                view.status = if retiring {
                    "Refresh pending · retiring previous home"
                } else if selected.authors.is_empty() {
                    "Empty selected list · no note requests"
                } else {
                    "Home list refreshed"
                }
                .into();
            }
            crate::refresh::Update::Ready => {
                view.refresh_pending = false;
                view.status = if view.home.as_ref().is_some_and(|home| home.authors == 0) {
                    "Empty selected list · no note requests"
                } else {
                    "Home list refreshed"
                }
                .into();
            }
        }
        view.generation += 1;
        self.changed.notify_one();
        Ok(())
    }

    fn profile(&mut self, profile: &applecider::store::ProfileView) -> Result<()> {
        let mut view = self.view.borrow_mut();
        let next = profile.current.as_ref().map(|event| {
            let event = event.as_event();
            let content = applecider::profile::ProfileContent::parse(&event.content);
            ProfileLabel {
                author: event.pubkey.clone(),
                name: content
                    .as_ref()
                    .ok()
                    .and_then(|content| {
                        content
                            .display_name()
                            .filter(|name| !name.trim().is_empty())
                            .or_else(|| content.name())
                    })
                    .filter(|name| !name.trim().is_empty())
                    .map(|name| terminal_text(name, 64)),
                unreadable: content.is_err(),
            }
        });
        if view.profile == next {
            return Ok(());
        }
        view.profile = next;
        view.generation += 1;
        self.changed.notify_one();
        Ok(())
    }

    fn thread_commands(&mut self) -> Option<tokio::sync::mpsc::Receiver<crate::thread::Command>> {
        self.commands.borrow_mut().take()
    }
    fn ui_commands(&mut self) -> Option<tokio::sync::mpsc::Receiver<crate::ui_command::Command>> {
        self.ui_commands.borrow_mut().take()
    }
    fn secondary_timeline(&mut self, generation: u64, page: &Timeline) -> Result<()> {
        let mut view = self.view.borrow_mut();
        if generation != 0 && (generation != view.secondary_generation || view.secondary.is_none())
        {
            return Ok(());
        }
        let author = view
            .secondary_author
            .as_deref()
            .ok_or("secondary author not configured")?;
        if page
            .events
            .iter()
            .any(|e| e.as_event().pubkey != author || e.as_event().kind != 1)
        {
            return Err("secondary projection author or kind mismatch".into());
        }
        view.secondary_cache = Some(page.clone());
        if let Some(child) = &mut view.secondary {
            child.retained_timeline(page);
            view.recheck_editor();
        }
        view.generation += 1;
        self.changed.notify_one();
        Ok(())
    }
    fn author_update(&mut self, update: crate::author::Update) -> Result<()> {
        let mut view = self.view.borrow_mut();
        let generation = match &update {
            crate::author::Update::Page(g, _, _)
            | crate::author::Update::Ended(g, _)
            | crate::author::Update::Report(g, _, _, _) => *g,
        };
        if generation != view.secondary_generation
            || view.selected_author.is_none()
            || view.secondary.is_none()
        {
            return Ok(());
        }
        match update {
            crate::author::Update::Page(_, key, page) => {
                if view.selected_author.as_deref() != Some(&key) {
                    return Ok(());
                }
                if page
                    .events
                    .iter()
                    .any(|e| e.as_event().pubkey != key || e.as_event().kind != 1)
                {
                    return Err("author projection scope mismatch".into());
                }
                view.secondary.as_mut().unwrap().retained_timeline(&page);
            }
            crate::author::Update::Ended(_, status) => {
                view.author_ended = true;
                view.author_pending = false;
                view.secondary.as_mut().unwrap().status = terminal_text(&status, 256);
            }
            crate::author::Update::Report(_, phase, skipped, status) => {
                use crate::author::Phase;
                let previous = if view.author_ended {
                    Phase::Ended
                } else if !view.author_pending {
                    Phase::Eose
                } else {
                    Phase::Pending
                };
                view.author_admitted = true;
                view.author_skipped = view.author_skipped.max(skipped);
                if phase >= previous {
                    view.author_ended = phase == Phase::Ended;
                    view.author_pending = phase == Phase::Pending;
                    view.secondary.as_mut().unwrap().status = terminal_text(&status, 256);
                }
            }
        }
        view.recheck_editor();
        view.generation += 1;
        self.changed.notify_one();
        Ok(())
    }
    fn thread_update(&mut self, update: crate::thread::Update) -> Result<()> {
        let mut view = self.view.borrow_mut();
        let generation = match &update {
            crate::thread::Update::Page(g, _)
            | crate::thread::Update::Nested(g, _, _, _)
            | crate::thread::Update::Status(g, _) => *g,
        };
        if generation != view.thread_generation {
            return Ok(());
        }
        let Some(thread) = &mut view.thread else {
            return Ok(());
        };
        match update {
            crate::thread::Update::Page(_, page) => thread.timeline(&page),
            crate::thread::Update::Nested(_, page, depths, notice) => {
                thread.thread_notice = notice;
                thread.depths = Some(depths);
                thread.timeline(&page);
            }
            crate::thread::Update::Status(_, status) => thread.status = terminal_text(&status, 256),
        }
        view.recheck_editor();
        view.generation += 1;
        self.changed.notify_one();
        Ok(())
    }

    fn timeline(&mut self, page: &Timeline) -> Result<()> {
        self.view.borrow_mut().retained_timeline(page);
        self.changed.notify_one();
        Ok(())
    }
    fn emit(&mut self, value: Value) -> Result<()> {
        // These are typed runtime records, never serialized/parsing headless output.
        let kind = value["type"].as_str().unwrap_or("update");
        // Closing already retires the local view. Its asynchronous acknowledgement
        // cannot describe a later secondary opened by the same input batch.
        if kind == "secondary-closed" {
            return Ok(());
        }
        if kind != "snapshot" && kind != "secondary-snapshot" && kind != "stopped" {
            let mut view = self.view.borrow_mut();
            let relay = value["relay"].as_str().unwrap_or("");
            let end = value["end"].as_str().unwrap_or("");
            if kind == "follows-source"
                && let Some(home) = &mut view.home
                && let Some(index) = value["source"]
                    .as_u64()
                    .filter(|index| *index < crate::MAX_RELAYS as u64)
            {
                home.list_sources
                    .insert(index as usize, terminal_text(end, 48));
            }
            let failed_home_follow =
                kind == "error" && value["operation"] == "follow" && view.home.is_some();
            if let Some(home) = &mut view.home
                && ((kind == "live" && matches!(end, "eose" | "failed" | "closed" | "timeout"))
                    || failed_home_follow
                    || kind == "live-ended")
            {
                home.pending.remove(relay);
            }
            if let Some(home) = &mut view.home
                && kind == "live"
                && [
                    "invalid",
                    "unmatched",
                    "dropped",
                    "future_dated",
                    "undecodable",
                ]
                .iter()
                .any(|field| value[field].as_u64().is_some_and(|count| count > 0))
            {
                home.skipped.insert(relay.to_owned());
            }
            if view.home.is_some()
                && (failed_home_follow
                    || kind == "live" && matches!(end, "failed" | "closed" | "timeout"))
            {
                view.ended_sources.insert(relay.to_owned());
            }
            match kind {
                // A profile can finish after its feed has disconnected.
                "live-ended" => {
                    view.ended_sources.insert(relay.to_owned());
                }
                "live-retry" => {
                    view.ended_sources.remove(relay);
                }
                "live-exhausted" if view.home.is_none() => view.retry_exhausted = true,
                "history-request" => view.history = "pending".into(),
                "history-ready" => view.history = "ready · h next page".into(),
                "history-gap" => {
                    view.history_gaps = view.history_gaps.saturating_add(1);
                }
                "history-end" => {
                    view.history_ended = true;
                    view.history = value["end"].as_str().unwrap_or("unknown").into();
                    view.history_gaps = value["unresolved_repairs"].as_array().map_or(0, Vec::len);
                }
                _ => {}
            }
            if matches!(kind, "live-retry" | "live-exhausted") {
                let summary = if kind == "live-retry" {
                    format!("reconnect used {}/{}", value["attempt"], value["limit"])
                } else {
                    "budget exhausted".into()
                };
                view.continuity = terminal_text(
                    &format!(
                        "coverage unresolved · {summary} · last source {}",
                        value["relay"].as_str().unwrap_or("")
                    ),
                    256,
                );
            }
            let end = value["end"]
                .as_str()
                .or(value["status"].as_str())
                .unwrap_or("");
            let detail = value["detail"].as_str().unwrap_or("");
            let mut status = format!("{kind} {end} {relay}");
            if !(detail.is_empty() || end == "eose" && detail == "Some(Eose)") {
                status.push(' ');
                status.push_str(detail);
            }
            let status = terminal_text(&status, 256);
            if kind.starts_with("secondary-")
                || value["operation"]
                    .as_str()
                    .is_some_and(|op| op.starts_with("secondary-"))
            {
                if matches!(kind, "secondary-live-ended" | "secondary-error")
                    || matches!(value["end"].as_str(), Some("failed" | "closed"))
                {
                    view.secondary_continuity =
                        "coverage unresolved · secondary source interrupted".into();
                }
                let continuity = view.secondary_continuity.clone();
                if let Some(child) = &mut view.secondary {
                    child.status = status;
                    child.continuity = continuity;
                }
            } else {
                view.status = status;
            }
            view.generation += 1;
            self.changed.notify_one();
        }
        Ok(())
    }
}

trait TerminalIo {
    async fn write(&self, bytes: &[u8]) -> Result<()>;
    async fn read(&self, bytes: &mut [u8]) -> Result<usize>;
    fn size(&self) -> Result<(usize, usize)>;
}

struct Signals {
    interrupt: tokio::signal::unix::Signal,
    terminate: tokio::signal::unix::Signal,
    hangup: tokio::signal::unix::Signal,
}
impl Signals {
    fn open() -> Result<Self> {
        use tokio::signal::unix::{SignalKind, signal};
        Ok(Self {
            interrupt: signal(SignalKind::interrupt())?,
            terminate: signal(SignalKind::terminate())?,
            hangup: signal(SignalKind::hangup())?,
        })
    }
}

struct Terminal {
    input: AsyncFd<File>,
    output: AsyncFd<File>,
    original: Termios,
    paste: bool,
    restore_output: bool,
    restore_attrs: bool,
}
impl Terminal {
    fn open(_signals: &Signals) -> Result<Self> {
        // Signal streams must exist before raw mode can change process behavior.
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
            paste: false,
            restore_output: true,
            restore_attrs: true,
        };
        let mut raw = terminal.original.clone();
        raw.make_raw();
        termios::tcsetattr(terminal.input.get_ref(), OptionalActions::Now, &raw)?;
        Ok(terminal)
    }
    fn restore_bytes(&self) -> Vec<u8> {
        let mut bytes = MOUSE_OFF.to_vec();
        if self.paste {
            bytes.extend_from_slice(b"\x1b[?2004l");
        }
        bytes.extend_from_slice(RESTORE);
        bytes
    }
    async fn restore(&mut self) -> Result<()> {
        let output = tokio::time::timeout_at(
            Instant::now() + Duration::from_millis(200),
            self.write(&self.restore_bytes()),
        )
        .await;
        if matches!(&output, Ok(Ok(()))) {
            self.restore_output = false;
        }
        let attrs = termios::tcsetattr(self.input.get_ref(), OptionalActions::Now, &self.original);
        if attrs.is_ok() {
            self.restore_attrs = false;
        }
        output.map_err(|_| "terminal restoration output timed out after 200 ms")??;
        attrs?;
        Ok(())
    }
}
impl TerminalIo for Terminal {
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
        if self.restore_output {
            let _ = self.output.get_ref().write(&self.restore_bytes());
        }
        if self.restore_attrs {
            let _ = termios::tcsetattr(self.input.get_ref(), OptionalActions::Now, &self.original);
        }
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
// Structured home/offline fields are either shown whole or omitted.
fn whole_field_fits(text: &str, columns: usize) -> bool {
    unicode_width::UnicodeWidthStr::width(text) < columns
        && clipped(text, columns.saturating_sub(1)) == text
}
// One sanitized selected note and a sparse row index per view, never a render queue.
struct CachedNote {
    id: String,
    columns: usize,
    indent: usize,
    layout: NoteLayout,
}
struct NoteLayout {
    text: String,
    width: usize,
    checkpoints: Vec<usize>,
    lines: usize,
}
impl NoteLayout {
    const STRIDE: usize = 128;
    fn new(content: &str, width: usize) -> Self {
        let mut layout = Self {
            text: terminal_text(content, usize::MAX),
            width: width.max(1),
            checkpoints: Vec::new(),
            lines: 0,
        };
        let mut position = 0;
        loop {
            if layout.lines.is_multiple_of(Self::STRIDE) {
                layout.checkpoints.push(position);
            }
            layout.lines += 1;
            position = layout.row_end(position);
            if position >= layout.text.len() {
                break;
            }
        }
        layout
    }
    fn row_end(&self, start: usize) -> usize {
        let mut used = 0;
        // Zero-width runs also consume a bounded row budget, without dropping text.
        let limit = self.width.min(4096);
        for (count, (offset, ch)) in self.text[start..].char_indices().enumerate() {
            let next = ch.width().unwrap_or(0);
            if count > 0 && (used + next > self.width || count >= limit) {
                return start + offset;
            }
            used += next.min(self.width);
        }
        self.text.len()
    }
    fn window(&self, offset: usize, rows: usize) -> Vec<String> {
        let offset = offset.min(self.lines.saturating_sub(1));
        let checkpoint = offset / Self::STRIDE;
        let mut position = self.checkpoints[checkpoint];
        for _ in checkpoint * Self::STRIDE..offset {
            position = self.row_end(position);
        }
        let mut result = Vec::new();
        for _ in offset..offset.saturating_add(rows).min(self.lines) {
            let end = self.row_end(position);
            result.push(
                self.text[position..end]
                    .chars()
                    .map(|ch| {
                        if ch.width().unwrap_or(0) > self.width {
                            '?'
                        } else {
                            ch
                        }
                    })
                    .collect(),
            );
            position = end;
        }
        result
    }
}
#[cfg(test)]
fn note_lines(content: &str, columns: usize) -> Vec<String> {
    NoteLayout::new(content, columns.saturating_sub(3).max(1)).window(0, usize::MAX)
}

#[cfg(test)]
fn frame(view: &View, columns: usize, rows: usize) -> Vec<u8> {
    render(view, view.active_child(), columns, rows)
}

fn shortcuts(feed: &View, view: &View, width: usize) -> String {
    use unicode_width::UnicodeWidthStr;

    let first_fit = |choices: &[&str]| {
        choices
            .iter()
            .copied()
            .find(|text| text.width() <= width)
            .unwrap_or_default()
            .to_owned()
    };
    if feed.editor.as_ref().is_some_and(Editor::active) {
        return first_fit(&["Esc cancel · Ctrl-C quit", "Esc cancel", "Esc"]);
    }
    if feed.thread.is_none()
        && feed.secondary.is_none()
        && feed.home.is_some()
        && width < 32
        && (!feed.refresh_failure.is_empty() || feed.refresh_pending)
    {
        let failed = !feed.refresh_pending;
        return first_fit(if failed {
            &["q quit · r failed", "q quit r err", "q quit", "q"]
        } else {
            &["q quit · r pending", "q quit r ...", "q quit", "q"]
        });
    }
    if view.full_note {
        return first_fit(&[
            "Full note · J/K scroll · v/b/Esc back · q quit",
            "Full note q quit b back J/K scroll",
            "Full note q quit b back",
            "Full note q quit",
            "Full note",
            "b back",
            "b",
        ]);
    }

    if feed.offline.is_some() {
        return first_fit(&[
            "j/k ↑/↓ move · g newest · q quit · v full · [/] pages",
            "q quit j/k move [/] pages g newest v full",
            "q quit j/k move [/] pages",
            "q quit · j/k",
            "q quit",
            "q",
        ]);
    }
    let thread = feed.thread.is_some();
    let back = thread || feed.secondary.is_some();
    let author = feed.secondary_author.is_some() && feed.secondary.is_none();
    let history = feed.manual_history && !feed.history_ended && feed.history != "pending";
    let selected = view
        .page
        .as_ref()
        .is_some_and(|page| !page.events.is_empty());
    let home_author = feed.home.is_some()
        && !feed.refresh_pending
        && !back
        && view.selected.as_ref().is_some_and(|id| {
            view.page
                .as_ref()
                .is_some_and(|page| page.events.iter().any(|event| &event.as_event().id == id))
        });
    let compose = selected && feed.cached && feed.editor.is_some();
    let replies = selected && !thread && !feed.refresh_pending;
    let wide = [
        compose.then_some("c reply"),
        selected.then_some("j/k ↑/↓ move"),
        back.then_some("b/Esc back"),
        replies.then_some("Enter replies · n nested"),
        Some("g newest · q quit"),
        selected.then_some("v full"),
        (!thread).then_some("[/] pages"),
        author.then_some("a author"),
        history.then_some("h history"),
        home_author.then_some("u author"),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" · ");
    let refresh = feed
        .home
        .as_ref()
        .is_some_and(|home| home.list_id.is_some() && (selected || home.authors == 0))
        && !back
        && !feed.refresh_pending;
    if wide.width() <= width {
        let with_refresh = format!("{wide} · r refresh");
        return if refresh && with_refresh.width() <= width {
            with_refresh
        } else {
            wide
        };
    }

    if !back && !compose && selected && width < "q quit j/k move [/] pages".len() {
        return first_fit(&["q quit · j/k move", "q quit · j/k", "q quit", "q"]);
    }
    let mut row = first_fit(&["q quit", "q"]);
    let groups = [
        back.then_some("b back"),
        compose.then_some("c reply"),
        selected.then_some("j/k move"),
        (!thread).then_some("[/] pages"),
        replies.then_some("t replies"),
        replies.then_some("n nested"),
        Some("g newest"),
        selected.then_some("v full"),
        author.then_some("a author"),
        history.then_some("h history"),
        home_author.then_some("u author"),
    ];
    for group in groups.into_iter().flatten() {
        if row.width() + group.width() >= width {
            break;
        }
        row.push(' ');
        row.push_str(group);
    }
    if refresh {
        let extra = format!("{row} r refresh");
        if extra.width() <= width {
            row = extra;
        }
    }
    row
}

fn note_heading(
    selected: bool,
    author: &str,
    second: u64,
    width: usize,
    role: &str,
    profile: &str,
) -> String {
    let marker = if selected { ">" } else { " " };
    let full = format!("{marker} by {author}  ·  unix {second}");
    if full.chars().count() <= width {
        // A profile name can look like a timestamp. Keep it after the full heading.
        return format!("{full}{role}{profile}");
    }
    // The author is a hex prefix. Never turn a clipped Unix time into another time.
    let stamp = format!(" unix {second}");
    let digits = width.saturating_sub(5 + stamp.len()).min(author.len());
    if digits < 6 {
        return format!("{marker} by {author}");
    }
    format!("{marker} by {}{stamp}", &author[..digits])
}

fn interrupted_warning(primary: &str, secondary: &str, width: usize) -> String {
    // The clipper counts each character, even within an emoji sequence.
    let fits = |text: &str| clipped(text, width) == text;

    if !primary.is_empty() {
        let detail = secondary
            .strip_prefix("coverage unresolved · ")
            .unwrap_or(secondary);
        let full = format!("{primary} · {detail}");
        if fits(&full) {
            return full;
        }
        // The source URL must not push the secondary failure off screen.
        let summary = primary
            .split_once(" · last source ")
            .map_or(primary, |(s, _)| s);
        let short = format!("{summary} · secondary interrupted");
        if fits(&short) {
            return short;
        }
        let compact = summary.replace(" · ", " ");
        let both = format!("{compact} · secondary ended");
        if fits(&both) {
            return both;
        }
        let brief = compact
            .replace("traversal-ended", "ended")
            .replace("budget exhausted", "no retries")
            .replace(" h next page", "");
        let both = format!("{brief} 2nd ended");
        if fits(&both) {
            return both;
        }
    }
    if fits(secondary) {
        return secondary.to_owned();
    }
    if width >= "coverage unresolved 2nd ended".len() {
        return "coverage unresolved 2nd ended".into();
    }
    "coverage unresolved".into()
}

fn refresh_status(feed: &View, columns: usize, compact_quit: bool) -> String {
    let full = if feed.refresh_pending {
        "Refresh pending"
    } else {
        "Refresh failed"
    };
    let short = if feed.refresh_pending {
        "r pending"
    } else {
        "r failed"
    };
    let packed = if feed.refresh_pending {
        "q quit r ..."
    } else {
        "q quit r err"
    };
    let mut choices = Vec::new();
    if !feed.ended_sources.is_empty() {
        if compact_quit {
            choices.extend([
                format!("Source ended · {full} · q quit"),
                format!(
                    "ended {} q quit",
                    if feed.refresh_pending {
                        "r ..."
                    } else {
                        "r err"
                    }
                ),
                if feed.refresh_pending {
                    "q quit E r…"
                } else {
                    "q quit E r!"
                }
                .into(),
            ]);
        } else {
            choices.extend([format!("Source ended · {full}"), "Source ended".into()]);
        }
    } else if compact_quit {
        choices.extend([
            format!("{full} · q quit"),
            format!("{short} · q quit"),
            packed.into(),
        ]);
    } else {
        choices.extend([full.into(), short.into()]);
    }
    choices.extend(["q quit".into(), "q".into()]);
    choices
        .into_iter()
        .find(|label| whole_field_fits(label, columns))
        .unwrap_or_default()
}

fn author_status(feed: &View, view: &View, columns: usize, compact_quit: bool) -> String {
    let phase = if feed.author_ended {
        "Author ended"
    } else if feed.author_pending {
        if feed.author_admitted {
            "Author pending"
        } else {
            "Author attempt pending"
        }
    } else {
        "Author EOSE"
    };
    let skipped = if feed.author_skipped == 0 {
        String::new()
    } else {
        format!(" · skipped {} inputs", feed.author_skipped)
    };
    let compact = if feed.author_skipped == 0 {
        phase.into()
    } else {
        format!("{phase} · skip {}", feed.author_skipped)
    };
    let tiny = if feed.author_ended {
        "Author ended"
    } else if feed.author_pending {
        "Author pend"
    } else {
        "Author EOSE"
    };
    let hint = if compact_quit { " · q quit" } else { "" };
    let mut choices = vec![
        format!("Status: {phase}{skipped} · {}{hint}", view.status),
        format!("{phase}{skipped}{hint}"),
        format!("{compact}{hint}"),
        format!("{phase}{hint}"),
        format!("{tiny}{hint}"),
        format!("Author{hint}"),
    ];
    if compact_quit {
        choices.extend(["q quit".into(), "q".into()]);
    }
    choices
        .into_iter()
        .find(|label| whole_field_fits(label, columns))
        .unwrap_or_default()
}

#[derive(Clone, Debug)]
struct Hit {
    row: usize,
    start: usize,
    end: usize,
    id: String,
}
struct Painted {
    bytes: Vec<u8>,
    hits: Vec<Hit>,
}
#[cfg(test)]
fn render(feed: &View, thread: Option<&View>, columns: usize, rows: usize) -> Vec<u8> {
    paint(feed, thread, columns, rows).bytes
}
fn paint(feed: &View, thread: Option<&View>, columns: usize, rows: usize) -> Painted {
    let mut hits = Vec::new();
    let view = thread.unwrap_or(feed);
    let is_secondary = thread.is_some() && view.root_id.is_none();
    let sidebar = columns >= 120
        && rows >= 12
        && view.root_id.is_none()
        && !view.full_note
        && !feed.editor.as_ref().is_some_and(Editor::active);
    let reading_columns = if sidebar { columns - 20 } else { columns };
    let mut lines: Vec<(bool, String)> = vec![(
        false,
        if view.depths.is_some() {
            format!(
                "Pipsqueak / nested replies · root {} · Feed: {} new",
                view.root_id.as_deref().map_or("unknown", |id| &id[..12]),
                feed.updates
            )
        } else if is_secondary && feed.selected_author.is_some() {
            let key = &feed.selected_author.as_ref().unwrap()[..12];
            [
                format!(
                    "Pipsqueak / secondary author {key} · Feed: {} new",
                    feed.updates
                ),
                format!("Author {key} · Feed: {} new", feed.updates),
                format!("Author {key}"),
                "Author".into(),
            ]
            .into_iter()
            .find(|label| whole_field_fits(label, columns))
            .unwrap_or_default()
        } else if is_secondary {
            format!(
                "Pipsqueak / secondary author {} · Feed: {} new",
                feed.selected_author
                    .as_ref()
                    .or(feed.secondary_author.as_ref())
                    .map(String::as_str)
                    .map_or("unknown", |id| &id[..12]),
                feed.updates
            )
        } else if thread.is_some() {
            format!(
                "Pipsqueak / direct replies · max depth 1 · root {} · Feed: {} new",
                view.root_id.as_deref().map_or("unknown", |id| &id[..12]),
                feed.updates
            )
        } else if let Some(home) = &feed.home {
            let owner = &home.owner[..12];
            let list = home.list_id.as_deref().map_or("pending", |id| &id[..12]);
            [
                format!(
                    "Pipsqueak / home owner {owner} · {} authors · list {list}",
                    home.authors
                ),
                format!(
                    "home owner {owner} · {} authors · list {list}",
                    home.authors
                ),
                format!("Home · {} authors · list {list}", home.authors),
                "Home".into(),
            ]
            .into_iter()
            .find(|label| whole_field_fits(label, columns))
            .unwrap_or_default()
        } else if let Some(info) = &feed.offline {
            [
                format!(
                    "Pipsqueak / offline owner {} · saved unix {}",
                    &info.owner[..12],
                    info.saved_at
                ),
                format!("Offline · owner {}", &info.owner[..12]),
                "Offline".into(),
            ]
            .into_iter()
            .find(|label| whole_field_fits(label, columns))
            .unwrap_or_default()
        } else {
            "Pipsqueak / verified feed".into()
        },
    )];
    let interruption = feed
        .secondary
        .as_ref()
        .filter(|child| !child.continuity.is_empty());
    let editing = feed.editor.as_ref().is_some_and(Editor::active);
    let mut continuity = if feed.history.is_empty() && feed.history_gaps == 0 {
        if feed.secondary.is_some() && !feed.continuity.is_empty() {
            let detail = feed
                .continuity
                .strip_prefix("coverage unresolved · ")
                .unwrap_or(&feed.continuity);
            format!("coverage unresolved · primary live {detail}")
        } else {
            feed.continuity.clone()
        }
    } else {
        let history = if editing {
            feed.history
                .strip_suffix(" · h next page")
                .unwrap_or(&feed.history)
        } else {
            &feed.history
        };
        let mut parts = vec!["coverage unresolved".to_owned()];
        let detail = feed
            .continuity
            .strip_prefix("coverage unresolved · ")
            .unwrap_or(&feed.continuity);
        let (retry, source) = detail.split_once(" · last source ").unwrap_or((detail, ""));
        if feed.secondary.is_some() {
            parts.push(format!("primary history {history}"));
            parts.push(format!("gaps {}", feed.history_gaps));
            if !retry.is_empty() {
                parts.push(
                    retry
                        .strip_prefix("reconnect used ")
                        .map_or_else(|| retry.to_owned(), |n| format!("retry {n}")),
                );
            }
        } else {
            if !retry.is_empty() {
                parts.push(retry.to_owned());
            }
            parts.push(format!("history {history}"));
            let detail = format!("{} unresolved gaps", feed.history_gaps);
            let long = format!("{} · {detail}", parts.join(" · "));
            parts.push(if long.chars().count() < columns {
                detail
            } else {
                format!("gaps {}", feed.history_gaps)
            });
        }
        // Keep counts whole. Drop separators before dropping a field.
        let mut warning = parts.join(" · ");
        if interruption.is_none() && warning.chars().count() >= columns {
            // Drop the paging hint before losing a gap count or a live outcome.
            let compact = |parts: &[String]| parts.join(" ").replace(" · h next page", "");
            if is_secondary && retry.is_empty() {
                warning = warning.replace(" · ", " ");
            }
            if warning.chars().count() >= columns {
                warning = compact(&parts);
            }
            while parts.len() > 1 && warning.chars().count() >= columns {
                parts.pop();
                warning = compact(&parts);
            }
        } else if !source.is_empty() {
            warning.push_str(" · last source ");
            warning.push_str(source);
        }
        warning
    };
    if let Some(child) = interruption {
        continuity = interrupted_warning(&continuity, &child.continuity, columns.saturating_sub(1));
    }
    if view.pages.used || view.pages.total() > crate::pages::SIZE {
        if continuity.is_empty() {
            continuity = "coverage unresolved · older coverage unknown".into();
        } else {
            continuity.push_str(" · older coverage unknown");
        }
    }
    if let Some(home) = &feed.home {
        let mut fields = vec!["coverage unresolved".to_owned()];
        if feed.selected_author.is_some() {
            fields.push(
                if feed.author_ended {
                    "author ended"
                } else if feed.author_pending {
                    if feed.author_admitted {
                        "author pending"
                    } else {
                        "author attempt"
                    }
                } else {
                    "author EOSE"
                }
                .into(),
            );
        }
        if home.list_id.is_none() {
            fields.push("list pending".into());
        } else if home.authors == 0 {
            fields.push("empty list".into());
        } else {
            if !home.pending.is_empty() {
                fields.push(format!("pending {}", home.pending.len()));
            }
            if !feed.ended_sources.is_empty() {
                fields.push(format!("ended {}", feed.ended_sources.len()));
            }
            if home.deadline_seen && !home.pending.is_empty() {
                fields.push("expired".into());
            }
            if home.pending.is_empty()
                && feed.ended_sources.is_empty()
                && !(feed.selected_author.is_some() && feed.author_ended)
            {
                fields.push(
                    if feed.selected_author.is_some() {
                        "home EOSE"
                    } else {
                        "initial EOSE"
                    }
                    .into(),
                );
            }
            if !home.skipped.is_empty() {
                fields.push(format!("skipped {}", home.skipped.len()));
            }
        }
        if feed.pages.used
            || feed.pages.total() > crate::pages::SIZE
            || view.pages.used
            || view.pages.total() > crate::pages::SIZE
        {
            fields.push("older coverage unknown".into());
        }
        let width = columns.saturating_sub(1);
        continuity = fields.join(" · ");
        if continuity.chars().count() > width {
            continuity = fields.join(" ");
        }
        if continuity.chars().count() > width {
            fields[0] = "! unresolved".into();
            continuity = fields.join(" ");
        }
        if continuity.chars().count() > width && feed.selected_author.is_some() {
            fields = fields
                .into_iter()
                .map(|field| {
                    field
                        .replace("author ended", "author end")
                        .replace("author pending", "a pending")
                        .replace("author attempt", "a attempt")
                        .replace("author EOSE", "a EOSE")
                        .replace("skipped ", "skip ")
                })
                .collect();
            continuity = fields.join(" ");
        }
        while fields.len() > 1 && continuity.chars().count() > width {
            fields.pop();
            continuity = fields.join(" ");
        }
    }

    if let Some(info) = &feed.offline {
        let full = format!("coverage {} · gaps {}", info.coverage, info.gaps);
        continuity = if full.chars().count() < columns {
            full
        } else {
            format!("coverage {}", info.coverage)
        };
    }
    let footer = if continuity.is_empty() { 2 } else { 3 };
    let count = view.page.as_ref().map_or(0, |p| p.events.len());
    lines.push((
        false,
        format!(
            "{} notes  ·  {} new  ·  {}/{}{}",
            count,
            view.updates,
            if count == 0 { 0 } else { view.index() + 1 },
            count,
            view.page
                .as_ref()
                .and_then(|page| page.events.get(view.index()))
                .map_or_else(String::new, |event| format!(
                    " · selected {}",
                    &event.as_event().id[..12]
                ))
        ),
    ));
    if feed.home.is_some() || feed.offline.is_some() {
        let position = if count == 0 { 0 } else { view.index() + 1 };
        let selected = view
            .page
            .as_ref()
            .and_then(|page| page.events.get(view.index()))
            .map_or_else(String::new, |event| {
                format!(" · selected {}", &event.as_event().id[..12])
            });
        lines[1].1 = [
            format!(
                "{count} notes · {} new · {position}/{count}{selected}",
                view.updates
            ),
            format!("{position}/{count}{selected}"),
            format!("{position}/{count} · +{}", view.updates),
            format!("{position}/{count}"),
        ]
        .into_iter()
        .find(|label| whole_field_fits(label, columns))
        .unwrap_or_default();
    }
    if view.pages.used || view.pages.total() > crate::pages::SIZE {
        let retained = format!(
            " · retained {}-{} / {}",
            if count == 0 { 0 } else { view.pages.start + 1 },
            view.pages.start + count,
            view.pages.total()
        );
        if (feed.home.is_none() && feed.offline.is_none())
            || whole_field_fits(&format!("{}{retained}", lines[1].1), columns)
        {
            lines[1].1.push_str(&retained);
        }
    }
    if thread.is_none() && !feed.navigation_notice.is_empty() {
        let suffix = feed.navigation_notice.as_str();
        let chosen = [
            format!("{} · {suffix}", lines[1].1),
            format!(
                "{suffix} · selected {}",
                feed.selected.as_deref().map_or("none", |id| &id[..12])
            ),
            suffix.into(),
            suffix.split(" · ").next().unwrap_or("evicted").into(),
            "evicted".into(),
        ];
        if let Some(label) = chosen
            .into_iter()
            .find(|label| whole_field_fits(label, columns))
        {
            lines[1].1 = label;
        }
    }
    if let Some(notice) = view.thread_notice {
        use crate::thread::Notice;
        let (detail, brief) = match notice {
            Notice::MissingParent => ("Missing parent in these results", "Missing parent"),
            Notice::BoundedPage => ("Bounded page · parent unknown", "Bounded page"),
            Notice::BoundedView => ("Bounded view · 50 notes", "Bounded view"),
        };
        let status = &mut lines[1].1;
        if status.chars().count() + 3 + detail.chars().count() < columns {
            status.push_str(" · ");
            status.push_str(detail);
        } else if let Some(id) = &view.selected {
            let id = &id[..12];
            let updates = view.updates;
            let position = view.index() + 1;
            let choices = [
                format!("{count} notes {updates} new {position}/{count} selected {id} {brief}"),
                format!("{count} notes {updates} new {brief} · selected {id}"),
                format!("{position}/{count} {updates} new {brief} selected {id}"),
            ];
            if let Some(summary) = choices.into_iter().find(|s| s.chars().count() < columns) {
                *status = summary;
            }
        }
    }
    let body_rows = rows.saturating_sub(footer + 2);
    if let Some(page) = &view.page {
        // Keep the selected note visible. Wide feed cards add one preview row and a spacer.
        let slots = if view.full_note {
            1
        } else {
            if sidebar {
                ((body_rows + 3) / 5).max(1)
            } else {
                (body_rows / 3).max(1)
            }
        };
        let step = if sidebar { 5 } else { 3 };
        let selected_slot = view
            .viewport_row
            .map(|row| (row + step / 2) / step)
            .unwrap_or(slots - 1)
            .min(slots - 1);
        let start = view.index().saturating_sub(selected_slot);
        for (index, event) in page.events.iter().enumerate().skip(start).take(slots) {
            let event = event.as_event();
            let selected = index == view.index();
            let reply = view.root_id.as_ref().is_some_and(|root| root != &event.id);
            let role = if reply {
                let depth = view.depths.as_ref().map_or(1, |depths| depths[index]);
                format!(" · reply depth {depth}")
            } else if view.root_id.is_some() {
                " · root depth 0".into()
            } else {
                String::new()
            };
            let profile = feed
                .profile
                .as_ref()
                .filter(|profile| profile.author == event.pubkey)
                .map(|profile| {
                    if profile.unreadable {
                        " · profile metadata unreadable".to_owned()
                    } else {
                        profile
                            .name
                            .as_ref()
                            .map_or_else(String::new, |name| format!(" · {name}"))
                    }
                })
                .unwrap_or_default();
            let heading = note_heading(
                selected,
                &event.pubkey[..12],
                event.created_at,
                reading_columns.saturating_sub(1),
                &role,
                &profile,
            );
            lines.push((selected, heading));
            if view.full_note {
                let wrapped = view
                    .with_note(columns, |layout| {
                        layout.window(view.note_offset, body_rows.saturating_sub(1))
                    })
                    .unwrap_or_default();
                let indent = " ".repeat(view.content_indent(&event.id, columns));
                for line in wrapped {
                    lines.push((false, format!("{indent}{line}")));
                }
                continue;
            }
            let content = terminal_text(&event.content, 4096);
            let mut chars = content.chars().peekable();
            for _ in 0..if sidebar { 3 } else { 2 } {
                let mut line = String::from(if reply { "    " } else { "  " });
                let mut width = if reply { 4 } else { 2 };
                while let Some(ch) = chars.peek() {
                    let next = ch.width().unwrap_or(0);
                    if width + next > reading_columns.saturating_sub(1) {
                        break;
                    }
                    line.push(chars.next().expect("peeked character"));
                    width += next;
                }
                if chars.peek().is_some() && width >= reading_columns.saturating_sub(2) {
                    line.push('…');
                }
                if !editing && !line.trim().is_empty() {
                    let left = if sidebar { 20 } else { 0 };
                    let indent = if reply { 4 } else { 2 };
                    let end = unicode_width::UnicodeWidthStr::width(
                        clipped(&line, reading_columns.saturating_sub(1)).as_str(),
                    );
                    if end > indent {
                        hits.push(Hit {
                            row: lines.len(),
                            start: left + indent,
                            end: left + end,
                            id: event.id.clone(),
                        });
                    }
                }
                lines.push((false, line));
            }
            if sidebar {
                lines.push((false, String::new()));
            }
        }
        if page.events.is_empty() {
            let empty = if view.cached {
                "No notes to display."
            } else {
                "No cached notes."
            };
            lines.push((false, empty.into()));
        }
    }
    if let Some((preview, _)) = feed
        .editor
        .as_ref()
        .and_then(|e| e.lines(feed, (columns, rows)))
    {
        lines.truncate(2);
        lines.extend(preview.into_iter().map(|s| (false, s)));
    }
    hits.retain(|hit| hit.row < rows.saturating_sub(footer));
    lines.truncate(rows.saturating_sub(footer));
    while lines.len() < rows.saturating_sub(footer) {
        lines.push((false, String::new()));
    }
    if !continuity.is_empty() {
        lines.push((
            false,
            if columns >= 20 {
                continuity.clone()
            } else if let Some(info) = &feed.offline {
                format!("! {}", info.coverage)
            } else {
                "! unresolved".into()
            },
        ));
    }
    lines.push((
        false,
        if editing {
            "Editing unsigned reply".into()
        } else if let Some(info) = &feed.offline {
            if columns < 35 || rows < 7 {
                format!("stale g{}", info.gaps)
            } else {
                [
                    format!(
                        "stale · saved unix {} · {} · refresh unavailable",
                        info.saved_at, info.time_basis
                    ),
                    format!("stale · saved unix {} · {}", info.saved_at, info.time_basis),
                    format!("stale unix {} · {}", info.saved_at, info.time_basis),
                    format!("stale unix {}", info.saved_at),
                ]
                .into_iter()
                .find(|label| whole_field_fits(label, columns))
                .unwrap_or_default()
            }
        } else if feed.home.is_some()
            && !is_secondary
            && feed.thread.is_none()
            && (!feed.refresh_failure.is_empty() || feed.refresh_pending)
        {
            refresh_status(feed, columns, rows < footer)
        } else if is_secondary && feed.selected_author.is_some() {
            author_status(feed, view, columns, rows < footer)
        } else if columns < 35 || rows < 7 {
            let source_view = if feed.home.is_some() { feed } else { view };
            let notice = if source_view.retry_exhausted && feed.home.is_none() {
                "Retry limit"
            } else if !source_view.ended_sources.is_empty() {
                "Source ended"
            } else if feed.selected_author.is_some() {
                if feed.author_ended {
                    "Author ended"
                } else if feed.author_pending {
                    "Author pend"
                } else {
                    "Author EOSE"
                }
            } else if let Some(home) = &feed.home {
                if home.list_id.is_none() {
                    "List pending"
                } else if home.authors == 0 {
                    "Empty list"
                } else if !home.pending.is_empty() {
                    "Home pending"
                } else if !home.skipped.is_empty() {
                    "Rows skipped"
                } else {
                    "Initial EOSE"
                }
            } else {
                "Small screen"
            };
            if rows < footer && columns > notice.len() + " · q quit".chars().count() {
                format!("{notice} · q quit")
            } else {
                notice.into()
            }
        } else {
            format!("Status: {}", view.status)
        },
    ));
    lines.push((false, shortcuts(feed, view, columns.saturating_sub(1))));
    let mut out = String::from("\x1b[H\x1b[2J");
    use std::fmt::Write;
    for (row, (selected, text)) in lines.into_iter().take(rows).enumerate() {
        if sidebar && row >= 2 && row < rows.saturating_sub(footer) {
            let label = match row {
                2 => "FEEDS",
                4 if is_secondary => "g primary newest",
                4 if feed.home.is_some() => "g home newest",
                4 => "g newest",
                6 if is_secondary => "b back",
                6 if feed.secondary_author.is_some() => "a author",
                _ => "",
            };
            let _ = write!(
                out,
                "\x1b[{};1H{label:18}│ {}{}\x1b[0m",
                row + 1,
                if selected { "\x1b[7m" } else { "" },
                clipped(&text, reading_columns.saturating_sub(1))
            );
            continue;
        }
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
    Painted {
        bytes: out.into_bytes(),
        hits,
    }
}

#[derive(Default)]
struct Keys(u8);
impl Keys {
    fn escape(&mut self, view: &mut View) {
        if view.editor.as_mut().is_some_and(Editor::escape) {
            view.generation += 1;
            self.0 = 0;
            return;
        }
        if self.0 == 1 {
            if !view.leave_active_note() {
                view.back();
            }
            self.0 = 0;
        }
    }

    #[cfg(test)]
    fn consume(&mut self, bytes: &[u8], view: &mut View) -> bool {
        self.consume_sized(bytes, view, 80)
    }
    fn consume_sized(&mut self, bytes: &[u8], view: &mut View, columns: usize) -> bool {
        for bytes in bytes.chunks(256) {
            if self.consume_batch(bytes, view, columns) {
                return true;
            }
        }
        false
    }
    fn consume_batch(&mut self, bytes: &[u8], view: &mut View, columns: usize) -> bool {
        for &byte in bytes {
            if !matches!(byte, 3 | 4)
                && let Some(mut editor) = view.editor.take()
            {
                let was_active = editor.active();
                let handled = editor.key(view, byte, self.0 == 0);
                if handled || was_active != editor.active() {
                    view.generation += 1;
                }
                view.editor = Some(editor);
                if handled {
                    self.0 = 0;
                    continue;
                }
            }
            // Stop keys work even after incomplete/unknown escape sequences.
            if matches!(byte, b'q' | 3 | 4) {
                view.pending_scroll.clear();
                if let Some(child) = &mut view.thread {
                    child.pending_scroll.clear();
                }
                if let Some(child) = &mut view.secondary {
                    child.pending_scroll.clear();
                }
                return true;
            }
            if self.0 == 1 && !matches!(byte, b'[' | b'O') {
                self.escape(view);
            }
            if self.0 == 0 && matches!(byte, b'\r' | b'\n' | b't') {
                view.open_thread();
                continue;
            }
            if self.0 == 0 && byte == b'n' {
                view.open_replies(true);
                continue;
            }
            if self.0 == 0 && byte == b'b' {
                if !view.leave_active_note() {
                    view.back();
                }
                continue;
            }
            if self.0 == 0 && byte == b'r' {
                view.request_refresh();
                continue;
            }
            if self.0 == 0 && byte == b'u' {
                view.open_author();
                continue;
            }
            if self.0 == 0 && byte == b'a' {
                view.open_secondary();
                continue;
            }
            if self.0 == 0 && byte == b'h' {
                view.request_history();
                continue;
            }
            if self.0 == 0 && byte == b'g' {
                view.close_thread();
                view.close_secondary();
                view.newest_page();
                view.move_by(isize::MIN);
                view.note_offset = 0;
                view.pending_scroll.clear();
                view.updates = 0;
                view.navigation_notice.clear();
                continue;
            }
            let in_thread = view.thread.is_some();
            let in_child = in_thread || view.secondary.is_some();
            let active = if let Some(child) = &mut view.thread {
                child.as_mut()
            } else if let Some(child) = &mut view.secondary {
                child.as_mut()
            } else {
                &mut *view
            };
            let generation = active.generation;
            match (self.0, byte) {
                (0, 27) => self.0 = 1,
                (1, b'[' | b'O') => self.0 = 2,
                (2, b'A') => {
                    active.move_by(-1);
                    self.0 = 0;
                }
                (2, b'B') => {
                    active.move_by(1);
                    self.0 = 0;
                }
                (0, b'v') => {
                    active.full_note = !active.full_note;
                    active.note_offset = 0;
                    active.pending_scroll.clear();
                    active.generation += 1;
                }
                (0, b'J') if active.full_note => active.pending_scroll.push(1),
                (0, b'K') if active.full_note => active.pending_scroll.push(-1),
                (0, b'[') if !in_thread => active.page_by(true),
                (0, b']') if !in_thread => active.page_by(false),
                (0, b'j') => active.move_by(1),
                (0, b'k') => active.move_by(-1),
                _ => self.0 = 0,
            }
            if in_child && active.generation != generation {
                // The renderer tracks the outer view even while displaying a child.
                view.generation += 1;
            }
        }
        view.apply_scroll(columns);
        if let Some(child) = &mut view.thread {
            let generation = child.generation;
            child.apply_scroll(columns);
            if child.generation != generation {
                view.generation += 1;
            }
        }
        if let Some(child) = &mut view.secondary {
            let generation = child.generation;
            child.apply_scroll(columns);
            if child.generation != generation {
                view.generation += 1;
            }
        }
        false
    }
}

fn paint_input_frame(
    mouse: &mut mouse::Mouse,
    feed: &View,
    child: Option<&View>,
    size: (usize, usize),
) -> Painted {
    mouse.invalidate();
    paint(feed, child, size.0, size.1)
}

struct InputFrame<'a> {
    rendered: Option<((usize, usize), u64)>,
    pending: bool,
    hits: &'a [Hit],
}
fn consume_input(
    bytes: &[u8],
    keys: &mut Keys,
    mouse: &mut mouse::Mouse,
    view: &mut View,
    size: (usize, usize),
    frame: InputFrame<'_>,
) -> bool {
    let InputFrame {
        rendered,
        pending,
        hits,
    } = frame;
    let mut ordinary = Vec::with_capacity(bytes.len() + 3);
    for &byte in bytes {
        if matches!(byte, 3 | 4) {
            return keys.consume_sized(&[byte], view, size.0);
        }
        if view.editor.as_ref().is_some_and(Editor::raw_sequence) {
            if !ordinary.is_empty() {
                if keys.consume_sized(&ordinary, view, size.0) {
                    return true;
                }
                ordinary.clear();
            }
            mouse.cancel();
            if keys.consume_sized(&[byte], view, size.0) {
                return true;
            }
            continue;
        }
        if byte == 7 {
            if !ordinary.is_empty() {
                if keys.consume_sized(&ordinary, view, size.0) {
                    return true;
                }
                ordinary.clear();
            }
            mouse.cancel();
            if keys.consume_sized(&[byte], view, size.0) {
                return true;
            }
            continue;
        }
        if byte == 27 && mouse.idle() && !ordinary.is_empty() {
            if keys.consume_sized(&ordinary, view, size.0) {
                return true;
            }
            ordinary.clear();
        }
        if view.editor.as_ref().is_some_and(Editor::raw_sequence) {
            if !ordinary.is_empty() {
                if keys.consume_sized(&ordinary, view, size.0) {
                    return true;
                }
                ordinary.clear();
            }
            mouse.cancel();
            if keys.consume_sized(&[byte], view, size.0) {
                return true;
            }
            continue;
        }
        if byte == 27
            && let Some(editor) = &mut view.editor
            && !editor.active()
        {
            // A fresh Escape supersedes an old keyboard prefix. Actual pasted
            // bytes took the raw path above and must never be reset here.
            editor.mouse_report();
        }
        let stamp = (!pending
            && rendered == Some((size, view.generation))
            && view.editor.as_ref().is_none_or(Editor::permits_mouse))
        .then_some(mouse::Stamp {
            size,
            generation: view.generation,
        });
        let input = mouse.feed(byte, stamp);
        if mouse.take_report_start() {
            keys.0 = 0;
            if let Some(editor) = &mut view.editor {
                editor.mouse_report();
            }
        }
        match input {
            mouse::Input::Byte(byte) => ordinary.push(byte),
            mouse::Input::Keys(bytes) => {
                if bytes == [27] {
                    if !ordinary.is_empty() {
                        if keys.consume_sized(&ordinary, view, size.0) {
                            return true;
                        }
                        ordinary.clear();
                    }
                    if keys.consume_sized(&bytes, view, size.0) {
                        return true;
                    }
                    keys.escape(view);
                } else {
                    ordinary.extend(bytes);
                }
            }
            mouse::Input::Pending => {}
            mouse::Input::Press { column, row } => {
                if !ordinary.is_empty() {
                    if keys.consume_sized(&ordinary, view, size.0) {
                        return true;
                    }
                    ordinary.clear();
                }
                if rendered != Some((size, view.generation)) {
                    continue;
                }
                if let Some(hit) = hits
                    .iter()
                    .find(|hit| hit.row == row && (hit.start..hit.end).contains(&column))
                {
                    let child = view.thread.is_some() || view.secondary.is_some();
                    let active = if let Some(child) = &mut view.thread {
                        child.as_mut()
                    } else if let Some(child) = &mut view.secondary {
                        child.as_mut()
                    } else {
                        &mut *view
                    };
                    let generation = active.generation;
                    if let Some(index) = active.page.as_ref().and_then(|page| {
                        page.events
                            .iter()
                            .position(|event| event.as_event().id == hit.id)
                    }) {
                        active.move_by(index as isize - active.index() as isize);
                    }
                    if child && active.generation != generation {
                        view.generation += 1;
                    }
                }
            }
        }
    }
    keys.consume_sized(&ordinary, view, size.0)
}

async fn interact(
    terminal: &impl TerminalIo,
    projection: &Projection,
    signals: &mut Signals,
) -> Result<()> {
    let mut keys = Keys::default();
    let mut mouse = mouse::Mouse::default();
    let mut hits = Vec::new();
    let mut read_last = false;
    let mut bytes = [0; 256];
    let mut tick = tokio::time::interval(Duration::from_millis(50));
    tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut rendered = None;
    // Tag the concrete cache frame, never infer readiness from a prior draw.
    let mut enter = b"\x1b[?1049h\x1b[?25l\x1b[?7l\x1b[?1000h\x1b[?1006h".to_vec();
    if projection.view.borrow().editor.is_some() {
        enter.extend_from_slice(b"\x1b[?2004h");
    }
    let mut pending = Some((enter, false));
    loop {
        {
            let write = async {
                if let Some((frame, _)) = &pending {
                    terminal.write(frame).await
                } else {
                    std::future::pending().await
                }
            };
            tokio::pin!(write);
            // Never cancel a partially written frame for updates. Coalesce in View.
            loop {
                let sender = projection.view.borrow().commands.clone();
                let ui_sender = projection.view.borrow().ui_sender.clone();
                // One command per byte, plus a pending Escape before the first byte.
                let available = sender
                    .as_ref()
                    .map_or(bytes.len(), |tx| {
                        tx.capacity().saturating_sub(1).min(bytes.len())
                    })
                    .min(ui_sender.as_ref().map_or(bytes.len(), |tx| {
                        tx.capacity().saturating_sub(1).min(bytes.len())
                    }));
                // A yield returns to the executor, but ready input can win the
                // biased select again. Give other branches a turn after each read.
                let read_first = !std::mem::take(&mut read_last);
                tokio::select! {
                    biased;
                    n = terminal.read(&mut bytes[..available]), if read_first && available > 0 => {
                        let n = n?;
                        if n == 0 { return Ok(()); }
                        let size = terminal.size()?;
                        projection.view.borrow_mut().viewport_size=size;
                        // Confirm only after the exact review frame drained.
                        // A resize or coalesced input needs another confirmation.
                        if bytes[..n] == [25] && pending.is_none() && mouse.idle() {
                            let mut view = projection.view.borrow_mut();
                            if rendered == Some((size, view.generation))
                                && let Some(mut editor) = view.editor.take()
                            {
                                let approved = editor.approve(&view, size);
                                view.editor = Some(editor);
                                if approved { return Ok(()); }
                            }
                        }
                        if consume_input(&bytes[..n], &mut keys, &mut mouse, &mut projection.view.borrow_mut(), size, InputFrame { rendered, pending: pending.is_some(), hits: &hits }) {
                            return Ok(());
                        }
                        read_last = true;
                        tokio::task::yield_now().await;
                    }
                    _ = signals.interrupt.recv() => return Ok(()),
                    _ = signals.terminate.recv() => return Ok(()),
                    _ = signals.hangup.recv() => return Ok(()),
                    result = async {
                        if let Some(tx) = &sender && tx.capacity() < 2 { drop(tx.reserve_many(2).await?); }
                        if let Some(tx) = &ui_sender && tx.capacity() < 2 { drop(tx.reserve_many(2).await?); }
                        Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
                    }, if available == 0 => { result?; }
                    result = &mut write => { result?; break; }
                    _ = tick.tick() => {
                        // Let a buffered arrow continuation follow Escape before
                        // treating it as a standalone key. Resize still runs.
                        if read_first && sender.as_ref().is_none_or(|tx| tx.capacity() > 0) && ui_sender.as_ref().is_none_or(|tx| tx.capacity() > 0) {
                            let editing = projection.view.borrow().editor.as_ref().is_some_and(Editor::active);
                            let prefix = mouse.expire(editing);
                            if !prefix.is_empty() && keys.consume_sized(&prefix, &mut projection.view.borrow_mut(), terminal.size()?.0) {
                                return Ok(());
                            }
                            keys.escape(&mut projection.view.borrow_mut());
                        }
                        if pending.is_none() { break; }
                    },
                    _ = projection.changed.notified(), if pending.is_none() => break,
                    () = std::future::ready(()), if !read_first => {},
                }
            }
        }
        {
            if pending.take().is_some_and(|(_, cache_frame)| cache_frame) {
                projection.view.borrow_mut().cached = true;
                projection.cache_ready.notify_one();
            }
            let size = terminal.size()?;
            projection.view.borrow_mut().viewport_size = size;
            projection.view.borrow_mut().refresh_home_deadline();
            let generation = projection.view.borrow().generation;
            if projection.view.borrow().page.is_some() && rendered != Some((size, generation)) {
                let view = projection.view.borrow();
                if !view.cached && (view.thread.is_some() || view.secondary.is_some()) {
                    // Early input may select a thread before terminal entry completes.
                    // Paint the feed first, then redraw the selection without another key.
                    let painted = paint_input_frame(&mut mouse, &view, None, size);
                    hits = painted.hits;
                    pending = Some((painted.bytes, true));
                    rendered = None;
                } else {
                    let painted = paint_input_frame(&mut mouse, &view, view.active_child(), size);
                    hits = painted.hits;
                    pending = Some((painted.bytes, !view.cached));
                    rendered = Some((size, generation));
                }
            }
        }
    }
}

pub(crate) async fn run_offline(mut loaded: crate::offline::Loaded) -> Result<()> {
    loaded.check_unchanged()?;
    let page = loaded.page()?;
    let projection = Projection::default();
    {
        let mut view = projection.view.borrow_mut();
        view.offline = Some(loaded.info.clone());
        view.retained_timeline(&page);
        view.status = format!(
            "Offline · refresh unavailable · saved-time basis: {}",
            loaded.info.time_basis
        );
        view.continuity = "coverage unresolved".into();
    }
    loaded.check_unchanged()?;
    let mut signals = Signals::open()?;
    let mut terminal = Terminal::open(&signals)?;
    // No Config, SDK owner, relay pool, command sender or persistence path.
    let result = interact(&terminal, &projection, &mut signals).await;
    let restored = terminal.restore().await;
    result?;
    restored
}

/// Open a raw alternate-screen feed. Cache must already have passed `load_cache`.
/// Reuses the headless runtime's verified ingestion, driver ownership and shutdown.
/// Frames coalesce; terminal writes never block the runtime. Exit drains for 200 ms.
pub async fn run_tui(mut config: Config, store: EventStore) -> Result<()> {
    if config.home() && !config.tui() {
        return Err("finite home has no terminal view".into());
    }
    if config.preview() {
        return Err("follow-list preview has no terminal view".into());
    }
    let store = if config.home() {
        crate::fresh_store()?
    } else {
        store
    };
    let store = crate::Recovered::start(&config, store)?;
    let mut signals = Signals::open()?;
    let mut terminal = Terminal::open(&signals)?;
    let mut projection = Projection::default();
    terminal.paste = config.draft.is_some();
    let home_deadline = config.home().then(|| Instant::now() + config.timeout);
    let (ui_tx, ui_rx) = tokio::sync::mpsc::channel(256);
    let mut deferred_ui = None;
    {
        let mut view = projection.view.borrow_mut();
        view.editor = config.draft.take().map(Editor::new);
        if config.home() {
            deferred_ui = Some(ui_tx);
        } else {
            view.ui_sender = Some(ui_tx);
        }
        view.author_timeout = config.timeout;
        view.secondary_author = config.secondary.clone();
        view.manual_history = config.manual_history;
    }
    *projection.ui_commands.borrow_mut() = Some(ui_rx);
    let (commands_tx, commands_rx) = tokio::sync::mpsc::channel(256);
    let mut deferred_threads = None;
    if config.home() {
        deferred_threads = Some(commands_tx);
    } else {
        projection.view.borrow_mut().commands = Some(commands_tx);
    }
    *projection.commands.borrow_mut() = Some(commands_rx);
    projection.view.borrow_mut().status = match config.mode {
        crate::ReadMode::Loopback => "Cache verified · connecting after first frame",
        crate::ReadMode::Public => "Public read · connecting after first frame",
    }
    .into();
    if let Some(deadline) = home_deadline {
        projection.timeline(&store.store.timeline(
            &config.filter(1, 50),
            applecider::streams::Capacity::new(50)?,
        ))?;
        let mut view = projection.view.borrow_mut();
        view.home = Some(HomeContext {
            selection: None,
            sources: config.relays.iter().cloned().collect(),
            owner: config.author.clone(),
            list_id: None,
            authors: 0,
            pending: BTreeSet::new(),
            list_sources: BTreeMap::new(),
            skipped: BTreeSet::new(),
            deadline,
            deadline_seen: false,
        });
        view.status = "Resolving home list after first frame".into();
        view.continuity = "coverage unresolved".into();
    }
    let (stop_tx, stop_rx) = oneshot::channel::<Result<()>>();
    let (_, close_rx) = oneshot::channel();
    let mut output = projection.clone();
    let checkpoint = config.checkpoint_out.clone();
    let runtime = async {
        let stopped = std::cell::Cell::new(false);
        let stop = async {
            let result = stop_rx.await?;
            if result.is_ok() {
                stopped.set(true);
            }
            result
        };
        tokio::pin!(stop);
        if let Some(deadline) = home_deadline {
            tokio::select! {biased;
                result=&mut stop=>{result?;return Ok(store);}
                result=tokio::time::timeout_at(deadline,projection.cache_ready.notified())=>{
                    result.map_err(|_|"home startup deadline elapsed before first frame")?;
                }
            }
            let selection =
                crate::follows::resolve_before(&config, &mut output, &mut stop, deadline).await;
            if stopped.get() {
                return Ok(store);
            }
            let selected = selection.map_err(|error| {
                let view = projection.view.borrow();
                let sources = view
                    .home
                    .as_ref()
                    .map(|home| {
                        home.list_sources
                            .iter()
                            .map(|(index, end)| format!("source {index}: {end}"))
                            .collect::<Vec<_>>()
                            .join("; ")
                    })
                    .unwrap_or_default();
                format!(
                    "home list resolution failed: {error}; {}; {sources}",
                    view.status
                )
            })?;
            {
                let mut view = projection.view.borrow_mut();
                let home = view.home.as_mut().ok_or("missing home context")?;
                home.selection = Some(crate::refresh::Current::from_selection(&selected));
                home.list_id = Some(selected.event_id);
                home.authors = selected.authors.len();
                home.pending = if selected.authors.is_empty() {
                    BTreeSet::new()
                } else {
                    config.relays.iter().cloned().collect()
                };
                view.status = if selected.authors.is_empty() {
                    "Empty selected list · no note requests"
                } else {
                    "Selected list verified · awaiting first feed frame"
                }
                .into();
                view.cached = false;
                view.generation += 1;
            }
            projection.changed.notify_one();
            config.home_authors = Some(selected.authors);
            config.home_deadline = Some(selected.deadline);
            let mut view = projection.view.borrow_mut();
            view.ui_sender = deferred_ui.take();
            view.commands = deferred_threads.take();
        }
        crate::run_inner(config, store, &mut output, &mut stop, close_rx, async {
            projection.cache_ready.notified().await;
            Ok(())
        })
        .await
    };
    let ui = async {
        let result = interact(&terminal, &projection, &mut signals).await;
        projection.view.borrow_mut().retire_thread();
        projection.view.borrow_mut().retire_secondary();
        let _ = stop_tx.send(result);
    };
    tokio::pin!(runtime);
    let runtime = tokio::select! {
        result = &mut runtime => result,
        () = ui => runtime.await,
    };
    // SDK and pool owners have settled before restoring terminal state.
    let restored = terminal.restore().await;
    let store = runtime?;
    restored?;
    crate::save_checkpoint(checkpoint, store).await?;
    if let Some(editor) = projection.view.borrow_mut().editor.take() {
        editor.finish()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    mod mouse_parser {
        include!("mouse_tests.rs");
    }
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

    const AUTHOR: &str = "79be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798";

    #[test]
    fn social_feed_sidebar_boundary_preserves_selected_identity() {
        let events = notes();
        let mut view = View::default();
        view.timeline(&page(&events));
        let mut keys = Keys::default();
        assert!(!keys.consume(b"j", &mut view));
        let selected = view.selected.clone();
        for (columns, rows, sidebar) in [
            (119, 28, false),
            (120, 11, false),
            (120, 12, true),
            (120, 28, true),
            (63, 28, false),
            (13, 8, false),
        ] {
            let output = String::from_utf8(frame(&view, columns, rows)).unwrap();
            assert_eq!(output.contains("FEEDS"), sidebar, "{columns}x{rows}");
            assert_eq!(view.selected, selected, "resize changed the selected ID");
            assert!(output.contains("q"), "quit affordance missing");
        }
    }

    #[test]
    fn social_feed_pane_style_and_secondary_newest_scope() {
        let primary = notes();
        let secondary = notes();
        let primary_page = page(&primary);
        let newest = primary_page.events[0].as_event().id.clone();
        let mut feed = View::default();
        feed.timeline(&primary_page);
        feed.profile = Some(ProfileLabel {
            author: primary[0].as_event().pubkey.clone(),
            name: Some("PRIMARY_PROFILE_ONLY".into()),
            unreadable: false,
        });
        let mut child = View::default();
        child.timeline(&page(&secondary));
        feed.secondary = Some(Box::new(child));
        let text = String::from_utf8(frame(&feed, 120, 28)).unwrap();
        assert!(text.contains("g primary newest"));
        assert!(text.contains("b back"));
        assert!(!text.contains("PRIMARY_PROFILE_ONLY"));
        let row = text
            .split("\x1b[3;1H")
            .nth(1)
            .unwrap()
            .split("\x1b[0m")
            .next()
            .unwrap();
        assert!(row.starts_with("FEEDS             │ \x1b[7m> by "));
        assert!(row.contains(&secondary[0].as_event().pubkey[..12]));
        Keys::default().consume(b"g", &mut feed);
        assert!(feed.secondary.is_none());
        assert_eq!(feed.selected.as_ref(), Some(&newest));
        assert!(
            String::from_utf8(frame(&feed, 120, 28))
                .unwrap()
                .contains("PRIMARY_PROFILE_ONLY")
        );
        feed.full_note = true;
        assert!(
            !String::from_utf8(frame(&feed, 120, 28))
                .unwrap()
                .contains("FEEDS")
        );
    }

    #[test]
    fn social_feed_partial_card_preserves_metadata_and_body() {
        let all = [notes(), notes()].concat();
        let timeline = page(&all);
        for (rows, index, visible) in [(12, 1, 2), (28, 4, 5), (16, 1, 2)] {
            let mut view = View::default();
            view.timeline(&timeline);
            view.continuity = "coverage unresolved".into();
            view.move_by(index);
            let selected = view.selected.clone();
            let text = String::from_utf8(frame(&view, 120, rows)).unwrap();
            assert_eq!(text.matches("unix ").count(), visible, "{rows} rows");
            let heading_row = 2 + 5 * (visible - 1);
            let heading = text
                .split(&format!("\x1b[{};1H", heading_row + 1))
                .nth(1)
                .unwrap();
            assert!(heading.starts_with("                  │ \x1b[7m> by "));
            let body = text
                .split(&format!("\x1b[{};1H", heading_row + 2))
                .nth(1)
                .unwrap();
            assert!(body.starts_with("                  │   Readable note "));
            assert!(text.contains("coverage unresolved"));
            assert_eq!(view.selected, selected);
        }
    }

    #[test]
    fn social_feed_idle_draft_configuration_keeps_pane_until_editing() {
        let mut view = View {
            cached: true,
            editor: Some(draft_editor()),
            ..Default::default()
        };
        view.timeline(&page(&notes()));
        let selected = view.selected.clone();
        assert!(
            String::from_utf8(frame(&view, 120, 28))
                .unwrap()
                .contains("FEEDS")
        );
        let mut keys = Keys::default();
        keys.consume(b"c", &mut view);
        let editing = String::from_utf8(frame(&view, 120, 28)).unwrap();
        assert!(editing.contains("Esc cancel · Ctrl-C quit"));
        assert!(!editing.contains("FEEDS"));
        keys.consume(b"\x07", &mut view);
        assert!(
            String::from_utf8(frame(&view, 120, 28))
                .unwrap()
                .contains("FEEDS")
        );
        assert_eq!(view.selected, selected);
    }

    include!("home_refresh_tests.rs");
    fn refresh_selection(notes: &[VerifiedEvent], deadline: Instant) -> crate::follows::Selection {
        crate::follows::Selection {
            authors: notes
                .iter()
                .map(|n| n.as_event().pubkey.clone())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect(),
            event_id: "ab".repeat(32),
            created_at: 100,
            source_indices: vec![1],
            deadline,
        }
    }
    #[test]
    fn home_refresh_requires_primary_and_blocks_duplicate_or_child_commands() {
        let all = notes();
        let (tx, mut rx) = tokio::sync::mpsc::channel(256);
        let mut view = home_for_author(&all);
        view.ui_sender = Some(tx);
        Keys::default().consume(b"rrrun", &mut view);
        assert!(matches!(
            rx.try_recv().unwrap(),
            crate::ui_command::Command::Refresh { .. }
        ));
        assert!(rx.try_recv().is_err());
        assert!(view.secondary.is_none() && view.thread.is_none());
        assert!(view.refresh_pending);
        for disabled in [
            View::default(),
            View {
                full_note: true,
                ..home_for_author(&all)
            },
            View {
                thread: Some(Box::default()),
                ..home_for_author(&all)
            },
        ] {
            let mut disabled = disabled;
            disabled.request_refresh();
            assert!(!disabled.refresh_pending);
        }
    }
    #[test]
    fn home_refresh_first_committed_frame_filters_membership_and_rebases_fallback() {
        let a = notes();
        let b = notes();
        let mut projection = Projection::default();
        *projection.view.borrow_mut() = home_for_author(&[a[3].clone(), b[2].clone()]);
        projection.view.borrow_mut().selected = Some(a[3].as_event().id.clone());
        projection.view.borrow_mut().rebase_selection();
        projection.view.borrow_mut().request_refresh();
        projection
            .refresh_update(crate::refresh::Update::Committed(
                1,
                refresh_selection(&b, Instant::now() + Duration::from_secs(1)),
                true,
                true,
                None,
            ))
            .unwrap();
        {
            let view = projection.view.borrow();
            assert_eq!(view.selected.as_deref(), Some(b[2].as_event().id.as_str()));
            assert_eq!(view.page.as_ref().unwrap().events.len(), 1);
            assert!(
                view.page
                    .as_ref()
                    .unwrap()
                    .events
                    .iter()
                    .all(|n| n.as_event().pubkey == b[0].as_event().pubkey)
            );
        }
        projection
            .refresh_update(crate::refresh::Update::Ready)
            .unwrap();
        // Re-adding the departed author cannot reclaim the chosen fallback.
        projection.view.borrow_mut().request_refresh();
        projection
            .refresh_update(crate::refresh::Update::Committed(
                2,
                refresh_selection(
                    &[a[3].clone(), b[2].clone()],
                    Instant::now() + Duration::from_secs(1),
                ),
                true,
                false,
                None,
            ))
            .unwrap();
        projection
            .timeline(&page(&[a[3].clone(), b[2].clone()]))
            .unwrap();
        assert_eq!(
            projection.view.borrow().selected.as_deref(),
            Some(b[2].as_event().id.as_str())
        );
        projection.view.borrow_mut().request_refresh();
        projection
            .refresh_update(crate::refresh::Update::Committed(
                3,
                refresh_selection(&[], Instant::now() + Duration::from_secs(1)),
                true,
                true,
                None,
            ))
            .unwrap();
        assert!(projection.view.borrow().selected.is_none());
        assert!(
            projection
                .view
                .borrow()
                .page
                .as_ref()
                .unwrap()
                .events
                .is_empty()
        );
        projection
            .refresh_update(crate::refresh::Update::Ready)
            .unwrap();
        assert!(!projection.view.borrow().refresh_pending);
        assert!(
            projection
                .view
                .borrow()
                .status
                .starts_with("Empty selected list")
        );
        projection.view.borrow_mut().request_refresh();
        assert!(
            projection.view.borrow().refresh_pending,
            "settled empty home cannot refresh"
        );
    }
    #[test]
    fn home_refresh_failure_is_durable_without_hiding_active_source_or_author() {
        let all = notes();
        let mut projection = Projection::default();
        *projection.view.borrow_mut() = home_for_author(&all);
        projection.view.borrow_mut().request_refresh();
        projection
            .refresh_update(crate::refresh::Update::Failed(
                1,
                "Refresh failed: explicit refusal".into(),
            ))
            .unwrap();
        projection
            .emit(json!({"type":"live","relay":"ws://127.0.0.1:1","end":"eose"}))
            .unwrap();
        assert!(
            String::from_utf8(frame(&projection.view.borrow(), 120, 28))
                .unwrap()
                .contains("Refresh failed")
        );
        projection.view.borrow_mut().open_author();
        assert!(
            String::from_utf8(frame(&projection.view.borrow(), 32, 10))
                .unwrap()
                .contains("Author")
        );
        projection.view.borrow_mut().close_secondary();
        projection
            .view
            .borrow_mut()
            .ended_sources
            .insert("ws://127.0.0.1:1".into());
        let text = String::from_utf8(frame(&projection.view.borrow(), 20, 8)).unwrap();
        assert!(text.contains("Source ended"));
        assert!(!projection.view.borrow().refresh_failure.is_empty());
        assert!(
            String::from_utf8(frame(&projection.view.borrow(), 120, 28))
                .unwrap()
                .contains("Refresh failed")
        );
    }
    #[test]
    fn home_refresh_stale_acceptance_is_rejected_before_transport_commit() {
        let all = notes();
        let projection = Projection::default();
        *projection.view.borrow_mut() = home_for_author(&all);
        projection.view.borrow_mut().request_refresh();
        assert!(projection.refresh_accepts(1));
        assert!(!projection.refresh_accepts(0));
        projection.view.borrow_mut().refresh_pending = false;
        assert!(!projection.refresh_accepts(1));
    }
    fn home_for_author(notes: &[VerifiedEvent]) -> View {
        let mut view = View {
            author_timeout: Duration::from_secs(1),
            ..Default::default()
        };
        view.home = Some(HomeContext {
            selection: None,
            sources: BTreeSet::new(),
            owner: notes[0].as_event().pubkey.clone(),
            list_id: Some(notes[0].as_event().id.clone()),
            authors: 1,
            pending: BTreeSet::new(),
            list_sources: BTreeMap::new(),
            skipped: BTreeSet::new(),
            deadline: Instant::now() + Duration::from_secs(1),
            deadline_seen: false,
        });
        view.retained_timeline(&page(notes));
        view
    }
    #[test]
    fn author_detour_discloses_canonical_primary_eviction_fallback() {
        let rows = page(&notes()).events;
        for (retained, expected) in [
            (&rows[2..], Some(&rows[2])),
            (&rows[..1], Some(&rows[0])),
            (&rows[..0], None),
        ] {
            let mut view = home_for_author(&rows);
            view.move_by(1);
            let old = view.selected.clone();
            view.open_author();
            view.retained_timeline(&page(retained));
            assert_eq!(
                view.selected.as_deref(),
                expected.map(|event| event.as_event().id.as_str())
            );
            assert_eq!(
                view.secondary.as_ref().unwrap().selected,
                old,
                "child movement must remain independent"
            );
            view.close_secondary();
            let wide = String::from_utf8(frame(&view, 120, 28)).unwrap();
            assert!(wide.contains("selection evicted"));
            let tiny = String::from_utf8(frame(&view, 13, 8)).unwrap();
            assert!(tiny.contains("evicted") && tiny.contains("q quit"));
            Keys::default().consume(b"g", &mut view);
            assert!(view.navigation_notice.is_empty());
        }
    }
    #[test]
    fn author_detour_pins_home_anchor_and_shows_retained_range_without_paging() {
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("../dev/fixtures/home.json")).unwrap();
        let mut store = EventStore::new();
        for row in fixture["notes"].as_array().unwrap() {
            store.insert(
                VerifiedEvent::try_from(
                    serde_json::from_value::<applecider::event::Event>(row.clone()).unwrap(),
                )
                .unwrap(),
                None,
                u64::MAX,
            );
        }
        let mut view = home_for_author(&page(&notes()).events);
        let initial = store.timeline(&Filter::default(), Capacity::new(65536).unwrap());
        assert_eq!(initial.events.len(), 65);
        view.retained_timeline(&initial);
        let anchor = view.page.as_ref().unwrap().events[0].as_event().id.clone();
        view.open_author();
        for key in ["during", "after"] {
            store.insert(
                VerifiedEvent::try_from(
                    serde_json::from_value::<applecider::event::Event>(fixture[key].clone())
                        .unwrap(),
                )
                .unwrap(),
                None,
                u64::MAX,
            );
        }
        view.retained_timeline(&store.timeline(&Filter::default(), Capacity::new(65536).unwrap()));
        assert!(!view.pages.used);
        assert_eq!(view.page.as_ref().unwrap().events[0].as_event().id, anchor);
        view.close_secondary();
        let wide = String::from_utf8(frame(&view, 120, 28)).unwrap();
        assert!(wide.contains("retained 3-52 / 67"), "{wide}");
    }

    #[test]
    fn author_source_outcome_survives_primary_updates_and_nested_view() {
        let rows = notes();
        let mut projection = Projection::default();
        *projection.view.borrow_mut() = home_for_author(&rows);
        projection.view.borrow_mut().open_author();
        let generation = projection.view.borrow().secondary_generation;
        projection
            .author_update(crate::author::Update::Ended(
                generation,
                "Author source closed".into(),
            ))
            .unwrap();
        projection.view.borrow_mut().status = "unrelated healthy primary eose".into();
        projection
            .view
            .borrow_mut()
            .home
            .as_mut()
            .unwrap()
            .skipped
            .insert("first source".into());
        Keys::default().consume(b"ua", &mut projection.view.borrow_mut());
        projection.view.borrow_mut().open_replies(true);
        for (cols, lines) in [(120, 28), (80, 24), (56, 24), (32, 10), (13, 8)] {
            let view = projection.view.borrow();
            let text = String::from_utf8(frame(&view, cols, lines)).unwrap();
            assert!(
                text.contains(if cols == 13 {
                    "Author ended"
                } else if cols == 32 {
                    "author end"
                } else {
                    "author ended"
                }),
                "{text}"
            );
            assert!(text.contains("q quit"));
            if cols == 32 {
                assert!(text.contains("skip 1"), "{text}");
            }
            assert!(
                text.contains(if matches!(cols, 13 | 32) {
                    "! unresolved"
                } else {
                    "coverage unresolved"
                }),
                "{text}"
            );
        }
    }
    #[tokio::test(start_paused = true)]
    async fn author_retirement_waits_past_keepalive_and_bounds_stalls() {
        use applecider::transport::ConnectionState;
        use futures::StreamExt;
        let states = futures::stream::iter([
            ConnectionState::Open,
            ConnectionState::KeepingAlive {
                until: Instant::now(),
            },
            ConnectionState::Open,
            ConnectionState::Dormant,
        ]);
        crate::author::retirement_trial(states.boxed())
            .await
            .unwrap();
        let stalled = futures::stream::iter([ConnectionState::KeepingAlive {
            until: Instant::now(),
        }])
        .chain(futures::stream::pending());
        let error = crate::author::retirement_trial(stalled.boxed())
            .await
            .unwrap_err();
        assert_eq!(
            error.to_string(),
            "author demand retirement timed out after 500 ms"
        );
        crate::author::retirement_trial(futures::stream::iter([ConnectionState::Stopped]).boxed())
            .await
            .unwrap();
    }
    #[tokio::test]
    async fn author_blocked_delivery_is_cancellable() {
        tokio::time::timeout(Duration::from_secs(1), crate::author::blocked_send_trial())
            .await
            .unwrap();
    }

    fn selected_frame_row(view: &View, columns: usize, rows: usize) -> usize {
        let bytes = String::from_utf8(frame(view, columns, rows)).unwrap();
        let marker = bytes.find("> by ").expect("selected heading");
        let cursor = bytes[..marker].rsplit("\x1b[").nth(1).unwrap();
        cursor.split(';').next().unwrap().parse::<usize>().unwrap() - 1
    }
    #[test]
    fn author_return_keeps_selected_row_after_intervening_insertion_and_resize() {
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("../dev/fixtures/home.json")).unwrap();
        let find = |text: &str| {
            let row = fixture["notes"]
                .as_array()
                .unwrap()
                .iter()
                .find(|event| event["content"] == text)
                .unwrap();
            VerifiedEvent::try_from(
                serde_json::from_value::<applecider::event::Event>(row.clone()).unwrap(),
            )
            .unwrap()
        };
        let a = find("HB033");
        let b = find("HB035");
        let c = find("HB031");
        let inserted = find("HB034");
        let mut view = home_for_author(&[a.clone(), b.clone(), c.clone()]);
        view.viewport_size = (80, 24);
        view.move_by(1);
        assert_eq!(view.selected.as_deref(), Some(b.as_event().id.as_str()));
        let before = selected_frame_row(&view, 80, 24);
        assert_eq!(before, 5);
        view.open_author();
        view.viewport_size = (120, 28);
        view.retained_timeline(&page(&[a, b.clone(), c, inserted]));
        view.viewport_size = (80, 24);
        view.close_secondary();
        assert_eq!(view.selected.as_deref(), Some(b.as_event().id.as_str()));
        assert_eq!(selected_frame_row(&view, 80, 24), before);
    }
    #[test]
    fn author_hidden_selection_resurrection_and_final_fallback_use_departure_key() {
        let rows = page(&notes()).events;
        let a = rows[0].clone();
        let b = rows[1].clone();
        let c = rows[3].clone();
        let nearer = rows[2].clone();
        let mut view = home_for_author(&[a.clone(), b.clone(), c.clone()]);
        view.move_by(1);
        view.open_author();
        view.retained_timeline(&page(&[a.clone(), c.clone()]));
        view.retained_timeline(&page(&[a.clone(), b.clone(), c.clone()]));
        view.close_secondary();
        assert_eq!(view.selected.as_deref(), Some(b.as_event().id.as_str()));
        assert!(view.navigation_notice.is_empty());
        view.open_author();
        view.retained_timeline(&page(&[a.clone(), c.clone()]));
        view.retained_timeline(&page(&[a, c, nearer.clone()]));
        let hidden = String::from_utf8(frame(&view, 120, 28)).unwrap();
        assert!(
            !hidden.contains("selection evicted"),
            "primary fallback notice leaked into author view"
        );
        view.close_secondary();
        assert_eq!(
            view.selected.as_deref(),
            Some(nearer.as_event().id.as_str())
        );
        assert!(view.navigation_notice.contains("nearest older"));
    }
    #[tokio::test]
    async fn author_admission_and_withdrawal_compete_for_one_state() {
        crate::author::cancellation_competes_with_admission().await;
        crate::author::prior_cleanup_error_survives_replacement(notes()[0].clone()).await;
    }

    #[tokio::test]
    async fn author_thread_cannot_reopen_an_ended_home_session() {
        use applecider::relay::{ReadRelayFactory, RelayPool};
        use futures::{SinkExt, StreamExt};
        use tokio_tungstenite::{accept_async, tungstenite::Message};
        for bound in [true, false] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("ws://{}", listener.local_addr().unwrap());
            let (closed, closed_rx) = tokio::sync::oneshot::channel();
            let peer = tokio::spawn(async move {
                let (socket, _) = listener.accept().await.unwrap();
                let mut socket = accept_async(socket).await.unwrap();
                let first: serde_json::Value =
                    serde_json::from_str(socket.next().await.unwrap().unwrap().to_text().unwrap())
                        .unwrap();
                assert_eq!(first[0], "REQ");
                socket.close(None).await.unwrap();
                while let Some(Ok(message)) = socket.next().await {
                    if message.is_close() {
                        break;
                    }
                }
                let _ = closed.send(());
                let next =
                    tokio::time::timeout(Duration::from_millis(1650), listener.accept()).await;
                let Ok(Ok((socket, _))) = next else {
                    return false;
                };
                let mut socket = accept_async(socket).await.unwrap();
                let next: serde_json::Value =
                    serde_json::from_str(socket.next().await.unwrap().unwrap().to_text().unwrap())
                        .unwrap();
                assert_eq!(next[0], "REQ");
                assert_eq!(
                    next[2],
                    serde_json::json!({"#e":["a".repeat(64)],"kinds":[1],"limit":50})
                );
                socket
                    .send(Message::Text(
                        serde_json::json!(["EOSE", next[1]]).to_string().into(),
                    ))
                    .await
                    .unwrap();
                while let Some(Ok(message)) = socket.next().await {
                    if message.is_close() {
                        break;
                    }
                }
                true
            });
            let (pool, network) = RelayPool::new(
                crate::author::FeedFactory::new(ReadRelayFactory::loopback(), bound),
                crate::ReadMode::Loopback.pool_config(),
            )
            .unwrap();
            let relay = pool.relay(&url).unwrap();
            let network = tokio::spawn(network);
            let (client, owner) = crate::WebSocketClient::open(
                EventStore::new(),
                Capacity::new(4).unwrap(),
                crate::now,
            );
            let owner = tokio::spawn(owner);
            let primary = client
                .follow(
                    &relay,
                    Filter {
                        authors: Some(vec![notes()[0].as_event().pubkey.clone()]),
                        kinds: Some(vec![1]),
                        limit: Some(50),
                        ..Default::default()
                    },
                )
                .await
                .unwrap();
            tokio::time::timeout(Duration::from_secs(3), closed_rx)
                .await
                .unwrap()
                .unwrap();
            // Do not consume the primary terminal report before this new call.
            // The bound socket, rather than a UI status check, must stop demand.
            let request = client
                .refresh(
                    &relay,
                    crate::thread::filter(&"a".repeat(64)),
                    Duration::from_secs(2),
                )
                .await;
            drop(primary);
            client.shutdown();
            let owner = tokio::time::timeout(Duration::from_secs(3), owner).await;
            pool.shutdown();
            let network = tokio::time::timeout(Duration::from_secs(3), network).await;
            let contact = tokio::time::timeout(Duration::from_secs(3), peer)
                .await
                .unwrap()
                .unwrap();
            owner.unwrap().unwrap();
            network.unwrap().unwrap().unwrap();
            assert_eq!(
                contact, !bound,
                "home binding must prevent fresh contact; ordinary control must reconnect"
            );
            if bound {
                assert!(!request.is_ok_and(|report| matches!(
                    report.end,
                    Some(applecider::client::FetchEnd::Eose)
                )));
            }
        }
    }

    #[test]
    fn author_pending_eose_and_skips_survive_local_denials_and_primary_eose() {
        let rows = notes();
        let mut projection = Projection::default();
        *projection.view.borrow_mut() = home_for_author(&rows);
        projection.view.borrow_mut().open_author();
        let generation = projection.view.borrow().secondary_generation;
        projection
            .author_update(crate::author::Update::Report(
                generation,
                crate::author::Phase::Pending,
                2,
                "Author source pending".into(),
            ))
            .unwrap();
        projection.view.borrow_mut().status = "live eose healthy primary".into();
        Keys::default().consume(b"ua", &mut projection.view.borrow_mut());
        for (columns, lines) in [(120, 28), (80, 24), (32, 10), (13, 8)] {
            let view = projection.view.borrow();
            let text = String::from_utf8(frame(&view, columns, lines)).unwrap();
            assert!(
                text.contains(if columns == 13 {
                    "Author pend"
                } else {
                    "Author pending"
                }),
                "{text}"
            );
            assert!(!text.contains("Initial EOSE"));
            if columns >= 32 {
                assert!(
                    text.contains("skip 2") || text.contains("skipped 2 inputs"),
                    "{text}"
                );
            }
            assert!(text.contains("q quit"));
        }
        projection
            .author_update(crate::author::Update::Report(
                generation,
                crate::author::Phase::Eose,
                2,
                "Author source eose".into(),
            ))
            .unwrap();
        let text = String::from_utf8(frame(&projection.view.borrow(), 80, 24)).unwrap();
        assert!(
            text.contains("Author EOSE") && text.contains("home EOSE"),
            "{text}"
        );
        projection
            .author_update(crate::author::Update::Ended(
                generation,
                "Author source closed".into(),
            ))
            .unwrap();
        projection
            .author_update(crate::author::Update::Report(
                generation,
                crate::author::Phase::Pending,
                0,
                "late pending".into(),
            ))
            .unwrap();
        assert!(projection.view.borrow().author_ended);
        assert_eq!(projection.view.borrow().author_skipped, 2);
        assert!(
            !projection
                .view
                .borrow()
                .secondary
                .as_ref()
                .unwrap()
                .status
                .contains("late pending")
        );
    }
    #[test]
    fn author_hint_is_home_only_exact_and_does_not_change_narrow_priorities() {
        let rows = notes();
        let mut home = home_for_author(&rows);
        assert_eq!(
            shortcuts(&home, &home, 119),
            "j/k ↑/↓ move · Enter replies · n nested · g newest · q quit · v full · [/] pages · u author · r refresh"
        );
        assert_eq!(
            shortcuts(&home, &home, 79),
            "q quit j/k move [/] pages t replies n nested g newest v full u author r refresh"
        );
        for (width, expected) in [
            (
                62,
                "q quit j/k move [/] pages t replies n nested g newest v full",
            ),
            (55, "q quit j/k move [/] pages t replies n nested g newest"),
            (12, "q quit · j/k"),
        ] {
            assert_eq!(shortcuts(&home, &home, width), expected);
        }
        for selected in [None, Some("f".repeat(64))] {
            home.selected = selected;
            assert!(!shortcuts(&home, &home, 119).contains("u author"));
        }
        let mut ordinary = View::default();
        ordinary.retained_timeline(&page(&rows));
        assert!(!shortcuts(&ordinary, &ordinary, 119).contains("u author"));
        home.selected = Some(rows[0].as_event().id.clone());
        home.open_author();
        assert!(!shortcuts(&home, home.active_child().unwrap(), 119).contains("u author"));
    }
    #[test]
    fn author_back_commits_fallback_and_new_identity_resets_scroll() {
        use nostr::prelude::{EventBuilder, FinalizeEvent, Keys as NostrKeys, Kind, Timestamp};
        let key = NostrKeys::generate();
        let make = |time, content: String| {
            VerifiedEvent::try_from(
                serde_json::from_value::<applecider::event::Event>(
                    serde_json::to_value(
                        EventBuilder::new(Kind::TextNote, content)
                            .custom_created_at(Timestamp::from_secs(time))
                            .finalize(&key)
                            .unwrap(),
                    )
                    .unwrap(),
                )
                .unwrap(),
            )
            .unwrap()
        };
        let a = make(100, "newest".into());
        let b = make(90, "selected".into());
        let c = make(70, "line\n".repeat(500));
        let nearer = make(80, "later nearer".into());
        let mut view = home_for_author(&[a.clone(), b, c.clone()]);
        view.move_by(1);
        view.open_author();
        view.retained_timeline(&page(&[a.clone(), c.clone()]));
        view.close_secondary();
        assert_eq!(view.selected.as_deref(), Some(c.as_event().id.as_str()));
        Keys::default().consume_sized(b"vJJ", &mut view, 80);
        let offset = view.note_offset;
        assert!(offset > 0);
        view.retained_timeline(&page(&[a.clone(), nearer.clone(), c.clone()]));
        assert_eq!(view.selected.as_deref(), Some(c.as_event().id.as_str()));
        assert_eq!(
            view.note_offset, offset,
            "later nearer row stole full-note scroll"
        );
        view.retained_timeline(&page(&[a, nearer.clone()]));
        assert_eq!(
            view.selected.as_deref(),
            Some(nearer.as_event().id.as_str())
        );
        assert_eq!(view.note_offset, 0, "changed identity kept prior scroll");
    }

    #[test]
    fn author_compact_status_keeps_quit_when_shortcuts_do_not_have_a_row() {
        let rows = notes();
        let mut view = home_for_author(&rows);
        view.open_author();
        for (columns, rows) in [(80, 2), (32, 2), (13, 2), (2, 2)] {
            let text = String::from_utf8(frame(&view, columns, rows)).unwrap();
            assert!(
                text.contains(if columns == 2 { "q" } else { "q quit" }),
                "{text}"
            );
            if columns >= 32 {
                assert!(text.contains("Author"), "{text}");
            }
        }
    }

    #[test]
    fn author_action_requires_exact_current_verified_selection() {
        let rows = notes();
        for selected in [None, Some("f".repeat(64))] {
            let mut view = home_for_author(&rows);
            view.selected = selected;
            let (tx, mut rx) = tokio::sync::mpsc::channel(16);
            view.ui_sender = Some(tx);
            Keys::default().consume(b"u", &mut view);
            assert!(view.secondary.is_none());
            assert!(rx.try_recv().is_err());
        }
        let mut view = home_for_author(&rows);
        view.move_by(1);
        let selected = view.selected.clone();
        let (tx, mut rx) = tokio::sync::mpsc::channel(16);
        view.ui_sender = Some(tx);
        Keys::default().consume(b"u", &mut view);
        assert_eq!(view.secondary.as_ref().unwrap().selected, selected);
        assert!(matches!(
            rx.try_recv().unwrap(),
            crate::ui_command::Command::Author { note: Some(_), .. }
        ));
    }
    #[test]
    fn author_thread_requires_exact_child_selection_and_carries_generation() {
        let rows = notes();
        for selected in [None, Some("f".repeat(64))] {
            let mut view = home_for_author(&rows);
            view.open_author();
            view.secondary.as_mut().unwrap().selected = selected;
            let (tx, mut rx) = tokio::sync::mpsc::channel(16);
            view.commands = Some(tx);
            Keys::default().consume(b"n", &mut view);
            assert!(view.thread.is_none());
            assert!(rx.try_recv().is_err());
        }
        let mut view = home_for_author(&rows);
        let selected = view.selected.clone().unwrap();
        view.open_author();
        let author_generation = view.secondary_generation;
        let (tx, mut rx) = tokio::sync::mpsc::channel(16);
        view.commands = Some(tx);
        Keys::default().consume(b"n", &mut view);
        assert!(
            matches!(rx.try_recv().unwrap(), crate::thread::Command::AuthorOpen { author_generation: actual, root, .. } if actual == author_generation && root.as_event().id == selected)
        );
    }
    #[test]
    fn author_actions_in_disabled_modes_make_no_request() {
        let rows = notes();
        for mode in 0..4 {
            let mut view = home_for_author(&rows);
            match mode {
                0 => view.home = None,
                1 => view.full_note = true,
                2 => view.thread = Some(Box::default()),
                _ => view.secondary = Some(Box::default()),
            }
            let (tx, mut rx) = tokio::sync::mpsc::channel(16);
            view.ui_sender = Some(tx);
            Keys::default().consume(b"u", &mut view);
            assert!(rx.try_recv().is_err());
            assert!(view.selected_author.is_none());
        }
    }
    #[test]
    fn author_old_callbacks_are_inert_after_a_b_a() {
        let rows = notes();
        let key = rows[0].as_event().pubkey.clone();
        let mut projection = Projection::default();
        *projection.view.borrow_mut() = home_for_author(&rows);
        projection.view.borrow_mut().open_author();
        let first = projection.view.borrow().secondary_generation;
        projection.view.borrow_mut().close_secondary();
        projection.view.borrow_mut().open_author();
        let current = projection.view.borrow().secondary_generation;
        assert_ne!(first, current);
        projection
            .author_update(crate::author::Update::Report(
                first,
                crate::author::Phase::Pending,
                0,
                "stale".into(),
            ))
            .unwrap();
        projection
            .author_update(crate::author::Update::Page(first, key.clone(), page(&[])))
            .unwrap();
        assert!(
            !projection
                .view
                .borrow()
                .secondary
                .as_ref()
                .unwrap()
                .page
                .as_ref()
                .unwrap()
                .events
                .is_empty()
        );
        assert!(
            !projection
                .view
                .borrow()
                .secondary
                .as_ref()
                .unwrap()
                .status
                .contains("stale")
        );
        projection
            .author_update(crate::author::Update::Report(
                current,
                crate::author::Phase::Pending,
                0,
                "current".into(),
            ))
            .unwrap();
        assert_eq!(
            projection.view.borrow().secondary.as_ref().unwrap().status,
            "current"
        );
        crate::author::old_admission_cannot_authorize_reopened_generation(rows[0].clone());
    }

    #[tokio::test(start_paused = true)]
    async fn author_late_local_admission_creates_no_socket() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        let (client, owner) =
            crate::WebSocketClient::open(EventStore::new(), Capacity::new(1).unwrap(), crate::now);
        let (_stop, stopped) = tokio::sync::oneshot::channel();
        let mut admission = Box::pin(crate::author::admission_trial(
            client.clone(),
            url,
            notes()[0].clone(),
            Instant::now() + Duration::from_secs(1),
            stopped,
        ));
        assert!(futures::poll!(&mut admission).is_pending());
        tokio::time::advance(Duration::from_millis(1001)).await;
        let owner = tokio::spawn(owner);
        client
            .timeline(&Filter::default(), Capacity::new(1).unwrap())
            .await
            .unwrap();
        let outcome = admission.await.unwrap();
        client.shutdown();
        owner.await.unwrap();
        assert!(outcome.as_deref().is_some_and(|s| s.contains("expired")));
        assert!(
            tokio::time::timeout(Duration::from_millis(1), listener.accept())
                .await
                .is_err()
        );
    }
    #[tokio::test(start_paused = true)]
    async fn author_withdrawn_before_owner_grant_is_successful_and_zero_wire() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        let (client, owner) =
            crate::WebSocketClient::open(EventStore::new(), Capacity::new(1).unwrap(), crate::now);
        let (stop, stopped) = tokio::sync::oneshot::channel();
        let mut admission = Box::pin(crate::author::admission_trial(
            client.clone(),
            url,
            notes()[0].clone(),
            Instant::now() + Duration::from_secs(1),
            stopped,
        ));
        assert!(futures::poll!(&mut admission).is_pending());
        stop.send(()).unwrap();
        assert_eq!(admission.await.unwrap(), None);
        let owner = tokio::spawn(owner);
        client
            .timeline(&Filter::default(), Capacity::new(1).unwrap())
            .await
            .unwrap();
        client.shutdown();
        owner.await.unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(1), listener.accept())
                .await
                .is_err()
        );
    }

    #[test]
    fn mouse_first_click_after_editor_cancel_matches_keyboard() {
        let rows = page(&notes());
        let mut view = View {
            cached: true,
            editor: Some(draft_editor()),
            ..Default::default()
        };
        view.timeline(&rows);
        let mut keys = Keys::default();
        let mut mouse = mouse::Mouse::default();
        keys.consume(b"c", &mut view);
        assert!(view.editor.as_ref().unwrap().active());
        consume_input(
            b"\x1b",
            &mut keys,
            &mut mouse,
            &mut view,
            (120, 28),
            InputFrame {
                rendered: None,
                pending: false,
                hits: &[],
            },
        );
        let prefix = mouse.expire(false);
        keys.consume_sized(&prefix, &mut view, 120);
        keys.escape(&mut view);
        assert!(!view.editor.as_ref().unwrap().active());
        let painted = paint_input_frame(&mut mouse, &view, None, (120, 28));
        let generation = view.generation;
        consume_input(
            b"\x1b[<0;23;9M",
            &mut keys,
            &mut mouse,
            &mut view,
            (120, 28),
            InputFrame {
                rendered: Some(((120, 28), generation)),
                pending: false,
                hits: &painted.hits,
            },
        );
        let mut keyboard = View::default();
        keyboard.timeline(&rows);
        Keys::default().consume(b"j", &mut keyboard);
        assert_eq!(view.selected, keyboard.selected);
    }

    #[test]
    fn mouse_unknown_nonmouse_csi_preserves_quit_after_storage_bound() {
        for editor in [false, true] {
            let mut view = View::default();
            if editor {
                view.editor = Some(draft_editor());
            }
            let mut keys = Keys::default();
            let mut mouse = mouse::Mouse::default();
            let mut bytes = b"\x1b[".to_vec();
            bytes.extend([b'0'; 30]);
            bytes.push(b'q');
            assert!(
                consume_input(
                    &bytes,
                    &mut keys,
                    &mut mouse,
                    &mut view,
                    (120, 28),
                    InputFrame {
                        rendered: None,
                        pending: false,
                        hits: &[]
                    }
                ),
                "unknown nonmouse CSI lost quit"
            );
        }
    }

    #[test]
    fn mouse_body_matches_keyboard_selection_without_demand() {
        let events = notes();
        let page = page(&events);
        let mut view = View::default();
        view.timeline(&page);
        let mut keyboard = View::default();
        keyboard.timeline(&page);
        Keys::default().consume(b"j", &mut keyboard);
        let (tx, mut rx) = tokio::sync::mpsc::channel(16);
        view.commands = Some(tx);
        let painted = paint(&view, None, 120, 28);
        let frame = Some(((120, 28), view.generation));
        let mut keys = Keys::default();
        let mut mouse = mouse::Mouse::default();
        assert!(!consume_input(
            b"\x1b[<0;23;9M",
            &mut keys,
            &mut mouse,
            &mut view,
            (120, 28),
            InputFrame {
                rendered: frame,
                pending: false,
                hits: &painted.hits
            }
        ));
        assert_eq!(view.selected, keyboard.selected);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn mouse_rejects_metadata_padding_sidebar_and_stale_frames() {
        for sequence in [
            b"\x1b[<0;23;8M".as_slice(),
            b"\x1b[<0;4;9M",
            b"\x1b[<0;119;9M",
            b"\x1b[<0;23;7M",
        ] {
            let mut view = View::default();
            view.timeline(&page(&notes()));
            let selected = view.selected.clone();
            let generation = view.generation;
            let painted = paint(&view, None, 120, 28);
            consume_input(
                sequence,
                &mut Keys::default(),
                &mut mouse::Mouse::default(),
                &mut view,
                (120, 28),
                InputFrame {
                    rendered: Some(((120, 28), generation)),
                    pending: false,
                    hits: &painted.hits,
                },
            );
            assert_eq!(view.selected, selected);
        }
        for pending in [false, true] {
            let mut view = View::default();
            view.timeline(&page(&notes()));
            let generation = view.generation;
            let painted = paint(&view, None, 120, 28);
            let mut mouse = mouse::Mouse::default();
            let mut keys = Keys::default();
            consume_input(
                b"\x1b[<0;",
                &mut keys,
                &mut mouse,
                &mut view,
                (120, 28),
                InputFrame {
                    rendered: Some(((120, 28), generation)),
                    pending,
                    hits: &painted.hits,
                },
            );
            view.move_by(1);
            let selected = view.selected.clone();
            let current = view.generation;
            consume_input(
                b"23;4M",
                &mut keys,
                &mut mouse,
                &mut view,
                (120, 28),
                InputFrame {
                    rendered: Some(((120, 28), current)),
                    pending: false,
                    hits: &painted.hits,
                },
            );
            assert_eq!(view.selected, selected);
        }
    }

    #[test]
    fn mouse_pending_frame_alone_blocks_selection() {
        let rows = page(&notes());
        let mut view = View::default();
        view.timeline(&rows);
        let initial = view.selected.clone();
        let generation = view.generation;
        let painted = paint(&view, None, 120, 28);
        let mut keys = Keys::default();
        let mut mouse = mouse::Mouse::default();
        consume_input(
            b"\x1b[<0;23;9M",
            &mut keys,
            &mut mouse,
            &mut view,
            (120, 28),
            InputFrame {
                rendered: Some(((120, 28), generation)),
                pending: true,
                hits: &painted.hits,
            },
        );
        assert_eq!(
            view.generation, generation,
            "pending test must not change generation"
        );
        assert_eq!(
            view.selected, initial,
            "pending output alone must reject a click"
        );
        consume_input(
            b"\x1b[<0;23;9M",
            &mut keys,
            &mut mouse,
            &mut view,
            (120, 28),
            InputFrame {
                rendered: Some(((120, 28), generation)),
                pending: false,
                hits: &painted.hits,
            },
        );
        assert_eq!(
            view.selected.as_deref(),
            Some(rows.events[1].as_event().id.as_str())
        );
    }

    #[test]
    fn mouse_inside_configured_idle_paste_or_editor_is_inert() {
        let mut view = View {
            cached: true,
            editor: Some(draft_editor()),
            ..Default::default()
        };
        view.timeline(&page(&notes()));
        let selected = view.selected.clone();
        let mut keys = Keys::default();
        let mut mouse = mouse::Mouse::default();
        let painted = paint(&view, None, 120, 28);
        let generation = view.generation;
        consume_input(
            b"\x1b[200~",
            &mut keys,
            &mut mouse,
            &mut view,
            (120, 28),
            InputFrame {
                rendered: Some(((120, 28), generation)),
                pending: false,
                hits: &painted.hits,
            },
        );
        consume_input(
            b"\x1b[<0;23;9M",
            &mut keys,
            &mut mouse,
            &mut view,
            (120, 28),
            InputFrame {
                rendered: Some(((120, 28), generation)),
                pending: false,
                hits: &painted.hits,
            },
        );
        assert_eq!(view.selected, selected);
        consume_input(
            b"\x1b[201~c",
            &mut keys,
            &mut mouse,
            &mut view,
            (120, 28),
            InputFrame {
                rendered: Some(((120, 28), generation)),
                pending: false,
                hits: &painted.hits,
            },
        );
        assert!(view.editor.as_ref().unwrap().active());
        let generation = view.generation;
        consume_input(
            b"\x1b[<0;",
            &mut keys,
            &mut mouse,
            &mut view,
            (120, 28),
            InputFrame {
                rendered: Some(((120, 28), generation)),
                pending: false,
                hits: &painted.hits,
            },
        );
        assert!(mouse.expire(true).is_empty());
        consume_input(
            b"23;9M",
            &mut keys,
            &mut mouse,
            &mut view,
            (120, 28),
            InputFrame {
                rendered: Some(((120, 28), generation)),
                pending: false,
                hits: &painted.hits,
            },
        );
        assert!(view.editor.as_ref().unwrap().active());
        let text = String::from_utf8(frame(&view, 120, 28)).unwrap();
        assert!(!text.contains("23;9"));
        consume_input(
            b"\x07",
            &mut keys,
            &mut mouse,
            &mut view,
            (120, 28),
            InputFrame {
                rendered: None,
                pending: false,
                hits: &[],
            },
        );
        assert!(!view.editor.as_ref().unwrap().active());
        assert_eq!(view.selected, selected);
    }

    #[tokio::test(start_paused = true)]
    async fn fragmented_mouse_then_standalone_approval_never_saves() {
        let mut projection = Projection::default();
        projection.view.borrow_mut().editor = Some(draft_editor());
        projection.timeline(&page(&notes())).unwrap();
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let (frames, mut emitted) = tokio::sync::mpsc::unbounded_channel();
        let terminal = ScriptedTerminal {
            frames,
            writes: tokio::sync::Semaphore::new(0),
            input: tokio::sync::Mutex::new(rx),
            size: std::cell::Cell::new((120, 28)),
        };
        let mut signals = Signals::open().unwrap();
        let mut ui = Box::pin(interact(&terminal, &projection, &mut signals));
        assert!(futures::poll!(ui.as_mut()).is_pending());
        emitted.try_recv().unwrap();
        terminal.writes.add_permits(1);
        assert!(futures::poll!(ui.as_mut()).is_pending());
        emitted.try_recv().unwrap();
        terminal.writes.add_permits(1);
        for _ in 0..4 {
            assert!(futures::poll!(ui.as_mut()).is_pending());
        }
        assert!(projection.view.borrow().cached);
        tx.send(b"ctest\r".to_vec()).unwrap();
        let review = async {
            while let Some(bytes) = emitted.recv().await {
                if String::from_utf8(bytes).unwrap().contains("Ctrl-Y save") {
                    return;
                }
            }
            panic!("frame observer closed");
        };
        tokio::select! {
            result=&mut ui=>panic!("premature UI exit {result:?}"),
            result=tokio::time::timeout(Duration::from_secs(1),review)=>result.expect("review frame never started"),
        }
        terminal.writes.add_permits(1);
        for _ in 0..4 {
            assert!(futures::poll!(ui.as_mut()).is_pending());
        }
        tx.send(b"\x1b[<0;".to_vec()).unwrap();
        for _ in 0..4 {
            assert!(futures::poll!(ui.as_mut()).is_pending());
        }
        tx.send(vec![25]).unwrap();
        for _ in 0..4 {
            assert!(futures::poll!(ui.as_mut()).is_pending());
        }
        assert!(projection.view.borrow().editor.as_ref().unwrap().active());
        tx.send(b"23;9M\x07q".to_vec()).unwrap();
        tokio::time::timeout(Duration::from_secs(1), ui)
            .await
            .unwrap()
            .unwrap();
        projection
            .view
            .borrow_mut()
            .editor
            .take()
            .unwrap()
            .finish()
            .unwrap();
    }

    #[test]
    fn mouse_cannot_splice_a_paste_terminator() {
        for chunks in [false, true] {
            for tail in [b"t".as_slice(), b"ctest\r"] {
                let mut view = View {
                    cached: true,
                    editor: Some(draft_editor()),
                    ..Default::default()
                };
                view.timeline(&page(&notes()));
                let (tx, mut rx) = tokio::sync::mpsc::channel(16);
                view.commands = Some(tx);
                let selected = view.selected.clone();
                let mut keys = Keys::default();
                let mut mouse = mouse::Mouse::default();
                let generation = view.generation;
                let painted = paint(&view, None, 120, 28);
                let mut bytes = b"\x1b[200~\x1b[20\x1b[<0;23;9M1~".to_vec();
                bytes.extend_from_slice(tail);
                let size = if chunks { 1 } else { bytes.len() };
                for part in bytes.chunks(size) {
                    assert!(!consume_input(
                        part,
                        &mut keys,
                        &mut mouse,
                        &mut view,
                        (120, 28),
                        InputFrame {
                            rendered: Some(((120, 28), generation)),
                            pending: false,
                            hits: &painted.hits
                        }
                    ));
                }
                assert!(
                    rx.try_recv().is_err(),
                    "mouse report spliced pasted thread command"
                );
                assert!(
                    !view.editor.as_ref().unwrap().active(),
                    "pasted text opened editor before real terminator"
                );
                assert_eq!(view.selected, selected);
                assert!(
                    !String::from_utf8(paint(&view, None, 120, 28).bytes)
                        .unwrap()
                        .contains("Ctrl-Y save")
                );
                let mut editor = view.editor.take().unwrap();
                assert!(
                    !editor.approve(&view, (120, 28)),
                    "confirmation before real paste end"
                );
                view.editor = Some(editor);
                consume_input(
                    b"\x1b[201~cconfirm\r",
                    &mut keys,
                    &mut mouse,
                    &mut view,
                    (120, 28),
                    InputFrame {
                        rendered: None,
                        pending: false,
                        hits: &[],
                    },
                );
                assert!(
                    view.editor.as_ref().unwrap().active(),
                    "independent c after real paste end"
                );
                assert!(
                    String::from_utf8(paint(&view, None, 120, 28).bytes)
                        .unwrap()
                        .contains("Ctrl-Y save")
                );
                let mut editor = view.editor.take().unwrap();
                assert!(
                    editor.approve(&view, (120, 28)),
                    "genuine separate confirmation"
                );
                view.editor = Some(editor);
            }
        }
    }

    #[test]
    fn legacy_mouse_coordinates_never_become_commands() {
        for sequence in [b"\x1b[M t$".as_slice(), b"\x1b[M q$", b"\x1b[M c$"] {
            let mut view = View::default();
            view.timeline(&page(&notes()));
            let (tx, mut rx) = tokio::sync::mpsc::channel(16);
            view.commands = Some(tx);
            let mut keys = Keys::default();
            let mut mouse = mouse::Mouse::default();
            for byte in sequence {
                assert!(!consume_input(
                    &[*byte],
                    &mut keys,
                    &mut mouse,
                    &mut view,
                    (120, 28),
                    InputFrame {
                        rendered: None,
                        pending: false,
                        hits: &[]
                    }
                ));
            }
            assert!(rx.try_recv().is_err(), "legacy coordinate activated thread");
        }
    }

    #[test]
    fn mouse_keeps_only_one_deferred_escape_with_a_saturated_queue() {
        let mut view = View::default();
        view.timeline(&page(&notes()));
        let (tx, mut rx) = tokio::sync::mpsc::channel(256);
        view.commands = Some(tx.clone());
        let mut keys = Keys::default();
        let mut mouse = mouse::Mouse::default();
        let mut first = vec![b'b'; 254];
        first.push(27);
        consume_input(
            &first,
            &mut keys,
            &mut mouse,
            &mut view,
            (120, 28),
            InputFrame {
                rendered: None,
                pending: false,
                hits: &[],
            },
        );
        assert_eq!(tx.capacity(), 2);
        consume_input(
            &[27],
            &mut keys,
            &mut mouse,
            &mut view,
            (120, 28),
            InputFrame {
                rendered: None,
                pending: false,
                hits: &[],
            },
        );
        assert_eq!(
            tx.capacity(),
            1,
            "prior Escape must resolve before deferring another"
        );
        let prefix = mouse.expire(false);
        keys.consume_sized(&prefix, &mut view, 120);
        keys.escape(&mut view);
        assert_eq!(tx.capacity(), 0);
        for _ in 0..256 {
            assert!(matches!(
                rx.try_recv().unwrap(),
                crate::thread::Command::Close
            ));
        }
        assert!(!consume_input(
            b"t",
            &mut keys,
            &mut mouse,
            &mut view,
            (120, 28),
            InputFrame {
                rendered: None,
                pending: false,
                hits: &[]
            }
        ));
        assert!(matches!(
            rx.try_recv().unwrap(),
            crate::thread::Command::Open { .. }
        ));
    }

    #[test]
    fn mouse_report_cannot_rebind_after_two_repaints_without_input() {
        let mut view = View::default();
        view.timeline(&page(&notes()));
        let generation = view.generation;
        let selected = view.selected.clone();
        let mut keys = Keys::default();
        let mut mouse = mouse::Mouse::default();
        let first = paint_input_frame(&mut mouse, &view, None, (120, 28));
        consume_input(
            b"\x1b[<0;",
            &mut keys,
            &mut mouse,
            &mut view,
            (120, 28),
            InputFrame {
                rendered: Some(((120, 28), generation)),
                pending: false,
                hits: &first.hits,
            },
        );
        paint_input_frame(&mut mouse, &view, None, (119, 28));
        let again = paint_input_frame(&mut mouse, &view, None, (120, 28));
        consume_input(
            b"23;9M",
            &mut keys,
            &mut mouse,
            &mut view,
            (120, 28),
            InputFrame {
                rendered: Some(((120, 28), generation)),
                pending: false,
                hits: &again.hits,
            },
        );
        assert_eq!(view.selected, selected);
    }

    #[test]
    fn mouse_hit_limit_covers_fifty_unicode_note_previews() {
        use nostr::prelude::{EventBuilder, FinalizeEvent, Keys as NoteKeys, Kind, Timestamp};
        let keys = NoteKeys::generate();
        let events = (0..50)
            .map(|i| {
                let note = EventBuilder::new(Kind::TextNote, "界a".repeat(512))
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
            .collect::<Vec<_>>();
        let timeline = page(&events);
        let expected = timeline.events[1].as_event().id.clone();
        let mut view = View::default();
        view.timeline(&timeline);
        let painted = paint(&view, None, 120, 300);
        assert_eq!(painted.hits.len(), 150);
        assert!(
            painted
                .hits
                .iter()
                .all(|hit| hit.row < 298 && hit.end <= 119)
        );
        let generation = view.generation;
        let painted = paint(&view, None, 120, 28);
        consume_input(
            b"\x1b[<0;24;9M",
            &mut Keys::default(),
            &mut mouse::Mouse::default(),
            &mut view,
            (120, 28),
            InputFrame {
                rendered: Some(((120, 28), generation)),
                pending: false,
                hits: &painted.hits,
            },
        );
        assert_eq!(view.selected.as_ref(), Some(&expected));
    }

    #[test]
    fn mouse_truncated_legacy_then_paste_never_dispatches_payload() {
        for prefix in [b"\x1b[M".as_slice(), b"\x1b[M ", b"\x1b[M t"] {
            let mut view = View {
                cached: true,
                editor: Some(draft_editor()),
                ..Default::default()
            };
            view.timeline(&page(&notes()));
            let (tx, mut rx) = tokio::sync::mpsc::channel(16);
            view.commands = Some(tx);
            let mut keys = Keys::default();
            let mut mouse = mouse::Mouse::default();
            consume_input(
                prefix,
                &mut keys,
                &mut mouse,
                &mut view,
                (120, 28),
                InputFrame {
                    rendered: None,
                    pending: false,
                    hits: &[],
                },
            );
            consume_input(
                b"\x1b[200~t\x1b[201~",
                &mut keys,
                &mut mouse,
                &mut view,
                (120, 28),
                InputFrame {
                    rendered: None,
                    pending: false,
                    hits: &[],
                },
            );
            assert!(
                rx.try_recv().is_err(),
                "truncated legacy report ate paste opener"
            );
            consume_input(
                b"t",
                &mut keys,
                &mut mouse,
                &mut view,
                (120, 28),
                InputFrame {
                    rendered: None,
                    pending: false,
                    hits: &[],
                },
            );
            assert!(matches!(
                rx.try_recv().unwrap(),
                crate::thread::Command::Open { .. }
            ));
        }
    }

    #[test]
    fn mouse_potential_csi_survives_tick_before_legacy_payload() {
        let mut view = View::default();
        view.timeline(&page(&notes()));
        let (tx, mut rx) = tokio::sync::mpsc::channel(16);
        view.commands = Some(tx);
        let mut keys = Keys::default();
        let mut mouse = mouse::Mouse::default();
        consume_input(
            b"\x1b[",
            &mut keys,
            &mut mouse,
            &mut view,
            (120, 28),
            InputFrame {
                rendered: None,
                pending: false,
                hits: &[],
            },
        );
        let prefix = mouse.expire(false);
        keys.consume_sized(&prefix, &mut view, 120);
        keys.escape(&mut view);
        consume_input(
            b"M t$",
            &mut keys,
            &mut mouse,
            &mut view,
            (120, 28),
            InputFrame {
                rendered: None,
                pending: false,
                hits: &[],
            },
        );
        assert!(
            rx.try_recv().is_err(),
            "timed CSI dispatched legacy coordinate"
        );
    }

    #[test]
    fn mouse_fresh_legacy_after_timed_editor_escape_stays_inert() {
        let mut view = View {
            cached: true,
            editor: Some(draft_editor()),
            ..Default::default()
        };
        view.timeline(&page(&notes()));
        let (tx, mut rx) = tokio::sync::mpsc::channel(16);
        view.commands = Some(tx);
        let mut keys = Keys::default();
        let mut mouse = mouse::Mouse::default();
        consume_input(
            &[27],
            &mut keys,
            &mut mouse,
            &mut view,
            (120, 28),
            InputFrame {
                rendered: None,
                pending: false,
                hits: &[],
            },
        );
        let prefix = mouse.expire(false);
        keys.consume_sized(&prefix, &mut view, 120);
        keys.escape(&mut view);
        assert!(matches!(
            rx.try_recv().unwrap(),
            crate::thread::Command::Close
        ));
        consume_input(
            b"\x1b[M t$",
            &mut keys,
            &mut mouse,
            &mut view,
            (120, 28),
            InputFrame {
                rendered: None,
                pending: false,
                hits: &[],
            },
        );
        assert!(
            rx.try_recv().is_err(),
            "editor prefix routed fresh legacy report as keys"
        );
    }

    #[test]
    fn mouse_double_escape_matches_keyboard_from_secondary_thread() {
        let rows = page(&notes());
        let make = || {
            let mut view = View {
                cached: true,
                editor: Some(draft_editor()),
                ..Default::default()
            };
            view.timeline(&rows);
            let mut child = View::default();
            child.timeline(&rows);
            view.secondary = Some(Box::new(child));
            let mut thread = View::default();
            thread.timeline(&rows);
            thread.root_id = Some(rows.events[0].as_event().id.clone());
            view.thread = Some(Box::new(thread));
            view
        };
        let mut keyboard = make();
        Keys::default().consume(b"\x1b\x1bj", &mut keyboard);
        for split in [false, true] {
            let mut view = make();
            let (tx, mut rx) = tokio::sync::mpsc::channel(16);
            view.commands = Some(tx);
            let (ui, mut ui_rx) = tokio::sync::mpsc::channel(16);
            view.ui_sender = Some(ui);
            let mut keys = Keys::default();
            let mut mouse = mouse::Mouse::default();
            for part in b"\x1b\x1bj".chunks(if split { 1 } else { 3 }) {
                consume_input(
                    part,
                    &mut keys,
                    &mut mouse,
                    &mut view,
                    (120, 28),
                    InputFrame {
                        rendered: None,
                        pending: false,
                        hits: &[],
                    },
                );
            }
            assert!(
                view.thread.is_none() && view.secondary.is_none(),
                "second Escape lost"
            );
            assert_eq!(view.selected, keyboard.selected);
            assert!(matches!(
                rx.try_recv().unwrap(),
                crate::thread::Command::Close
            ));
            assert!(rx.try_recv().is_err());
            assert!(matches!(
                ui_rx.try_recv().unwrap(),
                crate::ui_command::Command::Secondary { open: false, .. }
            ));
            assert!(ui_rx.try_recv().is_err());
        }
    }

    #[test]
    fn mouse_delayed_command_tails_remain_inert_until_end_or_escape() {
        let mut view = View::default();
        view.timeline(&page(&notes()));
        let (tx, mut rx) = tokio::sync::mpsc::channel(16);
        view.commands = Some(tx);
        let mut keys = Keys::default();
        let mut mouse = mouse::Mouse::default();
        consume_input(
            b"\x1b[<0;",
            &mut keys,
            &mut mouse,
            &mut view,
            (120, 28),
            InputFrame {
                rendered: None,
                pending: false,
                hits: &[],
            },
        );
        for byte in b"qturc\x19" {
            let prefix = mouse.expire(false);
            keys.consume_sized(&prefix, &mut view, 120);
            keys.escape(&mut view);
            assert!(!consume_input(
                &[*byte],
                &mut keys,
                &mut mouse,
                &mut view,
                (120, 28),
                InputFrame {
                    rendered: None,
                    pending: false,
                    hits: &[]
                }
            ));
        }
        consume_input(
            b"M",
            &mut keys,
            &mut mouse,
            &mut view,
            (120, 28),
            InputFrame {
                rendered: None,
                pending: false,
                hits: &[],
            },
        );
        assert!(rx.try_recv().is_err());
        assert!(consume_input(
            b"q",
            &mut keys,
            &mut mouse,
            &mut view,
            (120, 28),
            InputFrame {
                rendered: None,
                pending: false,
                hits: &[]
            }
        ));
        consume_input(
            b"\x1b[<0;",
            &mut keys,
            &mut mouse,
            &mut view,
            (120, 28),
            InputFrame {
                rendered: None,
                pending: false,
                hits: &[],
            },
        );
        consume_input(
            &[27],
            &mut keys,
            &mut mouse,
            &mut view,
            (120, 28),
            InputFrame {
                rendered: None,
                pending: false,
                hits: &[],
            },
        );
        let prefix = mouse.expire(false);
        keys.consume_sized(&prefix, &mut view, 120);
        keys.escape(&mut view);
        assert!(consume_input(
            b"q",
            &mut keys,
            &mut mouse,
            &mut view,
            (120, 28),
            InputFrame {
                rendered: None,
                pending: false,
                hits: &[]
            }
        ));
    }

    fn draft_editor() -> Editor {
        Editor::new(crate::compose::Options::test_only(AUTHOR))
    }

    #[test]
    fn editing_keys_preserve_text_selection_and_relay_demand() {
        let events = notes();
        let (tx, mut requests) = tokio::sync::mpsc::channel(16);
        let mut view = View {
            cached: true,
            editor: Some(draft_editor()),
            commands: Some(tx),
            ..Default::default()
        };
        view.timeline(&page(&events));
        let selected = view.selected.clone();
        let mut keys = Keys::default();
        keys.consume(b"cfirst", &mut view);
        for key in [
            &b"\x1b[D"[..],
            b"\x1b[3~",
            b"\x1bOB",
            b"\x1b[1;5C",
            b"\x1b[2~",
            b"\x1b[20~",
        ] {
            for byte in key {
                assert!(!keys.consume(&[*byte], &mut view));
            }
            let text = String::from_utf8(frame(&view, 120, 28)).unwrap();
            assert!(
                text.contains("Compose reply") && text.contains("first"),
                "lost draft for {key:?}"
            );
        }
        keys.consume(b" next\r", &mut view);
        let text = String::from_utf8(frame(&view, 120, 28)).unwrap();
        assert!(text.contains("\"first next\"") && text.contains("Ctrl-Y save"));
        assert_eq!(view.selected, selected);
        assert!(view.thread.is_none());
        assert!(matches!(
            requests.try_recv(),
            Err(tokio::sync::mpsc::error::TryRecvError::Empty)
        ));
    }

    #[test]
    fn timed_escape_cannot_turn_split_paste_into_draft_approval() {
        let events = notes();
        for prefix in 1..6 {
            let mut view = View {
                cached: true,
                editor: Some(draft_editor()),
                ..Default::default()
            };
            view.timeline(&page(&events));
            let mut keys = Keys::default();
            let opener = b"\x1b[200~";
            keys.consume(b"c", &mut view);
            keys.consume(&opener[..prefix], &mut view);
            keys.escape(&mut view);
            keys.consume(&opener[prefix..], &mut view);
            keys.consume(b"cpasted text\r", &mut view);
            let display = String::from_utf8(frame(&view, 120, 28)).unwrap();
            let mut editor = view.editor.take().unwrap();
            assert!(
                !editor.approve(&view, (120, 28)),
                "split after {prefix} bytes"
            );
            assert!(!display.contains("pasted text"));
            view.editor = Some(editor);
            keys.consume(b"\x19\x1b[201~", &mut view);
            keys.consume(b"\x07cintentional\r", &mut view);
            let display = String::from_utf8(frame(&view, 120, 28)).unwrap();
            assert!(display.contains("intentional") && display.contains("Ctrl-Y save"));
            assert!(view.editor.take().unwrap().approve(&view, (120, 28)));
        }
    }

    #[test]
    fn secondary_draft_binds_visible_selection_and_stays_invalid_after_eviction() {
        let primary = notes();
        let secondary = notes();
        let mut output = Projection::default();
        output.timeline(&page(&primary[..1])).unwrap();
        let (tx, _rx) = tokio::sync::mpsc::channel(256);
        {
            let mut view = output.view.borrow_mut();
            view.cached = true;
            view.editor = Some(draft_editor());
            view.secondary_author = Some(secondary[0].as_event().pubkey.clone());
            view.ui_sender = Some(tx);
        }
        let visible = page(&secondary[..1]);
        output.secondary_timeline(0, &visible).unwrap();
        let mut keys = Keys::default();
        keys.consume(b"acolder []aghqn\r", &mut output.view.borrow_mut());
        let display = output.view.clone();
        let screen = || String::from_utf8(frame(&display.borrow(), 120, 28)).unwrap();
        let target = &secondary[0].as_event().id;
        let review = screen();
        assert!(review.contains(&format!("Root   {target}")));
        assert!(review.contains(&format!("Parent {target}")));
        assert!(!review.contains(&primary[0].as_event().id));
        assert!(review.contains("older []aghqn"));
        output.timeline(&page(&primary)).unwrap();
        output.secondary_timeline(2, &page(&[])).unwrap();
        assert!(
            screen().contains("Ctrl-Y save"),
            "stale callback or unrelated feed invalidated review"
        );
        output.secondary_timeline(1, &page(&[])).unwrap();
        output.secondary_timeline(1, &visible).unwrap();
        assert!(screen().contains("Invalid draft or changed selection"));
        let mut view = output.view.borrow_mut();
        let mut editor = view.editor.take().unwrap();
        assert!(!editor.approve(&view, (120, 28)));
    }

    #[test]
    fn draft_review_binds_selection_content_and_escape() {
        let events = notes();
        let mut view = View {
            cached: true,
            editor: Some(draft_editor()),
            ..Default::default()
        };
        view.timeline(&page(&events));
        let mut keys = Keys::default();
        let sized = (120, 28);
        for bad in [
            vec![],
            vec![b'a'; 257],
            vec![0xff],
            "a\u{202e}b".as_bytes().to_vec(),
        ] {
            keys.consume(b"c", &mut view);
            keys.consume(&bad, &mut view);
            keys.consume(b"\r", &mut view);
            let mut editor = view.editor.take().unwrap();
            assert!(!editor.approve(&view, sized));
            view.editor = Some(editor);
            keys.consume(b"\x07", &mut view);
        }
        keys.consume(b"cwith spaces  \r", &mut view);
        let screen = String::from_utf8(frame(&view, 120, 28)).unwrap();
        assert!(screen.contains("\"with spaces  \""));
        keys.consume(b"\x1b\x19", &mut view);
        assert!(!view.editor.as_ref().unwrap().active());
        assert!(keys.consume(b"ctext\r\x1bq", &mut view));
        assert!(!view.editor.as_ref().unwrap().active());
        keys.consume(b"c", &mut view);
        keys.consume(&[b'a'; 256], &mut view);
        keys.consume(b"\r", &mut view);
        assert!(
            String::from_utf8(frame(&view, 120, 28))
                .unwrap()
                .contains("Ctrl-Y save")
        );
        view.timeline(&page(&[]));
        view.timeline(&page(&events));
        let mut editor = view.editor.take().unwrap();
        assert!(!editor.approve(&view, sized));
    }

    #[tokio::test(start_paused = true)]
    async fn draft_approval_waits_for_a_complete_current_review_frame() {
        for stop in [vec![], vec![3], vec![4]] {
            let mut projection = Projection::default();
            projection.view.borrow_mut().editor = Some(draft_editor());
            projection.timeline(&page(&notes())).unwrap();
            let (frames, mut emitted) = tokio::sync::mpsc::unbounded_channel();
            let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
            let terminal = ScriptedTerminal {
                frames,
                writes: tokio::sync::Semaphore::new(2),
                input: tokio::sync::Mutex::new(rx),
                size: (120, 28).into(),
            };
            let mut signals = Signals::open().unwrap();
            let ui = interact(&terminal, &projection, &mut signals);
            tokio::pin!(ui);
            for _ in 0..4 {
                assert!(futures::poll!(ui.as_mut()).is_pending());
            }
            assert!(projection.view.borrow().cached);
            tx.send(b"cReview me\r".to_vec()).unwrap();
            // Input updates coalesce until the next paint tick. Advance the
            // paused clock by driving both the UI and its actual frame observer.
            let review = async {
                while let Some(bytes) = emitted.recv().await {
                    if String::from_utf8(bytes).unwrap().contains("Ctrl-Y save") {
                        return;
                    }
                }
                panic!("frame observer closed");
            };
            tokio::select! {
                result=&mut ui=>panic!("premature UI exit {result:?}"),
                result=tokio::time::timeout(Duration::from_secs(1),review)=>result.expect("review frame never started"),
            }
            tx.send(vec![25]).unwrap();
            for _ in 0..4 {
                assert!(futures::poll!(ui.as_mut()).is_pending());
            }
            assert!(projection.view.borrow().editor.as_ref().unwrap().active());
            tx.send(stop).unwrap();
            tokio::time::timeout(Duration::from_secs(1), ui)
                .await
                .unwrap()
                .unwrap();
            assert!(projection.view.borrow().editor.as_ref().unwrap().active());
        }
    }

    struct ScriptedTerminal {
        frames: tokio::sync::mpsc::UnboundedSender<Vec<u8>>,
        writes: tokio::sync::Semaphore,
        input: tokio::sync::Mutex<tokio::sync::mpsc::UnboundedReceiver<Vec<u8>>>,
        size: std::cell::Cell<(usize, usize)>,
    }
    impl TerminalIo for ScriptedTerminal {
        async fn write(&self, bytes: &[u8]) -> Result<()> {
            self.frames.send(bytes.to_vec())?;
            self.writes.acquire().await?.forget();
            Ok(())
        }
        async fn read(&self, bytes: &mut [u8]) -> Result<usize> {
            let next = self.input.lock().await.recv().await.unwrap();
            bytes[..next.len()].copy_from_slice(&next);
            Ok(next.len())
        }
        fn size(&self) -> Result<(usize, usize)> {
            Ok(self.size.get())
        }
    }
    #[test]
    fn retired_runtime_command_receiver_does_not_panic_on_keys() {
        let (commands, receiver) = tokio::sync::mpsc::channel(256);
        drop(receiver);
        let mut view = View {
            commands: Some(commands),
            ..Default::default()
        };
        view.timeline(&page(&notes()));
        assert!(!Keys::default().consume(b"tb", &mut view));
    }

    #[tokio::test]
    async fn burst_thread_commands_stay_bounded_without_lost_lifecycle() {
        struct Burst(RefCell<std::collections::VecDeque<u8>>);
        impl TerminalIo for Burst {
            async fn read(&self, bytes: &mut [u8]) -> Result<usize> {
                let mut input = self.0.borrow_mut();
                let count = bytes.len().min(input.len());
                for byte in &mut bytes[..count] {
                    *byte = input.pop_front().unwrap();
                }
                Ok(count)
            }
            async fn write(&self, _: &[u8]) -> Result<()> {
                Ok(())
            }
            fn size(&self) -> Result<(usize, usize)> {
                Ok((100, 24))
            }
        }
        let mut input = b"tb".repeat(128_000);
        input.push(b'q');
        let terminal = Burst(RefCell::new(input.into()));
        let (commands, mut receiver) = tokio::sync::mpsc::channel(256);
        let projection = Projection::default();
        projection.view.borrow_mut().commands = Some(commands);
        projection.view.borrow_mut().timeline(&page(&notes()));
        let mut signals = Signals::open().unwrap();
        let consume = async {
            let mut peak = 0;
            for i in 0..256_000 {
                let command = receiver.recv().await.unwrap();
                peak = peak.max(receiver.len() + 1);
                match command {
                    crate::thread::Command::Open { generation, .. } => {
                        assert_eq!(i % 2, 0);
                        assert_eq!(generation, i + 1);
                    }
                    crate::thread::Command::Close => assert_eq!(i % 2, 1),
                    crate::thread::Command::AuthorOpen { .. } => {
                        panic!("ordinary feed cannot grant an author thread")
                    }
                }
            }
            peak
        };
        let (result, peak) = tokio::time::timeout(Duration::from_secs(3), async {
            tokio::join!(interact(&terminal, &projection, &mut signals), consume)
        })
        .await
        .expect("bounded lifecycle delivery");
        result.unwrap();
        assert!(peak <= 256);
        assert_eq!(receiver.len(), 0);
        assert_eq!(projection.view.borrow().thread_generation, 256_000);
        eprintln!("256000 lifecycle commands retained; peak queue={peak}");
    }

    #[tokio::test]
    async fn full_thread_commands_preserve_cache_progress_and_queued_quit() {
        saturated_thread_commands(false).await;
    }
    #[tokio::test]
    async fn pending_escape_preserves_last_command_slot() {
        saturated_thread_commands(true).await;
    }
    async fn saturated_thread_commands(pending_escape: bool) {
        let (commands, mut receiver) = tokio::sync::mpsc::channel(256);
        let projection = Projection::default();
        projection.view.borrow_mut().commands = Some(commands);
        projection.view.borrow_mut().timeline(&page(&notes()));
        let (frames, mut emitted) = tokio::sync::mpsc::unbounded_channel();
        let (input, incoming) = tokio::sync::mpsc::unbounded_channel();
        let terminal = ScriptedTerminal {
            frames,
            writes: tokio::sync::Semaphore::new(2),
            input: tokio::sync::Mutex::new(incoming),
            size: (100, 24).into(),
        };
        if pending_escape {
            input.send(vec![b'b'; 255]).unwrap();
            input.send(vec![27]).unwrap();
            input.send(vec![b't']).unwrap();
        } else {
            // Pending Escape adds a command before the first following input byte.
            input.send(vec![27]).unwrap();
            input.send(vec![b'b'; 255]).unwrap();
        }
        input.send(vec![b'q']).unwrap();
        let mut signals = Signals::open().unwrap();
        let ui = interact(&terminal, &projection, &mut signals);
        tokio::pin!(ui);
        for _ in 0..10 {
            assert!(futures::poll!(ui.as_mut()).is_pending());
        }
        let queued = if pending_escape { 255 } else { 256 };
        assert_eq!(receiver.len(), queued);
        assert!(
            projection.view.borrow().cached,
            "commands blocked cache frame"
        );
        assert!(emitted.try_recv().is_ok());
        assert!(emitted.try_recv().is_ok());
        for _ in 0..queued {
            assert!(matches!(
                receiver.try_recv().unwrap(),
                crate::thread::Command::Close
            ));
        }
        // Ordinary input waits for capacity; queued quit follows resumed consumption.
        for _ in 0..10 {
            if let std::task::Poll::Ready(result) = futures::poll!(ui.as_mut()) {
                result.unwrap();
                if pending_escape {
                    assert!(matches!(
                        receiver.try_recv().unwrap(),
                        crate::thread::Command::Close
                    ));
                    assert!(matches!(
                        receiver.try_recv().unwrap(),
                        crate::thread::Command::Open {
                            generation: 257,
                            ..
                        }
                    ));
                }
                assert_eq!(receiver.len(), 0);
                return;
            }
        }
        panic!("quit did not follow restored command capacity");
    }

    #[tokio::test(start_paused = true)]
    async fn reply_navigation_redraws_without_network_updates() {
        let projection = Projection::default();
        let notes = notes();
        {
            let mut view = projection.view.borrow_mut();
            view.timeline(&page(&notes[..3]));
            view.open_thread();
            view.thread.as_mut().unwrap().timeline(&page(&notes[..3]));
        }
        let expected = projection
            .view
            .borrow()
            .thread
            .as_ref()
            .unwrap()
            .page
            .as_ref()
            .unwrap()
            .events[1]
            .as_event()
            .id
            .clone();
        let (frames, mut emitted) = tokio::sync::mpsc::unbounded_channel();
        let (input, receiver) = tokio::sync::mpsc::unbounded_channel();
        let terminal = ScriptedTerminal {
            frames,
            writes: tokio::sync::Semaphore::new(4),
            input: tokio::sync::Mutex::new(receiver),
            size: (120, 28).into(),
        };
        let mut signals = Signals::open().unwrap();
        let ui = interact(&terminal, &projection, &mut signals);
        tokio::pin!(ui);
        for _ in 0..4 {
            assert!(futures::poll!(ui.as_mut()).is_pending());
        }
        assert!(emitted.try_recv().is_ok()); // modes
        let feed = String::from_utf8(emitted.try_recv().unwrap()).unwrap();
        assert!(feed.contains("verified feed"));
        let replies = String::from_utf8(emitted.try_recv().unwrap()).unwrap();
        assert!(replies.contains("direct replies"));
        input.send(vec![b'j']).unwrap();
        for _ in 0..4 {
            assert!(futures::poll!(ui.as_mut()).is_pending());
        }
        tokio::time::advance(Duration::from_millis(50)).await;
        for _ in 0..4 {
            assert!(futures::poll!(ui.as_mut()).is_pending());
        }
        let frame = String::from_utf8(
            emitted
                .try_recv()
                .expect("reply navigation did not paint without SDK activity"),
        )
        .unwrap();
        assert!(frame.contains(&format!("selected {}", &expected[..12])));
    }

    #[tokio::test(start_paused = true)]
    async fn ready_terminal_input_preserves_cache_redraw_and_resize() {
        for input_ready in [false, true] {
            let mut projection = Projection::default();
            projection.timeline(&page(&notes())).unwrap();
            let (frames, mut emitted) = tokio::sync::mpsc::unbounded_channel();
            let (input, receiver) = tokio::sync::mpsc::unbounded_channel();
            let terminal = ScriptedTerminal {
                frames,
                writes: tokio::sync::Semaphore::new(4),
                input: tokio::sync::Mutex::new(receiver),
                size: (100, 24).into(),
            };
            if input_ready {
                // Each poll reads at most one batch. Input stays ready throughout.
                for _ in 0..64 {
                    input.send(vec![b'x']).unwrap();
                }
            }
            let mut signals = Signals::open().unwrap();
            let ui = interact(&terminal, &projection, &mut signals);
            tokio::pin!(ui);

            for _ in 0..4 {
                assert!(futures::poll!(ui.as_mut()).is_pending());
            }
            assert!(projection.view.borrow().cached, "input blocked cache paint");
            assert_eq!(
                emitted.try_recv().unwrap(),
                b"\x1b[?1049h\x1b[?25l\x1b[?7l\x1b[?1000h\x1b[?1006h"
            );
            let cache = String::from_utf8(emitted.try_recv().unwrap()).unwrap();
            assert!(cache.contains("> "));

            projection
                .clone()
                .emit(json!({"type":"live","end":"eose"}))
                .unwrap();
            for _ in 0..4 {
                assert!(futures::poll!(ui.as_mut()).is_pending());
            }
            let redraw =
                String::from_utf8(emitted.try_recv().expect("input blocked redraw")).unwrap();
            assert!(redraw.contains("live eose"));

            terminal.size.set((100, 8));
            tokio::time::advance(Duration::from_millis(50)).await;
            for _ in 0..4 {
                assert!(futures::poll!(ui.as_mut()).is_pending());
            }
            let resized =
                String::from_utf8(emitted.try_recv().expect("input blocked resize")).unwrap();
            assert!(resized.contains("\x1b[8;1H"));
            assert!(!resized.contains("\x1b[9;1H"));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn resize_tick_preserves_buffered_arrow_continuation() {
        let mut projection = Projection::default();
        projection.timeline(&page(&notes())).unwrap();
        projection.view.borrow_mut().open_thread();
        let (frames, _emitted) = tokio::sync::mpsc::unbounded_channel();
        let (input, receiver) = tokio::sync::mpsc::unbounded_channel();
        let terminal = ScriptedTerminal {
            frames,
            writes: tokio::sync::Semaphore::new(8),
            input: tokio::sync::Mutex::new(receiver),
            size: (100, 24).into(),
        };
        let mut signals = Signals::open().unwrap();
        let ui = interact(&terminal, &projection, &mut signals);
        tokio::pin!(ui);

        assert!(futures::poll!(ui.as_mut()).is_pending());
        input.send(vec![27]).unwrap();
        assert!(futures::poll!(ui.as_mut()).is_pending());
        tokio::time::advance(Duration::from_millis(50)).await;
        input.send(b"[B".to_vec()).unwrap();
        for _ in 0..4 {
            assert!(futures::poll!(ui.as_mut()).is_pending());
        }
        assert!(
            projection.view.borrow().thread.is_some(),
            "ready arrow continuation was treated as standalone Escape"
        );

        input.send(vec![27]).unwrap();
        for _ in 0..4 {
            assert!(futures::poll!(ui.as_mut()).is_pending());
        }
        tokio::time::advance(Duration::from_millis(50)).await;
        assert!(futures::poll!(ui.as_mut()).is_pending());
        assert!(projection.view.borrow().thread.is_none());
    }

    #[tokio::test]
    async fn ready_terminal_input_preserves_signal_shutdown() {
        use tokio::signal::unix::{SignalKind, signal};

        let projection = Projection::default();
        let (frames, _emitted) = tokio::sync::mpsc::unbounded_channel();
        let (input, receiver) = tokio::sync::mpsc::unbounded_channel();
        let terminal = ScriptedTerminal {
            frames,
            writes: tokio::sync::Semaphore::new(0),
            input: tokio::sync::Mutex::new(receiver),
            size: (100, 24).into(),
        };
        for _ in 0..64 {
            input.send(vec![b'j']).unwrap();
        }
        // Both streams see the same broadcast. Use a signal unused by other tests.
        let kind = SignalKind::user_defined1();
        let mut signals = Signals {
            interrupt: signal(kind).unwrap(),
            ..Signals::open().unwrap()
        };
        let mut witness = signal(kind).unwrap();
        assert!(
            tokio::process::Command::new("/bin/kill")
                .args(["-USR1", &std::process::id().to_string()])
                .status()
                .await
                .unwrap()
                .success()
        );
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(1), witness.recv())
                .await
                .unwrap(),
            Some(())
        );

        let ui = interact(&terminal, &projection, &mut signals);
        tokio::pin!(ui);
        for _ in 0..2 {
            if let std::task::Poll::Ready(result) = futures::poll!(ui.as_mut()) {
                result.unwrap();
                return;
            }
        }
        panic!("ready terminal input blocked a pending shutdown signal");
    }

    async fn cache_gate(empty: bool, quit_pending: bool, quit: u8, early: Option<u8>) {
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
        if !empty {
            store.insert(VerifiedEvent::try_from(event).unwrap(), None, u64::MAX);
        }
        let (frames, mut emitted) = tokio::sync::mpsc::unbounded_channel();
        let (input, receiver) = tokio::sync::mpsc::unbounded_channel();
        let terminal = ScriptedTerminal {
            frames,
            writes: tokio::sync::Semaphore::new(0),
            input: tokio::sync::Mutex::new(receiver),
            size: (100, 24).into(),
        };
        let mut signals = Signals::open().unwrap();
        let projection = Projection::default();
        let (commands, receiver) = tokio::sync::mpsc::channel(256);
        projection.view.borrow_mut().commands = Some(commands);
        *projection.commands.borrow_mut() = Some(receiver);
        let mut output = projection.clone();
        let (stop_tx, stop_rx) = oneshot::channel::<Result<()>>();
        let (_, close_rx) = oneshot::channel();
        let store = crate::Recovered::start(&config, store).unwrap();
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
            let result = interact(&terminal, &projection, &mut signals).await;
            let _ = stop_tx.send(result);
        };
        tokio::pin!(runtime, ui);
        // Exercise both orderings while terminal entry is still blocked.
        if early.is_some() {
            assert!(futures::poll!(runtime.as_mut()).is_pending());
        }
        assert!(futures::poll!(ui.as_mut()).is_pending());
        assert_eq!(
            emitted.try_recv().unwrap(),
            b"\x1b[?1049h\x1b[?25l\x1b[?7l\x1b[?1000h\x1b[?1006h"
        );
        if let Some(key) = early {
            input.send(vec![key]).unwrap();
            assert!(futures::poll!(ui.as_mut()).is_pending());
            assert!(projection.view.borrow().thread.is_some());
        }
        terminal.writes.add_permits(1);
        assert!(futures::poll!(ui.as_mut()).is_pending());
        if early.is_none() {
            assert!(
                emitted.try_recv().is_err(),
                "UI painted placeholder before verified cache projection"
            );
            assert!(!projection.view.borrow().cached);
            assert!(futures::poll!(runtime.as_mut()).is_pending());
            assert!(futures::poll!(ui.as_mut()).is_pending());
        }
        let actual = String::from_utf8(emitted.try_recv().unwrap()).unwrap();
        if empty {
            assert!(actual.contains("No cached notes"));
        } else {
            assert!(actual.contains("It's just me mining my own business"));
            assert!(!actual.contains("0 notes"));
        }
        assert!(
            !projection.view.borrow().cached,
            "gate opened before actual cache frame completed"
        );
        if !empty && !quit_pending && early.is_none() {
            input.send(b"tbt".to_vec()).unwrap();
            assert!(futures::poll!(ui.as_mut()).is_pending());
        }
        tokio::select! {
            _=listener.accept()=>panic!("network contacted while cache frame pending"),
            result=runtime.as_mut()=>panic!("runtime ended while frame pending: {result:?}"),
            _=tokio::time::sleep(Duration::from_millis(10))=>{},
        }
        if !quit_pending {
            terminal.writes.add_permits(1);
            assert!(futures::poll!(ui.as_mut()).is_pending());
            assert!(projection.view.borrow().cached);
            if early.is_some() {
                let next = String::from_utf8(emitted.try_recv().unwrap()).unwrap();
                assert!(next.contains("direct replies"));
            }
            tokio::time::timeout(Duration::from_secs(1),async {
                tokio::select! {
                    ()=async {
                        let (socket, _) = listener.accept().await.unwrap();
                        if empty { return; }
                        let mut socket = tokio_tungstenite::accept_async(socket).await.unwrap();
                        loop {
                            let message = socket.next().await.unwrap().unwrap();
                            let value: Value = serde_json::from_str(message.to_text().unwrap()).unwrap();
                            if value[0] == "REQ" && !value[2]["#e"].is_null() {
                                let root: Event = serde_json::from_str(NOTE).unwrap();
                                assert_eq!(value[2], serde_json::json!({"kinds":[1],"limit":50,"#e":[root.id]}));
                                break;
                            }
                        }
                    }=>{},
                    result=runtime.as_mut()=>panic!("runtime ended before network release: {result:?}"),
                    ()=ui.as_mut()=>panic!("UI ended before input"),
                }
            }).await.unwrap();
        }
        if quit_pending {
            input.send(vec![b'b'; 255]).unwrap();
            assert!(futures::poll!(ui.as_mut()).is_pending());
        }
        input.send(vec![quit]).unwrap();
        let (_, result) = tokio::time::timeout(Duration::from_secs(1), async {
            tokio::join!(ui.as_mut(), runtime.as_mut())
        })
        .await
        .unwrap();
        result.unwrap();
        assert_eq!(projection.view.borrow().cached, !quit_pending);
    }
    #[tokio::test]
    async fn ui_first_waits_for_actual_populated_or_empty_cache_frame_then_releases_network() {
        for empty in [false, true] {
            cache_gate(empty, false, b'q', None).await;
        }
    }
    #[tokio::test]
    async fn early_thread_waits_for_cache_then_redraws_without_more_input() {
        for key in *b"t\r\n" {
            cache_gate(false, false, b'q', Some(key)).await;
        }
    }
    #[tokio::test]
    async fn ui_first_quit_retires_runtime_with_actual_cache_frame_stalled() {
        for empty in [false, true] {
            for quit in [b'q', 3, 4] {
                cache_gate(empty, true, quit, None).await;
            }
        }
    }
    #[tokio::test]
    async fn cancelled_restore_uses_drop_to_restore_owned_terminal_attributes() {
        use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
        use std::os::{fd::OwnedFd, unix::ffi::OsStrExt};
        let master =
            openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY | OpenptFlags::CLOEXEC).unwrap();
        grantpt(&master).unwrap();
        unlockpt(&master).unwrap();
        let name = ptsname(&master, Vec::new()).unwrap();
        let slave = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(OFlags::NOCTTY.bits() as i32)
            .open(std::ffi::OsStr::from_bytes(name.to_bytes()))
            .unwrap();
        let original = termios::tcgetattr(&slave).unwrap();
        let mut raw = original.clone();
        raw.make_raw();
        termios::tcsetattr(&slave, OptionalActions::Now, &raw).unwrap();
        let (_reader, writer) = std::io::pipe().unwrap();
        let mut output = File::from(OwnedFd::from(writer));
        let flags = rustix::fs::fcntl_getfl(&output).unwrap();
        rustix::fs::fcntl_setfl(&output, flags | OFlags::NONBLOCK).unwrap();
        loop {
            match output.write(&[b'x'; 4096]) {
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) => panic!("{e}"),
            }
        }
        // SAFETY: both registered descriptors remain owned and unchanged.
        let (input, output) = unsafe {
            (
                AsyncFd::register(slave.try_clone().unwrap()),
                AsyncFd::register(output),
            )
        };
        let mut terminal = Terminal {
            input: input.map_err(|e| e.into_parts().1).unwrap(),
            output: output.map_err(|e| e.into_parts().1).unwrap(),
            original: original.clone(),
            restore_attrs: true,
            paste: false,
            restore_output: true,
        };
        {
            let restore = terminal.restore();
            tokio::pin!(restore);
            assert!(futures::poll!(&mut restore).is_pending());
        }
        assert_ne!(
            format!("{:?}", termios::tcgetattr(&slave).unwrap()),
            format!("{original:?}")
        );
        drop(terminal);
        assert_eq!(
            format!("{:?}", termios::tcgetattr(&slave).unwrap()),
            format!("{original:?}")
        );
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
    fn selected_identity_and_thread_root_survive_feed_replacement() {
        let notes = notes();
        let mut view = View::default();
        view.timeline(&page(&notes[..3]));
        let root = view.selected.clone().unwrap();
        let feed = String::from_utf8(frame(&view, 120, 28)).unwrap();
        assert!(feed.contains(&format!("selected {}", &root[..12])));
        assert!(feed.contains("by ") && feed.contains("unix ") && feed.contains("Status: "));
        view.open_thread();
        assert_eq!(view.thread.as_ref().unwrap().root_id.as_ref(), Some(&root));
        view.timeline(&page(&notes[3..]));
        assert_ne!(view.selected.as_ref(), Some(&root));
        let thread = String::from_utf8(frame(&view, 120, 28)).unwrap();
        assert!(thread.contains(&format!("depth 1 · root {}", &root[..12])));
        let generation = view.thread_generation;
        view.open_thread();
        assert_eq!(
            view.thread_generation, generation,
            "direct-only depth must not expand"
        );
    }

    #[test]
    fn shortcuts_keep_whole_groups_and_distinguish_full_notes() {
        let mut view = View::default();
        view.timeline(&page(&notes()));
        for (cols, summary, full) in [
            (2, "q", "b"),
            (6, "q", "b"),
            (7, "q quit", "b back"),
            (8, "q quit", "b back"),
            (10, "q quit", "Full note"),
            (13, "q quit · j/k", "Full note"),
            (20, "q quit · j/k move", "Full note q quit"),
            (22, "q quit · j/k move", "Full note q quit"),
            (23, "q quit · j/k move", "Full note q quit"),
            (24, "q quit · j/k move", "Full note q quit b back"),
            (26, "q quit j/k move [/] pages", "Full note q quit b back"),
            (32, "q quit j/k move [/] pages", "Full note q quit b back"),
            (33, "q quit j/k move [/] pages", "Full note q quit b back"),
        ] {
            for (full_note, expected) in [(false, summary), (true, full)] {
                view.full_note = full_note;
                let text = String::from_utf8(frame(&view, cols, 8)).unwrap();
                assert!(
                    text.ends_with(&format!("\x1b[8;1H{expected}\x1b[0m")),
                    "{cols}: {text:?}"
                );
            }
        }
    }

    #[test]
    fn shortcuts_follow_thread_and_manual_history_state() {
        let mut feed = View {
            manual_history: true,
            secondary_author: Some(AUTHOR.into()),
            ..Default::default()
        };
        assert_eq!(shortcuts(&feed, &feed, 20), "q quit [/] pages");
        assert_eq!(
            shortcuts(&feed, &feed, 119),
            "g newest · q quit · [/] pages · a author · h history"
        );
        let page = page(&notes());
        feed.timeline(&page);
        for nested in [false, true] {
            feed.open_replies(nested);
            feed.thread.as_mut().unwrap().timeline(&page);
            let thread = feed.active_child().unwrap();
            let row = shortcuts(&feed, thread, 119);
            assert_eq!(
                row,
                "j/k ↑/↓ move · b/Esc back · g newest · q quit · v full · a author · h history"
            );
            assert_eq!(shortcuts(&feed, thread, 22), "q quit b back j/k move");
            assert_eq!(
                shortcuts(&feed, thread, 40),
                "q quit b back j/k move g newest v full"
            );
            feed.back();
        }
        feed.open_secondary();
        let secondary = feed.active_child().unwrap();
        assert_eq!(
            shortcuts(&feed, secondary, 119),
            "b/Esc back · g newest · q quit · [/] pages · h history"
        );
        feed.back();
        feed.history = "pending".into();
        assert!(!shortcuts(&feed, &feed, 119).contains("h history"));
        feed.history = "ready · h next page".into();
        assert!(shortcuts(&feed, &feed, 119).contains("h history"));
        feed.history_ended = true;
        assert!(!shortcuts(&feed, &feed, 119).contains("h history"));
    }

    #[test]
    fn shortcuts_show_quit_once_even_when_only_status_fits() {
        let mut view = View::default();
        view.timeline(&page(&notes()));
        for (cols, rows, expected) in [
            (21, 1, "Small screen"),
            (22, 1, "Small screen · q quit"),
            (31, 1, "Small screen · q quit"),
            (31, 2, "q quit j/k move [/] pages"),
            (31, 8, "q quit j/k move [/] pages"),
        ] {
            let text = String::from_utf8(frame(&view, cols, rows)).unwrap();
            assert!(text.ends_with(&format!("{expected}\x1b[0m")));
            assert_eq!(text.matches("q quit").count(), usize::from(cols >= 22));
        }
        view.continuity = "coverage unresolved".into();
        view.retry_exhausted = true;
        let warning = String::from_utf8(frame(&view, 31, 1)).unwrap();
        assert!(warning.ends_with("coverage unresolved\x1b[0m"));
        let text = String::from_utf8(frame(&view, 31, 2)).unwrap();
        assert!(text.contains("coverage unresolved"));
        assert!(text.ends_with("Retry limit · q quit\x1b[0m"));
    }

    #[test]
    fn narrow_draft_shortcuts_follow_edit_and_cancel() {
        let mut view = View {
            cached: true,
            editor: Some(draft_editor()),
            ..Default::default()
        };
        view.timeline(&page(&notes()));
        let mut keys = Keys::default();
        keys.consume(b"c", &mut view);
        let editing = String::from_utf8(frame(&view, 22, 8)).unwrap();
        assert!(editing.ends_with("\x1b[8;1HEsc cancel\x1b[0m"));
        keys.consume(b"\x1b", &mut view);
        keys.escape(&mut view);
        let cancelled = String::from_utf8(frame(&view, 22, 8)).unwrap();
        assert!(cancelled.ends_with("\x1b[8;1Hq quit c reply\x1b[0m"));
    }

    #[test]
    fn narrow_note_heading_keeps_complete_seconds_or_omits_time() {
        let author = "abcdef012345";
        for (width, expected) in [
            (12, "> by abcdef0"),
            (26, "> by abcdef012345"),
            (27, "> by abcdef unix 1700004001"),
            (29, "> by abcdef01 unix 1700004001"),
            (33, "> by abcdef012345 unix 1700004001"),
            (36, "> by abcdef012345 unix 1700004001"),
            (37, "> by abcdef012345  ·  unix 1700004001"),
        ] {
            assert_eq!(
                clipped(
                    &note_heading(true, author, 1700004001, width, "", ""),
                    width
                ),
                expected
            );
        }
        assert_eq!(
            note_heading(false, author, u64::MAX, 29, "", ""),
            "  by abcdef012345"
        );
    }

    #[test]
    fn interrupted_warning_prioritizes_both_outcomes_over_the_source_url() {
        let primary =
            "coverage unresolved · primary live reconnect used 1/1 · last source ws://127.0.0.1:1";
        let secondary = "coverage unresolved · secondary source interrupted";
        assert_eq!(
            interrupted_warning(primary, secondary, 119),
            format!("{primary} · secondary source interrupted")
        );
        assert_eq!(
            interrupted_warning(primary, secondary, 79),
            "coverage unresolved · primary live reconnect used 1/1 · secondary interrupted"
        );
        for primary in [primary, ""] {
            assert_eq!(interrupted_warning(primary, secondary, 50), secondary);
            assert_eq!(
                interrupted_warning(primary, secondary, 29),
                "coverage unresolved 2nd ended"
            );
            assert_eq!(
                interrupted_warning(primary, secondary, 28),
                "coverage unresolved"
            );
        }
    }

    #[test]
    fn narrow_coverage_warning_is_distinct_from_selection_and_has_priority() {
        let mut view = View::default();
        view.timeline(&page(&notes()));
        view.continuity =
            "coverage unresolved · budget exhausted · last source ws://127.0.0.1:1".into();
        for (columns, warning) in [
            (20, "coverage unresolved"),
            (13, "! unresolved"),
            (8, "! unres"),
            (2, "!"),
        ] {
            let text = String::from_utf8(frame(&view, columns, 8)).unwrap();
            assert!(
                text.contains(&format!("\x1b[6;1H{warning}\x1b[0m")),
                "{columns}: {text:?}"
            );
            assert!(
                text.contains("\x1b[3;1H\x1b[7m>"),
                "selected marker remains distinct"
            );
        }
        let text = String::from_utf8(frame(&view, 13, 1)).unwrap();
        assert!(text.starts_with("\x1b[H\x1b[2J\x1b[1;1H\x1b[1m! unresolved"));
    }

    #[test]
    fn compact_status_retry_only_clears_its_own_source() {
        let mut output = Projection::default();
        let view = output.view.clone();
        let narrow = || String::from_utf8(frame(&view.borrow(), 13, 8)).unwrap();
        for relay in ["a", "b"] {
            output
                .emit(json!({"type":"live-ended", "relay":relay}))
                .unwrap();
        }
        output
            .emit(json!({"type":"live-retry", "relay":"b"}))
            .unwrap();
        assert!(narrow().contains("Source ended"));
        output
            .emit(json!({"type":"live-retry", "relay":"a"}))
            .unwrap();
        assert!(narrow().contains("Small screen"));
    }

    #[test]
    fn compact_status_preserves_trailing_controls_in_diagnostics() {
        let mut output = Projection::default();
        output
            .emit(json!({"type":"live-ended","relay":"a","detail":"CLOSED x\n"}))
            .unwrap();
        let wide = String::from_utf8(frame(&output.view.borrow(), 120, 8)).unwrap();
        assert!(wide.contains(r"CLOSED x\u{a}"));
        for (end, detail) in [("eose", "extra"), ("closed", "Some(Eose)")] {
            output
                .emit(json!({"type":"live","end":end,"relay":"a","detail":detail}))
                .unwrap();
            let wide = String::from_utf8(frame(&output.view.borrow(), 120, 8)).unwrap();
            assert!(wide.contains(&format!("live {end} a {detail}")));
        }
    }

    #[test]
    fn compact_status_keeps_source_failure_after_profile_completion() {
        let mut output = Projection::default();
        let idle = String::from_utf8(frame(&output.view.borrow(), 13, 8)).unwrap();
        assert!(idle.contains("Small screen"));
        for (columns, rows, expected) in [
            (21, 8, "Small screen"),
            (22, 8, "Small screen"),
            (34, 7, "Small screen"),
            (35, 6, "Small screen"),
            (35, 7, "Status: "),
        ] {
            let screen = String::from_utf8(frame(&output.view.borrow(), columns, rows)).unwrap();
            assert!(screen.contains(&format!("\x1b[{};1H{expected}\x1b[0m", rows - 1)));
        }
        output
            .emit(json!({
                "type": "live", "end": "eose", "detail": "Some(Eose)", "relay": "ws://127.0.0.1:1"
            }))
            .unwrap();
        let wide = String::from_utf8(frame(&output.view.borrow(), 120, 8)).unwrap();
        assert!(wide.contains("Status: live eose ws://127.0.0.1:1\x1b[0m"));
        for (kind, hint) in [
            ("live-ended", "Source ended"),
            ("live-exhausted", "Retry limit"),
        ] {
            output
                .emit(json!({"type":kind,"detail":"CLOSED blocked: denied"}))
                .unwrap();
            output
                .emit(json!({"type":"profile","end":"eose","detail":"Some(Eose)"}))
                .unwrap();
            let narrow = String::from_utf8(frame(&output.view.borrow(), 13, 8)).unwrap();
            assert!(narrow.contains(hint), "{narrow:?}");
        }
    }

    #[test]
    fn ended_empty_feed_never_promises_more_notes() {
        let mut projection = Projection::default();
        projection.timeline(&page(&[])).unwrap();
        projection.view.borrow_mut().cached = true;
        projection.emit(json!({"type":"live-ended","relay":"wss://relay.example.org/","detail":"CLOSED blocked: denied"})).unwrap();
        let screen = String::from_utf8(frame(&projection.view.borrow(), 100, 12)).unwrap();
        assert!(screen.contains("live-ended") && screen.contains("blocked: denied"));
        assert!(!screen.contains("Waiting for live feed"), "{screen:?}");
    }

    #[test]
    fn history_warning_survives_profile_thread_and_reconnect_status() {
        let mut projection = Projection::default();
        projection.timeline(&page(&notes())).unwrap();
        projection.emit(json!({"type":"history-gap"})).unwrap();
        projection.emit(json!({"type":"history-request"})).unwrap();
        projection.emit(json!({"type":"history-request"})).unwrap();
        projection
            .emit(json!({"type":"profile","end":"eose"}))
            .unwrap();
        projection.view.borrow_mut().open_thread();
        projection
            .emit(json!({"type":"live-retry","relay":"ws://127.0.0.1:1","attempt":1,"limit":1}))
            .unwrap();
        let text = String::from_utf8(frame(&projection.view.borrow(), 240, 28)).unwrap();
        assert!(text.contains("1 unresolved gaps"));
        assert_eq!(text.matches("coverage unresolved").count(), 1);
        assert!(text.contains("last source ws://127.0.0.1:1"));
        for columns in [80, 120] {
            let normal = String::from_utf8(frame(&projection.view.borrow(), columns, 28)).unwrap();
            assert!(normal.contains("reconnect used 1/1"));
            assert!(normal.contains("1 unresolved gaps"));
        }

        let exact = String::from_utf8(frame(&projection.view.borrow(), 79, 28)).unwrap();
        assert!(exact.contains("history pending · 1 unresolved gaps"));
        let smaller = String::from_utf8(frame(&projection.view.borrow(), 78, 28)).unwrap();
        assert!(smaller.contains("history pending · gaps 1"));
        assert!(text.contains("reconnect used 1/1"));
        projection.view.borrow_mut().close_thread();
        projection.emit(json!({"type":"history-end","end":"interrupted","unresolved_repairs":[{"resolved":false}]})).unwrap();
        projection
            .emit(json!({"type":"live","end":"eose"}))
            .unwrap();
        let text = String::from_utf8(frame(&projection.view.borrow(), 240, 28)).unwrap();
        assert!(text.contains("history interrupted · 1 unresolved gaps"));
        let compact = String::from_utf8(frame(&projection.view.borrow(), 77, 28)).unwrap();
        assert!(compact.contains("reconnect used 1/1 · history interrupted · gaps 1"));
        projection.view.borrow_mut().history_gaps = 12;
        let brief = "coverage unresolved reconnect used 1/1 history interrupted gaps 12";
        let clipped = String::from_utf8(frame(&projection.view.borrow(), brief.len(), 28)).unwrap();
        assert!(!clipped.contains("gaps 1"));
        for columns in [brief.len() + 1, 72, 73] {
            let row = String::from_utf8(frame(&projection.view.borrow(), columns, 28)).unwrap();
            assert!(
                row.contains("gaps 12"),
                "partial gap count at {columns} columns"
            );
        }
        let narrow = String::from_utf8(frame(&projection.view.borrow(), 13, 8)).unwrap();
        assert!(narrow.contains("! unresolved"));
    }

    #[tokio::test]
    async fn verified_profile_projection_replaces_names_and_clears_unreadable_current() {
        let fixtures: Value =
            serde_json::from_str(include_str!("../dev/fixtures/x6-profiles.json")).unwrap();
        let bundle: Value =
            serde_json::from_str(include_str!("../dev/fixtures/bundle.json")).unwrap();
        let author = fixtures["first"]["pubkey"].as_str().unwrap();
        let verified = |value: &Value| {
            VerifiedEvent::try_from(serde_json::from_value::<Event>(value.clone()).unwrap())
                .unwrap()
        };
        // Sign each metadata variant and project the verified current slot.
        use nostr::prelude::{EventBuilder, FinalizeEvent, Keys, Kind, Timestamp};
        let keys = Keys::generate();
        let fallback_author = keys.public_key().to_hex();
        let mut fallback_store = EventStore::new();
        let mut fallback_watch = fallback_store.watch_profile(&fallback_author).unwrap();
        let mut fallback_projection = Projection::default();
        fallback_projection
            .profile(&fallback_watch.next().await.unwrap())
            .unwrap();
        for (index, content, expected) in [
            (0, r#"{"display_name":" \t","name":"Alice"}"#, Some("Alice")),
            (
                1,
                r#"{"display_name":"Display","name":"Alice"}"#,
                Some("Display"),
            ),
            (2, r#"{"display_name":" ","name":" \t"}"#, None),
            (3, r#"{"name":"Fallback"}"#, Some("Fallback")),
            (
                4,
                r#"{"display_name":"unix 9999999999"}"#,
                Some("unix 9999999999"),
            ),
        ] {
            let signed = EventBuilder::new(Kind::Metadata, content)
                .custom_created_at(Timestamp::from_secs(200 + index))
                .finalize(&keys)
                .unwrap();
            let value = serde_json::to_value(signed).unwrap();
            fallback_store.insert(verified(&value), None, u64::MAX);
            fallback_projection
                .profile(&fallback_watch.next().await.unwrap())
                .unwrap();
            let view = fallback_projection.view.borrow();
            let label = view.profile.as_ref().unwrap();
            assert_eq!(label.name.as_deref(), expected);
            assert_eq!(label.author, fallback_author);
            assert!(!label.unreadable);
        }
        let signed = EventBuilder::new(Kind::TextNote, "Signed note")
            .custom_created_at(Timestamp::from_secs(1700004001))
            .finalize(&keys)
            .unwrap();
        let note = verified(&serde_json::to_value(signed).unwrap());
        fallback_projection.timeline(&page(&[note])).unwrap();
        {
            let view = fallback_projection.view.borrow();
            let at = |cols| String::from_utf8(frame(&view, cols, 24)).unwrap();
            assert!(at(80).contains("unix 1700004001 · unix 9999999999"));
            assert!(at(28).contains("unix 1700004001"));
            assert!(!at(27).contains("unix"));
        }
        let mut store = EventStore::new();
        let mut watch = store.watch_profile(author).unwrap();
        let mut projection = Projection::default();
        projection
            .timeline(&page(&[verified(&bundle["root"])]))
            .unwrap();
        projection.profile(&watch.next().await.unwrap()).unwrap();
        for name in ["first", "newer"] {
            store.insert(verified(&fixtures[name]), None, u64::MAX);
            projection.profile(&watch.next().await.unwrap()).unwrap();
        }
        let current = fixtures["newer"]["id"].as_str().unwrap();
        store.insert(verified(&fixtures["stale"]), None, u64::MAX);
        assert_eq!(
            store
                .profile(author)
                .unwrap()
                .current()
                .unwrap()
                .as_event()
                .id,
            current
        );
        assert!(
            VerifiedEvent::try_from(
                serde_json::from_value::<Event>(fixtures["invalid"].clone()).unwrap()
            )
            .is_err()
        );
        let text = String::from_utf8(frame(&projection.view.borrow(), 120, 28)).unwrap();
        assert!(text.contains(r"X6_PROFILE_NEW\u{1b}[2J"));
        assert!(!text.contains("X6_PROFILE_STALE"));
        store.insert(verified(&fixtures["unreadable"]), None, u64::MAX);
        projection.profile(&watch.next().await.unwrap()).unwrap();
        let text = String::from_utf8(frame(&projection.view.borrow(), 120, 28)).unwrap();
        assert!(text.contains("profile metadata unreadable"));
        assert!(!text.contains("X6_PROFILE_NEW"));
    }

    #[test]
    fn full_note_scroll_is_bounded_unicode_safe_and_selection_stable() {
        use nostr::prelude::{EventBuilder, FinalizeEvent, Keys as SigningKeys, Kind, Timestamp};
        let content = format!("SCROLL_START {} SCROLL_END", "界αx".repeat(2000));
        let signed = EventBuilder::new(Kind::TextNote, content.clone())
            .custom_created_at(Timestamp::from_secs(500))
            .finalize(&SigningKeys::generate())
            .unwrap();
        let note = VerifiedEvent::try_from(
            serde_json::from_value::<Event>(serde_json::to_value(signed).unwrap()).unwrap(),
        )
        .unwrap();
        let timeline = page(&[note]);
        let mut view = View::default();
        view.timeline(&timeline);
        let selected = view.selected.clone();
        let mut keys = Keys::default();
        keys.consume(b"v", &mut view);
        assert!(view.full_note);
        keys.consume(b"J", &mut view);
        assert_eq!(view.note_offset, 1, "scroll key advances one line");
        keys.consume(b"K", &mut view);
        assert_eq!(view.note_offset, 0, "scroll key returns one line");
        assert!(
            String::from_utf8(frame(&view, 80, 24))
                .unwrap()
                .contains("SCROLL_START")
        );
        for width in [1, 2, 13, 80] {
            let wrapped = note_lines(&content, width);
            assert!(wrapped.len() <= content.chars().count() + 1);
            assert!(
                wrapped
                    .iter()
                    .all(|line| unicode_width::UnicodeWidthStr::width(line.as_str())
                        <= width.saturating_sub(1).max(1))
            );
            view.scroll_note(isize::MAX, width);
            assert_eq!(view.note_offset, wrapped.len() - 1);
            keys.consume_sized(b"J", &mut view, width);
            assert_eq!(view.note_offset, wrapped.len() - 1);
            keys.consume_sized(b"JJJK", &mut view, width);
            assert_eq!(
                view.note_offset,
                wrapped.len() - 2,
                "batch preserves ordered saturation"
            );
            view.scroll_note(isize::MIN, width);
            assert_eq!(view.note_offset, 0);
        }
        assert_eq!(
            note_lines(&content, 80).concat(),
            content,
            "full text survives beyond 4096 characters"
        );
        view.scroll_note(isize::MAX, 80);
        assert!(
            String::from_utf8(frame(&view, 80, 24))
                .unwrap()
                .contains("SCROLL_END")
        );
        let offset = view.note_offset;
        view.timeline(&timeline);
        assert_eq!(view.selected, selected);
        assert_eq!(view.note_offset, offset);
        keys.consume(b"k", &mut view);
        assert_eq!(view.note_offset, offset, "clamped identity retains offset");
        // Both notes are long: clamping to a short sibling must not hide a lost reset.
        let sibling = EventBuilder::new(Kind::TextNote, format!("SECOND {content}"))
            .custom_created_at(Timestamp::from_secs(499))
            .finalize(&SigningKeys::generate())
            .unwrap();
        let sibling = VerifiedEvent::try_from(
            serde_json::from_value::<Event>(serde_json::to_value(sibling).unwrap()).unwrap(),
        )
        .unwrap();
        let with_siblings = vec![sibling, timeline.events[0].clone()];
        view.timeline(&page(&with_siblings));
        keys.consume(b"j", &mut view);
        assert_ne!(view.selected, selected);
        assert_eq!(view.note_offset, 0, "selection navigation resets offset");
        keys.consume(b"k", &mut view);
        assert_eq!(view.selected, selected);
        keys.consume(b"b", &mut view);
        assert!(!view.full_note);
        assert_eq!(view.selected, selected);
        assert!(!note_lines("safe\x1b[2J", 80).concat().contains('\x1b'));
        let mut child = View::default();
        child.timeline(&timeline);
        child.full_note = true;
        view.thread = Some(Box::new(child));
        let generation = view.generation;
        keys.consume(b"b", &mut view);
        assert!(view.thread.is_some());
        assert!(!view.thread.as_ref().unwrap().full_note);
        assert!(view.generation > generation);
        view.thread.as_mut().unwrap().full_note = true;
        keys.consume(&[27], &mut view);
        keys.escape(&mut view);
        assert!(view.thread.is_some());
        assert!(!view.thread.as_ref().unwrap().full_note);
    }

    #[test]
    fn full_note_cache_bounds_combining_control_runs_and_frame_work() {
        use nostr::prelude::{EventBuilder, FinalizeEvent, Keys as SigningKeys, Kind, Timestamp};
        let keys = SigningKeys::generate();
        for (content, expected) in [
            (
                format!("head{}tail", "\u{301}".repeat(120000)),
                format!("head{}tail", "\u{301}".repeat(120000)),
            ),
            (
                format!("head{}tail", "\x1b".repeat(32768)),
                format!("head{}tail", "\\u{1b}".repeat(32768)),
            ),
        ] {
            let signed = EventBuilder::new(Kind::TextNote, content)
                .custom_created_at(Timestamp::from_secs(500))
                .finalize(&keys)
                .unwrap();
            let note = VerifiedEvent::try_from(
                serde_json::from_value::<Event>(serde_json::to_value(signed).unwrap()).unwrap(),
            )
            .unwrap();
            let timeline = page(&[note]);
            let mut view = View::default();
            view.timeline(&timeline);
            let mut input = Keys::default();
            input.consume(b"v", &mut view);
            input.consume(&[b'J'; 128], &mut view);
            input.consume(&[b'K'; 128], &mut view);
            view.timeline(&timeline);
            let painted = frame(&view, 80, 24);
            assert_eq!(
                view.note_builds.get(),
                1,
                "layout reused for keys and paint"
            );
            assert!(
                painted.len() <= 24 * (80 * 4 + 64),
                "zero-width content cannot inflate frame"
            );
            input.consume(b"k", &mut view);
            assert_eq!(
                view.note_builds.get(),
                1,
                "clamped selection does not rebuild"
            );
            for columns in [1, 2, 13, 240] {
                let painted = frame(&view, columns, 8);
                assert!(
                    painted.len() <= 8 * (columns * 4 + 64),
                    "viewport bounds frame bytes"
                );
                view.with_note(columns, |layout| {
                    assert_eq!(layout.text, expected, "all accepted text retained");
                    assert!(layout.checkpoints.len() <= layout.lines / 128 + 1);
                    let mut recovered = String::new();
                    for offset in (0..layout.lines).step_by(31) {
                        recovered.push_str(&layout.window(offset, 31).concat());
                    }
                    assert_eq!(recovered, expected, "soft wraps preserve every scalar");
                })
                .unwrap();
            }
            let mut cold = View::default();
            cold.timeline(&timeline);
            assert!(Keys::default().consume(b"vJq", &mut cold));
            assert_eq!(
                cold.note_builds.get(),
                0,
                "quit does not format deferred keys"
            );
        }
    }

    #[test]
    fn full_note_batches_drain_hidden_scroll_before_escape() {
        use nostr::prelude::{EventBuilder, FinalizeEvent, Keys as SigningKeys, Kind, Timestamp};
        let signed = EventBuilder::new(Kind::TextNote, "long text ".repeat(2000))
            .custom_created_at(Timestamp::from_secs(500))
            .finalize(&SigningKeys::generate())
            .unwrap();
        let note = VerifiedEvent::try_from(
            serde_json::from_value::<Event>(serde_json::to_value(signed).unwrap()).unwrap(),
        )
        .unwrap();
        let timeline = page(&[note]);
        let mut view = View::default();
        view.timeline(&timeline);
        let mut input = Keys::default();
        input.consume(b"vJt", &mut view);
        assert!(
            view.pending_scroll.is_empty(),
            "hidden feed scroll drained each batch"
        );
        assert_eq!(view.note_offset, 1);
        for _ in 0..1024 {
            input.consume(b"bJt", &mut view);
            assert!(
                view.pending_scroll.is_empty(),
                "hidden feed scroll drained each batch"
            );
            assert!(view.thread.as_ref().unwrap().pending_scroll.is_empty());
        }
        assert_eq!(view.note_builds.get(), 1);
        view.thread.as_mut().unwrap().timeline(&timeline);
        input.consume_sized(b"vJ", &mut view, 13);
        assert_eq!(
            view.note_builds.get(),
            1,
            "empty hidden view does not reflow"
        );
        assert_eq!(view.thread.as_ref().unwrap().note_offset, 1);
        assert!(view.thread.as_ref().unwrap().pending_scroll.is_empty());
        let offset = view.note_offset;
        input.consume(&[27], &mut view);
        input.escape(&mut view);
        assert!(view.thread.is_some());
        assert!(!view.thread.as_ref().unwrap().full_note);
        assert_eq!(
            view.note_offset, offset,
            "standalone escape cannot replay stale scroll"
        );
        input.consume(&[27], &mut view);
        input.escape(&mut view);
        assert!(view.thread.is_none());
        assert!(view.pending_scroll.is_empty());
        input.consume(b"K", &mut view);
        assert_eq!(
            view.note_offset,
            offset - 1,
            "no deferred scroll after escape"
        );
    }

    #[test]
    fn full_note_tiny_frames_keep_one_content_cell() {
        use nostr::prelude::{
            EventBuilder, FinalizeEvent, Keys as SigningKeys, Kind, Tag, Timestamp,
        };
        let parent =
            VerifiedEvent::try_from(serde_json::from_str::<Event>(NOTE.trim()).unwrap()).unwrap();
        let signed = EventBuilder::new(Kind::TextNote, "界")
            .tags([Tag::parse(["e", parent.as_event().id.as_str(), "", "reply"]).unwrap()])
            .custom_created_at(Timestamp::from_secs(500))
            .finalize(&SigningKeys::generate())
            .unwrap();
        let note = VerifiedEvent::try_from(
            serde_json::from_value::<Event>(serde_json::to_value(signed).unwrap()).unwrap(),
        )
        .unwrap();
        for reply in [false, true] {
            let mut view = View::default();
            view.timeline(&page(std::slice::from_ref(&parent)));
            view.continuity = "coverage unresolved".into();
            if reply {
                let mut child = View {
                    root_id: Some(parent.as_event().id.clone()),
                    full_note: true,
                    ..Default::default()
                };
                child.timeline(&page(&[parent.clone(), note.clone()]));
                child.selected = Some(note.as_event().id.clone());
                view.thread = Some(Box::new(child));
            } else {
                view.timeline(&page(std::slice::from_ref(&note)));
                view.full_note = true;
            }
            for (index, columns) in [2, 3, 4, 5, 6, 13].into_iter().enumerate() {
                let indent = if reply {
                    [0, 1, 2, 3, 4, 4][index]
                } else {
                    [0, 1, 2, 2, 2, 2][index]
                };
                let glyph = if columns - 1 - indent < 2 { "?" } else { "界" };
                let painted = String::from_utf8(frame(&view, columns, 8)).unwrap();
                assert!(
                    painted.contains(&format!("\x1b[4;1H{}{glyph}\x1b[0m", " ".repeat(indent))),
                    "tiny full-note content survives indentation"
                );
                assert!(
                    painted.contains(&format!(
                        "\x1b[6;1H{}\x1b[0m",
                        &"! unresolved"[..columns - 1]
                    )),
                    "tiny unresolved warning stays visible"
                );
            }
            assert!(String::from_utf8(frame(&view, 2, 1)).unwrap().contains('!'));
            assert!(!String::from_utf8(frame(&view, 1, 1)).unwrap().contains('!'));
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
            crate::run_inner(
                config,
                crate::Recovered { store, gaps: None },
                &mut output,
                stop,
                rx,
                std::future::pending(),
            ),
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
        let store = crate::Recovered::start(&config, store).unwrap();
        let runtime = crate::run_inner(config, store, &mut output, stop, rx, async { Ok(()) });
        tokio::time::timeout(Duration::from_secs(3), async {
            let (result, ()) = tokio::join!(runtime, server);
            result.unwrap();
        })
        .await
        .unwrap();
        std::fs::remove_file(cache).unwrap();
    }

    mod nested {
        use super::super::thread_tests::{assert_closed_inert, command, fixtures, verified};
        use super::*;
        use crate::thread::Update;

        #[tokio::test(start_paused = true)]
        async fn nested_view_distinguishes_missing_parent_from_bounded_page() {
            use nostr::prelude::{EventBuilder, FinalizeEvent, Kind, Tag, Timestamp};

            async fn snapshot(
                output: &mut Projection,
                selected: &VerifiedEvent,
                notes: &[VerifiedEvent],
                expected: usize,
            ) -> String {
                let mut store = EventStore::new();
                for note in notes {
                    store.insert(note.clone(), None, u64::MAX);
                }
                let generation = output.view.borrow().thread_generation;
                let (client, owner) = applecider::sdk::WebSocketClient::open(
                    store,
                    Capacity::new(1).unwrap(),
                    || 2_000_000_000,
                );
                let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
                // Drive the actual local snapshot without granting a relay.
                let read = async {
                    let worker = crate::thread::run(
                        client,
                        vec![],
                        selected.clone(),
                        generation,
                        true,
                        Duration::from_secs(1),
                        tx,
                    );
                    tokio::select! {
                        update = rx.recv() => update.unwrap(),
                        () = worker => panic!("nested view ended before its first snapshot"),
                    }
                };
                let (update, _) = tokio::time::timeout(Duration::from_secs(2), async {
                    tokio::join!(read, owner)
                })
                .await
                .unwrap();
                output.thread_update(update).unwrap();
                output
                    .thread_update(Update::Status(generation, "Reply refresh ended".into()))
                    .unwrap();
                let text = String::from_utf8(frame(&output.view.borrow(), 120, 28)).unwrap();
                let id = &selected.as_event().id[..12];
                assert!(text.contains(&format!("nested replies · root {id}")));
                assert!(text.contains(&format!("\x1b[2;1H{expected} notes ")));
                assert!(text.contains(&format!("selected {id}")));
                assert!(text.contains("Reply refresh ended"));
                text.to_ascii_lowercase()
            }

            let root = verified(&fixtures().0["root"]);
            let input: Value =
                serde_json::from_str(include_str!("../dev/fixtures/nested.json")).unwrap();
            let parent = verified(&input["direct"]);
            let child = verified(&input["nested"]);
            let signer = nostr::prelude::Keys::generate();
            let mention = |i: u64| {
                let event = EventBuilder::new(Kind::TextNote, "Mention only")
                    .tag(Tag::parse(["e", &root.as_event().id, "", "mention"]).unwrap())
                    .custom_created_at(Timestamp::from_secs(1_700_004_000 + i))
                    .finalize(&signer)
                    .unwrap();
                verified(&serde_json::to_value(event).unwrap())
            };
            let mut output = Projection::default();
            let mut keys = Keys::default();
            output.timeline(&page(std::slice::from_ref(&root))).unwrap();
            command(&mut keys, &output, b"n");

            for unrelated in [verified(&input["broken"]), mention(0)] {
                let text = snapshot(&mut output, &root, &[unrelated], 1).await;
                assert!(!text.contains("missing"));
            }

            let descendant = |id: &str| {
                let event = EventBuilder::new(Kind::TextNote, "Other branch")
                    .tag(Tag::parse(["e", &root.as_event().id, "", "root"]).unwrap())
                    .tag(Tag::parse(["e", id, "", "reply"]).unwrap())
                    .tag(Tag::parse(["e", &parent.as_event().id, "", "mention"]).unwrap())
                    .finalize(&signer)
                    .unwrap();
                verified(&serde_json::to_value(event).unwrap())
            };
            let invalid = verified(&input["broken"]);
            let indirect = descendant(&invalid.as_event().id);
            let text = snapshot(&mut output, &root, &[invalid, indirect.clone()], 1).await;
            assert!(!text.contains("missing") && !text.contains("bounded"));

            let mut replies = vec![child.clone(), verified(&input["deep"]), child.clone()];
            let text = snapshot(&mut output, &root, &replies, 1).await;
            assert!(!text.contains("second level"));
            assert!(text.contains("missing parent in these results"));
            // The last column stays blank. Never clip a notice halfway through.
            let full = text
                .split_once("\x1b[2;1h")
                .unwrap()
                .1
                .split_once("\x1b[0m")
                .unwrap()
                .0;
            let width = full.chars().count();
            let at = |cols| String::from_utf8(frame(&output.view.borrow(), cols, 8)).unwrap();
            assert!(at(width + 1).contains("Missing parent in these results"));
            assert!(!at(width).contains("in these result"));
            assert!(!text.contains("bounded"));

            let mut partial = replies.clone();
            partial.push(verified(&input["single"]));
            snapshot(&mut output, &root, &partial, 2).await;
            for cols in [56, 63, 80, 120] {
                let text = String::from_utf8(frame(&output.view.borrow(), cols, 8)).unwrap();
                for shown in ["2 notes", "1 new", "1/2", "Missing parent"] {
                    assert!(text.contains(shown), "{cols}: missing {shown}");
                }
                assert!(text.contains(&format!("selected {}", &root.as_event().id[..12])));
            }

            let narrow = String::from_utf8(frame(&output.view.borrow(), 50, 8)).unwrap();
            assert!(narrow.contains(&format!("selected {}", &root.as_event().id[..12])));
            assert!(narrow.contains("Missing parent") && narrow.contains("1 new"));
            replies.push(parent.clone());
            let text = snapshot(&mut output, &root, &replies, 4).await;
            assert!(text.contains("reply depth 3"));
            assert!(text.contains("third level") && !text.contains("missing"));

            let mut edge = vec![child.clone()];
            edge.extend((0..48).map(mention));
            let text = snapshot(&mut output, &root, &edge, 1).await;
            assert!(text.contains("missing parent") && !text.contains("bounded"));

            // The child and 49 newer mentions push the cached parent off this page.
            let mut crowded = vec![parent.clone(), child.clone()];
            crowded.extend((0..49).map(mention));
            let text = snapshot(&mut output, &root, &crowded, 1).await;
            assert!(text.contains("bounded page · parent unknown"));
            assert!(!text.contains("missing"));

            command(&mut keys, &output, b"b");
            output
                .timeline(&page(std::slice::from_ref(&parent)))
                .unwrap();
            command(&mut keys, &output, b"n");
            let text = snapshot(&mut output, &parent, &[child, indirect], 2).await;
            assert!(text.contains("reply depth 1"));
            assert!(text.contains("second level") && !text.contains("missing"));
        }

        #[test]
        fn nested_view_orders_verified_parents_and_keeps_stale_pages_out() {
            let (bundle, _) = fixtures();
            let root = verified(&bundle["root"]);
            let input: Value =
                serde_json::from_str(include_str!("../dev/fixtures/nested.json")).unwrap();
            let mut store = EventStore::new();
            let size = Capacity::new(50).unwrap();
            let query = crate::thread::filter(&root.as_event().id);
            for name in ["nested", "deep", "broken", "unrelated", "cross", "single"] {
                store.insert(verified(&input[name]), None, u64::MAX);
            }
            let mut pending = store.timeline(&query, size);
            assert_eq!(crate::thread::conversation(&root, &mut pending).0, [0, 1]);
            assert_eq!(pending.events[1].as_event().id, input["single"]["id"]);
            store.insert(verified(&input["direct"]), None, u64::MAX);
            let mut page = store.timeline(&query, size);
            let (depths, notice) = crate::thread::conversation(&root, &mut page);
            assert_eq!(depths, [0, 1, 1, 2, 3]);
            let ids = page
                .events
                .iter()
                .map(|e| e.as_event().id.clone())
                .collect::<Vec<_>>();
            assert_eq!(
                json!(ids),
                json!([
                    root.as_event().id,
                    input["single"]["id"],
                    input["direct"]["id"],
                    input["nested"]["id"],
                    input["deep"]["id"]
                ])
            );
            let mut projection = Projection::default();
            projection.timeline(&pending).unwrap();
            let mut keys = Keys::default();
            command(&mut keys, &projection, b"n");
            let generation = projection.view.borrow().thread_generation;
            let callback = Update::Nested(generation, page, depths, notice);
            projection.thread_update(callback.clone()).unwrap();
            let screen = String::from_utf8(frame(&projection.view.borrow(), 120, 28)).unwrap();
            assert!(screen.contains("reply depth 3") && screen.contains("Third level"));
            command(&mut keys, &projection, b"jjjjv");
            let full = String::from_utf8(frame(&projection.view.borrow(), 120, 28)).unwrap();
            assert!(full.contains("reply depth 3") && full.contains("Third level"));
            command(&mut keys, &projection, b"b");
            assert!(projection.view.borrow().thread.is_some());
            command(&mut keys, &projection, b"b");
            assert_closed_inert(&mut projection, &callback, "nested after close");
            command(&mut keys, &projection, b"n");
            assert_closed_inert(&mut projection, &callback, "nested after reopen");
        }

        #[test]
        fn selected_reply_keeps_its_original_root_in_both_views() {
            let (bundle, _) = fixtures();
            let top = verified(&bundle["root"]);
            let input: Value =
                serde_json::from_str(include_str!("../dev/fixtures/nested.json")).unwrap();
            let conflicts: Value =
                serde_json::from_str(include_str!("../dev/fixtures/nested-conflict.json")).unwrap();
            let mut store = EventStore::new();
            for (index, (selected, child)) in [
                (top, verified(&input["direct"])),
                (verified(&input["direct"]), verified(&input["nested"])),
            ]
            .into_iter()
            .enumerate()
            {
                let conflict = verified(&conflicts[index]);
                store.insert(conflict.clone(), None, u64::MAX);
                store.insert(child.clone(), None, u64::MAX);
                let query = crate::thread::filter(&selected.as_event().id);
                let mut page = store.timeline(&query, Capacity::new(50).unwrap());
                assert_eq!(page.events.len(), 2);
                assert_eq!(crate::thread::conversation(&selected, &mut page).0, [0, 1]);
                assert_eq!(page.events[1].as_event().id, child.as_event().id);
                assert!(crate::thread::direct(&child, &selected));
                assert!(!crate::thread::direct(&conflict, &selected));
            }
        }

        #[test]
        fn nested_window_keeps_selected_root_and_newest_49_siblings() {
            use nostr::prelude::{EventBuilder, FinalizeEvent, Kind, Tag, Timestamp};
            let root = verified(&fixtures().0["root"]);
            let keys = nostr::prelude::Keys::generate();
            let mut store = EventStore::new();
            for i in 1..=51 {
                let event = EventBuilder::new(Kind::TextNote, format!("Reply {i}"))
                    .tag(Tag::parse(["e", &root.as_event().id, "", "reply"]).unwrap())
                    .custom_created_at(Timestamp::from_secs(i))
                    .finalize(&keys)
                    .unwrap();
                store.insert(
                    verified(&serde_json::to_value(event).unwrap()),
                    None,
                    u64::MAX,
                );
            }
            let mut page = store.timeline(
                &crate::thread::filter(&root.as_event().id),
                Capacity::new(50).unwrap(),
            );
            let mut exact = page.clone();
            exact.events.truncate(49);
            assert_eq!(crate::thread::conversation(&root, &mut exact).1, None);
            // The last visible sibling can itself have a child beyond the limit.
            let parent = &exact.events.last().unwrap().as_event().id;
            let reply = EventBuilder::new(Kind::TextNote, "Beyond the window")
                .tag(Tag::parse(["e", &root.as_event().id, "", "root"]).unwrap())
                .tag(Tag::parse(["e", parent, "", "reply"]).unwrap())
                .finalize(&keys)
                .unwrap();
            let mut branch = page.clone();
            branch.events[49] = verified(&serde_json::to_value(reply).unwrap());
            assert_eq!(
                crate::thread::conversation(&root, &mut branch).1,
                Some(crate::thread::Notice::BoundedView)
            );
            let (depths, notice) = crate::thread::conversation(&root, &mut page);
            assert_eq!(notice, Some(crate::thread::Notice::BoundedView));
            let mut output = Projection::default();
            output
                .timeline(&self::page(std::slice::from_ref(&root)))
                .unwrap();
            command(&mut Keys::default(), &output, b"n");
            let g = output.view.borrow().thread_generation;
            output
                .thread_update(Update::Nested(g, page.clone(), depths.clone(), notice))
                .unwrap();
            let render = |cols| String::from_utf8(frame(&output.view.borrow(), cols, 28)).unwrap();
            assert!(render(120).contains("Bounded view · 50 notes"));
            let id = &root.as_event().id[..12];
            for cols in [55, 56] {
                assert!(
                    render(cols)
                        .contains(&format!("50 notes 0 new 1/50 selected {id} Bounded view"))
                );
            }
            assert!(render(54).contains(&format!("50 notes 0 new Bounded view · selected {id}")));
            assert_eq!(depths.len(), 50);
            assert_eq!(depths[0], 0);
            assert_eq!(&depths[1..], &[1; 49]);
            assert_eq!(page.events[0].as_event().id, root.as_event().id);
            assert_eq!(
                page.events
                    .iter()
                    .skip(1)
                    .map(|e| e.as_event().created_at)
                    .collect::<Vec<_>>(),
                (3..=51).rev().collect::<Vec<_>>()
            );
        }
    }

    #[test]
    fn secondary_projection_keeps_identity_selection_and_rejects_stale_generations() {
        let primary = notes();
        let secondary = notes();
        let mut output = Projection::default();
        output.timeline(&page(&primary[..1])).unwrap();
        let (ui, mut ui_rx) = tokio::sync::mpsc::channel(256);
        let (thread, mut thread_rx) = tokio::sync::mpsc::channel(256);
        {
            let mut view = output.view.borrow_mut();
            view.secondary_author = Some(secondary[0].as_event().pubkey.clone());
            view.ui_sender = Some(ui);
            view.commands = Some(thread);
            view.profile = Some(ProfileLabel {
                author: primary[0].as_event().pubkey.clone(),
                name: Some("PRIMARY_ONLY_PROFILE".into()),
                unreadable: false,
            });
        }
        assert!(
            String::from_utf8(frame(&output.view.borrow(), 120, 28))
                .unwrap()
                .contains("PRIMARY_ONLY_PROFILE")
        );
        output
            .secondary_timeline(0, &page(&secondary[..2]))
            .unwrap();
        let selected_primary = output.view.borrow().selected.clone();
        let mut keys = Keys::default();
        keys.consume(b"a", &mut output.view.borrow_mut());
        assert!(matches!(
            ui_rx.try_recv().unwrap(),
            crate::ui_command::Command::Secondary {
                generation: 1,
                open: true
            }
        ));
        let selected_secondary = output
            .view
            .borrow()
            .secondary
            .as_ref()
            .unwrap()
            .selected
            .clone();
        let text = String::from_utf8(frame(&output.view.borrow(), 120, 28)).unwrap();
        assert!(text.contains("secondary author"));
        assert!(text.contains(&secondary[0].as_event().pubkey[..12]));
        assert!(
            !text.contains("PRIMARY_ONLY_PROFILE"),
            "primary profile must never label a secondary author"
        );
        output.timeline(&page(&primary[..2])).unwrap();
        assert!(
            String::from_utf8(frame(&output.view.borrow(), 120, 28))
                .unwrap()
                .contains("Feed: 1 new")
        );
        keys.consume(b"t", &mut output.view.borrow_mut());
        match thread_rx.try_recv().unwrap() {
            crate::thread::Command::Open { root, .. } => {
                assert_eq!(Some(&root.as_event().id), selected_secondary.as_ref())
            }
            _ => panic!("secondary thread must use selected verified root"),
        }
        keys.consume(b"b", &mut output.view.borrow_mut());
        assert!(output.view.borrow().secondary.is_some());
        assert!(matches!(
            thread_rx.try_recv().unwrap(),
            crate::thread::Command::Close
        ));
        keys.consume(b"b", &mut output.view.borrow_mut());
        assert!(matches!(
            ui_rx.try_recv().unwrap(),
            crate::ui_command::Command::Secondary {
                generation: 2,
                open: false
            }
        ));
        let generation = output.view.borrow().generation;
        output.secondary_timeline(1, &page(&primary)).unwrap();
        assert_eq!(
            output.view.borrow().generation,
            generation,
            "closed secondary callback changed primary view"
        );
        assert_eq!(output.view.borrow().selected, selected_primary);
        keys.consume(b"a", &mut output.view.borrow_mut());
        assert!(matches!(
            ui_rx.try_recv().unwrap(),
            crate::ui_command::Command::Secondary {
                generation: 3,
                open: true
            }
        ));
        output
            .secondary_timeline(1, &page(&secondary[2..]))
            .unwrap();
        assert_eq!(
            output.view.borrow().secondary.as_ref().unwrap().selected,
            selected_secondary,
            "old generation leaked into reopened view"
        );
        assert!(
            output.secondary_timeline(3, &page(&primary)).is_err(),
            "active secondary projection accepted wrong author"
        );
        output
            .secondary_timeline(3, &page(&secondary[2..]))
            .unwrap();
        assert_ne!(
            output.view.borrow().secondary.as_ref().unwrap().selected,
            selected_secondary,
            "current secondary generation did not progress"
        );
    }
    #[test]
    fn secondary_close_echo_cannot_label_a_new_open_generation_closed() {
        let primary = notes();
        let secondary = notes();
        let mut output = Projection::default();
        output.timeline(&page(&primary)).unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::channel(256);
        {
            let mut view = output.view.borrow_mut();
            view.secondary_author = Some(secondary[0].as_event().pubkey.clone());
            view.ui_sender = Some(tx);
        }
        output
            .secondary_timeline(0, &page(&secondary[..1]))
            .unwrap();
        let mut keys = Keys::default();
        keys.consume(b"aba", &mut output.view.borrow_mut());
        let commands = (0..3).map(|_| rx.try_recv().unwrap()).collect::<Vec<_>>();
        assert!(matches!(
            commands.as_slice(),
            [
                crate::ui_command::Command::Secondary {
                    generation: 1,
                    open: true
                },
                crate::ui_command::Command::Secondary {
                    generation: 2,
                    open: false
                },
                crate::ui_command::Command::Secondary {
                    generation: 3,
                    open: true
                },
            ]
        ));
        let pending = output
            .view
            .borrow()
            .secondary
            .as_ref()
            .unwrap()
            .status
            .clone();
        assert!(pending.contains("connecting"));
        output
            .emit(json!({"type":"secondary-closed","scope":"secondary","local_cancelled":true}))
            .unwrap();
        assert_eq!(
            output.view.borrow().secondary.as_ref().unwrap().status,
            pending,
            "prior close echo changed stalled reopened secondary"
        );
        output.secondary_timeline(3, &page(&secondary)).unwrap();
        let view = output.view.borrow();
        let child = view.secondary.as_ref().unwrap();
        assert_eq!(child.page.as_ref().unwrap().events.len(), secondary.len());
        assert_eq!(
            child.selected.as_deref(),
            Some(secondary[0].as_event().id.as_str())
        );
        let text = String::from_utf8(frame(&view, 120, 28)).unwrap();
        assert!(!text.contains("secondary-closed"));
    }

    #[test]
    fn late_history_key_keeps_terminal_status_and_creates_no_command() {
        for end in ["budget", "deadline", "traversal-ended", "interrupted"] {
            let mut output = Projection::default();
            output.timeline(&page(&notes())).unwrap();
            let (tx, mut rx) = tokio::sync::mpsc::channel(256);
            {
                let mut view = output.view.borrow_mut();
                view.manual_history = true;
                view.ui_sender = Some(tx);
            }
            output
                .emit(json!({"type":"history-end","end":end,"unresolved_repairs":[]}))
                .unwrap();
            let status = output.view.borrow().status.clone();
            Keys::default().consume(b"h", &mut output.view.borrow_mut());
            assert_eq!(
                output.view.borrow().status,
                status,
                "late h claimed a request after terminal history outcome"
            );
            assert!(
                matches!(
                    rx.try_recv(),
                    Err(tokio::sync::mpsc::error::TryRecvError::Empty)
                ),
                "late h emitted an unusable command"
            );
            let text = String::from_utf8(frame(&output.view.borrow(), 120, 28)).unwrap();
            assert!(text.contains(&format!("history {end}")));
            assert!(!text.contains("Primary history requested"));
        }
    }
    #[test]
    fn primary_live_outcomes_remain_scoped_inside_secondary_view() {
        let primary = notes();
        let secondary = notes();
        let mut output = Projection::default();
        output.timeline(&page(&primary)).unwrap();
        output.view.borrow_mut().secondary_author = Some(secondary[0].as_event().pubkey.clone());
        output.secondary_timeline(0, &page(&secondary)).unwrap();
        for (record, outcome) in [
            (
                json!({"type":"live-retry","relay":"ws://127.0.0.1:1","attempt":1,"limit":1}),
                "reconnect used 1/1",
            ),
            (
                json!({"type":"live-exhausted","relay":"ws://127.0.0.1:1","attempts":1,"limit":1}),
                "budget exhausted",
            ),
        ] {
            output.emit(record).unwrap();
            output.view.borrow_mut().open_secondary();
            let text = String::from_utf8(frame(&output.view.borrow(), 120, 28)).unwrap();
            assert!(
                text.contains(&format!("primary live {outcome}")),
                "ambiguous primary outcome in another author's view: {text}"
            );
            assert!(!text.contains("secondary source interrupted"));
            let narrow = String::from_utf8(frame(&output.view.borrow(), 13, 8)).unwrap();
            assert!(narrow.contains("! unresolved"));
            output.view.borrow_mut().close_secondary();
            let text = String::from_utf8(frame(&output.view.borrow(), 80, 28)).unwrap();
            assert!(text.contains(outcome), "default feed outcome lost: {text}");
        }
    }

    #[test]
    fn secondary_view_shows_the_ready_history_key_at_63_columns() {
        use super::thread_tests::{fixtures, verified};

        let (bundle, extra) = fixtures();
        let primary = verified(&bundle["root"]);
        let secondary = verified(&extra["events"]["cross"]);
        let mut output = Projection::default();
        output.timeline(&page(&[primary])).unwrap();
        output.view.borrow_mut().manual_history = true;
        output.view.borrow_mut().secondary_author = Some(secondary.as_event().pubkey.clone());
        output.secondary_timeline(0, &page(&[secondary])).unwrap();
        output.view.borrow_mut().open_secondary();
        output.emit(json!({"type":"history-ready"})).unwrap();

        let at = |output: &Projection, cols, rows| {
            String::from_utf8(frame(&output.view.borrow(), cols, rows)).unwrap()
        };
        for cols in [56, 80, 120, 63, 60, 61] {
            let text = at(&output, cols, 8);
            let row = |n: usize| {
                text.split_once(&format!("\x1b[{n};1H"))
                    .unwrap()
                    .1
                    .split_once("\x1b[0m")
                    .unwrap()
                    .0
            };
            let warning = row(6);
            let keys = row(8);
            assert!(row(1).contains("secondary author"));
            assert!(row(3).starts_with("\x1b[7m> by "));
            assert!(row(7).starts_with("Status: "));
            for part in ["coverage unresolved", "primary history ready", "gaps 0"] {
                assert!(warning.contains(part), "{cols}: {warning:?}");
            }
            for key in ["q quit", "back", "j/k", "[/] pages", "replies", "n nested"] {
                assert!(keys.contains(key), "{cols}: {keys:?}");
            }
            assert_eq!(warning.contains("h next page"), cols >= 61, "{warning:?}");
            if cols >= 63 {
                assert!(keys.contains("g newest"));
            }
            if cols >= 80 {
                assert!(keys.contains("v full"));
            }
        }

        {
            let mut view = output.view.borrow_mut();
            view.cached = true;
            view.editor = Some(draft_editor());
        }
        let mut keys = Keys::default();
        keys.consume(b"ch", &mut output.view.borrow_mut());
        for cols in [63, 80, 120] {
            let text = at(&output, cols, 8);
            assert!(text.contains("Editing unsigned reply"));
            assert!(text.contains("primary history ready") && text.contains("gaps 0"));
            assert!(!text.contains("h next page") && !text.contains("h history"));
        }
        keys.consume(b"\x07", &mut output.view.borrow_mut());
        assert!(at(&output, 63, 8).contains("h next page"));

        let tiny = at(&output, 13, 8);
        assert!(tiny.contains("\x1b[6;1H! unresolved\x1b[0m"));
        assert!(tiny.ends_with("\x1b[8;1Hq quit\x1b[0m"));
        assert!(at(&output, 31, 1).ends_with("coverage unresolved\x1b[0m"));
        for record in [
            json!({"type":"history-request"}),
            json!({"type":"history-end","end":"traversal-ended"}),
        ] {
            output.emit(record).unwrap();
            let text = at(&output, 63, 8);
            assert!(!text.contains("h next page") && !text.contains("h history"));
        }
    }

    #[test]
    fn primary_retry_exhaustion_outweighs_the_history_hint() {
        let notes = notes();
        let mut output = Projection::default();
        output.timeline(&page(&notes)).unwrap();
        output.view.borrow_mut().manual_history = true;
        output.view.borrow_mut().secondary_author = Some(notes[0].as_event().pubkey.clone());
        output.secondary_timeline(0, &page(&notes)).unwrap();
        output.view.borrow_mut().open_secondary();
        output
            .emit(json!({"type":"live-exhausted","relay":"ws://127.0.0.1:2"}))
            .unwrap();
        for _ in 0..10 {
            output.emit(json!({"type":"history-gap"})).unwrap();
        }
        output.emit(json!({"type":"history-ready"})).unwrap();
        let view = output.view.borrow();
        let at = |cols| String::from_utf8(frame(&view, cols, 28)).unwrap();
        let wide = at(120);
        assert!(wide.contains("primary history ready · h next page · gaps 10 · budget exhausted"));
        let compact = at(80);
        assert!(
            compact.contains("coverage unresolved primary history ready gaps 10 budget exhausted")
        );
        assert!(!compact.contains("secondary interrupted"));
        assert!(at(56).contains("primary history ready gaps 10"));
    }

    #[test]
    fn secondary_interruption_survives_wide_characters_in_the_primary_url() {
        let notes = notes();
        let mut output = Projection::default();
        output.timeline(&page(&notes)).unwrap();
        output.view.borrow_mut().secondary_author = Some(notes[0].as_event().pubkey.clone());
        output.secondary_timeline(0, &page(&notes)).unwrap();
        output.view.borrow_mut().open_secondary();
        output.emit(json!({"type":"secondary-live-ended"})).unwrap();
        for (repeats, columns) in [(7, 132), (21, 160)] {
            let relay = format!("ws://127.0.0.1:1234/{}", "👍🏽".repeat(repeats));
            output
                .emit(json!({"type":"live-exhausted","relay":relay}))
                .unwrap();
            let wide = String::from_utf8(frame(&output.view.borrow(), 240, 28)).unwrap();
            assert!(wide.contains(&format!(
                "last source {relay} · secondary source interrupted"
            )));
            let narrow = String::from_utf8(frame(&output.view.borrow(), columns, 28)).unwrap();
            assert!(narrow.contains("primary live budget exhausted · secondary interrupted"));
        }
    }

    #[test]
    fn secondary_failure_scope_survives_reopen_without_marking_primary_failed() {
        let primary = notes();
        let secondary = notes();
        let mut output = Projection::default();
        output.timeline(&page(&primary)).unwrap();
        output.view.borrow_mut().secondary_author = Some(secondary[0].as_event().pubkey.clone());
        output.secondary_timeline(0, &page(&secondary)).unwrap();
        let mut keys = Keys::default();
        keys.consume(b"a", &mut output.view.borrow_mut());
        output.emit(json!({"type":"secondary-live-ended"})).unwrap();
        assert!(
            String::from_utf8(frame(&output.view.borrow(), 120, 28))
                .unwrap()
                .contains("secondary source interrupted")
        );
        keys.consume(b"b", &mut output.view.borrow_mut());
        assert!(
            !String::from_utf8(frame(&output.view.borrow(), 120, 28))
                .unwrap()
                .contains("secondary source interrupted"),
            "secondary failure mislabeled primary"
        );
        keys.consume(b"a", &mut output.view.borrow_mut());
        assert!(
            String::from_utf8(frame(&output.view.borrow(), 13, 8))
                .unwrap()
                .contains("! unresolved"),
            "reopen lost unresolved secondary coverage"
        );
        assert!(
            String::from_utf8(frame(&output.view.borrow(), 120, 28))
                .unwrap()
                .contains("secondary source interrupted")
        );
        output.emit(json!({"type":"history-gap"})).unwrap();
        output.emit(json!({"type":"history-request"})).unwrap();
        output
            .emit(json!({"type":"live-retry","relay":"ws://127.0.0.1:1","attempt":1,"limit":1}))
            .unwrap();
        let compact = String::from_utf8(frame(&output.view.borrow(), 80, 28)).unwrap();
        assert!(compact.contains("primary history pending"));
        assert!(compact.contains("gaps 1"));
        assert!(compact.contains("retry 1/1"));
        assert!(compact.contains("secondary ended"));
        keys.consume(b"b", &mut output.view.borrow_mut());
        let primary = String::from_utf8(frame(&output.view.borrow(), 80, 28)).unwrap();
        assert!(!primary.contains("secondary"));
        assert!(primary.contains("history pending"));
        assert!(primary.contains("reconnect used 1/1"));
        keys.consume(b"a", &mut output.view.borrow_mut());
        output.emit(json!({"type":"history-end","end":"interrupted","unresolved_repairs":[{"resolved":false}]})).unwrap();
        for retry in ["retry 1/1", "no retries"] {
            let compact = String::from_utf8(frame(&output.view.borrow(), 80, 28)).unwrap();
            assert!(compact.contains("primary history interrupted"));
            assert!(compact.contains("gaps 1"));
            assert!(compact.contains(retry));
            assert!(compact.contains("2nd ended"));
            output
                .emit(json!({"type":"live-exhausted","relay":"ws://127.0.0.1:1"}))
                .unwrap();
        }

        for (history, label) in [
            ("traversal-ended", "ended"),
            ("interrupted", "interrupted"),
            ("budget", "budget"),
            ("deadline", "deadline"),
            ("pending", "pending"),
            ("ready · h next page", "ready"),
        ] {
            for gaps in [0, 1000] {
                {
                    let mut view = output.view.borrow_mut();
                    view.history = history.into();
                    view.history_gaps = gaps;
                }
                for (event, retry) in [
                    (
                        json!({"type":"live-retry","attempt":3,"limit":3}),
                        "retry 3/3",
                    ),
                    (json!({"type":"live-exhausted"}), "no retries"),
                ] {
                    output.emit(event).unwrap();
                    let row = String::from_utf8(frame(&output.view.borrow(), 80, 28)).unwrap();
                    assert!(
                        row.contains(&format!("primary history {label}")),
                        "{history} {gaps} {retry}"
                    );
                    assert!(row.contains(&format!("gaps {gaps}")));
                    assert!(
                        row.contains(retry)
                            || (retry == "no retries" && row.contains("budget exhausted"))
                    );
                    assert!(
                        row.contains("2nd ended")
                            || row.contains("secondary ended")
                            || row.contains("secondary interrupted")
                    );
                }
            }
        }
    }
    fn home_context(deadline: Instant) -> HomeContext {
        HomeContext {
            selection: None,
            sources: BTreeSet::new(),
            owner: AUTHOR.into(),
            list_id: Some("a".repeat(64)),
            authors: 2,
            pending: ["ws://127.0.0.1:1".into(), "ws://127.0.0.1:2".into()]
                .into_iter()
                .collect(),
            list_sources: BTreeMap::new(),
            skipped: BTreeSet::new(),
            deadline,
            deadline_seen: false,
        }
    }
    #[tokio::test(start_paused = true)]
    async fn home_pending_warning_survives_healthy_source_and_narrow_frame() {
        let projection = Projection::default();
        projection.view.borrow_mut().home =
            Some(home_context(Instant::now() + Duration::from_secs(1)));
        projection.view.borrow_mut().timeline(&page(&notes()));
        let mut output = projection.clone();
        let pending = String::from_utf8(frame(&projection.view.borrow(), 13, 8)).unwrap();
        assert!(pending.contains("Home pending"));
        assert!(!pending.contains("Small screen"));
        output
            .emit(json!({"type":"live","relay":"ws://127.0.0.1:1","end":"eose"}))
            .unwrap();
        tokio::time::advance(Duration::from_secs(1)).await;
        projection.view.borrow_mut().refresh_home_deadline();
        let before = projection.view.borrow().generation;
        for _ in 0..100 {
            projection.view.borrow_mut().refresh_home_deadline();
        }
        assert_eq!(
            projection.view.borrow().generation,
            before,
            "expired warning must not generate idle redraws"
        );
        let wide = String::from_utf8(frame(&projection.view.borrow(), 120, 28)).unwrap();
        assert!(wide.contains("pending 1"));
        assert!(wide.contains("expired"));
        let narrow = String::from_utf8(frame(&projection.view.borrow(), 13, 8)).unwrap();
        assert!(narrow.contains("! unresolved"));
        assert!(narrow.contains("Home pending"));
        assert!(narrow.contains("q quit"));
        // Preserve the whole outcome sequence emitted by the zero-retry runtime.
        // The healthy sibling must not erase it, including inside a child view.
        for kind in ["live-ended", "live-interrupted", "live-exhausted"] {
            output
                .emit(json!({"type":kind,"relay":"ws://127.0.0.1:1","attempts":0,"limit":0}))
                .unwrap();
            let mixed = String::from_utf8(frame(&projection.view.borrow(), 56, 12)).unwrap();
            assert!(
                mixed.contains("coverage unresolved · pending 1 · ended 1 · expired\x1b[0m")
                    || mixed.contains("! unresolved pending 1 ended 1 expired\x1b[0m"),
                "{mixed:?}"
            );
            assert!(!mixed.contains("initial EOSE"));
            for width in [35, 36, 37] {
                let narrow =
                    String::from_utf8(frame(&projection.view.borrow(), width, 12)).unwrap();
                assert!(
                    narrow.contains("! unresolved pending 1 ended 1"),
                    "{width}: {narrow:?}"
                );
            }
            output
                .emit(json!({"type":"live","relay":"ws://127.0.0.1:2","end":"update"}))
                .unwrap();
            let mut view = projection.view.borrow_mut();
            view.pages.used = true;
            view.open_thread();
            let wide_thread = String::from_utf8(frame(&view, 120, 28)).unwrap();
            assert!(wide_thread.contains("older coverage unknown"));
            let narrow = String::from_utf8(frame(&view, 13, 8)).unwrap();
            assert!(narrow.contains("Source ended"), "{narrow:?}");
            assert!(narrow.contains("! unresolved"));
            assert!(narrow.contains("q quit"));
            assert!(!narrow.contains("Retry limit"));
            assert!(!narrow.contains("Small screen"));
            view.close_thread();
        }
        let complete = Projection::default();
        complete.view.borrow_mut().home = Some(home_context(Instant::now()));
        let mut output = complete.clone();
        for relay in ["ws://127.0.0.1:1", "ws://127.0.0.1:2"] {
            output
                .emit(json!({"type":"live", "relay":relay, "end":"eose"}))
                .unwrap();
        }
        let eose = String::from_utf8(frame(&complete.view.borrow(), 13, 8)).unwrap();
        assert!(eose.contains("Initial EOSE"));
        assert!(eose.contains("! unresolved"));
        assert!(!eose.contains("Small screen"));
        for end in ["failed", "closed", "timeout"] {
            let transient = Projection::default();
            transient.view.borrow_mut().home = Some(home_context(Instant::now()));
            let mut output = transient.clone();
            for relay in ["ws://127.0.0.1:1", "ws://127.0.0.1:2"] {
                output
                    .emit(json!({"type":"live", "relay":relay, "end":end}))
                    .unwrap();
            }
            let rendered = String::from_utf8(frame(&transient.view.borrow(), 120, 28)).unwrap();
            assert!(rendered.contains("ended 2"), "{rendered:?}");
            assert!(!rendered.contains("initial EOSE"));
        }
    }

    #[test]
    fn home_list_source_outcomes_survive_partial_terminal() {
        for end in ["unreadable", "failed", "deadline"] {
            let projection = Projection::default();
            projection.view.borrow_mut().home = Some(home_context(Instant::now()));
            let mut output = projection.clone();
            output
                .emit(json!({"type":"follows-source","source":0,"end":"eose"}))
                .unwrap();
            output
                .emit(json!({"type":"follows-source","source":1,"end":end}))
                .unwrap();
            output
                .emit(json!({"type":"follows-end","status":"partial"}))
                .unwrap();
            let view = projection.view.borrow();
            let sources = &view.home.as_ref().unwrap().list_sources;
            assert_eq!(sources.get(&0).map(String::as_str), Some("eose"));
            assert_eq!(sources.get(&1).map(String::as_str), Some(end));
            assert!(view.status.starts_with("follows-end partial"));
        }
    }
    #[test]
    fn home_headings_and_pager_keep_whole_fields_on_narrow_frames() {
        fn at(output: &str, row: usize, column: usize) -> &str {
            output
                .split_once(&format!("\x1b[{row};{column}H"))
                .unwrap()
                .1
                .split_once(&format!("\x1b[{};1H", row + 1))
                .unwrap()
                .0
        }
        let mut view = View {
            home: Some(home_context(Instant::now())),
            ..Default::default()
        };
        view.timeline(&page(&notes()));
        view.pages.used = true;
        let expected = format!(
            "home owner {} · 2 authors · list {}",
            &AUTHOR[..12],
            "a".repeat(12)
        );
        for columns in [56, 63] {
            let rendered = String::from_utf8(frame(&view, columns, 24)).unwrap();
            assert!(
                at(&rendered, 1, 1).ends_with(&format!("{expected}\x1b[0m")),
                "{rendered:?}"
            );
            let summary = at(&rendered, 2, 1);
            assert!(summary.ends_with(&format!(
                "selected {}\x1b[0m",
                &view.selected.as_ref().unwrap()[..12]
            )));
            assert!(!summary.contains("retained"));
        }
        let tiny = String::from_utf8(frame(&view, 13, 8)).unwrap();
        assert!(at(&tiny, 1, 1).ends_with("Home\x1b[0m"));
        assert!(at(&tiny, 2, 1).ends_with("1/4 · +0\x1b[0m"));
        assert!(tiny.contains("! unresolved"));
        assert!(tiny.contains("q quit"));
    }
    #[tokio::test]
    async fn home_rows_keep_their_author_and_empty_list_is_distinct() {
        let notes = notes();
        let mut view = View {
            home: Some(home_context(Instant::now() + Duration::from_secs(1))),
            ..Default::default()
        };
        view.timeline(&page(&notes));
        let wide = String::from_utf8(frame(&view, 120, 28)).unwrap();
        assert!(wide.contains(&format!("home owner {}", &AUTHOR[..12])));
        assert!(wide.contains(&format!("by {}", &notes[0].as_event().pubkey[..12])));
        assert!(!wide.contains(&format!("by {}", &AUTHOR[..12])));
        let home = view.home.as_mut().unwrap();
        home.authors = 0;
        home.pending.clear();
        view.timeline(&page(&[]));
        let narrow = String::from_utf8(frame(&view, 13, 8)).unwrap();
        assert!(narrow.contains("Empty list"));
        assert!(narrow.contains("q quit"));
    }
    #[tokio::test]
    async fn home_eviction_keeps_thread_root_and_returns_to_retained_feed() {
        let notes = notes();
        let mut store = EventStore::new().with_event_capacity(Capacity::new(2).unwrap());
        for note in &notes[..2] {
            store.insert(note.clone(), None, u64::MAX);
        }
        let filter = Filter {
            authors: Some(vec![notes[0].as_event().pubkey.clone()]),
            kinds: Some(vec![1]),
            ..Default::default()
        };
        let mut view = View {
            home: Some(home_context(Instant::now() + Duration::from_secs(1))),
            ..Default::default()
        };
        view.retained_timeline(&store.timeline(&filter, Capacity::new(50).unwrap()));
        let old = notes[1].as_event().id.clone();
        assert_eq!(view.selected.as_ref(), Some(&old));
        view.open_thread();
        for note in &notes[2..] {
            store.insert(note.clone(), None, u64::MAX);
        }
        view.retained_timeline(&store.timeline(&filter, Capacity::new(50).unwrap()));
        assert_eq!(store.len(), 2);
        assert_eq!(view.thread.as_ref().unwrap().root_id.as_ref(), Some(&old));
        view.close_thread();
        assert_eq!(view.selected.as_ref(), Some(&notes[3].as_event().id));
        assert!(
            view.page
                .as_ref()
                .unwrap()
                .events
                .iter()
                .all(|event| event.as_event().id != old)
        );
    }
    #[test]
    fn offline_view_keys_cannot_create_demand_or_hide_local_selection() {
        let mut view = View {
            offline: Some(crate::offline::Info {
                owner: AUTHOR.into(),
                saved_at: 1700000000,
                time_basis: "fixture file mtime only".into(),
                gaps: 2,
                coverage: "unresolved".into(),
            }),
            ..Default::default()
        };
        view.retained_timeline(&page(&notes()));
        let (thread, mut thread_rx) = tokio::sync::mpsc::channel(256);
        let (ui, mut ui_rx) = tokio::sync::mpsc::channel(256);
        view.commands = Some(thread);
        view.ui_sender = Some(ui);
        let selected = view.selected.clone();
        let mut keys = Keys::default();
        assert!(!keys.consume(b"\rnhac", &mut view));
        assert!(view.thread.is_none() && view.secondary.is_none() && view.editor.is_none());
        assert!(thread_rx.try_recv().is_err() && ui_rx.try_recv().is_err());
        assert_eq!(view.selected, selected);
        keys.consume(b"j", &mut view);
        assert_ne!(view.selected, selected);
        keys.consume(b"k", &mut view);
        assert_eq!(view.selected, selected);
        let wide = String::from_utf8(frame(&view, 120, 28)).unwrap();
        assert!(wide.contains("offline owner"));
        assert!(wide.contains("saved unix 1700000000"));
        assert!(wide.contains("stale · saved unix"));
        assert!(wide.contains("coverage unresolved"));
        assert!(wide.contains("gaps 2"));
        assert!(!shortcuts(&view, &view, 119).contains("replies"));
        assert!(!shortcuts(&view, &view, 119).contains("history"));
        assert!(wide.contains("fixture file mtime only"));
        assert!(wide.contains("refresh unavailable"));
        keys.consume(b"v", &mut view);
        assert!(view.full_note);
        keys.consume(b"v", &mut view);
        assert!(!view.full_note);
        assert!(keys.consume(b"q", &mut view));
    }
    #[test]
    fn offline_tiny_frame_retains_warning_local_heading_and_quit() {
        let mut view = View {
            offline: Some(crate::offline::Info {
                owner: AUTHOR.into(),
                saved_at: 1700000000,
                time_basis: "fixture file mtime only".into(),
                gaps: 0,
                coverage: "unknown".into(),
            }),
            ..Default::default()
        };
        view.retained_timeline(&page(&notes()));
        let tiny = String::from_utf8(frame(&view, 13, 8)).unwrap();
        assert!(tiny.contains("Offline"));
        assert!(tiny.contains("! unknown"));
        assert!(tiny.contains("stale g0"));
        view.offline.as_mut().unwrap().coverage = "unresolved".into();
        view.offline.as_mut().unwrap().gaps = 1000;
        let gaps = String::from_utf8(frame(&view, 13, 8)).unwrap();
        assert!(gaps.contains("! unresolved"));
        assert!(gaps.contains("stale g1000"));
        assert!(tiny.contains("q quit"));
        let middle = String::from_utf8(frame(&view, 56, 24)).unwrap();
        assert!(middle.contains(&format!("Offline · owner {}", &AUTHOR[..12])));
        let header = middle
            .split_once("\x1b[1;1H")
            .unwrap()
            .1
            .split_once("\x1b[2;1H")
            .unwrap()
            .0;
        assert_eq!(
            header,
            format!("\x1b[1mOffline · owner {}\x1b[0m", &AUTHOR[..12])
        );
        assert!(middle.contains(
            "\x1b[23;1Hstale · saved unix 1700000000 · fixture file mtime only\x1b[0m\x1b[24;1H"
        ));
        let mut store = EventStore::new();
        for line in include_str!("../dev/fixtures/pages.jsonl").lines() {
            let event: Event = serde_json::from_str(line).unwrap();
            if event.pubkey == AUTHOR {
                store.insert(VerifiedEvent::try_from(event).unwrap(), None, u64::MAX);
            }
        }
        let all = store.timeline(
            &Filter {
                authors: Some(vec![AUTHOR.into()]),
                kinds: Some(vec![1]),
                ..Default::default()
            },
            Capacity::new(65536).unwrap(),
        );
        assert_eq!(all.events.len(), 122);
        let mut retained = View {
            offline: view.offline.clone(),
            ..Default::default()
        };
        retained.retained_timeline(&all);
        let selected = &retained.selected.as_ref().unwrap()[..12];
        for columns in [56, 63] {
            let rendered = String::from_utf8(frame(&retained, columns, 24)).unwrap();
            assert!(
                rendered.contains(&format!(
                    "\x1b[2;1H50 notes · 0 new · 1/50 · selected {selected}\x1b[0m\x1b[3;1H"
                )),
                "{rendered:?}"
            );
        }
        let tiny = String::from_utf8(frame(&retained, 13, 8)).unwrap();
        assert!(
            tiny.contains("\x1b[2;1H1/50 · +0\x1b[0m\x1b[3;1H"),
            "{tiny:?}"
        );
        retained.offline.as_mut().unwrap().time_basis = "漢".repeat(20);
        let compact = String::from_utf8(frame(&retained, 56, 24)).unwrap();
        assert!(
            compact.contains("\x1b[23;1Hstale unix 1700000000\x1b[0m\x1b[24;1H"),
            "{compact:?}"
        );
        let wide = String::from_utf8(frame(&retained, 120, 28)).unwrap();
        assert!(wide.contains(&format!(
            "stale · saved unix 1700000000 · {} · refresh unavailable\x1b[0m",
            "漢".repeat(20)
        )));
    }
}

#[cfg(test)]
#[path = "thread_tests.rs"]
mod thread_tests;
