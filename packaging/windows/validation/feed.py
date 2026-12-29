"""Serve a disposable HTTPS update feed for the Windows installer drill."""

import argparse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import shutil
import ssl


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("fixtures", type=Path)
    parser.add_argument("state", type=Path)
    parser.add_argument("certificate", type=Path)
    parser.add_argument("key", type=Path)
    parser.add_argument("port", type=int)
    args = parser.parse_args()

    class Feed(BaseHTTPRequestHandler):
        def do_GET(self):
            mode = args.state.read_text(encoding="ascii").strip()
            name = {"/manifest.json": "manifest.json", "/relay-desktop.exe": "next.exe"}.get(
                self.path
            )
            if mode == "offline" or not name:
                self.send_error(503 if name else 404)
                return

            file = args.fixtures / name
            with file.open("rb") as body:
                self.send_response(200)
                self.send_header("Content-Length", str(file.stat().st_size))
                self.end_headers()
                if mode == "truncated" and name == "next.exe":
                    self.wfile.write(body.read(512 * 1024))
                    self.wfile.flush()
                else:
                    shutil.copyfileobj(body, self.wfile)

    with ThreadingHTTPServer(("127.0.0.1", args.port), Feed) as server:
        tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        tls.load_cert_chain(args.certificate, args.key)
        server.socket = tls.wrap_socket(server.socket, server_side=True)
        server.serve_forever()


if __name__ == "__main__":
    main()
