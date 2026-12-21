//! Data model for the IPMI management console.
//! Everything here is plain application data: systems, groups, BMC snapshots.

use chrono::{Duration, Local, TimeZone};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Fan,
    Temp,
    Voltage,
    Current,
    Power,
    Other,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Fan => "Fans",
            Kind::Temp => "Temperatures",
            Kind::Voltage => "Voltages",
            Kind::Current => "Current",
            Kind::Power => "Power",
            Kind::Other => "Other",
        }
    }
    pub fn unit(self) -> &'static str {
        match self {
            Kind::Fan => "RPM",
            Kind::Temp => "C",
            Kind::Voltage => "V",
            Kind::Current => "A",
            Kind::Power => "W",
            Kind::Other => "",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Status {
    Ok,
    Warning,
    Critical,
    Na,
}

impl Status {
    pub fn text(self) -> &'static str {
        match self {
            Status::Ok => "OK",
            Status::Warning => "Warning",
            Status::Critical => "Critical",
            Status::Na => "N/A",
        }
    }
}

#[derive(Clone)]
pub struct Sensor {
    pub name: String,
    /// The board's sensor number (0 for the samples); event records use it.
    pub number: u8,
    /// The owner LUN its reading is asked on.
    pub lun: u8,
    pub kind: Kind,
    /// The reading as the original shows it: computed from `raw` and the SDR
    /// calibration fields below (`mechanics::sensor_reading`), never typed in.
    pub reading: f32,
    pub scale_min: f32,
    pub scale_max: f32,
    /// SDR calibration: raw count, M, B, B exponent, R exponent.
    pub raw: u8,
    pub m: i32,
    pub b: i32,
    pub bexp: i8,
    pub rexp: i8,
    pub linearization: u8,
    /// `sensorUnits1`: with its top two bits clear the raw count is unsigned.
    pub units1: u8,
    pub low_crit: Option<f32>,
    pub low_warn: Option<f32>,
    pub high_warn: Option<f32>,
    pub high_crit: Option<f32>,
    pub na: bool,
    pub history: Vec<f32>,
}

/// The SDR calibration fields a sensor of this kind would carry on a real
/// board, chosen so that `mechanics::sensor_reading` gives back `value`.
/// Fans count 25 RPM per count, temperatures and powers one unit per count,
/// and voltages/currents are hundredths: `(M * raw + B) * 10^-2`.
fn default_sdr(kind: Kind, value: f32) -> (u8, i32, i32, i8, i8) {
    match kind {
        Kind::Fan => {
            let raw = (value / 25.0).round().clamp(0.0, 255.0) as u8;
            (raw, 25, 0, 0, 0)
        }
        Kind::Temp | Kind::Power | Kind::Other => {
            let raw = value.round().clamp(0.0, 255.0) as u8;
            (raw, 1, 0, 0, 0)
        }
        Kind::Voltage | Kind::Current => {
            let cents = (value * 100.0).round().max(0.0) as i32;
            for m in 1..=10 {
                if cents % m == 0 && cents / m <= 255 {
                    return ((cents / m) as u8, m, 0, 0, -2);
                }
            }
            // too many hundredths for M to carry alone: put the rest in B
            ((cents - 255).clamp(0, 255) as u8, 1, 255, 0, -2)
        }
    }
}

impl Sensor {
    pub fn new(name: &str, kind: Kind, reading: f32, scale_min: f32, scale_max: f32) -> Self {
        let (raw, m, b, bexp, rexp) = default_sdr(kind, reading);
        let value = crate::mechanics::sensor_reading(m, b, bexp, rexp, 0, raw) as f32;
        Self {
            name: name.to_string(),
            number: 0,
            lun: 0,
            kind,
            reading: value,
            scale_min,
            scale_max,
            raw,
            m,
            b,
            bexp,
            rexp,
            linearization: 0,
            units1: 0x00,
            low_crit: None,
            low_warn: None,
            high_warn: None,
            high_crit: None,
            na: false,
            history: vec![value],
        }
    }

