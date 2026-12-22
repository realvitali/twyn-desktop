"""Exercise native binaries in an empty profile without installing a model."""
import argparse
import json
import os
import secrets
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from contextlib import closing
from pathlib import Path
import sqlite3
import subprocess
import tempfile
import time


def check_fresh(db):
    # In Lockdown the desktop goes straight to an editable empty chat.
    assert db.execute("PRAGMA integrity_check").fetchone() == ("ok",)
    chats = db.execute("SELECT title,draft,hud FROM chat").fetchall()
    assert chats == [("New chat", "", 0)], f"Expected one blank chat, found {len(chats)} rows"
    assert db.execute("SELECT count(*) FROM turn").fetchone() == (0,)
    assert db.execute("SELECT count(*) FROM tool_activity").fetchone() == (0,)

def synthetic_reply(cli, env, locked=False):
    model = "fixture-" + secrets.token_hex(8)
    prompt = "Return the fixture result."
    answer = "Twyn test " + secrets.token_hex(12)
    received = []

    class Fixture(BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def endpoint(self):
            return self.path.removeprefix("http://" + env["OLLAMA_HOST"] + "/").lstrip("/")

        def do_GET(self):
            if self.endpoint() == "v1/models":
                body = {"data": [{"id": model}]}
            elif self.endpoint() == "api/ps":
                body = {"models": [{"name": model}]} if locked else {"models": []}
            else:
                return self.send_error(404)
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.end_headers()
            self.wfile.write(json.dumps(body).encode())

        def do_POST(self):
            body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            if (self.endpoint() != "v1/chat/completions" or body.get("model") != model
                    or body.get("stream") is not True
                    or not any(m.get("role") == "user" and prompt in m["content"]
                               for m in body["messages"])):
                return self.send_error(400)
            received.append(True)
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.end_headers()
            for part in (answer[:9], answer[9:]):
                chunk = {"choices": [{"delta": {"content": part}}]}
                self.wfile.write(f"data: {json.dumps(chunk)}\n\n".encode())
            self.wfile.write(b"data: [DONE]\n\n")

    with ThreadingHTTPServer(("127.0.0.1", 0), Fixture) as server:
        env["OLLAMA_HOST"] = f"127.0.0.1:{server.server_port}"
        env["TWYN_OLLAMA_ONLY"] = "1"
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            output = cli("ask", "--model", "ollama:" + model, prompt)
            assert received == [True] and f"twyn  {answer}" in output
        finally:
            server.shutdown()
            thread.join()
            del env["OLLAMA_HOST"]
            del env["TWYN_OLLAMA_ONLY"]
    print("Synthetic OpenAI streaming response passed")


def run(args, home):
    binary = args.cli.resolve()
    env = {k: v for k, v in os.environ.items() if k.upper() in {
        "PATH", "SYSTEMROOT", "WINDIR", "COMSPEC", "PATHEXT", "PROGRAMFILES",
        "PROGRAMFILES(X86)", "PROGRAMDATA", "DISPLAY", "XAUTHORITY", "LANG",
    }}
    env.update(TWYN_HOME=home, TWYN_NO_INSTALL="1", HOME=home, USERPROFILE=home,
               TEMP=home, TMP=home, TMPDIR=home,
               APPDATA=home, LOCALAPPDATA=home, XDG_CONFIG_HOME=home,
               XDG_DATA_HOME=home, XDG_CACHE_HOME=home, NO_PROXY="*",
               WEBVIEW2_USER_DATA_FOLDER=str(Path(home, "webview")))

    def cli(*args):
        return subprocess.check_output(
            [binary, *args], env=env, timeout=30, encoding="utf-8",
            stderr=subprocess.PIPE, cwd=home
        ).strip()

    version = cli("--version")
    print(version)
    assert version.startswith("twyn ")
    if args.version:
        assert version == "twyn " + args.version
    assert "lockdown" in cli("--help")
    assert "--model" in cli("ask", "--help")
    missing = subprocess.run(
        [binary, "ask", "--model"], env=env, cwd=home,
        timeout=20, text=True, capture_output=True
    )
    assert missing.returncode != 0 and "requires a model ID" in missing.stderr
    for mode in ("on", "off"):
        assert cli("lockdown", mode) == cli("lockdown", "status") == f"Lockdown: {mode}"
        if mode == "on":
            synthetic_reply(cli, env, locked=True)
    synthetic_reply(cli, env)

    def launch(first_db=None):
        with subprocess.Popen([args.desktop.resolve()], env=env, cwd=home,
                              stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL) as app:
            try:
                app.wait(timeout=10)
                raise RuntimeError(f"Desktop exited early: {app.returncode}")
            except subprocess.TimeoutExpired:
                pass
            try:
                # Cold WebView2 startup can outlast the initial survival check.
                # Wait for the UI's first write, then check the exact state after exit.
                deadline = time.monotonic() + 35
                while first_db and time.monotonic() < deadline:
                    if first_db.exists():
                        try:
                            with closing(sqlite3.connect(first_db.as_uri() + "?mode=ro",
                                                         uri=True, timeout=.5)) as db:
                                if db.execute("SELECT 1 FROM chat LIMIT 1").fetchone():
                                    break
                        except sqlite3.OperationalError:
                            pass  # Schema creation can still be in progress.
                    try:
                        app.wait(timeout=.5)
                        raise RuntimeError(f"Desktop exited during startup: {app.returncode}")
                    except subprocess.TimeoutExpired:
                        pass
            finally:
                if app.poll() is None:
                    app.terminate()
                    try:
                        app.wait(timeout=8)
                    except subprocess.TimeoutExpired:
                        app.kill()
                        raise
    if not args.terminal_only:
        fresh = Path(home, "fresh")
        fresh.mkdir()
        env["TWYN_HOME"] = str(fresh)
        assert cli("lockdown", "on") == "Lockdown: on"
        launch(fresh / "chats.sqlite3")
        with closing(sqlite3.connect((fresh / "chats.sqlite3").as_uri() + "?mode=ro", uri=True)) as db:
            check_fresh(db)
        # Older profiles predate the HUD column. Keep the test offline during migration.
        profile = Path(home, "upgrade")
        profile.mkdir()
        env["TWYN_HOME"] = str(profile)
        assert cli("lockdown", "on") == "Lockdown: on"
        saved = profile / "chats.sqlite3"
        with closing(sqlite3.connect(saved)) as db:
            db.executescript("""
                CREATE TABLE chat(id INTEGER PRIMARY KEY, title TEXT, draft TEXT, model TEXT);
                CREATE TABLE turn(chat INTEGER, q TEXT, a TEXT);
                INSERT INTO chat VALUES(42,'Sample','Unsent','');
                INSERT INTO turn VALUES(42,'Hi','Hello');
            """)
        for _ in range(2):
            launch()
            with closing(sqlite3.connect(saved)) as db:
                assert db.execute("PRAGMA integrity_check").fetchone() == ("ok",)
                assert db.execute("SELECT title,draft,hud FROM chat WHERE id=42").fetchone() == ("Sample","Unsent",0)
                assert db.execute("SELECT q,a FROM turn WHERE chat=42").fetchall() == [("Hi","Hello")]
            assert cli("lockdown", "status") == "Lockdown: on"
        print("Desktop first run, profile migration, restart and Lockdown passed")


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("Smoke checks require assertions")
    suffix = ".exe" if os.name == "nt" else ""
    parser = argparse.ArgumentParser()
    parser.add_argument("--cli", type=Path, default=Path("target/debug/twyn" + suffix))
    parser.add_argument("--desktop", type=Path, default=Path("target/debug/twyn-desktop" + suffix))
    parser.add_argument("--terminal-only", action="store_true")
    parser.add_argument("--version")
    profile = tempfile.TemporaryDirectory()
    try:
        run(parser.parse_args(), profile.name)
    finally:
        # WebView2 helpers may still be releasing the disposable profile.
        for attempt in range(21):
            try:
                profile.cleanup()
                break
            except OSError:
                if os.name != "nt" or attempt == 20:
                    raise
                time.sleep(.25)
