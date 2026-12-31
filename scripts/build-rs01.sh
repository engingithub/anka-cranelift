#!/bin/bash
# Stage a private native Apple Silicon host compiler. No rustup changes.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
base="$root/target/rs01"
mkdir -p "$base"
cd "$base"
if [[ $(uname -s) != Darwin || $(uname -m) != arm64 ]]; then
    echo 'The RS01 bootstrap binaries are pinned for aarch64-apple-darwin.' >&2
    exit 1
fi
fetch() {
    local file="$1.tar.xz" hash="$2"
    if [[ ! -f "$file" ]]; then
        curl --fail --location --retry 3 --output "$file.part" \
            "https://static.rust-lang.org/dist/2025-12-25/$file"
        echo "$hash  $file.part" | shasum -a 256 -c -
        mv "$file.part" "$file"
    fi
    echo "$hash  $file" | shasum -a 256 -c -
}
fetch rustc-nightly-src bd39e4cbde3768f72990b94a16dfec6a770deeeb7cc8f2f6172ad1a4ab1feced
fetch rustc-nightly-aarch64-apple-darwin cf396a3a2935e1e95296c79bea4cacce38291aa83ff54957923c1dc2fab6ca81
fetch rust-std-nightly-aarch64-apple-darwin 1bdf44918d8d1f6f8a8943d3fe0933ba10346b5882b1b52d6ccd76abaf421870
fetch cargo-nightly-aarch64-apple-darwin 49b757596db210a4a1e09d5b7ac114d103d70c88d36067753166f6d536512909
if [[ ! -d rust ]]; then
    stage=$(mktemp -d "$base/source.XXXXXX")
    tar xf rustc-nightly-src.tar.xz --strip-components=1 -C "$stage" --exclude='*/src/llvm-project'
    mv "$stage" rust
fi
rev=e7d44143a12a526488e4f0c0d7ea8e62a4fe9354
[[ $(cat rust/git-commit-hash) == "$rev" ]]
if [[ ! -x host/bin/cargo || ! -x host/bin/rustc || ! -d host/lib/rustlib/aarch64-apple-darwin/lib ]]; then
    for pkg in rustc rust-std cargo; do
        dist="$pkg-nightly-aarch64-apple-darwin"
        tar xf "$dist.tar.xz"
        "$dist/install.sh" --prefix="$base/host" --disable-ldconfig
    done
fi
host/bin/rustc -Vv | grep -Fx "commit-hash: $rev"
cd rust
patchfile="$root/compiler/rs01/foreign-abi.patch"
if [[ ! -f compiler/rustc_target/src/callconv/anka64.rs ]]; then
    patch -p1 -F 0 < "$patchfile"
fi
# Refuse partial or stale edits in a previously staged source tree.
fp="$root/compiler/rs01/fp03.patch"
if patch --dry-run -f -p1 -F 0 < "$fp" >/dev/null 2>&1; then
    patch -f -p1 -F 0 < "$fp"
fi
patch --dry-run -R -f -p1 -F 0 < "$patchfile"
host="$(cd ../host && pwd)"
export PATH="$host/bin:$PATH"
export CARGO_NET_OFFLINE=true
export CARGO_HOME="$PWD/../cargo-home"
cat >bootstrap.toml <<CONF
change-id = 149354
profile = "compiler"
[build]
# Host macros come from the pinned Darwin distribution. The only rustc
# patch is target-specific. Use the same metadata version for host crates.
description = ""
rustc = "$host/bin/rustc"
cargo = "$host/bin/cargo"
vendor = true
local-rebuild = true
optimized-compiler-builtins = false
docs = false
[llvm]
download-ci-llvm = false
[rust]
channel = "nightly"
codegen-backends = ["cranelift"]
download-rustc = false
optimize = 0
debug-assertions = false
debuginfo-level = 0
deny-warnings = false
lld = false
CONF
python3 x.py build --stage 1 compiler/rustc -j 12
stage="$PWD/build/aarch64-apple-darwin/stage1/bin/rustc"
"$stage" -Vv | grep -Fx "commit-hash: $rev"
if [[ $("$stage" -V) != "$("$host/bin/rustc" -V)" ]]; then
    echo 'Stage 1 and the host compiler have incompatible metadata versions.' >&2
    exit 1
fi
