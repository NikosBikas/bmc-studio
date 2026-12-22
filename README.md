<p align="center">
  <img src="assets/icon-256.png" width="128" height="128" alt="BMC Studio icon: three white server units on an indigo tile, the middle one with a cyan heartbeat line">
</p>

<h1 align="center">BMC Studio</h1>

<p align="center">
  <b>Manage your servers' BMCs from one native desktop app, rebuilt in pure Rust.</b><br>
  Power, sensors, event log, remote console, virtual media, BMC settings and firmware updates<br>
  for Supermicro and other IPMI 2.0 boards. No Java, no browser plug-ins, no web view.
</p>

<p align="center">
  <img alt="100% Rust" src="https://img.shields.io/badge/100%25-Rust-b7410e?style=flat-square&logo=rust">
  <img alt="Native egui" src="https://img.shields.io/badge/UI-native%20egui-26282e?style=flat-square">
  <img alt="macOS" src="https://img.shields.io/badge/macOS-tested-26282e?style=flat-square&logo=apple">
  <img alt="Windows and Linux: new builds" src="https://img.shields.io/badge/Windows%20%C2%B7%20Linux-new%20builds-5a5a5a?style=flat-square">
  <img alt="IPMI 2.0" src="https://img.shields.io/badge/IPMI-2.0%20%2F%201.5%20LAN-4b6bfb?style=flat-square">
  <img alt="License: MIT" src="https://img.shields.io/badge/license-MIT-2ea44f?style=flat-square">
  <img alt="Status: early alpha" src="https://img.shields.io/badge/status-early%20alpha-d69e2e?style=flat-square">
</p>

<p align="center">
  <a href="https://github.com/NikosBikas/bmc-studio/releases/latest"><b>Download</b></a> ·
  <a href="#features">Features</a> ·
  <a href="#command-line">Command line</a> ·
  <a href="#supported-boards">Supported boards</a> ·
  <a href="#install">Install</a> ·
  <a href="#build-from-source">Build from source</a> ·
  <a href="#safety">Safety</a> ·
  <a href="#how-it-works">How it works</a> ·
  <a href="#license">License</a>
</p>

<p align="center">
  <img src="docs/screenshots/system.png" alt="BMC Studio in light mode: the System page of a sample board with power state and buttons, a remote console preview, BMC firmware details and motherboard BIOS and LAN addresses" width="100%">
</p>
<p align="center">
  <img src="docs/screenshots/sensors-dark.png" alt="BMC Studio in dark mode: the Sensors page with round gauges for fans, voltages and temperatures and a power supply table" width="100%"><br>
  <sub>Screenshots use the built-in sample boards, so every page can be explored without hardware.</sub>
</p>

## What it does

Server motherboards have a small management computer of their own, the BMC. It can switch the
server on and off, show its screen, read its sensors and update its firmware, even when the
operating system is down. Vendors expose it through an old Java desktop tool and a web page
that needs a browser for every board.

BMC Studio puts all of that in one fast native window. Add your boards, sign in once, and every
board gets the same pages: system summary, event log, sensors, power, users, BMC settings, a text
and a graphical remote console, virtual media and maintenance. It started as a rebuild of
Supermicro's IPMIView and now also speaks the newer web and HTML5 interfaces of recent firmware.

## Features

<p>
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/features/grid-dark.svg">
  <img src="docs/features/grid-light.svg" width="100%" alt="Power and health: power on, off, reset and soft shutdown, each confirmed first; live fan, voltage and temperature gauges, power supplies and the event log. Remote console: the server's screen with keyboard and mouse, key macros, paste, an on-screen keyboard, picture quality, screenshots and recording. Firmware and BIOS: BMC firmware updates through the board's own steps, with progress and a lock that stops anything from interrupting the write. BMC settings: network, users, alerts, SNMP, syslog, LDAP, Active Directory, RADIUS, time, fan mode, backup, restore and factory defaults. Many boards at once: systems and groups in a sidebar, discovery of BMCs on your network, and group views of sensors, events and power across boards. Careful by design: passwords in the Keychain or an owner-only file; risky actions ask first, and the console never sends the board's power command.">
