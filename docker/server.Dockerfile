# syntax=docker/dockerfile:1
# Built from the top of the repository: docker build -f docker/server.Dockerfile -t media-browser-server .

FROM rust:1.100.1-slim-trixie AS build
WORKDIR /src
COPY . .
# The caches keep the dependencies between builds. Compose builds both programs at once, and cargo's lock lies outside
# the first, so one waits for the other. Each architecture has a folder of its own in the second.
RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,target=/target \
    export CARGO_TARGET_DIR="/target/$(uname -m)" \
    # Cargo goes by the files' times, and would keep what an earlier build made of a file that changed meanwhile.
    && find crates -type f -exec touch {} + \
    && cargo build --release --locked -p media-browser-server \
    && cp "$CARGO_TARGET_DIR/release/media-browser-server" /usr/local/bin/

# The same text for every architecture, so it is written on the builder's own.
FROM --platform=$BUILDPLATFORM rust:1.100.1-slim-trixie AS notices
RUN cargo install --locked --features cli cargo-about@0.9.3
WORKDIR /src
COPY . .
RUN scripts/notices.sh /notices.txt media-browser-server

FROM debian:trixie-slim AS runtime
# curl asks for the health. Frames of HDR videos need zscale and tonemap.
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl ffmpeg \
    && rm -rf /var/lib/apt/lists/* \
    && ffmpeg -hide_banner -filters | grep -qw zscale \
    && ffmpeg -hide_banner -filters | grep -qw tonemap \
    # A new volume takes over the rights of this folder, so any user may write to it.
    && mkdir -m 0777 /data
COPY --from=build /usr/local/bin/media-browser-server /usr/local/bin/
ENV MEDIA_BROWSER_SETTINGS=/config/server.ron
USER 1000:1000
EXPOSE 8090
# HTTPS where the settings have `tls`.
HEALTHCHECK --interval=30s --timeout=5s --start-period=60s --start-interval=1s \
    CMD curl -fsS http://127.0.0.1:8090/health || curl -fsSk https://127.0.0.1:8090/health
ENTRYPOINT ["media-browser-server"]

# What is published.
FROM runtime AS release
COPY LICENSE /usr/share/doc/media-browser/
COPY --from=notices /notices.txt /usr/share/doc/media-browser/

FROM runtime
