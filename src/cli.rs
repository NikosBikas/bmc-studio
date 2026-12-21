//! `bmcstudio`: BMC Studio from the command line.
//!
//! Uses the same IPMI and web code as the app, the boards saved in it and
//! the passwords in its Keychain entries (or a file only the user can read
//! on Windows and Linux). Risky commands ask first unless `--yes` is given.

#![allow(dead_code)]

mod event_text;
mod ipmi;
mod ipmi_cmds;
mod mechanics;
mod model;
mod readings;
mod store;
mod tls;
mod web;
mod websettings;

use std::collections::{BTreeMap, HashMap};
use std::io::{IsTerminal, Write};
use std::time::Duration;

const VERSION: &str = env!("CARGO_PKG_VERSION");

const HELP: &str = "bmcstudio - BMC Studio from the command line

USAGE
  bmcstudio <board> <command> [options]
  bmcstudio all <command> [options]       run on every saved board
  bmcstudio list                          the boards saved in BMC Studio
  bmcstudio login <host> [--user NAME]    check a sign-in and save it

<board> is a saved board's name or address, or any BMC address.

COMMANDS
  info                                    model, firmware, power, network
  power [status|on|off|soft|reset|cycle]  power state, or change it
  identify [on|off|SECONDS]               blink the chassis ID light
  sensors [--all]                         readings (--all: also inactive)
  events [--last N] | events clear        the system event log
  fan [standard|full|optimal|heavyio|pue2|pue3]
                                          fan mode, or change it
  boot <none|pxe|disk|cdrom|bios|diag|usb|legacy-pxe>
                                          boot device for the next start
  users                                   BMC user accounts
  lan | lan set ip=.. mask=.. gateway=.. dhcp=on|off vlan=off|ID
  bmc-reset                               restart the BMC (not the server)
  web sections                            BMC web settings sections
  web get <section> [--show-secrets]
  web set <section> key=value ...
  config backup <file.bin>                save all BMC settings to a file
  config restore <file.bin>               load them back (BMC restarts)

OPTIONS
  --user NAME          BMC user (default: the saved one, else ADMIN)
  --password-env VAR   read the password from this environment variable
                       (BMCSTUDIO_PASSWORD is used when set)
  --json               machine-readable output
  -y, --yes            don't ask before risky commands
  --timeout SECONDS    wait this long for each answer (default 4)
  -h, --help           this help
  -V, --version        the version

Passwords come from --password-env, BMCSTUDIO_PASSWORD, the password BMC
Studio saved for the board, or a prompt; never from the command line.

EXAMPLES
  bmcstudio 192.168.20.197 power status
  bmcstudio rack-1 sensors --json
  bmcstudio all power status
  bmcstudio rack-1 web set syslog enabled=on server=10.0.0.5
";

// ------------------------------------------------------------------ output

/// A JSON value, written by hand (the tool has no serde).
#[derive(Clone)]
enum J {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<J>),
    Obj(Vec<(String, J)>),
}

fn s(v: impl Into<String>) -> J {
    J::Str(v.into())
}

fn obj(kv: Vec<(&str, J)>) -> J {
    J::Obj(kv.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

impl J {
    fn write(&self, out: &mut String) {
        match self {
            J::Null => out.push_str("null"),
            J::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            J::Num(n) if n.is_finite() => out.push_str(&format!("{n}")),
            J::Num(_) => out.push_str("null"),
            J::Str(v) => {
                out.push('"');
                for c in v.chars() {
                    match c {
                        '"' => out.push_str("\\\""),
                        '\\' => out.push_str("\\\\"),
                        '\n' => out.push_str("\\n"),
                        '\r' => out.push_str("\\r"),
                        '\t' => out.push_str("\\t"),
                        c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
                        c => out.push(c),
                    }
                }
                out.push('"');
            }
            J::Arr(a) => {
                out.push('[');
                for (i, v) in a.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    v.write(out);
                }
                out.push(']');
            }
            J::Obj(o) => {
                out.push('{');
                for (i, (k, v)) in o.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    J::Str(k.clone()).write(out);
                    out.push(':');
                    v.write(out);
                }
                out.push('}');
            }
        }
    }
    fn text(&self) -> String {
        let mut o = String::new();
        self.write(&mut o);
        o
    }
}

/// What a command produced: text for people, JSON for scripts.
struct Out {
    text: String,
    json: J,
}

fn out(text: impl Into<String>, json: J) -> Out {
    Out { text: text.into(), json }
}

