# fondasi-rust on Docker (single container, no compose file needed).
# Builder tracks latest stable 1.x (like CI's dtolnay/stable and rustup):
# pinning an exact version rots as soon as any dependency in Cargo.lock
# needs a newer rustc. MSRV floor stays declared in Cargo.toml.
FROM rust:1-bookworm AS build
WORKDIR /app
# Manifests + build inputs first, so dependency compilation is cached
# across code-only rebuilds. askama reads web/templates at compile time and
# build.rs reads web/static — both must be present for the cache build.
COPY Cargo.toml Cargo.lock build.rs askama.toml ./
COPY web ./web
COPY migrations ./migrations
RUN mkdir -p src && echo 'fn main() {}' > src/main.rs \
  && cargo build --release \
  && rm -rf src
COPY src ./src
RUN cargo build --release --locked \
  && cp target/release/fondasi-rust /server \
  && chmod -R a+rX /server /app/web/static /app/web/public

# Debian slim: glibc for the gnu binary + CA certs + libssl for
# lettre/reqwest TLS (SMTP + API mail drivers).
FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates libssl3 \
  && rm -rf /var/lib/apt/lists
COPY --from=build /server /server
COPY --from=build /app/web/static /web/static
COPY --from=build /app/web/public /web/public
# Runs as non-root (mirrors fondasi Go UID 65532, so host data-dir
# ownership works the same way). Migrations are embedded in the
# binary — no /migrations dir needed.
USER 65532:65532
WORKDIR /
EXPOSE 8081
CMD ["/server"]