    /// What the gauge tooltip says: the SDR record behind the number.
    pub fn sdr_note(&self) -> String {
        format!(
            "SDR: raw {} x M {} + B {} x 10^{} , x 10^{} (linearisation {}, {} reading) = {}",
            self.raw,
            self.m,
            self.b,
            self.bexp,
            self.rexp,
            self.linearization,
            if crate::mechanics::reading_is_unsigned(self.units1) {
                "unsigned"
            } else {
                "signed"
            },
            self.reading
        )
    }
    pub fn warn(mut self, low_warn: f32, high_warn: f32) -> Self {
        self.low_warn = Some(low_warn);
        self.high_warn = Some(high_warn);
        self
    }
    pub fn crit(mut self, low_crit: f32, high_crit: f32) -> Self {
        self.low_crit = Some(low_crit);
        self.high_crit = Some(high_crit);
        self
    }
    pub fn na(mut self) -> Self {
        self.na = true;
        self
    }

    pub fn status(&self) -> Status {
        if self.na {
            return Status::Na;
        }
        let r = self.reading;
        if let Some(c) = self.low_crit {
            if r <= c {
                return Status::Critical;
            }
        }
        if let Some(c) = self.high_crit {
            if r >= c {
                return Status::Critical;
            }
        }
        if let Some(w) = self.low_warn {
            if r <= w {
                return Status::Warning;
            }
        }
        if let Some(w) = self.high_warn {
            if r >= w {
                return Status::Warning;
            }
        }
        Status::Ok
    }

    /// The value as the original prints it in the gauge caption.
    pub fn display(&self) -> String {
        if self.na {
            return "N/A".to_string();
        }
        match self.kind {
            Kind::Temp => {
                let f = self.reading * 9.0 / 5.0 + 32.0;
                format!("{:.1}C/{:.0}F", self.reading, f)
            }
            Kind::Voltage => format!("{:.2}", self.reading),
            Kind::Fan => format!("{:.0}", self.reading),
            Kind::Current => format!("{:.2}", self.reading),
            Kind::Power => format!("{:.0}", self.reading),
            Kind::Other => format!("{:.2}", self.reading),
        }
    }

    /// Lower and upper marks printed in red under a gauge.
    pub fn marks(&self) -> (String, String) {
        let lo = self
            .low_warn
            .or(self.low_crit)
            .filter(|v| !(self.kind == Kind::Temp && *v <= 0.05))
            .map(|v| fmt_unit(v, self.kind))
            .unwrap_or_default();
        let hi = self
            .high_crit
            .or(self.high_warn)
            .map(|v| fmt_unit(v, self.kind))
            .unwrap_or_default();
        (lo, hi)
    }
}

pub fn fmt_unit(v: f32, kind: Kind) -> String {
    match kind {
        Kind::Temp => format!("{:.1}", v),
        Kind::Fan => format!("{:.0}", v),
        _ => format!("{:.2}", v),
    }
}

#[derive(Clone)]
pub struct SelEntry {
    pub id: u32,
    pub severity: Status,
    pub time: String,
    pub sensor_type: String,
    pub desc: String,
    pub maintenance: bool,
    /// The 16 bytes this row was decoded from (`SELRecord.fromRaw` layout).
    pub record: [u8; 16],
}

impl SelEntry {
    /// Decode one raw SEL record exactly as `SELRecord.fromRaw` unpacks it, so
    /// the row number, the timestamp and the sensor type come off the wire
    /// instead of being typed in. Severity and the description text still come
    /// from the caller: in the original those are built by the event table in
    /// `SensorTypeCodeSingleton`, which this build does not reproduce.
    pub fn from_record(
        record: [u8; 16],
        severity: Status,
        desc: &str,
        maintenance: bool,
    ) -> Self {
        let rec = crate::mechanics::sel_record(&record).expect("16-byte SEL record");
        let time = chrono::Local
            .timestamp_opt(rec.timestamp as i64, 0)
            .single()
            .map(|t| t.format("%Y-%m-%d %H:%M:%S").to_string())
            .unwrap_or_default();
        Self {
            id: rec.id as u32,
            severity,
            time,
            sensor_type: crate::mechanics::sensor_type_name(rec.sensor_type).to_string(),
            desc: desc.to_string(),
            maintenance,
            record,
        }
    }
}

