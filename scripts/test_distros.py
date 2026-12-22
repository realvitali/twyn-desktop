"""Run the same Linux payload under two other userlands. Provision only by explicit request."""
import argparse
import concurrent.futures
import hashlib
from pathlib import Path
import secrets
import shutil
import subprocess
import sys
import tempfile


IMAGES = ("ubuntu:24.04", "debian:trixie-slim")
SETUP = """
RUN apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
    python3 libwebkit2gtk-4.1-0 libayatana-appindicator3-1 librsvg2-2 libgl1-mesa-dri \
    xvfb xauth x11-utils dbus-daemon fonts-dejavu-core ca-certificates && rm -rf /var/lib/apt/lists/*
USER 1000:1000
WORKDIR /suite
"""


def exercise(image, suite, provision):
    recipe = "FROM " + image + "\n" + SETUP
    tag = "twyn-check:" + hashlib.sha256(recipe.encode()).hexdigest()[:16]
    if provision:
        subprocess.run(["docker", "build", "--pull", "-t", tag, "-"],
                       input=recipe, text=True, check=True, timeout=600)
    # Only these three files enter the container. No host profile, checkout, socket or secrets.
    name = "twyn-smoke-" + secrets.token_hex(12)
    command = ["docker", "run", "--rm", "--init", "--name", name,
               "--pull=never", "--network=none",
               "--read-only", "--cap-drop=ALL", "--security-opt=no-new-privileges",
               "--user=1000:1000", "--tmpfs=/tmp:rw,mode=1777", "--shm-size=512m",
               "-v", f"{suite}:/suite:ro", "-e", f"TWYN_SMOKE_LABEL={image}", tag,
               "timeout", "--kill-after=5s", "175s", "python3", "-u", "-B", "smoke.py",
               "--isolated-xvfb", "--cli", "twyn", "--desktop", "twyn-desktop"]
    print(f"[{image}] starting isolated smoke (175s inside, 200s host limit)", flush=True)
    try:
        subprocess.run(command, check=True, timeout=200)
    except subprocess.TimeoutExpired as exc:
        # Killing the Docker client does not reliably stop its container.
        try:
            subprocess.run(["docker", "rm", "-f", name], timeout=10, check=True)
        except subprocess.SubprocessError as cleanup:
            print(f"[{image}] cleanup failed for {name}: {cleanup}", file=sys.stderr, flush=True)
        raise RuntimeError(f"[{image}] Docker client exceeded 200s ({name})") from exc
    except subprocess.CalledProcessError as exc:
        reason = "inner deadline exceeded" if exc.returncode == 124 else f"exit {exc.returncode}"
        raise RuntimeError(f"[{image}] isolated smoke failed: {reason}") from exc
    print(image, "passed", flush=True)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--provision", action="store_true", help="download and build test images")
    parser.add_argument("--packaged", action="store_true", help="exercise checked release payloads")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        suite = root / "suite"
        suite.mkdir(mode=0o755)
        suite.chmod(0o755)
        if args.packaged:
            deb, = Path("checked").glob("*amd64.deb")
            cli, = Path("checked").glob("twyn-*-linux-x86_64")
            subprocess.run(["dpkg-deb", "-x", deb, root / "deb"], check=True)
            desktop = root / "deb/usr/bin/twyn-desktop"
        else:
            cli, desktop = Path("target/debug/twyn"), Path("target/debug/twyn-desktop")
        for path, name in [(cli, "twyn"), (desktop, "twyn-desktop"), (Path("scripts/smoke.py"), "smoke.py")]:
            shutil.copyfile(path, suite / name)
            (suite / name).chmod(0o555)
        with concurrent.futures.ThreadPoolExecutor(max_workers=2) as pool:
            results = [pool.submit(exercise, image, suite, args.provision) for image in IMAGES]
            failures = [f"{image}: {f.exception()}" for image, f in zip(IMAGES, results)
                        if f.exception()]
        if failures:
            sys.exit("\n".join(failures))


if __name__ == "__main__":
    main()
