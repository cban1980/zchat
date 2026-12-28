"""A stand-in web for the link preview scenarios.

A SOCKS5 proxy on 127.0.0.1 that answers for a few made-up and real host
names itself, with certificates from a throwaway CA, so nothing leaves this
machine. Connections to 127.0.0.1 (the fake IRC server) are passed on; every
other destination is refused. Requests are recorded as "host /path".
"""

from __future__ import annotations

import json
import re
import socket
import ssl
import struct
import subprocess
import threading
import time
import zlib
from pathlib import Path


def png(w: int, h: int, rgb: tuple) -> bytes:
    def chunk(kind: bytes, data: bytes) -> bytes:
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    rows = b"".join(b"\0" + bytes(c * (x * 2 // w + 1) // 2 for x in range(w) for c in rgb) for _ in range(h))
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b""))


def js(**v) -> tuple:
    return "application/json", json.dumps(v).encode()


# (host, port) -> {path prefix: (content type, body)}
SITES = {
    ("images.example", 443): {
        "/wide.png": ("image/png", png(800, 400, (60, 160, 220))),
        "/tall.png": ("image/png", png(300, 900, (220, 120, 60))),
        "/page.png": ("text/html", b"<html>not an image</html>")},
    ("i.ytimg.com", 443): {"/vi/dQw4w9WgXcQ/mqdefault.jpg": ("image/png", png(320, 180, (200, 60, 60)))},
    ("www.youtube.com", 443): {"/oembed?": js(title="A stand-in video <b>&amp;", author_name="Some Channel")},
    ("open.spotify.com", 443): {"/oembed?": js(
        title="A stand-in song", thumbnail_url="https://image-cdn-fa.spotifycdn.com/image/cover")},
    # For sites that a script describes.
    ("photos.example", 443): {
        "/ask?u=https%3A%2F%2Fphotos.example%2Fp%2F12": js(
            title="A stand-in post", author_name="Someone", thumbnail_url="https://cdn.photos-cdn.example/12.png"),
        "/ask?u=https%3A%2F%2Fphotos.example%2Fp%2F13": js(
            title="Its picture is elsewhere", thumbnail_url="https://images.example/wide.png"),
        "/page/14": ("text/html", b'<meta property="og:title" content="Only &quot;words&quot;">')},
    ("cdn.photos-cdn.example", 443): {"/12.png": ("image/png", png(400, 300, (150, 90, 210)))},
    ("image-cdn-fa.spotifycdn.com", 443): {"/image/cover": ("image/png", png(300, 300, (60, 200, 100)))},
}


class WebProxy:
    def __init__(self, sb: Path):
        d = sb / "web"
        d.mkdir()
        self.ca = d / "ca.pem"
        names = ",".join(f"DNS:{h}" for h, p in SITES if p == 443)
        (d / "ext").write_text(f"subjectAltName={names}\n")

        def openssl(*a):
            subprocess.run(["openssl", *a], cwd=d, check=True, capture_output=True)

        ec = ["-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256", "-nodes"]
        openssl("req", "-x509", *ec, "-keyout", "ca.key", "-out", "ca.pem", "-subj", "/CN=zchat smoke CA",
                "-days", "2")
        openssl("req", *ec, "-keyout", "key.pem", "-out", "csr.pem", "-subj", "/CN=smoke")
        openssl("x509", "-req", "-in", "csr.pem", "-CA", "ca.pem", "-CAkey", "ca.key", "-out", "cert.pem",
                "-days", "2", "-extfile", "ext")
        self.tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        self.tls.load_cert_chain(d / "cert.pem", d / "key.pem")
        self.requests = []
        self.seen = 0
        self.sock = socket.create_server(("127.0.0.1", 0))
        self.port = self.sock.getsockname()[1]
        threading.Thread(target=self._accept, daemon=True).start()

    def close(self):
        self.sock.close()

    def wait(self, pattern: str, secs: float):
        """The first new request matching `pattern`, waiting up to `secs` for it."""
        end = time.time() + secs
        while True:
            new = self.requests[self.seen:]
            for i, r in enumerate(new):
                if re.search(pattern, r):
                    self.seen += i + 1
                    return r
            if time.time() > end:
                return None
            time.sleep(0.05)

    def _accept(self):
        while True:
            try:
                c, _ = self.sock.accept()
            except OSError:
                return
            threading.Thread(target=self._serve, args=(c,), daemon=True).start()

    def _serve(self, c: socket.socket):
        try:
            f = c.makefile("rb", buffering=0)

            def read(n: int) -> bytes:
                b = b""
                while len(b) < n:
                    got = f.read(n - len(b))
                    if not got:
                        raise OSError("closed")
                    b += got
                return b

            read(read(2)[1])  # greeting
            c.sendall(b"\x05\x00")
            kind = read(4)[3]
            if kind == 1:
                host = socket.inet_ntoa(read(4))
            elif kind == 4:
                host = socket.inet_ntop(socket.AF_INET6, read(16))
            else:
                host = read(read(1)[0]).decode()
            port = struct.unpack(">H", read(2))[0]
            site = SITES.get((host, port))
            if site is None and (host != "127.0.0.1" or port < 1024):
                self.requests.append(f"{host} refused:{port}")
                c.sendall(b"\x05\x02\x00\x01" + bytes(6))
                return
            up = None if site is not None else socket.create_connection((host, port))
            c.sendall(b"\x05\x00\x00\x01" + bytes(6))
            if up:
                threading.Thread(target=self._pump, args=(up, c), daemon=True).start()
                self._pump(c, up)
                return
            if port == 443:
                c = self.tls.wrap_socket(c, server_side=True)
            head = b""
            while b"\r\n\r\n" not in head:
                got = c.recv(4096)
                if not got:
                    return
                head += got
            path = head.split(b" ", 2)[1].decode()
            self.requests.append(f"{host} {path}")
            hit = next((v for k, v in site.items() if path.startswith(k)), None)
            if hit:
                c.sendall(f"HTTP/1.1 200 OK\r\nContent-Type: {hit[0]}\r\nContent-Length: {len(hit[1])}\r\n"
                          "Connection: close\r\n\r\n".encode() + hit[1])
            else:
                c.sendall(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
        except OSError:
            pass
        finally:
            c.close()

    @staticmethod
    def _pump(a: socket.socket, b: socket.socket):
        try:
            while data := a.recv(65536):
                b.sendall(data)
        except OSError:
            pass
        for s in (a, b):
            try:
                s.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass
