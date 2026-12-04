import tempfile
import unittest
from pathlib import Path

import sys
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import lint_practices as L  # noqa: E402

PART = "CREATE TABLE memories (id int, tenant_id int) PARTITION BY LIST (tenant_id);\n"


def tree(files: dict[str, str]) -> Path:
    d = Path(tempfile.mkdtemp())
    for name, text in files.items():
        p = d / name
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(text)
    return d


class Migrations(unittest.TestCase):
    def run_lint(self, sql, **extra):
        return L.lint_migrations(tree({"migrations/0001_p.sql": PART, "migrations/0002_x.sql": sql, **extra}), False)

    def test_a_migration_without_lock_timeout_is_flagged(self):
        self.assertTrue(any("lock_timeout" in p for p in self.run_lint("ALTER TABLE t ADD COLUMN a int;")))

    def test_a_constraint_added_valid_is_flagged(self):
        sql = "SET LOCAL lock_timeout='5s';\nALTER TABLE t ADD CONSTRAINT c CHECK (a > 0);"
        self.assertTrue(any("NOT VALID" in p for p in self.run_lint(sql)))

    def test_not_valid_without_validate_is_flagged_and_a_later_validate_clears_it(self):
        sql = "SET LOCAL lock_timeout='5s';\nALTER TABLE t ADD CONSTRAINT c CHECK (a > 0) NOT VALID;"
        self.assertTrue(any("never VALIDATEd" in p for p in self.run_lint(sql)))
        later = {"migrations/0003_v.sql": "SET LOCAL lock_timeout='5s';\nALTER TABLE t VALIDATE CONSTRAINT c;"}
        self.assertEqual([], [p for p in self.run_lint(sql, **later) if "0002" in p])

    def test_a_check_inline_on_an_added_column_is_flagged_unless_escaped(self):
        sql = "SET LOCAL lock_timeout='5s';\nALTER TABLE t ADD COLUMN a int NOT NULL DEFAULT 1\n    CHECK (a > 0);"
        self.assertTrue(any("inline CHECK" in p for p in self.run_lint(sql)))
        plain = "SET LOCAL lock_timeout='5s';\nALTER TABLE t ADD COLUMN a int NOT NULL DEFAULT 1;"
        self.assertEqual([], [p for p in self.run_lint(plain) if "0002" in p])
        esc = "-- lint:allow column-check a three-row table\n" + sql
        self.assertEqual([], [p for p in self.run_lint(esc) if "0002" in p])

    def test_validate_constraint_in_a_transaction_migration_is_flagged(self):
        head = "SET LOCAL lock_timeout='5s';\n"
        add = "ALTER TABLE t ADD CONSTRAINT c CHECK (a > 0) NOT VALID;\n"
        inside = head + add + "ALTER TABLE t VALIDATE CONSTRAINT c;"
        self.assertTrue(any("VALIDATE CONSTRAINT" in p and "no-transaction" in p
                            for p in self.run_lint(inside)))
        # the same statement in its own no-transaction file is the house way
        split = {"migrations/0003_v.sql": "-- no-transaction\nSET lock_timeout='5s';\nALTER TABLE t VALIDATE CONSTRAINT c;"}
        self.assertEqual([], [p for p in self.run_lint(head + add, **split) if "VALIDATE" in p])
        # a comment that mentions the statement is not the statement
        said = head + "-- ALTER TABLE t VALIDATE CONSTRAINT c is in 0003\n"
        self.assertEqual([], [p for p in self.run_lint(said) if "no-transaction" in p])
        # a reasoned escape clears one, as for the other rules
        esc = "-- lint:allow validate the table is new and empty\n" + inside
        self.assertEqual([], [p for p in self.run_lint(esc) if "no-transaction" in p])
        # an allow-listed old migration is not asked
        root = tree({"migrations/0001_p.sql": "SET LOCAL lock_timeout='5s';\nALTER TABLE t VALIDATE CONSTRAINT c;",
                     "scripts/lint_allow/migrations.txt": "0001_p.sql\n"})
        self.assertEqual([], L.lint_migrations(root, True))

    def test_an_index_on_a_partitioned_table_needs_only_and_attach(self):
        head = "SET LOCAL lock_timeout='5s';\n"
        self.assertTrue(any("ON ONLY" in p for p in self.run_lint(head + "CREATE INDEX i ON memories (id);")))
        self.assertTrue(any("ATTACH" in p for p in self.run_lint(head + "CREATE INDEX i ON ONLY memories (id);")))
        ok = head + "CREATE INDEX i ON ONLY memories (id);\nALTER INDEX i ATTACH PARTITION p_i;"
        self.assertEqual([], [p for p in self.run_lint(ok) if "0002" in p])

    def test_the_allow_list_and_a_reasoned_escape_clear_a_migration(self):
        root = tree({"migrations/0001_p.sql": "ALTER TABLE t ADD COLUMN a int;",
                     "scripts/lint_allow/migrations.txt": "0001_p.sql\n"})
        self.assertEqual([], L.lint_migrations(root, True))
        self.assertTrue(L.lint_migrations(root, False))
        esc = tree({"migrations/0001_p.sql": "-- lint:allow lock_timeout new table only\nCREATE TABLE a (i int);"})
        self.assertEqual([], L.lint_migrations(esc, False))


