"""Offline shared controls and Pipsqueak workflow policy checks."""
import sys
sys.dont_write_bytecode = True

import copy
import json
from pathlib import Path
import runpy
import unittest
from unittest.mock import patch

from shared.passed_pr import decide, inventory
from shared.scope import check_guidance, guidance, git
from shared.test_passed_pr import BASE, COMPARE, HEAD, JOBS, MERGE, PULLS, RUNS, TESTED, TREE, PassedPr, receipt
from shared import test_scope

DEV = Path(__file__).resolve().parent
FROZEN_FIXTURES = DEV / "test-passed-pr-fixtures/coordination-77"
POLICY = runpy.run_path(str(DEV / "passed-pr"))
CHECKS = POLICY["CHECKS"]


class Pipsqueak(unittest.TestCase):
    def setUp(self):
        self.data = receipt(POLICY["WORKFLOW"], CHECKS)

    def passed(self, data=None):
        return decide((data or self.data).__getitem__, "o/r", MERGE, BASE,
                      POLICY["WORKFLOW"], CHECKS)[0]

    def test_identical_passing_pr_is_reused(self):
        self.assertTrue(self.passed())

    def test_any_doubt_runs_everything(self):
        for path, value in ((PULLS, []), (RUNS, {"workflow_runs": []}),
                            (COMPARE, {"merge_base_commit": {"sha": HEAD}, "files": []})):
            data = copy.deepcopy(self.data)
            data[path] = value
            self.assertFalse(self.passed(data))
        for path in ("Cargo.lock", "sub/Cargo.toml", ".github/workflows/native.yml",
                     "dev/passed-pr", "dev/shared/scope.py"):
            data = copy.deepcopy(self.data)
            data[COMPARE]["files"][0]["filename"] = path
            self.assertFalse(self.passed(data))

    def test_guidance_fixtures_force_full_reuse(self):
        fixtures = sorted(FROZEN_FIXTURES.glob("*.md"))
        self.assertEqual({p.name for p in fixtures}, {"before.md", "after.md", "README.md", "resilience.md"})
        for path in fixtures:
            name = str(path.relative_to(DEV.parent))
            for change in (
                {"status": "modified", "filename": name},
                {"status": "renamed", "filename": "moved.md", "previous_filename": name},
                {"status": "renamed", "filename": name, "previous_filename": "moved.md"},
            ):
                with self.subTest(change=change):
                    data = copy.deepcopy(self.data)
                    data[COMPARE]["files"][0].update(change)
                    self.assertFalse(self.passed(data))

    def test_only_planned_jobs_may_be_skipped(self):
        for job in self.data[JOBS]["jobs"]:
            data = copy.deepcopy(self.data)
            data[JOBS]["jobs"].append(copy.deepcopy(job))
            data[JOBS]["total_count"] += 1
            self.assertFalse(self.passed(data))

    def test_each_parallel_check_must_succeed(self):
        for name in CHECKS:
            for status in ("failure", "skipped", "cancelled", None):
                data = copy.deepcopy(self.data)
                next(job for job in data[JOBS]["jobs"] if job["name"] == name)["conclusion"] = status
                self.assertFalse(self.passed(data))
            data = copy.deepcopy(self.data)
            data[JOBS]["jobs"] = [job for job in data[JOBS]["jobs"] if job["name"] != name]
            data[JOBS]["total_count"] -= 1
            self.assertFalse(self.passed(data))

    def test_incomplete_job_page_is_not_proof(self):
        self.data[JOBS]["total_count"] += 1
        self.assertFalse(self.passed())

    def test_failed_lookup_raises(self):
        del self.data[PULLS]
        with self.assertRaises(KeyError):
            self.passed()

    def test_workflow_inventory_and_fallback(self):
        ci = (DEV.parent / ".github/workflows/ci.yml").read_text()
        checks = (DEV.parent / ".github/workflows/native.yml").read_text()
        jobs = [line[2:-1] for line in checks.split("jobs:\n", 1)[1].splitlines()
                if line.startswith("  ") and not line.startswith("   ") and line.endswith(":")]
        self.assertCountEqual(jobs, ["guidance", "native", "terminal-normal", "terminal-optimized"])
        expected = ("checks / native", "checks / Terminal harness controls (normal)",
                    "checks / Terminal harness controls (optimized)")
        self.assertEqual(CHECKS, expected)
        self.assertEqual(POLICY["WORKFLOW"], "native.yml")
        self.assertEqual(set(inventory(CHECKS, False)), {
            "Select checks", "Look for a passing PR run", "CI result", "checks / Guidance", *expected})
        self.assertIn("needs.plan.outputs.scope == 'guidance'", ci)
        self.assertIn('git checkout --detach "$BEFORE"', ci)
        self.assertIn('test "$CHECK_RESULT" = success', ci)
        self.assertEqual(checks.count("!inputs.guidance"), 3)
        for command in ("dev/check-terminal", "dev/check-thread", "dev/check-reconnect",
                        "dev/check-restart", "dev/check-hierarchy", "dev/check-mouse",
                        "dev/check-home", "cargo test --locked", "cargo build --locked --bin pipsqueak",
                        "dev/test-release.py", "dev/check-sdk sdk-candidate"):
            self.assertIn(command, checks)
        for mode in ("python3 -B", "python3 -O -B"):
            self.assertIn(mode, checks)



