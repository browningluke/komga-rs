# The release image. `./dev release-image [arm64|amd64]` builds it, with the web interfaces from their own Dockerfiles.
# Everything is compiled on the platform of the builder: only the installation of the runtime packages is emulated.
ARG WEBUI_IMAGE=komga-rs-webui
ARG SWAGGER_UI_IMAGE=komga-rs-swagger-ui
FROM --platform=$BUILDPLATFORM ${WEBUI_IMAGE} AS webui
FROM --platform=$BUILDPLATFORM ${SWAGGER_UI_IMAGE} AS swagger-ui

FROM --platform=$BUILDPLATFORM rust:1.100-trixie AS toolchain
ARG TARGETARCH
RUN set -e; \
    case "$TARGETARCH" in \
      arm64) triple=aarch64-linux-gnu; gcc=aarch64-linux-gnu; rust=aarch64-unknown-linux-gnu ;; \
      amd64) triple=x86_64-linux-gnu; gcc=x86-64-linux-gnu; rust=x86_64-unknown-linux-gnu ;; \
      *) echo "unsupported platform: $TARGETARCH"; exit 1 ;; \
    esac; \
    dpkg --add-architecture "$TARGETARCH"; \
    apt-get update -qq; \
    apt-get install -y -qq --no-install-recommends cmake nasm pkg-config "gcc-$gcc" "g++-$gcc" \
      "libheif-dev:$TARGETARCH" "libjxl-dev:$TARGETARCH"; \
    rm -rf /var/lib/apt/lists/*; \
    rustup target add "$rust"; \
    # variables which depend on the target, for cargo, and the build scripts of crates with C and C++ code
    { \
      echo "export CARGO_BUILD_TARGET=$rust"; \
      echo "export CARGO_TARGET_$(echo "$rust" | tr a-z- A-Z_)_LINKER=$triple-gcc"; \
      for tool in CC:gcc CXX:g++ AR:ar RANLIB:ranlib; do \
        echo "export ${tool%%:*}_$(echo "$rust" | tr - _)=$triple-${tool##*:}"; \
      done; \
      echo "export PKG_CONFIG_ALLOW_CROSS=1 PKG_CONFIG_LIBDIR=/usr/lib/$triple/pkgconfig:/usr/share/pkgconfig"; \
    } > /target-env

FROM toolchain AS sources
ARG CARGO_BUILD_JOBS=3
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates

FROM sources AS build
ARG TARGETARCH
RUN --mount=type=cache,id=komga-rs-registry,target=/usr/local/cargo/registry \
    --mount=type=cache,id=komga-rs-release-$TARGETARCH,target=/target \
    . /target-env && CARGO_TARGET_DIR=/target cargo build --locked --release -p komga-server \
    && cp "/target/$CARGO_BUILD_TARGET/release/komga" /komga

# reads files with all native libraries, only for scripts/smoke-test
FROM sources AS build-native-check
ARG TARGETARCH
RUN --mount=type=cache,id=komga-rs-registry,target=/usr/local/cargo/registry \
    --mount=type=cache,id=komga-rs-release-$TARGETARCH,target=/target \
    . /target-env && CARGO_TARGET_DIR=/target cargo build --locked --release -p komga-media --example native-check \
    && cp "/target/$CARGO_BUILD_TARGET/release/examples/native-check" /native-check

# Programs which are not in Debian. The version of PDFium is the one of dev.Dockerfile.
FROM toolchain AS downloads
ARG TARGETARCH
ARG PDFIUM_VERSION=chromium%2F8230
ARG KEPUBIFY_VERSION=v5.1.0
RUN set -e; \
    case "$TARGETARCH" in \
      arm64) \
        pdfium=arm64; pdfium_sum=2aa7b6864f8640a3d529ccbb9658c57c43a95eb311e0e6eafcf663dd44ae5842; \
        kepubify=arm64; kepubify_sum=00d160e8601864c61bf8a951529790ad67adcc60fecf3cb3953fd004f33eafd2 ;; \
      amd64) \
        pdfium=x64; pdfium_sum=c6574db9540041abed514ec5ab51a764a281b9c36bee764b81397ac39ead63a8; \
        kepubify=64bit; kepubify_sum=d66472624f07902b06cbf5ea6d92f23901171010586574ff11a58ba0436a0337 ;; \
    esac; \
    curl -fsSLo /pdfium.tgz "https://github.com/bblanchon/pdfium-binaries/releases/download/$PDFIUM_VERSION/pdfium-linux-$pdfium.tgz"; \
    curl -fsSLo /kepubify "https://github.com/pgaskin/kepubify/releases/download/$KEPUBIFY_VERSION/kepubify-linux-$kepubify"; \
    echo "$pdfium_sum  /pdfium.tgz" | sha256sum -c; \
    echo "$kepubify_sum  /kepubify" | sha256sum -c; \
    chmod 755 /kepubify; \
    mkdir -p /pdfium; tar -xzf /pdfium.tgz -C /pdfium lib/libpdfium.so LICENSE licenses

FROM debian:trixie-slim AS libraries
RUN apt-get update -qq \
    && apt-get install -y -qq --no-install-recommends \
      ca-certificates tzdata libheif1 libheif-plugin-dav1d libheif-plugin-libde265 libjxl0.11 \
    && rm -rf /var/lib/apt/lists/* /var/cache/debconf/*-old /var/log/apt /var/log/dpkg.log
COPY --from=downloads /pdfium/lib/libpdfium.so /usr/local/lib/
COPY --from=downloads /pdfium/LICENSE /pdfium/licenses /usr/share/doc/pdfium/
COPY --from=downloads /kepubify /usr/bin/kepubify

# Only the files which are needed: the image has no shell and no other programs
FROM libraries AS files
COPY --from=build /komga /app/komga
RUN set -e; \
    mkdir -p /files; \
    # with the libraries that libraries need. The plugins and PDFium are loaded by their path \
    ldd /app/komga /usr/local/lib/libpdfium.so /usr/lib/*/libheif/plugins/*.so > /ldd; \
    ! grep "not found" /ldd; \
    libraries=$(grep -oE '/[^ :]+\.so[^ :]*' /ldd | sort -u); \
    packages=$(for file in $libraries; do dpkg -S "$(realpath "$file")" 2>/dev/null || true; done | cut -d: -f1 | sort -u); \
    cp -L --parents -t /files $libraries \
      $(printf '/usr/share/doc/%s/copyright ' $packages ca-certificates tzdata) /usr/share/common-licenses/* \
      /etc/ssl/certs/ca-certificates.crt /etc/passwd /etc/group /etc/nsswitch.conf /usr/bin/kepubify; \
    cp -a --parents -t /files /usr/share/zoneinfo /usr/share/doc/pdfium; \
    install -d -m 1777 /files/tmp

FROM scratch AS native-check
COPY --from=files /files /
COPY --from=build-native-check /native-check /native-check
COPY crates/media/tests/fixtures /fixtures/media
COPY tests/fixtures /fixtures/upstream
ENTRYPOINT ["/native-check", "/fixtures"]

# the default
FROM scratch
ARG VERSION
VOLUME /config
WORKDIR /app
COPY --from=files /files /
COPY --from=webui /public ./public
COPY --from=swagger-ui /public ./public
COPY --from=build /komga ./komga
ENV KOMGA_CONFIGDIR=/config KOMGA_WEBUI_DIR=/app/public PATH=/usr/bin
# same as the original, where the profile is a system property
ENTRYPOINT ["/app/komga", "--spring.profiles.include=docker", "--spring.config.additional-location=file:/config/"]
EXPOSE 25600
LABEL org.opencontainers.image.title="komga-rs" \
      org.opencontainers.image.source="https://github.com/browningluke/komga-rs" \
      org.opencontainers.image.description="Media server for comics/mangas/BDs/magazines/eBooks with API, OPDS, Kobo Sync and KOReader Sync support" \
      org.opencontainers.image.licenses="MIT" \
      org.opencontainers.image.version="$VERSION"
