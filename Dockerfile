# syntax=docker/dockerfile:1
# Situation, the Rust port (rust/, docs/rust-port.md): one binary serving the pages and
# running the fetch loop. The Python app beside it stays for the tools (tools/, evaluation/,
# flask evaluate and train), which run elsewhere on a copy of the database.

# ---------- the binary ----------
FROM rust:1-bookworm AS build
WORKDIR /src/rust
# The dependencies first, so a change to the code doesn't build them again.
COPY rust/Cargo.toml rust/Cargo.lock ./
RUN mkdir src && echo "fn main() {}" > src/main.rs && cargo build --release --locked && rm -rf src
# The tables built into the binary (the gazetteer, the countries, the journals) are read from ../data.
COPY data /src/data
COPY rust/ ./
RUN touch src/main.rs && cargo build --release --locked && strip target/release/situation

# ---------- the embedding model ----------
# potion-base-8M (MIT), pinned to a revision and checked against its hashes.
FROM debian:bookworm-slim AS model
RUN apt-get update && apt-get install -y --no-install-recommends curl ca-certificates && rm -rf /var/lib/apt/lists/*
ARG EMBED_REVISION=bf8b056651a2c21b8d2565580b8569da283cab23
WORKDIR /models/potion-base-8M
RUN for f in model.safetensors tokenizer.json; do \
        curl -fsSL -o "$f" "https://huggingface.co/minishlab/potion-base-8M/resolve/$EMBED_REVISION/$f"; done \
    && echo "f65d0f325faadc1e121c319e2faa41170d3fa07d8c89abd48ca5358d9a223de2  model.safetensors" | sha256sum -c - \
    && echo "e67e803f624fb4d67dea1c730d06e1067e1b14d830e2c2202569e3ef0f70bb50  tokenizer.json" | sha256sum -c -

# ---------- what runs ----------
FROM debian:bookworm-slim
# The system's certificates: the feeds, the journals and Polymarket are read over TLS.
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && rm -rf /var/lib/apt/lists/* \
    && useradd --uid 10001 --no-create-home --shell /usr/sbin/nologin app \
    && mkdir -p /app/instance && chown app:app /app/instance
WORKDIR /app
COPY --from=model /models /app/models
COPY static /app/static
COPY templates /app/templates
COPY data /app/data
COPY --from=build /src/rust/target/release/situation /app/situation

# Runs as uid 10001, like the dashboard; the data folder (instance/, mounted from the Pi)
# belongs to it. Two malloc arenas, not one per thread, so memory a thread frees can be
# used again by the others.
USER app
ENV MALLOC_ARENA_MAX=2

EXPOSE 8000
# Unhealthy when no feed has answered for an hour (see /healthz).
HEALTHCHECK --interval=60s --timeout=5s --start-period=60s --start-interval=5s CMD ["/app/situation", "healthcheck"]
CMD ["/app/situation", "serve", "--port", "8000"]
