# Releases

Follow [shared process](https://github.com/jodobear/rustic-applesauce/blob/master/docs/RELEASING.md).

- Independent version; exact SDK pin + lockfile.
- **Release candidate**: VERSION on reviewed commit. Metadata check precedes CI/build.
- Artifacts: Linux x86-64 GNU binaries, source, identity, notes, checksums. Built on Ubuntu 24.04; other targets unsupported.
- **Publish release**: VERSION + candidate run ID. Requires protected `release` environment, enable variable, matching annotated tag. GitHub assets only; no registry token.

Local, clean checkout, Python 3.12+, Rust 1.100.1, Linux x86-64 GNU:

```sh
python3 dev/release.py VERSION --check
python3 dev/release.py VERSION /absolute/new/output
```

Binary archive members use UID and GID zero without owner names. Compiler path
remaps remove the source, dependency cache and temporary build prefixes. Cargo
still resolves global, encoded and target-specific Rust flags. An explicit
`RUSTC_WRAPPER` remains in the compiler chain. Preparation refuses Cargo config
includes and implicit global `build.rustc-wrapper` settings before writing
artifacts. Set `RUSTC_WRAPPER` explicitly when using one. Cargo's separate
workspace compiler wrapper remains unchanged.

The source archive comes directly from the committed tree and retains its Git
commit comment. Inspect both archives, embedded paths, identity, notes and
checksums before distribution. Compiler remapping does not remove arbitrary
strings supplied by source code, build scripts or caller flags.