#[derive(Clone)]
pub struct PsuRow {
    pub label: String,
    pub ps1: String,
    pub ps2: String,
}

#[derive(Clone)]
pub struct FruGroup {
    pub title: String,
    pub rows: Vec<(String, String)>,
}

#[derive(Clone)]
pub struct UserAccount {
    pub id: u8,
    pub name: String,
    pub privilege: String,
    pub net: bool,
    pub sol: bool,
    pub enabled: bool,
}

#[derive(Clone)]
pub struct TrapReceiver {
    pub ip: String,
    pub mac: String,
}

#[derive(Clone)]
pub struct LanCfg {
    pub dhcp: bool,
    pub ip: String,
    pub mask: String,
    pub gateway: String,
    pub mac: String,
    pub hostname: String,
    pub vlan: bool,
    pub vlan_id: String,
    pub rmcp_port: String,
    pub iface: usize, // 0 dedicated, 1 share, 2 failover
    pub active_iface: String,
    pub link: String,
    pub ipv6_on: bool,
    pub ipv6_dhcp: usize, // 0 disabled, 1 stateless, 2 stateful
    pub ipv6_addr: String,
    pub snmp_community: String,
    pub traps: Vec<TrapReceiver>,
    pub ntp_on: bool,
    pub timezone: String,
    pub ntp1: String,
    pub ntp2: String,
    pub dst: bool,
    pub rakp: bool,
}

#[derive(Clone)]
pub struct Bmc {
    pub board_model: String,
    pub fw_rev: String,
    pub ipmi_rev: String,
    pub bios: String,
    pub cpld: String,
    pub bmc_mode: String,
    pub powered: bool,
    pub acpi: String,
    pub uid_blink: bool,
    pub fan_mode: usize,
    pub boot_option: usize,
    pub sensors: Vec<Sensor>,
    pub psu: Vec<PsuRow>,
    pub fru: Vec<FruGroup>,
    pub sel: Vec<SelEntry>,
    pub users: Vec<UserAccount>,
    pub lan: LanCfg,
    pub sel_version: String,
    pub sel_free_space: u32,
    pub sel_recent_added: String,
    pub sel_recent_erased: String,
    pub vm_mounted: bool,
    pub vm_share: String,
    pub vm_path: String,
}

#[derive(Clone)]
pub struct System {
    pub id: u32,
    pub name: String,
    pub ip: String,
    pub description: String,
    /// The login name last used on this system (remembered, never the password).
    pub user: String,
    pub demo: bool,
    pub bmc: Bmc,
}

/// A system the person added: same shape as the samples, but every value
/// that would come from the board starts empty until the board is read.
pub fn live_system(id: u32, name: &str, ip: &str, desc: &str, user: &str) -> System {
    let mut sys = sample_systems().remove(0);
    sys.id = id;
    sys.name = name.to_string();
    sys.ip = ip.to_string();
    sys.description = desc.to_string();
    sys.user = user.to_string();
    sys.demo = false;
    let b = &mut sys.bmc;
    for s in [&mut b.board_model, &mut b.fw_rev, &mut b.ipmi_rev, &mut b.bios, &mut b.cpld, &mut b.bmc_mode, &mut b.acpi] {
        s.clear();
    }
    b.powered = false;
    b.uid_blink = false;
    b.sensors.clear();
    b.psu.clear();
    b.fru.clear();
    b.sel.clear();
    b.users.clear();
    b.sel_version.clear();
    b.sel_free_space = 0;
    b.sel_recent_added.clear();
    b.sel_recent_erased.clear();
    b.vm_mounted = false;
    b.vm_share.clear();
    b.vm_path.clear();
    let l = &mut b.lan;
    l.ip = ip.to_string();
    for s in [&mut l.mask, &mut l.gateway, &mut l.mac, &mut l.hostname, &mut l.vlan_id, &mut l.active_iface, &mut l.link, &mut l.ipv6_addr, &mut l.snmp_community, &mut l.timezone, &mut l.ntp1, &mut l.ntp2] {
        s.clear();
    }
    l.rmcp_port = "623".into();
    l.traps.clear();
    sys
}

