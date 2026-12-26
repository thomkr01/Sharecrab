# The system that Sharecrab for Linux is built and tested in. Ubuntu 22.04 has glibc 2.35, so the
# program starts there and on everything newer. env.sh builds this image and passes the Rust version
# of rust-toolchain.toml.

# The code needs newer headers of PipeWire than Ubuntu 22.04 has. They come from 24.04 (PipeWire
# 1.0.5). The library stays the old one.
FROM ubuntu:24.04@sha256:541f4bc68ba6724c7bbf055e3f8e9fd1be134f690a5521a22e7904249ed82f09 AS pipewire
RUN apt-get update -q && apt-get install -yq --no-install-recommends libpipewire-0.3-dev libspa-0.2-dev

FROM ubuntu:22.04@sha256:f8094bc50f643efc04935a4bc01e4050c7e117cfaefc6653c8215aa876f7762f
ARG RUST
# The last line is for the tests: fonts, and a graphics driver that needs no graphics card.
RUN apt-get update -q && DEBIAN_FRONTEND=noninteractive apt-get install -yq --no-install-recommends \
      build-essential pkg-config cmake clang libclang-dev libpipewire-0.3-dev libxkbcommon-dev \
      libxkbcommon-x11-dev libfreetype-dev libfontconfig-dev libxcb1-dev ca-certificates curl git python3 \
      mesa-vulkan-drivers fonts-dejavu-core
RUN rm -r /usr/include/pipewire-0.3 /usr/include/spa-0.2
COPY --from=pipewire /usr/include/pipewire-0.3 /usr/include/pipewire-0.3
COPY --from=pipewire /usr/include/spa-0.2 /usr/include/spa-0.2

ENV RUSTUP_HOME=/opt/rustup PATH=/opt/cargo/bin:$PATH
RUN curl -sSfo /tmp/rustup-init https://static.rust-lang.org/rustup/archive/1.28.2/x86_64-unknown-linux-gnu/rustup-init \
 && echo '20a06e644b0d9bd2fbdbfd52d42540bdde820ea7df86e92e533c073da0cdd43c  /tmp/rustup-init' | sha256sum -c \
 && chmod +x /tmp/rustup-init \
 && CARGO_HOME=/opt/cargo /tmp/rustup-init -y --no-modify-path --profile minimal -c clippy --default-toolchain "$RUST" \
 && rm /tmp/rustup-init
# The code is mounted at /build and belongs to another user there.
RUN git config --system --add safe.directory /build
