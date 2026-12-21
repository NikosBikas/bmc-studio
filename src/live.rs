//! Reading a real board into the model the pages draw.
//!
//! Every function here needs an open session (`Session::client`); the pages
//! call them only when the Login page has connected to an actual BMC. The
//! sample systems keep their generated data.

use crate::i18n::t;
use crate::ipmi_cmds;
use crate::mechanics;
use crate::model::{FruGroup, Kind, PsuRow, Sensor, System, UserAccount};
use crate::Session;

fn client<'a>(sess: &'a mut Session) -> Result<&'a mut crate::ipmi::Client, String> {
    let busy = sess.live_job.is_some();
    sess.client.as_mut().ok_or_else(|| {
        if busy {
            t("the board is still answering the previous request; try again in a moment").to_string()
        } else {
            t("not connected to a board").to_string()
        }
    })
}

/// A board read running on its own thread, so the window never waits on
/// the network. The session's client travels to the thread and back.
pub struct LiveJob {
    pub what: &'static str,
    rx: std::sync::mpsc::Receiver<JobDone>,
}

/// A board action (power, LED, fan mode…) run on its own thread like the
/// reads, so a slow BMC never freezes the window.
pub type ActionFn = Box<dyn FnOnce(&mut System, &mut Session) -> Result<String, String> + Send>;

/// An action clicked while another request was running; it starts as soon
/// as that one is back. `fail` prefixes an error message.
pub struct Pending {
    pub label: &'static str,
    pub fail: String,
    pub run: ActionFn,
}

/// True when the app has a session with the board, even while a request
/// holds the connection.
pub fn connected(sess: &Session) -> bool {
    sess.client.is_some() || sess.live_job.is_some()
}

/// Runs `run` against the board in the background (or after the request in
/// progress). The result lands in the status line.
pub fn start_action(sys: &System, sess: &mut Session, label: &'static str, fail: &str, run: ActionFn) {
    if let Some(why) = crate::fwupdate::lock_reason(sess) {
        sess.status = why;
        return;
    }
    if sess.live_job.is_some() {
        sess.status = crate::tr!("{label}: waiting for the board…", label = label);
        sess.pending = Some(Pending { label, fail: fail.to_string(), run });
        return;
    }
    let Some(c) = sess.client.take() else {
        sess.status = crate::tr!("{fail}: not connected to a board", fail = fail);
        return;
    };
    let mut copy = sys.clone();
    let login = sess.login_id.clone();
    let fail = fail.to_string();
    let (tx, rx) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new().name(format!("board-{label}")).spawn(move || {
        let mut tmp = crate::Session::new(crate::Page::Login, true);
        tmp.client = Some(c);
        tmp.login_id = login;
        let result = run(&mut copy, &mut tmp).map_err(|e| format!("{fail}: {e}"));
        read_power(&mut copy, &mut tmp);
        let _ = tx.send(JobDone { client: tmp.client.take(), bmc: copy.bmc, result });
    });
    match spawned {
        Ok(_) => {
            sess.live_job = Some(LiveJob { what: "action", rx });
            sess.status = format!("{label}…");
        }
        Err(e) => sess.status = crate::tr!("cannot start a worker: {e}", e = e),
    }
}

/// The power state, read at the end of every request (cheap, and keeps the
/// on/off shown in the app current).
fn read_power(sys: &mut System, sess: &mut Session) {
    if let Some(c) = sess.client.as_mut() {
        if let Ok(ch) = ipmi_cmds::get_chassis_status(c) {
            sys.bmc.powered = ch.powered;
            sys.bmc.acpi = ch.state;
        }
    }
}

struct JobDone {
    client: Option<crate::ipmi::Client>,
    bmc: crate::model::Bmc,
    result: Result<String, String>,
}

