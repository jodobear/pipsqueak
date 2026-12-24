"""Locate the native Pipsqueak binary and check SDK replay selection."""

import json
import os
import re
from pathlib import Path
import subprocess
import sys
from urllib.parse import unquote

APP = "pipsqueak"


def cargo(command, *args):
    return subprocess.check_output(
        ["cargo", command, "--locked", "--offline", *args], text=True
    )


def native_package():
    metadata = json.loads(cargo("metadata", "--format-version", "1", "--no-deps"))
    app, = metadata["packages"]
    if app["name"] != APP or app["manifest_path"] != str(Path.cwd() / "Cargo.toml"):
        raise SystemExit("Expected the Pipsqueak package")
    return app, Path(metadata["target_directory"]).resolve()


def resolve():
    # Read only workspace declarations. An unfiltered resolve fetches foreign crates.
    sdk = Path("../sdk").resolve()
    app, _ = native_package()
    paths = [dep.get("path") for dep in app["dependencies"]
             if dep["name"] == "applecider" and dep["kind"] is None]
    if paths != [str(sdk)]:
        raise SystemExit(f"Unexpected SDK declaration: {paths}")

    # pkgid rejects ambiguity even when the second package is inactive.
    identity, = cargo("pkgid", "applecider").splitlines()
    prefix = f"path+{unquote(sdk.as_uri())}#applecider@"
    identity = unquote(identity)
    if not identity.startswith(prefix) or identity == prefix:
        raise SystemExit(f"Unexpected SDK resolution: {identity}")

    version = identity[len(prefix):]
    # Apply the same target settings as test and build, excluding dev and build edges.
    tree = cargo("tree", "--color", "never", "--edges", "normal",
                 "--prefix", "depth", "--depth", "1").splitlines()
    if not tree or tree[0] != f"0{APP} v{app['version']} ({Path.cwd()})" or any(
        not line.startswith("1") for line in tree[1:]
    ):
        raise SystemExit(f"Unexpected Pipsqueak dependency tree: {tree}")
    direct = [line for line in tree[1:] if line.startswith("1applecider ")]
    if direct != [f"1applecider v{version} ({sdk})"]:
        raise SystemExit(f"Unexpected direct SDK: {direct}")
    return app["id"]


def executable(messages, app_id):
    binaries = [m for m in messages
                if m["reason"] == "compiler-artifact" and m["executable"] is not None]
    if len(binaries) != 1:
        raise SystemExit(f"Expected one Pipsqueak executable, got {len(binaries)}")
    artifact = binaries[0]
    target = artifact["target"]
    if (artifact["package_id"] != app_id
            or artifact["manifest_path"] != str(Path.cwd() / "Cargo.toml")
            or target["name"] != APP or target["kind"] != ["bin"]
            or target["src_path"] != str(Path.cwd() / "src/main.rs")
            or artifact["profile"]["test"] is not False):
        raise SystemExit("Expected the Pipsqueak binary")
    binary = Path(artifact["executable"]).resolve()
    _, private = native_package()
    if (not binary.is_relative_to(private) or binary.name != APP
            or not binary.is_file() or not os.access(binary, os.X_OK)):
        raise SystemExit(f"Invalid Pipsqueak executable: {binary}")
    return binary


THREAD_TESTS = {
    "tui::thread_tests::escape_retires_actually_pending_thread_demand_and_late_valid_input",
    "tui::thread_tests::queued_sdk_closed_diagnostic_is_inert_after_escape",
    "tui::thread_tests::escape_then_latest_in_same_read_preserves_feed_selection",
}


def verify_thread_results(text):
    sections = re.split(r"(?m)^\s*Running unittests src/lib\.rs \([^\n]*\)\s*$", text)
    if len(sections) != 2:
        raise ValueError("expected one library test section")
    section = re.split(r"(?m)^\s*(?:Running |Doc-tests )", sections[1], maxsplit=1)[0]
    summaries = re.findall(r"(?m)^test result: ok\. (\d+) passed; 0 failed; (\d+) ignored;.*$", section)
    records = re.findall(r"(?m)^test (\S+) \.\.\. (ok|ignored(?:, [^\n]*)?|FAILED)$", section)
    if len(summaries) != 1:
        raise ValueError("missing complete successful library result")
    passed, ignored = map(int, summaries[0])
    if (len(records) != passed + ignored or len({name for name, _ in records}) != len(records)
            or sum(status == "ok" for _, status in records) != passed):
        raise ValueError("incomplete or duplicated library records")
    selected = [(name, status) for name, status in records if name.startswith("tui::thread_tests::")]
    if {name for name, _ in selected} != THREAD_TESTS or any(status != "ok" for _, status in selected):
        raise ValueError("selected thread names or outcomes changed")
    return sorted(name for name, _ in selected)


if __name__ == "__main__":
    if sys.argv[1:] == ["thread-results"]:
        print("\n".join(verify_thread_results(sys.stdin.read())))
    elif sys.argv[1:] == ["native-id"]:
        print(native_package()[0]["id"])
    elif sys.argv[1:] == ["resolve"]:
        print(resolve())
    elif len(sys.argv) == 3 and sys.argv[1] == "executable":
        print(executable(map(json.loads, sys.stdin), sys.argv[2]))
    else:
        raise SystemExit("Expected native-id, resolve, thread-results or executable APP_ID")
