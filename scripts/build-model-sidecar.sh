#!/bin/bash
# Builds the model sidecar (crates/model: llama.cpp, MIT, behind stdin and stdout) in release
# mode, in its own workspace, into target/model/release/. The first build compiles llama.cpp
# (about 8 minutes on the 2015 MacBook Air); later ones take seconds.
#
#     scripts/build-model-sidecar.sh       # prints the binary's path on the last line
#
# On Intel Macs: AVX2, FMA and F16C (every Mac since 2013), and no Metal (an Intel GPU doesn't
# help a model this small). On Apple Silicon: llama.cpp's defaults (NEON, Metal compiled in;
# the sidecar still runs on the CPU, I5b decides about the GPU). The flags must stay the same
# from build to build, or cargo recompiles llama.cpp: build only through this script.
set -euo pipefail
cd "$(dirname "$0")/.."
export MACOSX_DEPLOYMENT_TARGET=12.0
if [ "$(uname -m)" = x86_64 ]; then
    export GGML_METAL=OFF
    export RUSTFLAGS="-C target-feature=+avx,+avx2,+fma,+f16c,+bmi2"
fi
cargo build --release --locked --manifest-path crates/model/Cargo.toml --target-dir target/model >&2
echo "target/model/release/kudu-model"