</picture>
</p>

<br>


<p align="center">
  <img src="docs/screenshots/event-log.png" alt="The Event Log page: SEL information and a table of events with severity, date, sensor type and description" width="100%"><br>
  <sub>Event Log</sub><br><br>
  <img src="docs/screenshots/bmc.png" alt="The BMC Setting page of a sample board" width="100%"><br>
  <sub>BMC Setting</sub>
</p>

### Remote console

The console speaks each board family's own protocol and decodes its video in Rust:

* **Supermicro iKVM (ATEN)** with AST2100 video, on X9, X10, X11 and X12 boards.
* **The HTML5 route of newer firmware** (for example X11 BMC 01.8x): when the encrypted console
  port refuses the client certificate, BMC Studio goes through the board's WebSocket on the web
  port, the same way its HTML5 viewer does.
* **IVTP** consoles with the AVICA codec, older **Hermon**, **Yarkon** and **Pilot3** video, and
  **standard VNC**.

The toolbar has the board viewer's menus: key macros (Ctrl+Alt+Del, Alt+Tab, Print Screen and
more), keys you can hold down, your own saved macros, power control, picture quality,
keyboard and mouse re-plug, the list of console users, and recording.

**Languages:** English, 日本語 (Japanese) and 简体中文 (Simplified Chinese), as in Supermicro's IPMIView, plus Ελληνικά (Greek). Choose one in **View → Language**; on first start BMC Studio follows the computer's language. Japanese and Chinese use the computer's own fonts (on Linux, install Noto Sans CJK).

**Updates:** BMC Studio checks GitHub for a new release once a day (and from **Help → Check for
Updates…**). When there is one you get a notification and an **Update to …** link at the bottom
of the window; **Update and Restart** downloads it, checks it against the SHA-256 published with
the release, installs it the same way this copy was installed (Setup.exe, portable zip, the Mac
app, AppImage, .deb, .rpm or `install.sh`) and reopens the app. Nothing installs on its own, and
an update can't start while firmware or a BIOS is being written. The check only asks GitHub for
the latest release; turn it off in the Software Update window.

## Command line

Every release also has **`bmcstudio`**, a command-line tool for scripts, cron jobs and quick
checks. It uses the same code as the app, the boards you saved in it and their saved passwords.

```sh
bmcstudio list                                  # boards saved in BMC Studio
bmcstudio login 192.168.1.50                    # check a sign-in and save it
bmcstudio 192.168.1.50 info                     # board, firmware, power, network
bmcstudio rack-1 power status                   # on / off
bmcstudio rack-1 power soft                     # graceful shutdown (asks first)
bmcstudio rack-1 sensors --json                 # readings for scripts
bmcstudio rack-1 events --last 10
bmcstudio rack-1 fan optimal
bmcstudio rack-1 boot pxe                       # next boot only
bmcstudio rack-1 web get syslog
bmcstudio rack-1 web set syslog enabled=on server=10.0.0.5
bmcstudio rack-1 config backup rack-1.bin
bmcstudio all power status                      # every saved board
```

| Command | What it does |
|---|---|
| `info` | Board model, serial, BMC firmware, power, BMC address and MAC |
| `power [status\|on\|off\|soft\|reset\|cycle]` | Power state, or change it |
| `identify [on\|off\|SECONDS]` | Blink the chassis ID light |
| `sensors [--all]` | Fans, temperatures, voltages, power, with status |
| `events [--last N]`, `events clear` | The system event log |
| `fan [standard\|full\|optimal\|heavyio\|pue2\|pue3]` | Supermicro fan mode |
| `boot <none\|pxe\|disk\|cdrom\|bios\|diag\|usb\|legacy-pxe>` | Boot device for the next start |
| `users` | BMC user accounts |
| `lan`, `lan set ip=… mask=… gateway=… dhcp=on\|off vlan=off\|ID` | BMC network settings |
| `bmc-reset` | Restart the BMC (the server keeps running) |
| `web sections`, `web get <section>`, `web set <section> key=value …` | BMC web settings: time and NTP, syslog, SMTP, SNMP, LDAP, RADIUS, mouse mode, session time-out; alerts, Active Directory, DDNS, ports, IP access and SSL can be read |
| `config backup <file>`, `config restore <file>` | Save all BMC settings to a file, or load them back |

