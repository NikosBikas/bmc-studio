//! `bmc-sim`: pretend Supermicro boards on this computer, for trying BMC
//! Studio and `bmcstudio` without hardware.
//!
//! Each board answers IPMI 2.0 over UDP on 127.0.0.1 (ports 6231, 6232, …)
//! with a real RMCP+ sign-in (RAKP, HMAC-SHA1/SHA256, AES-128), and keeps
//! its own state: power, ID light, fan mode, boot device, users, network
//! settings, sensors that move a little and follow the power state, an
//! event log that grows when the power changes, and a FRU.
//!
//! Each board also has a small HTTPS web interface (ports 8441, 8442, …)
//! that answers the app's web pages from the sample data: sign-in, the
//! security token, every settings page (saves are kept while it runs),
//! configuration backup and restore. The board tells the app these ports
//! through the Supermicro port command, as real boards do.
//!
//! With `--vm SCRIPT` each board drives a real virtual machine: the script
//! starts QEMU (see `lab/`), power on/off/reset/soft shutdown act on it,
//! Serial-over-LAN is its serial port and the remote console is its screen
//! (QEMU's VNC on ports 5901, 5902, …). Firmware updates are not simulated.
//!
//!   bmc-sim [--boards N] [--port FIRST] [--web-port FIRST] [--bind ADDR]
//!           [--user NAME] [--password PW] [--vm SCRIPT] [--start]

#![allow(dead_code)]

mod ipmi;
mod mechanics;
mod store;
mod web_samples;

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::process::{Child, Command};
use std::time::Duration;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use ipmi::{aes_decrypt_payload, aes_encrypt_payload, checksum, rakp_hmac, session_header};

fn now() -> u32 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as u32).unwrap_or(0)
}

// ------------------------------------------------------------------ boards

struct Model {
    board: &'static str,
    product: &'static str,
    firmware: (u8, u8),
    cpus: u8,
    fans: &'static [&'static str],
    psus: u8,
}

const MODELS: &[Model] = &[
    Model { board: "X11SSL-F", product: "SYS-5019S-M", firmware: (1, 82), cpus: 1, fans: &["FAN1", "FAN2", "FAN3", "FANA"], psus: 1 },
    Model { board: "X12DPU-6", product: "SYS-620U-TNR", firmware: (1, 73), cpus: 2, fans: &["FAN1", "FAN2", "FAN3", "FAN4", "FAN5", "FAN6"], psus: 2 },
    Model { board: "H12SSW-NT", product: "AS-1114S-WN10RT", firmware: (1, 1), cpus: 1, fans: &["FAN1", "FAN2", "FAN3", "FAN4", "FAN5"], psus: 2 },
    Model { board: "X10DRi", product: "SYS-6028R-TR", firmware: (3, 88), cpus: 2, fans: &["FAN1", "FAN2", "FAN3", "FAN4"], psus: 2 },
];

#[derive(Clone)]
struct Sensor {
    number: u8,
    name: String,
    /// IPMI sensor type: 01 temperature, 02 voltage, 04 fan, 0B other/power.
    kind: u8,
    /// Base unit: 1 degrees C, 4 volts, 6 watts, 18 RPM.
    unit: u8,
    m: i32,
    rexp: i8,
    /// Typical raw count with the server on.
    raw: u8,
    /// Upper critical / upper non-critical / lower critical / lower non-critical (raw, 0 = none).
    limits: [u8; 4],
    /// Reads as unavailable while the server is off.
    needs_power: bool,
}

struct User {
    name: String,
    password: String,
    privilege: u8,
    enabled: bool,
}

struct Board {
    index: usize,
    model: &'static Model,
    serial: String,
    power: bool,
    identify_until: u32,
    fan_mode: u8,
    boot_flags: [u8; 2],
    users: Vec<User>,
    ip: [u8; 4],
    mask: [u8; 4],
    gateway: [u8; 4],
    mac: [u8; 6],
    dhcp: bool,
    vlan: [u8; 2],
    sensors: Vec<Sensor>,
    sel: Vec<[u8; 16]>,
    next_sel_id: u16,
    last_add: u32,
    last_erase: u32,
    fru: Vec<u8>,
    /// The ports this board reports for its web interface and console.
    web_port: u16,
    console_port: u16,
    /// The real virtual machine behind this board, if any.
    vm: Option<Vm>,
    /// The session that has Serial-over-LAN open.
    sol_session: Option<u32>,
    /// What the server printed on its serial port, waiting for SOL.
    console_out: Arc<Mutex<Serial>>,
    /// The virtual machine's CPU use (percent) and when it was measured.
    load: (u32, f32),
}

#[derive(Default)]
struct Serial {
    from_server: Vec<u8>,
    to_server: Option<TcpStream>,
}

/// A QEMU virtual machine started by a script (`lab/`): the board's server.
struct Vm {
    script: String,
    /// Board number, 1-based: picks the machine's ports and disk.
    n: u16,
    bind: String,
    child: Option<Child>,
}

impl Vm {
    fn qmp_port(&self) -> u16 {
        7100 + self.n
    }
    fn serial_port(&self) -> u16 {
        7200 + self.n
    }

    fn running(&mut self) -> bool {
        match self.child.as_mut().map(|c| c.try_wait()) {
            Some(Ok(None)) => true,
            Some(_) => {
                self.child = None;
                false
            }
            None => false,
        }
    }

    fn start(&mut self, boot: &str, console_port: u16) -> Result<(), String> {
        if self.running() {
            return Ok(());
        }
        let child = Command::new("sh")
            .arg(&self.script)
            .env("BOARD", self.n.to_string())
            .env("QMP_PORT", self.qmp_port().to_string())
            .env("SERIAL_PORT", self.serial_port().to_string())
            .env("VNC_PORT", console_port.to_string())
            .env("BIND", &self.bind)
            .env("BOOT", boot)
            .stdin(std::process::Stdio::null())
            .spawn()
            .map_err(|e| format!("cannot start {}: {e}", self.script))?;
        self.child = Some(child);
        Ok(())
    }

    fn kill(&mut self) {
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }

    /// One QEMU monitor (QMP) command, e.g. `system_reset`.
    fn qmp(&self, command: &str) -> Result<(), String> {
        use std::io::BufRead;
        let addr: SocketAddr = format!("127.0.0.1:{}", self.qmp_port()).parse().unwrap();
        let s = TcpStream::connect_timeout(&addr, Duration::from_secs(2)).map_err(|e| format!("QEMU monitor: {e}"))?;
        let _ = s.set_read_timeout(Some(Duration::from_secs(3)));
        let mut r = std::io::BufReader::new(s.try_clone().map_err(|e| e.to_string())?);
        let mut w = s;
        let mut line = String::new();
        r.read_line(&mut line).map_err(|e| e.to_string())?;
        for cmd in ["qmp_capabilities", command] {
            w.write_all(format!("{{\"execute\":\"{cmd}\"}}\n").as_bytes()).map_err(|e| e.to_string())?;
            loop {
                line.clear();
                r.read_line(&mut line).map_err(|e| e.to_string())?;
                if line.is_empty() || line.contains("\"return\"") || line.contains("\"error\"") {
                    break;
                }
            }
        }
        Ok(())
    }

    /// CPU use of the QEMU process, percent of one core.
    fn cpu_load(&self) -> Option<f32> {
        let pid = self.child.as_ref()?.id();
        let out = Command::new("ps").args(["-o", "%cpu=", "-p", &pid.to_string()]).output().ok()?;
        String::from_utf8_lossy(&out.stdout).trim().replace(',', ".").parse().ok()
    }
}

/// Keeps a connection to the virtual machine's serial port (QEMU's
/// `-serial tcp:…,server`), and collects what it prints.
fn serial_bridge(port: u16, serial: Arc<Mutex<Serial>>) {
    let addr: SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
    loop {
        let Ok(mut s) = TcpStream::connect_timeout(&addr, Duration::from_millis(500)) else {
            std::thread::sleep(Duration::from_millis(700));
            continue;
        };
        serial.lock().unwrap().to_server = s.try_clone().ok();
        let mut buf = [0u8; 4096];
        loop {
            match s.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    let mut sl = serial.lock().unwrap();
                    sl.from_server.extend_from_slice(&buf[..n]);
                    let len = sl.from_server.len();
                    if len > 64 << 10 {
                        sl.from_server.drain(..len - (64 << 10));
                    }
                }
            }
        }
        serial.lock().unwrap().to_server = None;
        std::thread::sleep(Duration::from_millis(500));
    }
}

fn sensor(number: u8, name: &str, kind: u8, unit: u8, m: i32, rexp: i8, raw: u8, limits: [u8; 4], needs_power: bool) -> Sensor {
    Sensor { number, name: name.into(), kind, unit, m, rexp, raw, limits, needs_power }
}

