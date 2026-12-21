# Lab boards in Docker: real Debian servers behind simulated Supermicro BMCs.
# Built from the repository root by lab/docker/compose.yaml.

FROM rust:1-trixie AS build
RUN apt-get update && apt-get install -y --no-install-recommends \
        pkg-config libgtk-3-dev libxkbcommon-dev libwayland-dev \
        libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev libgl1-mesa-dev \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /src
COPY . .
RUN cargo build --release --bin bmc-sim

FROM debian:trixie-slim
# Only the emulator for this machine's own processor: guests of the same
# kind run at full speed with KVM, and much faster than foreign ones without.
RUN set -e; apt-get update; \
    case "$(dpkg --print-architecture)" in \
        arm64) q="qemu-system-arm qemu-efi-aarch64" ;; \
        amd64) q="qemu-system-x86 ovmf" ;; \
        *) echo "unsupported architecture" >&2; exit 1 ;; \
    esac; \
    apt-get install -y --no-install-recommends $q qemu-utils ipxe-qemu genisoimage curl ca-certificates procps; \
    rm -rf /var/lib/apt/lists/*
COPY --from=build /src/target/release/bmc-sim /usr/local/bin/bmc-sim
COPY lab /lab
VOLUME /data
EXPOSE 6231-6233/udp 8441-8443 5901-5903 2221-2223
ENTRYPOINT ["sh", "/lab/docker/entrypoint.sh"]
