"""Local macOS smoke test. Build the release HTTP client and run as a normal user."""
import os
import socket
import subprocess
import sys
import time

HOST = "192.0.2.1"
SOURCE = "192.0.2.2"


def http_client():
    # The host endpoint appears only after the client creates its utun.
    # Bind an ephemeral port and serve a fixed response only to the test stack.
    with socket.socket() as server:
        server.bind(("", 0))
        port = server.getsockname()[1]
        server.listen(1)
        server.settimeout(0.25)
        url = f"http://{HOST}:{port}/local?q=1"
        with subprocess.Popen(["sudo", "-n", "target/release/examples/http_client", url],
                              stdout=subprocess.PIPE, stderr=subprocess.PIPE) as client:
            deadline = time.monotonic() + 12
            while client.poll() is None and time.monotonic() < deadline:
                try:
                    conn, peer = server.accept()
                except TimeoutError:
                    continue
                with conn:
                    if peer[0] != SOURCE or conn.getsockname()[0] != HOST:
                        continue
                    conn.settimeout(3)
                    req = conn.makefile("rb")
                    with req:
                        assert req.readline() == b"GET /local?q=1 HTTP/1.1\r\n"
                        assert req.readline() == f"Host: {HOST}:{port}\r\n".encode()
                        agent = req.readline()
                        assert agent.startswith(b"User-Agent: imp-tcp/") and agent.endswith(b" (Macintosh; Mac OS X)\r\n")
                        assert req.readline() == b"Connection: close\r\n"
                        assert req.readline() == b"\r\n"
                    conn.sendall(b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: 2\r\n\r\nok")
                break
            output, log = client.communicate(timeout=5)
            print(log.decode(), end="")
            assert client.returncode == 0 and output == b"ok", output
            assert b"HTTP/1.1 200 OK" in log and b"content-length: 2" in log.lower(), log
            name = log.decode().split("Using ")[1].split()[0]
            assert name.startswith("utun")
    for _ in range(50):
        if name not in dict(socket.if_nameindex()).values():
            print("macOS utun HTTP round trip and interface cleanup passed")
            return
        time.sleep(0.1)
    raise AssertionError(f"{name} still exists")


if __name__ == "__main__":
    if sys.platform != "darwin" or os.geteuid() == 0:
        sys.exit("Run as a normal macOS user after sudo -v")
    http_client()
