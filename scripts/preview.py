"""Serve only Twyn UI assets and the in-memory design fixture on loopback."""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import mimetypes
from urllib.parse import urlsplit

from test_journeys import FIXTURE, ROOT

DESIGN = Path(__file__).resolve().parent / "preview"


class Preview(BaseHTTPRequestHandler):
    def do_GET(self):
        if self.headers.get("Host") not in ("127.0.0.1:47632", "localhost:47632"):
            return self.send_error(403)
        name = urlsplit(self.path).path[1:] or "review.html"
        if name == "fixture.js":
            data = FIXTURE.encode() + (DESIGN/"demo.js").read_bytes()
        else:
            base = DESIGN if name in ("review.html", "concept.css") else ROOT
            file = (base/name).resolve()
            if not file.is_relative_to(base) or not file.is_file():
                return self.send_error(404)
            data = file.read_bytes()
            if name == "index.html":
                data = data.replace(b"</head>", b'<script src="fixture.js"></script>'
                                    b'<link id="concept" rel="stylesheet" href="concept.css"></head>')
        self.send_response(200)
        self.send_header("Content-Type", mimetypes.guess_type(name)[0] or "application/octet-stream")
        self.send_header("Content-Security-Policy", "default-src 'self'; script-src 'self' 'unsafe-inline'; "
                         "style-src 'self' 'unsafe-inline'; frame-ancestors 'self'; form-action 'none'")
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        self.wfile.write(data)


if __name__ == "__main__":
    ThreadingHTTPServer(("127.0.0.1", 47632), Preview).serve_forever()
