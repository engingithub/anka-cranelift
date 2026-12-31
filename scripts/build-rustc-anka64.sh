#!/usr/bin/env bash
# Run from anywhere. Uses the existing anka-cranelift worktree on Apple Silicon.
set -euo pipefail

usage() {
    cat <<'HELP'
Usage: bash build-rustc-anka64.sh [--guest|--host|--rebuild-host]
  --guest         Attempt to cross-build rustc-main for Anka64 (default).
                  RS03 cannot yet emit full target libraries. Expect failure.
  --host          Build missing host tools and verify native AOM emission.
  --rebuild-host  Rebuild the host toolchain and RS03 plugin, then verify AOM.
Set ANKA_ROOT to override ~/git/cee/anka-cranelift and JOBS for Cargo parallelism.
HELP
}
mode=${1:---guest}
[[ $# -le 1 ]] || { usage >&2; exit 2; }
case "$mode" in
    --help|-h) usage; exit 0 ;;
    --guest|--host|--rebuild-host) ;;
    *) usage >&2; exit 2 ;;
esac
root=${ANKA_ROOT:-"$HOME/git/cee/anka-cranelift"}
cd "$root"
root=$PWD
base=$root/target/rs01
tree=$base/rust
stage=$tree/build/aarch64-apple-darwin/stage1
compiler=$stage/bin/rustc
rs=$root/target/rs03
backend=$rs/librustc_codegen_cranelift.dylib
target=$root/compiler/rs01/anka64-unknown-none.json
rev=e7d44143a12a526488e4f0c0d7ea8e62a4fe9354
out=$root/target/rustc-anka64
mkdir -p "$out"
if [[ $mode == --rebuild-host || ! -x $compiler || ! -x $base/host/bin/cargo ||
      ! -x $base/host/bin/rustc || $root/compiler/rs01/foreign-abi.patch -nt $compiler ||
      $("$compiler" -V) != "$("$base/host/bin/rustc" -V)" ]]; then
    bash scripts/build-rs01.sh
    mode_rebuilt=yes
fi
"$compiler" -Vv | grep -Fx "commit-hash: $rev"
# The driver includes the emitters through the staged probe crate. A
# change to integer selection alone also requires a new host dylib.
backend_stale=no
# A manual RS01 rebuild can change metadata without touching any emitter.
if [[ ! -f $rs/rustc.txt ]] || ! "$compiler" -Vv | cmp -s - "$rs/rustc.txt"; then
    backend_stale=yes
fi
for source in compiler/rs01/pat1/platform.patch compiler/rs01/pat1/anka64-unknown-none.json compiler/rs031/{pat,life,atomic_api,scalar_test,system,nodevec,nonnull,local_key,optstr,dropcb,ctlwindow,group_probe,control_table}.rs scripts/check-rs03.py \
              compiler/rs02/{driver,fold,scalar_lower,emit,calls,atomic,parts,fallible,bytes,case,cstring,utf16,spill,stack_state,record,alu,float,runtime,data,checked_mul}.rs \
              backend/{plan,aom}.rs ../anka/src/anka64/{aom,calls,core/calls,compiler_adapter/interfaces}.rs \
              ../anka/userspace/system/compiler/ankald.c scripts/check-rs02.py \
              verification/reference/c03/ankald_bridge.rs; do
    if [[ $source -nt $backend ]]; then
        backend_stale=yes
        break
    fi
done
if [[ ${mode_rebuilt:-no} == yes || ! -f $backend || $backend_stale == yes || ! -f $rs/libcore.rmeta ||
      ! -f $rs/libcompiler_builtins.rmeta || ! -f $rs/consumer/leaf.aom ]]; then
    python3 -B scripts/check-rs03.py
fi

# Test the actual target and private plugin independently of Cargo.
"$compiler" -Zunstable-options "-Zcodegen-backend=$backend" --target "$target" \
    --edition=2024 --crate-type=lib -Ccodegen-units=1 --emit=obj \
    --extern "core=$rs/libcore.rmeta" --extern "compiler_builtins=$rs/libcompiler_builtins.rmeta" \
    compiler/rs01/consumer.rs -o "$out/consumer.aom"
