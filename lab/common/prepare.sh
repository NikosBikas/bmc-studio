#!/bin/sh
# Prepares the lab's virtual servers (used by lab/mac/start.sh and the
# Docker image):
#   prepare.sh ARCH DIR BOARDS VARS_TEMPLATE
# ARCH is arm64 or amd64. In DIR: the Debian cloud image (downloaded once and
# checked against Debian's SHA512SUMS), and for each board a disk that grows
# on top of it, its UEFI settings, and a first-boot settings disc.
set -eu
ARCH=$1 DIR=$2 BOARDS=$3 VARS=$4
RELEASE=trixie VERSION=13
BASE="https://cloud.debian.org/images/cloud/$RELEASE/latest"
IMAGE="debian-$VERSION-generic-$ARCH.qcow2"
HERE=$(cd "$(dirname "$0")" && pwd)
mkdir -p "$DIR"
cd "$DIR"

if [ ! -f "$IMAGE" ]; then
    echo "Downloading Debian $VERSION ($ARCH) cloud image…"
    curl -fL --progress-bar -o "$IMAGE.part" "$BASE/$IMAGE"
    curl -fsSL -o SHA512SUMS "$BASE/SHA512SUMS"
    want=$(grep " $IMAGE\$" SHA512SUMS | cut -d' ' -f1)
    if command -v sha512sum >/dev/null; then got=$(sha512sum "$IMAGE.part" | cut -d' ' -f1)
    else got=$(shasum -a 512 "$IMAGE.part" | cut -d' ' -f1); fi
    if [ -z "$want" ] || [ "$want" != "$got" ]; then
        echo "The download does not match Debian's checksum; not using it." >&2
        rm -f "$IMAGE.part"
        exit 1
    fi
    mv "$IMAGE.part" "$IMAGE"
fi

make_iso() { # OUT DIR
    if command -v hdiutil >/dev/null; then
        rm -f "$1"
        hdiutil makehybrid -quiet -iso -joliet -default-volume-name cidata -o "$1" "$2"
    elif command -v genisoimage >/dev/null; then
        genisoimage -quiet -output "$1" -volid cidata -joliet -rock "$2"/user-data "$2"/meta-data
    else
        xorriso -as mkisofs -quiet -output "$1" -volid cidata -joliet -rock "$2"/user-data "$2"/meta-data
    fi
}

n=1
while [ "$n" -le "$BOARDS" ]; do
    if [ ! -f "board$n.qcow2" ]; then
        echo "Creating board $n's disk (20 GB, grows as it fills)…"
        qemu-img create -q -f qcow2 -F qcow2 -b "$IMAGE" "board$n.qcow2" 20G
        cp "$VARS" "board$n-vars.fd"
        rm -rf "seed$n" && mkdir "seed$n"
        cp "$HERE/user-data" "seed$n/user-data"
        printf 'instance-id: lab-board%s\nlocal-hostname: lab-board%s\n' "$n" "$n" > "seed$n/meta-data"
        make_iso "board$n-seed.iso" "seed$n"
        rm -rf "seed$n"
    fi
    n=$((n + 1))
done
