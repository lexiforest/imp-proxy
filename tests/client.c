#include "imp_tcp.h"
#include <assert.h>
#include <errno.h>
#include <poll.h>
#include <stdio.h>
#include <string.h>

static void wait_for_io(ImpStream *stream) {
    struct pollfd p = { imp_notify_fd(stream), POLLIN, 0 };
    assert(p.fd >= 0 && poll(&p, 1, 3000) == 1);
    assert(p.revents & POLLIN);
    assert(imp_drain(stream) == 0);
}

static void http_keep_alive(ImpStack *stack, int profile) {
    ImpStream *s = NULL;
    ImpHandshakeOptions h = imp_default_handshake_options();
    assert(!h.mss_cap && !h.initial_window_cap && h.sack && h.window_scaling);
    h.mss_cap = 1200;
    h.initial_window_cap = 8192;
    h.sack = 2;
    assert(imp_connect_with_handshake(stack, 0xc0000201, 8022, imp_default_options(), h, &s) == -EINVAL);
    assert(s == NULL);
    h.sack = 0;
    h.window_scaling = 0;
    int rc;
    if (profile == 2) {
        rc = imp_connect_macos(stack, 0xc0000201, 8022, &s);
    } else if (profile) {
        ImpProfile p = imp_default_profile();
        assert(p.window_scale == UINT8_MAX && p.max_retransmissions == UINT16_MAX);
        assert(p.dont_fragment && !p.ip_id && p.initial_rto_ms == 1000);
        p.handshake = h;
        p.handshake.window_scaling = 1;
        p.window_scale = 3;
        p.dscp = 8;
        p.dont_fragment = 0;
        assert(imp_connect_profile(stack, 0xc0000201, 8022, p, &s) == -EINVAL);
        p.ip_id = 1;
        p.timestamp_tick_ms = 4;
        p.initial_cwnd_segments = 2;
        p.initial_rto_ms = 1200;
        p.max_retransmissions = 256;
        assert(imp_connect_profile(stack, 0xc0000201, 8022, p, &s) == -EINVAL);
        p.max_retransmissions = 3;
        p.option_padding = 1;
        p.option_order[0] = 8;
        assert(imp_connect_profile(stack, 0xc0000201, 8022, p, &s) == -EINVAL);
        p.option_order[3] = 2;
        rc = imp_connect_profile(stack, 0xc0000201, 8022, p, &s);
    } else {
        rc = imp_connect_with_handshake(stack, 0xc0000201, 8022, imp_default_options(), h, &s);
    }
    assert(rc == 0);
    while ((rc = imp_connected(s)) == -EAGAIN) wait_for_io(s);
    assert(rc == 0);
    uint8_t req[] = "GET /0 HTTP/1.1\r\nHost: imp.test\r\n\r\n";
    req[5] = '0' + profile;
    const uint8_t rsp[] = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok";
    for (int i = 0; i < 2; ++i) {
        assert(imp_send(s, req, sizeof(req) - 1) == sizeof(req) - 1);
        uint8_t buf[sizeof(rsp) - 1];
        size_t n = 0;
        while (n < sizeof(buf)) {
            ptrdiff_t got = imp_recv(s, buf + n, sizeof(buf) - n);
            if (got == -EAGAIN) { wait_for_io(s); continue; }
            assert(got > 0);
            n += got;
        }
        assert(memcmp(buf, rsp, n) == 0);
    }
    imp_close(s);
    puts("C ABI HTTP/1.1 keep-alive passed");
}

int main(void) {
    ImpStack *stack = NULL;
    ImpStream *s = NULL;
    ImpOptions opts = imp_default_options();
    assert(imp_stack_open("imp0", 0xc0000202, 1500, 8, &stack) == 0);
    http_keep_alive(stack, 0);
    http_keep_alive(stack, 1);
    http_keep_alive(stack, 2);
    assert(imp_connect(stack, 0xc0000201, 0, opts, &s) == -EINVAL);
    opts.hop_limit = 0;
    assert(imp_connect(stack, 0xc0000201, 8020, opts, &s) == -EINVAL);
    opts = imp_default_options();
    assert(imp_connect(stack, 0xc0000201, 8020, opts, &s) == 0);
    int rc;
    while ((rc = imp_connected(s)) == -EAGAIN) wait_for_io(s);
    if (rc != 0) fprintf(stderr, "connect error %d\n", rc);
    assert(rc == 0);
    assert(imp_local_port(s) > 0);
    imp_stack_close(stack); /* active stream retains the stack */
    const uint8_t text[] = "from C";
    assert(imp_send(s, text, sizeof text) == sizeof text);
    assert(imp_shutdown_write(s) == 0);
    uint8_t data[32];
    size_t n = 0;
    for (;;) {
        ptrdiff_t got = imp_recv(s, data + n, sizeof(data) - n);
        if (got == -EAGAIN) { wait_for_io(s); continue; }
        if (got == 0) break;
        assert(got > 0);
        n += got;
    }
    assert(n == sizeof text && memcmp(text, data, n) == 0);
    imp_close(s);
    puts("C ABI connect, poll, half-close and echo passed");
}
