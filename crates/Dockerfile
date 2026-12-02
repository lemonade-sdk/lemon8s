# The gateway's image: docker build -t lemon3s-gateway crates
# The CLI alone: docker build --target cli --output <directory> crates
# The CLI for Windows: docker build --target cli-windows --output <directory> crates, or cli-windows-arm64 for Arm
# The image and the Linux CLI cross-compile, so --platform linux/amd64,linux/arm64 builds both on either.
FROM --platform=$BUILDPLATFORM docker.io/library/rust:1.100.0-slim-trixie@sha256:6f14b2b4b278ec0d50aa1d69541c304ce0f95e0f6268487aa9924af1c2e9aebe AS rust
SHELL ["/bin/bash", "-euo", "pipefail", "-c"]
# The image's own toolchain is the one rust-toolchain.toml pins, without its lint components.
ENV RUSTUP_TOOLCHAIN=1.100.0
# Packages come from the Debian snapshot the base image was built from, so a rebuild matches byte for byte.
RUN echo "APT::Snapshot \"$(sed -n 's|^# http://snapshot.debian.org/archive/debian/||p' /etc/apt/sources.list.d/debian.sources)\"; Acquire::Check-Valid-Until \"false\";" \
      > /etc/apt/apt.conf.d/snapshot

FROM rust AS build
RUN cargo install --locked --root /usr/local cargo-auditable@0.7.8
ARG BUILDARCH TARGETARCH
ENV CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER=x86_64-linux-gnu-gcc \
    CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=aarch64-linux-gnu-gcc
RUN case $TARGETARCH in amd64) arch=x86_64 ;; arm64) arch=aarch64 ;; esac; \
    echo "$arch-unknown-linux-gnu" > /target; \
    if [ "$TARGETARCH" != "$BUILDARCH" ]; then \
      apt-get update; \
      apt-get install -y --no-install-recommends "gcc-${arch//_/-}-linux-gnu" "libc6-dev-$TARGETARCH-cross"; \
      rm -rf /var/lib/apt/lists/*; \
    fi; \
    rustup target add "$(cat /target)"
WORKDIR /src
COPY . .
# cargo-auditable records the gateway's crates in it, for the image's SBOM and for scanners.
RUN target=$(cat /target); \
    cargo auditable build --release --locked --target "$target" -p gateway; \
    cp "target/$target/release/lemon3s-gateway" /

FROM scratch AS zig-amd64
ADD --checksum=sha256:3581863e3cbcfd0fce0efc682ce7e9e93da96668a977791d356a26d2a7e9b17a \
    https://ziglang.org/download/0.17.1/zig-x86_64-linux-0.17.1.tar.xz /zig.tar.xz
FROM scratch AS zig-arm64
ADD --checksum=sha256:a1546d5646eb184437918d6635ca6b762a0e889eac09cef720ee7a1ed3fe7795 \
    https://ziglang.org/download/0.17.1/zig-aarch64-linux-0.17.1.tar.xz /zig.tar.xz
FROM zig-$BUILDARCH AS zig

FROM rust AS zigbuild
COPY --from=zig /zig.tar.xz /tmp/
RUN apt-get update; \
    apt-get install -y --no-install-recommends xz-utils; \
    rm -rf /var/lib/apt/lists/*; \
    mkdir /opt/zig; \
    tar -xJf /tmp/zig.tar.xz -C /opt/zig --strip-components=1; \
    rm /tmp/zig.tar.xz; \
    cargo install --locked --root /usr/local cargo-zigbuild@0.24.1
ENV PATH=/opt/zig:$PATH
WORKDIR /src
COPY . .

# Linked statically with musl, so it runs on any distribution.
FROM zigbuild AS build-cli
ARG TARGETARCH
RUN case $TARGETARCH in amd64) target=x86_64-unknown-linux-musl ;; arm64) target=aarch64-unknown-linux-musl ;; esac; \
    rustup target add "$target"; \
    cargo zigbuild --release --locked --target "$target" -p cli; \
    cp "target/$target/release/lemon3s" /

FROM scratch AS cli
COPY --from=build-cli /lemon3s /lemon3s

FROM rust AS build-windows
RUN apt-get update; \
    apt-get install -y --no-install-recommends gcc-mingw-w64-x86-64; \
    rm -rf /var/lib/apt/lists/*; \
    rustup target add x86_64-pc-windows-gnu
# Otherwise the executable carries the time it was linked, and symbols named after rustc's random temporary
# directories.
ENV CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUSTFLAGS="-C link-arg=-Wl,--no-insert-timestamp" \
    CARGO_PROFILE_RELEASE_STRIP=symbols
WORKDIR /src
COPY . .
RUN cargo build --release --locked -p cli --target x86_64-pc-windows-gnu

FROM scratch AS cli-windows
COPY --from=build-windows /src/target/x86_64-pc-windows-gnu/release/lemon3s.exe /lemon3s.exe

# Rust's gnullvm targets expect LLVM's MinGW toolchain, whose libunwind zig also provides. -Brepro is
# LLD's --no-insert-timestamp.
FROM zigbuild AS build-windows-arm64
ENV CARGO_TARGET_AARCH64_PC_WINDOWS_GNULLVM_RUSTFLAGS="-C link-arg=-lunwind -C link-arg=-Wl,-Brepro"
RUN rustup target add aarch64-pc-windows-gnullvm; \
    cargo zigbuild --release --locked --target aarch64-pc-windows-gnullvm -p cli

FROM scratch AS cli-windows-arm64
COPY --from=build-windows-arm64 /src/target/aarch64-pc-windows-gnullvm/release/lemon3s.exe /lemon3s.exe

FROM gcr.io/distroless/cc-debian13:nonroot@sha256:29ee70762214fe8190cea04ef1c0a84a8365879e047ce8f911ae5a5ab2355fa2
COPY --from=build /lemon3s-gateway /lemon3s-gateway
USER 10002:10002
ENTRYPOINT ["/lemon3s-gateway"]