impl Board {
    fn new(index: usize, user: &str, password: &str) -> Board {
        let model = &MODELS[index % MODELS.len()];
        let mut sensors = Vec::new();
        let mut n = 1u8;
        let mut add = |s: Sensor, n: &mut u8| {
            sensors.push(Sensor { number: *n, ..s });
            *n += 1;
        };
        for c in 1..=model.cpus {
            add(sensor(0, &format!("CPU{c} Temp"), 0x01, 1, 1, 0, 42 + c * 3, [95, 90, 0, 0], true), &mut n);
        }
        add(sensor(0, "System Temp", 0x01, 1, 1, 0, 31, [85, 80, 0, 0], false), &mut n);
        add(sensor(0, "Peripheral Temp", 0x01, 1, 1, 0, 39, [85, 80, 0, 0], false), &mut n);
        add(sensor(0, "PCH Temp", 0x01, 1, 1, 0, 51, [95, 90, 0, 0], true), &mut n);
        add(sensor(0, "DIMMA1 Temp", 0x01, 1, 1, 0, 36, [85, 80, 0, 0], true), &mut n);
        for f in model.fans {
            add(sensor(0, f, 0x04, 18, 100, 0, 38 + (f.len() as u8 % 5) * 2, [0, 0, 3, 5], true), &mut n);
        }
        add(sensor(0, "12V", 0x02, 4, 6, -2, 201, [221, 0, 179, 0], false), &mut n);
        add(sensor(0, "5VCC", 0x02, 4, 3, -2, 168, [184, 0, 150, 0], false), &mut n);
        add(sensor(0, "3.3VCC", 0x02, 4, 2, -2, 166, [182, 0, 148, 0], false), &mut n);
        add(sensor(0, "VBAT", 0x02, 4, 2, -2, 152, [174, 0, 130, 0], false), &mut n);
        add(sensor(0, "Vcpu", 0x02, 4, 1, -2, 180, [210, 0, 140, 0], true), &mut n);
        add(sensor(0, "VDimm", 0x02, 4, 1, -2, 120, [140, 0, 104, 0], true), &mut n);
        for p in 1..=model.psus {
            add(sensor(0, &format!("PS{p} Input Power"), 0x0b, 6, 4, 0, 46 + p * 3, [0, 0, 0, 0], true), &mut n);
        }
        let i = index as u8;
        let mut b = Board {
            index,
            model,
            serial: format!("ZM{}{:06}", 24 + i, 418_200 + index * 37),
            power: index != 2,
            identify_until: 0,
            fan_mode: 0,
            boot_flags: [0, 0],
            users: vec![
                User { name: String::new(), password: String::new(), privilege: 0x0f, enabled: false },
                User { name: user.into(), password: password.into(), privilege: 4, enabled: true },
                User { name: "operator".into(), password: "operator".into(), privilege: 3, enabled: true },
                User { name: "monitor".into(), password: "monitor".into(), privilege: 2, enabled: false },
            ],
            ip: [192, 168, 50, 21 + i],
            mask: [255, 255, 255, 0],
            gateway: [192, 168, 50, 1],
            mac: [0x3c, 0xec, 0xef, 0x12, 0x34, 0x50 + i],
            dhcp: false,
            vlan: [0, 0],
            sensors,
            sel: Vec::new(),
            next_sel_id: 1,
            last_add: 0,
            last_erase: now() - 86_400 * 9,
            fru: Vec::new(),
            web_port: 0,
            console_port: 0,
            vm: None,
            sol_session: None,
            console_out: Arc::new(Mutex::new(Serial::default())),
            load: (0, 0.0),
        };
        while b.users.len() < 10 {
            b.users.push(User { name: String::new(), password: String::new(), privilege: 0x0f, enabled: false });
        }
        b.fru = b.build_fru();
        b.seed_events();
        b
    }

    fn sensor_number(&self, name: &str) -> u8 {
        self.sensors.iter().find(|s| s.name.starts_with(name)).map(|s| s.number).unwrap_or(0xff)
    }

    fn log(&mut self, at: u32, kind: u8, number: u8, event_type: u8, data: [u8; 3]) {
        let id = self.next_sel_id;
        self.next_sel_id += 1;
        let t = at.to_le_bytes();
        self.sel.push([id as u8, (id >> 8) as u8, 0x02, t[0], t[1], t[2], t[3], 0x20, 0x00, 0x04, kind, number, event_type, data[0], data[1], data[2]]);
        self.last_add = at;
    }

    /// A few days of events a real board would have.
    fn seed_events(&mut self) {
        let t = now();
        let h = 3600;
        let cpu = self.sensor_number("CPU1 Temp");
        let fan = self.sensor_number(self.model.fans[0]);
        let ps = self.sensor_number("PS1");
        self.log(t - 70 * h, 0x09, 0xca, 0x6f, [0x00, 0xff, 0xff]); // power unit: power off
        self.log(t - 70 * h + 40, 0x09, 0xca, 0xef, [0x00, 0xff, 0xff]); // deasserted
        self.log(t - 52 * h, 0x05, 0xaa, 0x6f, [0x00, 0xff, 0xff]); // chassis intrusion
        self.log(t - 30 * h, 0x04, fan, 0x01, [0x52, 0x02, 0x03]); // fan lower critical going low
        self.log(t - 30 * h + 25, 0x04, fan, 0x81, [0x52, 0x26, 0x03]); // back up
        self.log(t - 20 * h, 0x0c, 0xa1, 0x6f, [0x00, 0xff, 0x01]); // memory: correctable ECC
        self.log(t - 9 * h, 0x01, cpu, 0x01, [0x57, 0x56, 0x55]); // CPU upper non-critical going high
        self.log(t - 9 * h + 120, 0x01, cpu, 0x81, [0x57, 0x4b, 0x55]);
        if self.model.psus > 1 {
            self.log(t - 3 * h, 0x08, ps, 0x6f, [0x01, 0xff, 0xff]); // power supply failure
            self.log(t - 3 * h + 300, 0x08, ps, 0xef, [0x01, 0xff, 0xff]);
        }
        self.log(t - 2 * h, 0x12, 0x80, 0x6f, [0x01, 0xff, 0xff]); // system event: OEM boot
    }

    fn build_fru(&self) -> Vec<u8> {
        fn fields(v: &mut Vec<u8>, list: &[&str]) {
            for t in list {
                v.push(0xc0 | t.len() as u8);
                v.extend_from_slice(t.as_bytes());
            }
            v.push(0xc1);
        }
        fn close(mut v: Vec<u8>) -> Vec<u8> {
            while (v.len() + 1) % 8 != 0 {
                v.push(0);
            }
            v.push(0);
            v[1] = (v.len() / 8) as u8;
            let sum = v.iter().fold(0u8, |a, b| a.wrapping_add(*b));
            let last = v.len() - 1;
            v[last] = 0u8.wrapping_sub(sum);
            v
        }
        let chassis = close({
            let mut v = vec![0x01, 0, 0x17]; // rack mount chassis
            fields(&mut v, &[&format!("CSE-{}", self.model.product), &format!("C{}", self.serial)]);
            v
        });
        let board = close({
            let mut v = vec![0x01, 0, 0x00, 0x60, 0x2b, 0xc8];
            fields(&mut v, &["Supermicro", self.model.board, &self.serial, &format!("MBD-{}", self.model.board)]);
            v
        });
        let product = close({
            let mut v = vec![0x01, 0, 0x00];
            fields(&mut v, &["Supermicro", self.model.product, self.model.product, "0123456789", &format!("S{}", &self.serial[2..])]);
            v
        });
        let c = 1u8;
        let b = c + (chassis.len() / 8) as u8;
        let p = b + (board.len() / 8) as u8;
        let mut head = vec![0x01, 0, c, b, p, 0, 0];
        let sum = head.iter().fold(0u8, |a, x| a.wrapping_add(*x));
        head.push(0u8.wrapping_sub(sum));
        [head, chassis, board, product].concat()
    }

    fn sdr(&self, s: &Sensor) -> Vec<u8> {
        let mut r = vec![0u8; 48];
        let id = s.number as u16;
        r[0] = id as u8;
        r[1] = (id >> 8) as u8;
        r[2] = 0x51;
        r[3] = 0x01;
        r[5] = 0x20;
        r[7] = s.number;
        r[8] = 0x07;
        r[9] = 1;
        r[10] = 0x7f;
        r[11] = 0x68;
        r[12] = s.kind;
        r[13] = 0x01;
        r[21] = s.unit;
        r[24] = (s.m & 0xff) as u8;
        r[25] = ((s.m >> 2) & 0xc0) as u8;
        r[29] = ((s.rexp as u8) & 0x0f) << 4;
        r[37] = s.limits[0];
        r[38] = s.limits[1];
        r[40] = s.limits[2];
        r[41] = s.limits[3];
        r[47] = 0xc0 | s.name.len() as u8;
        r.extend_from_slice(s.name.as_bytes());
        r[4] = (r.len() - 5) as u8;
        r
    }

