# ============================================
# Stage 1: Build
# ============================================
FROM rust:1.94.1-bookworm AS builder

WORKDIR /app

COPY Cargo.toml Cargo.lock ./
COPY migrations/ migrations/
COPY vendor/ vendor/
COPY crates/ crates/
COPY apps/ apps/

# Build release binary
RUN cargo build --locked --release --bin business-api

# ============================================
# Stage 2: Runtime
# ============================================
FROM cgr.dev/chainguard/wolfi-base@sha256:cc7d4006ee760d035bbfb8475cabbed324d2ee400bfce8972742a318608d31fd AS runtime

RUN adduser -D -s /sbin/nologin appuser

WORKDIR /app

COPY --from=builder /app/target/release/business-api /app/business-api
COPY config/production.toml /app/config/production.toml
COPY migrations/ /app/migrations/

USER appuser

EXPOSE 3000

ENV RUST_LOG=info
ENV BUSINESS_API__ENV=production

ENTRYPOINT ["/app/business-api"]
