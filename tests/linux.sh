#!/bin/sh
# Run only inside a disposable, network-isolated Linux container.
set -eu
ip tuntap add dev imp0 mode tun
ip addr add 192.0.2.1/30 dev imp0
ip link set imp0 up mtu 1500
cc -std=c11 -Wall -Wextra -Werror -Isrc/imp-tcp/include tests/client.c -Ltarget/release -limptcp -o /tmp/imp-client
cc -std=c11 -Wall -Wextra -Werror -Isrc/imp-tcp/include tests/client.c target/release/libimptcp.a -ldl -lpthread -lm -o /tmp/imp-static
export LD_LIBRARY_PATH="$PWD/target/release"
python3 tests/linux.py
