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

#[cfg(test)]
mod tests {
    use super::*;
    fn stamp(generation: u64) -> Option<Stamp> {
        Some(Stamp {
            size: (120, 28),
            generation,
        })
    }
    fn send(mouse: &mut Mouse, bytes: &[u8], frame: Option<Stamp>) -> Vec<Input> {
        bytes
            .iter()
            .map(|&b| mouse.feed(b, frame))
            .filter(|x| *x != Input::Pending)
            .collect()
    }
    #[test]
    fn timed_escape_mouse_tail_has_one_extra_bracket_tick() {
        for tail in [b"M t$".as_slice(), b"<0;23;9M"] {
            for split in 0..=tail.len() {
                let mut mouse = Mouse::default();
                send(&mut mouse, b"\x1b", stamp(1));
                assert_eq!(mouse.expire(false), b"\x1b");
                assert!(send(&mut mouse, b"[", stamp(1)).is_empty());
                assert!(!mouse.idle());
                assert!(send(&mut mouse, &tail[..split], stamp(1)).is_empty());
                assert!(send(&mut mouse, &tail[split..], stamp(1)).is_empty());
                assert_eq!(send(&mut mouse, b"q", stamp(1)), vec![Input::Byte(b'q')]);
            }
        }
    }
    #[test]
    fn released_bracket_pages_once_but_delayed_mouse_tail_stays_inert() {
        for tail in [b"M t$".as_slice(), b"<0;23;9M"] {
            let mut mouse = Mouse::default();
            send(&mut mouse, b"\x1b", stamp(1));
            assert_eq!(mouse.expire(false), b"\x1b");
            send(&mut mouse, b"[", stamp(1));
            assert_eq!(mouse.expire(false), b"[");
            assert!(mouse.expire(false).is_empty());
            assert!(send(&mut mouse, tail, stamp(1)).is_empty());
            assert_eq!(send(&mut mouse, b"q", stamp(1)), vec![Input::Byte(b'q')]);
        }
    }
    #[test]
    fn held_bracket_preserves_next_key_and_fresh_escape() {
        for next in *b"q]j" {
            let mut mouse = Mouse::default();
            assert_eq!(send(&mut mouse, b"[", stamp(1)), vec![Input::Byte(b'[')]);
            send(&mut mouse, b"\x1b", stamp(1));
            mouse.expire(false);
            send(&mut mouse, b"[", stamp(1));
            assert_eq!(
                send(&mut mouse, &[next], stamp(1)),
                vec![Input::Keys(vec![b'[', next])]
            );
        }
        let mut mouse = Mouse::default();
        send(&mut mouse, b"\x1b", stamp(1));
        mouse.expire(false);
        send(&mut mouse, b"[", stamp(1));
        assert_eq!(
            send(&mut mouse, b"\x1b", stamp(1)),
            vec![Input::Keys(vec![b'['])]
        );
        assert_eq!(mouse.expire(false), b"\x1b");
    }
    #[test]
    fn fragmented_press_uses_first_completed_frame() {
        let mut mouse = Mouse::default();
        assert!(send(&mut mouse, b"\x1b[<0;", stamp(1)).is_empty());
        assert_eq!(
            send(&mut mouse, b"23;9M", stamp(1)),
            vec![Input::Press { column: 22, row: 8 }]
        );
    }
    #[test]
    fn changed_generation_size_or_pending_write_cannot_rebind() {
        for first in [None, stamp(1)] {
            for last in [
                None,
                stamp(2),
                Some(Stamp {
                    size: (119, 28),
                    generation: 1,
                }),
            ] {
                let mut mouse = Mouse::default();
                send(&mut mouse, b"\x1b[<0;", first);
                assert!(send(&mut mouse, b"23;9M", last).is_empty());
            }
        }
        let mut mouse = Mouse::default();
        send(&mut mouse, b"\x1b[<0;", None);
        assert!(send(&mut mouse, b"23;9M", stamp(1)).is_empty());
    }
    #[test]
    fn an_intervening_invalid_frame_cannot_become_valid_again() {
        let mut mouse = Mouse::default();
        send(&mut mouse, b"\x1b[<0;", stamp(1));
        send(&mut mouse, b"23;", None);
        assert!(send(&mut mouse, b"9M", stamp(1)).is_empty());
    }
    #[test]
    fn invalid_button_release_coordinates_and_tails_are_inert() {
        for bytes in [
            b"\x1b[<0;0;1M".as_slice(),
            b"\x1b[<0;121;1M",
            b"\x1b[<0;1;29M",
            b"\x1b[<4;1;1M",
            b"\x1b[<64;1;1M",
            b"\x1b[<0;1;1m",
            b"\x1b[<0;qtc;1M",
            b"\x1b[<0;9999999999999999999999999999999999999;1M",
        ] {
            let mut mouse = Mouse::default();
            assert!(send(&mut mouse, bytes, stamp(1)).is_empty());
            assert_eq!(send(&mut mouse, b"q", stamp(1)), vec![Input::Byte(b'q')]);
        }
    }
    #[test]
    fn ordinary_keys_and_escape_keep_keyboard_bytes() {
        let mut mouse = Mouse::default();
        assert_eq!(send(&mut mouse, b"j", stamp(1)), vec![Input::Byte(b'j')]);
        assert_eq!(
            send(&mut mouse, b"\x1b[B", stamp(1)),
            vec![Input::Keys(b"\x1b[B".to_vec())]
        );
        send(&mut mouse, b"\x1b", stamp(1));
        assert_eq!(mouse.expire(false), b"\x1b");
    }
    #[test]
    fn editor_mouse_coordinates_never_become_text_or_escape() {
        let mut mouse = Mouse::default();
        send(&mut mouse, b"\x1b[<0;", None);
        assert!(mouse.expire(true).is_empty());
        assert!(send(&mut mouse, b"23;9M", None).is_empty());
        assert_eq!(send(&mut mouse, b"q", None), vec![Input::Byte(b'q')]);
    }
}