/// Starts reading `what` ("sensors", "readings", "sel", "users", "lan",
/// "fru"). False when nothing could start (no session, or one is running).
pub fn start_job(sys: &System, sess: &mut Session, what: &'static str) -> bool {
    if sess.live_job.is_some() {
        return false;
    }
    let Some(c) = sess.client.take() else { return false };
    let mut copy = sys.clone();
    let login = sess.login_id.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name(format!("board-{what}"))
        .spawn(move || {
            let mut tmp = crate::Session::new(crate::Page::Login, true);
            tmp.client = Some(c);
            tmp.login_id = login;
            let ch = LAN_CHANNEL;
            let result = match what {
                "sensors" => load_sensors(&mut copy, &mut tmp).map(|n| crate::tr!("Read {n} sensors from the board", n = n)),
                "readings" => refresh_readings(&mut copy, &mut tmp).map(|n| crate::tr!("Refreshing sensors' status completed ({n} sensors)", n = n)),
                // Event names come from the cached sensor records; no
                // sensor values are read first.
                "sel" => load_sel(&mut copy, &mut tmp).map(|n| crate::tr!("Read {n} events from the board", n = n)),
                // Keeps an idle session open (boards drop it after about a
                // minute), so the next click does not wait for a new login.
                "ping" => match tmp.client.as_mut() {
                    Some(c) => ipmi_cmds::get_device_id(c).map(|_| String::new()),
                    None => Err("not connected".into()),
                },
                "users" => load_users(&mut copy, &mut tmp, ch).map(|n| crate::tr!("Read {n} user slots from the board", n = n)),
                "lan" => load_lan(&mut copy, &mut tmp, ch),
                "fru" => load_fru(&mut copy, &mut tmp).map(|n| crate::tr!("Reading FRU data done ({n} areas)", n = n)),
                _ => Err(format!("unknown read {what}")),
            };
            read_power(&mut copy, &mut tmp);
            let _ = tx.send(JobDone { client: tmp.client.take(), bmc: copy.bmc, result });
        });
    match spawned {
        Ok(_) => {
            sess.live_job = Some(LiveJob { what, rx });
            if what != "readings" && what != "ping" {
                sess.status = t("Reading from the board…").into();
            }
            true
        }
        Err(e) => {
            sess.status = crate::tr!("cannot start a worker: {e}", e = e);
            false
        }
    }
}

/// Takes a finished read back: the client returns to the session and the
/// part of the model that was read replaces the old one.
pub fn poll_job(sys: &mut System, sess: &mut Session) -> bool {
    let Some(job) = sess.live_job.as_ref() else { return false };
    let done = match job.rx.try_recv() {
        Ok(d) => d,
        Err(std::sync::mpsc::TryRecvError::Empty) => return false,
        Err(std::sync::mpsc::TryRecvError::Disconnected) => {
            sess.live_job = None;
            sess.status = t("the board read stopped unexpectedly; log in again").into();
            return true;
        }
    };
    let what = job.what;
    sess.live_job = None;
    sess.client = done.client;
    let b = done.bmc;
    // Every request ends with a power state read.
    sys.bmc.powered = b.powered;
    sys.bmc.acpi = b.acpi.clone();
    match what {
        "action" => {
            sys.bmc.uid_blink = b.uid_blink;
            sys.bmc.fan_mode = b.fan_mode;
            sys.bmc.sel = b.sel;
            sys.bmc.sel_recent_erased = b.sel_recent_erased;
        }
        "sensors" | "readings" => {
            sys.bmc.sensors = b.sensors;
            sys.bmc.psu = b.psu;
        }
        "sel" => {
            if !b.sensors.is_empty() {
                sys.bmc.sensors = b.sensors;
                sys.bmc.psu = b.psu;
            }
            sys.bmc.sel = b.sel;
            sys.bmc.sel_version = b.sel_version;
            sys.bmc.sel_free_space = b.sel_free_space;
            sys.bmc.sel_recent_added = b.sel_recent_added;
            sys.bmc.sel_recent_erased = b.sel_recent_erased;
        }
        "users" => sys.bmc.users = b.users,
        "lan" => sys.bmc.lan = b.lan,
        "fru" => {
            sys.bmc.fru = b.fru;
            sys.bmc.boot_option = b.boot_option;
            if !b.board_model.is_empty() {
                sys.bmc.board_model = b.board_model;
            }
        }
        _ => {}
    }
    match done.result {
        // The keep-alive is silent either way; a real failure shows on the
        // next read.
        _ if what == "ping" => {}
        Ok(m) => {
            // A refresh the user asked for (its status still says it is
            // reading) shows its result; the periodic one stays quiet.
            let reading = sess.status.starts_with("Reading")
                || sess.status == t("Reading from the board…")
                || sess.status == t("Reading sensor values…");
            if what != "readings" || reading {
                sess.status = m;
            }
        }
        Err(e) if what == "action" => sess.status = e,
        Err(e) => sess.status = crate::tr!("Could not read the board: {e}", e = e),
    }
    // An action clicked meanwhile goes now.
    if let Some(p) = sess.pending.take() {
        start_action(sys, sess, p.label, &p.fail, p.run);
    }
    true
}