/// Lines of columns, padded to line up.
fn table(header: &[&str], rows: &[Vec<String>]) -> String {
    let mut width: Vec<usize> = header.iter().map(|h| h.chars().count()).collect();
    for r in rows {
        for (i, c) in r.iter().enumerate() {
            if i < width.len() {
                width[i] = width[i].max(c.chars().count());
            }
        }
    }
    let line = |cells: Vec<String>| {
        let n = cells.len();
        cells
            .into_iter()
            .enumerate()
            .map(|(i, c)| if i + 1 == n { c } else { format!("{c:<w$}", w = width[i]) })
            .collect::<Vec<_>>()
            .join("  ")
            .trim_end()
            .to_string()
    };
    let mut t = line(header.iter().map(|h| h.to_string()).collect());
    for r in rows {
        t.push('\n');
        t.push_str(&line(r.clone()));
    }
    t
}

fn pairs(rows: &[(&str, String)]) -> String {
    let w = rows.iter().map(|(k, _)| k.chars().count()).max().unwrap_or(0);
    rows.iter().map(|(k, v)| format!("{k:<w$}  {v}")).collect::<Vec<_>>().join("\n")
}

// ------------------------------------------------------------------ options

#[derive(Clone, Default)]
struct Opts {
    user: Option<String>,
    password_env: Option<String>,
    json: bool,
    yes: bool,
    all: bool,
    show_secrets: bool,
    last: Option<usize>,
    timeout: u64,
}

struct Usage(String);

fn parse(args: &[String]) -> Result<(Opts, Vec<String>), Usage> {
    let mut o = Opts { timeout: mechanics::DEFAULT_TIMEOUT_S as u64, ..Default::default() };
    let mut rest = Vec::new();
    let mut i = 0;
    let value = |i: &mut usize, name: &str| -> Result<String, Usage> {
        *i += 1;
        args.get(*i).cloned().ok_or_else(|| Usage(format!("{name} needs a value")))
    };
    while i < args.len() {
        let a = args[i].as_str();
        match a {
            "--user" | "-u" => o.user = Some(value(&mut i, a)?),
            "--password-env" => o.password_env = Some(value(&mut i, a)?),
            "--password" | "-p" => {
                return Err(Usage("passwords are not taken on the command line (other users can see them); use --password-env VAR or the saved password".into()))
            }
            "--json" => o.json = true,
            "-y" | "--yes" => o.yes = true,
            "--all" => o.all = true,
            "--show-secrets" => o.show_secrets = true,
            "--last" | "-n" => o.last = Some(value(&mut i, a)?.parse().map_err(|_| Usage("--last needs a number".into()))?),
            "--timeout" => o.timeout = value(&mut i, a)?.parse().map_err(|_| Usage("--timeout needs a number of seconds".into()))?,
            _ if a.starts_with("--") => return Err(Usage(format!("unknown option {a}"))),
            _ => rest.push(a.to_string()),
        }
        i += 1;
    }
    Ok((o, rest))
}

// ------------------------------------------------------------------ boards

#[derive(Clone)]
struct Board {
    name: String,
    host: String,
    user: String,
}

impl Board {
    /// "rack-1 (10.0.0.5)", or just the address when it has no other name.
    fn label(&self) -> String {
        if self.name == self.host { self.host.clone() } else { format!("{} ({})", self.name, self.host) }
    }
}

fn resolve(target: &str, o: &Opts) -> Board {
    let saved = store::load();
    let found = saved
        .iter()
        .find(|b| b.name.eq_ignore_ascii_case(target))
        .or_else(|| saved.iter().find(|b| b.ip.eq_ignore_ascii_case(target)));
    match found {
        Some(b) => Board {
            name: b.name.clone(),
            host: b.ip.clone(),
            user: o.user.clone().unwrap_or_else(|| if b.user.is_empty() { "ADMIN".into() } else { b.user.clone() }),
        },
        None => Board { name: target.into(), host: target.into(), user: o.user.clone().unwrap_or_else(|| "ADMIN".into()) },
    }
}

fn password(b: &Board, o: &Opts) -> Result<String, String> {
    if let Some(var) = &o.password_env {
        return std::env::var(var).map_err(|_| format!("the environment variable {var} is not set"));
    }
    if let Ok(p) = std::env::var("BMCSTUDIO_PASSWORD") {
        return Ok(p);
    }
    if let Some(p) = store::load_password(&b.host, &b.user) {
        return Ok(p);
    }
    if std::io::stdin().is_terminal() {
        return rpassword::prompt_password(format!("Password for {}@{}: ", b.user, b.host)).map_err(|e| e.to_string());
    }
    Err(format!(
        "no password for {}@{}: save it with `bmcstudio login {}`, or use --password-env VAR",
        b.user, b.host, b.host
    ))
}