#[derive(Clone)]
pub struct Group {
    pub name: String,
    pub description: String,
    pub members: Vec<u32>,
}

/// The board's code for each entry of `FAN_MODES` (None: no known code).
pub const FAN_MODE_CODES: [Option<u8>; 8] = [Some(0), Some(1), Some(4), Some(2), Some(3), Some(5), None, None];

pub const FAN_MODES: [&str; 8] = [
    "Standard",
    "Full",
    "Heavy IO",
    "Optimal",
    "PUE2 Opt",
    "PUE3 Opt",
    "Liquid",
    "Smart",
];

pub const BOOT_OPTIONS: [&str; 8] = [
    "None",
    "UEFI PXE",
    "UEFI Hard Disk",
    "UEFI CD/DVD",
    "UEFI BIOS Setup",
    "UEFI Diagnostic",
    "UEFI Removable Media",
    "Legacy PXE",
];

pub const PRIVILEGES: [&str; 4] = ["User", "Operator", "Administrator", "No Access"];

fn ts(minutes_ago: i64) -> String {
    (Local::now() - Duration::minutes(minutes_ago))
        .format("%Y-%m-%d %H:%M:%S")
        .to_string()
}

fn sensors_x12(cpu1: f32, cpu2: f32) -> Vec<Sensor> {
    vec![
        Sensor::new("FAN1", Kind::Fan, 4200.0, 0.0, 6000.0)
            .warn(600.0, 5500.0)
            .crit(200.0, 5900.0),
        Sensor::new("FAN2", Kind::Fan, 4100.0, 0.0, 6000.0)
            .warn(600.0, 5500.0)
            .crit(200.0, 5900.0),
        Sensor::new("FAN3", Kind::Fan, 4150.0, 0.0, 6000.0)
            .warn(600.0, 5500.0)
            .crit(200.0, 5900.0),
        Sensor::new("FAN4", Kind::Fan, 0.0, 0.0, 6000.0)
            .warn(600.0, 5500.0)
            .na(),
        Sensor::new("FAN5", Kind::Fan, 3900.0, 0.0, 6000.0)
            .warn(600.0, 5500.0)
            .crit(200.0, 5900.0),
        Sensor::new("FAN6", Kind::Fan, 3950.0, 0.0, 6000.0)
            .warn(600.0, 5500.0)
            .crit(200.0, 5900.0),
        Sensor::new("FANA", Kind::Fan, 4300.0, 0.0, 6000.0)
            .warn(600.0, 5500.0)
            .crit(200.0, 5900.0),
        Sensor::new("FANB", Kind::Fan, 4250.0, 0.0, 6000.0)
            .warn(600.0, 5500.0)
            .crit(200.0, 5900.0),
        Sensor::new("VcpuVRM", Kind::Voltage, 1.82, 0.0, 2.5).warn(1.71, 1.93),
        Sensor::new("Vcpu1VCCIO", Kind::Voltage, 1.01, 0.0, 2.5).warn(0.95, 1.07),
        Sensor::new("Vcpu2VCCIO", Kind::Voltage, 1.05, 0.0, 2.5).warn(0.95, 1.07),
        Sensor::new("Vcpu1VDDQ", Kind::Voltage, 1.22, 0.0, 2.5).warn(1.16, 1.28),
        Sensor::new("Vcpu2VDDQ", Kind::Voltage, 1.22, 0.0, 2.5).warn(1.16, 1.28),
        Sensor::new("1.0V BMC", Kind::Voltage, 1.01, 0.0, 2.5).warn(0.95, 1.07),
        Sensor::new("1.05V PCH", Kind::Voltage, 1.05, 0.0, 2.5).warn(0.99, 1.11),
        Sensor::new("P1V8_PCH", Kind::Voltage, 1.79, 0.0, 2.5).warn(1.71, 1.89),
        Sensor::new("PVNN_PCH", Kind::Voltage, 0.99, 0.0, 2.5).warn(0.93, 1.05),
        Sensor::new("P1V05_PCH", Kind::Voltage, 1.05, 0.0, 2.5).warn(0.99, 1.11),
        Sensor::new("3.3V", Kind::Voltage, 3.31, 0.0, 5.0).warn(3.14, 3.46),
        Sensor::new("5V", Kind::Voltage, 5.02, 0.0, 7.0).warn(4.75, 5.25),
        Sensor::new("12V", Kind::Voltage, 12.10, 0.0, 15.0).warn(11.40, 12.60),
        Sensor::new("VBAT", Kind::Voltage, 3.05, 0.0, 5.0).warn(2.70, 3.30),
        Sensor::new("CPU1 Temp", Kind::Temp, cpu1, 0.0, 100.0)
            .warn(0.0, 85.0)
            .crit(0.0, 95.0),
        Sensor::new("CPU2 Temp", Kind::Temp, cpu2, 0.0, 100.0)
            .warn(0.0, 85.0)
            .crit(0.0, 95.0),
        Sensor::new("PCH Temp", Kind::Temp, 52.0, 0.0, 100.0)
            .warn(0.0, 90.0)
            .crit(0.0, 95.0),
        Sensor::new("System Temp", Kind::Temp, 31.0, 0.0, 100.0)
            .warn(0.0, 80.0)
            .crit(0.0, 90.0),
        Sensor::new("CPU1 VRM Temp", Kind::Temp, 50.0, 0.0, 120.0)
            .warn(0.0, 95.0)
            .crit(0.0, 105.0),
        Sensor::new("CPU2 VRM Temp", Kind::Temp, 49.0, 0.0, 120.0)
            .warn(0.0, 95.0)
            .crit(0.0, 105.0),
        Sensor::new("DIMMG1 Temp", Kind::Temp, 38.0, 0.0, 100.0)
            .warn(0.0, 85.0)
            .crit(0.0, 95.0),
        Sensor::new("DIMMH2 Temp", Kind::Temp, 40.0, 0.0, 100.0)
            .warn(0.0, 85.0)
            .crit(0.0, 95.0),
    ]
}