/// Fan, temperature, voltage, current, power: the five kinds the gauges draw.
/// The SDR repository, one `Get Sensor Reading` per sensor.
pub fn load_sensors(sys: &mut System, sess: &mut Session) -> Result<usize, String> {
    let list = crate::readings::sensors_from(client(sess)?)?;
    let count = list.len();
    sys.bmc.sensors = list;
    refresh_psu(sys);
    Ok(count)
}

/// The periodic refresh: one `Get Sensor Reading` per known sensor, reusing
/// the calibration read from the SDR, so it is far quicker than a reload.
pub fn refresh_readings(sys: &mut System, sess: &mut Session) -> Result<usize, String> {
    let c = client(sess)?;
    let mut n = 0;
    for s in sys.bmc.sensors.iter_mut().filter(|s| s.number != 0) {
        let Ok(r) = ipmi_cmds::get_sensor_reading_at(c, s.lun, s.number) else { continue };
        let value = mechanics::sensor_reading(s.m, s.b, s.bexp, s.rexp, s.linearization, r.raw) as f32;
        s.raw = r.raw;
        s.reading = value;
        // "Scanning disabled" (the host is off) is not a measurement either.
        s.na = r.unavailable || !r.scanning;
        s.history.push(value);
        if s.history.len() > 120 {
            s.history.remove(0);
        }
        n += 1;
    }
    refresh_psu(sys);
    Ok(n)
}

/// The power supply table is the pair of power sensors when the board has
/// them; otherwise it stays as it was.
fn refresh_psu(sys: &mut System) {
    let rails: Vec<&Sensor> = sys
        .bmc
        .sensors
        .iter()
        .filter(|s| s.kind == Kind::Power)
        .collect();
    if rails.is_empty() {
        return;
    }
    let mut rows = Vec::new();
    for r in rails.iter().take(4) {
        rows.push(PsuRow {
            label: r.name.clone(),
            ps1: format!("{:.0} W", r.reading),
            ps2: String::new(),
        });
    }
    sys.bmc.psu = rows;
}

#[derive(Clone, Copy)]
pub enum Power {
    Up,
    Down,
    Cycle,
    Reset,
    Graceful,
}

pub fn power(sys: &mut System, sess: &mut Session, action: Power) -> Result<String, String> {
    let c = client(sess)?;
    // The verb in English for the log, and as the status line shows it.
    let (code, verb, shown) = match action {
        Power::Up => (ipmi_cmds::POWER_UP, "power up", t("power up")),
        Power::Down => (ipmi_cmds::POWER_DOWN, "power down", t("power down")),
        Power::Cycle => (ipmi_cmds::POWER_CYCLE, "power cycle", t("power cycle")),
        Power::Reset => (ipmi_cmds::HARD_RESET, "hard reset", t("hard reset")),
        Power::Graceful => (ipmi_cmds::SOFT_SHUTDOWN, "graceful shutdown", t("graceful shutdown")),
    };
    // Every power command is written down, so one can always be traced.
    crate::store::log(&format!("{} chassis control: {verb} (code {code}) sent", sys.ip));
    ipmi_cmds::chassis_control(c, code)?;
    // The board acts on it; the status is what it reports now.
    let want_on = !matches!(action, Power::Down | Power::Graceful);
    for _ in 0..8 {
        std::thread::sleep(std::time::Duration::from_millis(1000));
        if let Ok(ch) = ipmi_cmds::get_chassis_status(c) {
            sys.bmc.powered = ch.powered;
            sys.bmc.acpi = ch.state;
            if ch.powered == want_on {
                break;
            }
        }
    }
    Ok(crate::tr!("Chassis Control: {verb} sent to {ip}", verb = shown, ip = sys.ip))
}

