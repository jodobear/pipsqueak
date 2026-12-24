"""Offline replay controls using tiny local Cargo packages."""

from contextlib import chdir
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest
from unittest.mock import patch

from sdk_replay import executable, native_package, resolve, verify_thread_results


ROOT = Path(__file__).resolve().parents[1]


def package(path, name, version="0.1.0"):
    (path / "src").mkdir(parents=True)
    (path / "Cargo.toml").write_text(
        f'[package]\nname = "{name}"\nversion = "{version}"\nedition = "2024"\n'
    )
    (path / "src/lib.rs").touch()


class ThreadResults(unittest.TestCase):
    NAMES = (
        "escape_retires_actually_pending_thread_demand_and_late_valid_input",
        "queued_sdk_closed_diagnostic_is_inert_after_escape",
        "escape_then_latest_in_same_read_preserves_feed_selection",
    )

    def log(self):
        return ("Running unittests src/lib.rs (target/lib)\n\nrunning 3 tests\n"
                + "".join(f"test tui::thread_tests::{name} ... ok\n" for name in self.NAMES)
                + "test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s\n")

    def test_complete_names_once(self):
        self.assertEqual(verify_thread_results(self.log()), sorted("tui::thread_tests::" + n for n in self.NAMES))

    def test_missing_duplicate_ignored_renamed_and_truncated_refuse(self):
        text = self.log()
        row = f"test tui::thread_tests::{self.NAMES[0]} ... ok\n"
        for bad in (text.replace(row, ""), text.replace(row, row * 2),
                    text.replace(row, row.replace("ok", "ignored")),
                    text.replace(self.NAMES[0], "renamed"), text.split("test result:")[0],
                    text.replace("src/lib.rs", "src/main.rs"), text + text):
            with self.subTest(bad=bad):
                with self.assertRaises(ValueError):
                    verify_thread_results(bad)


class Replay(unittest.TestCase):
    def setUp(self):
        root = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        shutil.copy(ROOT / "rust-toolchain.toml", root)
        package(root / "sdk", "applecider")
        package(root / "app", "pipsqueak")
        self.enterContext(chdir(root / "app"))
        Path("src/main.rs").write_text("fn main() {}")
        self.target = root / "target"
        self.enterContext(patch.dict(os.environ, CARGO_TARGET_DIR=str(self.target)))
        self.manifest = Path("Cargo.toml").read_text()

    def select(self, section="dependencies", path="sdk", extra=""):
        Path("Cargo.toml").write_text(
            self.manifest + f'[{section}]\napplecider = {{ path = "../{path}" }}\n' + extra
        )
        subprocess.run(["cargo", "generate-lockfile", "--offline", "--quiet"], check=True)
        return resolve()

    def test_native_pin_and_configured_target(self):
        # Native discovery leaves the declared dependency and lock untouched.
        self.select()
        before = {name: Path(name).read_bytes() for name in ("Cargo.toml", "Cargo.lock")}
        del os.environ["CARGO_TARGET_DIR"]
        Path(".cargo").mkdir()
        custom = Path("../custom-native").resolve()
        Path(".cargo/config.toml").write_text(f'[build]\ntarget-dir = "{custom}"\n')
        app, target = native_package()
        self.assertEqual(target, custom)
        messages = subprocess.check_output(
            ["cargo", "build", "--offline", "--locked", "--bin", "pipsqueak",
             "--message-format=json-render-diagnostics"], text=True)
        binary = executable(map(json.loads, messages.splitlines()), app["id"])
        self.assertTrue(binary.is_relative_to(custom))
        self.assertTrue(binary.is_file())
        self.assertEqual(before, {name: Path(name).read_bytes() for name in before})

    def test_wrong_selection(self):
        package(Path("../other"), "applecider", "0.2.0")
        with self.assertRaisesRegex(SystemExit, "SDK declaration"):
            self.select("dev-dependencies")
        with self.assertRaisesRegex(SystemExit, "SDK declaration"):
            self.select(path="other")
        with self.assertRaisesRegex(SystemExit, "direct SDK"):
            self.select("target.'cfg(any())'.dependencies")
        with self.assertRaises(subprocess.CalledProcessError) as error:
            self.select(extra="[target.'cfg(any())'.dev-dependencies]\n"
                        'other = { package = "applecider", path = "../other" }\n')
        self.assertIn("pkgid", error.exception.cmd)

    def test_explicit_native_target(self):
        info = subprocess.check_output(["rustc", "-vV"], text=True)
        self.assertEqual(info, subprocess.check_output(["rustc", "-vV"], cwd=ROOT, text=True))
        host, = [line.split()[1] for line in info.splitlines() if line.startswith("host:")]
        os.environ["CARGO_BUILD_TARGET"] = host
        app_id = self.select()
        build = ["cargo", "build", "--offline", "--locked", "--bin", "pipsqueak",
                 "--message-format=json-render-diagnostics"]
        for fresh in (False, True):
            messages = subprocess.check_output(build, text=True).splitlines()
            artifact, = [m for m in map(json.loads, messages) if m.get("executable")]
            self.assertIs(artifact["fresh"], fresh)
            self.assertEqual(executable([artifact], app_id),
                             self.target / host / "debug/pipsqueak")

        outside = Path.cwd() / "pipsqueak"
        outside.touch(mode=0o755)
        for records in ([], [artifact, artifact], [dict(artifact, executable=None)],
                        [dict(artifact, package_id="other")],
                        [dict(artifact, profile={"test": True})],
                        [dict(artifact, manifest_path=str(Path.cwd() / "other.toml"))],
                        [dict(artifact, target=dict(artifact["target"], kind=["lib"]))],
                        [dict(artifact, target=dict(artifact["target"], src_path="other.rs"))],
                        [dict(artifact, target=dict(artifact["target"], name="other"))],
                        [dict(artifact, executable=str(outside))]):
            with self.subTest(records=records), self.assertRaises(SystemExit):
                executable(records, app_id)
        binary = Path(artifact["executable"])
        binary.chmod(0o644)
        with self.assertRaises(SystemExit):
            executable([artifact], app_id)
        binary.unlink()
        with self.assertRaises(SystemExit):
            executable([artifact], app_id)
        binary.symlink_to(outside)
        with self.assertRaises(SystemExit):
            executable([artifact], app_id)


if __name__ == "__main__":
    unittest.main()