class PipsqueakGuidance(test_scope.Guidance):
    def test_output_schema_is_a_build_input_not_guidance(self):
        Path("docs").mkdir()
        schema = Path("docs/output.schema.json")
        schema.write_text('{}\n')
        base = self.commit()
        schema.write_text('{"type":"object"}\n')
        head = self.commit()
        merge = git("commit-tree", "HEAD^{tree}", "-p", base, "-p", head, "-m", "merge").strip()
        self.assertEqual(guidance(base, merge, head, POLICY["GUIDES"]), {})

    def test_coordination_replay(self):
        read_text = Path.read_text

        def frozen_reads(path, *args, **kwargs):
            if path == DEV.parent / "AGENTS.md":
                raise AssertionError("coordination replay must not read the live guide")
            return read_text(path, *args, **kwargs)

        with patch.object(Path, "read_text", frozen_reads):
            self.coordination_replay()

    def coordination_replay(self):
        fixture = FROZEN_FIXTURES
        original = (fixture / "before.md").read_text()
        updated = (fixture / "after.md").read_text()
        Path("docs").mkdir()
        Path("docs/resilience.md").write_text((fixture / "resilience.md").read_text())
        Path("README.md").write_text((fixture / "README.md").read_text())
        Path(".github/workflows").mkdir(parents=True)
        Path(".github/workflows/ci.yml").write_text((fixture / "ci.yml").read_text())
        self.guide.write_text(original)
        base = self.commit()
        self.guide.write_text(updated)
        head = self.commit()
        merge = git("commit-tree", "HEAD^{tree}", "-p", base, "-p", head, "-m", "merge").strip()
        changed = guidance(base, merge, head, POLICY["GUIDES"])
        self.assertEqual(set(changed), {"AGENTS.md"})
        check_guidance(merge, changed, POLICY["GUIDES"], POLICY["LINKS"])
        # Bind the reuse receipt to the very same committed guidance decision.
        tree = git("rev-parse", f"{head}^{{tree}}").strip()
        text = json.dumps(receipt(POLICY["WORKFLOW"], CHECKS, prose=True))
        for old, new in ((BASE, base), (HEAD, head), (MERGE, merge), (TESTED, merge), (TREE, tree)):
            text = text.replace(old, new)
        data = json.loads(text)
        comparison = f"repos/o/r/compare/{base}...{merge}"
        patch = git("diff", base, merge, "--", "AGENTS.md")
        patch = patch[patch.index("@@"):].rstrip("\n")
        data[comparison]["files"] = [{"filename": "AGENTS.md", "status": "modified",
                                       "changes": sum(line.startswith(("+", "-")) for line in patch.splitlines()),
                                       "patch": patch}]
        self.assertTrue(decide(data.__getitem__, "o/r", merge, base,
                               POLICY["WORKFLOW"], CHECKS, guides=changed)[0])
        jobs = next(value for key, value in data.items() if key.endswith("/jobs?per_page=100"))
        next(job for job in jobs["jobs"] if job["name"] == "checks / Guidance")["conclusion"] = "skipped"
        self.assertFalse(decide(data.__getitem__, "o/r", merge, base,
                                POLICY["WORKFLOW"], CHECKS, guides=changed)[0])
        with self.assertRaisesRegex(ValueError, "unreviewed external link"):
            check_guidance(merge, changed, POLICY["GUIDES"], set())


if __name__ == "__main__":
    unittest.main()