/// Asks before a risky command, unless `--yes`.
fn confirm(question: &str, o: &Opts) -> Result<(), String> {
    if o.yes {
        return Ok(());
    }
    if !std::io::stdin().is_terminal() {
        return Err(format!("{question} Add --yes to confirm."));
    }
    eprint!("{question} [y/N] ");
    let _ = std::io::stderr().flush();
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).map_err(|e| e.to_string())?;
    if matches!(line.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
        Ok(())
    } else {
        Err("cancelled".into())
    }
}

/// A board's IPMI and web sessions, opened when first needed.
struct Conn {
    board: Board,
    password: String,
    timeout: Duration,
    ipmi: Option<ipmi::Client>,
    web: Option<web::Web>,
}

impl Conn {
    fn new(board: Board, o: &Opts) -> Result<Conn, String> {
        let password = password(&board, o)?;
        Ok(Conn { board, password, timeout: Duration::from_secs(o.timeout.max(1)), ipmi: None, web: None })
    }
    fn ipmi(&mut self) -> Result<&mut ipmi::Client, String> {
        if self.ipmi.is_none() {
            let c = ipmi::Client::open(
                &self.board.host,
                &self.board.user,
                &self.password,
                mechanics::DEFAULT_CIPHER_SUITE,
                self.timeout,
                mechanics::DEFAULT_RETRY,
            )?;
            self.ipmi = Some(c);
        }
        Ok(self.ipmi.as_mut().unwrap())
    }
    fn web(&mut self) -> Result<&web::Web, String> {
        if self.web.is_none() {
            let w = web::Web::new(&self.board.host, &self.board.user, &self.password)?;
            w.login().map_err(|e| format!("web sign-in: {e}"))?;
            self.web = Some(w);
        }
        Ok(self.web.as_ref().unwrap())
    }
    /// Refuses while the board writes firmware. A board without a web
    /// interface can't say, so it is let through.
    fn not_flashing(&mut self) -> Result<(), String> {
        match self.web() {
            Ok(w) => match websettings::not_upgrading(w) {
                Err(e) if e.contains("updating its firmware") => Err(e),
                _ => Ok(()),
            },
            Err(_) => Ok(()),
        }
    }
    fn close(&mut self) {
        if let Some(c) = self.ipmi.as_mut() {
            c.close();
        }
        if let Some(w) = self.web.as_ref() {
            w.logout();
        }
    }
}

// ------------------------------------------------------------------ commands

fn need<'a>(args: &'a [String], i: usize, what: &str) -> Result<&'a str, String> {
    args.get(i).map(String::as_str).ok_or_else(|| format!("missing {what}"))
}

fn key_values(args: &[String]) -> Result<BTreeMap<String, String>, String> {
    args.iter()
        .map(|a| {
            a.split_once('=')
                .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.to_string()))
                .ok_or_else(|| format!("'{a}' should be key=value"))
        })
        .collect()
}

fn power_state(c: &mut ipmi::Client) -> Result<bool, String> {
    Ok(ipmi_cmds::get_chassis_status(c)?.powered)
}