    fn reading(&self, s: &Sensor) -> (u8, u8) {
        if s.needs_power && !self.power {
            return (0, 0x20 | 0x40);
        }
        let mut raw = s.raw as i32;
        if s.kind == 0x01 && s.name.starts_with("CPU") {
            // A real server's CPUs warm up under load.
            raw += (self.load.1 / 8.0).min(35.0) as i32;
        }
        let t = (now() / 3) as i32 + s.number as i32 * 7;
        raw += [0, 1, 2, 1, 0, -1, -2, -1][(t % 8) as usize];
        if s.kind == 0x04 {
            // Fans follow the fan mode: Full spins them up.
            raw += match self.fan_mode {
                1 => 18,
                4 => 9,
                2 => -4,
                _ => 0,
            };
        }
        (raw.clamp(1, 254) as u8, 0x40)
    }

    /// Follows the virtual machine: it may have shut itself down.
    fn sync(&mut self) {
        let Some(vm) = self.vm.as_mut() else { return };
        let on = vm.running();
        if on && now() > self.load.0 + 3 {
            self.load = (now(), vm.cpu_load().unwrap_or(0.0));
        }
        if on != self.power {
            if !on {
                println!("board {}: the server is off", self.index + 1);
            }
            self.set_power(on);
        }
    }

    fn power_on(&mut self) -> Result<(), String> {
        let [d1, d2] = self.boot_flags;
        let boot = match (d1 & 0x80 != 0, (d2 >> 2) & 0x0f) {
            (true, 0x01) => "pxe",
            (true, 0x05) => "cdrom",
            (true, 0x06) => "setup",
            _ => "disk",
        };
        let console = self.console_port;
        if let Some(vm) = self.vm.as_mut() {
            vm.start(boot, console)?;
            // Once (unless persistent): the next start uses the usual order.
            if d1 & 0x40 == 0 {
                self.boot_flags = [0, 0];
            }
        }
        self.set_power(true);
        Ok(())
    }

    fn power_off(&mut self) {
        if let Some(vm) = self.vm.as_mut() {
            vm.kill();
        }
        self.set_power(false);
    }

    fn set_power(&mut self, on: bool) {
        if self.power != on {
            self.power = on;
            let t = now();
            // Power unit: power off/down asserted when off, deasserted when on.
            self.log(t, 0x09, 0xca, if on { 0xef } else { 0x6f }, [0x00, 0xff, 0xff]);
        }
    }

    /// One IPMI request → completion code and data.
    fn handle(&mut self, netfn: u8, cmd: u8, d: &[u8]) -> (u8, Vec<u8>) {
        let ok = |v: Vec<u8>| (0x00, v);
        match (netfn, cmd) {
            // ---- App
            (0x06, 0x01) => {
                let (major, minor) = self.model.firmware;
                let bcd = ((minor / 10) << 4) | (minor % 10);
                ok(vec![0x20, 0x01, major, bcd, 0x02, 0xbf, 0x7c, 0x2a, 0x00, 0x37 + self.index as u8, 0x09, 0, 0, 0, 0])
            }
            (0x06, 0x02) => {
                println!("board {}: BMC reset", self.index + 1);
                ok(vec![])
            }
            (0x06, 0x3b) => ok(vec![d.first().copied().unwrap_or(4) & 0x0f]),
            (0x06, 0x3c) => ok(vec![]),
            (0x06, 0x44) => {
                let id = d.get(1).copied().unwrap_or(1) as usize & 0x3f;
                let Some(u) = id.checked_sub(1).and_then(|i| self.users.get(i)) else { return (0xcc, vec![]) };
                let enabled = self.users.iter().filter(|u| u.enabled).count() as u8;
                let status = if u.enabled { 0x40 } else { 0x80 };
                let msg = if u.privilege != 0x0f { 0x40 } else { 0 };
                ok(vec![self.users.len() as u8, status | enabled, 0x01, msg | u.privilege])
            }
            (0x06, 0x46) => {
                let id = d.first().copied().unwrap_or(1) as usize & 0x3f;
                let Some(u) = id.checked_sub(1).and_then(|i| self.users.get(i)) else { return (0xcc, vec![]) };
                let mut n = [0u8; 16];
                n[..u.name.len().min(16)].copy_from_slice(&u.name.as_bytes()[..u.name.len().min(16)]);
                ok(n.to_vec())
            }
            (0x06, 0x45) => {
                let id = d.first().copied().unwrap_or(0) as usize & 0x3f;
                if id <= 1 || id > self.users.len() || d.len() < 17 {
                    return (0xcc, vec![]);
                }
                let end = d[1..17].iter().position(|b| *b == 0).unwrap_or(16);
                self.users[id - 1].name = String::from_utf8_lossy(&d[1..1 + end]).to_string();
                ok(vec![])
            }
            (0x06, 0x47) => {
                let id = d.first().copied().unwrap_or(0) as usize & 0x3f;
                let Some(u) = id.checked_sub(1).and_then(|i| self.users.get_mut(i)) else { return (0xcc, vec![]) };
                match d.get(1).copied().unwrap_or(0) & 0x03 {
                    0 => u.enabled = false,
                    1 => u.enabled = true,
                    2 => {
                        let p = &d[2..];
                        let end = p.iter().position(|b| *b == 0).unwrap_or(p.len());
                        u.password = String::from_utf8_lossy(&p[..end]).to_string();
                    }
                    _ => {}
                }
                ok(vec![])
            }
            (0x06, 0x43) => {
                let id = d.get(1).copied().unwrap_or(0) as usize & 0x3f;
                let Some(u) = id.checked_sub(1).and_then(|i| self.users.get_mut(i)) else { return (0xcc, vec![]) };
                u.privilege = d.get(2).copied().unwrap_or(0x0f) & 0x0f;
                ok(vec![])
            }
            (0x06, 0x4d) => ok(vec![0x02, 0, 0, 0]),
            (0x06, 0x4c) => ok(vec![]),
            // ---- Chassis
            (0x00, 0x01) => {
                self.sync();
                let ident = if now() < self.identify_until { 0x10 } else { 0 };
                ok(vec![if self.power { 0x01 } else { 0x00 } | 0x40, 0x00, ident, 0x00])
            }
            (0x00, 0x02) => {
                let action = d.first().copied().unwrap_or(0xff);
                self.sync();
                let result = match action {
                    0 => Ok(self.power_off()),
                    1 => self.power_on(),
                    2 => {
                        self.power_off();
                        self.power_on()
                    }
                    3 => match self.vm.as_ref() {
                        Some(vm) if self.power => vm.qmp("system_reset"),
                        _ => Ok(()),
                    },
                    // The operating system shuts down by itself; the board
                    // sees the power go when it has.
                    5 => match self.vm.as_ref() {
                        Some(vm) if self.power => vm.qmp("system_powerdown"),
                        _ => Ok(self.set_power(false)),
                    },
                    _ => return (0xcc, vec![]),
                };
                if let Err(e) = result {
                    println!("board {}: {e}", self.index + 1);
                    return (0xd5, vec![]);
                }
                let what = ["power off", "power on", "power cycle", "hard reset", "", "soft shutdown"][action as usize];
                println!("board {}: {what}", self.index + 1);
                ok(vec![])
            }
            (0x00, 0x04) => {
                let secs = d.first().copied().unwrap_or(15) as u32;
                self.identify_until = now() + secs;
                ok(vec![])
            }
            // Boot flags, parameter 5: data 1 (valid, persistent, UEFI)
            // and data 2 (device in bits 5:2), kept as the board got them.
            (0x00, 0x08) => {
                if d.first() == Some(&5) && d.len() >= 3 {
                    self.boot_flags = [d[1], d[2]];
                }
                ok(vec![])
            }
            (0x00, 0x09) => ok(vec![0x01, 0x05, self.boot_flags[0], self.boot_flags[1], 0, 0, 0]),
            // ---- Sensors and SDR
            (0x04, 0x2d) => {
                let n = d.first().copied().unwrap_or(0);
                match self.sensors.iter().find(|s| s.number == n) {
                    Some(s) => {
                        let (raw, status) = self.reading(s);
                        ok(vec![raw, status, 0xc0, 0x00])
                    }
                    None => (0xcb, vec![]),
                }
            }
            (0x0a, 0x20) => {
                let n = self.sensors.len() as u16;
                let mut v = vec![0x51, n as u8, (n >> 8) as u8, 0x00, 0x08];
                v.extend_from_slice(&(now() - 86_400 * 30).to_le_bytes());
                v.extend_from_slice(&(now() - 86_400 * 30).to_le_bytes());
                v.push(0x22);
                ok(v)
            }
            (0x0a, 0x22) => ok(vec![0x34, 0x12]),
            (0x0a, 0x23) => {
                if d.len() < 6 {
                    return (0xc7, vec![]);
                }
                let id = u16::from_le_bytes([d[2], d[3]]);
                let idx = if id == 0 { 0 } else { match self.sensors.iter().position(|s| s.number as u16 == id) { Some(i) => i, None => return (0xcb, vec![]) } };
                let rec = self.sdr(&self.sensors[idx]);
                let next = self.sensors.get(idx + 1).map(|s| s.number as u16).unwrap_or(0xffff);
                let off = d[4] as usize;
                let want = if d[5] == 0xff { rec.len() } else { d[5] as usize };
                let mut v = next.to_le_bytes().to_vec();
                if off < rec.len() {
                    v.extend_from_slice(&rec[off..(off + want).min(rec.len())]);
                }
                ok(v)
            }
            // ---- Event log
            (0x0a, 0x40) => {
                let n = self.sel.len() as u16;
                let mut v = vec![0x51, n as u8, (n >> 8) as u8, 0x00, 0xf0];
                v.extend_from_slice(&self.last_add.to_le_bytes());
                v.extend_from_slice(&self.last_erase.to_le_bytes());
                v.push(0x0f);
                ok(v)
            }
            (0x0a, 0x42) => ok(vec![0x78, 0x56]),
            (0x0a, 0x43) => {
                if d.len() < 4 {
                    return (0xc7, vec![]);
                }
                let id = u16::from_le_bytes([d[2], d[3]]);
                let idx = if id == 0 { Some(0).filter(|_| !self.sel.is_empty()) } else { self.sel.iter().position(|r| u16::from_le_bytes([r[0], r[1]]) == id) };
                match idx {
                    Some(i) => {
                        let next = self.sel.get(i + 1).map(|r| u16::from_le_bytes([r[0], r[1]])).unwrap_or(0xffff);
                        let mut v = next.to_le_bytes().to_vec();
                        v.extend_from_slice(&self.sel[i]);
                        ok(v)
                    }
                    None => (0xcb, vec![]),
                }
            }
            (0x0a, 0x47) => {
                if d.get(5) == Some(&0xaa) {
                    self.sel.clear();
                    self.last_erase = now();
                    println!("board {}: event log cleared", self.index + 1);
                }
                ok(vec![0x01])
            }
            // ---- FRU
            (0x0a, 0x10) => {
                let n = self.fru.len() as u16;
                ok(vec![n as u8, (n >> 8) as u8, 0x00])
            }
            (0x0a, 0x11) => {
                if d.len() < 4 {
                    return (0xc7, vec![]);
                }
                let off = u16::from_le_bytes([d[1], d[2]]) as usize;
                let end = (off + d[3] as usize).min(self.fru.len());
                let part = if off < end { self.fru[off..end].to_vec() } else { vec![] };
                let mut v = vec![part.len() as u8];
                v.extend_from_slice(&part);
                ok(v)
            }
            // ---- LAN
            (0x0c, 0x02) => {
                let v: Vec<u8> = match d.get(1).copied().unwrap_or(0) {
                    3 => self.ip.to_vec(),
                    4 => vec![if self.dhcp { 2 } else { 1 }],
                    5 => self.mac.to_vec(),
                    6 => self.mask.to_vec(),
                    12 => self.gateway.to_vec(),
                    20 => self.vlan.to_vec(),
                    _ => return (0x80, vec![]),
                };
                let mut out = vec![0x11];
                out.extend_from_slice(&v);
                ok(out)
            }
            (0x0c, 0x01) => {
                let p = d.get(1).copied().unwrap_or(0);
                let data = d.get(2..).unwrap_or(&[]);
                let four = || <[u8; 4]>::try_from(data.get(..4).unwrap_or(&[0; 4])).unwrap();
                match p {
                    3 => self.ip = four(),
                    4 => self.dhcp = data.first() == Some(&2),
                    6 => self.mask = four(),
                    12 => self.gateway = four(),
                    20 => self.vlan = [data.first().copied().unwrap_or(0), data.get(1).copied().unwrap_or(0)],
                    _ => return (0x80, vec![]),
                }
                println!("board {}: LAN parameter {p} set", self.index + 1);
                ok(vec![])
            }
            // ---- Supermicro OEM
            (0x30, 0x45) => match d.first() {
                Some(0) => ok(vec![self.fan_mode]),
                Some(1) => {
                    self.fan_mode = d.get(1).copied().unwrap_or(0);
                    println!("board {}: fan mode {}", self.index + 1, self.fan_mode);
                    ok(vec![])
                }
                _ => (0xcc, vec![]),
            },
            (0x30, 0x03) => ok(vec![]),
            // Which port a service is on (1 web, 2 console).
            (0x30, 0x70) if d.len() >= 3 && d[0] == 0x67 => match d[2] {
                1 => ok(self.web_port.to_le_bytes().to_vec()),
                2 if self.vm.is_some() => ok(self.console_port.to_le_bytes().to_vec()),
                _ => (0xc1, vec![]),
            },
            _ => (0xc1, vec![]),
        }
    }
}