class ClaimFormatsMigrations(unittest.TestCase):
    """Review of #90 H2: 0032's checks are validated outside its transaction."""

    ROOT = Path(__file__).resolve().parents[2]

    def test_0033_validates_nothing_and_0034_validates_without_a_transaction(self):
        mig = self.ROOT / "migrations"
        head = (mig / "0032_claim_formats.sql").read_text()
        self.assertNotRegex(L.strip_sql(head), r"(?i)VALIDATE\s+CONSTRAINT")
        after = (mig / "0033_claim_formats_validate.sql").read_text()
        self.assertEqual("-- no-transaction", after.splitlines()[0])
        self.assertRegex(after, r"(?i)SET\s+lock_timeout")
        for name in ("memories_format_shape", "memories_title_line", "memories_search_text_by"):
            self.assertRegex(after, rf"(?i)VALIDATE\s+CONSTRAINT\s+{name}\b")


class Ports(unittest.TestCase):
    def test_a_default_to_5432_in_a_test_is_flagged_and_docs_and_annotations_are_not(self):
        root = tree({
            "crates/x/tests/a.rs": 'let u = "postgres://u@127.0.0.1:5432/db";',
            "crates/x/tests/b.rs": 'let u = "postgres://u@127.0.0.1:5432/db"; // lint:allow-5432 ci service',
            "scripts/c.sh": "PORT=${PGPORT:-5432}",
            "docs/d.md": "localhost:5432",
            "crates/x/src/e.rs": 'let u = "localhost:5432";',
        })
        hits = L.lint_ports(root, False)
        self.assertEqual(sorted(h.split(":")[0] for h in hits), ["crates/x/tests/a.rs", "scripts/c.sh"])

    def test_the_allow_list_clears_a_path(self):
        root = tree({"scripts/c.sh": "localhost:5432", "scripts/lint_allow/ports.txt": "scripts/c.sh\n"})
        self.assertEqual([], L.lint_ports(root, True))


class Like(unittest.TestCase):
    def test_like_in_candidate_sql_is_flagged_but_table_like_comments_and_annotations_are_not(self):
        src = "\n".join([
            'let a = "SELECT 1 WHERE name LIKE $1";',
            'let b = "SELECT 1 WHERE name ilike $1";',
            "// a LIKE in a comment",
            'let c = "CREATE TABLE p (LIKE memories INCLUDING ALL)";',
            "// lint:allow-like literal prefix, reviewed against RLS",
            'let d = "SELECT 1 WHERE name LIKE $1";',
        ])
        root = tree({"crates/adapters/oml-pg/src/lib.rs": src})
        self.assertEqual([1, 2], [int(h.split(":")[1]) for h in L.lint_like(root, False)])


SHA_A = "a" * 40
SHA_B = "b" * 40


