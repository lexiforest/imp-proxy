"""Exercise real Linux TCP against smoltcp in one isolated network namespace."""
import concurrent.futures
import json
import os
import signal
import socket
import socketserver
import struct
import subprocess
import sys
import threading
import time


class Http(socketserver.BaseRequestHandler):
    def handle(self):
        assert self.client_address[0] == "192.0.2.2"
        # Both C handshakes cap MSS and decline SACK. Only the full profile offers scaling.
        assert 0 < self.request.getsockopt(socket.IPPROTO_TCP, socket.TCP_MAXSEG) <= 1200
        info = self.request.getsockopt(socket.IPPROTO_TCP, socket.TCP_INFO, 8)
        assert info[5] & 1 and not info[5] & 2
        scaled = bool(info[5] & 4)
        if scaled:
            peer_scale = info[6] & 15 if sys.byteorder == "little" else info[6] >> 4
            assert peer_scale == 3
        self.request.settimeout(5)
        req = b"GET /" + (b"1" if scaled else b"0") + b" HTTP/1.1\r\nHost: imp.test\r\n\r\n"
        for _ in range(2):
            assert exact(self.request, len(req)) == req
            self.request.sendall(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")


class Echo(socketserver.BaseRequestHandler):
    def handle(self):
        assert self.client_address[0] == "192.0.2.2"
        self.request.settimeout(5)
        try:
            data = self.request.makefile("rb").read()
        except ConnectionResetError:
            return  # idle-timeout test
        self.request.sendall(data)


def exact(s, n):
    result = bytearray()
    while len(result) < n:
        chunk = s.recv(n - len(result))
        assert chunk, "unexpected EOF"
        result.extend(chunk)
    return bytes(result)


def login(name=b"first", password=b"temporary", ok=True):
    s = socket.create_connection(("127.0.0.1", 1080), timeout=6)
    s.sendall(b"\x05\x02\x00\x02")
    assert exact(s, 2) == b"\x05\x02"
    s.sendall(bytes([1, len(name)]) + name + bytes([len(password)]) + password)
    response = exact(s, 2)
    assert response[0] == 1 and (response[1] == 0) == ok
    return s


def request(s, cmd=1, port=8020, host="192.0.2.1", expected=0):
    try:
        addr = b"\x01" + socket.inet_aton(host)
    except OSError:
        addr = bytes([3, len(host)]) + host.encode()
    s.sendall(bytes([5, cmd, 0]) + addr + struct.pack("!H", port))
    response = exact(s, 10)
    assert response[:4] == bytes([5, expected, 0, 1]), response
    if not expected:
        assert socket.inet_ntoa(response[4:8]) == "192.0.2.2"
        assert struct.unpack("!H", response[8:])[0] > 0


def session(i):
    with login((b"first", b"second", b"third")[i % 3]) as s:
        start = time.monotonic()
        request(s, host="imp.test" if i % 2 else "192.0.2.1")
        elapsed = time.monotonic() - start
        payload = bytes([i % 256]) * (256 * 1024 + 33)
        s.sendall(payload)
        s.shutdown(socket.SHUT_WR)
        assert exact(s, len(payload)) == payload
        assert not s.recv(1)
        return elapsed


class Server(socketserver.ThreadingTCPServer):
    request_queue_size = 64


with Server(("192.0.2.1", 8020), Echo) as server, Server(("192.0.2.1", 8022), Http) as http:
    threading.Thread(target=http.serve_forever, daemon=True).start()
    threading.Thread(target=server.serve_forever, daemon=True).start()
    for binary in ["/tmp/imp-client", "/tmp/imp-static"]:
        subprocess.run([binary], check=True, timeout=10)
    with open("/etc/hosts", "a") as hosts:
        hosts.write("\n192.0.2.1 imp.test\n")
    cfg = dict(tun="imp0", source="192.0.2.2", mtu=1500, listen="127.0.0.1:1080",
               max_connections=max(128, int(os.getenv("IMP_SESSIONS", "24")) + 8),
               profiles={"first": {}, "second": {"timestamps": False, "congestion": "reno",
                                                 "sack": False, "window_scaling": False,
                                                 "mss_cap": 1200, "initial_window_cap": 8192},
                         "third": {"send_buffer": 4096, "recv_buffer": 8192,
                                   "dscp": 8, "dont_fragment": False, "ip_id": "sequential",
                                   "window_scale": 2, "timestamp_tick_ms": 4,
                                   "option_order": [3, 2, 4, 8], "option_padding": "nop",
                                   "initial_cwnd_segments": 3, "initial_rto_ms": 1200,
                                   "max_retransmissions": 4}},
               users={name: dict(profile=name, password_env="IMP_PASSWORD")
                      for name in ["first", "second", "third"]})
    cfg["profiles"]["idle"] = {"idle_timeout_ms": 150}
    cfg["users"]["idle"] = dict(profile="idle", password_env="IMP_PASSWORD")
    with open("/tmp/proxy.json", "w") as f:
        json.dump(cfg, f)
    proxy = subprocess.Popen(["target/release/imp-proxy", "-c", "/tmp/proxy.json"],
                             env=dict(os.environ, IMP_PASSWORD="temporary"))
    try:
        for _ in range(100):
            assert proxy.poll() is None
            try:
                login(password=b"wrong", ok=False).close()
                break
            except ConnectionRefusedError:
                time.sleep(0.02)
        else:
            raise TimeoutError("proxy startup")
        for cmd in (2, 3):
            with login() as s:
                request(s, cmd=cmd, expected=7)
        with login() as s:
            request(s, host="127.0.0.1", expected=2)
        with login() as s:
            request(s, port=8021, expected=5)
        print("auth, BIND/UDP rejection, ACL and connection refusal passed", flush=True)
        with login(b"idle") as s:
            request(s)
            start = time.monotonic()
            assert s.recv(1) == b""
            assert 0.1 <= time.monotonic() - start < 3
        print("Idle timeout closed the stalled session", flush=True)
        count = int(os.getenv("IMP_SESSIONS", "24"))
        workers = int(os.getenv("IMP_WORKERS", "8"))
        start = time.monotonic()
        with concurrent.futures.ThreadPoolExecutor(max_workers=workers) as pool:
            latencies = sorted(pool.map(session, range(count)))
        elapsed = time.monotonic() - start
        with open(f"/proc/{proxy.pid}/status") as f:
            peak = next(line.strip() for line in f if line.startswith("VmHWM:"))
        print(f"{count} SOCKS5 relays, {workers} concurrent clients, IPv4 + DNS, "
              f"{count * (256 * 1024 + 33) * 2 / (1024 * 1024 * elapsed):.1f} MiB/s aggregate, "
              f"CONNECT p50 {latencies[count // 2]*1000:.2f} ms, "
              f"p99 {latencies[int(count * 0.99)]*1000:.2f} ms, {peak}")
    finally:
        proxy.send_signal(signal.SIGINT)
        proxy.wait(5)
    assert proxy.returncode == 0
    server.shutdown()
    http.shutdown()