// ------------------------------------------------------------------ RMCP+

struct Session {
    console_id: u32,
    auth: u8,
    rand_c: [u8; 16],
    privilege: u8,
    name: Vec<u8>,
    k1: Vec<u8>,
    k2: [u8; 16],
    active: bool,
    peer: Option<SocketAddr>,
    /// Sequence number of the packets this board starts (SOL).
    out_seq: u32,
    sol_encrypted: bool,
    sol_last_in: u8,
    sol_out_seq: u8,
}

/// Wraps a payload in a session packet: encrypted and signed as the
/// session asks.
fn seal(s: &Session, payload: u8, encrypted: bool, signed: bool, seq: u32, body: Vec<u8>) -> Vec<u8> {
    let sealed = if encrypted { aes_encrypt_payload(&s.k2, &body) } else { body };
    let flags = payload | if encrypted { 0x80 } else { 0 } | if signed { 0x40 } else { 0 };
    let mut p = assembled(flags, s.console_id, seq, &sealed);
    if signed {
        let pad = (4 - (p.len() - 4 + 2) % 4) % 4;
        p.extend(std::iter::repeat(0xff).take(pad));
        p.push(pad as u8);
        p.push(0x07);
        let code = rakp_hmac(s.auth, &s.k1, &p[4..]);
        p.extend_from_slice(&code[..if s.auth == 1 { 12 } else { 16 }]);
    }
    p
}

const RAND_M: [u8; 16] = [0x5a; 16];
const GUID: [u8; 16] = [0xa5; 16];

fn assembled(kind: u8, sid: u32, seq: u32, body: &[u8]) -> Vec<u8> {
    let mut p = vec![ipmi::RMCP_VERSION, ipmi::RMCP_RESERVED, ipmi::RMCP_SEQ, ipmi::RMCP_CLASS_IPMI];
    p.extend_from_slice(&session_header(kind, sid, seq));
    p.extend_from_slice(&(body.len() as u16).to_le_bytes());
    p.extend_from_slice(body);
    p
}

