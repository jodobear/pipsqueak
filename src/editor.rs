//! Single-line editor for an explicitly configured private export.
use super::{View, clipped, terminal_text};
use crate::compose::Options;
use applecider::{VerifiedEvent, event::note_ancestry};

struct Edit {
    root: VerifiedEvent,
    parent: VerifiedEvent,
    text: Vec<u8>,
    invalid: bool,
    review: Option<(u64, Vec<u8>)>,
}

pub(super) struct Editor {
    options: Options,
    edit: Option<Edit>,
    pasted: bool,
    control: bool,
    prefix: usize,
    approved: Option<Vec<u8>>,
}

fn selected(feed: &View) -> Option<(&VerifiedEvent, &VerifiedEvent)> {
    let view = feed.active_child().unwrap_or(feed);
    let page = &view.page.as_ref()?.events;
    let parent = page.get(view.index())?;
    let root = if view.root_id.is_some() {
        page.first()?
    } else {
        parent
    };
    Some((root, parent))
}

impl Editor {
    pub fn new(options: Options) -> Self {
        Self {
            options,
            edit: None,
            pasted: false,
            control: false,
            prefix: 0,
            approved: None,
        }
    }

    // Match bracketed paste across terminal reads. Ignore its entire payload,
    // including commands that would open or approve an editor.
    fn terminal_sequence(&mut self, byte: u8) -> bool {
        if self.control {
            // CSI and SS3 keys end in a final byte. Never dispatch their
            // parameters or final letter as a command or draft text.
            self.control = !(0x40..=0x7e).contains(&byte);
            if !matches!(byte, 7 | 27) {
                return true;
            }
            self.control = false;
        }
        let sequence = if self.pasted {
            b"\x1b[201~"
        } else {
            b"\x1b[200~"
        };
        if byte == sequence[self.prefix] {
            self.prefix += 1;
            if self.prefix == sequence.len() {
                self.prefix = 0;
                self.pasted = !self.pasted;
                return true;
            }
        } else {
            if !self.pasted && self.edit.is_some() && self.prefix != 0 {
                // A partial paste opener may instead be an editing key.
                let ss3 = self.prefix == 1 && byte == b'O';
                if ss3 || (self.prefix >= 2 && (0x20..=0x7e).contains(&byte)) {
                    self.control = ss3 || byte < 0x40;
                    self.prefix = 0;
                    return true;
                }
                self.edit = None;
            }
            self.prefix = usize::from(byte == 27);
        }
        self.pasted || self.edit.is_some() && self.prefix != 0
    }

    pub fn raw_sequence(&self) -> bool {
        self.pasted
    }

    pub fn mouse_report(&mut self) {
        // An actual report interrupts a previous keyboard prefix, but never
        // cancels or edits a draft. Pasted bytes bypass the mouse decoder.
        self.prefix = 0;
        self.control = false;
    }

    pub fn permits_mouse(&self) -> bool {
        !self.active() && !self.pasted && !self.control && self.prefix == 0
    }

    pub fn active(&self) -> bool {
        self.edit.is_some()
    }

    pub fn escape(&mut self) -> bool {
        if !self.pasted && self.prefix == 1 && self.edit.is_some() {
            self.edit = None;
            // The rest of a paste opener can arrive after this timer tick.
            // Keep its prefix until the next input byte resolves it.
            return true;
        }
        false
    }

    pub fn key(&mut self, view: &View, byte: u8, ordinary: bool) -> bool {
        if self.terminal_sequence(byte) {
            return true;
        }
        let Some(edit) = &mut self.edit else {
            if byte != b'c' || !ordinary || !view.cached {
                return false;
            }
            if let Some((root, parent)) = selected(view) {
                self.edit = Some(Edit {
                    root: root.clone(),
                    parent: parent.clone(),
                    text: Vec::new(),
                    invalid: !matches!(note_ancestry(root), Ok(None)),
                    review: None,
                });
            }
            return true;
        };
        match byte {
            7 => self.edit = None,
            25 => {} // Only a standalone key after a complete frame can approve.
            _ if edit.invalid => {}
            8 | 127 => {
                edit.review = None;
                edit.text.pop();
                while !edit.text.is_empty() && std::str::from_utf8(&edit.text).is_err() {
                    edit.text.pop();
                }
            }
            b'\r' | b'\n' if edit.review.is_none() => {
                let Ok(text) = std::str::from_utf8(&edit.text) else {
                    edit.invalid = true;
                    return true;
                };
                if text.trim().is_empty() || terminal_text(text, 256) != text {
                    edit.invalid = true;
                } else {
                    let time = crate::now();
                    match self.options.prepare(&edit.root, &edit.parent, text, time) {
                        Ok(bytes) => edit.review = Some((time, bytes)),
                        Err(_) => edit.invalid = true,
                    }
                }
            }
            32..=255 if edit.text.len() < 256 => {
                edit.review = None;
                edit.text.push(byte);
            }
            _ => edit.invalid = true,
        }
        true
    }

