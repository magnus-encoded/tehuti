# The image FoundryKit issue runs start from (.foundrykit/project.yaml names it
# by digest): the toolchains scripts/check needs. Build it, push it to the run
# server's registry and put the pushed digest in project.yaml:
#   docker build -t localhost:5000/tehuti-ci .foundrykit && docker push localhost:5000/tehuti-ci
FROM ubuntu:24.04
ENV DEBIAN_FRONTEND=noninteractive RUSTUP_HOME=/usr/local/rustup CARGO_HOME=/usr/local/cargo PATH=/usr/local/cargo/bin:$PATH
RUN apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates curl git jq build-essential pkg-config python3 nodejs xvfb x11-xkb-utils xkb-data xwayland \
    libxkbcommon-dev libwayland-dev libegl-dev libudev-dev libseat-dev libinput-dev libgbm-dev libdrm-dev libpixman-1-dev \
 && rm -rf /var/lib/apt/lists/*
RUN curl -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain stable -c clippy,rustfmt \
 && chmod -R a+rwX /usr/local/rustup /usr/local/cargo