fn serve(socket: UdpSocket, shared: Arc<Mutex<Board>>) {
    let index = shared.lock().unwrap().index;
    let mut sessions: HashMap<u32, Session> = HashMap::new();
    let mut next_sid: u32 = 0x0200_0000 + (index as u32) * 0x10000;
    let mut buf = [0u8; 2048];
    let _ = socket.set_read_timeout(Some(Duration::from_millis(30)));
    let own_port = socket.local_addr().map(|a| a.port()).unwrap_or(623);
    loop {
        // Between packets: follow the server's power, pass on its serial output.
        {
            let mut board = shared.lock().unwrap();
            board.sync();
            if let Some(sid) = board.sol_session {
                match sessions.get_mut(&sid) {
                    Some(s) => {
                        let chunk: Vec<u8> = {
                            let mut sl = board.console_out.lock().unwrap();
                            let n = sl.from_server.len().min(200);
                            sl.from_server.drain(..n).collect()
                        };
                        if !chunk.is_empty() {
                            s.sol_out_seq = s.sol_out_seq % 15 + 1;
                            s.out_seq = s.out_seq.wrapping_add(1).max(1);
                            let mut body = vec![s.sol_out_seq, 0, 0, 0];
                            body.extend_from_slice(&chunk);
                            let p = seal(s, 0x01, s.sol_encrypted, true, s.out_seq, body);
                            if let Some(peer) = s.peer {
                                let _ = socket.send_to(&p, peer);
                            }
                        }
                    }
                    None => board.sol_session = None,
                }
            }
        }
        let Ok((n, peer)) = socket.recv_from(&mut buf) else { continue };
        let pkt = &buf[..n];
        // RMCP presence ping (ASF), as discovery tools send.
        if n >= 12 && pkt[3] == 0x06 {
            let pong = [0x06, 0x00, 0xff, 0x06, 0x00, 0x00, 0x11, 0xbe, 0x40, pkt[9], 0x00, 0x10, 0, 0, 0x11, 0xbe, 0, 0, 0, 0, 0x81, 0, 0, 0, 0, 0, 0, 0];
            let _ = socket.send_to(&pong, peer);
            continue;
        }
        if n < 16 || pkt[4] != 0x06 {
            continue;
        }
        let kind = pkt[5];
        let len = u16::from_le_bytes([pkt[14], pkt[15]]) as usize;
        let Some(body) = pkt.get(16..16 + len) else { continue };
        let mut board = shared.lock().unwrap();
        let reply = match kind & 0x3f {
            0x10 => {
                let console_id = u32::from_le_bytes([body[4], body[5], body[6], body[7]]);
                let auth = body[12];
                if !matches!(auth, 1 | 3) {
                    let out = vec![body[0], 0x11, 0, 0, 0, 0, 0, 0];
                    let _ = socket.send_to(&assembled(0x11, 0, 0, &out), peer);
                    continue;
                }
                next_sid += 1;
                let sid = next_sid;
                sessions.insert(sid, Session { console_id, auth, rand_c: [0; 16], privilege: 4, name: Vec::new(), k1: Vec::new(), k2: [0; 16], active: false, peer: Some(peer), out_seq: 0, sol_encrypted: false, sol_last_in: 0, sol_out_seq: 0 });
                if sessions.len() > 64 {
                    let oldest = *sessions.keys().min().unwrap();
                    sessions.remove(&oldest);
                }
                let mut out = vec![body[0], 0, 4, 0];
                out.extend_from_slice(&console_id.to_le_bytes());
                out.extend_from_slice(&sid.to_le_bytes());
                out.extend_from_slice(&body[8..32]);
                assembled(0x11, 0, 0, &out)
            }
            0x12 => {
                let sid = u32::from_le_bytes([body[4], body[5], body[6], body[7]]);
                let Some(s) = sessions.get_mut(&sid) else { continue };
                s.rand_c.copy_from_slice(&body[8..24]);
                s.privilege = body[24];
                let name_len = body[27] as usize;
                s.name = body[28..28 + name_len].to_vec();
                let user = board.users.iter().find(|u| u.enabled && u.name.as_bytes() == &s.name[..]);
                let Some(user) = user else {
                    // "unauthorized name"
                    let mut out = vec![body[0], 0x0d, 0, 0];
                    out.extend_from_slice(&s.console_id.to_le_bytes());
                    let _ = socket.send_to(&assembled(0x13, 0, 0, &out), peer);
                    continue;
                };
                let pw = user.password.clone().into_bytes();
                let mut plain = Vec::new();
                plain.extend_from_slice(&s.console_id.to_le_bytes());
                plain.extend_from_slice(&sid.to_le_bytes());
                plain.extend_from_slice(&s.rand_c);
                plain.extend_from_slice(&RAND_M);
                plain.extend_from_slice(&GUID);
                plain.push(s.privilege);
                plain.push(name_len as u8);
                plain.extend_from_slice(&s.name);
                let kex = rakp_hmac(s.auth, &pw, &plain);
                let mut sik_plain = Vec::new();
                sik_plain.extend_from_slice(&s.rand_c);
                sik_plain.extend_from_slice(&RAND_M);
                sik_plain.push(s.privilege);
                sik_plain.push(name_len as u8);
                sik_plain.extend_from_slice(&s.name);
                let sik = rakp_hmac(s.auth, &pw, &sik_plain);
                s.k1 = rakp_hmac(s.auth, &sik, &[1u8; 20]);
                s.k2.copy_from_slice(&rakp_hmac(s.auth, &sik, &[2u8; 20])[..16]);
                let mut out = vec![body[0], 0, 0, 0];
                out.extend_from_slice(&s.console_id.to_le_bytes());
                out.extend_from_slice(&RAND_M);
                out.extend_from_slice(&GUID);
                out.extend_from_slice(&kex);
                assembled(0x13, 0, 0, &out)
            }
            0x14 => {
                let sid = u32::from_le_bytes([body[4], body[5], body[6], body[7]]);
                let Some(s) = sessions.get_mut(&sid) else { continue };
                let pw = board.users.iter().find(|u| u.name.as_bytes() == &s.name[..]).map(|u| u.password.clone().into_bytes()).unwrap_or_default();
                // The console proves it knows the password.
                let mut check = Vec::new();
                check.extend_from_slice(&RAND_M);
                check.extend_from_slice(&s.console_id.to_le_bytes());
                check.push(s.privilege);
                check.push(s.name.len() as u8);
                check.extend_from_slice(&s.name);
                let want = rakp_hmac(s.auth, &pw, &check);
                let got = &body[8..];
                if got.len() < want.len().min(20) || got[..want.len().min(got.len())] != want[..want.len().min(got.len())] {
                    let mut out = vec![body[0], 0x0f, 0, 0];
                    out.extend_from_slice(&s.console_id.to_le_bytes());
                    let _ = socket.send_to(&assembled(0x15, 0, 0, &out), peer);
                    println!("board {}: sign-in refused for {} (wrong password)", board.index + 1, String::from_utf8_lossy(&s.name));
                    continue;
                }
                let mut sik_plain = Vec::new();
                sik_plain.extend_from_slice(&s.rand_c);
                sik_plain.extend_from_slice(&RAND_M);
                sik_plain.push(s.privilege);
                sik_plain.push(s.name.len() as u8);
                sik_plain.extend_from_slice(&s.name);
                let sik = rakp_hmac(s.auth, &pw, &sik_plain);
                let mut v = Vec::new();
                v.extend_from_slice(&s.rand_c);
                v.extend_from_slice(&sid.to_le_bytes());
                v.extend_from_slice(&GUID);
                let icv = rakp_hmac(s.auth, &sik, &v);
                s.active = true;
                println!("board {}: {} signed in", board.index + 1, String::from_utf8_lossy(&s.name));
                let mut out = vec![body[0], 0, 0, 0];
                out.extend_from_slice(&s.console_id.to_le_bytes());
                out.extend_from_slice(&icv[..if s.auth == 1 { 12 } else { 16 }]);
                assembled(0x15, 0, 0, &out)
            }
            0x00 | 0x01 => {
                let sid = u32::from_le_bytes([pkt[6], pkt[7], pkt[8], pkt[9]]);
                let seq = u32::from_le_bytes([pkt[10], pkt[11], pkt[12], pkt[13]]);
                let live: std::collections::HashSet<u32> = sessions.keys().copied().collect();
                let Some(s) = sessions.get_mut(&sid).filter(|s| s.active) else { continue };
                s.peer = Some(peer);
                let encrypted = kind & 0x80 != 0;
                let signed = kind & 0x40 != 0;
                if signed {
                    let code_len = if s.auth == 1 { 12 } else { 16 };
                    if n < 16 + len + 2 + code_len {
                        continue;
                    }
                    let end = n - code_len;
                    let want = rakp_hmac(s.auth, &s.k1, &pkt[4..end]);
                    if want[..code_len] != pkt[end..] {
                        continue;
                    }
                }
                let inner = if encrypted { aes_decrypt_payload(&s.k2, body).unwrap_or_default() } else { body.to_vec() };
                if kind & 0x3f == 0x01 {
                    // Serial-over-LAN from the console: keys for the server.
                    if board.sol_session != Some(sid) || inner.len() < 4 {
                        continue;
                    }
                    let (in_seq, data) = (inner[0] & 0x0f, &inner[4..]);
                    if in_seq == 0 || data.is_empty() {
                        continue;
                    }
                    if in_seq != s.sol_last_in {
                        s.sol_last_in = in_seq;
                        let mut sl = board.console_out.lock().unwrap();
                        match sl.to_server.as_mut() {
                            Some(w) => {
                                let _ = w.write_all(data);
                            }
                            // No server attached: echo, like a terminal.
                            None if board.vm.is_none() => {
                                let echo: Vec<u8> = data.iter().flat_map(|b| if *b == b'\r' { vec![b'\r', b'\n'] } else { vec![*b] }).collect();
                                sl.from_server.extend_from_slice(&echo);
                            }
                            None => {}
                        }
                    }
                    s.out_seq = s.out_seq.wrapping_add(1).max(1);
                    let ack = vec![0, in_seq, data.len().min(255) as u8, 0];
                    let enc = s.sol_encrypted;
                    seal(s, 0x01, enc, true, s.out_seq, ack)
                } else {
                if inner.len() < 7 {
                    continue;
                }
                let netfn = inner[1] >> 2;
                let lun = inner[1] & 0x03;
                let cmd = inner[5];
                let data = &inner[6..inner.len() - 1];
                if std::env::var_os("BMC_SIM_TRACE").is_some() {
                    println!("board {}: netfn {netfn:02x} cmd {cmd:02x} {:02x?}", board.index + 1, data);
                }
                let (cc, answer) = match (netfn, cmd) {
                    // Activate Payload: SOL.
                    (0x06, 0x48) if data.first() == Some(&0x01) => {
                        let other = board.sol_session.filter(|o| *o != sid && live.contains(o));
                        if other.is_some() {
                            (0x80, vec![])
                        } else {
                            board.sol_session = Some(sid);
                            s.sol_encrypted = data.get(2).map(|a| a & 0x80 != 0).unwrap_or(false);
                            s.sol_last_in = 0;
                            let mut sl = board.console_out.lock().unwrap();
                            sl.from_server.clear();
                            if board.vm.is_none() {
                                sl.from_server.extend_from_slice(format!("\r\nbmc-sim board {}: no virtual server is attached (start bmc-sim with --vm), so this console only echoes what you type.\r\n", board.index + 1).as_bytes());
                            } else if sl.to_server.is_none() {
                                sl.from_server.extend_from_slice(b"\r\n[the server is off or still starting]\r\n");
                            } else {
                                // Wake the login prompt.
                                if let Some(w) = sl.to_server.as_mut() {
                                    let _ = w.write_all(b"\r");
                                }
                            }
                            drop(sl);
                            println!("board {}: serial console opened", board.index + 1);
                            let mut v = vec![0, 0, 0, 0, 0xc8, 0, 0xc8, 0];
                            v.extend_from_slice(&own_port.to_le_bytes());
                            v.extend_from_slice(&[0xff, 0xff]);
                            (0x00, v)
                        }
                    }
                    (0x06, 0x49) if data.first() == Some(&0x01) => {
                        if board.sol_session == Some(sid) {
                            board.sol_session = None;
                            println!("board {}: serial console closed", board.index + 1);
                            (0x00, vec![])
                        } else {
                            (0x80, vec![])
                        }
                    }
                    _ => board.handle(netfn, cmd, data),
                };
                let mut out = vec![inner[3], ((netfn | 1) << 2) | lun, 0, 0x20, inner[4], cmd, cc];
                out.extend_from_slice(&answer);
                out[2] = checksum(&out[..2]);
                let c2 = checksum(&out[3..]);
                out.push(c2);
                let p = seal(s, 0x00, encrypted, signed, seq, out);
                if netfn == 0x06 && cmd == 0x3c {
                    sessions.remove(&sid);
                    if board.sol_session == Some(sid) {
                        board.sol_session = None;
                    }
                }
                p
                }
            }
            _ => continue,
        };
        let _ = socket.send_to(&reply, peer);
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let arg = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!(
            "bmc-sim [--boards N] [--port FIRST] [--web-port FIRST] [--bind ADDR]\n        [--user NAME] [--password PW] [--vm SCRIPT] [--start]\n\n\
             Pretend Supermicro boards, for trying BMC Studio without hardware.\n\
             Defaults: 3 boards, IPMI on 127.0.0.1 ports 6231…, web on 8441…, user ADMIN, password ADMIN.\n\n\
             --vm SCRIPT  each board runs a real virtual machine started by SCRIPT (see lab/);\n\
             \x20            its screen is the remote console (ports 5901…), its serial port SOL.\n\
             --start      power the virtual machines on at once."
        );
        return;
    }
    let boards: usize = arg("--boards").and_then(|v| v.parse().ok()).unwrap_or(3).clamp(1, 16);
    let first: u16 = arg("--port").and_then(|v| v.parse().ok()).unwrap_or(6231);
    let web_first: u16 = arg("--web-port").and_then(|v| v.parse().ok()).unwrap_or(8441);
    let bind = arg("--bind").unwrap_or_else(|| "127.0.0.1".into());
    let user = arg("--user").unwrap_or_else(|| "ADMIN".into());
    let password = arg("--password").unwrap_or_else(|| "ADMIN".into());
    let vm_script = arg("--vm");
    let start = args.iter().any(|a| a == "--start");
    let mut threads = Vec::new();
    for i in 0..boards {
        let port = first + i as u16;
        let socket = match UdpSocket::bind((bind.as_str(), port)) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("bmc-sim: port {port}: {e}");
                std::process::exit(1);
            }
        };
        let mut board = Board::new(i, &user, &password);
        board.web_port = web_first + i as u16;
        board.console_port = 5901 + i as u16;
        if let Some(script) = &vm_script {
            let vm = Vm { script: script.clone(), n: i as u16 + 1, bind: bind.clone(), child: None };
            let (sp, serial) = (vm.serial_port(), board.console_out.clone());
            std::thread::spawn(move || serial_bridge(sp, serial));
            board.vm = Some(vm);
            board.power = false;
            if start {
                if let Err(e) = board.power_on() {
                    eprintln!("bmc-sim: board {}: {e}", i + 1);
                }
            }
        }
        println!(
            "board {}: IPMI {bind}:{port}  web https://{bind}:{}  {} ({}){}, power {}",
            i + 1,
            board.web_port,
            board.model.board,
            board.model.product,
            if board.vm.is_some() { format!(", console vnc {bind}:{}", board.console_port) } else { String::new() },
            if board.power { "on" } else { "off" }
        );
        let web_port = board.web_port;
        let shared = Arc::new(Mutex::new(board));
        if let Err(e) = start_web(shared.clone(), &user, &password, &bind, web_port) {
            println!("board {}: web not started ({e})", i + 1);
        }
        threads.push(std::thread::spawn(move || serve(socket, shared)));
    }
    println!("Sign in as {user} with the password you gave (default ADMIN). Ctrl-C stops the boards.");
    for t in threads {
        let _ = t.join();
    }
}