pub fn identify(sys: &mut System, sess: &mut Session, on: bool) -> Result<String, String> {
    let c = client(sess)?;
    // 0 stops the blink; 15 seconds is the interval the original asks for.
    ipmi_cmds::chassis_identify(c, if on { 15 } else { 0 })?;
    sys.bmc.uid_blink = on;
    Ok(if on {
        crate::tr!("Chassis Identify: UID on ({ip})", ip = sys.ip)
    } else {
        crate::tr!("Chassis Identify: UID off ({ip})", ip = sys.ip)
    })
}

/// The boot options list index → the boot flags byte the board keeps.
pub fn set_boot_option(sys: &mut System, sess: &mut Session, index: usize) -> Result<String, String> {
    let c = client(sess)?;
    ipmi_cmds::set_boot_flags(c, index as u8 & 0x0f)?;
    Ok(crate::tr!(
        "Set System Boot Options: {option} ({ip}), valid once",
        option = t(crate::model::BOOT_OPTIONS.get(index).copied().unwrap_or("None")),
        ip = sys.ip
    ))
}

pub fn load_sel(sys: &mut System, sess: &mut Session) -> Result<usize, String> {
    let c = client(sess)?;
    // Sensor names, so events name "CPU1 Temp" instead of a number: from
    // the sensors already read, else straight from the (cached) records.
    let known: std::collections::HashMap<u8, String> = sys
        .bmc
        .sensors
        .iter()
        .filter(|s| s.number != 0)
        .map(|s| (s.number, s.name.clone()))
        .collect();
    let (info, rows) = crate::readings::events(c, known)?;
    let count = rows.len();
    sys.bmc.sel = rows;
    sys.bmc.sel_version = format!(
        "IPMI 2.0, version {}.{}",
        info.version & 0x0f,
        (info.version >> 4) & 0x0f
    );
    sys.bmc.sel_free_space = info.free_space as u32;
    sys.bmc.sel_recent_added = stamp(info.last_add);
    sys.bmc.sel_recent_erased = stamp(info.last_erase);
    Ok(count)
}

pub(crate) fn stamp(seconds: u32) -> String {
    if seconds == 0 {
        return String::new();
    }
    chrono::DateTime::from_timestamp(seconds as i64, 0)
        .map(|t| {
            t.with_timezone(&chrono::Local)
                .format("%Y/%m/%d %H:%M:%S")
                .to_string()
        })
        .unwrap_or_default()
}

pub fn bmc_cold_reset(sys: &mut System, sess: &mut Session) -> Result<String, String> {
    let c = client(sess)?;
    crate::store::log(&format!("{} BMC cold reset sent", sys.ip));
    ipmi_cmds::bmc_cold_reset(c)?;
    Ok(crate::tr!("{ip} is restarting its BMC; connect again in about a minute.", ip = sys.ip))
}

pub fn read_fan_mode(sys: &mut System, sess: &mut Session) -> Result<(), String> {
    let c = client(sess)?;
    let code = ipmi_cmds::get_fan_mode(c)?;
    if let Some(i) = crate::model::FAN_MODE_CODES.iter().position(|m| *m == Some(code)) {
        sys.bmc.fan_mode = i;
    }
    Ok(())
}

pub fn set_fan_mode(sys: &mut System, sess: &mut Session, index: usize) -> Result<String, String> {
    let code = crate::model::FAN_MODE_CODES
        .get(index)
        .copied()
        .flatten()
        .ok_or_else(|| t("this fan mode has no known code for this board").to_string())?;
    let c = client(sess)?;
    crate::store::log(&format!("{} fan mode set to {}", sys.ip, crate::model::FAN_MODES[index]));
    ipmi_cmds::set_fan_mode(c, code)?;
    sys.bmc.fan_mode = index;
    Ok(crate::tr!("Fan mode set to {mode} on {ip}", mode = t(crate::model::FAN_MODES[index]), ip = sys.ip))
}

pub fn clear_intrusion(sys: &mut System, sess: &mut Session) -> Result<String, String> {
    let c = client(sess)?;
    ipmi_cmds::clear_chassis_intrusion(c)?;
    crate::store::log(&format!("{} chassis intrusion cleared", sys.ip));
    Ok(crate::tr!("Chassis intrusion cleared on {ip}", ip = sys.ip))
}