fn run(conn: &mut Conn, args: &[String], o: &Opts) -> Result<Out, String> {
    let cmd = need(args, 0, "command (see bmcstudio --help)")?;
    let host = conn.board.host.clone();
    match cmd {
        "info" => {
            let c = conn.ipmi()?;
            let d = ipmi_cmds::get_device_id(c)?;
            let ch = ipmi_cmds::get_chassis_status(c)?;
            let fru = ipmi_cmds::read_fru(c).ok();
            let lan = ipmi_cmds::lan_info(c, 1).ok();
            let model = fru.as_ref().map(|f| if f.board_product.trim().is_empty() { f.product_name.trim().to_string() } else { f.board_product.trim().to_string() }).unwrap_or_default();
            let serial = fru.as_ref().map(|f| f.board_serial.trim().to_string()).unwrap_or_default();
            let fw = format!("{}.{:02}", d.firmware_major, d.firmware_minor);
            let ipmi_v = format!("{}.{}", d.ipmi_major, d.ipmi_minor);
            let power = if ch.powered { "on" } else { "off" };
            let mut rows = vec![("Board", model.clone()), ("Serial", serial.clone()), ("BMC firmware", fw.clone()), ("IPMI", ipmi_v.clone()), ("Power", power.to_string())];
            if let Some(l) = &lan {
                rows.push(("BMC address", format!("{}{}", l.ip, if l.dhcp { " (DHCP)" } else { "" })));
                rows.push(("BMC MAC", l.mac.clone()));
            }
            let json = obj(vec![
                ("board", s(model)),
                ("serial", s(serial)),
                ("bmc_firmware", s(fw)),
                ("ipmi", s(ipmi_v)),
                ("power", s(power)),
                ("bmc_ip", lan.as_ref().map(|l| s(l.ip.clone())).unwrap_or(J::Null)),
                ("bmc_mac", lan.as_ref().map(|l| s(l.mac.clone())).unwrap_or(J::Null)),
                ("dhcp", lan.as_ref().map(|l| J::Bool(l.dhcp)).unwrap_or(J::Null)),
            ]);
            Ok(out(pairs(&rows), json))
        }
        "power" => {
            let action = args.get(1).map(String::as_str).unwrap_or("status");
            let (code, verb, want_on) = match action {
                "status" => {
                    let on = power_state(conn.ipmi()?)?;
                    let t = if on { "on" } else { "off" };
                    return Ok(out(t, obj(vec![("power", s(t))])));
                }
                "on" | "up" => (ipmi_cmds::POWER_UP, "power on", true),
                "off" | "down" => (ipmi_cmds::POWER_DOWN, "power off (immediately, like pulling the plug)", false),
                "soft" | "shutdown" => (ipmi_cmds::SOFT_SHUTDOWN, "shut down gracefully (asks the operating system)", false),
                "reset" => (ipmi_cmds::HARD_RESET, "reset", true),
                "cycle" => (ipmi_cmds::POWER_CYCLE, "power cycle", true),
                other => return Err(format!("power {other}? use status, on, off, soft, reset or cycle")),
            };
            if action != "on" && action != "up" {
                confirm(&format!("{verb} {}?", conn.board.label()), o)?;
            }
            conn.not_flashing()?;
            let c = conn.ipmi()?;
            store::log(&format!("{host} chassis control: {verb} (code {code}) sent from the command line"));
            ipmi_cmds::chassis_control(c, code)?;
            let mut now = None;
            for _ in 0..8 {
                std::thread::sleep(Duration::from_secs(1));
                if let Ok(on) = power_state(c) {
                    now = Some(on);
                    if on == want_on {
                        break;
                    }
                }
            }
            let state = now.map(|on| if on { "on" } else { "off" }).unwrap_or("unknown");
            Ok(out(format!("{verb}: sent. Power is now {state}."), obj(vec![("sent", s(action)), ("power", s(state))])))
        }
        "identify" => {
            let secs: u8 = match args.get(1).map(String::as_str).unwrap_or("on") {
                "on" => 15,
                "off" => 0,
                n => n.parse().map_err(|_| "identify on, off or a number of seconds (up to 255)".to_string())?,
            };
            ipmi_cmds::chassis_identify(conn.ipmi()?, secs)?;
            let t = if secs == 0 { "ID light off".to_string() } else { format!("ID light blinking for {secs} s") };
            Ok(out(t, obj(vec![("identify_seconds", J::Num(secs as f64))])))
        }
        "sensors" => {
            let list = readings::sensors_from(conn.ipmi()?)?;
            let unit = |k: model::Kind| match k {
                model::Kind::Temp => "C",
                model::Kind::Voltage => "V",
                model::Kind::Fan => "RPM",
                model::Kind::Current => "A",
                model::Kind::Power => "W",
                _ => "",
            };
            let shown: Vec<&model::Sensor> = list.iter().filter(|x| o.all || !x.na).collect();
            let rows: Vec<Vec<String>> = shown
                .iter()
                .map(|x| {
                    let v = if x.na { "N/A".to_string() } else { format!("{} {}", trim_num(x.reading), unit(x.kind)).trim().to_string() };
                    vec![x.name.clone(), v, x.status().text().to_string()]
                })
                .collect();
            let json = J::Arr(
                shown
                    .iter()
                    .map(|x| {
                        obj(vec![
                            ("name", s(x.name.clone())),
                            ("value", if x.na { J::Null } else { J::Num(round(x.reading)) }),
                            ("unit", s(unit(x.kind))),
                            ("status", s(x.status().text())),
                            ("low_critical", x.low_crit.map(|v| J::Num(round(v))).unwrap_or(J::Null)),
                            ("high_critical", x.high_crit.map(|v| J::Num(round(v))).unwrap_or(J::Null)),
                        ])
                    })
                    .collect(),
            );
            Ok(out(table(&["SENSOR", "READING", "STATUS"], &rows), json))
        }
        "events" => {
            if args.get(1).map(String::as_str) == Some("clear") {
                confirm(&format!("Clear the whole event log of {}?", conn.board.label()), o)?;
                ipmi_cmds::clear_sel(conn.ipmi()?)?;
                return Ok(out("Event log cleared.", obj(vec![("cleared", J::Bool(true))])));
            }
            let (_, rows) = readings::events(conn.ipmi()?, HashMap::new())?;
            let n = o.last.unwrap_or(20);
            let tail = &rows[rows.len().saturating_sub(n)..];
            let t: Vec<Vec<String>> = tail.iter().map(|e| vec![e.id.to_string(), e.time.clone(), e.severity.text().to_string(), e.desc.clone()]).collect();
            let json = J::Arr(
                tail.iter()
                    .map(|e| obj(vec![("id", J::Num(e.id as f64)), ("time", s(e.time.clone())), ("severity", s(e.severity.text())), ("type", s(e.sensor_type.clone())), ("description", s(e.desc.clone()))]))
                    .collect(),
            );
            let text = if t.is_empty() { "The event log is empty.".to_string() } else { table(&["ID", "TIME", "SEVERITY", "EVENT"], &t) };
            Ok(out(text, json))
        }
        "fan" => {
            let names = ["standard", "full", "heavyio", "optimal", "pue2", "pue3"];
            match args.get(1) {
                None => {
                    let code = ipmi_cmds::get_fan_mode(conn.ipmi()?)?;
                    let i = model::FAN_MODE_CODES.iter().position(|m| *m == Some(code));
                    let name = i.map(|i| names.get(i).copied().unwrap_or(model::FAN_MODES[i])).unwrap_or("unknown");
                    Ok(out(name, obj(vec![("fan_mode", s(name)), ("code", J::Num(code as f64))])))
                }
                Some(want) => {
                    let i = names.iter().position(|n| n.eq_ignore_ascii_case(want)).ok_or_else(|| format!("fan mode is one of: {}", names.join(", ")))?;
                    let code = model::FAN_MODE_CODES[i].ok_or("no known code for this mode")?;
                    store::log(&format!("{host} fan mode set to {} from the command line", model::FAN_MODES[i]));
                    ipmi_cmds::set_fan_mode(conn.ipmi()?, code)?;
                    Ok(out(format!("Fan mode set to {}.", names[i]), obj(vec![("fan_mode", s(names[i]))])))
                }
            }
        }
        "boot" => {
            let names = ["none", "pxe", "disk", "cdrom", "bios", "diag", "usb", "legacy-pxe"];
            let want = need(args, 1, &format!("boot device: {}", names.join(", ")))?;
            let i = names.iter().position(|n| n.eq_ignore_ascii_case(want)).ok_or_else(|| format!("boot device is one of: {}", names.join(", ")))?;
            ipmi_cmds::set_boot_flags(conn.ipmi()?, i as u8 & 0x0f)?;
            Ok(out(format!("Next boot: {} (once).", model::BOOT_OPTIONS[i]), obj(vec![("boot", s(names[i]))])))
        }
        "users" => {
            let list = ipmi_cmds::users(conn.ipmi()?, 1)?;
            let list: Vec<_> = list.into_iter().filter(|u| !u.name.is_empty()).collect();
            let rows: Vec<Vec<String>> = list
                .iter()
                .map(|u| vec![u.id.to_string(), u.name.clone(), mechanics::privilege_name(u.privilege).to_string(), if u.enabled { "yes" } else { "no" }.into()])
                .collect();
            let json = J::Arr(
                list.iter()
                    .map(|u| obj(vec![("id", J::Num(u.id as f64)), ("name", s(u.name.clone())), ("privilege", s(mechanics::privilege_name(u.privilege))), ("enabled", J::Bool(u.enabled))]))
                    .collect(),
            );
            Ok(out(table(&["ID", "NAME", "PRIVILEGE", "ENABLED"], &rows), json))
        }
        "lan" => {
            let now = ipmi_cmds::lan_info(conn.ipmi()?, 1)?;
            let show = |l: &ipmi_cmds::LanInfo| {
                let vlan = l.vlan.map(|v| v.to_string()).unwrap_or_else(|| "off".into());
                (
                    pairs(&[("IP address", l.ip.clone()), ("Subnet mask", l.mask.clone()), ("Gateway", l.gateway.clone()), ("MAC", l.mac.clone()), ("DHCP", if l.dhcp { "on" } else { "off" }.into()), ("VLAN", vlan.clone())]),
                    obj(vec![("ip", s(l.ip.clone())), ("mask", s(l.mask.clone())), ("gateway", s(l.gateway.clone())), ("mac", s(l.mac.clone())), ("dhcp", J::Bool(l.dhcp)), ("vlan", l.vlan.map(|v| J::Num(v as f64)).unwrap_or(J::Null))]),
                )
            };
            if args.get(1).map(String::as_str) != Some("set") {
                let (t, j) = show(&now);
                return Ok(out(t, j));
            }
            let kv = key_values(&args[2..])?;
            if kv.is_empty() {
                return Err("lan set needs ip=, mask=, gateway=, dhcp= or vlan=".into());
            }
            let mut want = now.clone();
            for (k, v) in &kv {
                match k.as_str() {
                    "ip" | "mask" | "gateway" if !websettings::is_ipv4(v) => return Err(format!("{k} must be an IPv4 address")),
                    "ip" => want.ip = v.clone(),
                    "mask" => want.mask = v.clone(),
                    "gateway" => want.gateway = v.clone(),
                    "dhcp" => want.dhcp = websettings::yes(v)?,
                    "vlan" => want.vlan = if websettings::yes(v) == Ok(false) { None } else { Some(v.parse::<u16>().ok().filter(|n| (1..=4094).contains(n)).ok_or("vlan is off or 1 to 4094")?) },
                    _ => return Err(format!("lan has no setting '{k}'; it has ip, mask, gateway, dhcp, vlan")),
                }
            }
            confirm(&format!("Change the BMC network settings of {}? It may stop answering on this address.", conn.board.label()), o)?;
            conn.not_flashing()?;
            ipmi_cmds::set_lan_info(conn.ipmi()?, 1, &want)?;
            let moved = !want.dhcp && want.ip.trim() != host.trim();
            let (t, j) = show(&want);
            Ok(out(
                if moved { format!("Saved. The BMC now answers on {}.\n{t}", want.ip) } else { format!("Saved.\n{t}") },
                j,
            ))
        }
        "bmc-reset" => {
            confirm(&format!("Restart the BMC of {}? The server keeps running.", conn.board.label()), o)?;
            conn.not_flashing()?;
            store::log(&format!("{host} BMC cold reset sent from the command line"));
            ipmi_cmds::bmc_cold_reset(conn.ipmi()?)?;
            Ok(out("The BMC is restarting; it answers again in about a minute.", obj(vec![("bmc_reset", J::Bool(true))])))
        }
        "web" => web_cmd(conn, &args[1..], o),
        "config" => {
            let what = need(args, 1, "backup or restore")?;
            let file = need(args, 2, "file name")?;
            match what {
                "backup" => {
                    let data = websettings::backup(conn.web()?)?;
                    std::fs::write(file, &data).map_err(|e| format!("could not write {file}: {e}"))?;
                    Ok(out(format!("Saved {} bytes to {file}.", data.len()), obj(vec![("file", s(file)), ("bytes", J::Num(data.len() as f64))])))
                }
                "restore" => {
                    let data = std::fs::read(file).map_err(|e| format!("could not read {file}: {e}"))?;
                    confirm(&format!("Load the settings from {file} into {}? The BMC restarts and may come back on another address.", conn.board.label()), o)?;
                    let name = std::path::Path::new(file).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "config.bin".into());
                    websettings::restore(conn.web()?, &name, &data)?;
                    Ok(out("Configuration loaded. The BMC restarts; wait about a minute.", obj(vec![("restored", J::Bool(true))])))
                }
                other => Err(format!("config {other}? use backup or restore")),
            }
        }
        other => Err(format!("unknown command '{other}' (see bmcstudio --help)")),
    }
}

