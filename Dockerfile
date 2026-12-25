# Block IO as a service: an image with one program and nothing else. No system, no shell, no libraries.
#
#   docker build -t block-io .              the image, for this machine
#   docker build --target test .            format, lints and tests, and that the image starts. Without installing Rust
#   node scripts/docker-build.mjs           the image for amd64 and arm64, and pushes it (what the pipelines do)
#
# It is built on the platform of the machine, also for the other one: Rust compiles for both, and to emulate the
# other processor would take many times longer.

FROM --platform=$BUILDPLATFORM rust:1.100.1-slim-bookworm AS toolchain

ARG TARGETARCH
WORKDIR /build

# From here "cargo build" compiles for the platform of the image, with the C library inside of the program. Like that
# it can listen and connect to addresses but not to names of hosts, which it does not need: linker_messages warns of it
RUN <<COMMANDS
set -eu
case "$TARGETARCH" in
    amd64) cpu=x86_64 gcc=gcc-x86-64-linux-gnu libc=libc6-dev-amd64-cross ;;
    arm64) cpu=aarch64 gcc=gcc-aarch64-linux-gnu libc=libc6-dev-arm64-cross ;;
    *) echo "Platform not supported: $TARGETARCH" >&2 && exit 1 ;;
esac

if ! command -v "$cpu-linux-gnu-gcc"; then
    apt-get update
    apt-get install --yes --no-install-recommends "$gcc" "$libc"
    rustup target add "$cpu-unknown-linux-gnu"
fi

cat > "$CARGO_HOME/config.toml" <<CONFIG
[build]
target = "$cpu-unknown-linux-gnu"
target-dir = "/target"
rustflags = ["-C", "target-feature=+crt-static", "-A", "linker_messages"]

[target.$cpu-unknown-linux-gnu]
linker = "$cpu-linux-gnu-gcc"
CONFIG
COMMANDS


# Our code, empty. With it "build" and "test" compile first only the libraries: Docker keeps those steps until the
# libraries change, so a change in our code does not compile them again.
# CARGO_BUILD_WARNINGS: it would warn that nobody uses them. --locked: exactly the versions that were tested
FROM toolchain AS empty

COPY Cargo.toml Cargo.lock ./
COPY server/Cargo.toml server/
RUN mkdir src server/src && touch src/lib.rs server/src/lib.rs && echo 'fn main() {}' > server/src/main.rs


FROM empty AS build

RUN CARGO_BUILD_WARNINGS=allow cargo build --locked --profile image --package block-io-server && \
    cargo clean --profile image --package block-io --package block-io-server

COPY src src
COPY server/src server/src
RUN cargo build --locked --profile image --package block-io-server

# Everything the image has
COPY LICENSE /rootfs/licenses/
COPY scripts/licenses.sh /
RUN install -D --target-directory /rootfs/bin /target/*/image/block-io-server && \
    /licenses.sh > /rootfs/licenses/third-party.txt && gzip -9 /rootfs/licenses/third-party.txt && \
    install --directory --owner 1000 --group 1000 /rootfs/data


FROM empty AS test

RUN rustup component add clippy rustfmt
RUN export CARGO_BUILD_WARNINGS=allow && \
    cargo clippy --locked --workspace --all-targets && \
    cargo test --locked --workspace --no-run && \
    cargo clean --package block-io --package block-io-server

COPY . .
RUN cargo fmt --all --check
RUN cargo clippy --locked --workspace --all-targets -- --deny warnings
RUN cargo test --locked --workspace

# The image starts, with nothing else around and without being root
COPY --from=build /rootfs /rootfs
RUN <<COMMANDS
set -eu
# Docker and Kubernetes give them to every container
install --directory /rootfs/dev
cp --archive /dev/random /dev/urandom /rootfs/dev/

chroot --userspec 1000:1000 /rootfs /bin/block-io-server &
for _ in $(seq 20); do
    if chroot /rootfs /bin/block-io-server health-check; then exit 0; fi
    sleep 0.5
done
exit 1
COMMANDS


FROM scratch AS image

ARG VERSION=0.0.0
# Commit it is built from
ARG REVISION=
LABEL org.opencontainers.image.title="block-io" \
      org.opencontainers.image.description="Storage that saves what is repeated only once" \
      org.opencontainers.image.source="https://github.com/xutyxd/block-io" \
      org.opencontainers.image.licenses="MIT" \
      org.opencontainers.image.version="$VERSION" \
      org.opencontainers.image.revision="$REVISION"

COPY --from=build /rootfs /

# APP_VERSION and APP_REVISION: shown in /health-check, the metrics and the logs
ENV PATH=/bin \
    DATA_FOLDER=/data \
    APP_VERSION=$VERSION \
    APP_REVISION=$REVISION

USER 1000:1000
VOLUME /data
# Blobs and metrics
EXPOSE 8080 9090

# After a power cut it reads again what was not in the index, and it does not answer until it ends
HEALTHCHECK --interval=30s --timeout=5s --start-period=60s CMD ["block-io-server", "health-check"]

ENTRYPOINT ["block-io-server"]
