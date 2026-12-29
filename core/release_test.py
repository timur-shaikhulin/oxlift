#!/usr/bin/env python3
"""The tests of what a release does to a library's repository besides the
translation (core/factory.py), of the check of its hand-written zone
(core/written.py) and of what is looked at before a publication
(core/publish_check.py): on small folders made for it, no cargo.
Run: python3 core/release_test.py (gate gates_test)."""

import io
import os
import re
import subprocess
import sys
import tempfile
import unittest
from contextlib import redirect_stdout

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import factory  # noqa: E402
import publish_check  # noqa: E402
import written  # noqa: E402

BLOCK = """# A library

<!-- until the release -->
From git:

```sh
cargo add ox-a --git URL
```
<!-- at the release
From crates.io:

```sh
cargo add ox-a
```
-->

The end.
"""
AFTER = """# A library

From crates.io:

```sh
cargo add ox-a
```

The end.
"""


class Blocks(unittest.TestCase):
    def test_the_second_text_takes_the_place_of_the_first(self):
        self.assertEqual(factory.at_release(BLOCK, "README.md"), AFTER)
        self.assertEqual(factory.at_release(BLOCK + BLOCK, "README.md"), AFTER + AFTER)

    def test_a_block_may_take_a_text_away(self):
        self.assertEqual(factory.at_release("a\n<!-- until the release -->\nb\n<!-- at the release\n-->\nc\n", "x"), "a\nc\n")

    def test_a_text_without_a_block_stays_to_the_letter(self):
        for t in ("", "a", "a\n", "a  \r\nb\n\n", "<!-- a comment\nof two lines -->\n", "`<!-- until the release -->` in a line\n", AFTER):
            self.assertEqual(factory.at_release(t, "x"), t)

    def test_marks_in_a_code_block_are_code(self):
        for fence in ("```", "~~~~"):
            t = f"{fence}html\n<!-- until the release -->\n<!-- at the release\n-->\n{fence}\n"
            self.assertEqual(factory.at_release(t, "x"), t)

    def test_what_is_nearly_a_block_is_an_error(self):
        for t, why in (("<!-- until the release -->\na\n", "x:1: .*not closed"),
                       ("a\n<!-- until the release -->\na\n<!-- at the release\nb\n", "x:2: .*not closed"),
                       ("<!-- until the release -->\n```\n<!-- at the release\nb\n-->\n", "x:1: .*not closed"),
                       ("<!-- at the release\nb\n-->\n", "x:1: .*without"),
                       ("<!-- until the release -->\n<!-- until the release -->\n", "x:2: .*inside the block of line 1"),
                       ("<!-- until the release -->\n<!-- at the release\nb <!-- c -->\n-->\n", "x:3: .*ends its comment"),
                       ("<!-- until the release -->\n<!-- at the release -->\nb\n", "x:2: not a mark"),
                       ("<!--until the release-->\n", "x:1: not a mark"),
                       (" <!-- until the release -->\n", "x:1: not a mark"),
                       ("<!-- Until release -->\n", "x:1: not a mark"),
                       ("<!-- until the release -->\r\n", "x:1: not a mark")):
            with self.assertRaisesRegex(ValueError, why, msg=repr(t)):
                factory.at_release(t, "x")


