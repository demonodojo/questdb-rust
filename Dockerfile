# syntax=docker/dockerfile:1

# Compilación. No se copia rust-toolchain.toml para evitar que rustup
# descargue otra toolchain: la imagen ya trae Rust 1.85, el mínimo del workspace.
FROM rust:1.85-bookworm AS build
WORKDIR /build
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
RUN cargo build --release --locked -p qdb-server

FROM debian:bookworm-slim
RUN groupadd --system qdb \
    && useradd --system --gid qdb --home-dir /var/lib/qdb qdb \
    && mkdir -p /var/lib/qdb \
    && chown qdb:qdb /var/lib/qdb
COPY --from=build /build/target/release/qdb /usr/local/bin/qdb

# El comando por defecto expone HTTP de lectura y health. PostgreSQL Wire
# habilita el CRUD transaccional y puede crear tablas nativas en esta raíz.
COPY LICENSE.txt NOTICE THIRD_PARTY_LICENSES.txt /usr/share/doc/questdb-rust/

USER qdb
WORKDIR /var/lib/qdb
VOLUME ["/var/lib/qdb"]

EXPOSE 9000 8812 9009
# PostgreSQL Wire (8812) e ILP/TCP (9009) están desactivados por defecto.
# Para activarlos, sustituye CMD por `serve --data-dir /var/lib/qdb
# --http-bind 0.0.0.0:9000 --pg-bind 0.0.0.0:8812 --ilp-bind 0.0.0.0:9009`.
ENTRYPOINT ["qdb"]
CMD ["serve", "--data-dir", "/var/lib/qdb", "--http-bind", "0.0.0.0:9000"]