* **Passwords** come from `--password-env VAR`, the `BMCSTUDIO_PASSWORD` variable, the password BMC
  Studio saved, or a prompt; never from the command line, where other users could see them.
  Passwords and keys are shown as `********` in `web get` unless you add `--show-secrets`.
* **Risky commands ask first** (power off, reset, BMC restart, network changes, clearing the event
  log, restoring a configuration). Add `--yes` in scripts. Power and reset are refused while the
  board is writing firmware.
* **`--json`** on any command gives machine-readable output. Errors go to stderr, with exit
  code 1 (2 for a wrong command line).
* **Where it is:** on a Mac it's inside the app (`BMC Studio.app/Contents/MacOS/bmcstudio`); link it
  onto your PATH with
  `sudo ln -s "/Applications/BMC Studio.app/Contents/MacOS/bmcstudio" /usr/local/bin/bmcstudio`.
  On Windows it's `bmcstudio.exe` next to the app; Linux's `install.sh` puts it in `~/.local/bin`.

## Supported boards

| Board family | What works |
|---|---|
| Supermicro X11 (tested on X11SSL-F, BMC 01.13 → 01.82) | Everything on this page, including the firmware update and the console on 01.82 |
| Supermicro X9, X10, X12 | IPMI pages, web settings and the console; firmware layouts recognised |
| Other IPMI 2.0 boards | Sign-in, sensors, event log, FRU, users, LAN settings, power, serial-over-LAN |

Only one real board has been tested so far. Reports from other boards are very welcome.

### Do I need IPMIView?

No. BMC Studio works on its own. The one exception is the **remote console of some older
Supermicro firmware**: it is encrypted and accepts only the client certificate that ships with
Supermicro's IPMIView. Everything else (power, sensors, event log, settings, firmware updates)
never needs it, and newer firmware such as X11 BMC 01.8x doesn't either, because BMC Studio
uses the board's HTML5 route.

