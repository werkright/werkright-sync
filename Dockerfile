FROM rust:1-bookworm AS build
WORKDIR /src
COPY . .
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --release -p werkright-sync && cp target/release/werkright-sync /werkright-sync

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && rm -rf /var/lib/apt/lists/*
WORKDIR /app
COPY --from=build /werkright-sync /usr/local/bin/werkright-sync
COPY config ./config
# Profiles for boards that ban crawling are mounted at /app/config/private, they are never in the image.
CMD ["werkright-sync", "--config", "/app/config", "daemon"]
