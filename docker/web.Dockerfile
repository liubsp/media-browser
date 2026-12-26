# syntax=docker/dockerfile:1
# Built from the top of the repository: docker build -f docker/web.Dockerfile -t media-browser-web .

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
    && cargo build --release --locked -p media-browser-web \
    && cp "$CARGO_TARGET_DIR/release/media-browser-web" /usr/local/bin/

# The same text for every architecture, so it is written on the builder's own.
FROM --platform=$BUILDPLATFORM rust:1.100.1-slim-trixie AS notices
RUN cargo install --locked --features cli cargo-about@0.9.3
WORKDIR /src
COPY . .
RUN scripts/notices.sh /notices.txt media-browser-web

FROM debian:trixie-slim AS runtime
# curl asks for the health.
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/*
COPY --from=build /usr/local/bin/media-browser-web /usr/local/bin/
ENV MEDIA_BROWSER_SETTINGS=/config/web.ron
USER 1000:1000
EXPOSE 8080
# The icon comes from the program itself, so this holds while the server is away. HTTPS where the settings have `tls`.
HEALTHCHECK --interval=30s --timeout=5s --start-period=60s --start-interval=1s \
    CMD curl -fsS -o /dev/null http://127.0.0.1:8080/icon.svg || curl -fsSk -o /dev/null https://127.0.0.1:8080/icon.svg
ENTRYPOINT ["media-browser-web"]

# What is published.
FROM runtime AS release
COPY LICENSE /usr/share/doc/media-browser/
COPY --from=notices /notices.txt /usr/share/doc/media-browser/

FROM runtime