fn web_cmd(conn: &mut Conn, args: &[String], o: &Opts) -> Result<Out, String> {
    match args.first().map(String::as_str) {
        None | Some("sections") => {
            let rows: Vec<Vec<String>> = websettings::SECTIONS
                .iter()
                .map(|x| vec![x.name.to_string(), x.title.to_string(), if x.keys.is_empty() { "read only".into() } else { x.keys.join(" ") }])
                .collect();
            let json = J::Arr(websettings::SECTIONS.iter().map(|x| obj(vec![("name", s(x.name)), ("title", s(x.title)), ("keys", J::Arr(x.keys.iter().map(|k| s(*k)).collect()))])).collect());
            Ok(out(table(&["SECTION", "WHAT", "SET KEYS"], &rows), json))
        }
        Some("get") => {
            let name = need(args, 1, "section (see `web sections`)")?;
            let sec = websettings::section(name).ok_or_else(|| format!("no section '{name}' (see `web sections`)"))?;
            let x = conn.web()?.read(sec.read, "(0,0)")?;
            let f = websettings::fields(sec, &x);
            let shown = |k: &str, v: &str| if !o.show_secrets && !v.is_empty() && websettings::is_secret(k) { "********".to_string() } else { v.to_string() };
            let rows: Vec<Vec<String>> = f.iter().map(|(e, k, v)| vec![e.clone(), k.clone(), shown(k, v)]).collect();
            let mut grouped: Vec<(String, J)> = Vec::new();
            for (e, k, v) in &f {
                match grouped.iter_mut().find(|(n, _)| n == e) {
                    Some((_, J::Obj(m))) => m.push((k.clone(), s(shown(k, v)))),
                    _ => grouped.push((e.clone(), J::Obj(vec![(k.clone(), s(shown(k, v)))]))),
                }
            }
            let text = if rows.is_empty() { "The board sent nothing for this section.".into() } else { table(&["ELEMENT", "FIELD", "VALUE"], &rows) };
            Ok(out(text, J::Obj(grouped)))
        }
        Some("set") => {
            let name = need(args, 1, "section (see `web sections`)")?;
            let sec = websettings::section(name).ok_or_else(|| format!("no section '{name}' (see `web sections`)"))?;
            let changes = key_values(&args[2..])?;
            if changes.is_empty() {
                return Err(format!("nothing to change; '{}' takes: {}", sec.name, if sec.keys.is_empty() { "nothing (read only)".into() } else { sec.keys.join(", ") }));
            }
            // Unknown keys and read-only sections fail before signing in.
            if let Some(bad) = changes.keys().find(|k| !sec.keys.contains(&k.as_str())) {
                return Err(if sec.keys.is_empty() {
                    format!("'{}' can only be read from the command line; change it in the app", sec.name)
                } else {
                    format!("'{}' has no setting '{bad}'; it has: {}", sec.name, sec.keys.join(", "))
                });
            }
            let web = conn.web()?;
            let mut pages = BTreeMap::new();
            for p in websettings::pages_for(sec) {
                pages.insert(p, web.read(p, "(0,0)")?);
            }
            let (op, fields) = websettings::build(sec, &pages, &changes)?;
            if matches!(sec.name, "ldap" | "radius") && fields.first().map(|(_, v)| v == "on").unwrap_or(false) {
                if let Some(other) = websettings::other_directory(web, sec.name) {
                    return Err(format!("{other} sign-in is on; only one of LDAP, Active Directory and RADIUS can be on. Turn it off first."));
                }
            }
            websettings::not_upgrading(web)?;
            web.op(op, &fields)?;
            let names: Vec<&str> = changes.keys().map(String::as_str).collect();
            Ok(out(format!("Saved {} ({}).", sec.name, names.join(", ")), obj(vec![("saved", s(sec.name)), ("changed", J::Arr(names.iter().map(|k| s(*k)).collect()))])))
        }
        Some(other) => Err(format!("web {other}? use sections, get or set")),
    }
}