fn psu_rows(powered: bool) -> Vec<PsuRow> {
    let on = if powered { "on" } else { "off" };
    let r = |l: &str, a: &str, b: &str| PsuRow {
        label: l.to_string(),
        ps1: a.to_string(),
        ps2: b.to_string(),
    };
    vec![
        r("Status", on, on),
        r("Input Voltage", "118.75 V", "118.50 V"),
        r("Input Current", "1.1 A", "1.0 A"),
        r("Max Output Vol.", "12.12 V", "12.10 V"),
        r("Max Output Curr.", "9.4 A", "9.1 A"),
        r("Temperature 1", "36.0C/97F", "37.0C/99F"),
        r("Temperature 2", "47.0C/117F", "34.0C/93F"),
        r("Fan 1", "4192 RPM", "4104 RPM"),
        r("Fan 2", "0 RPM", "N/A"),
        r("Max Output Power", "114 W", "110 W"),
        r("Input Power", "132 W", "126 W"),
        r("PMBus Revision", "0x22", "0x22"),
        r("PWS Serial Number", "P1K7ACF49R11", "P1K7ACF49R12"),
    ]
}

fn users_sample() -> Vec<UserAccount> {
    vec![
        UserAccount {
            id: 1,
            name: "Anonymous".into(),
            privilege: "Reserved".into(),
            net: false,
            sol: false,
            enabled: true,
        },
        UserAccount {
            id: 2,
            name: "ADMIN".into(),
            privilege: "Administrator".into(),
            net: true,
            sol: true,
            enabled: true,
        },
        UserAccount {
            id: 3,
            name: "user3".into(),
            privilege: "Operator".into(),
            net: true,
            sol: true,
            enabled: true,
        },
        UserAccount {
            id: 4,
            name: "user4".into(),
            privilege: "User".into(),
            net: true,
            sol: false,
            enabled: true,
        },
    ]
}

