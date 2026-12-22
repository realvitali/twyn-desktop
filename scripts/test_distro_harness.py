"""Offline tests: no Docker daemon, X server, Twyn binaries or network."""
from contextlib import closing, redirect_stdout
import io
from pathlib import Path
import sqlite3
import subprocess
import tempfile
import unittest
from unittest.mock import Mock, call, patch

import smoke
import test_distros as distros


class DistroHarness(unittest.TestCase):
    @patch("test_distros.subprocess.run")
    def test_both_images_keep_isolation_and_deadlines(self, run):
        for image in ("ubuntu:24.04", "debian:trixie-slim"):
            self.assertIn(image, distros.IMAGES)
            distros.exercise(image, Path("/fixture"), False)
            command, = run.call_args.args
            self.assertEqual(command[:2], ["docker", "run"])
            for option in ("--init", "--rm", "--pull=never", "--network=none", "--read-only",
                           "--cap-drop=ALL", "--security-opt=no-new-privileges", "--user=1000:1000",
                           "/fixture:/suite:ro", f"TWYN_SMOKE_LABEL={image}"):
                self.assertIn(option, command)
            self.assertEqual(command[command.index("timeout"):], [
                "timeout", "--kill-after=5s", "175s", "python3", "-u", "-B", "smoke.py",
                "--isolated-xvfb", "--cli", "twyn", "--desktop", "twyn-desktop"])
            self.assertEqual(run.call_args.kwargs, {"check": True, "timeout": 200})
        self.assertEqual(run.call_count, 2)

    @patch("test_distros.subprocess.run")
    def test_client_timeout_removes_only_our_container_and_fails(self, run):
        run.side_effect = [subprocess.TimeoutExpired("docker", 200), None]
        with self.assertRaisesRegex(RuntimeError, "ubuntu:24.04.*200s"):
            distros.exercise("ubuntu:24.04", Path("/fixture"), False)
        command, = run.call_args_list[0].args
        name = command[command.index("--name") + 1]
        self.assertRegex(name, r"^twyn-smoke-[a-f0-9]{24}$")
        run.assert_called_with(["docker", "rm", "-f", name], check=True, timeout=10)

    @patch("test_distros.subprocess.run")
    def test_inner_timeout_and_payload_failure_are_fatal(self, run):
        for code, reason in ((124, "inner deadline"), (1, "exit 1")):
            run.side_effect = subprocess.CalledProcessError(code, "docker")
            with self.assertRaisesRegex(RuntimeError, "debian.*" + reason):
                distros.exercise("debian:trixie-slim", Path("/fixture"), False)


class Display(unittest.TestCase):
    def setUp(self):
        self.home = self.enterContext(tempfile.TemporaryDirectory())
        self.run = self.enterContext(patch("smoke.subprocess.run"))
        self.server = self.enterContext(patch("smoke.subprocess.Popen")).return_value
        self.server.poll.return_value = None
        self.run.return_value.returncode = 0

    def test_authenticated_probe_and_cleanup_on_failure(self):
        with self.assertRaisesRegex(ValueError, "fixture"):
            with smoke.isolated_display(self.home) as env:
                self.assertEqual(env["DISPLAY"], ":99")
                self.assertEqual(Path(env["XAUTHORITY"]).parent, Path(self.home))
                auth, probe = self.run.call_args_list
                self.assertEqual(auth.args[0][0], "xauth")
                self.assertEqual(probe.args[0], ["xdpyinfo"])
                self.assertEqual(probe.kwargs["env"], env)
                self.assertEqual(probe.kwargs["timeout"], 2)
                raise ValueError("fixture")
        self.server.terminate.assert_called_once()
        self.server.wait.assert_called_once_with(timeout=8)

    def test_readiness_failure_is_bounded(self):
        self.run.return_value = Mock(returncode=1, stderr=b"hidden" + b"x" * 512 + b"failed")
        with patch("smoke.time.monotonic", side_effect=[0, 16]):
            with self.assertRaisesRegex(RuntimeError, "Xvfb unavailable.*failed") as error:
                with smoke.isolated_display(self.home):
                    self.fail("unready display accepted")
        self.assertNotIn("hidden", str(error.exception))
        self.server.terminate.assert_called_once()

    def test_dead_server_cannot_pass(self):
        self.server.poll.side_effect = [None, 1, 1]
        with self.assertRaisesRegex(RuntimeError, "Xvfb exited during smoke"):
            with smoke.isolated_display(self.home):
                pass

    def test_stuck_process_is_killed_reaped_and_fails(self):
        self.server.wait.side_effect = [subprocess.TimeoutExpired("fixture", 8), -9]
        with self.assertRaises(subprocess.TimeoutExpired):
            smoke.stop(self.server)
        self.server.kill.assert_called_once()
        self.assertEqual(self.server.wait.call_args_list, [call(timeout=8), call(timeout=3)])

    def test_cli_diagnostics_are_bounded_and_failure_propagates(self):
        error = subprocess.CalledProcessError(1, "fixture", stderr="hidden" + "x" * 2048 + "end")
        with patch("smoke.subprocess.check_output", side_effect=error), redirect_stdout(io.StringIO()) as log:
            with self.assertRaises(subprocess.CalledProcessError):
                smoke.run(Mock(cli=Path("fixture")), self.home, {})
        self.assertIn("terminal: --version", log.getvalue())
        self.assertIn("end", log.getvalue())
        self.assertNotIn("hidden", log.getvalue())


