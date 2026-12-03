"""A shallow checkout holds no earlier tags, so release_markers.py refuses it instead of finding no
previous tag and requiring no marker, and check_release.py refuses a marker step the workflow makes
non-fatal (#349; scripts/release_markers.py, scripts/check_release.py)."""
import copy
import io
import subprocess
import sys
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import yaml  # noqa: E402

import check_release as R  # noqa: E402
import release_markers as M  # noqa: E402


def git(root, *args):
    subprocess.run(["git", "-C", str(root), "-c", "user.name=t", "-c", "user.email=t@t", *args],
                   check=True, capture_output=True)


def history(root, tags):
    git(root, "init", "-q")
    path = root / M.SCANNER_SOURCE
    path.parent.mkdir(parents=True)
    for i, (tag, ruleset) in enumerate(tags):
        path.write_text(f'pub const RULESET: &str = "{ruleset}";\n')
        git(root, "add", "-A")
        git(root, "commit", "-q", "-m", tag)
        git(root, "tag", tag)


def run(root, *argv):
    out, err = io.StringIO(), io.StringIO()
    with redirect_stdout(out), redirect_stderr(err):
        code = M.main([*argv, "--root", str(root)])
    return code, out.getvalue(), err.getvalue()


class Shallow(unittest.TestCase):
    def test_a_shallow_clone_that_lacks_the_earlier_tags_is_refused_by_name(self):
        with tempfile.TemporaryDirectory() as d:
            origin, clone = Path(d) / "origin", Path(d) / "clone"
            origin.mkdir()
            history(origin, [("v0.7.1", "oml-scan/1.1"), ("v0.7.2", "oml-scan/1.2")])
            subprocess.run(["git", "clone", "-q", "--depth", "1", f"file://{origin}", str(clone)],
                           check=True, capture_output=True)
            code, out, err = run(clone, "list", "--tag", "v0.7.2")
            self.assertEqual((code, out), (1, ""))
            self.assertIn("shallow", err)

    def test_a_full_clone_is_not_refused(self):
        with tempfile.TemporaryDirectory() as d:
            root = Path(d)
            history(root, [("v0.7.1", "oml-scan/1.1"), ("v0.7.2", "oml-scan/1.2")])
            code, out, _ = run(root, "list", "--tag", "v0.7.2")
            self.assertEqual(code, 0)
            self.assertIn("admin-rescan-record-held", out)


class Workflow(unittest.TestCase):
    jobs = yaml.safe_load(R.WORKFLOW.read_text())["jobs"]

    def release_step(self, jobs):
        job = next(j for j in jobs.values() if R.step_index(j, "gh release create") is not None)
        return next(s for s in job["steps"] if "release_markers.py append" in str(s.get("run", "")))

    def version_step(self, jobs):
        return next(s for s in jobs["version"]["steps"] if "release_markers.py list" in str(s.get("run", "")))

    def errors(self, jobs):
        found = []
        R.check_release_markers(found, jobs)
        R.check_early_markers(found, jobs)
        return found

    def test_the_workflow_runs_every_marker_step_fatally(self):
        self.assertEqual(self.errors(self.jobs), [])

    def test_a_marker_step_made_non_fatal_is_refused(self):
        for pick in (self.release_step, self.version_step):
            for how in ("or_true", "continue", "if_false"):
                jobs = copy.deepcopy(self.jobs)
                step = pick(jobs)
                if how == "or_true":
                    step["run"] = step["run"].rstrip("\n") + " || true\n"
                elif how == "continue":
                    step["continue-on-error"] = True
                else:
                    step["if"] = "false"
                got = self.errors(jobs)
                self.assertTrue(any("non-fatal" in e for e in got), (pick.__name__, how, got))

    def test_a_marker_job_made_non_fatal_is_refused(self):
        jobs = copy.deepcopy(self.jobs)
        step = self.release_step(jobs)
        job = next(j for j in jobs.values() if step in j.get("steps", []))
        job["continue-on-error"] = True
        self.assertTrue(any("non-fatal" in e for e in self.errors(jobs)))


if __name__ == "__main__":
    unittest.main()