cmp "$out/consumer.aom" "$rs/consumer/leaf.aom"
printf 'Verified Anka64 AOM %s\nHost rustc %s\nBackend %s\n' "$out/consumer.aom" "$compiler" "$backend"
[[ $mode == --guest ]] || exit 0

# The guest bootstrap compiles against PAT1. The host smoke test above
# uses the original metadata and does not require a PAT-aware loader.
target=$root/compiler/rs01/pat1/anka64-unknown-none.json
printf 'Guest Rust target %s\n' "$target"

# Cargo rejects rustc_driver's dylib for this static-only JSON target.
# Change the crate type in a private workspace. Keep the upstream
# checkout, Rust sources, installed toolchains and bootstrap sysroot intact.
work=$(mktemp -d "$out/attempt.XXXXXX")
printf 'Guest cross-build workspace %s\n' "$work"
cd "$work"
cp -R "$tree/compiler" "$tree/.cargo" "$tree/Cargo.toml" "$tree/Cargo.lock" .
# Cargo build-std resolves the sysroot library separately from the
# compiler workspace. Point both at the same private, patched copy.
platform=$root/compiler/rs01/pat1/platform.patch
# Path dependencies participate in crate identity. Keep the source path
# stable across retries and isolate metadata when the platform changes.
key=$(shasum -a 256 "$platform" | cut -d ' ' -f1)
profile=$out/build-pat1/$key
mkdir -p "$profile"
if [[ ! -d $profile/library ]]; then
    cp -R "$tree/library" "$work/staged"
    patch -s -F 0 -d "$work/staged" -p1 < "$platform"
    python3 -c 'import os, sys; os.rename(*sys.argv[1:])' "$work/staged" "$profile/library"
fi
ln -s "$profile/library" library
export __CARGO_TESTS_ONLY_SRC_ROOT="$profile/library"
for dir in vendor src; do ln -s "$tree/$dir" "$dir"; done
python3 - <<'PY'
from pathlib import Path
p = Path("compiler/rustc_driver/Cargo.toml")
s = p.read_text()
old = 'crate-type = ["dylib"]'
if s.count(old) != 1:
    raise SystemExit("Unexpected pinned rustc_driver manifest")
p.write_text(s.replace(old, 'crate-type = ["rlib"]'))
PY

# The private stage-1 sysroot has no Darwin std. Use the matching bootstrap
# compiler for host build scripts and proc macros. Target jobs and Cargo's
# sysroot discovery must see the patched stage-1 compiler.
cat >"$work/choose-rustc" <<'WRAPPER'
#!/bin/bash
set -eu
compiler=$1
shift
for arg in "$@"; do
    case "$arg" in
        --target|--target=*|--print|--print=*|-vV) exec "$compiler" "$@" ;;
    esac
done
exec "$ANKA_HOST_RUSTC" "$@"
WRAPPER
chmod +x "$work/choose-rustc"
export PATH="$base/host/bin:$PATH"
export RUSTC="$compiler" RUSTC_WRAPPER="$work/choose-rustc" ANKA_HOST_RUSTC="$base/host/bin/rustc"
export CARGO_HOME="$out/cargo-home" CARGO_INCREMENTAL=0 RUSTC_BOOTSTRAP=1
# Function tokens require call evidence for every module of an image.
export ANKA_TC144=1
export CARGO_ENCODED_RUSTFLAGS="-Zunstable-options"$'\x1f'"-Zcodegen-backend=$backend"
log=$work/build.log
printf 'Building rustc-main for Anka64. Build log %s\n' "$log"
status=0
"$base/host/bin/cargo" build --message-format=json-render-diagnostics --keep-going --offline --locked -Zbuild-std=std,panic_abort \
    --manifest-path compiler/rustc/Cargo.toml --target "$target" \
    --target-dir "$profile" -j "${JOBS:-4}" 2>&1 >"$work/cargo.jsonl" | tee "$log" || status=$?
python3 "$root/scripts/guest-artifacts.py" "$work" "$profile"
if (( status != 0 )); then
    printf 'Guest build failed. No guest compiler produced. See %s\n' "$log" >&2
    exit "$status"
fi
printf 'Cargo completed. Guest execution still requires validation. Inspect %s\n' "$profile/anka64-unknown-none/debug"