pub fn clear_sel(sys: &mut System, sess: &mut Session) -> Result<String, String> {
    let c = client(sess)?;
    ipmi_cmds::clear_sel(c)?;
    sys.bmc.sel.clear();
    sys.bmc.sel_recent_erased = chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    Ok(t("Clear System Event Log done").into())
}

pub fn load_fru(sys: &mut System, sess: &mut Session) -> Result<usize, String> {
    let c = client(sess)?;
    // The next boot device, so the IPMI Device page shows what the board
    // has, not a default.
    if let Ok(i) = ipmi_cmds::get_boot_option(c) {
        sys.bmc.boot_option = i;
    }
    let fru = ipmi_cmds::read_fru(c)?;
    let mut groups = Vec::new();
    let board: Vec<(String, String)> = [
        ("Manufacturer", &fru.board_manufacturer),
        ("Product", &fru.board_product),
        ("Serial Number", &fru.board_serial),
        ("Part Number", &fru.board_part),
    ]
    .iter()
    .filter(|(_, v)| !v.is_empty())
    .map(|(k, v)| (k.to_string(), (*v).clone()))
    .collect();
    if !board.is_empty() {
        groups.push(FruGroup {
            title: "Board".into(),
            rows: board,
        });
    }
    let product: Vec<(String, String)> = [
        ("Manufacturer", &fru.product_manufacturer),
        ("Product Name", &fru.product_name),
        ("Part Number", &fru.product_part),
        ("Version", &fru.product_version),
        ("Serial Number", &fru.product_serial),
    ]
    .iter()
    .filter(|(_, v)| !v.is_empty())
    .map(|(k, v)| (k.to_string(), (*v).clone()))
    .collect();
    if !product.is_empty() {
        groups.push(FruGroup {
            title: "Product".into(),
            rows: product,
        });
    }
    // The board's own name first (e.g. X10DRi), then the product's.
    if let Some(name) = [&fru.board_product, &fru.product_name].into_iter().find(|v| crate::pages::meaningful(v)) {
        sys.bmc.board_model = name.trim().to_string();
    }
    let count = groups.len();
    sys.bmc.fru = groups;
    Ok(count)
}

pub fn load_users(sys: &mut System, sess: &mut Session, channel: u8) -> Result<usize, String> {
    let c = client(sess)?;
    let list = ipmi_cmds::users(c, channel)?;
    let mut rows = Vec::with_capacity(list.len());
    for u in list {
        rows.push(UserAccount {
            id: u.id,
            name: if u.name.is_empty() {
                "(empty)".into()
            } else {
                u.name
            },
            privilege: mechanics::privilege_name(u.privilege).to_string(),
            net: u.privilege >= 1 && u.privilege != 0x0f,
            sol: u.sol_enabled,
            enabled: u.enabled,
        });
    }
    let count = rows.len();
    sys.bmc.users = rows;
    Ok(count)
}

/// The LAN channel the session runs on; 1 on every Supermicro board seen.
pub const LAN_CHANNEL: u8 = 1;

pub fn load_lan(sys: &mut System, sess: &mut Session, channel: u8) -> Result<String, String> {
    let c = client(sess)?;
    let info = ipmi_cmds::lan_info(c, channel)?;
    let lan = &mut sys.bmc.lan;
    lan.ip = info.ip;
    lan.mask = info.mask;
    lan.gateway = info.gateway;
    lan.mac = info.mac;
    lan.dhcp = info.dhcp;
    lan.vlan = info.vlan.is_some();
    lan.vlan_id = info.vlan.map(|v| v.to_string()).unwrap_or_default();
    lan.rmcp_port = "623".into();
    Ok(t("Get LAN Configuration Parameters succeeded").into())
}

