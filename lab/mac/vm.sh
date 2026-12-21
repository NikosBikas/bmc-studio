#!/bin/sh
# Started by bmc-sim for one board (Mac, Apple silicon, hardware-accelerated):
# BOARD QMP_PORT SERIAL_PORT VNC_PORT BIND BOOT come from bmc-sim,
# BMC_LAB_DIR and QEMU_SHARE from start.sh.
D=$BMC_LAB_DIR
N=$BOARD
net_boot=
disk_boot=bootindex=1
cd_args=
case "$BOOT" in
    pxe) net_boot=,bootindex=0 ;;
    cdrom)
        if [ -n "${LAB_ISO:-}" ]; then
            cd_args="-drive if=none,id=cd,media=cdrom,readonly=on,file=$LAB_ISO -device usb-storage,drive=cd,bootindex=0"
        fi ;;
esac
# shellcheck disable=SC2086
exec qemu-system-aarch64 -name "lab-board$N" \
    -machine virt -accel hvf -cpu host -smp "${LAB_CPUS:-2}" -m "${LAB_MEMORY:-2048}" \
    -drive "if=pflash,format=raw,readonly=on,file=$QEMU_SHARE/edk2-aarch64-code.fd" \
    -drive "if=pflash,format=raw,file=$D/board$N-vars.fd" \
    -drive "if=none,id=disk,format=qcow2,file=$D/board$N.qcow2" -device "virtio-blk-pci,drive=disk,$disk_boot" \
    -drive "if=none,id=seed,format=raw,readonly=on,file=$D/board$N-seed.iso" -device virtio-blk-pci,drive=seed \
    -netdev "user,id=net0,hostfwd=tcp:$BIND:$((2220 + N))-:22" -device "virtio-net-pci,netdev=net0$net_boot" \
    -device virtio-gpu-pci -device qemu-xhci -device usb-kbd -device usb-tablet $cd_args \
    -display none -vnc "$BIND:$((VNC_PORT - 5900))" \
    -chardev "socket,id=ser0,host=127.0.0.1,port=$SERIAL_PORT,server=on,wait=off" -serial chardev:ser0 \
    -qmp "tcp:127.0.0.1:$QMP_PORT,server=on,wait=off"
