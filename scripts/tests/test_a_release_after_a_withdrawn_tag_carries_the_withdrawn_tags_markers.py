"""A stable tag that never deployed is not the previous release of the next one, so the next
release's notes carry the post-step markers the withdrawn tag's did: v0.8.7 carries
`maintenance-key` because a deployer upgrades to it from v0.8.5 (scripts/release_markers.py;
ADR-0097 d18; the v0.8.6 deployer rehearsal)."""
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import release_markers as M  # noqa: E402

RULESET = '/// The rule-set version.\npub const RULESET: &str = "oml-scan/1.3";\n'


def repo(history):
    """One commit and tag per (tag, maintenance) of `history`, the rule set unchanged."""
    d = tempfile.TemporaryDirectory()
    root = Path(d.name)

    def git(*args):
        subprocess.run(["git", "-C", str(root), "-c", "user.name=t", "-c", "user.email=t@t", *args],
                       check=True, capture_output=True)

    git("init", "-q")
    scanner = root / M.SCANNER_SOURCE
    scanner.parent.mkdir(parents=True)
    scanner.write_text(RULESET)
    roles = root / M.ROLE_SOURCE
    roles.parent.mkdir(parents=True)
    for tag, maintenance in history:
        names = '"reader", "admin"' + (', "maintenance"' if maintenance else "")
        roles.write_text(f"pub const KEY_ROLES: &[&str] = &[{names}];\n")
        git("add", "-A")
        git("commit", "-q", "--allow-empty", "-m", tag)
        git("tag", tag)
    return d, root


class WithdrawnTag(unittest.TestCase):
    def test_v0_8_6_is_withdrawn_with_its_reason(self):
        self.assertIn("v0.8.6", M.WITHDRAWN)
        self.assertIn("whoami", M.WITHDRAWN["v0.8.6"])
        for tag in M.WITHDRAWN:
            self.assertIsNotNone(M.core(tag, M.STABLE), f"{tag} is no stable tag")

    def test_v0_8_7_carries_the_maintenance_key_marker_as_an_upgrade_from_v0_8_5(self):
        d, root = repo([("v0.8.5", False), ("v0.8.6", True), ("v0.8.7", True)])
        with d:
            wanted = M.required(root, "v0.8.7")
            self.assertEqual([m for m, _ in wanted], [M.MAINTENANCE_MARKER])
            self.assertIn("new at v0.8.7, absent at v0.8.5", wanted[0][1])
            self.assertEqual([m for m, _ in M.required(root, "v0.8.6")], [M.MAINTENANCE_MARKER],
                             "the withdrawn tag's own markers are unchanged")

    def test_the_release_after_v0_8_7_compares_with_v0_8_7(self):
        d, root = repo([("v0.8.5", False), ("v0.8.6", True), ("v0.8.7", True), ("v0.8.8", True)])
        with d:
            self.assertEqual(M.required(root, "v0.8.8"), [])


if __name__ == "__main__":
    unittest.main()
