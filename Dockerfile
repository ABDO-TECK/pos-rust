# ---- Stage 1: Build React Frontend ----
FROM node:22-alpine AS frontend-builder
WORKDIR /app
COPY package.json package-lock.json ./
COPY frontend/package.json frontend/package-lock.json ./frontend/
RUN npm ci && npm --prefix frontend ci
COPY frontend ./frontend
RUN npm run frontend:build

# ---- Stage 2: Build Rust Server (pos-cli) ----
FROM rust:1.85-bookworm AS rust-builder
WORKDIR /app
COPY Cargo.toml ./
COPY crates ./crates
COPY migrations ./migrations
COPY src-tauri/Cargo.toml src-tauri/build.rs ./src-tauri/
COPY src-tauri/src ./src-tauri/src
RUN cargo build --release -p pos-cli

# ---- Stage 3: Minimal Runtime Image ----
FROM debian:bookworm-slim AS runtime
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates libssl3 postgresql-client curl \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /app
COPY --from=rust-builder /app/target/release/pos-cli /usr/local/bin/pos-cli
COPY --from=frontend-builder /app/frontend/dist /app/frontend/dist

ENV PORT=8000
ENV RUST_LOG=info
EXPOSE 8000

HEALTHCHECK --interval=30s --timeout=5s --retries=3 \
  CMD curl -fsS http://127.0.0.1:8000/api/v1/health || exit 1

CMD ["pos-cli", "serve", "--host=0.0.0.0", "--port=8000", "--static-dir=/app/frontend/dist"]
