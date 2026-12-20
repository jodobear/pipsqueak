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
