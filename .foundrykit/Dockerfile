# The image FoundryKit issue runs start from (.foundrykit/project.yaml names it
# by digest): the toolchains scripts/check needs, and every crate both lock
# files name. A run reaches no GitHub host, so the git dependencies come from
# here. Build it from the repository root, push it to the run server's
# registry and put the pushed digest in project.yaml:
#   docker build -f .foundrykit/Dockerfile -t localhost:5000/tehuti-ci . && docker push localhost:5000/tehuti-ci
FROM ubuntu:24.04 AS toolchain
ENV DEBIAN_FRONTEND=noninteractive RUSTUP_HOME=/usr/local/rustup CARGO_HOME=/usr/local/cargo PATH=/usr/local/cargo/bin:$PATH
RUN apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates curl file git jq build-essential pkg-config python3 python3-pil nodejs foot ffmpeg xvfb x11-xkb-utils xkb-data xwayland \
    libxkbcommon-dev libwayland-dev libegl-dev libudev-dev libseat-dev libinput-dev libgbm-dev libdrm-dev libpixman-1-dev \
 && rm -rf /var/lib/apt/lists/*
RUN curl -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain stable -c clippy,rustfmt

FROM toolchain AS crates
COPY . /src
RUN cargo fetch --locked --manifest-path /src/Cargo.toml \
 && cargo fetch --locked --manifest-path /src/fuzz/Cargo.toml

FROM toolchain
COPY --from=crates /usr/local/cargo /usr/local/cargo
RUN chmod -R a+rwX /usr/local/rustup /usr/local/cargo
# Build output goes outside the worktree, which FoundryKit copies whole after each
# session and refuses past 4 GiB. CI's rust-cache also turns incremental builds off.
ENV CARGO_TARGET_DIR=/var/tmp/cargo-target CARGO_INCREMENTAL=0
# Python bytecode goes outside the worktree too: FoundryKit counts git-ignored
# files under protected paths, such as scripts/__pycache__, as changes.
ENV PYTHONPYCACHEPREFIX=/var/tmp/pycache
# The locked dependencies, built in advance at this commit as the uid FoundryKit
# runs commands as, so each run's fresh containers compile only the workspace's
# own crates. Rebuild the image when Cargo.lock changes, or the head start shrinks.
USER 1001
RUN --mount=type=bind,target=/ctx \
    cp -r /ctx /tmp/src && cd /tmp/src \
 && cargo clippy --workspace --all-targets --locked -- -D warnings \
 && XKB_DEFAULT_LAYOUT=us cargo test --workspace --locked --no-run \
 && cargo check --manifest-path fuzz/Cargo.toml --locked \
 && cd / && rm -rf /tmp/src \
 && chmod -R a+rwX /var/tmp/cargo-target
USER root
