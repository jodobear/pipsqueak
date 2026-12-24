# Pipsqueak

Pipsqueak is a Nostr client with a terminal UI (TUI) for Linux, designed for
offline-first reading. It's the first consumer of the
[Applecider](https://github.com/jodobear/rustic-applesauce) Rust library and SDK.

- **Read offline.** Open a [local snapshot of one author's notes](docs/offline.md)
  without contacting a relay.
- **Explore live feeds.** Read posts by one author or by people they follow.
  Open a thread and return to your place as new notes arrive.
- **Choose your relays.** Read verified notes without a login or signing key.

## Quick start

From the repository root, use the [pinned Rust toolchain](rust-toolchain.toml).
Set `READ_AUTHOR` to a lowercase npub or 64-character lowercase hex public key.
Set `RELAY_WSS` to a relay you authorize, in the form `wss://relay.example.org/`.

```sh
cargo run --release --locked -- --tui --author "$READ_AUTHOR" \
  --public-read "$RELAY_WSS" --timeout-ms 10000
```

Use Up / Down to select a note, `v` for full text, Enter for replies,
Esc to go back and `q` to quit. Replace `--author` with `--home` to read
a live feed from that person's follow list.

## Public reads

The relay learns your IP, selected key and queries, including opened threads.
Home also discloses the selected follow set. Public sessions start empty
and disable persistence and draft export. Review the [source restrictions](docs/usage.md#public-reads)
before connecting.

## Guides

| Task | Guide |
|---|---|
| Choose a relay, use a cache or read offline | [Modes and limits](docs/usage.md), [checkpoints](docs/restart.md), [offline fixtures](docs/offline.md) |
| Navigate the TUI | [Keys and mouse](docs/terminal.md), [Home](docs/home.md), [unsigned reply export](docs/terminal.md#export-an-unsigned-reply) |
| Script a read without `--tui` | [JSONL and history](docs/cli.md), [follow-list preview](docs/follows.md), [shutdown and recovery](docs/resilience.md) |

## Product direction

The [roadmap](docs/PRODUCT.md#delivery-priorities) covers external signers,
an offline writer and scheduled publishing. The current app neither signs
nor publishes.

See [terminal design](docs/VISUAL_DESIGN.md), [architecture](docs/ARCHITECTURE.md)
and [local storage](docs/STORAGE.md).

## Checks

Run the [native checks](docs/checks.md#checks) before [SDK replay](AGENTS.md#sdk-replay).
See [terminal regression tests](docs/terminal-checks.md), [measurements](docs/checks.md#measurement-evidence)
and [releases](docs/RELEASING.md) for details. Default-branch support does
not imply a published release.
