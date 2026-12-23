#!/usr/bin/env python3
"""Prepare release artifacts. Never tag, upload, or publish."""
import argparse
import hashlib
import json
import os
import re
import subprocess
import sys
import tarfile
import tempfile
import tomllib
from pathlib import Path


def run(*args, **kwargs):
    output = subprocess.check_output(args, text=True, **kwargs)
    if args[0] == "cargo" and args[1] != "metadata":
        print(output, end="", flush=True)
    return output


def release_notes(manifest, changelog, version):
    if not re.fullmatch(r"(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(?:-(?:alpha|beta|rc)\.(0|[1-9][0-9]*))?", version):
        raise ValueError("Expected X.Y.Z or X.Y.Z-alpha.N/beta.N/rc.N")
    if manifest["package"]["version"] != version:
        raise ValueError("Version must match Cargo.toml")
    heading = f"## [{version}]"
    if changelog.splitlines().count(heading) != 1:
        raise ValueError("Add exactly one changelog heading: " + heading)
    notes = changelog.split(heading + "\n", 1)[1].split("\n## [", 1)[0].strip()
    if not notes or notes == "TODO":
        raise ValueError("Release notes must describe shipped behavior and limits")
    return notes + "\n"


def validate(version):
    manifest = tomllib.loads(Path("Cargo.toml").read_text())
    notes = release_notes(manifest, Path("CHANGELOG.md").read_text(), version)
    if run("git", "status", "--porcelain").strip():
        raise ValueError("Release preparation requires a clean checkout")
    sdk = manifest.get("dependencies", {}).get("applecider", {})
    if not re.fullmatch(r"[0-9a-f]{40}", sdk.get("rev", "")):
        raise ValueError("Client release requires an exact Applecider commit pin")
    return manifest, notes


def neutral_member(member):
    member.uid = member.gid = 0
    member.uname = member.gname = ""
    return member


def check_compiler_configuration():
    cargo_home = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo")).resolve()
    directories = [Path.cwd(), *Path.cwd().parents]
    configs = {directory / ".cargo" / name for directory in directories
               for name in ("config", "config.toml")}
    configs.update(cargo_home / name for name in ("config", "config.toml"))
    if "RUSTC_WRAPPER" not in os.environ and os.environ.get("CARGO_BUILD_RUSTC_WRAPPER"):
        raise ValueError("Set RUSTC_WRAPPER explicitly for release preparation")
    for path in sorted(configs):
        if not path.is_file():
            continue
        config = tomllib.loads(path.read_text())
        if "include" in config:
            raise ValueError("Release preparation does not support Cargo config includes")
        if "RUSTC_WRAPPER" not in os.environ and config.get("build", {}).get("rustc-wrapper"):
            raise ValueError("Set RUSTC_WRAPPER explicitly for release preparation")


def compiler_environment(scratch):
    check_compiler_configuration()
    env = os.environ.copy()
    roots = [(Path.home(), "/build/home"),
             (Path(tempfile.gettempdir()), "/build/tmp"),
             (Path(env.get("CARGO_HOME", Path.home() / ".cargo")), "/cargo"),
             (Path(env.get("RUSTUP_HOME", Path.home() / ".rustup")), "/rustup"),
             (Path.cwd(), "/src/applecider-timeline"), (scratch, "/build")]
    flags = ["--remap-path-prefix=" + str(path.resolve()) + "=" + replacement
             for path, replacement in roots]
    wrapper = scratch / "release-rustc"
    # Cargo has already selected global/target/config flags when it invokes this
    # wrapper. Do not replace either rustflags environment variable.
    original = env.get("RUSTC_WRAPPER")
    if original and "/" in original:
        original = str(Path.cwd() / original)
    wrapper.write_text("#!" + sys.executable + "\n"
                       "import os, sys\n"
                       "command = " + repr([original] if original else []) + " + sys.argv[1:] + " + repr(flags) + "\n"
                       "os.execvpe(command[0], command, os.environ)\n")
    wrapper.chmod(0o700)
    env["RUSTC_WRAPPER"] = str(wrapper)
    return env


def build_artifacts(package, version, output, scratch):
    metadata = json.loads(run("cargo", "metadata", "--locked", "--no-deps", "--format-version=1"))
    targets = next(p for p in metadata["packages"] if p["name"] == package)["targets"]
    binaries = [t["name"] for t in targets if "bin" in t["kind"]]
    if not binaries:
        raise ValueError("No client binaries found")
    run("cargo", "build", "--locked", "--release", "--bins", "--target", "x86_64-unknown-linux-gnu", "--target-dir", str(scratch / "target"), env=compiler_environment(scratch))
    with tarfile.open(output / f"{package}-{version}-x86_64-unknown-linux-gnu.tar.gz", "w:gz") as stream:
        for binary in binaries:
            stream.add(scratch / "target/x86_64-unknown-linux-gnu/release" / binary, arcname=binary, filter=neutral_member)
    run("git", "archive", "--format=tar.gz", f"--prefix={package}-{version}/", "-o", str(output / f"{package}-{version}-source.tar.gz"), "HEAD")


def prepare(version, output):
    manifest, notes = validate(version)
    check_compiler_configuration()
    toolchain = run("rustc", "-Vv").strip()
    host = next((line[6:] for line in toolchain.splitlines() if line.startswith("host: ")), "")
    if host != "x86_64-unknown-linux-gnu":
        raise ValueError("Client artifacts require host x86_64-unknown-linux-gnu")
    if output.exists():
        raise ValueError("Output directory must not exist")
    package = manifest["package"]["name"]
    sha = run("git", "rev-parse", "HEAD").strip()
    identity = dict(package=package, version=version, commit=sha,
                    sdk_commit=manifest["dependencies"]["applecider"]["rev"],
                    lock_sha256=hashlib.sha256(Path("Cargo.lock").read_bytes()).hexdigest(),
                    toolchain=toolchain, target=host)
    output.mkdir(parents=True)
    (output / "release.json").write_text(json.dumps(identity, indent=2) + "\n")
    (output / "notes.md").write_text(notes)
    with tempfile.TemporaryDirectory(prefix="release-build-") as scratch:
        build_artifacts(package, version, output, Path(scratch))
    files = sorted(output.iterdir())
    (output / "SHA256SUMS").write_text("".join(hashlib.sha256(p.read_bytes()).hexdigest() + "  " + p.name + "\n" for p in files))
    print(json.dumps(identity))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("output", type=Path, nargs="?")
    parser.add_argument("--check", action="store_true", help="Validate metadata without building or writing")
    args = parser.parse_args()
    if args.check == (args.output is not None):
        parser.error("Supply either --check or an output directory")
    try:
        if args.check:
            validate(args.version)
        else:
            prepare(args.version, args.output.resolve())
    except (ValueError, subprocess.CalledProcessError) as error:
        if isinstance(error, subprocess.CalledProcessError) and error.output:
            print(error.output, end="")
        parser.exit(1, str(error) + "\n")
