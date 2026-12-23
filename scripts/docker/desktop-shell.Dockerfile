# Build image for regenerating apps/desktop/src/bindings on hosts without the
# desktop_shell system libraries. Build from the repo root:
#   docker build -t pv-desktop-shell:1 -f scripts/docker/desktop-shell.Dockerfile .
# Run it with scripts/regen-bindings-docker.sh.
FROM ubuntu:24.04

ENV DEBIAN_FRONTEND=noninteractive
# Tauri v2 Linux build dependencies (webkit2gtk-4.1, gtk3, glib/gio, soup,
# appindicator, librsvg, xdo, ssl) plus a C toolchain for the build scripts.
RUN apt-get update && apt-get install -y --no-install-recommends \
      build-essential ca-certificates curl file git pkg-config \
      libglib2.0-dev libgtk-3-dev libwebkit2gtk-4.1-dev libsoup-3.0-dev \
      libayatana-appindicator3-dev librsvg2-dev libxdo-dev libssl-dev \
    && rm -rf /var/lib/apt/lists/*

# The channel and components come from rust-toolchain.toml, so a bump there
# needs no edit here. Bare `rustup toolchain install` installs what the file
# in the working directory names.
# Toolchain lives outside $HOME and $CARGO_HOME so the run command can point
# both at writable mounts and still find rustc.
ENV RUSTUP_HOME=/usr/local/rustup \
    PATH=/usr/local/cargo/bin:$PATH
WORKDIR /toolchain
COPY rust-toolchain.toml .
RUN curl -fsSL https://sh.rustup.rs \
    | CARGO_HOME=/usr/local/cargo sh -s -- -y --profile minimal \
        --default-toolchain none \
    && CARGO_HOME=/usr/local/cargo rustup toolchain install --profile minimal \
    && CARGO_HOME=/usr/local/cargo rustup default \
        "$(rustup show active-toolchain | cut -d' ' -f1)" \
    && chmod -R a+rX /usr/local/rustup /usr/local/cargo
WORKDIR /
