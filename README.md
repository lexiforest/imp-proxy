# imp-tcp and imp-proxy

`imp-tcp` is a Linux userspace TCP client library built on smoltcp 0.14.0.
It creates outbound IPv4 connections over a layer-3 TUN interface. Rust
applications import `imptcp`. C applications link `libimptcp` directly.

`imp-proxy` uses Linux TCP for the listener, fast-socks5 for negotiation
and authentication, and imp-tcp for every outbound connection. It supports
SOCKS5 CONNECT to IPv4 addresses and hostnames. DNS uses the host resolver.
BIND, UDP ASSOCIATE, HTTP/3 and IPv6 destinations are outside this TCP path.

## Workspace

The root Cargo.toml defines two members. [src/imp-tcp](src/imp-tcp) contains
the library, C header and CMake build. [src/imp-proxy](src/imp-proxy)
contains the SOCKS5 binary. Both share Cargo.lock and the target directory.
The library uses a [vendored copy of smoltcp](vendor/README.md). Its
upstream tests run separately from the two workspace members.

## Build

Use Rust 1.94 or newer on Linux. From the workspace root:

```sh
cargo build --release --locked -p imp-tcp --no-default-features
cargo build --release --locked -p imp-proxy
```

Tokio is enabled by default in `imp-tcp`. The first command opts out for
the standalone C libraries in `target/release/libimptcp.{a,so}`. The proxy
uses the default Tokio adapter and adds JSON profile support.

## Run a local test

The Docker test runs entirely in a new network namespace with no external
network. It creates its own TUN, configures a Linux echo server, builds both
C clients, and exercises the proxy with simultaneous users.

```sh
docker build -f tests/Dockerfile -t imp-tcp-test .
docker run --rm --network none --cap-add NET_ADMIN --device /dev/net/tun imp-tcp-test
```

For a longer local run, add `-e IMP_SESSIONS=256 -e IMP_WORKERS=32` before
the image name. The test reports aggregate application bytes across both
directions, SOCKS CONNECT latency after authentication, and peak resident
memory. It includes the client and echo server in the elapsed time. It does
not measure internet throughput. Run `tests/linux.sh` only in the disposable
container as it assumes ownership of the test interface and appends a local
fixture to /etc/hosts.

## Provision a server

The administrator owns routing and firewall decisions. Give each stack a
dedicated persistent TUN and an unused source address. For a local test on
an unused 192.0.2.0/30 subnet, run the following as the service user with
sudo access:

```sh
sudo ip tuntap add dev imp0 mode tun user "$(id -un)"
sudo ip addr add 192.0.2.1/30 dev imp0
sudo ip link set imp0 mtu 1500 up
```

Linux owns 192.0.2.1. The library owns 192.0.2.2. Leave the latter off
Linux interfaces so replies are routed into imp0. These are documentation
addresses. For external destinations use an allocated subnet, enable
forwarding in the service namespace and provide a return route or an
approved source NAT policy. Restrict forwarding to the intended source,
destinations and established replies. The application never changes
forwarding, routes or firewall rules. The TUN MTU must match the configured
MTU and fit the outbound path.

Copy [proxy.example.json](proxy.example.json) to `proxy.local.json`. Provide
the example user's password through the service environment as `IMP_PASSWORD`.
Then validate and start the service without root:

```sh
target/release/imp-proxy --config proxy.local.json --check
target/release/imp-proxy --config proxy.local.json
```

The check validates configuration and credential variables without opening
the device. Each user selects one named profile. An empty users map allows
anonymous clients only on loopback, using the profile named `default` or
built-in defaults. An authenticated listener requires username/password
and never falls back to anonymous access. SOCKS5 credentials are sent in
cleartext. Use a protected network for the client connection.

Hostnames use the first IPv4 result. The proxy checks that exact address
before connecting. Private, loopback, link-local, shared carrier and
benchmark ranges are denied by default. `allow_internal` is an optional
array of individual IPv4 exceptions. Port zero, 0/8, multicast and
reserved high addresses are always rejected. Enforce site-specific network
boundaries at the firewall too.

## TCP policies

Each SOCKS5 CONNECT opens a new TCP connection with its own profile.
Concurrent profiles share the TUN. [CONFIG.md](CONFIG.md) lists the IPv4,
handshake and runtime settings, their defaults, allowed combinations and
implementation status.

Both caps are optional. With an IPv4 MTU of 1500, a cap of 1200 lowers
the advertised MSS from 1460 to 1200. A cap of 2000 leaves it at 1460.
The peer's MSS and the local MTU constrain outbound data segments.
The initial window cannot exceed the receive buffer. After the handshake,
available buffer space and negotiated scaling determine the window.
Disabling scaling limits the advertised window to 65535 bytes.

There is one worker per stack. It blocks in poll between packet arrivals,
application notifications and TCP deadlines. Each stream allocates both
buffers up front. The `max_connections` limit (1–32768) counts sockets still
closing, including TIME_WAIT. Allow headroom for churn. Each live socket
has a unique local port. smoltcp looks up packets by scanning its socket
set, so test the expected concurrency before deployment.

## Embed the library

Rust callers create a `Stack` once and await `stack.connect(destination,
options)`. By default a stream implements Tokio's `AsyncRead` and
`AsyncWrite`. The core also exposes nonblocking `start_connect`,
`poll_connected`, `poll_send`, `poll_recv` and `shutdown_write`.

C applications can build with CMake or link the Cargo artifacts above.

```sh
cmake -S src/imp-tcp -B target/imp-tcp-cmake
cmake --build target/imp-tcp-cmake
cmake --install target/imp-tcp-cmake --prefix "$PWD/target/install"
```

For a source build use `add_subdirectory(path/to/src/imp-tcp imp-tcp-build)`
and link `ImpTcp::static` or `ImpTcp::shared`. See the
[header](src/imp-tcp/include/imp_tcp.h) and [C example](tests/client.c).
Use `imp_default_profile()` and `imp_connect_profile` to access the
[full profile](CONFIG.md#interfaces-and-infrastructure).
The original `imp_connect` uses the default handshake. To customize it,
initialize `ImpHandshakeOptions` with `imp_default_handshake_options()`,
set the desired fields and call `imp_connect_with_handshake`. C uses zero
for automatic caps. Rust uses `None` and JSON uses `null` or omitted fields.

Each stream has a borrowed descriptor for wakeups. After an operation
returns `-EAGAIN`, poll this descriptor for **POLLIN**, call `imp_drain`,
and retry every pending operation. The descriptor never carries application
data. Use `imp_send` and `imp_recv` for bytes. Serialize calls per stream.
Keep the stack alive while draining pending sends. For a graceful close,
half-close the write side and read the peer's remaining data until EOF.

A future libcurl connection filter must translate send and receive interest
to this readable notification, preserve connection policy in its pool key,
and leave QUIC on its separate UDP path. The sibling curl checkout is
unchanged.

## Development checks

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo test -p imp-tcp --locked --no-default-features
cargo test --manifest-path vendor/smoltcp/Cargo.toml --locked --lib --features socket-tcp-cubic,socket-tcp-reno --target-dir target/smoltcp-tests
cargo install cbindgen --version 0.29.4 --locked --root target/tools
target/tools/bin/cbindgen --config src/imp-tcp/cbindgen.toml --crate imp-tcp --output src/imp-tcp/include/imp_tcp.h --verify
```

Remove `--verify` to regenerate the header after intentional ABI changes.
The unit tests use local datagram pairs for packet inspection and require
no privileged network configuration.
