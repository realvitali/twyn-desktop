"""Full Linux desktop regression. Invoked inside isolated.py, never on the real display."""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import threading
import time


class Provider(BaseHTTPRequestHandler):
    online = threading.Event()
    cloud = threading.Event()
    observed = threading.Event()
    requests = []

    def log_message(self, *args):
        pass

    def do_GET(self):
        if not self.online.is_set():
            return self.send_error(503)
        if self.path == "/v1/models":
            data = {"data": [{"id":"fixture", "max_model_len":16384}]}
        else:
            data = {"id":"fixture"}
            if self.cloud.is_set():
                data["remote_host"] = "https://fixture.invalid"
            elif self.path == "/v1/model":
                self.observed.set()
        self.send_response(200)
        self.end_headers()
        self.wfile.write(json.dumps(data).encode())

    def do_POST(self):
        data = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        self.requests.append(data["messages"][-1]["content"])
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        self.wfile.write(b'data: {"choices":[{"delta":{"content":"Fixture answer."}}]}\n\ndata: [DONE]\n\n')


def exercise(root, db):
    def x(*args):
        return subprocess.check_output(["xdotool", *args], text=True, timeout=15).strip()

    def expect(query, expected, timeout=10):
        end = time.monotonic() + timeout
        while time.monotonic() < end:
            actual = db.execute(query).fetchone()
            if actual == (expected,):
                return
            time.sleep(.1)
        raise AssertionError((query, expected, actual, Provider.requests))

    draft = "SELECT draft FROM chat WHERE id=2"
    turns = "SELECT count(*) FROM turn WHERE chat=2"
    for attempt in range(2):
        env = dict(os.environ, XDG_RUNTIME_DIR=str(root), GTK_IM_MODULE="ibus")
        if attempt:
            env["TWYN_SYSTEM_INPUT"] = "1"
        app = subprocess.Popen(["/work/test"], env=env)
        try:
            w = x("search", "--sync", "--onlyvisible", "--name", "^Twyn").splitlines()[0]
            x("windowfocus", w)
            time.sleep(3)
            if attempt:
                x("key", "Return")
                expect(turns, 4)
                assert Provider.requests[-1] == "restart"
                break
            # Real keyboard events in both editors. Copy from the search input
            # inside this private X server and verify the exact saved draft.
            x("mousemove", "--window", w, "80", "193", "click", "1")
            time.sleep(.4)
            x("type", "--delay", "80", "search")
            x("key", "--delay", "100", "ctrl+a", "ctrl+c", "Escape")
            x("mousemove", "--window", w, "625", "752", "click", "1")
            time.sleep(.3)
            x("key", "ctrl+v")
            expect(draft, "preservesearch")
            x("key", "ctrl+a")
            x("type", "preserve hello")
            expect(draft, "preserve hello")
            x("key", "Return")
            time.sleep(.5)
            expect(draft, "preserve hello")
            Provider.online.set()
            expect("SELECT instr(v,'127.0.0.1:5001')>0 FROM kv WHERE k='servers'", 1, 20)
            assert not Provider.requests
            x("key", "ctrl+a")
            x("type", "first")
            x("key", "Return")
            expect(turns, 2)
            assert Provider.requests == ["first"]
            Provider.cloud.set()
            x("type", "private draft")
            x("key", "Return")
            time.sleep(1)
            expect(draft, "private draft")
            assert Provider.requests == ["first"], "Cloud model received chat"
            Provider.observed.clear()
            Provider.cloud.clear()
            assert Provider.observed.wait(15), "No automatic retry after cloud rejection"
            time.sleep(.5)
            assert Provider.requests == ["first"]
            x("key", "ctrl+a")
            x("type", "second")
            x("key", "Return")
            expect(turns, 3)
            x("type", "restart")
            expect(draft, "restart")
        finally:
            app.terminate()
            app.wait(5)
    assert db.execute("SELECT q,a FROM turn WHERE chat=1").fetchall() == [("Hi","Hello")]
    expect("PRAGMA integrity_check", "ok")
    print("Wake, cloud refusal, typing, explicit send and restart passed")


if __name__ == "__main__":
    if not __debug__ or Path(__file__) != Path("/work/wake.py") or os.getenv("TWYN_HOME") != "/home/fixture/test":
        raise SystemExit("Use scripts/isolated.py target/debug/twyn-desktop --wake-fixture")
    root = Path(os.environ["TWYN_HOME"])
    root.mkdir(mode=0o700)
    (root/"lockdown").touch()
    db = sqlite3.connect(root/"chats.sqlite3")
    db.executescript("""
        CREATE TABLE kv(k TEXT PRIMARY KEY,v TEXT);
        INSERT INTO kv VALUES ('intro_seen','1'),('tour:0.0.3-alpha','1'),('auto_update','0'),
            ('model','tabbyapi:fixture'),('servers','[["http://192.0.2.1:5000","TabbyAPI"]]');
        CREATE TABLE chat(id INTEGER PRIMARY KEY,title TEXT,draft TEXT,model TEXT);
        INSERT INTO chat VALUES (1,'First','',''),(2,'Other','preserve','');
        CREATE TABLE turn(chat INTEGER,q TEXT,a TEXT);
        INSERT INTO turn VALUES (1,'Hi','Hello'),(2,'Test','Other');
    """)
    with ThreadingHTTPServer(("127.0.0.1",5001), Provider) as server:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        exercise(root, db)
