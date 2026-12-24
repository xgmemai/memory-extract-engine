# Reproducible Linux build of the addon, on the same Debian release (bookworm, glibc 2.36) as the
# FlashMemory server image, so the file it produces loads there. Writes the .node file to a folder:
#
#   docker build --output type=local,dest=out .                                   # linux/amd64 -> out/
#   docker build --platform linux/arm64 --output type=local,dest=out .            # linux/arm64
#   docker build --output type=local,dest=../xgmem/server/engine .                # straight into FlashMemory
# The image's own toolchain is used (rust-toolchain.toml is left out); Cargo.toml sets the minimum.
# RUST_IMAGE picks another registry for the base image, e.g. mirror.gcr.io/library/rust:1-bookworm.
ARG RUST_IMAGE=rust:1-bookworm
FROM ${RUST_IMAGE} AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock build.rs ./
COPY src ./src
COPY tests ./tests
RUN cargo test --release \
 && cargo build --release --features node \
 && arch="$(dpkg --print-architecture)" \
 && case "$arch" in amd64) a=x64 ;; arm64) a=arm64 ;; *) echo "unsupported architecture $arch" >&2; exit 1 ;; esac \
 && mkdir /out && cp target/release/libflashmemory_engine.so "/out/flashmemory-engine.linux-$a-gnu.node"

FROM scratch
COPY --from=build /out/ /