class Repository(unittest.TestCase):
    """A library's repository in small."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(prefix="release-test-")
        self.addCleanup(self.tmp.cleanup)
        self.d = self.tmp.name
        self.put("CHANGELOG.md", "# Changelog\n\n## Unreleased\n\n- a line\n")
        self.put("oxlift.toml", '[source]\nname = "a"\nversion = "1.0"\n')
        self.put("README.md", BLOCK)
        self.put("docs/ox-b.md", BLOCK)
        self.put("docs/deep/more.md", "No block.  \n")
        self.put("examples/README.md", "No block.\n")

    def put(self, path, text):
        path = os.path.join(self.d, path)
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "w") as f:
            f.write(text)

    def get(self, path):
        with open(os.path.join(self.d, path)) as f:
            return f.read()

    def release(self):
        return subprocess.run([sys.executable, os.path.join(HERE, "factory.py"), "release", self.d, "0.1.0", "2026-12-30"],
                              stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)

    def test_a_release_changes_the_changelog_and_the_texts(self):
        r = self.release()
        self.assertEqual(r.returncode, 0, r.stdout)
        self.assertEqual(self.get("CHANGELOG.md"), "# Changelog\n\n## Unreleased\n\n## 0.1.0 (2026-12-30)\n\n- a line\n\n")
        self.assertEqual((self.get("README.md"), self.get("docs/ox-b.md")), (AFTER, AFTER))
        self.assertEqual(self.get("docs/deep/more.md"), "No block.  \n")
        # (the next release finds no block, and leaves the texts alone)
        self.put("CHANGELOG.md", "## Unreleased\n\n- more\n")
        self.assertEqual(self.release().returncode, 0)
        self.assertEqual(self.get("README.md"), AFTER)

    def test_a_line_of_the_changelog(self):
        for line in ("b", "c", "b"):
            self.assertEqual(factory.main(["factory.py", "changelog", self.d, line]), 0)
        self.assertEqual(self.get("CHANGELOG.md"), "# Changelog\n\n## Unreleased\n\n- a line\n- b\n- c\n\n")

    def test_an_unclosed_block_stops_the_release_before_it_writes(self):
        self.put("docs/ox-b.md", "<!-- until the release -->\na\n")
        before = self.get("CHANGELOG.md")
        r = self.release()
        self.assertEqual(r.returncode, 1)
        self.assertIn("docs/ox-b.md:1: the block", r.stdout)
        self.assertEqual((self.get("CHANGELOG.md"), self.get("README.md")), (before, BLOCK))

    def test_the_workflow_commits_what_a_release_changes(self):
        with open(os.path.join(os.path.dirname(HERE), ".github", "workflows", "release.yml")) as f:
            add = re.search(r"^ *git add -A (.*)$", f.read(), re.M).group(1).split()
        self.assertLessEqual({"CHANGELOG.md", "README.md", "docs"}, set(add))

    def faults(self):
        bad = []
        written.check_markdown(self.d, bad)
        written.check_version(self.d, bad)
        return bad

    def test_the_text_for_the_release_is_checked_before_it(self):
        self.put("README.md", BLOCK)
        self.assertEqual([b for b in self.faults() if "README.md" in b], [])
        self.put("README.md", BLOCK.replace("From crates.io:", "[From](nowhere.md) a 2.0:"))
        got = "\n".join(self.faults())
        self.assertIn("README.md (at the release):3: the link nowhere.md leads nowhere", got)
        self.assertIn("README.md (at the release):3: a 2.0, and oxlift.toml translates 1.0", got)

    def test_a_block_no_release_changes_or_reads_is_a_fault(self):
        self.put("examples/README.md", BLOCK)
        self.put("docs/ox-b.md", "<!-- until the release -->\n")
        got = "\n".join(self.faults())
        self.assertIn("examples/README.md: a block", got)
        self.assertIn("docs/ox-b.md:1: the block", got)


    def crate(self):
        """The crate ox-a, whose README is the repository's."""
        self.put("oxlift.toml", '[source]\nname = "a"\nversion = "1.0"\n[crates]\nversion = "0.1.0"\n')
        self.put("crates/ox-a/Cargo.toml", '[package]\nname = "ox-a"\nrepository = "https://host/o/a"\nreadme = "../../README.md"\n')
        self.put("docs/limits.md", "# Limits\n")
        self.put("docs/deep/more.md", "No block.\n")

    def of_release(self):
        bad = []
        notes = written.check_release(self.d, bad)
        return bad, notes

    def test_a_block_left_is_a_fault_in_the_commit_of_a_release_only(self):
        self.crate()
        bad, notes = self.of_release()
        self.assertEqual((bad, len(notes)), ([], 2))        # (README.md and docs/ox-b.md)
        self.assertEqual(self.release().returncode, 0)
        self.assertEqual(self.of_release(), ([], []))
        self.put("README.md", BLOCK)                        # the release's commit without its texts
        self.assertEqual(self.of_release(), (["README.md: still says what is true until the release"], []))
        self.put("CHANGELOG.md", self.get("CHANGELOG.md").replace("## Unreleased\n", "## Unreleased\n\n- more\n"))
        self.assertEqual(self.of_release()[0], [])          # (a text for the next one)

    def test_a_readmes_links_as_crates_io_takes_them(self):
        self.crate()
        full = "https://host/o/a/blob/main/docs/limits.md#limits"
        self.put("README.md", f'[a](docs/limits.md) [b]({full}) [c](#here) [d](https://host/x)\n'
                              '<img src="docs/limits.md"> <source srcset="docs/limits.md 2x">\n[e]: docs/limits.md\n```\n[f](docs/f.md)\n```\n')
        self.assertEqual(self.faults(), [])
        self.assertEqual(len(self.of_release()[1]), 1 + 4)  # (the block of docs/ox-b.md; a, img, source, e)
        self.assertEqual(self.release().returncode, 0)
        bad, notes = self.of_release()
        self.assertEqual((len(bad), notes), (4, []))
        self.assertIn("README.md:1: the link docs/limits.md leads to crates/ox-a/docs/limits.md on crates.io", bad[0])
        self.put("README.md", f"[b]({full})\n")
        self.assertEqual(self.of_release(), ([], []))

    def test_a_full_address_into_the_repository_is_looked_up(self):
        self.crate()
        self.put("README.md", "[a](https://host/o/a/blob/main/docs/none.md)\n[b](https://host/o/a/issues/1)\n[c](https://host/o/ab/blob/main/none.md)\n")
        self.assertEqual(self.faults(), ["README.md:1: the link https://host/o/a/blob/main/docs/none.md leads nowhere"])