class Actions(unittest.TestCase):
    def lint(self, **workflows: str) -> list[str]:
        return L.lint_actions(tree({f".github/workflows/{n}.yml": text for n, text in workflows.items()}), False)

    def test_an_action_pinned_by_commit_with_its_tag_passes_and_a_local_action_is_not_asked(self):
        ok = f"steps:\n  - uses: actions/checkout@{SHA_A} # v4.4.0\n  - uses: ./.github/actions/x\n"
        self.assertEqual([], self.lint(a=ok))

    def test_an_action_pinned_by_a_tag_or_a_branch_is_flagged(self):
        for ref in ("v4", "v4.4.0", "main"):
            with self.subTest(ref):
                problems = self.lint(a=f"steps:\n  - uses: actions/checkout@{ref}\n")
                self.assertEqual(1, len(problems), problems)
                self.assertIn("is not pinned to a 40-hex commit SHA", problems[0])
                self.assertTrue(problems[0].startswith(".github/workflows/a.yml:2:"), problems)

    def test_a_short_or_upper_case_sha_is_not_a_pin(self):
        for ref in ("a" * 39, "A" * 40, "a" * 41):
            with self.subTest(ref):
                self.assertEqual(1, len(self.lint(a=f"steps:\n  - uses: actions/checkout@{ref} # v4.4.0\n")))

    def test_a_docker_image_without_a_digest_is_flagged(self):
        self.assertEqual(1, len(self.lint(a="steps:\n  - uses: docker://alpine:3.20\n")))

    def test_a_pin_without_a_tag_comment_is_flagged(self):
        for tail in ("", " # pinned", " #", " # latest"):
            with self.subTest(tail):
                problems = self.lint(a=f"steps:\n  - uses: actions/checkout@{SHA_A}{tail}\n")
                self.assertEqual(1, len(problems), problems)
                self.assertIn("no trailing `# v<tag>` comment", problems[0])

    def test_one_action_at_two_commits_is_flagged_once_naming_both_places(self):
        problems = self.lint(
            a=f"steps:\n  - uses: actions/checkout@{SHA_A} # v4.4.0\n",
            b=f"steps:\n  - uses: actions/checkout@{SHA_B} # v4.3.1\n  - uses: actions/cache@{SHA_A} # v4.3.0\n",
        )
        self.assertEqual(1, len(problems), problems)
        self.assertIn("actions/checkout is pinned to 2 different commits", problems[0])
        self.assertIn("a.yml:2", problems[0])
        self.assertIn("b.yml:2", problems[0])

    def test_a_uses_key_inside_a_comment_or_a_run_script_is_not_a_step(self):
        text = "# uses: actions/checkout@v4\njobs:\n  x:\n    steps:\n      - run: echo uses actions/checkout@v4\n"
        self.assertEqual([], self.lint(a=text))

    def test_an_unpinned_use_is_flagged_in_every_form_yaml_writes_a_uses_key(self):
        forms = {
            "a flow mapping": "steps:\n  - { uses: actions/checkout@v4 }\n",
            "a quoted key": 'steps:\n  - "uses": actions/checkout@v4\n',
            "a single-quoted key": "steps:\n  - 'uses': actions/checkout@v4\n",
            "a space before the colon": "steps:\n  - uses : actions/checkout@v4\n",
            "the value on the next line": "steps:\n  - uses:\n      actions/checkout@v4\n",
            "a folded value": "steps:\n  - uses: >-\n      actions/checkout@v4\n",
            "a tagged value": "steps:\n  - uses: !!str actions/checkout@v4\n",
            "an anchored value": "steps:\n  - uses: &co actions/checkout@v4\n",
            "an alias of a value defined elsewhere": "x: &co actions/checkout@v4\nsteps:\n  - uses: *co\n",
            "a merged mapping": "x: &step { uses: actions/checkout@v4 }\nsteps:\n  - <<: *step\n",
            "a reusable workflow": "jobs:\n  x:\n    uses: org/repo/.github/workflows/w.yml@main\n",
        }
        for name, text in forms.items():
            with self.subTest(name):
                problems = self.lint(a=text)
                self.assertTrue(problems, f"{name} passed unpinned")
                self.assertTrue(
                    all("is not pinned to a 40-hex commit SHA" in p for p in problems), problems
                )

    def test_a_pinned_use_passes_in_those_forms_with_its_tag_comment(self):
        forms = {
            "a flow mapping": f"steps:\n  - {{ uses: actions/checkout@{SHA_A} }} # v4.4.0\n",
            "a quoted key": f'steps:\n  - "uses": actions/checkout@{SHA_A} # v4.4.0\n',
            "a quoted value": f'steps:\n  - uses: "actions/checkout@{SHA_A}" # v4.4.0\n',
            "a space before the colon": f"steps:\n  - uses : actions/checkout@{SHA_A} # v4.4.0\n",
            "the value on the next line": f"steps:\n  - uses:\n      actions/checkout@{SHA_A} # v4.4.0\n",
        }
        for name, text in forms.items():
            with self.subTest(name):
                self.assertEqual([], self.lint(a=text))

    def test_a_sub_path_of_an_action_at_a_second_commit_is_one_action_at_two_commits(self):
        problems = self.lint(
            a=f"steps:\n  - uses: actions/cache@{SHA_A} # v4.3.0\n"
            f"  - uses: actions/cache/restore@{SHA_B} # v4.2.0\n"
        )
        self.assertEqual(1, len(problems), problems)
        self.assertIn("actions/cache is pinned to 2 different commits", problems[0])
        # The same commit under two paths of one repository is one pin.
        self.assertEqual(
            [],
            self.lint(
                a=f"steps:\n  - uses: actions/cache@{SHA_A} # v4.3.0\n"
                f"  - uses: actions/cache/restore@{SHA_A} # v4.3.0\n"
            ),
        )

    def test_a_workflow_that_is_not_yaml_is_named_and_not_skipped(self):
        problems = self.lint(a="steps:\n  - uses: [actions/checkout@v4\n")
        self.assertEqual(1, len(problems), problems)
        self.assertIn("is not YAML", problems[0])

    def test_a_uses_value_that_is_not_text_is_flagged(self):
        problems = self.lint(a="steps:\n  - uses: [actions/checkout@v4]\n")
        self.assertEqual(1, len(problems), problems)
        self.assertIn("is not a string", problems[0])

    def test_the_committed_workflows_are_pinned(self):
        self.assertEqual([], L.lint_actions(Path(__file__).resolve().parents[2], False))


