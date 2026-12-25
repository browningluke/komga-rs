# Toolchain for building and testing. Nothing is installed on the host.
FROM rust:1.100-trixie
ARG PDFIUM_VERSION=chromium%2F8230
RUN apt-get update -qq && apt-get install -y -qq --no-install-recommends \
      cmake mold nasm pkg-config sccache \
      libheif-dev libheif-plugin-libde265 libheif-plugin-dav1d libjxl-dev \
      python3 jq \
    && rm -rf /var/lib/apt/lists/*
RUN rustup component add rustfmt clippy
RUN set -e; case "$(dpkg --print-architecture)" in arm64) a=arm64;; amd64) a=x64;; esac; \
    mkdir -p /opt/pdfium \
    && curl -fsSL "https://github.com/bblanchon/pdfium-binaries/releases/download/$PDFIUM_VERSION/pdfium-linux-$a.tgz" | tar -xz -C /opt/pdfium \
    && cp /opt/pdfium/lib/libpdfium.so /usr/local/lib/ && ldconfig && cat /opt/pdfium/VERSION
ENV RUSTC_WRAPPER=sccache SCCACHE_DIR=/cache/sccache SCCACHE_CACHE_SIZE=6G \
    CARGO_INCREMENTAL=0 CARGO_TARGET_DIR=/target \
    RUSTFLAGS="-C link-arg=-fuse-ld=mold"
WORKDIR /src
