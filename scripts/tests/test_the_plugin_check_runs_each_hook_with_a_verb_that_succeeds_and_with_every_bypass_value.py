"""check_plugin.py runs each hook command against a stand-in `oml` whose verb succeeds and asserts
the verb's stdout comes through with exit 0, and against every OML_HOOK_DISABLE value other than 1
and asserts the hook still runs (#540 findings 1 and 2; ADR-0037 d9)."""
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import check_plugin as C  # noqa: E402

SHOWN = Path("hooks.json")
GUARD = '[ "${OML_HOOK_DISABLE:-}" = 1 ] && exit 0; command -v oml >/dev/null 2>&1 || exit 0; '
CHECKED = GUARD + "oml hook pre-tool-use --help >/dev/null 2>&1 || exit 0; oml hook pre-tool-use || exit 1"
GUARDED = GUARD + "oml hook session-start || exit 0"


def errors_for(kind, command, args):
    found = []
    group = {"matcher": None, "hooks": [{"type": "command", "command": command, "timeout": 5}]}
    C.check_hook(SHOWN, "PreToolUse", [group], None, 5, None, args, kind, found)
    return found


class Hooks(unittest.TestCase):
    def test_the_shipped_commands_pass(self):
        self.assertEqual(errors_for("checked", CHECKED, ["hook", "pre-tool-use"]), [])
        self.assertEqual(errors_for("guarded", GUARDED, ["hook", "session-start"]), [])

    def test_a_checked_command_that_drops_the_verbs_stdout_on_success_is_refused(self):
        bad = CHECKED.replace("|| exit 1", "; exit 1")
        got = errors_for("checked", bad, ["hook", "pre-tool-use"])
        self.assertTrue(any("succeeds" in e for e in got), got)

    def test_a_guarded_command_that_drops_the_verbs_stdout_on_success_is_refused(self):
        bad = GUARD + "oml hook session-start >/dev/null; exit 0"
        got = errors_for("guarded", bad, ["hook", "session-start"])
        self.assertTrue(any("succeeds" in e for e in got), got)

    def test_a_command_that_skips_for_any_non_empty_bypass_value_is_refused(self):
        for kind, command, args in (
            ("checked", CHECKED, ["hook", "pre-tool-use"]),
            ("guarded", GUARDED, ["hook", "session-start"]),
        ):
            bad = command.replace('[ "${OML_HOOK_DISABLE:-}" = 1 ]', '[ -n "${OML_HOOK_DISABLE:-}" ]')
            got = errors_for(kind, bad, args)
            self.assertTrue(any("OML_HOOK_DISABLE=" in e and "runs" in e for e in got), (kind, got))


if __name__ == "__main__":
    unittest.main()
