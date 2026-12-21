#!/bin/sh
# Lab boards on a Mac with Apple silicon: real Debian servers (hardware
# accelerated) behind simulated Supermicro BMCs.
#   sh lab/mac/start.sh [--boards N]      (needs: brew install qemu)
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$HERE/../.." && pwd)
BOARDS=3
[ "${1:-}" = "--boards" ] && BOARDS=$2
command -v qemu-system-aarch64 >/dev/null || { echo "QEMU is missing: brew install qemu" >&2; exit 1; }
export BMC_LAB_DIR="${BMC_LAB_DIR:-$HOME/Library/Caches/bmc-lab}"
export QEMU_SHARE="$(brew --prefix qemu)/share/qemu"
SIM="$ROOT/target/release/bmc-sim"
[ -x "$SIM" ] || SIM=$(command -v bmc-sim) || { echo "Build it first: cargo build --release" >&2; exit 1; }
sh "$ROOT/lab/common/prepare.sh" arm64 "$BMC_LAB_DIR" "$BOARDS" "$QEMU_SHARE/edk2-aarch64-vars.fd"
echo "Disks in $BMC_LAB_DIR. Servers sign in as lab / lab (ssh -p 2221 lab@127.0.0.1)."
exec "$SIM" --boards "$BOARDS" --vm "$HERE/vm.sh" --start
