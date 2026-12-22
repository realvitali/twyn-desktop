"""Linux: exercise real Tauri keyboard focus on a private X server with synthetic chat data."""
import os
from pathlib import Path
import select
import subprocess
import sys
import tempfile
import time


def exercise():
    def x(*args):
        return subprocess.check_output(["/usr/bin/xdotool", *args], timeout=12, text=True).strip()

    processes = []
    def start(*args, stdout=subprocess.DEVNULL):
        p = subprocess.Popen(args, stdout=stdout, text=True)
        processes.append(p)
        return p

    try:
        wm = start("openbox", "--sm-disable")
        # Wait for the private window manager before mapping the fixture.
        # Otherwise Openbox can reparent it during the first visibility check.
        deadline = time.monotonic() + 12
        while "window id #" not in subprocess.check_output(
                ["xprop", "-root", "_NET_SUPPORTING_WM_CHECK"], text=True, timeout=3):
            if wm.poll() is not None or time.monotonic() >= deadline:
                raise TimeoutError(f"Openbox did not start; status: {wm.poll()}")
            time.sleep(.05)
        app = start("target/debug/examples/ready_chat", stdout=subprocess.PIPE)
        def receive(message, timeout=12):
            if not select.select([app.stdout], [], [], timeout)[0]:
                raise TimeoutError(f"Missing UI event: {message}; app status: {app.poll()}")
            event = app.stdout.readline().strip()
            print(event, flush=True)
            return event

        def expect(message):
            event = receive(message)
            assert event == message, (event, message)

        ready, left, edge, center, sx, sy = receive("Ready composer", 30).split()
        assert ready == "Ready"
        w = x("search", "--sync", "--onlyvisible", "--pid", str(app.pid)).splitlines()[0]
        x("mousemove", "--window", w, sx, sy, "click", "1", "type", "--delay", "70", "search")
        expect("Search typed")
        x("key", "Escape")

        def type_in_chat(text, y):
            x("mousemove", "--window", w, left, y, "click", "1", "type", "--delay", "70", text)

        # The bottom padding is inside the visible composer but outside the textarea.
        type_in_chat("first", edge)
        expect("First draft")
        start("xmessage", "-title", "OtherFixture", "-geometry", "150x80+5+5", "Other")
        other = x("search", "--sync", "--onlyvisible", "--name", "OtherFixture")
        x("windowactivate", "--sync", other)
        assert x("getactivewindow") == other
        type_in_chat(" second", center)
        assert x("getactivewindow") == w
        expect("Refocused")
        x("key", "Return")
        expect("Streaming")
        x("type", "follow")
        x("key", "shift+Return")
        x("type", "up")
        # Leave before the debounced draft save completes the synthetic stream.
        x("windowactivate", "--sync", other)
        expect("Completed")
        time.sleep(.3)
        assert x("getactivewindow") == other, "Reply completion stole focus"
        x("windowactivate", "--sync", w)
        x("type", "!")
        expect("Follow-up preserved")
        x("key", "ctrl+n")
        time.sleep(.4)
        x("type", "after greeting")
        expect("New draft")
        x("key", "Return")
        expect("Ready chat keyboard test passed")
    finally:
        for p in reversed(processes):
            p.terminate()
            p.wait(timeout=5)


if __name__ == "__main__":
    if sys.argv[1:] == ["--private-display"] and os.environ.get("TWYN_TEST_DISPLAY") == os.environ["HOME"]:
        exercise()
    else:
        subprocess.run(["cargo", "build", "--locked", "--offline", "-p", "twyn-desktop",
                        "--example", "ready_chat"], check=True)
        with tempfile.TemporaryDirectory() as home:
            # This private display needs a session bus, but no host services.
            # Portal activation can otherwise leave a dead FUSE mount at $HOME/doc.
            bus = Path(home, "session.conf")
            bus.write_text("""<busconfig>
              <type>session</type><listen>unix:tmpdir=/tmp</listen>
              <auth>EXTERNAL</auth>
              <policy context="default">
                <allow own="*"/><allow send_destination="*"/><allow receive_sender="*"/>
              </policy>
            </busconfig>""")
            env = dict(PATH="/usr/bin:/bin", HOME=home, TWYN_HOME=home, TWYN_TEST_DISPLAY=home,
                       XDG_RUNTIME_DIR=home, XDG_DATA_DIRS="/usr/share", GDK_BACKEND="x11",
                       LANG="C.UTF-8", GIO_USE_VFS="local", WEBKIT_DISABLE_COMPOSITING_MODE="1",
                       GDK_SCALE="1", GDK_DPI_SCALE="1",
                       LIBGL_ALWAYS_SOFTWARE="1", WEBKIT_DISABLE_DMABUF_RENDERER="1",
                       NO_AT_BRIDGE="1", GTK_USE_PORTAL="0", GSETTINGS_BACKEND="memory")
            subprocess.run(["xvfb-run", "-a", "-s", "-screen 0 1400x900x24",
                            "dbus-run-session", f"--config-file={bus}", "--", sys.executable, str(Path(__file__).resolve()), "--private-display"],
                           env=env, check=True)
