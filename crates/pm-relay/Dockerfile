# Polymind relay image. Build from the repository root (the crate lives in a Cargo workspace):
#
#   docker build -f crates/pm-relay/Dockerfile --build-arg GIT_SHA=$(git rev-parse --short HEAD) \
#     -t polymind-relay:$(git rev-parse --short HEAD) .
#
# Multi-stage: a Rust builder, then a distroless runtime (glibc + CA certificates, no shell, no
# package manager) running as the non-root uid 10001. One binary, `relay`, three subcommands:
# `serve` (default), `healthcheck`, `send-test-mail <address>`.

FROM rust:1-bookworm AS builder
# The commit the image is built from; `/healthz` reports it as `build` so a stale deployment shows.
#   docker build --build-arg GIT_SHA=$(git rev-parse --short HEAD) ...
ARG GIT_SHA=unknown
ENV PM_RELAY_BUILD=$GIT_SHA
RUN apt-get update && apt-get install -y --no-install-recommends cmake clang && rm -rf /var/lib/apt/lists/*
WORKDIR /src
COPY . .
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked -p pm-relay --bin relay \
    && install -D target/release/relay /out/relay \
    && mkdir -p /out/data

FROM gcr.io/distroless/cc-debian12:latest
COPY --from=builder /out/relay /relay
# Empty data directory owned by the runtime user: a named volume mounted here inherits the owner.
COPY --from=builder --chown=10001:10001 /out/data /data
USER 10001:10001
ENV PM_RELAY_LISTEN=0.0.0.0:8080 \
    PM_RELAY_DB_PATH=/data/relay.db
EXPOSE 8080
VOLUME ["/data"]
HEALTHCHECK --interval=30s --timeout=5s --start-period=10s CMD ["/relay", "healthcheck"]
ENTRYPOINT ["/relay"]
CMD ["serve"]