class ClientTier(unittest.TestCase):
    def lint(self, files):
        return L.lint_client(tree(files), True)

    def test_an_adr_handle_a_route_and_a_link_into_the_records_on_the_client_tier_are_flagged(self):
        for text in ("Erasure is ADR-0005 d2.\n", "Read `GET /v2/web/export`.\n", "See /v2/review/held.\n",
                     "A [record](https://github.com/x/y/blob/main/docs/adr/ADR-0001-a.md).\n", "Tracked as FR-12.\n"):
            for path in ("README.md", "docs/index.md", "docs/product/compliance.md", "docs/product/sub/page.md"):
                self.assertEqual(1, len(self.lint({path: text})), (path, text))

    def test_the_engineering_tier_a_plain_page_and_an_issue_number_are_not_flagged(self):
        self.assertEqual([], self.lint({"docs/architecture/x.md": "ADR-0005 and GET /v2/events.\n"}))
        self.assertEqual([], self.lint({"docs/product/x.md": "Erasure is an admin fix, tracked in #534.\n"}))

    def test_a_reasoned_escape_clears_a_line_and_an_empty_one_does_not(self):
        self.assertEqual([], self.lint({"docs/product/x.md": "ADR-0005 <!-- lint:allow-client quoted title -->\n"}))
        self.assertEqual(1, len(self.lint({"docs/product/x.md": "ADR-0005 <!-- lint:allow-client -->\n"})))

    def test_the_repository_s_client_tier_is_clean(self):
        self.assertEqual([], L.lint_client(Path(__file__).resolve().parents[2], True))


