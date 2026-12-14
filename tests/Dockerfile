FROM rust:1.94-bookworm AS deps
RUN sed -i "s|http://deb.debian.org|https://deb.debian.org|g" /etc/apt/sources.list.d/debian.sources && apt-get update && apt-get install -y --no-install-recommends iproute2 python3 && rm -rf /var/lib/apt/lists/*
WORKDIR /work
COPY Cargo.toml Cargo.lock ./
COPY vendor/smoltcp vendor/smoltcp
COPY src/imp-tcp/Cargo.toml src/imp-tcp/
COPY src/imp-proxy/Cargo.toml src/imp-proxy/
RUN mkdir -p src/imp-tcp/src src/imp-proxy/src && \
    touch src/imp-tcp/src/lib.rs src/imp-proxy/src/main.rs && \
    cargo fetch --locked
FROM deps
COPY src src
COPY tests tests
RUN cargo test --locked --workspace && \
    cargo build --locked --release -p imp-tcp --no-default-features && \
    cargo build --locked --release -p imp-proxy
CMD ["sh", "tests/linux.sh"]
