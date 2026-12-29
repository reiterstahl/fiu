# Checks the code for Windows from Linux. The tests that count run on real Windows.
FROM rust:1-trixie
RUN apt-get update && apt-get install -y --no-install-recommends gcc-mingw-w64-x86-64 nsis \
    && rm -rf /var/lib/apt/lists/*
RUN rustup target add x86_64-pc-windows-gnu && rustup component add clippy rustfmt
ENV CARGO_HOME=/cache/cargo CARGO_TARGET_DIR=/src/target
WORKDIR /src