class Voice(unittest.TestCase):
    def lint(self, text, path="docs/page.md", **extra):
        return L.lint_voice(tree({path: text, **extra}), True)

    def test_a_second_or_first_person_word_in_prose_is_flagged_with_its_line(self):
        problems = self.lint("# Page\n\nThe key reads it.\nThen you read it, and we approve.\n")
        self.assertEqual(1, len(problems), problems)
        self.assertIn("docs/page.md:4: you, we:", problems[0])

    def test_each_listed_word_is_flagged_whatever_its_case(self):
        words = ("you", "Your", "yours", "yourself", "Yourselves", "We", "our", "ours", "ourselves",
                 "us", "me", "My", "mine", "Let's", "let’s")
        for word in words:
            self.assertEqual(1, len(self.lint(f"A line with {word} in it.\n")), word)

    def test_the_pronoun_i_is_flagged_and_numerals_labels_and_units_are_not(self):
        self.assertEqual(1, len(self.lint("Then I wrote it.\n")))
        self.assertEqual(1, len(self.lint("Then I'm done.\n")))
        self.assertEqual([], self.lint("Phase I ends, option II and IV stay, I/O waits.\n"))
        self.assertEqual([], self.lint("| **I — Exact match** | none |\n"))
        self.assertEqual([], self.lint("It scored 2.73 I against 3.0 I.\n"))
        self.assertEqual([], self.lint("Set i to one.\n"))

    def test_a_line_that_opens_with_a_long_comment_is_still_prose(self):
        self.assertEqual(1, len(self.lint("<!-- a long comment here -->We agree.\n")))
        self.assertEqual(1, len(self.lint("<!--\na two-line comment\n-->We agree.\n")))
        self.assertEqual([], self.lint("<!-- a long comment here -->The key reads it.\n"))
        self.assertEqual([], self.lint("<!-- lint:allow-voice a quotation -->We agree.\n"))

    def test_a_label_numbered_by_option_is_not_the_pronoun(self):
        self.assertEqual([], self.lint("Option I stays and option I is cheaper.\n"))
        self.assertEqual(1, len(self.lint("Then I wrote it.\n")))

    def test_a_word_that_only_contains_one_is_not_flagged(self):
        self.assertEqual([], self.lint("Youth, myself-made, usage, bus, meet and Mycelium.\n"))

    def test_code_comments_urls_link_targets_and_compounds_are_not_prose(self):
        text = (
            "Run `oml read my-key` and see [the page](your-page.md) or <https://us.example>.\n"
            "Also https://example.com/you/our and a read-your-writes token in the US.\n"
            "\n<!-- you may skip\nthis, we said -->\n"
            "\n```sh\necho you\n```\n"
            "\n~~~\nwe\n~~~\n"
            "\nA paragraph.\n\n    echo you\n    echo we\n"
        )
        self.assertEqual([], self.lint(text))

    def test_an_indented_list_continuation_is_still_prose(self):
        problems = self.lint("- an item\n\n    and you continue it.\n")
        self.assertEqual(1, len(problems), problems)

    def test_a_quotation_is_not_prose_even_across_lines(self):
        text = (
            'The page said "Your keys" and “we saw it” and \'my label\'.\n'
            '\nThe operator wrote "keep it, as\nwe agreed" on the day.\n'
            '\nIt said ("did you mean `PgBouncer`").\n'
            "\n> You quote a block.\n"
        )
        self.assertEqual([], self.lint(text))

    def test_a_lone_quotation_mark_hides_nothing(self):
        problems = self.lint('A 12" screen, and then you read it.\n')
        self.assertEqual(1, len(problems), problems)
        problems = self.lint('A stray " mark.\n\nThen you read it.\n')
        self.assertEqual(1, len(problems), problems)
        self.assertIn(":3: you:", problems[0])
        self.assertEqual(1, len(self.lint("The author's key and you.\n")))

    def test_a_reasoned_escape_clears_one_line_and_a_bare_one_does_not(self):
        self.assertEqual([], self.lint("*We Have a Package for You!* <!-- lint:allow-voice a paper's title -->\n"))
        self.assertEqual(1, len(self.lint("*We Have It* <!-- lint:allow-voice -->\n")))
        self.assertEqual(1, len(self.lint("We have it, lint:allow-voice a reason.\n")))

    def test_an_allow_listed_file_is_skipped_and_the_rest_are_not(self):
        root = tree({
            "docs/legal/terms.md": "You agree.\n",
            "docs/page.md": "You agree.\n",
            "scripts/lint_allow/voice.txt": "docs/legal/*.md   # pending removal\n",
        })
        problems = L.lint_voice(root, True)
        self.assertEqual(1, len(problems), problems)
        self.assertIn("docs/page.md", problems[0])
        self.assertEqual(2, len(L.lint_voice(root, False)))

    def test_change_fragments_are_read_and_other_markdown_is_not(self):
        self.assertEqual(1, len(self.lint("You.\n", path="changes/x.md")))
        self.assertEqual([], self.lint("You.\n", path="README.md"))

    def test_the_mcp_tool_descriptions_are_read(self):
        tools = '{"tools": [{"name": "oml_write", "description": "Stores what you know.",' \
                ' "inputSchema": {"properties": {"x": {"description": "As `you` read it."}}}}]}'
        problems = self.lint("Fine.\n", **{"docs/api/mcp-tools.json": tools})
        self.assertEqual(1, len(problems), problems)
        self.assertIn("tools[oml_write].description: you", problems[0])

    def test_the_committed_docs_are_neutral(self):
        self.assertEqual([], L.lint_voice(Path(__file__).resolve().parents[2], True))


