#!/usr/bin/env bash
# BBKEmu PSVita — full build: Rust staticlib (cross-compile) → link → VPK.
#
# Requirements:
#   - rustup nightly toolchain (any recent nightly; -Z build-std is used)
#   - rust-src component:      rustup component add rust-src
#   - VitaSDK at $VITASDK (default $HOME/vitasdk) with arm-vita-eabi-gcc,
#     vita-elf-create, vita-make-fself, vita-mksfoex, vita-pack-vpk in PATH
#
# Output:
#   target/armv7-sony-vita-newlibeabihf/release/libbbkemu_vita.a
#   crates/bbkemu-vita/vita/eboot.bin
#   crates/bbkemu-vita/vita/BBKE00001.vpk
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

export VITASDK="${VITASDK:-$HOME/vitasdk}"
export PATH="$VITASDK/bin:$PATH"

NIGHTLY="${NIGHTLY:-nightly}"
TARGET="armv7-sony-vita-newlibeabihf"

echo "==> [1/3] cross-compiling bbkemu-vita staticlib ($TARGET)"
# panic=immediate-abort: no unwinding machinery on the console, smaller std.
RUSTFLAGS="-Zunstable-options -Cpanic=immediate-abort" \
cargo "+$NIGHTLY" build --release -p bbkemu-vita \
    -Z build-std=std,panic_abort --target "$TARGET"

RUST_LIB="$REPO_ROOT/target/$TARGET/release/libbbkemu_vita.a"
test -f "$RUST_LIB" || { echo "staticlib missing: $RUST_LIB"; exit 1; }
echo "    $(ls -la "$RUST_LIB" | awk '{print $5, $9}')"

echo "==> [2/3] linking Vita ELF + packing eboot.bin"
echo "==> [3/3] packing VPK"
cd crates/bbkemu-vita/vita
# A single invocation avoids linking twice: FORCE intentionally relinks whenever
# make is invoked, because the Rust archive path may contain spaces.
make vpk RUST_LIB="$RUST_LIB"

echo
echo "Done: $(pwd)/BBKE00001.vpk"
echo "Install: copy the VPK to ux0:/ (or another writable location), then"
echo "         select it in VitaShell and confirm installation. Place game files in"
echo "         ux0:/data/bbkemu/games and firmware in ux0:/data/bbkemu/firmware/<model>/"