// ------------------------------------------------------------------ web

struct WebSim {
    user: String,
    password: String,
    sid: String,
    csrf: String,
    /// Settings pages as changed by saves, by XML page name.
    pages: HashMap<String, String>,
    board: Arc<Mutex<Board>>,
    /// The licence was activated (with the simulator's key, all zeros).
    licensed: bool,
    /// A BIOS image was uploaded and checked; waiting for Start.
    bios_uploaded: bool,
    /// When BIOS writing started (it "takes" 20 seconds).
    bios_writing: Option<std::time::Instant>,
}

/// One of the board's pages that depend on the licence: `PageInit` calls
/// `license_activated ()` or `license_unactivated ()`, as the real one does.
fn licence_page(name: &str, licensed: bool, csrf: &str) -> String {
    format!(
        "<html><script>function PageInit() {{\n  init();\n  {}\n}}\nfunction license_activated() {{}}\nfunction license_unactivated() {{}}\n</script><body onload='PageInit()'>{name}</body><script>SmcCsrfInsert (\"CSRF_TOKEN\", \"{csrf}\");</script></html>",
        if licensed { "license_activated ()" } else { "license_unactivated ()" }
    )
}

fn url_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => {
                if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                    out.push(v);
                    i += 2;
                } else {
                    out.push(b'%');
                }
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

fn form(body: &str) -> HashMap<String, String> {
    body.split('&')
        .filter_map(|kv| kv.split_once('=').map(|(k, v)| (url_decode(k), url_decode(v))))
        .collect()
}

/// Sets `attr` on the first `<tag …>` of an XML page (adding it if missing).
fn set_attr(xml: &str, tag: &str, attr: &str, value: &str) -> String {
    let open = format!("<{tag} ");
    let Some(start) = xml.find(&open).or_else(|| xml.find(&format!("<{tag}/"))).or_else(|| xml.find(&format!("<{tag}>"))) else {
        return xml.to_string();
    };
    let end = start + xml[start..].find('>').unwrap_or(0);
    let head = &xml[start..end];
    let v = value.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;");
    let key = format!(" {attr}=\"");
    let new_head = if let Some(k) = head.find(&key) {
        let vs = k + key.len();
        let ve = vs + head[vs..].find('"').unwrap_or(0);
        format!("{}{}{}", &head[..vs], v, &head[ve..])
    } else {
        let cut = if head.ends_with('/') { head.len() - 1 } else { head.len() };
        format!("{} {attr}=\"{v}\"{}", &head[..cut], &head[cut..])
    };
    format!("{}{}{}", &xml[..start], new_head, &xml[end..])
}

impl WebSim {
    fn page(&self, op: &str) -> String {
        let mut b = self.board.lock().unwrap();
        b.sync();
        let base = self.pages.get(op).cloned().unwrap_or_else(|| web_samples::page(op).to_string());
        match op {
            "GENERIC_INFO.XML" => {
                let ip = b.ip.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(".");
                let mac = b.mac.iter().map(|x| format!("{x:02x}")).collect::<Vec<_>>().join(":");
                let fw = format!("{:02}{:02}", b.model.firmware.0, b.model.firmware.1);
                let x = set_attr(&base, "GENERIC", "BMC_IP", &ip);
                let x = set_attr(&x, "GENERIC", "BMC_MAC", &mac);
                set_attr(&x, "GENERIC", "IPMIFW_VERSION", &fw)
            }
            "POWER_INFO.XML" => set_attr(&base, "POWER", "STATUS", if b.power { "ON" } else { "OFF" }),
            _ => base,
        }
    }

