# Build-and-test image for the agent.
# - Linux host target: unit tests and the e2e "sim" agent.
# - x86_64-pc-windows-gnu: the real Windows exe, cross-compiled with MinGW-w64
#   (full binutils incl. dlltool/as, which the owner's local toolchain lacks).
FROM rust:1-bookworm
RUN apt-get update \
 && apt-get install -y --no-install-recommends gcc-mingw-w64-x86-64 g++-mingw-w64-x86-64 \
 && rm -rf /var/lib/apt/lists/*
RUN rustup target add x86_64-pc-windows-gnu
ENV CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=x86_64-w64-mingw32-gcc
WORKDIR /src/agent
