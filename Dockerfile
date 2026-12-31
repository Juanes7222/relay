# syntax=docker/dockerfile:1
FROM rust:1.97.0-bookworm AS build
RUN apt-get update && apt-get install --yes --no-install-recommends cmake libasound2-dev pkg-config \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /source
COPY Cargo.toml Cargo.lock rust-toolchain.toml ./
COPY apps/ apps/
COPY crates/ crates/
RUN cargo build --locked --release --package relay-server --features embedded-media

FROM debian:bookworm-slim
RUN apt-get update \
    && apt-get install --yes --no-install-recommends ca-certificates libasound2 \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd --gid 10001 relay \
    && useradd --uid 10001 --gid relay --create-home relay
COPY --from=build /source/target/release/relay-server /usr/local/bin/relay-server
USER 10001:10001
ENV RELAY_SERVER_BIND=0.0.0.0
EXPOSE 8080
CMD ["/usr/local/bin/relay-server"]