class Payload(unittest.TestCase):
    def setUp(self):
        self.home = self.enterContext(tempfile.TemporaryDirectory())
        self.args = Mock(cli=Path("twyn"), desktop=Path("twyn-desktop"), version="0.0.3-alpha",
                         terminal_only=False)
        self.log = self.enterContext(redirect_stdout(io.StringIO()))
        self.stream = self.enterContext(patch("smoke.synthetic_reply"))
        self.enterContext(patch("smoke.subprocess.check_output", side_effect=[
            "twyn 0.0.3-alpha", "lockdown", "--model", "Lockdown: on", "Lockdown: on",
            "Lockdown: off", "Lockdown: off", "Lockdown: on", "Lockdown: on",
            "Lockdown: on", "Lockdown: on"]))
        self.enterContext(patch("smoke.subprocess.run", return_value=Mock(
            returncode=1, stderr="requires a model ID")))
        self.launch = self.enterContext(patch("smoke.subprocess.Popen"))

    def test_full_smoke(self):
        def desktop(command, *, env, **kwargs):
            profile = Path(env["TWYN_HOME"])
            self.assertEqual(profile.parent, Path(self.home))
            with closing(sqlite3.connect(profile / "chats.sqlite3")) as db:
                if profile.name == "fresh":
                    db.executescript("""
                        CREATE TABLE chat(title, draft, hud);
                        INSERT INTO chat VALUES ('New chat', '', 0);
                        CREATE TABLE turn(q,a);
                        CREATE TABLE tool_activity(id);
                    """)
                elif "hud" not in [r[1] for r in db.execute("PRAGMA table_info(chat)")]:
                    db.execute("ALTER TABLE chat ADD COLUMN hud INTEGER DEFAULT 0")
            app = Mock()
            app.poll.return_value = None
            app.wait.side_effect = [subprocess.TimeoutExpired(command, 10), 0]
            return app

        self.launch.side_effect = desktop
        smoke.run(self.args, self.home, {})
        self.assertEqual([c.kwargs for c in self.stream.call_args_list], [{"locked": True}, {}])
        self.assertEqual(self.launch.call_count, 3)
        for stage in ("first launch", "migration", "restart"):
            self.assertIn(f"desktop: {stage}", self.log.getvalue())

    def test_early_desktop_exit_reports_only_tail_and_fails(self):
        def fail(*args, stderr, **kwargs):
            stderr.write(b"hidden" + b"x" * 2048 + b"startup failed")
            return Mock(returncode=1)

        self.launch.side_effect = fail
        with self.assertRaisesRegex(RuntimeError, "Desktop exited early"):
            smoke.run(self.args, self.home, {})
        self.assertIn("startup failed", self.log.getvalue())
        self.assertNotIn("hidden", self.log.getvalue())


if __name__ == "__main__":
    unittest.main()
