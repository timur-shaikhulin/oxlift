#!/usr/bin/env python3
"""core/confidential.py's own tests, on small repositories made for them.
Run: python3 core/confidential_test.py (in the gate `confidential`)."""
import json
import os
import subprocess
import sys
import tempfile
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import confidential as c  # noqa: E402

TOOL = os.path.join(os.path.dirname(os.path.abspath(__file__)), "confidential.py")


class Guard(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(prefix="confidential-test-")
        self.addCleanup(self.tmp.cleanup)
        self.d = os.path.join(self.tmp.name, "repo")
        os.mkdir(self.d)
        self.git("init", "-q", "-b", "main")
        self.write("a.txt", "public\n")
        self.first = self.commit("first")

    def git(self, *args):
        env = dict(os.environ, GIT_CONFIG_GLOBAL="/dev/null", GIT_CONFIG_SYSTEM="/dev/null")
        return subprocess.run(["git", "-C", self.d, "-c", "user.name=t", "-c", "user.email=t@localhost", *args],
                              env=env, stdout=subprocess.PIPE, check=True, text=True).stdout.strip()

    def write(self, name, text):
        path = os.path.join(self.d, name)
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "w") as f:
            f.write(text)

    def commit(self, message):
        self.git("add", "-A")
        self.git("commit", "-q", "--allow-empty", "-m", message)
        return self.git("rev-parse", "HEAD")

    def run_tool(self, *args, event=None, name="push"):
        env = dict(os.environ, GITHUB_WORKSPACE=self.d, GITHUB_EVENT_NAME=name)
        env.pop("GH_TOKEN", None)
        if event is not None:
            env["GITHUB_EVENT_PATH"] = os.path.join(self.tmp.name, "event.json")
            with open(env["GITHUB_EVENT_PATH"], "w") as f:
                json.dump(event, f)
        r = subprocess.run([sys.executable, TOOL, *args], env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        self.assertNotIn(c.MARKER, r.stdout, "the marker's own line is quoted in a public log")
        return r.returncode, r.stdout

    def test_a_clean_tree_passes(self):
        self.assertEqual(self.run_tool("tree", self.d)[0], 0)

    def test_a_marked_file_fails(self):
        for name in ("a.txt", "docs/new.md"):       # a tracked one, a new one
            self.write(name, f"x\n<!-- {c.MARKER} -->\nsecret words\n")
            rc, out = self.run_tool("tree", self.d)
            self.assertEqual(rc, 1)
            self.assertIn(f"{name}, line 2", out)
            self.assertNotIn("secret words", out)
            os.remove(os.path.join(self.d, name))

    def test_an_ignored_file_is_not_the_repository_s(self):
        self.write(".gitignore", "local.md\n")
        self.write("local.md", c.MARKER)
        self.assertEqual(self.run_tool("tree", self.d)[0], 0)

    def test_a_folder_that_is_no_checkout(self):
        d = os.path.join(self.tmp.name, "plain")
        os.makedirs(os.path.join(d, "sub"))
        with open(os.path.join(d, "sub", "f"), "w") as f:
            f.write(c.MARKER.lower())
        self.assertEqual(self.run_tool("tree", d)[0], 1)

    def test_a_message_fails(self):
        self.commit("second\n\n" + c.MARKER)
        self.assertEqual(self.run_tool("tree", self.d)[0], 1)
        self.assertEqual(self.run_tool("github", event={"before": self.first})[0], 1)

    def test_a_commit_removed_later_fails(self):
        self.write("b.txt", c.MARKER)
        self.commit("in")
        os.remove(os.path.join(self.d, "b.txt"))
        head = self.commit("out")
        rc, out = self.run_tool("github", event={"before": self.first})
        self.assertEqual(rc, 1)
        self.assertIn("its changes", out)
        pr = {"number": 1, "title": "t", "body": None, "head": {"sha": head}, "base": {"sha": self.first}}
        self.assertEqual(self.run_tool("github", event={"pull_request": pr}, name="pull_request")[0], 1)

    def test_a_pull_request_s_text_fails(self):
        pr = {"number": 7, "title": "t", "body": "b", "head": {"sha": self.first}, "base": {"sha": self.first}}
        self.assertEqual(self.run_tool("github", event={"pull_request": pr}, name="pull_request")[0], 0)
        for key in ("title", "body"):
            rc, out = self.run_tool("github", event={"pull_request": dict(pr, **{key: "x " + c.MARKER})}, name="pull_request")
            self.assertEqual(rc, 1)
            self.assertIn("pull request 7", out)

    def test_a_new_branch_and_an_unknown_commit_before(self):
        self.commit("second " + c.MARKER)
        for before in ("0" * 40, "1" * 40):
            self.assertEqual(self.run_tool("github", event={"before": before})[0], 1)


if __name__ == "__main__":
    unittest.main()