If a board does ask for it, the console says so and offers **Choose IPMIView folder…**. Pick an
IPMIView 2.25 or later folder (or `IPMIView.app`) once and BMC Studio keeps a copy of the
certificate. IPMIView is a [free download from Supermicro](https://www.supermicro.com/en/solutions/management-software/ipmi-utilities).
BMC Studio doesn't include the certificate itself, because it is Supermicro's file.

## Install

**[Download the latest release](https://github.com/NikosBikas/bmc-studio/releases/latest)** for
macOS, Windows or Linux.

### macOS

`BMC-Studio-<version>-macOS.dmg` is one universal app for Apple Silicon and Intel Macs, macOS 12
or later.

1. Open `BMC-Studio-<version>-macOS.dmg` and drag **BMC Studio** to **Applications**.
2. The app isn't notarized by Apple yet, so the first time you open it macOS says it can't check
   it. Click **Done**, then open **System Settings → Privacy & Security**, scroll down and click
   **Open Anyway** next to BMC Studio. You only do this once.

   Or, in Terminal: `xattr -dr com.apple.quarantine "/Applications/BMC Studio.app"`
3. Click **+** to add a board by its BMC address, or let **Discover** find the BMCs on your
   network, then sign in with the BMC user and password.

The four sample boards in the sidebar show every page without hardware; delete them whenever you
like. Settings live in `~/Library/Application Support/BMC Studio`, and saved passwords in your
Keychain. Each download's SHA-256 is published next to it on the release page (`.sha256` or `SHA256SUMS.txt`).

### Windows

Download `BMC-Studio-<version>-Windows-x64-Setup.exe` and run it. It installs for your user
without administrator rights (or for everyone, if you choose), adds BMC Studio to the Start menu,
and can put the `bmcstudio` command-line tool on your PATH. Uninstall it from **Settings → Apps**;
your saved systems and settings are kept.

Prefer no installer, for example on a server? `BMC-Studio-<version>-Windows-x64-Portable.zip`
holds the same programs: unzip it anywhere and open **BMC Studio.exe**. (`bmcstudio.exe` next to
it is the command-line tool.)

The app isn't signed, so Windows SmartScreen may warn the first time: click **More info → Run
anyway**. Settings live in `%APPDATA%\BMC Studio`.

### Linux

Download `BMC-Studio-<version>-Linux-x86_64.tar.gz` (built on Ubuntu 22.04; needs GTK 3), then:

```sh
tar xzf BMC-Studio-*-Linux-x86_64.tar.gz
cd BMC-Studio-*-Linux-x86_64
./install.sh        # into ~/.local/bin, with an app menu entry
```

Or just run `./bmc-studio` from the folder. Settings live in `~/.config/bmc-studio`.

On Windows and Linux, saved passwords are kept in a file in the settings folder that only your
user can read (the macOS version uses the Keychain). Both builds are new and less tested than the
Mac version.

### From source

To build and install from source instead: `sh tools/install-mac.sh`. To build the release DMG:
`sh tools/package-mac.sh`.

## Build from source

You need a recent stable [Rust](https://rustup.rs) toolchain.

```sh
cargo build --release          # target/release/bmc-studio and target/release/bmcstudio
cargo run --release            # open the window
cargo test --release           # 173 tests, with simulated boards on loopback sockets
```

No server at hand? [`lab/`](lab/README.md) runs real Debian servers behind simulated
Supermicro BMCs, on a Mac (`sh lab/mac/start.sh`) or in Docker. Power, the remote
console, Serial-over-LAN and the web pages all work against them, and you can install
software inside.

Useful switches while developing:

```sh
cargo run -- --page sensors --screenshot shot.png   # draw a page and save it as a PNG
IPMI_DARK=1 cargo run -- --screenshot dark.png      # the same in dark mode
IPMI_DEMO=1 cargo run                               # add four sample boards to try the app with
cargo run -- --kvm 192.0.2.10:5900                  # open a console at start
```

## Safety

BMC Studio talks to hardware that can switch servers off, so it errs on the side of asking:

* Power, reset, factory defaults, configuration restore and firmware updates all ask first.
* While BMC firmware is being written, every page refuses power, reset and settings changes and
  shows a warning, so the write can't be interrupted by mistake.
* The remote console never sends the board's two-byte power command, and no input byte can be
  read as one.
* The firmware page checks the image's header and the board's own version check before anything
  is written.

## How it works

* **IPMI 2.0 / RMCP+** over UDP 623, with RAKP, HMAC-SHA1 and AES-CBC-128
  (`src/ipmi.rs`, `src/ipmi_cmds.rs`).
* **The board's web interface** for settings, firmware and maintenance, including the CSRF token
  that newer firmware requires (`src/web.rs`, `src/webconfig.rs`, `src/webpages.rs`,
  `src/fwupdate.rs`).
* **Remote console** clients and video decoders (`src/vnc.rs`, `src/aten.rs`, `src/ast2100.rs`,
  `src/ivtp.rs`, `src/avica.rs`, `src/tls.rs`).
* **UI** in [egui](https://github.com/emilk/egui) through eframe.

[`docs/REFERENCE.md`](docs/REFERENCE.md) describes every page in detail.

## License

BMC Studio is free and open source under the [MIT License](LICENSE). Use it, change it and share
it, also commercially; just keep the copyright notice and the license text in your copies.

Unless you say otherwise, any contribution you submit is licensed the same way, without any
additional terms.

## Credits

Made by **Nikolaos Bikas** · [The Creators Digital Agency](https://thecreators.gr).

## Not affiliated

BMC Studio is an independent project. It is not made, endorsed or supported by Super Micro
Computer, Inc., ATEN or ASPEED. Supermicro, IPMIView and other names are trademarks of their
owners and are used only to describe compatibility. BMC Studio does not include any vendor
software or certificates. The few older boards whose console needs IPMIView's client certificate
use the one from your own IPMIView copy (see [Do I need IPMIView?](#do-i-need-ipmiview)).

Feature icons are from [Font Awesome Free](https://fontawesome.com) (CC BY 4.0).