if __name__ == "__main__":
    unittest.main()


class Vocabulary(unittest.TestCase):
    """ADR-0091 d11: a former name survives only where lint_allow/rename.txt says why."""

    def test_a_former_word_literal_or_identifier_is_flagged_and_ordinary_english_is_not(self):
        root = tree({
            "a.rs": "let w = workarea_id;\n",
            "b.py": "role = 'dreamer'\n",
            "c.rs": "WorkspaceStatus::Committed\n",
            "d.json": '{"status": "validated"}\n',
            "e.rs": "key.held_by\n",
            "f.ts": 'used_by: "human"\n',
            "ok.md": "the change was committed and validated; the lease is held_by_key\n",
        })
        flagged = {p.split(":")[0] for p in L.lint_vocabulary(root, False)}
        self.assertEqual(flagged, {"a.rs", "b.py", "c.rs", "d.json", "e.rs", "f.ts"})

    def test_an_allow_listed_path_with_a_reason_is_skipped_and_one_without_a_reason_is_refused(self):
        files = {"migrations/0001_init.sql": "CREATE TABLE workareas ();\n"}
        root = tree({**files, "scripts/lint_allow/rename.txt": "migrations/00[0-4]*.sql  # applied, sqlx checksums\n"})
        self.assertEqual([], L.lint_vocabulary(root, True))
        bare = tree({**files, "scripts/lint_allow/rename.txt": "migrations/*.sql\n"})
        with self.assertRaises(SystemExit):
            L.lint_vocabulary(bare, True)

    def test_a_path_holding_a_former_name_is_flagged(self):
        root = tree({"docs/use/workareas.md": "plain text\n"})
        self.assertTrue(any("the path" in p for p in L.lint_vocabulary(root, False)))

    def test_a_line_entry_allows_only_the_lines_holding_its_text(self):
        files = {"docs/adr/ADR-0001-x.md": 'the operator said "one workarea"\nour workarea\n'}
        root = tree({**files, "scripts/lint_allow/rename.txt":
                     'docs/adr/ADR-0001-x.md | "one workarea"  # quoted operator text\n'})
        flagged = [p for p in L.lint_vocabulary(root, True) if p.startswith("docs/")]
        self.assertEqual([p.split(":")[1] for p in flagged], ["2"])

    def test_the_kept_file_names_are_not_former_names(self):
        root = tree({"a.md": "[x](ADR-0091-workareas-become-workspaces-and-the-dreamer-role-becomes-reviewer-on-every.md) "
                             "migrations/0017_workarea_transitions.sql\n"})
        self.assertEqual([], L.lint_vocabulary(root, False))

    def test_human_in_a_holder_identifier_is_flagged_and_its_other_senses_are_not(self):
        root = tree({
            "a.rs": 'reason: "mode_is_human_only"\n',
            "b.rs": 'let marker = "[needs-human]";\n',
            "ok.rs": "human_required_classes, provenance human, a human layout\n",
        })
        flagged = {p.split(":")[0] for p in L.lint_vocabulary(root, False)}
        self.assertEqual(flagged, {"a.rs", "b.rs"})

    def test_a_bare_human_in_a_shell_script_is_flagged(self):
        # A holder value passed as a bare shell word, as quickstart.sh's issue()
        # takes it, carries no quotes for the literal rule to see.
        root = tree({"scripts/q.sh": 'reviewer="$(issue r reviewer human crew/r reviewer)"\n',
                     "scripts/ok.sh": 'issue r reviewer person crew/r reviewer\n'})
        flagged = {p.split(":")[0] for p in L.lint_vocabulary(root, False)}
        self.assertEqual(flagged, {"scripts/q.sh"})


