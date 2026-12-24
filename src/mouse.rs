//! Bounded SGR click decoding. No routing or network actions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Stamp {
    pub size: (usize, usize),
    pub generation: u64,
}
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Input {
    Byte(u8),
    Keys(Vec<u8>),
    Press { column: usize, row: usize },
    Pending,
}
#[derive(Default)]
pub(super) struct Mouse {
    bytes: Vec<u8>,
    first: Option<Stamp>,
    malformed: bool,
    legacy_remaining: usize,
    report_start: bool,
    // 1: timed Escape, 2: held bracket, 3: bracket already released.
    after_escape: u8,
}
impl Mouse {
    pub fn idle(&self) -> bool {
        self.bytes.is_empty() && self.after_escape != 2
    }
    pub fn cancel(&mut self) {
        self.reset();
    }
    fn reset(&mut self) {
        self.bytes.clear();
        self.first = None;
        self.malformed = false;
        self.legacy_remaining = 0;
        self.report_start = false;
        self.after_escape = 0;
    }
    pub fn invalidate(&mut self) {
        self.first = None;
    }
    pub fn take_report_start(&mut self) -> bool {
        std::mem::take(&mut self.report_start)
    }
    pub fn feed(&mut self, byte: u8, stamp: Option<Stamp>) -> Input {
        if !self.idle() && self.first != stamp {
            self.invalidate();
        }
        // A timed Escape leaves one bounded chance to recognize its mouse tail.
        if byte != 27 && self.bytes.is_empty() && self.after_escape != 0 {
            let phase = std::mem::take(&mut self.after_escape);
            if phase == 1 && byte == b'[' {
                self.after_escape = 2;
                return Input::Pending;
            }
            if phase >= 2 && matches!(byte, b'M' | b'<') {
                self.bytes.extend_from_slice(b"\x1b[");
                self.bytes.push(byte);
                self.first = None; // A timed-out prefix can never select a row.
                self.legacy_remaining = if byte == b'M' { 3 } else { 0 };
                self.report_start = true;
                return Input::Pending;
            }
            if phase == 2 {
                return Input::Keys(vec![b'[', byte]);
            }
        }
        // Escape cannot be an X10 coordinate. It starts a new input episode.
        if byte == 27 {
            let prior = if self.after_escape == 2 {
                vec![b'[']
            } else if self.bytes == [27] {
                self.bytes.clone()
            } else {
                Vec::new()
            };
            self.reset();
            self.bytes.push(byte);
            self.first = stamp;
            return if prior.is_empty() {
                Input::Pending
            } else {
                Input::Keys(prior)
            };
        }
        if self.legacy_remaining > 0 {
            self.legacy_remaining -= 1;
            if self.legacy_remaining == 0 {
                self.reset();
            }
            return Input::Pending;
        }
        if self.idle() {
            return Input::Byte(byte);
        }
        if self.bytes.starts_with(b"\x1b[<") {
            if matches!(byte, b'M' | b'm') {
                let point = if byte == b'M'
                    && !self.malformed
                    && self.first.is_some()
                    && self.first == stamp
                {
                    self.point()
                } else {
                    None
                };
                self.reset();
                return point.map_or(Input::Pending, |(column, row)| Input::Press { column, row });
            }
            self.malformed |= !byte.is_ascii_digit() && byte != b';';
            if self.bytes.len() < 32 {
                self.bytes.push(byte);
            } else {
                self.malformed = true;
            }
            return Input::Pending;
        }
        if self.bytes.len() < 32 {
            self.bytes.push(byte);
        } else {
            self.malformed = true;
        }
        if self.bytes.len() == 2 {
            if matches!(byte, b'[' | b'O') {
                return Input::Pending;
            }
            return self.keyboard_sequence();
        }
        if self.bytes[1] == b'O' {
            return self.keyboard_sequence();
        }
        if self.bytes.len() == 3 {
            if byte == b'M' {
                self.legacy_remaining = 3;
                self.invalidate();
                self.report_start = true;
                return Input::Pending;
            }
            if byte == b'<' {
                self.report_start = true;
                return Input::Pending;
            }
            // This cannot be a mouse report. Return ownership to the existing
            // keyboard/paste decoder before its parameters consume our bound.
            return self.keyboard_sequence();
        }
        if (0x40..=0x7e).contains(&byte) {
            return self.keyboard_sequence();
        }
        Input::Pending
    }
    fn keyboard_sequence(&mut self) -> Input {
        let bytes = if self.malformed {
            Vec::new()
        } else {
            self.bytes.clone()
        };
        self.reset();
        if bytes.is_empty() {
            Input::Pending
        } else {
            Input::Keys(bytes)
        }
    }
    fn point(&self) -> Option<(usize, usize)> {
        let mut fields = self.bytes[3..].split(|&b| b == b';');
        let button = fields.next()?;
        if button != b"0" {
            return None;
        }
        fn decimal(bytes: &[u8]) -> Option<usize> {
            if bytes.is_empty() || bytes.len() > 5 {
                return None;
            }
            bytes.iter().try_fold(0usize, |n, b| {
                if !b.is_ascii_digit() {
                    return None;
                }
                n.checked_mul(10)?.checked_add(usize::from(b - b'0'))
            })
        }
        let x = decimal(fields.next()?)?;
        let y = decimal(fields.next()?)?;
        let (columns, rows) = self.first?.size;
        if fields.next().is_some() || x == 0 || y == 0 || x > columns || y > rows {
            return None;
        }
        Some((x - 1, y - 1))
    }
    // Ordinary lone Escape keeps its existing timer. Complete control sequences,
    // including known mouse reports, have one byte owner across timer ticks.
    pub fn expire(&mut self, _editing: bool) -> Vec<u8> {
        if self.bytes.len() >= 2 {
            return Vec::new();
        }
        if self.after_escape == 2 {
            self.after_escape = 3;
            return vec![b'['];
        }
        if self.bytes.is_empty() {
            return Vec::new();
        }
        let keys = self.bytes.clone();
        self.reset();
        self.after_escape = 1;
        keys
    }
}