fn trim_num(v: f32) -> String {
    let r = round(v);
    if r.fract() == 0.0 { format!("{r:.0}") } else { format!("{r}") }
}

fn round(v: f32) -> f64 {
    (v as f64 * 100.0).round() / 100.0
}

// ------------------------------------------------------------------ main

fn list(o: &Opts) -> Out {
    let saved = store::load();
    let rows: Vec<Vec<String>> = saved.iter().map(|b| vec![b.name.clone(), b.ip.clone(), b.user.clone(), b.description.clone()]).collect();
    let json = J::Arr(saved.iter().map(|b| obj(vec![("name", s(b.name.clone())), ("host", s(b.ip.clone())), ("user", s(b.user.clone())), ("description", s(b.description.clone()))])).collect());
    let _ = o;
    let text = if rows.is_empty() { "No saved boards. Add one with: bmcstudio login <address>".into() } else { table(&["NAME", "ADDRESS", "USER", "DESCRIPTION"], &rows) };
    out(text, json)
}

fn login(host: &str, o: &Opts) -> Result<Out, String> {
    let b = resolve(host, o);
    if !std::io::stdin().is_terminal() && o.password_env.is_none() && std::env::var("BMCSTUDIO_PASSWORD").is_err() {
        return Err("login asks for the password; run it in a terminal or use --password-env VAR".into());
    }
    let pw = match (&o.password_env, std::env::var("BMCSTUDIO_PASSWORD")) {
        (Some(var), _) => std::env::var(var).map_err(|_| format!("the environment variable {var} is not set"))?,
        (None, Ok(p)) => p,
        _ => rpassword::prompt_password(format!("Password for {}@{}: ", b.user, b.host)).map_err(|e| e.to_string())?,
    };
    let mut c = ipmi::Client::open(&b.host, &b.user, &pw, mechanics::DEFAULT_CIPHER_SUITE, Duration::from_secs(o.timeout.max(1)), mechanics::DEFAULT_RETRY)?;
    let d = ipmi_cmds::get_device_id(&mut c);
    c.close();
    d?;
    store::save_password(&b.host, &b.user, &pw)?;
    let mut saved = store::load();
    let added = !saved.iter().any(|x| x.ip.eq_ignore_ascii_case(&b.host));
    if added {
        saved.push(store::Saved { name: b.host.clone(), ip: b.host.clone(), description: String::new(), user: b.user.clone() });
        store::save(&saved)?;
    }
    Ok(out(
        format!("Signed in to {} as {}. Password saved{}.", b.host, b.user, if added { "; board added to BMC Studio" } else { "" }),
        obj(vec![("host", s(b.host)), ("user", s(b.user)), ("added", J::Bool(added))]),
    ))
}

