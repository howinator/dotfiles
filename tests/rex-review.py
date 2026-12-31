"""Exercise the follow-up composer and diff preview through real terminal input."""

from importlib import import_module
import unittest


class Review(import_module("rex-home").HomeFixture):
    def test_follow_up_working(self):
        self.env["TEST_MODE"] = "working"
        ui = self.open()
        ui.see("1 · Project")
        ui.send("\tf")
        ui.see("Follow up")
        ui.see("Example preview")
        ui.send("draft\t")
        ui.see("Fix failing CI")
        ui.send("\r")
        ui.see("Fix failing CI on this branch")
        ui.send("\x15Test job\r")
        ui.see("Send to this pane?")
        ui.send("\x1by")
        ui.see("Enter review")
        self.assertFalse(self.calls("send"))
        ui.send("\r")
        ui.see("Send to this pane?")
        ui.send("y")
        ui.see("Submitted to 1 · Project")
        ui.send("q")
        ui.wait()
        self.assertEqual((self.home / "draft").read_text(), "Test job")
        self.assertEqual(len(self.calls("send-key")), 1)

    def test_follow_up_existing_draft(self):
        self.env["DRAFT"] = "In progress"
        ui = self.open("--attention")
        ui.see("1 · Project")
        ui.send("\x06")
        ui.see("Follow up")
        ui.see("Example preview")
        ui.send("Test\r")
        ui.see("Send to this pane?")
        ui.send("y")
        ui.see("existing_draft")
        ui.send("\x1b")
        ui.see("Attention")
        ui.send("\x1b")
        ui.wait()
        self.assertFalse(self.calls("send"))

    def test_diff_all_layers_and_unusual_names(self):
        self.git("switch", "-c", "test")
        (self.repo / "feature").write_text("new branch\n")
        (self.repo / ".gitignore").write_text("secret\n")
        self.git("add", ".")
        self.git("commit", "-m", "Add feature")
        (self.repo / "feature").write_text("edited\n")
        self.git("add", "feature")
        (self.repo / "feature").write_text("final\n")
        name = "--*" + "\t\n" + "$(touch unsafe)"
        (self.repo / name).write_text("new untracked\n")
        (self.repo / "secret").write_text("ignored\n")
        self.fake(
            "fzf",
            """
import shlex,subprocess
cmd=shlex.split(args[args.index("--preview")+1])
assert cmd[-1]=="{1}"
items=sys.stdin.read().splitlines()
if (home/"results").exists(): sys.exit(130)
put("results", [subprocess.check_output(cmd[:-1]+[line.split("\\t")[0]],text=True) for line in items])
print(next(line for line in items if "new " in line))
""",
        )
        self.fake("nvim", 'put("file",args)')
        self.invoke("review", cwd=self.repo)
        content = "\n".join(self.read("results"))
        self.assertIn("final", content)
        self.assertIn("new untracked", content)
        self.assertNotIn("ignored", content)
        self.assertEqual(self.read("file"), ["--", str(self.repo / name)])
        self.assertFalse((self.repo / "unsafe").exists())


if __name__ == "__main__":
    unittest.main()