class Publication(unittest.TestCase):
    GOOD = {"description": "d", "license": "MIT", "repository": "r", "homepage": "h", "readme": "README.md",
            "keywords": ["pure-rust", "sql"], "categories": ["database"]}

    def test_a_manifest(self):
        faults = publish_check.manifest_faults
        self.assertEqual(faults(self.GOOD), [])
        self.assertEqual(faults(dict(self.GOOD, homepage="")), ["no homepage"])
        self.assertEqual(len(faults(dict(self.GOOD, keywords=["a", "b", "c", "d", "e", "f"]))), 1)
        self.assertEqual(len(faults(dict(self.GOOD, description="d" * 1001))), 1)
        self.assertEqual(faults(self.GOOD, {"database"}), [])
        self.assertEqual(faults(self.GOOD, {"games"}), ["crates.io has no category 'database'"])
        for word in ("a b", "x" * 21, "-a", "é"):
            self.assertEqual(len(faults(dict(self.GOOD, keywords=[word]))), 1, word)

    def test_a_packages_files(self):
        faults = publish_check.package_faults
        names = ["Cargo.toml", "Cargo.toml.orig", "Cargo.lock", "LICENSE-MIT", "LICENSE-APACHE", "NOTICE", "NOTICE-A",
                 "ox-b.md", "src/lib.rs", "src/crt/mod.rs", "tests/a.rs"]
        self.assertEqual(faults(names, "ox-b.md", ["NOTICE", "NOTICE-A"]), [])
        self.assertEqual(faults(names[1:] + ["src/a.log", "notes.md"], "ox-b.md", ["NOTICE", "NOTICE-A"]),
                         ["Cargo.toml is missing", "notes.md does not belong there", "src/a.log does not belong there"])

    def test_the_librarys_own_manifests(self):
        # (libs/*/lib.sh's lines, before a crate is made of them)
        root = os.path.dirname(HERE)
        for lib in sorted(os.listdir(os.path.join(root, "libs"))):
            sh = os.path.join(root, "libs", lib, "lib.sh")
            if not os.path.isfile(sh):
                continue
            with open(sh) as f:
                for words in re.findall(r"^\s*'keywords = (\[.*?\])'", f.read(), re.M):
                    self.assertEqual(publish_check.manifest_faults(dict(self.GOOD, keywords=re.findall(r'"([^"]*)"', words))), [], lib)

    def test_no_folder_is_no_check(self):
        with redirect_stdout(io.StringIO()), self.assertRaises(SystemExit):
            publish_check.main(["publish_check.py"])


if __name__ == "__main__":
    unittest.main()
