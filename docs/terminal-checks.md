# Terminal regression checks

Linux, Python 3.12 or 3.13, standard library only. Run from repository root.
Rust toolchain and SDK pin stay in Cargo files. Use owned ephemeral loopback;
no public relay or real keys needed. Fixtures contain signed synthetic events.

```sh
python3 -B dev/test-terminal.py
python3 -O -B dev/test-terminal.py
export CARGO_TARGET_DIR="$PWD/target"
cargo build --locked
work=$(mktemp -d "${TMPDIR:-/tmp}/timeline-terminal.XXXXXXXX")
python3 -B dev/check-terminal --out "$work/keys" -- "$CARGO_TARGET_DIR/debug/applecider-timeline"
python3 -B dev/check-terminal --out "$work/arrows" --arrows -- "$CARGO_TARGET_DIR/debug/applecider-timeline"
```

Each runner output directory must be new. Inspect `results.json`; command exits
nonzero on failure. Captured terminal bytes stay in `terminal.bin` files.
Never print those files to a terminal. Remove owned scratch directory after
review. CI uses separate ephemeral output directories and removes them on exit.

Self-tests exercise inert good/fault peers, VT parser, exact relay filters and
IDs, diagnostics, cleanup and queued shutdown callbacks. Both interpreter modes
must pass. Actual native acceptance covers three cached notes, visible selection,
resize/narrow quit, signed hostile content, invalid-cache refusal before contact,
and post-EOSE live delivery with profile unanswered. `--arrows` separately checks
Down/Up navigation. These checks retain first-slice scope; selected threads and
full history interaction remain deferred.

`dev/check-sdk SDK_CHECKOUT FULL_SDK_SHA` retains committed-snapshot, metadata,
lock, headless and TUI-unit guards. It builds archived app against candidate SDK
in its own target, then runs both PTY modes against that exact binary with fresh
scratch outputs. Parent performs paired SDK replay after review.

Frozen suite adopted byte-for-byte from accepted v5, including Python 3.12/3.13
test-only callback-signature correction. Input manifest SHA-256:
`580c04daa9ae232063ccd3692fd83c8d47e1fe874cc740d07786ee25130469d7`.
Fixture hashes live in `dev/fixtures/manifest.json`. Changed expectations require
independent review; preserve failing inputs and logs before edits.

## Ghostty capture

![Cached synthetic notes in Ghostty](ghostty-cache.png)

Parent captured original PNG at app commit
`bd2ff9fde3f4268ed1c52195f0ffb5c1b537a664`, Ghostty 1.3.1, private
KWin/Xwayland session. Loopback relay unavailable; cached notes remained visible.
App and Ghostty exited 0 after SIGINT to app. Capture supports cached rendering
and signal exit only. Keyboard navigation, live delivery and native Wayland need
separate evidence. No GUI replay performed during suite adoption.

Original PNG SHA-256:
`216aa4ae15e49898491d178b64ddd97d5cb65d08e10b32aab0fee6456d7afb80`.
