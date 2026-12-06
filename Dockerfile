# syntax=docker/dockerfile:1
FROM rust:1-bookworm AS builder

WORKDIR /build
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN cargo build --release --locked

FROM debian:bookworm-slim AS runtime

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl tzdata \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd --gid 10001 cft \
    && useradd --uid 10001 --gid cft --home-dir /app --no-create-home --shell /usr/sbin/nologin cft

WORKDIR /app
COPY --from=builder /build/target/release/cf-tunnel-optimizer /app/cf-tunnel-optimizer
COPY static /app/static
COPY config /app/config
COPY LICENSE /app/LICENSE

RUN mkdir -p /app/data \
    && chown -R cft:cft /app

ENV CFT_DATA_DIR=/app/data \
    CFT_STATIC_DIR=/app/static \
    CFT_LISTEN=0.0.0.0 \
    CFT_PORT=8710 \
    TZ=Asia/Shanghai

USER cft
EXPOSE 8710
VOLUME ["/app/data"]

HEALTHCHECK --interval=30s --timeout=5s --start-period=15s --retries=3 \
    CMD curl -fsS http://127.0.0.1:8710/api/health >/dev/null || exit 1

ENTRYPOINT ["/app/cf-tunnel-optimizer"]
