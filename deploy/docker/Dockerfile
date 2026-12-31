FROM rust:1.88-bookworm AS builder
WORKDIR /src
COPY . .
RUN cargo build --release --bin opensecond-memory

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && useradd -m -u 10001 opensecond
COPY --from=builder /src/target/release/opensecond-memory /usr/local/bin/opensecond-memory
USER 10001
EXPOSE 8742
ENTRYPOINT ["/usr/local/bin/opensecond-memory"]
CMD ["serve", "--transport", "http", "--bind", "0.0.0.0:8742", "--db", "/data/memory.db"]
