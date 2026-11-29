FROM rust:1-slim AS builder
WORKDIR /app

RUN apt-get update && apt-get install -y libssl-dev pkg-config \
    && rm -rf /var/lib/apt/lists/*

COPY Cargo.toml Cargo.lock build.rs ./
COPY crates/protocol crates/protocol
# 先用占位源码编译依赖，源码变更时不再重编依赖层
RUN mkdir -p src \
    && echo 'fn main() {}' > src/main.rs \
    && : > src/lib.rs \
    && cargo build --release --locked \
    && rm -rf src target/release/deps/prelay_server-* target/release/prelay-server*

COPY src src
RUN cargo build --release --locked --bin prelay-server

FROM debian:bookworm-slim AS runtime
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/*
RUN useradd --system --no-create-home --uid 1000 relay
WORKDIR /app
COPY --from=builder /app/target/release/prelay-server ./prelay-server
EXPOSE 18080
ENV LISTEN_ADDRESS=0.0.0.0:18080
USER relay
CMD ["./prelay-server"]
