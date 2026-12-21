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

# ---- the build: the translator's toolchain by core/bootstrap.sh, as on a
# new machine, from .llvm-ctx (images/context.sh: only what that build
# reads, so this stage, hours of LLVM, is made again only when the patch,
# the rules or the pinned toolchain change). What the images keep is
# copied out and the build's own files removed in the same step, so the
# stage's layer is small enough to be kept as a cache.
FROM ubuntu:24.04 AS build
ENV DEBIAN_FRONTEND=noninteractive OXLIFT_WORK=/opt/oxlift-work
RUN apt-get update -q && apt-get install -y -q ca-certificates curl git python3 sudo
COPY .llvm-ctx /opt/oxlift/src
WORKDIR /opt/oxlift/src
RUN core/bootstrap.sh && \
    mkdir -p /opt/keep/llvm/build-latest/bin /opt/keep/llvm/build-latest/lib /opt/keep/tools && \
    cd /opt/oxlift-work/llvm/build-latest && \
    cp -a bin/clang bin/clang-[0-9]* bin/cir-rust bin/ir-rust bin/FileCheck bin/not /opt/keep/llvm/build-latest/bin/ && \
    cp -a lib/clang /opt/keep/llvm/build-latest/lib/ && cp -a lib/libclang.so* /opt/keep/llvm/build-latest/lib/ && \
    cp -a /opt/oxlift-work/tools/bindgen-* /opt/keep/tools/ && \
    cp /opt/oxlift-work/llvm/llvm-latest/llvm/LICENSE.TXT /opt/keep/LICENSE-LLVM.TXT && \
    strip /opt/keep/llvm/build-latest/bin/clang-[0-9]* /opt/keep/llvm/build-latest/bin/cir-rust /opt/keep/llvm/build-latest/bin/ir-rust && \
    rm -rf /opt/oxlift-work/llvm /root/.cargo/registry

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
COPY --from=build /opt/keep/llvm /opt/oxlift-work/llvm
COPY --from=build /opt/keep/tools /opt/oxlift-work/tools
COPY --from=build /root/.cargo /root/.cargo
COPY --from=build /root/.rustup /root/.rustup
COPY . /opt/oxlift/src
# the licences and the notice, where an image's reader looks for them
COPY --from=build /opt/keep/LICENSE-LLVM.TXT /opt/oxlift/LICENSE-LLVM.TXT
COPY NOTICE LICENSE-MIT LICENSE-APACHE /opt/oxlift/
RUN rm -rf /opt/oxlift/src/.llvm-ctx && printf '%s %s\n' "${VERSION}" "${REVISION}" > /opt/oxlift/IMAGE && \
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
    rustup target add "$OTHER_TARGET" --toolchain "$RUSTC_VERSION" && \
    cd /opt/oxlift/src && \
    pkgs=$(for l in libs/*/lib.sh; do OXLIFT_LIB=$(basename "$(dirname "$l")") bash -c '. core/env.sh > /dev/null 2>&1; echo "${LIB_PACKAGES:-}"'; done) && \
    apt-get update -q && apt-get install -y -q --no-install-recommends gdb openssl rsync file time bc cpio jq xz-utils $pkgs && rm -rf /var/lib/apt/lists/*
WORKDIR /work
ENTRYPOINT ["/opt/oxlift/src/oxlift"]
CMD ["test", "--list"]
