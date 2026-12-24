use super::super::mouse::*;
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