fn lan_sample(ip: &str, mac: &str, hostname: &str, gateway: &str) -> LanCfg {
    LanCfg {
        dhcp: false,
        ip: ip.to_string(),
        mask: "255.255.0.0".into(),
        gateway: gateway.to_string(),
        mac: mac.to_string(),
        hostname: hostname.to_string(),
        vlan: false,
        vlan_id: String::new(),
        rmcp_port: crate::mechanics::DEFAULT_RMCP_PORT.to_string(),
        iface: 0,
        active_iface: "Dedicate".into(),
        link: "Auto Negotiation".into(),
        ipv6_on: false,
        ipv6_dhcp: 0,
        ipv6_addr: "IP6 Address List".into(),
        snmp_community: "public".into(),
        traps: (0..5)
            .map(|i| TrapReceiver {
                ip: if i == 0 {
                    "10.147.33.41".to_string()
                } else {
                    "0.0.0.0".to_string()
                },
                mac: "00:00:00:00:00:00".to_string(),
            })
            .collect(),
        ntp_on: true,
        timezone: "(GMT+02:00) Athens".into(),
        ntp1: "pool.ntp.org".into(),
        ntp2: "time.google.com".into(),
        dst: true,
        rakp: false,
    }
}

fn sel_sample() -> Vec<SelEntry> {
    // (severity, minutes ago, sensor type code, event type, assert, description, maintenance)
    // The type codes are the ones the original's own table uses: 0x01 Temperature,
    // 0x04 Fan, 0x08 Power Supply, 0x09 Power Unit, 0x0C Memory, 0x0D Drive Slot,
    // 0x0F System Firmware, 0x12 System Event, 0xC0 OEM.
    let rows: Vec<(Status, i64, u8, u8, bool, &str, bool)> = vec![
        (
            Status::Warning,
            1,
            0x0C,
            0x6F,
            true,
            "[Memory Error] NVMDIMM boot related warning, (P1-DIMMA2) - Assert",
            false,
        ),
        (
            Status::Ok,
            3,
            0xC0,
            0x6F,
            true,
            "[OEM] Invalid Username or Password - Assert",
            false,
        ),
        (
            Status::Ok,
            4,
            0xC0,
            0x6F,
            true,
            "[OEM] Invalid Username or Password - Assert",
            false,
        ),
        (
            Status::Warning,
            45,
            0x08,
            0x6F,
            true,
            "Power supply PS1 Failure detected - Assert",
            false,
        ),
        (
            Status::Ok,
            47,
            0x08,
            0x6F,
            false,
            "Power supply PS1 Failure detected - Deassert",
            false,
        ),
        (
            Status::Ok,
            60,
            0x0D,
            0x6F,
            true,
            "[OEM] Slot 1 Installed - Assert",
            false,
        ),
        (
            Status::Ok,
            61,
            0x0D,
            0x6F,
            true,
            "[OEM] Slot 2 Installed - Assert",
            false,
        ),
        (
            Status::Ok,
            90,
            0x0D,
            0x6F,
            false,
            "[OEM] Slot 2 Removed - Assert",
            false,
        ),
        (
            Status::Warning,
            120,
            0x01,
            0x01,
            true,
            "CPU1 Temp Upper Warning - Assert",
            false,
        ),
        (
            Status::Ok,
            121,
            0x01,
            0x01,
            false,
            "CPU1 Temp Upper Warning - Deassert",
            false,
        ),
        (
            Status::Critical,
            200,
            0x09,
            0x6F,
            true,
            "Power supply redundancy lost - Assert",
            false,
        ),
        (
            Status::Ok,
            201,
            0x09,
            0x6F,
            false,
            "Power supply redundancy restored - Deassert",
            false,
        ),
        (
            Status::Ok,
            600,
            0x12,
            0x6F,
            true,
            "System boot completed - Assert",
            false,
        ),
        (
            Status::Ok,
            1200,
            0x04,
            0x01,
            false,
            "FAN4 lower non-recoverable - Deassert",
            false,
        ),
        (
            Status::Ok,
            1500,
            0x0F,
            0x6F,
            true,
            "BMC firmware update completed, maintenance record",
            true,
        ),
    ];
    let stamp_now = Local::now().timestamp();
    rows.into_iter()
        .enumerate()
        .map(|(i, (sev, mins, code, ev_type, assert, desc, maint))| {
            // A record as the BMC writes it: 16 bytes, id little-endian,
            // seconds since 1970, generator 0x20 0x00, evm rev 0x04.
            let rec = crate::mechanics::SelRecord {
                id: (i + 1) as u16,
                record_type: 0x02,
                timestamp: (stamp_now - mins * 60) as u32,
                generator_id: [0x20, 0x00],
                evm_rev: 0x04,
                sensor_type: code,
                sensor_number: (i + 1) as u8,
                deasserted: !assert,
                event_type: ev_type,
                event_data: [0xFF, 0x01, 0xFF],
            };
            let bytes = crate::mechanics::sel_record_bytes(&rec);
            SelEntry::from_record(bytes, sev, desc, maint)
        })
        .collect()
}