class FormerRole(unittest.TestCase):
    """ADR-0093 d7: the role writer survives only where lint_allow/roles.txt says why, and the
    plain word keeps its other senses."""

    def test_the_writer_role_is_flagged_and_the_lake_writer_is_not(self):
        root = tree({
            "a.rs": "let r = Role::Writer;\n",
            "b.json": '{"role": "writer"}\n',
            "c.sh": "oml keys issue k --grant metals:writer\n",
            "d.md": "oml keys issue k --role writer\n",
            "e.md": "oml keys issue-agent k --write-only\n",
            "f.md": "| `writer` | writes |\n",
            "ok.md": "the lake writer drains the outbox; writer_identity is the writing key\n",
            "ok.rs": "let writer = Client::new(url, key); oml_lakewriter::run(writer);\n",
        })
        flagged = {p.split(":")[0] for p in L.lint_former_role(root, False)}
        self.assertEqual(flagged, {"a.rs", "b.json", "c.sh", "d.md", "e.md", "f.md"})

    def test_the_writer_role_in_docs_prose_and_shell_is_flagged_and_its_plain_senses_are_not(self):
        root = tree({
            "a.md": "issue a writer key for the agent's use\n",
            "b.md": "type a name, keep **writer** and click Issue\n",
            "c.md": "where it holds writer: Claude can remember\n",
            "d.sh": "# grants the agent writer and reader on its root\n",
            "e.md": "check the key has a writer grant on the workspace\n",
            "ok.md": "the lake writer key file; the lake-writer grants; every writer receives alike;\n"
                     "a writer that omits derives_from; why do writers get 503\n",
            "ok.rs": "// a writer key in a Rust comment is not prose this rule reads\n",
        })
        flagged = {p.split(":")[0] for p in L.lint_former_role(root, False)}
        self.assertEqual(flagged, {"a.md", "b.md", "c.md", "d.sh", "e.md"})

    def test_a_roles_entry_allows_its_path_or_its_lines_and_names_a_reason(self):
        files = {"migrations/0001_init.sql": "CHECK (role IN ('reader', 'writer'))\n",
                 "docs/x.md": "Called `writer` before v0.8.4\nthe `writer` role\n"}
        root = tree({**files, "scripts/lint_allow/roles.txt":
                     "migrations/*.sql  # applied\ndocs/x.md | Called `writer`  # names it once\n"})
        flagged = [":".join(p.split(":")[:2]) for p in L.lint_former_role(root, True)]
        self.assertEqual(["docs/x.md:2"], [p for p in flagged if not p.startswith("scripts/")])
        bare = tree({**files, "scripts/lint_allow/roles.txt": "migrations/*.sql\n"})
        with self.assertRaises(SystemExit):
            L.lint_former_role(bare, True)