    /// A settings save: the page it changes and how its fields map.
    fn save(&mut self, op: &str, f: &HashMap<String, String>) {
        let get = |k: &str| f.get(k).cloned().unwrap_or_default();
        let onoff = |k: &str| if matches!(get(k).as_str(), "on" | "1" | "true") { "1" } else { "0" }.to_string();
        let edits: Vec<(&str, &str, &str, String)> = match op {
            "config_syslog" => vec![
                ("GET_SYSLOG_CONF.XML", "SYSLOG_CONF", "ENADIS", get("enable")),
                ("GET_SYSLOG_CONF.XML", "SYSLOG_CONF", "IPADDR1", get("syslogip1")),
                ("GET_SYSLOG_CONF.XML", "SYSLOG_CONF", "PORTNUM1", get("syslogport1")),
                ("GET_SYSLOG_CONF.XML", "SYSLOG_CONF", "IPADDR2", get("syslogip2")),
                ("GET_SYSLOG_CONF.XML", "SYSLOG_CONF", "PORTNUM2", get("syslogport2")),
                ("GET_SYSLOG_CONF.XML", "SYSLOG_CONF", "IPADDR3", get("syslogip3")),
                ("GET_SYSLOG_CONF.XML", "SYSLOG_CONF", "PORTNUM3", get("syslogport3")),
            ],
            "config_session" => vec![("GENERIC_INFO.XML", "GENERIC", "SESSION_TIMEOUT", format!("{:x}", get("session_timeout").parse::<u32>().unwrap_or(0)))],
            "config_mouse" => vec![("GET_MOUSE_MODE.XML", "STATE", "MODE", get("mouse_mode"))],
            "config_date_time" => {
                let mut v = vec![
                    ("GET_DATE_TIME.XML", "INFO", "TIME_ZONE", get("timezone")),
                    ("GET_DATE_TIME.XML", "INFO", "DST_EN", get("dst_en")),
                    ("GET_DATE_TIME.XML", "INFO", "NTP", onoff("ntp")),
                    ("GET_DATE_TIME.XML", "INFO", "NTP_SERVER_PRI", get("ntp_server_pri")),
                    ("GET_DATE_TIME.XML", "INFO", "NTP_SERVER_2ND", get("ntp_server_2nd")),
                ];
                for (k, a) in [("year", "YEAR"), ("month", "MONTH"), ("day", "DAY"), ("hour", "HOUR"), ("min", "MIN"), ("sec", "SEC")] {
                    if f.contains_key(k) {
                        v.push(("GET_DATE_TIME.XML", "INFO", a, get(k)));
                    }
                }
                v
            }
            "config_radius" => vec![
                ("RADIUS_INFO.XML", "RADIUS", "enable", onoff("enable")),
                ("RADIUS_INFO.XML", "RADIUS", "ip", get("ip")),
                ("RADIUS_INFO.XML", "RADIUS", "port", get("port")),
                ("RADIUS_INFO.XML", "RADIUS", "secret", get("secret")),
            ],
            "config_ldap" => vec![
                ("CONFIG_INFO.XML", "LDAP", "LDAP_EN", onoff("en_ldap")),
                ("CONFIG_INFO.XML", "LDAP", "LDAP_SSL", onoff("enSSL")),
                ("CONFIG_INFO.XML", "LDAP", "LDAP_PORT", get("ldapport")),
                ("CONFIG_INFO.XML", "LDAP", "LDAP_IP", get("ldapip")),
                ("CONFIG_INFO.XML", "LDAP", "BINDDN", get("bind_dn")),
                ("CONFIG_INFO.XML", "LDAP", "BASE_DN", get("basedn")),
            ],
            "config_snmp" => {
                let mut v = vec![("SNMP_INFO.XML", "SNMP_INFO", "SNMP_EN", onoff("en_snmp"))];
                if f.contains_key("ver_snmp") {
                    v.push(("SNMP_INFO.XML", "SNMP_INFO", "SNMP_VER", if get("ver_snmp") == "v3" { "1" } else { "0" }.into()));
                    v.push(("SNMP_INFO.XML", "SNMP_INFO", "SNMP_ROCOMM", get("rocommunity")));
                    v.push(("SNMP_INFO.XML", "SNMP_INFO", "SNMP_RWCOMM", get("rwcommunity")));
                    v.push(("SNMP_INFO.XML", "SNMP_INFO", "SNMP_USERNAME", get("user_snmp")));
                }
                v
            }
            "config_smtp" => vec![
                ("CONFIG_INFO.XML", "SERVICE", "SMTP_SERVER", get("smtpaddr")),
                ("CONFIG_INFO.XML", "SERVICE", "SMTP_PORT", get("smtpport")),
                ("CONFIG_INFO.XML", "SERVICE", "SMTP_SSL", onoff("smtpSSL_en")),
                ("CONFIG_INFO.XML", "SERVICE", "MAIL_USR", get("user")),
                ("CONFIG_INFO.XML", "SERVICE", "MAIL_PWD", get("pwd")),
                ("ALERT_INFO.XML", "SMTP", "FROM0", get("sender")),
            ],
            _ => vec![],
        };
        for (page, tag, attr, value) in edits {
            let cur = self.pages.get(page).cloned().unwrap_or_else(|| web_samples::page(page).to_string());
            self.pages.insert(page.to_string(), set_attr(&cur, tag, attr, &value));
        }
    }