/// Writes the Network tab back to the board.
pub fn save_lan(sys: &mut System, sess: &mut Session, channel: u8) -> Result<String, String> {
    let lan = &sys.bmc.lan;
    let vlan = if lan.vlan {
        Some(
            lan.vlan_id
                .trim()
                .parse::<u16>()
                .map_err(|_| t("the VLAN id is not a number").to_string())?,
        )
    } else {
        None
    };
    let want = ipmi_cmds::LanInfo {
        ip: lan.ip.clone(),
        mask: lan.mask.clone(),
        gateway: lan.gateway.clone(),
        mac: lan.mac.clone(),
        dhcp: lan.dhcp,
        vlan,
    };
    let moved = !want.dhcp && want.ip.trim() != sys.ip.trim();
    ipmi_cmds::set_lan_info(client(sess)?, channel, &want)?;
    Ok(if moved {
        crate::tr!("Network settings saved. The BMC now answers on {ip}; add it under that address.", ip = want.ip.trim())
    } else {
        t("Network settings saved").into()
    })
}

/// Privilege names in the order of `model::PRIVILEGES` → IPMI levels.
pub fn privilege_level(name: &str) -> u8 {
    match name {
        "Callback" => 1,
        "User" => 2,
        "Operator" => 3,
        "Administrator" => 4,
        "OEM" => 5,
        _ => 0x0f,
    }
}

/// Adds a user (first free id from 2, as user 1 is the anonymous user) or
/// changes an existing one: name, password (when given), privilege, SOL,
/// then enables it.
pub fn save_user(
    sys: &mut System,
    sess: &mut Session,
    id: Option<u8>,
    name: &str,
    password: &str,
    privilege: &str,
    sol: bool,
) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err(t("the user name is empty").into());
    }
    let id = match id {
        Some(i) => i,
        None => {
            if sys.bmc.users.iter().any(|u| u.name == name) {
                return Err(crate::tr!("a user named {name} already exists", name = name));
            }
            sys.bmc
                .users
                .iter()
                .find(|u| u.id >= 2 && (u.name.is_empty() || u.name == "(empty)"))
                .map(|u| u.id)
                .ok_or(t("the board has no free user slot"))?
        }
    };
    if id < 2 {
        return Err(t("user 1 is the board's anonymous user and cannot be changed").into());
    }
    let level = privilege_level(privilege);
    let c = client(sess)?;
    ipmi_cmds::set_user_name(c, id, name)?;
    if !password.is_empty() {
        ipmi_cmds::set_user_password(c, id, password)?;
    }
    ipmi_cmds::set_user_access(c, LAN_CHANNEL, id, level)?;
    // SOL is optional on some firmware; the user is still saved without it.
    let sol_ok = ipmi_cmds::set_user_sol(c, LAN_CHANNEL, id, sol).is_ok();
    ipmi_cmds::set_user_enabled(c, id, level != 0x0f)?;
    load_users(sys, sess, LAN_CHANNEL)?;
    Ok(if sol_ok {
        crate::tr!("User {name} saved", name = name)
    } else {
        crate::tr!("User {name} saved (the board did not accept the SOL setting)", name = name)
    })
}

pub fn set_user_enabled(sys: &mut System, sess: &mut Session, id: u8, on: bool) -> Result<String, String> {
    if id < 2 {
        return Err(t("user 1 is the board's anonymous user and cannot be changed").into());
    }
    ipmi_cmds::set_user_enabled(client(sess)?, id, on)?;
    load_users(sys, sess, LAN_CHANNEL)?;
    Ok(if on {
        crate::tr!("User {id} enabled", id = id)
    } else {
        crate::tr!("User {id} disabled", id = id)
    })
}

/// "Deleting" a user the way BMC web pages do: disable it, take its access
/// away and clear the name.
pub fn delete_user(sys: &mut System, sess: &mut Session, id: u8) -> Result<String, String> {
    if id < 2 {
        return Err(t("user 1 is the board's anonymous user and cannot be deleted").into());
    }
    if sess.login_id.trim() == sys.bmc.users.iter().find(|u| u.id == id).map(|u| u.name.as_str()).unwrap_or("") {
        return Err(t("this is the user you are logged in as").into());
    }
    let c = client(sess)?;
    ipmi_cmds::set_user_enabled(c, id, false)?;
    ipmi_cmds::set_user_access(c, LAN_CHANNEL, id, 0x0f)?;
    // Some firmware refuses an empty name; the user is disabled either way.
    let _ = ipmi_cmds::set_user_name(c, id, "");
    load_users(sys, sess, LAN_CHANNEL)?;
    Ok(crate::tr!("User {id} deleted", id = id))
}
