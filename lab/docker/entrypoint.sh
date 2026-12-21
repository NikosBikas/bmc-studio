#!/bin/sh
set -eu
BOARDS=${BOARDS:-3}
case "$(uname -m)" in
    aarch64) ARCH=arm64 VARS=/usr/share/AAVMF/AAVMF_VARS.fd ;;
    x86_64) ARCH=amd64 VARS=/usr/share/OVMF/OVMF_VARS_4M.fd ;;
    *) echo "unsupported machine $(uname -m)" >&2; exit 1 ;;
esac
export BMC_LAB_DIR=/data
sh /lab/common/prepare.sh "$ARCH" /data "$BOARDS" "$VARS"
if [ -w /dev/kvm ]; then
    echo "KVM is available: the servers run at full speed."
else
    echo "No /dev/kvm: the servers are emulated, which is slow (minutes to boot)."
    echo "On Linux add compose.kvm.yaml; on a Mac, lab/mac/start.sh is much faster."
fi
echo "Servers sign in as lab / lab (ssh -p 2221 lab@127.0.0.1)."
exec bmc-sim --bind 0.0.0.0 --boards "$BOARDS" --vm /lab/docker/vm.sh --start
