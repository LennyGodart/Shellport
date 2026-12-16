# Shellport sync server image.
# Build context is the app/ folder (the whole Rust workspace), e.g.
#   docker compose -f server/docker-compose.yml build

FROM rust:1-bookworm AS build
WORKDIR /src
COPY . .
# the lock file pins the versions; it may list client crates too (when the
# whole workspace is sent), so it is not required to match exactly
RUN cargo build --release -p shellport-server \
 && cp target/release/shellport-server /shellport-server

FROM debian:bookworm-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates \
 && rm -rf /var/lib/apt/lists/* \
 && useradd --system --uid 10001 --home-dir /data --shell /usr/sbin/nologin shellport \
 && mkdir -p /data /releases/windows-x86_64 \
 && chown -R shellport:shellport /data
COPY --from=build /shellport-server /usr/local/bin/shellport-server
ENV SHELLPORT_BIND=0.0.0.0:8080 \
    SHELLPORT_DATA_DIR=/data \
    SHELLPORT_RELEASES_DIR=/releases \
    RUST_LOG=info
USER shellport
EXPOSE 8080
VOLUME ["/data"]
HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 \
  CMD ["shellport-server", "healthcheck"]
ENTRYPOINT ["shellport-server"]
