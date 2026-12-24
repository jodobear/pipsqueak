# Releases

From a clean, reviewed checkout on Linux x86-64 GNU, use Python 3.12+ and the
pinned Rust 1.100.1 toolchain. Replace `VERSION` with the candidate package
version. The output path must be new.

```sh
python3 dev/release.py VERSION --check
python3 dev/release.py VERSION /absolute/new/output
```

Run the metadata check before CI/build. Inspect the resulting binary and source
archives, identity, notes and checksums before distribution. Preparation alone
does not authorize a tag or publication. Follow the [shared release process](https://github.com/jodobear/rustic-applesauce/blob/master/docs/RELEASING.md).

| Operation | Inputs and boundary |
|---|---|
| Local preparation | Reviewed clean commit and version; exact SDK pin and lockfile. Produces Linux x86-64 GNU artifacts. |
| Release candidate workflow | Version on a reviewed commit; metadata check precedes CI/build. Uses Ubuntu 24.04. |
| Publish release workflow | Separate approval; version, candidate run ID, matching annotated tag, protected `release` environment and enable variable. GitHub assets only; no registry token. |

Other targets are unsupported. Package versioning is independent of the SDK.

## Compiler flags and artifact inspection

Binary archive members use UID and GID zero without owner names. Compiler path
remaps remove the source, dependency cache and temporary build prefixes. Cargo
still resolves global, encoded and target-specific Rust flags. An explicit
`RUSTC_WRAPPER` remains in the compiler chain. Preparation refuses Cargo config
includes and implicit global `build.rustc-wrapper` settings before writing
artifacts. Set `RUSTC_WRAPPER` explicitly when using one. Cargo's separate
workspace compiler wrapper remains unchanged.

The source archive comes directly from the committed tree and retains its Git
commit comment. Check embedded paths as well as archive contents. Compiler
remapping does not remove arbitrary strings supplied by source code, build scripts or caller flags.
