# The two images of oxlift, built from one commit and carrying one version:
#
#   oxlift         the translator: clang with oxlift's patch, ir-rust,
#                  cir-rust, the rules compiled into them, bindgen, the
#                  driver (`oxlift c`), the pinned Rust
#   oxlift-gates   FROM it: what the gates need besides (the crates' minimum
#                  Rust, a target the crates refuse, the suites' packages)
#
#   docker build -f images/Dockerfile --target oxlift -t oxlift .
#   docker build -f images/Dockerfile --target gates  -t oxlift-gates .
#
# Built by .github/workflows/images.yml. The datasets are not in the images:
# the gates fetch them and check their sums when they run.

# ---- LLVM with the translators, from .llvm-ctx (images/context.sh: only
# what it is built from, so this stage is made again only when the patch, a
# rule, LLVM's or CMake's version or its script changes). Its compilations
# go through sccache, so that a stage made again compiles only what changed:
# its store is GitHub's cache when the secret `sccache` is given (a file of
# settings; a secret is in no layer and in no fingerprint), else a cache of
# this machine's Docker. What the images keep is copied out and the build's
# own files removed in the same step, so the layer is small enough to keep.
FROM ubuntu:24.04 AS llvm
ENV DEBIAN_FRONTEND=noninteractive OXLIFT_WORK=/opt/oxlift-work
ARG SCCACHE_VERSION=v0.21.0
ARG SCCACHE_SHA256=178e37c0b0d48f8f95f72b6ea9e1f2c1327be93822dc98de36d25c851dc65c80
RUN apt-get update -q && apt-get install -y -q ca-certificates curl git python3 build-essential zlib1g-dev \
      cmake ninja-build clang lld libstdc++-14-dev && \
    f=sccache-$SCCACHE_VERSION-x86_64-unknown-linux-musl && \
    curl -sSfL -o /tmp/s.tar.gz "https://github.com/mozilla/sccache/releases/download/$SCCACHE_VERSION/$f.tar.gz" && \
    echo "$SCCACHE_SHA256  /tmp/s.tar.gz" | sha256sum -c - && \
    tar -xzf /tmp/s.tar.gz -C /usr/local/bin --strip-components=1 "$f/sccache" && rm /tmp/s.tar.gz
COPY .llvm-ctx /opt/oxlift/src
RUN --mount=type=secret,id=sccache --mount=type=cache,target=/var/cache/sccache \
    export SCCACHE_DIR=/var/cache/sccache SCCACHE_IDLE_TIMEOUT=0 && \
    if [ -s /run/secrets/sccache ]; then set -a && . /run/secrets/sccache && set +a; fi && \
    OXLIFT_COMPILER_LAUNCHER=sccache /opt/oxlift/src/lang/c/llvm/setup.sh && \
    sccache --show-stats && { sccache --stop-server > /dev/null || true; } && \
    mkdir -p /opt/keep/llvm/build-latest/bin /opt/keep/llvm/build-latest/lib && \
    cd /opt/oxlift-work/llvm/build-latest && \
    cp -a bin/clang bin/clang-[0-9]* bin/cir-rust bin/ir-rust bin/FileCheck bin/not /opt/keep/llvm/build-latest/bin/ && \
    cp -a lib/clang /opt/keep/llvm/build-latest/lib/ && cp -a lib/libclang.so* /opt/keep/llvm/build-latest/lib/ && \
    cp /opt/oxlift-work/llvm/llvm-latest/llvm/LICENSE.TXT /opt/keep/LICENSE-LLVM.TXT && \
    strip /opt/keep/llvm/build-latest/bin/clang-[0-9]* /opt/keep/llvm/build-latest/bin/cir-rust /opt/keep/llvm/build-latest/bin/ir-rust && \
    rm -rf /opt/oxlift-work/llvm