    /// One request → status, extra headers, content type, body.
    fn answer(&mut self, method: &str, target: &str, head: &str, body: &[u8]) -> (u16, String, &'static str, Vec<u8>) {
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        let header = |name: &str| {
            head.lines()
                .find_map(|l| l.split_once(':').filter(|(k, _)| k.trim().eq_ignore_ascii_case(name)).map(|(_, v)| v.trim().to_string()))
                .unwrap_or_default()
        };
        let signed_in = !self.sid.is_empty() && header("cookie").split(';').any(|c| c.trim() == format!("SID={}", self.sid));
        let html = |t: String| (200, String::new(), "text/html", t.into_bytes());
        let login_page = || (200, String::new(), "text/html", b"<html><body><form name=\"form1\" action=\"/cgi/login.cgi\"><input name=\"name\"><input name=\"pwd\" type=\"password\"></form>login</body></html>".to_vec());
        match (method, path) {
            ("POST", "/cgi/login.cgi") => {
                let f = form(&String::from_utf8_lossy(body));
                if f.get("name").map(String::as_str) == Some(self.user.as_str()) && f.get("pwd").map(String::as_str) == Some(self.password.as_str()) {
                    let t = now();
                    self.sid = format!("{:x}{:x}", t, t.wrapping_mul(2654435761));
                    self.csrf = format!("{:x}", t.wrapping_mul(40503) ^ 0x5bd1e995);
                    println!("web: {} signed in", self.user);
                    (200, format!("Set-Cookie: SID={}; path=/; secure\r\n", self.sid), "text/html", b"<html><script>self.location='../cgi/url_redirect.cgi?url_name=mainmenu';</script></html>".to_vec())
                } else {
                    println!("web: sign-in refused");
                    login_page()
                }
            }
            ("GET", "/cgi/logout.cgi") => {
                self.sid.clear();
                html("<html>signed out</html>".into())
            }
            _ if !signed_in => login_page(),
            ("GET", "/cgi/url_redirect.cgi") => {
                let q = form(query);
                if q.get("url_type").map(String::as_str) == Some("file") {
                    let mut bin = b"BMC-SIM-CONFIG\n".to_vec();
                    for (k, v) in &self.pages {
                        bin.extend_from_slice(format!("{k}\t{v}\n").as_bytes());
                    }
                    return (200, String::new(), "application/octet-stream", bin);
                }
                let name = q.get("url_name").cloned().unwrap_or_default();
                if name == "misc_license" || name == "main_bios_upload" {
                    return html(licence_page(&name, self.licensed, &self.csrf));
                }
                html(format!("<html><script>SmcCsrfInsert (\"CSRF_TOKEN\", \"{}\");</script>{}</html>", self.csrf, name))
            }
            ("POST", _) if header("csrf_token") != self.csrf => (403, String::new(), "text/html", b"<html>403 Forbidden</html>".to_vec()),
            ("POST", "/cgi/ipmi.cgi") => {
                let f = form(&String::from_utf8_lossy(body));
                let op = f.get("op").cloned().unwrap_or_default();
                // POWER_INFO.XML with r=(1,N): a power action (chassis
                // control code N), as the board's own Power page sends.
                // The licence and the BIOS update, as the board's own pages use them.
                let bios = match op.as_str() {
                    "BIOS_LINCENSE_ACTIVATE.XML" => {
                        let key: String = (0..6).map(|i| f.get(&format!("bioskey{i}")).cloned().unwrap_or_default()).collect();
                        let ok = key == "0".repeat(24);
                        self.licensed |= ok;
                        println!("web: licence key {}", if ok { "accepted" } else { "refused" });
                        Some(format!("<IPMI><BIOS_LINCENSE CHECK=\"{}\"/></IPMI>", u8::from(ok)))
                    }
                    "BIOS_UPDATE_MISC.XML" if f.get("r").map(String::as_str) == Some("(1,0)") => {
                        self.bios_writing = None;
                        Some("<IPMI><MISC_INFO RES=\"1\"/></IPMI>".into())
                    }
                    "BIOS_UPDATE_MISC.XML" => {
                        let writing = self.bios_writing.is_some_and(|t| t.elapsed().as_secs() < 20);
                        Some(format!("<IPMI><MISC_INFO RES=\"{}\"/></IPMI>", if writing { "0" } else { "-1" }))
                    }
                    "BIOS_UPLOAD.XML" => Some(format!("<IPMI><LOCK_FW_UPLOAD RES=\"{}\"/></IPMI>", u8::from(self.licensed))),
                    "BIOS_UPDATE_DONE.XML" => {
                        self.bios_uploaded = false;
                        Some("<IPMI><BIOS_UPDATE_DONE RES=\"1\"/></IPMI>".into())
                    }
                    _ => None,
                };
                if let Some(x) = bios {
                    return (200, String::new(), "application/xml", format!("<?xml version=\"1.0\"?>\n{x}").into_bytes());
                }
                if op == "POWER_INFO.XML" {
                    let r = f.get("r").cloned().unwrap_or_default();
                    if let Some(code) = r.strip_prefix("(1,").and_then(|x| x.strip_suffix(')')).and_then(|x| x.parse::<u8>().ok()) {
                        let (cc, _) = self.board.lock().unwrap().handle(0x00, 0x02, &[code]);
                        println!("web: power action {code}{}", if cc == 0 { "" } else { " refused" });
                    }
                }
                (200, String::new(), "application/xml", format!("<?xml version=\"1.0\"?>\n{}", self.page(&op)).into_bytes())
            }
            ("POST", "/cgi/op.cgi") => {
                let f = form(&String::from_utf8_lossy(body));
                let op = f.get("op").cloned().unwrap_or_default();
                println!("web: {op}");
                if op == "main_biosupdate" {
                    if f.get("cancel_bu").map(String::as_str) == Some("y") {
                        self.bios_uploaded = false;
                        println!("web: BIOS update cancelled");
                    } else if self.bios_uploaded {
                        self.bios_writing = Some(std::time::Instant::now());
                        println!("web: BIOS writing (simulated, 20 s)");
                    }
                }
                self.save(&op, &f);
                (200, String::new(), "text/html", b"ok".to_vec())
            }
            ("POST", "/cgi/upgrade_process.cgi") if String::from_utf8_lossy(body).contains("fwtype=1") => {
                let pct = self.bios_writing.map(|t| (t.elapsed().as_secs() * 5).min(100)).unwrap_or(0);
                (200, String::new(), "application/xml", format!("<?xml version=\"1.0\"?><IPMI><percent>{pct}</percent><status>0</status></IPMI>").into_bytes())
            }
            ("POST", "/cgi/upgrade_process.cgi") => (200, String::new(), "application/xml", b"<?xml version=\"1.0\"?><IPMI>0</IPMI>".to_vec()),
            ("POST", "/cgi/bios_upload.cgi") => {
                // The board checks the image: an AMI BIOS has its firmware ID.
                let ok = self.licensed && body.windows(4).any(|w| w == b"$FID");
                self.bios_uploaded = ok;
                println!("web: BIOS image uploaded ({} bytes), {}", body.len(), if ok { "accepted" } else { "refused" });
                html(if ok {
                    "<html><script>location.href='../cgi/url_redirect.cgi?url_name=main_bios_update';</script></html>".into()
                } else {
                    "<html><script>alert(lang.LANG_BIOS_UPDATE_FAIL3);</script></html>".into()
                })
            }
            ("POST", "/cgi/load_IPMI_preserve_config.cgi") => {
                println!("web: configuration restored ({} bytes)", body.len());
                (200, "Set-Cookie: RELOAD=1; path=/\r\n".into(), "text/html", b"<html>ok</html>".to_vec())
            }
            _ => (404, String::new(), "text/html", b"<html>404 Not Found</html>".to_vec()),
        }
    }
}

/// A throwaway self-signed certificate for 127.0.0.1, made with openssl.
fn certificate() -> Result<(Vec<u8>, Vec<u8>), String> {
    let dir = std::env::temp_dir().join(format!("bmc-sim-{}", std::process::id()));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let (key, crt, der_key, der_crt) = (dir.join("key.pem"), dir.join("crt.pem"), dir.join("key.der"), dir.join("crt.der"));
    let run = |args: &[&str]| -> Result<(), String> {
        let out = std::process::Command::new("openssl").args(args).output().map_err(|e| format!("openssl: {e}"))?;
        if out.status.success() { Ok(()) } else { Err(String::from_utf8_lossy(&out.stderr).lines().next().unwrap_or("openssl failed").to_string()) }
    };
    let p = |x: &std::path::Path| x.to_string_lossy().to_string();
    run(&["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "30", "-subj", "/CN=127.0.0.1", "-keyout", &p(&key), "-out", &p(&crt)])?;
    run(&["pkcs8", "-topk8", "-nocrypt", "-in", &p(&key), "-outform", "DER", "-out", &p(&der_key)])?;
    run(&["x509", "-in", &p(&crt), "-outform", "DER", "-out", &p(&der_crt)])?;
    let pair = (std::fs::read(&der_crt).map_err(|e| e.to_string())?, std::fs::read(&der_key).map_err(|e| e.to_string())?);
    let _ = std::fs::remove_dir_all(&dir);
    Ok(pair)
}

fn start_web(board: Arc<Mutex<Board>>, user: &str, password: &str, bind: &str, port: u16) -> Result<(), String> {
    let listener = TcpListener::bind((bind, port)).map_err(|e| format!("port {port}: {e}"))?;
    let (crt, key) = certificate()?;
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .with_no_client_auth()
        .with_single_cert(
            vec![rustls::pki_types::CertificateDer::from(crt)],
            rustls::pki_types::PrivateKeyDer::Pkcs8(key.into()),
        )
        .map_err(|e| e.to_string())?;
    let config = Arc::new(config);
    let sim = Arc::new(Mutex::new(WebSim { user: user.into(), password: password.into(), sid: String::new(), csrf: String::new(), pages: HashMap::new(), board, licensed: false, bios_uploaded: false, bios_writing: None }));
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let (config, sim) = (config.clone(), sim.clone());
            std::thread::spawn(move || {
                let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(10)));
                let Ok(conn) = rustls::ServerConnection::new(config) else { return };
                let mut tls = rustls::StreamOwned::new(conn, stream);
                let mut buf = Vec::new();
                let mut chunk = [0u8; 8192];
                let head_end = loop {
                    if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break i + 4;
                    }
                    match tls.read(&mut chunk) {
                        Ok(0) | Err(_) => return,
                        Ok(n) => buf.extend_from_slice(&chunk[..n]),
                    }
                    if buf.len() > 1 << 20 {
                        return;
                    }
                };
                let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
                let length = head
                    .lines()
                    .find_map(|l| l.split_once(':').filter(|(k, _)| k.trim().eq_ignore_ascii_case("content-length")).and_then(|(_, v)| v.trim().parse::<usize>().ok()))
                    .unwrap_or(0)
                    .min(64 << 20);
                while buf.len() < head_end + length {
                    match tls.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => buf.extend_from_slice(&chunk[..n]),
                    }
                }
                let mut first = head.lines().next().unwrap_or("").split_whitespace();
                let (method, target) = (first.next().unwrap_or("").to_string(), first.next().unwrap_or("/").to_string());
                let body = buf[head_end..(head_end + length).min(buf.len())].to_vec();
                let (status, extra, ctype, out) = sim.lock().unwrap().answer(&method, &target, &head, &body);
                let reason = match status { 200 => "OK", 403 => "Forbidden", _ => "Not Found" };
                let reply = format!("HTTP/1.1 {status} {reason}\r\nServer: bmc-sim\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\n{extra}Connection: close\r\n\r\n", out.len());
                let _ = tls.write_all(reply.as_bytes());
                let _ = tls.write_all(&out);
                let _ = tls.flush();
                tls.conn.send_close_notify();
                let _ = tls.flush();
            });
        }
    });
    Ok(())
}