/// Commands that only read, so `all` runs them without asking.
fn read_only(cmd: &[String]) -> bool {
    let sub = cmd.get(1).map(String::as_str);
    match cmd[0].as_str() {
        "info" | "sensors" | "users" | "identify" => true,
        "power" => matches!(sub, None | Some("status")),
        "events" => sub != Some("clear"),
        "fan" => sub.is_none(),
        "lan" => sub != Some("set"),
        "web" => sub != Some("set"),
        _ => false,
    }
}

fn print(o: &Opts, r: &Out) {
    if o.json {
        println!("{}", r.json.text());
    } else if !r.text.is_empty() {
        println!("{}", r.text);
    }
}

fn main() {
    store::migrate_old_name();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help" || a == "help") {
        print!("{HELP}");
        return;
    }
    if args.iter().any(|a| a == "-V" || a == "--version") {
        println!("bmcstudio {VERSION}");
        return;
    }
    let (o, rest) = match parse(&args) {
        Ok(v) => v,
        Err(Usage(e)) => {
            eprintln!("bmcstudio: {e}");
            std::process::exit(2);
        }
    };
    let fail = |e: String| -> ! {
        eprintln!("bmcstudio: {e}");
        std::process::exit(1);
    };
    match rest[0].as_str() {
        "list" => print(&o, &list(&o)),
        "login" => match rest.get(1) {
            Some(h) => match login(h, &o) {
                Ok(r) => print(&o, &r),
                Err(e) => fail(e),
            },
            None => fail("login needs a board address".into()),
        },
        "all" => {
            let saved = store::load();
            if saved.is_empty() {
                fail("no saved boards".into());
            }
            let cmd = &rest[1..];
            if cmd.is_empty() {
                fail("all needs a command, e.g. bmcstudio all power status".into());
            }
            let risky = !read_only(cmd);
            let mut o2 = o.clone();
            if risky {
                let names: Vec<String> = saved.iter().map(|b| b.name.clone()).collect();
                if let Err(e) = confirm(&format!("Run `{}` on all {} boards ({})?", cmd.join(" "), saved.len(), names.join(", ")), &o) {
                    fail(e);
                }
                o2.yes = true;
            }
            let mut failed = 0;
            let mut results = Vec::new();
            for b in &saved {
                let board = resolve(&b.name, &o);
                let r = Conn::new(board.clone(), &o2).and_then(|mut c| {
                    let r = run(&mut c, cmd, &o2);
                    c.close();
                    r
                });
                match r {
                    Ok(r) => {
                        if o.json {
                            results.push(obj(vec![("board", s(b.name.clone())), ("host", s(b.ip.clone())), ("ok", J::Bool(true)), ("result", r.json)]));
                        } else if r.text.contains('\n') {
                            println!("== {} ({}) ==\n{}\n", b.name, b.ip, r.text);
                        } else {
                            println!("{:<24} {}", b.name, r.text);
                        }
                    }
                    Err(e) => {
                        failed += 1;
                        if o.json {
                            results.push(obj(vec![("board", s(b.name.clone())), ("host", s(b.ip.clone())), ("ok", J::Bool(false)), ("error", s(e))]));
                        } else {
                            println!("{:<24} error: {e}", b.name);
                        }
                    }
                }
            }
            if o.json {
                println!("{}", J::Arr(results).text());
            }
            if failed > 0 {
                std::process::exit(1);
            }
        }
        _ if rest.get(1).map(String::as_str) == Some("web") && matches!(rest.get(2).map(String::as_str), None | Some("sections")) => {
            // The list of sections needs no board.
            let mut none = Conn { board: resolve(&rest[0], &o), password: String::new(), timeout: Duration::from_secs(1), ipmi: None, web: None };
            match web_cmd(&mut none, &[], &o) {
                Ok(r) => print(&o, &r),
                Err(e) => fail(e),
            }
        }
        target => {
            let board = resolve(target, &o);
            let label = board.label();
            let mut conn = Conn::new(board, &o).unwrap_or_else(|e| fail(e));
            let r = run(&mut conn, &rest[1..], &o);
            conn.close();
            match r {
                Ok(r) => print(&o, &r),
                Err(e) if e == "cancelled" || e.contains("--yes") => fail(e),
                Err(e) => fail(format!("{label}: {e}")),
            }
        }
    }
}