# ---- rustc and bindgen, at the versions in .tools-ctx, as core/bootstrap.sh
# and lang/c/setup.sh install them on a machine
FROM ubuntu:24.04 AS tools
ENV DEBIAN_FRONTEND=noninteractive RUSTUP_HOME=/root/.rustup CARGO_HOME=/root/.cargo
RUN apt-get update -q && apt-get install -y -q ca-certificates curl build-essential
COPY .tools-ctx /tmp/tools
RUN . /tmp/tools/versions && \
    curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain "$RUSTC_VERSION" && . /root/.cargo/env && \
    rustup component add rustfmt llvm-tools && \
    cargo install bindgen-cli --version "$BINDGEN_VERSION" --locked --root "/opt/keep/tools/bindgen-$BINDGEN_VERSION" && \
    rm -rf /root/.cargo/registry

# ---- the translator
FROM ubuntu:24.04 AS oxlift
ARG VERSION=0.0.0
ARG REVISION=unknown
LABEL org.opencontainers.image.title="oxlift" \
      org.opencontainers.image.description="The translator from C to safe Rust: clang with oxlift's patch, ir-rust, cir-rust, the rules, the driver" \
      org.opencontainers.image.source="https://github.com/timur-shaikhulin/oxlift" \
      org.opencontainers.image.url="https://github.com/timur-shaikhulin/oxlift" \
      org.opencontainers.image.licenses="(MIT OR Apache-2.0) AND Apache-2.0 WITH LLVM-exception" \
      org.opencontainers.image.version="${VERSION}" \
      org.opencontainers.image.revision="${REVISION}"
# (RUSTUP_HOME, CARGO_HOME: fixed, for a runner that sets another HOME)
ENV DEBIAN_FRONTEND=noninteractive OXLIFT_WORK=/opt/oxlift-work \
    RUSTUP_HOME=/root/.rustup CARGO_HOME=/root/.cargo \
    USER=root OXLIFT_SKIP_GATES=lit \
    PATH=/root/.cargo/bin:/opt/oxlift/src:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
RUN apt-get update -q && apt-get install -y -q --no-install-recommends ca-certificates curl git python3 python3-yaml \
      build-essential libgcc-14-dev libstdc++-14-dev lld zlib1g-dev unzip zstd && rm -rf /var/lib/apt/lists/*
COPY --from=llvm /opt/keep/llvm /opt/oxlift-work/llvm
COPY --from=tools /opt/keep/tools /opt/oxlift-work/tools
COPY --from=tools /root/.cargo /root/.cargo
COPY --from=tools /root/.rustup /root/.rustup
COPY . /opt/oxlift/src
# the licences and the notice, where an image's reader looks for them
COPY --from=llvm /opt/keep/LICENSE-LLVM.TXT /opt/oxlift/LICENSE-LLVM.TXT
COPY NOTICE LICENSE-MIT LICENSE-APACHE /opt/oxlift/
RUN rm -rf /opt/oxlift/src/.llvm-ctx /opt/oxlift/src/.tools-ctx && printf '%s %s\n' "${VERSION}" "${REVISION}" > /opt/oxlift/IMAGE && \
    rustup toolchain list && /opt/oxlift-work/llvm/build-latest/bin/ir-rust --help > /dev/null && /opt/oxlift-work/llvm/build-latest/bin/clang --version
WORKDIR /work
ENTRYPOINT ["/opt/oxlift/src/oxlift"]
CMD ["--help"]

# ---- the gates
FROM oxlift AS gates
LABEL org.opencontainers.image.title="oxlift-gates" \
      org.opencontainers.image.description="oxlift's gates: the translator's image with what its tests need (the crates' minimum Rust, the suites' tools)"
RUN . /opt/oxlift/src/toolchain.lock && \
    rustup toolchain install "$RUST_MIN_VERSION" --profile minimal && \
    rustup target add "$OTHER_TARGET" $CRATE_TARGETS --toolchain "$RUSTC_VERSION" && \
    cd /opt/oxlift/src && \
    pkgs=$(for l in libs/*/lib.sh; do OXLIFT_LIB=$(basename "$(dirname "$l")") bash -c '. core/env.sh > /dev/null 2>&1; echo "${LIB_PACKAGES:-}"'; done) && \
    apt-get update -q && apt-get install -y -q --no-install-recommends gdb openssl rsync file time bc cpio jq xz-utils $pkgs && rm -rf /var/lib/apt/lists/*
WORKDIR /work
ENTRYPOINT ["/opt/oxlift/src/oxlift"]
CMD ["test", "--list"]