    pub fn recheck(&mut self, view: &View) {
        if !self.matches(view)
            && let Some(edit) = &mut self.edit
        {
            edit.invalid = true;
            edit.review = None;
        }
    }

    fn matches(&self, view: &View) -> bool {
        self.edit.as_ref().is_some_and(|edit| {
            selected(view).is_some_and(|(root, parent)| {
                root.as_event().id == edit.root.as_event().id
                    && parent.as_event().id == edit.parent.as_event().id
            })
        })
    }

    // Five rows reserved for status, navigation and any coverage warning.
    pub fn lines(
        &self,
        view: &View,
        (columns, rows): (usize, usize),
    ) -> Option<(Vec<String>, bool)> {
        let edit = self.edit.as_ref()?;
        let cancel = "Ctrl-G cancel";
        if !matches!(note_ancestry(&edit.root), Ok(None)) {
            return Some((
                vec![format!("Open the original root to reply. {cancel}")],
                false,
            ));
        }
        if edit.invalid || !self.matches(view) {
            return Some((
                vec![format!("Invalid draft or changed selection. {cancel}")],
                false,
            ));
        }
        let Some((time, _)) = &edit.review else {
            let text = terminal_text(&String::from_utf8_lossy(&edit.text), 256);
            return Some((
                vec![
                    format!(
                        "Compose reply · {} of 256 bytes · Enter review · {cancel}",
                        edit.text.len()
                    ),
                    text,
                ],
                false,
            ));
        };
        let parent = edit.parent.as_event();
        let root = edit.root.as_event();
        let text = std::str::from_utf8(&edit.text).expect("reviewed text");
        let mut lines = vec![
            format!("Review unsigned reply · kind 1 · unix {time}"),
            format!("Author {}", self.options.author),
            format!("Root   {}", root.id),
            format!("By     {}", root.pubkey),
            format!("Parent {}", parent.id),
            format!("By     {}", parent.pubkey),
        ];
        let width = columns.saturating_sub(1);
        if width < 72 {
            return Some((vec![format!("Resize to review · {cancel}")], false));
        }
        let mut rest = text;
        let mut label = "Text: ";
        while !rest.is_empty() {
            let part = clipped(rest, width - label.len());
            rest = &rest[part.len()..];
            lines.push(format!("{label}{part}"));
            label = "";
        }
        let escaped = format!("\"{}\"", text.escape_default());
        for chunk in escaped.as_bytes().chunks(width.max(1)) {
            lines.push(String::from_utf8(chunk.to_vec()).expect("ASCII escape"));
        }
        lines.push(format!("Ctrl-Y save unsigned draft and exit · {cancel}"));
        if lines.len() + 5 > rows || lines.iter().any(|s| clipped(s, width) != *s) {
            return Some((vec![format!("Resize to review · {cancel}")], false));
        }
        Some((lines, true))
    }

    pub fn approve(&mut self, view: &View, size: (usize, usize)) -> bool {
        if self.pasted
            || self.control
            || self.prefix != 0
            || !matches!(self.lines(view, size), Some((_, true)))
        {
            return false;
        }
        self.approved = self
            .edit
            .take()
            .and_then(|e| e.review.map(|(_, bytes)| bytes));
        self.approved.is_some()
    }

    pub fn finish(self) -> crate::Result<()> {
        if let Some(bytes) = self.approved {
            self.options.save(&bytes)?;
        }
        Ok(())
    }
}
