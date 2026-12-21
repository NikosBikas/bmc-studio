# BMC Studio: reference notes

A cross-platform BMC / IPMI-over-LAN management window, rebuilt in Rust with
eframe/egui from the Java IPMIView desktop application.

## Run

```
cargo run              # opens the window
cargo run -- --screenshot shot.png   # draws 120 frames, saves a PNG, exits (no focus taken)
```

Build with `cargo build --release`; the binary is `target/release/bmc-studio`.

## What it does

* Left column: system list with a filter box, group list with member counts, and a
  toolbar (new system, save configuration, discover, group management, close session,
  help, about).
* One tab per opened system, each with the nine pages of the original along the bottom:
  * **Login** – system name / IP / description, login ID and password (16 and 20 character
    limits), "save ID and Password", "use SMC RAKP", Login / Logout, CONNECTED state and
    privilege.
  * **Event Log** – Get / Refresh / Save (writes a CSV next to the program) / Delete,
    Health vs Maintenance events, SEL information block, All / From-To / Last N filter,
    severity-coloured table.
  * **Sensors** – graphic view (fan, voltage and temperature gauges swept 270 degrees from
    -45 degrees, PSU table with PMBus/FRU/BBP tabs) or text view; refresh interval
    10-120 s default 60, "Refresh Now", "Save Layout", hide inactive, show history.
  * **IPMI Device** – UID blink toggle, fan speed mode, next boot device, the seven power
    actions with their confirmation prompts, and the device information block.
  * **BMC Setting** – Network (IPv4/IPv6/general, RMCP port 623), SNMP community and trap
    receivers, SMC RAKP, date and time.
  * **Users** – user table with privilege and the network / SOL marks, add-user and
    advanced lockout settings; FRU sub-page with chassis, board and product data.
  * **Text Console** – serial-over-LAN terminal with baud rate (9600-115200), encoding,
    RMCP+ encryption and power status.
  * **KVM Console** – a real remote console. The board's screen is streamed over
    RFB (VNC, TCP 5900) into the window: host/port/password, launch and disconnect,
    toolbar (refresh, stop, full screen, PNG capture, zoom in/out, Ctrl+Alt+Del, fit),
    mouse and keyboard forwarded to the board, monitor-only mode and scaling
    (10-300 %). "Supermicro iKVM" (default) speaks the board's own ATEN login with
    the IPMI user and password and decodes its AST2100 video; on boards that wrap
    the console in TLS it takes a temporary console login from the board's web
    page and tunnels the connection (Encryption Auto/Off/On; the client
    certificate is read from an installed IPMIView, never bundled). "Standard VNC"
    uses VNC password authentication with Raw/CopyRect; "BMC web page" opens the
    vendor's HTML5 viewer. "Supermicro iKVM (IVTP)" speaks the protocol of the
    viewer that ships in this app folder — the board's own console on TCP 7578,
    with its IVTP packets and the AVICA picture codec (`src/ivtp.rs`,
    `src/avica.rs`); it takes the 16-character session token itself over IPMI
    (netfn 0xC0, command 0x70, byte 0x48) unless you type one in.
    `--kvm host:port` (with `IPMI_KVM_USER`, `IPMI_KVM_PASSWORD`) opens the
    RFB console at start-up, and `--ivtp host:port` (with `IPMI_KVM_TOKEN`, or
    a user and password) opens the board's own one; `src/vnc.rs`, `src/ivtp.rs`
    and `src/avica.rs` have tests that run pretend boards on a loopback socket.
  * **Virtual Media** – status, virtual CD-ROM share host / path / credentials with
    mount and unmount, floppy upload, drive redirection.
* Group Management: query sensor, event, power and configuration data across several
  systems in one table.
* Discover IPMI Device: a real sweep that sends the RMCP/ASF presence ping and the
  session-less "Get Channel Authentication Capabilities" request to UDP port 623.

## Data and limits

The four systems that ship with the app are samples: their BMC data lives in the
program, so every page can be explored without hardware (their status bar says
"demo data"). Login on them accepts `ADMIN` / `ADMIN`.

Systems you add by hand are treated as real hosts. Logging in to one opens an
IPMI 2.0 session over UDP 623 — the four RAKP messages with HMAC-SHA1 (cipher
suite 3 by default) and AES-CBC-128 payloads — and the pages then read the
board: Get Device ID and chassis status on login, the SDR repository and sensor
readings on "Refresh Now", SEL records and their info block, FRU, users, LAN
parameters, UID and the seven power actions. The session layer is written from
the original's packet code (`src/ipmi.rs`, `src/ipmi_cmds.rs`) and tested
against a simulated board on a loopback socket; it has not been run against real
hardware yet, and the xRC4 cipher suites are refused. The login attempt runs on
a worker, so the window keeps drawing while the board answers.

The KVM page connects to the board's console socket itself with an RFB client
(`src/vnc.rs`): real framebuffer, real mouse and keyboard, Ctrl+Alt+Del,
monitor-only mode, scaling and PNG capture. Supermicro boards are spoken to in
their ATEN dialect (`src/aten.rs`) and the AST2100 video is decoded
(`src/ast2100.rs`); TLS-wrapped consoles go through `src/tls.rs`, and pointer
events are AES-encrypted when the board asks for it. Older boards' video is
decoded too: Hermon (X8/X9), Yarkon and Pilot3 (`src/hermon.rs`,
`src/yarkon.rs`, `src/pilot3.rs`). Not done yet: AST JPEG (0x58), checking the
board's certificate, and a test on real hardware. Discovery and the protocol packets
are covered by unit tests (`cargo test`), as are the session handshake, the SDR
and FRU parsers and the RFB paths.

## Mechanics taken from the original

`src/mechanics.rs` holds every number and formula the app follows for compatibility.

* Sensor readings are computed with the original's SDR calibration
  (`(M * raw + B * 10^Bexp) * 10^Rexp`, then its linearisation switch) — a refresh
  moves the raw count, not the displayed float; hovering a gauge shows the record.
* Event log rows are decoded from real 16-byte SEL records (`SELRecord.fromRaw`
  layout), including the little-endian id and timestamp and the direction bit.
* The Login page prints the cipher suite the original defaults to (id 3, from
  `CipherSuite.CIPHER_SUITES`), the 20-byte default KG, the payload-type flags and the
  shipped timeout/retry values.
* Virtual media follows `libSharedLibrary64.jnilib`: the Upload and Connect ISO buttons
  open the file you name and read it with the original's own readers — the ISO volume
  space size at 0x8050 (2048-byte blocks) or the two sector counters at 0x1c6 — and
  refuse a floppy image over 0x168000 bytes, printing the same numbers the native code
  works with (request paths, `Content-Length = size + 164`, RC4-protected packets).

