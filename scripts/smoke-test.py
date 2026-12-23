#!/usr/bin/env python3
"""CI smoke test: real request + real GUI startup, on Linux/macOS/Windows.

Two halves, both against the built binaries (no mocks):

1. Request: a throwaway HTTP server on 127.0.0.1 and a one-request
   OpenCollection folder; `nyawit-cli run` must send the request, get the
   200 JSON back and exit 0. This exercises the same core/transport stack
   the GUI sends with.
2. Startup: the GUI binary itself, booted against a throwaway profile
   (`NYAWIT_DATA_DIR`) with `NYAWIT_SMOKE_EXIT_AFTER_MS` set. The app
   writes `ready` to `NYAWIT_SMOKE_READY_FILE` only after the window is
   up and the background boot load has landed, then exits 0 by itself.
   A crash, a hung boot (`boot-timeout`) or a missing marker fails here.
   On Linux without a display the app runs under `xvfb-run` when present.

Usage: smoke-test.py --app <nyawit> --cli <nyawit-cli> [--timeout 90]
"""

import argparse
import json
import os
import shutil
import subprocess
import sys
import tempfile
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path


def fail(message):
    print(f"SMOKE FAIL: {message}", file=sys.stderr)
    sys.exit(1)


class Handler(BaseHTTPRequestHandler):
    seen = []

    def do_GET(self):
        Handler.seen.append(self.path)
        body = json.dumps({"ok": True, "path": self.path}).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *args):
        pass


def write_collection(root: Path) -> Path:
    collection = root / "smoke-collection"
    collection.mkdir(parents=True)
    (collection / "opencollection.yml").write_text(
        "opencollection: 1.0.0\ninfo:\n  name: Smoke\nbundled: false\n"
    )
    (collection / "health.yml").write_text(
        "info:\n"
        "  name: Health\n"
        "  type: http\n"
        "  seq: 1\n"
        "http:\n"
        "  method: GET\n"
        "  url: '{{base_url}}/health'\n"
        "  auth: inherit\n"
        "settings:\n"
        "  encodeUrl: true\n"
        "  timeout: 0\n"
        "  followRedirects: true\n"
        "  maxRedirects: 5\n"
        "  forwardAuthorizationHeader: false\n"
    )
    return collection


def smoke_request(cli: str, root: Path, timeout: int) -> None:
    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    port = server.server_address[1]
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        collection = write_collection(root)
        result = subprocess.run(
            [
                cli,
                "run",
                str(collection),
                "--var",
                f"base_url=http://127.0.0.1:{port}",
                "--timeout",
                "10000",
                "--json",
            ],
            capture_output=True,
            text=True,
            timeout=timeout,
        )
    except subprocess.TimeoutExpired:
        fail(f"nyawit-cli run did not finish within {timeout}s")
    finally:
        server.shutdown()
    print(result.stdout)
    if result.returncode != 0:
        fail(
            f"nyawit-cli run exited {result.returncode}\n{result.stderr}"
        )
    if "/health" not in Handler.seen:
        fail(f"server never saw /health (saw {Handler.seen})")
    if "200" not in result.stdout:
        fail("CLI report does not mention status 200")
    print("SMOKE OK request: GET /health -> 200 via nyawit-cli")


def smoke_startup(app: str, root: Path, timeout: int) -> None:
    data_dir = root / "data"
    ready = root / "ready.txt"
    env = dict(os.environ)
    env["NYAWIT_DATA_DIR"] = str(data_dir)
    env["NYAWIT_SMOKE_EXIT_AFTER_MS"] = "1500"
    env["NYAWIT_SMOKE_READY_FILE"] = str(ready)
    # Software rendering where the platform needs a hint; harmless elsewhere.
    env.setdefault("WGPU_POWER_PREF", "low")

    command = [app]
    if sys.platform.startswith("linux") and not env.get("DISPLAY"):
        xvfb = shutil.which("xvfb-run")
        if not xvfb:
            fail("no DISPLAY and no xvfb-run: cannot open the GUI window")
        command = [xvfb, "-a", "-s", "-screen 0 1280x800x24", app]

    try:
        result = subprocess.run(
            command,
            capture_output=True,
            text=True,
            timeout=timeout,
            env=env,
        )
    except subprocess.TimeoutExpired:
        fail(f"GUI did not exit by itself within {timeout}s (hung boot?)")
    if result.stdout:
        print(result.stdout)
    if result.stderr:
        print(result.stderr, file=sys.stderr)
    if result.returncode != 0:
        fail(f"GUI exited {result.returncode}")
    if "panic" in (result.stderr or "").lower():
        fail("GUI stderr mentions a panic")
    if not ready.exists():
        fail("GUI exited without writing the ready marker")
    marker = ready.read_text().strip()
    if marker != "ready":
        fail(f"ready marker says {marker!r}, expected 'ready'")
    log = data_dir / "nyawit.log"
    if log.exists() and "panic" in log.read_text(errors="replace").lower():
        fail("nyawit.log mentions a panic")
    print("SMOKE OK startup: window up, boot load landed, clean self-exit")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--app", required=True, help="path to the nyawit binary")
    parser.add_argument("--cli", required=True, help="path to the nyawit-cli binary")
    parser.add_argument("--timeout", type=int, default=90)
    args = parser.parse_args()
    for label, path in (("app", args.app), ("cli", args.cli)):
        if not Path(path).is_file():
            fail(f"{label} binary not found: {path}")
    with tempfile.TemporaryDirectory(prefix="nyawit-smoke-") as tmp:
        root = Path(tmp)
        smoke_request(args.cli, root, args.timeout)
        smoke_startup(args.app, root, args.timeout)
    print("SMOKE OK all")


if __name__ == "__main__":
    main()
