"""Linux Cargo test runner: disposable files, synthetic hardware and private loopback."""
import os
from pathlib import Path
import subprocess
import sys
import tempfile


def run(argv):
    root = Path(__file__).resolve().parents[1]
    binary = Path(argv[0]).resolve(strict=True)
    if not binary.is_relative_to(root / "target"):
        raise ValueError("Expected a workspace test executable")
    with tempfile.TemporaryDirectory() as temp:
        fixtures = Path(temp)
        for name, text in {
            "meminfo": "MemTotal:       16777216 kB\nMemFree:         8388608 kB\nMemAvailable:    8388608 kB\n",
            "cpuinfo": "processor\t: 0\nmodel name\t: Fixture CPU\ncpu cores\t: 1\n",
            "passwd": f"fixture:x:{os.getuid()}:{os.getgid()}:fixture:/home/fixture:/bin/sh\n",
            "machine-id": "1234567890abcdef1234567890abcdef\n",
            "nvidia-smi": "#!/bin/sh\nexit 1\n",
        }.items():
            (fixtures / name).write_text(text)
        (fixtures / "nvidia-smi").chmod(0o755)
        cmd = ["bwrap", "--die-with-parent", "--unshare-all", "--new-session", "--clearenv",
               "--ro-bind", "/usr", "/usr", "--symlink", "usr/bin", "/bin",
               "--symlink", "usr/lib", "/lib", "--symlink", "usr/lib64", "/lib64",
               "--dev", "/dev", "--proc", "/proc", "--tmpfs", "/tmp", "--dir", "/run",
               "--dir", "/sys/class/drm", "--dir", "/home/fixture", "--dir", "/work",
               "--ro-bind", temp, "/fixture", "--ro-bind", str(binary), "/work/test",
               "--setenv", "HOME", "/home/fixture", "--setenv", "TWYN_HOME", "/home/fixture/test",
               "--setenv", "PATH", "/fixture:/usr/bin:/bin", "--setenv", "LANG", "C.UTF-8",
               "--setenv", "TWYN_NO_INSTALL", "1", "--chdir", "/work"]
        for name in ("pkexec", "sudo", "systemctl"):
            if Path("/usr/bin", name).exists():
                cmd.extend(["--ro-bind", "/usr/bin/false", "/usr/bin/" + name])
        for path in ("/etc/ld.so.cache", "/etc/alternatives/awk", str(root/"desktop/tauri.conf.json"),
                     str(root/"target/debug/twyn")):
            if Path(path).exists():
                cmd.extend(["--ro-bind", path, path])
        for path in ("/proc/meminfo", "/proc/cpuinfo", "/etc/passwd", "/etc/machine-id"):
            cmd.extend(["--ro-bind", str(fixtures / Path(path).name), path])
        if argv[1:] == ["--wake-fixture"]:
            cmd += ["--setenv", "__EGL_VENDOR_LIBRARY_FILENAMES", "/usr/share/glvnd/egl_vendor.d/50_mesa.json"]
            ui = str(root / "desktop/ui")
            cmd += ["--ro-bind", ui, ui, "--ro-bind", str(root/"scripts/test_wake.py"), "/work/wake.py",
                    "--ro-bind", "/etc/fonts", "/etc/fonts", "--dir", "/var/cache/fontconfig",
                    "--dir", "/var/lib/xkb", "--dir", "/tmp/.X11-unix",
                    "--setenv", "XKB_CONFIG_ROOT", "/usr/share/X11/xkb",
                    "--setenv", "GDK_BACKEND", "x11", "--setenv", "GSETTINGS_BACKEND", "memory",
                    "--setenv", "LIBGL_ALWAYS_SOFTWARE", "1", "--setenv", "TWYN_PREVIEW", "1",
                    "--setenv", "WEBKIT_DISABLE_DMABUF_RENDERER", "1", "--setenv", "NO_AT_BRIDGE", "1",
                    "--setenv", "DBUS_SESSION_BUS_ADDRESS", "unix:path=/tmp/unavailable",
                    "/usr/bin/xvfb-run", "-e", "/dev/stderr", "-a", "-s", "-screen 0 1400x900x24 -ac",
                    "/usr/bin/python3", "-B", "/work/wake.py"]
            return subprocess.call(cmd)
        return subprocess.call([*cmd, "/work/test", *argv[1:]])


if __name__ == "__main__":
    sys.exit(run(sys.argv[1:]))
