#!/bin/sh
# Started by bmc-sim for one board inside the container: BOARD QMP_PORT
# SERIAL_PORT VNC_PORT BIND BOOT come from bmc-sim.
D=/data
N=$BOARD
if [ -w /dev/kvm ]; then accel=kvm cpu=host; else accel=tcg,thread=multi cpu=max; fi
net_boot=
[ "$BOOT" = pxe ] && net_boot=,bootindex=0
common="-name lab-board$N -smp ${LAB_CPUS:-2} -m ${LAB_MEMORY:-1536} \
    -drive if=none,id=disk,format=qcow2,file=$D/board$N.qcow2 -device virtio-blk-pci,drive=disk,bootindex=1 \
    -drive if=none,id=seed,format=raw,readonly=on,file=$D/board$N-seed.iso -device virtio-blk-pci,drive=seed \
    -netdev user,id=net0,hostfwd=tcp:$BIND:$((2220 + N))-:22 -device virtio-net-pci,netdev=net0$net_boot \
    -device qemu-xhci -device usb-kbd -device usb-tablet \
    -display none -vnc $BIND:$((VNC_PORT - 5900)) \
    -chardev socket,id=ser0,host=127.0.0.1,port=$SERIAL_PORT,server=on,wait=off -serial chardev:ser0 \
    -qmp tcp:127.0.0.1:$QMP_PORT,server=on,wait=off"
case "$(uname -m)" in
    aarch64)
        [ "$cpu" = max ] && cpu=max,pauth-impdef=on
        # shellcheck disable=SC2086
        exec qemu-system-aarch64 -machine virt -accel "$accel" -cpu "$cpu" \
            -drive if=pflash,format=raw,readonly=on,file=/usr/share/AAVMF/AAVMF_CODE.fd \
            -drive "if=pflash,format=raw,file=$D/board$N-vars.fd" \
            -device virtio-gpu-pci $common ;;
    x86_64)
        # shellcheck disable=SC2086
        exec qemu-system-x86_64 -machine q35 -accel "$accel" -cpu "$cpu" \
            -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd \
            -drive "if=pflash,format=raw,file=$D/board$N-vars.fd" \
            -vga std $common ;;
esac
