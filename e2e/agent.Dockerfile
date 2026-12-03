# syntax=docker/dockerfile:1
# The real agent core built for Linux with the `sim` platform, for e2e tests.
FROM pcpc-builder:dev AS build
COPY agent /src/agent
COPY shared /src/shared
WORKDIR /src/agent
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/agent/target \
    cargo build --release && cp target/release/pc-parent-control /pc-parent-control

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && rm -rf /var/lib/apt/lists/*
COPY --from=build /pc-parent-control /usr/local/bin/pc-parent-control