fn fru_sample(board: &str) -> Vec<FruGroup> {
    vec![
        FruGroup {
            title: "Chassis".into(),
            rows: vec![
                ("Chassis Type".into(), "Rack Mount Chassis".into()),
                ("Chassis Part Number".into(), "CSE-829U-000".into()),
                ("Chassis Serial Number".into(), "C829UAA17R00215".into()),
            ],
        },
        FruGroup {
            title: "Board".into(),
            rows: vec![
                ("Board Manufacturer".into(), "Sample Systems Inc.".into()),
                ("Board Product Name".into(), board.into()),
                ("Board Serial Number".into(), "ZM21AS012345".into()),
                ("Board Part Number".into(), "MBD-X12-000".into()),
                ("Board FRU File ID".into(), "1.02".into()),
            ],
        },
        FruGroup {
            title: "Product".into(),
            rows: vec![
                ("Product Manufacturer".into(), "Sample Systems Inc.".into()),
                ("Product Name".into(), "2U Rack Server".into()),
                ("Product Part Number".into(), "SYS-620U-TR".into()),
                ("Product Version".into(), "1.0".into()),
                ("Product Serial Number".into(), "S512345X6700123".into()),
                ("Asset Tag".into(), "rack-b-row-4".into()),
            ],
        },
    ]
}

fn make_system(
    id: u32,
    name: &str,
    ip: &str,
    desc: &str,
    board: &str,
    fw: &str,
    cpu1: f32,
    cpu2: f32,
    powered: bool,
) -> System {
    let gateway = {
        let mut parts: Vec<&str> = ip.split('.').collect();
        if parts.len() == 4 {
            parts[3] = "250";
            parts.join(".")
        } else {
            "10.0.0.250".to_string()
        }
    };
    System {
        id,
        name: name.to_string(),
        ip: ip.to_string(),
        description: desc.to_string(),
        user: String::new(),
        demo: true,
        bmc: Bmc {
            board_model: board.to_string(),
            fw_rev: fw.to_string(),
            ipmi_rev: "2.0".into(),
            bios: "3.4".into(),
            cpld: "01.02.03".into(),
            bmc_mode: "Normal".into(),
            powered,
            acpi: if powered {
                "S0/G0: working".into()
            } else {
                "S5/G2: soft-off".into()
            },
            uid_blink: false,
            fan_mode: 0,
            boot_option: 0,
            sensors: sensors_x12(cpu1, cpu2),
            psu: psu_rows(powered),
            fru: fru_sample(board),
            sel: sel_sample(),
            users: users_sample(),
            lan: lan_sample(
                ip,
                "AC:1F:6B:3D:EA:CC",
                &format!("bmc-{}", ip.replace('.', "-")),
                &gateway,
            ),
            sel_version: "1.5".into(),
            sel_free_space: 65535,
            sel_recent_added: ts(1),
            sel_recent_erased: ts(2000),
            vm_mounted: false,
            vm_share: "10.147.160.10".into(),
            vm_path: "/images/ubuntu-24.04.iso".into(),
        },
    }
}

