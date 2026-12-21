# Lab boards

Real servers to try BMC Studio on, without hardware. Each lab board is a
Debian 13 virtual machine (QEMU) behind a simulated Supermicro BMC
(`bmc-sim`). The board's controls act on the real machine:

| In BMC Studio | What happens |
|---|---|
| Power on / off / cycle / reset | The virtual machine starts, stops or resets |
| Soft shutdown | Debian shuts down by itself; the board notices and logs it |
| Next boot device | PXE (network) or disk on the next start, once |
| Remote console | The machine's real screen, keyboard and mouse |
| Serial-over-LAN | The machine's serial port with a sign-in prompt |
| Sensors | CPU temperature follows the machine's real CPU use |
| Event log | Power changes are logged as they happen |
| Web pages, users, network, fan mode | Simulated, kept while the lab runs |

BMC firmware updates are not simulated. BIOS updates are, up to the
board writing the file (nothing is really written).

Inside each server you can install and run anything: sign in as
**lab / lab** (a throwaway test account), on the console, over
Serial-over-LAN, or with `ssh -p 2221 lab@127.0.0.1` (2222, 2223 for the
other boards). The disks keep what you install between runs.

## On a Mac (Apple silicon) — fast

```sh
brew install qemu
cargo build --release
sh lab/mac/start.sh            # --boards N for another number (default 3)
```

The first run downloads the Debian cloud image (about 400 MB, checked
against Debian's checksums). Disks live in `~/Library/Caches/bmc-lab`;
delete that folder to start over. Ctrl-C stops the boards and their servers.

## With Docker — for Linux, or any computer

```sh
docker compose -f lab/docker/compose.yaml up --build
```

On a Linux computer with KVM, the servers run at full speed:

```sh
docker compose -f lab/docker/compose.yaml -f lab/docker/compose.kvm.yaml up --build
```

Without KVM (Docker Desktop on a Mac or Windows) the servers are emulated,
which works but is slow; on a Mac use `lab/mac/start.sh` instead. Disks are
kept in the `bmc-lab_lab-data` volume (`docker compose … down -v` deletes
them). Run only one of the two at a time: they use the same ports.

## In BMC Studio

Add the boards (address with the port, user **ADMIN**, password **ADMIN**):

| Board | Address |
|---|---|
| X11SSL-F | `127.0.0.1:6231` |
| X12DPU-6 | `127.0.0.1:6232` |
| H12SSW-NT | `127.0.0.1:6233` |

The app asks each board where its web interface and console are, so
nothing else needs setting. The command line works the same way:

```sh
BMCSTUDIO_PASSWORD=ADMIN bmcstudio 127.0.0.1:6231 power status
```

## Ports

Everything listens on this computer only (127.0.0.1).

| Board | IPMI (UDP) | Web (HTTPS) | Console (VNC) | SSH |
|---|---|---|---|---|
| 1 | 6231 | 8441 | 5901 | 2221 |
| 2 | 6232 | 8442 | 5902 | 2222 |
| 3 | 6233 | 8443 | 5903 | 2223 |

## Without virtual machines

`bmc-sim` on its own runs the same boards without servers behind them
(sensors and power are simulated; no console). Handy for quick checks:

```sh
cargo run --release --bin bmc-sim
```