pub fn sample_systems() -> Vec<System> {
    vec![
        make_system(
            1,
            "10.147.160.7 - X12DPU",
            "10.147.160.7",
            "Rack server, lab",
            "X12DPU",
            "01.73.15",
            47.0,
            45.0,
            true,
        ),
        make_system(
            2,
            "10.147.33.134 - X10DRFR",
            "10.147.33.134",
            "Storage node",
            "X10DRFR",
            "3.4",
            51.0,
            49.0,
            true,
        ),
        make_system(
            3,
            "10.163.55.53 - H12SSW",
            "10.163.55.53",
            "GPU node",
            "H12SSW-NT",
            "01.02.08",
            58.0,
            57.0,
            false,
        ),
        make_system(
            4,
            "10.163.55.151 - X12SPA",
            "10.163.55.151",
            "Office hypervisor",
            "X12SPA-TF",
            "01.04.02",
            39.0,
            38.0,
            true,
        ),
    ]
}

pub fn sample_groups(systems: &[System]) -> Vec<Group> {
    let all: Vec<u32> = systems.iter().map(|s| s.id).collect();
    vec![
        Group {
            name: "IPMI Domain".into(),
            description: "All managed systems".into(),
            members: all,
        },
        Group {
            name: "Lab".into(),
            description: "Test and staging hardware".into(),
            members: systems.iter().filter(|s| s.id <= 2).map(|s| s.id).collect(),
        },
        Group {
            name: "Production".into(),
            description: "Client facing machines".into(),
            members: systems
                .iter()
                .filter(|s| s.id == 4)
                .map(|s| s.id)
                .collect(),
        },
    ]
}

/// Small deterministic wobble so a refresh visibly changes readings.
pub fn jitter_now(bmc: &mut Bmc) {
    let seed = Local::now().timestamp_millis() as u64;
    jitter(bmc, seed);
}

pub fn jitter(bmc: &mut Bmc, seed: u64) {
    let mut state = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
    for s in bmc.sensors.iter_mut() {
        if s.na {
            continue;
        }
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let r = ((state >> 33) as f32 / (u32::MAX as f32 / 2.0)) - 0.5; // -0.5..0.5
        // A refresh is a fresh raw count from the BMC, not a nudged float:
        // move the count and let the SDR calibration produce the reading again.
        let step = match s.kind {
            Kind::Fan => (r * 3.0).round() as i32,     // +/-3 counts = +/-75 RPM at M=25
            Kind::Temp => (r * 1.2).round() as i32,    // +/-1 C
            Kind::Voltage => (r * 2.0).round() as i32, // +/-2 hundredths of a volt
            _ => (r * 4.0).round() as i32,
        };
        s.raw = (s.raw as i32 + step).clamp(0, 255) as u8;
        s.reading = crate::mechanics::sensor_reading(
            s.m,
            s.b,
            s.bexp,
            s.rexp,
            s.linearization,
            s.raw,
        ) as f32;
        s.reading = s.reading.clamp(s.scale_min, s.scale_max);
        s.history.push(s.reading);
        if s.history.len() > 40 {
            s.history.remove(0);
        }
    }
}
