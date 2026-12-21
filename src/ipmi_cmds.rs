//! The IPMI commands the pages need, decoded the way the original decodes them.
//!
//! Field offsets follow `com.supermicro.ipmi.SDRRecord.fromRaw` (record type
//! 01h) and `fromRawSDRType2` (02h), the SEL layout in `SELRecord.fromRaw`, and
//! the IPMI 2.0 command numbers the original's panels call.

use crate::ipmi::Client;
use crate::mechanics;

pub const NETFN_CHASSIS: u8 = 0x00;
pub const NETFN_SENSOR: u8 = 0x04;
pub const NETFN_APP: u8 = 0x06;
pub const NETFN_STORAGE: u8 = 0x0a;
pub const NETFN_TRANSPORT: u8 = 0x0c;
/// Supermicro OEM (what `ipmitool raw 0x30 …` talks to).
pub const NETFN_SUPERMICRO: u8 = 0x30;

// ---------------------------------------------------------------------------
// Device and chassis
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct DeviceId {
    pub device_id: u8,
    pub device_revision: u8,
    pub firmware_major: u8,
    pub firmware_minor: u8,
    pub ipmi_major: u8,
    pub ipmi_minor: u8,
    pub manufacturer: u32,
    pub product: u16,
    pub sdr_repository: bool,
    pub sel: bool,
    pub fru: bool,
}

/// `Get Device ID`, netFn 0x06 cmd 0x01. The answer is the 15-byte block of
/// `IPMI 2.0` §22.1: id, revision, firmware, IPMI version, device support,
/// manufacturer, product id, auxiliary firmware.
pub fn get_device_id(c: &mut Client) -> Result<DeviceId, String> {
    let d = c.command(NETFN_APP, 0x01, &[])?;
    // 11 bytes are mandatory; the 4 auxiliary firmware bytes are optional
    // (IPMI 2.0 §20.1) and not used here.
    if d.len() < 11 {
        return Err(format!(
            "the device id answer was too short ({} bytes: {})",
            d.len(),
            d.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" ")
        ));
    }
    let firmware_major = d[2] & 0x7f;
    // Minor revision is BCD (IPMI 2.0 table 20-2): 0x82 is "82".
    let firmware_minor = (d[3] >> 4) * 10 + (d[3] & 0x0f);
    let ipmi = d[4];
    let support = d[5];
    // The IPMI version byte holds the version number itself (`0x02` is
    // IPMI 2.0), not a major/minor pair.
    let ipmi_major = ipmi & 0x0f;
    let ipmi_minor = 0;
    Ok(DeviceId {
        device_id: d[0],
        device_revision: d[1],
        firmware_major,
        firmware_minor,
        ipmi_major,
        ipmi_minor,
        manufacturer: u32::from_le_bytes([d[6], d[7], d[8], 0]),
        product: u16::from_le_bytes([d[9], d[10]]),
        sdr_repository: support & 0x80 != 0,
        sel: support & 0x20 != 0,
        fru: support & 0x10 != 0,
    })
}

#[derive(Clone, Debug)]
pub struct ChassisStatus {
    pub powered: bool,
    pub power_overload: bool,
    pub interlock: bool,
    pub fault: bool,
    pub control_fault: bool,
    pub restore_policy: String,
    pub state: String,
}

/// `Get Chassis Status`, netFn 0x00 cmd 0x01.
pub fn get_chassis_status(c: &mut Client) -> Result<ChassisStatus, String> {
    let d = c.command(NETFN_CHASSIS, 0x01, &[])?;
    if d.len() < 3 {
        return Err("the chassis status answer was too short".into());
    }
    let cur = d[0];
    let state = match (cur >> 4) & 0x07 {
        0 => "S0/G0: working",
        1 => "S1: sleeping with processor",
        2 => "S2: sleeping",
        3 => "S3: sleeping, memory saved",
        4 => "S4: sleeping, memory not saved",
        5 => "S5/G2: soft off",
        6 => "S4/S5: soft off",
        _ => "G3: mechanical off",
    };
    Ok(ChassisStatus {
        powered: cur & 0x01 != 0,
        power_overload: cur & 0x02 != 0,
        interlock: cur & 0x04 != 0,
        fault: cur & 0x08 != 0,
        control_fault: cur & 0x10 != 0,
        restore_policy: match (d[1] >> 6) & 0x03 {
            0 => "stay off",
            1 => "restore previous state",
            2 => "always power up",
            _ => "unknown",
        }
        .into(),
        state: state.into(),
    })
}

/// `Chassis Control`, netFn 0x00 cmd 0x02. The action numbers are the ones the
/// device page's seven buttons send.
pub fn chassis_control(c: &mut Client, action: u8) -> Result<(), String> {
    c.command(NETFN_CHASSIS, 0x02, &[action]).map(|_| ())
}

pub const POWER_DOWN: u8 = 0;
pub const POWER_UP: u8 = 1;
pub const POWER_CYCLE: u8 = 2;
pub const HARD_RESET: u8 = 3;
pub const DIAGNOSTIC_INTERRUPT: u8 = 4;
pub const SOFT_SHUTDOWN: u8 = 5;

/// `Chassis Identify`, netFn 0x00 cmd 0x04 — the UID button. Zero seconds
/// stops the blink.
pub fn chassis_identify(c: &mut Client, seconds: u8) -> Result<(), String> {
    c.command(NETFN_CHASSIS, 0x04, &[seconds]).map(|_| ())
}

/// `Cold Reset` (App 0x02): restarts the BMC. Also how a BMC left in
/// firmware update mode gets back to normal.
pub fn bmc_cold_reset(c: &mut Client) -> Result<(), String> {
    c.command(NETFN_APP, 0x02, &[]).map(|_| ())
}

/// Supermicro OEM fan mode (0x30/0x45): `00` reads it, `01 <mode>` sets it.
/// Modes as the board numbers them: 0 Standard, 1 Full, 2 Optimal, 3 PUE2,
/// 4 Heavy IO, 5 PUE3.
pub fn get_fan_mode(c: &mut Client) -> Result<u8, String> {
    let d = c.command(NETFN_SUPERMICRO, 0x45, &[0x00])?;
    d.first().copied().ok_or_else(|| "the board sent no fan mode".to_string())
}

pub fn set_fan_mode(c: &mut Client, mode: u8) -> Result<(), String> {
    c.command(NETFN_SUPERMICRO, 0x45, &[0x01, mode]).map(|_| ())
}

/// Supermicro OEM `Clear Chassis Intrusion` (0x30/0x03, no data): resets the
/// intrusion sensor after the case was opened (IPMIView 2.25's button).
pub fn clear_chassis_intrusion(c: &mut Client) -> Result<(), String> {
    c.command(NETFN_SUPERMICRO, 0x03, &[]).map(|_| ())
}

/// The boot flags (IPMI 2.0 table 28-14, parameter 5, data 1 and 2) for an
/// entry of `model::BOOT_OPTIONS`: data 1 bit 7 "valid", bit 5 UEFI (bit 6,
/// persistent, stays clear: next boot only); data 2 bits 5:2 the device.
/// The same bytes `ipmitool chassis bootdev pxe options=efiboot` sends.
pub fn boot_flag_bytes(index: usize) -> (u8, u8) {
    const UEFI: u8 = 0xA0;
    match index {
        1 => (UEFI, 0x01 << 2), // PXE
        2 => (UEFI, 0x02 << 2), // hard disk
        3 => (UEFI, 0x05 << 2), // CD/DVD
        4 => (UEFI, 0x06 << 2), // BIOS setup
        5 => (UEFI, 0x04 << 2), // diagnostic partition
        6 => (UEFI, 0x0F << 2), // removable media
        7 => (0x80, 0x01 << 2), // legacy PXE
        _ => (0x80, 0x00),      // no override
    }
}

/// The `BOOT_OPTIONS` entry for the flags a board reports.
pub fn boot_option_index(data1: u8, data2: u8) -> usize {
    if data1 & 0x80 == 0 {
        return 0;
    }
    let uefi = data1 & 0x20 != 0;
    match ((data2 >> 2) & 0x0f, uefi) {
        (0x01, false) => 7,
        (0x01, true) => 1,
        (0x02, _) => 2,
        (0x05, _) => 3,
        (0x06, _) => 4,
        (0x04, _) => 5,
        (0x0F, _) => 6,
        _ => 0,
    }
}

/// `Get System Boot Options`, parameter 5: the next boot device, as an
/// entry of `model::BOOT_OPTIONS`. The answer is [version, parameter,
/// data 1, data 2, …].
pub fn get_boot_option(c: &mut Client) -> Result<usize, String> {
    let d = c.command(NETFN_CHASSIS, 0x09, &[5, 0, 0])?;
    if d.len() < 4 {
        return Err("the board sent no boot flags".into());
    }
    Ok(boot_option_index(d[2], d[3]))
}

/// `Set System Boot Options`, parameter 5 (boot flags), for the next boot.
pub fn set_boot_flags(c: &mut Client, index: u8) -> Result<(), String> {
    let (d1, d2) = boot_flag_bytes(index as usize);
    c.command(NETFN_CHASSIS, 0x08, &[5, d1, d2, 0, 0, 0]).map(|_| ())
}

// ---------------------------------------------------------------------------
// SDR repository and sensors
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct SdrRepoInfo {
    pub entries: u16,
    pub free_space: u16,
    pub last_add: u32,
    pub last_erase: u32,
}

/// `Get SDR Repository Info`, netFn 0x0A cmd 0x20.
pub fn sdr_repo_info(c: &mut Client) -> Result<SdrRepoInfo, String> {
    let d = c.command(NETFN_STORAGE, 0x20, &[])?;
    if d.len() < 13 {
        return Err("the SDR repository answer was too short".into());
    }
    Ok(SdrRepoInfo {
        entries: u16::from_le_bytes([d[1], d[2]]),
        free_space: u16::from_le_bytes([d[3], d[4]]),
        last_add: u32::from_le_bytes([d[5], d[6], d[7], d[8]]),
        last_erase: u32::from_le_bytes([d[9], d[10], d[11], d[12]]),
    })
}

/// `Reserve SDR Repository`, netFn 0x0A cmd 0x22. Partial reads (offset ≠ 0)
/// must carry this reservation.
pub fn reserve_sdr(c: &mut Client) -> Result<u16, String> {
    let d = c.command(NETFN_STORAGE, 0x22, &[])?;
    Ok(u16::from_le_bytes([
        d.first().copied().unwrap_or(0),
        d.get(1).copied().unwrap_or(0),
    ]))
}

/// `Get SDR`, netFn 0x0A cmd 0x23 (IPMI 2.0 §33.12): reservation id, record
/// id, offset into the record, bytes to read. Returns the next record id and
/// the bytes.
pub fn get_sdr(
    c: &mut Client,
    reservation: u16,
    record_id: u16,
    offset: u8,
    count: u8,
) -> Result<(u16, Vec<u8>), String> {
    let d = c.command(
        NETFN_STORAGE,
        0x23,
        &[
            reservation as u8,
            (reservation >> 8) as u8,
            record_id as u8,
            (record_id >> 8) as u8,
            offset,
            count,
        ],
    )?;
    if d.len() < 3 {
        return Err("the SDR answer was too short".into());
    }
    let next = u16::from_le_bytes([d[0], d[1]]);
    Ok((next, d[2..].to_vec()))
}

/// The 5-byte SDR header's byte 4 is the number of bytes that FOLLOW the
/// header (IPMI 2.0 §43), so a record is 5 + that long.
pub fn sdr_total_len(header: &[u8]) -> usize {
    5 + header.get(4).copied().unwrap_or(0) as usize
}

/// Walks the whole repository: the 5-byte header first, then the body in
/// chunks (16 bytes, dropping to 8 when a board says the read is too big).
/// A cancelled reservation (C5h) is renewed and the record read again.
pub fn read_all_sdr(c: &mut Client, limit: u16) -> Result<Vec<Vec<u8>>, String> {
    let mut out = Vec::new();
    let mut id = 0u16;
    let mut reservation = reserve_sdr(c).unwrap_or(0);
    let mut chunk: usize = 16;
    // First try "read the entire record" (count 0xFF, IPMI 2.0 §33.12): one
    // request per record instead of a header and three or four pieces. A
    // board that refuses it (CAh/C7h/C8h/FFh) is read in pieces from then on.
    let mut whole = true;
    let mut seen = 0u32;
    'records: loop {
        seen += 1;
        if seen > limit as u32 + 8 {
            break;
        }
        if whole {
            match get_sdr(c, reservation, id, 0, 0xff) {
                Ok((next, data)) if data.len() >= 5 && data.len() >= sdr_total_len(&data) => {
                    let len = sdr_total_len(&data);
                    out.push(data[..len].to_vec());
                    if next == 0xffff || next == id {
                        break;
                    }
                    id = next;
                    if out.len() >= limit as usize {
                        break;
                    }
                    continue;
                }
                Ok(_) => whole = false,
                Err(e) if e.contains("c5h") => {
                    reservation = reserve_sdr(c)?;
                    continue;
                }
                Err(_) => whole = false,
            }
        }
        let (next, head) = match get_sdr(c, reservation, id, 0, 5) {
            Ok(v) => v,
            Err(e) if e.contains("c5h") => {
                reservation = reserve_sdr(c)?;
                continue;
            }
            Err(e) if out.is_empty() => return Err(format!("Get SDR: {e}")),
            // A broken record late in the list: keep what was read.
            Err(_) => break,
        };
        if head.len() < 5 {
            return Err("the SDR record header was too short".into());
        }
        let len = sdr_total_len(&head);
        let mut record = head[..5].to_vec();
        while record.len() < len {
            let offset = record.len() as u8;
            let want = (len - record.len()).min(chunk) as u8;
            match get_sdr(c, reservation, id, offset, want) {
                Ok((_, more)) if !more.is_empty() => record.extend_from_slice(&more),
                Ok(_) => break,
                Err(e) if e.contains("c5h") => {
                    reservation = reserve_sdr(c)?;
                    continue 'records;
                }
                Err(e) if chunk > 8 && (e.contains("cah") || e.contains("c7h") || e.contains("ffh")) => {
                    chunk = 8;
                }
                Err(e) => return Err(format!("Get SDR record {id:#06x}: {e}")),
            }
        }
        record.truncate(len);
        out.push(record);
        if next == 0xffff || next == id {
            break;
        }
        id = next;
        if out.len() >= limit as usize {
            break;
        }
    }
    Ok(out)
}

/// One analogue sensor as `SDRRecord.fromRaw` reads it.
#[derive(Clone, Debug)]
pub struct SensorDef {
    pub record_id: u16,
    /// Sensor owner (0x20 = the BMC itself) and the LUN its readings live on.
    pub owner: u8,
    pub lun: u8,
    pub number: u8,
    pub kind: u8,
    pub units1: u8,
    pub units2: u8,
    pub modifier: u8,
    pub linearization: u8,
    pub m: i32,
    pub b: i32,
    pub bexp: i8,
    pub rexp: i8,
    pub upper_non_recoverable: u8,
    pub upper_critical: u8,
    pub upper_non_critical: u8,
    pub lower_non_recoverable: u8,
    pub lower_critical: u8,
    pub lower_non_critical: u8,
    pub name: String,
}

fn sign4(v: u8) -> i8 {
    let v = v & 0x0f;
    if v >= 8 {
        (v as i8) - 16
    } else {
        v as i8
    }
}

fn ten_bit(lsb: u8, msb_high: u8) -> i32 {
    let raw = ((msb_high & 0xc0) as i32) * 4 + lsb as i32;
    if raw >= 512 {
        -(512 - (raw & 511))
    } else {
        raw
    }
}

/// `SDRRecord.fromRaw` for a type 01h record, `fromRawSDRType2` for 02h.
pub fn parse_sdr(record: &[u8]) -> Option<SensorDef> {
    if record.len() < 8 {
        return None;
    }
    let record_type = record[3];
    let record_id = u16::from_le_bytes([record[0], record[1]]);
    match record_type {
        0x01 if record.len() >= 48 => {
            let len_field = record[47] as usize;
            let id_len = (len_field & 0x1f).min(record.len().saturating_sub(48));
            let name = String::from_utf8_lossy(&record[48..48 + id_len])
                .trim()
                .to_string();
            Some(SensorDef {
                record_id,
                owner: record[5],
                lun: record[6] & 0x03,
                number: record[7],
                kind: record[12],
                units1: record[20],
                units2: record[21],
                modifier: record[22],
                linearization: record[23],
                m: ten_bit(record[24], record[25]),
                b: ten_bit(record[26], record[27]),
                rexp: sign4(record[29] >> 4),
                bexp: sign4(record[29]),
                upper_non_recoverable: record[36],
                upper_critical: record[37],
                upper_non_critical: record[38],
                lower_non_recoverable: record[39],
                lower_critical: record[40],
                lower_non_critical: record[41],
                name,
            })
        }
        // Compact record (IPMI 2.0 table 43-2, 1-based byte n = index n-1):
        // units 21..23, ID string type/length byte 32, the string from 33.
        0x02 if record.len() >= 32 => {
            let len_field = record[31] as usize;
            let id_len = (len_field & 0x1f).min(record.len().saturating_sub(32));
            let name = String::from_utf8_lossy(&record[32..32 + id_len])
                .trim_end_matches('\0')
                .trim()
                .to_string();
            Some(SensorDef {
                record_id,
                owner: record[5],
                lun: record[6] & 0x03,
                number: record[7],
                kind: record[12],
                units1: record[20],
                units2: record[21],
                modifier: record[22],
                linearization: 0,
                m: 1,
                b: 0,
                bexp: 0,
                rexp: 0,
                upper_non_recoverable: 0,
                upper_critical: 0,
                upper_non_critical: 0,
                lower_non_recoverable: 0,
                lower_critical: 0,
                lower_non_critical: 0,
                name,
            })
        }
        _ => None,
    }
}

/// The unit the original prints for a sensor's base unit code
/// (`SDRRecord.getSensorUnits` / the gauge headings).
pub fn unit_of(units2: u8) -> &'static str {
    match units2 {
        0x01 => "C",
        0x02 => "F",
        0x03 => "K",
        0x04 => "V",
        0x05 => "A",
        0x06 => "W",
        0x07 => "J",
        0x08 => "C",
        0x0c => "RPM",
        0x12 => "Hz",
        0x13 => "s",
        0x14 => "min",
        0x18 => "%",
        0x1a => "dB",
        _ => "",
    }
}

#[derive(Clone, Debug)]
pub struct SensorReading {
    pub raw: u8,
    pub unavailable: bool,
    pub scanning: bool,
}

/// `Get Sensor Reading`, netFn 0x04 cmd 0x2D.
pub fn get_sensor_reading(c: &mut Client, number: u8) -> Result<SensorReading, String> {
    get_sensor_reading_at(c, 0, number)
}

/// `Get Sensor Reading` sent to the sensor's owner LUN from its SDR.
pub fn get_sensor_reading_at(c: &mut Client, lun: u8, number: u8) -> Result<SensorReading, String> {
    let d = c.command_lun(NETFN_SENSOR, lun, 0x2d, &[number])?;
    let status = d.get(1).copied().unwrap_or(0);
    Ok(SensorReading {
        raw: d.first().copied().unwrap_or(0),
        unavailable: status & 0x20 != 0,
        scanning: status & 0x40 != 0,
    })
}

/// The value the gauge shows: the SDR calibration, then the original's
/// linearisation switch (`mechanics::sensor_reading`).
pub fn reading_value(def: &SensorDef, raw: u8) -> f64 {
    mechanics::sensor_reading(def.m, def.b, def.bexp, def.rexp, def.linearization, raw)
}

// ---------------------------------------------------------------------------
// System event log
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct SelInfo {
    pub version: u8,
    pub entries: u16,
    pub free_space: u16,
    pub last_add: u32,
    pub last_erase: u32,
}

/// `Get SEL Info`, netFn 0x0A cmd 0x40.
pub fn sel_info(c: &mut Client) -> Result<SelInfo, String> {
    let d = c.command(NETFN_STORAGE, 0x40, &[])?;
    if d.len() < 13 {
        return Err("the SEL information answer was too short".into());
    }
    Ok(SelInfo {
        version: d[0],
        entries: u16::from_le_bytes([d[1], d[2]]),
        free_space: u16::from_le_bytes([d[3], d[4]]),
        last_add: u32::from_le_bytes([d[5], d[6], d[7], d[8]]),
        last_erase: u32::from_le_bytes([d[9], d[10], d[11], d[12]]),
    })
}

/// `Reserve SEL`, netFn 0x0A cmd 0x42.
pub fn reserve_sel(c: &mut Client) -> Result<u16, String> {
    let d = c.command(NETFN_STORAGE, 0x42, &[])?;
    Ok(u16::from_le_bytes([
        d.first().copied().unwrap_or(0),
        d.get(1).copied().unwrap_or(0),
    ]))
}

/// `Get SEL Entry`, netFn 0x0A cmd 0x43 — the 16-byte record
/// `SELRecord.fromRaw` expects.
pub fn get_sel_entry(c: &mut Client, reservation: u16, id: u16) -> Result<(u16, [u8; 16]), String> {
    let d = c.command(
        NETFN_STORAGE,
        0x43,
        &[
            reservation as u8,
            (reservation >> 8) as u8,
            id as u8,
            (id >> 8) as u8,
            0,
            0xff,
        ],
    )?;
    if d.len() < 18 {
        return Err("the SEL entry was too short".into());
    }
    let next = u16::from_le_bytes([d[0], d[1]]);
    let mut record = [0u8; 16];
    record.copy_from_slice(&d[2..18]);
    Ok((next, record))
}

/// Every record, newest first, bounded by `max`.
pub fn sel_entries(c: &mut Client, max: usize) -> Result<(SelInfo, Vec<(u16, [u8; 16])>), String> {
    let info = sel_info(c)?;
    let reservation = reserve_sel(c).unwrap_or(0);
    let mut out = Vec::new();
    let mut id = 0u16;
    for _ in 0..max {
        let (next, record) = match get_sel_entry(c, reservation, id) {
            Ok(v) => v,
            Err(_) => break,
        };
        out.push((id, record));
        if next == 0xffff || next == 0 {
            break;
        }
        id = next;
    }
    Ok((info, out))
}

/// The log, reusing what was read before. `cached` holds earlier records
/// oldest first; while the board's last-erase time is unchanged the log has
/// only grown, so the last cached record is read again (to check it is still
/// there) and only the records after it are fetched. Anything else reads the
/// whole log. Returns the info, every record oldest first, and how many
/// records came over the network.
pub fn sel_entries_since(
    c: &mut Client,
    cached: &[[u8; 16]],
    cached_erase: Option<u32>,
    max: usize,
) -> Result<(SelInfo, Vec<[u8; 16]>, usize), String> {
    let info = sel_info(c)?;
    if info.entries == 0 {
        return Ok((info, Vec::new(), 0));
    }
    let reservation = reserve_sel(c).unwrap_or(0);
    if let (Some(erase), Some(last)) = (cached_erase, cached.last()) {
        if erase == info.last_erase && info.entries as usize >= cached.len() {
            let last_id = u16::from_le_bytes([last[0], last[1]]);
            if let Ok((next, rec)) = get_sel_entry(c, reservation, last_id) {
                if rec == *last {
                    let mut all = cached.to_vec();
                    let mut fetched = 0;
                    let mut id = next;
                    while id != 0xffff && id != 0 && all.len() < max {
                        let Ok((n, r)) = get_sel_entry(c, reservation, id) else { break };
                        all.push(r);
                        fetched += 1;
                        if n == id {
                            break;
                        }
                        id = n;
                    }
                    return Ok((info, all, fetched));
                }
            }
        }
    }
    let mut all = Vec::new();
    let mut id = 0u16;
    for _ in 0..max {
        let Ok((next, record)) = get_sel_entry(c, reservation, id) else { break };
        all.push(record);
        if next == 0xffff || next == 0 || next == id {
            break;
        }
        id = next;
    }
    let n = all.len();
    Ok((info, all, n))
}

/// The `Clear SEL` request body (IPMI 2.0 section 31.9): reservation ID
/// (least significant byte first), the letters 'C' 'L' 'R', then AAh to
/// start erasing or 00h to ask how far the erase got. Four bytes without
/// the reservation were refused by a real board with C6h (request data
/// truncated).
pub fn clear_sel_request(reservation: u16, action: u8) -> [u8; 6] {
    [reservation as u8, (reservation >> 8) as u8, b'C', b'L', b'R', action]
}

/// `Clear SEL`, netFn 0x0A cmd 0x47: reserve the SEL, start the erase, then
/// ask until the board says it finished (bit 0 of the answer).
pub fn clear_sel(c: &mut Client) -> Result<(), String> {
    let reservation = reserve_sel(c)?;
    let started = c.command(NETFN_STORAGE, 0x47, &clear_sel_request(reservation, 0xAA))?;
    if started.first().is_some_and(|b| b & 0x01 != 0) {
        return Ok(());
    }
    for _ in 0..10 {
        std::thread::sleep(std::time::Duration::from_millis(300));
        let status = c.command(NETFN_STORAGE, 0x47, &clear_sel_request(reservation, 0x00))?;
        if status.first().is_some_and(|b| b & 0x01 != 0) {
            return Ok(());
        }
    }
    // The erase was accepted; some boards keep saying "in progress" for a
    // while, and the next read shows the empty log.
    Ok(())
}

// ---------------------------------------------------------------------------
// FRU
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default)]
pub struct Fru {
    pub board_manufacturer: String,
    pub board_product: String,
    pub board_serial: String,
    pub board_part: String,
    pub product_manufacturer: String,
    pub product_name: String,
    pub product_part: String,
    pub product_version: String,
    pub product_serial: String,
    pub chassis_type: u8,
}

/// `Read FRU Data`, netFn 0x0A cmd 0x11, after the area info in cmd 0x10.
pub fn read_fru(c: &mut Client) -> Result<Fru, String> {
    // Get FRU Inventory Area Info takes one byte, the FRU device id (0 =
    // the board's own FRU); a second byte is refused with C8h.
    let info = c.command(NETFN_STORAGE, 0x10, &[0])?;
    if info.len() < 3 {
        return Err("the FRU area information was too short".into());
    }
    let size = u16::from_le_bytes([info[0], info[1]]) as usize;
    let mut area = Vec::with_capacity(size.min(4096));
    while area.len() < size.min(4096) {
        let offset = area.len() as u16;
        let want = (size.min(4096) - area.len()).min(32) as u8;
        let d = c.command(
            NETFN_STORAGE,
            0x11,
            &[0, offset as u8, (offset >> 8) as u8, want],
        )?;
        if d.len() < 2 || d[0] == 0 {
            break;
        }
        area.extend_from_slice(&d[1..]);
    }
    Ok(parse_fru(&area))
}

/// The `field`-th field of an area's field list (Platform Management FRU
/// spec §13): each starts with a type/length byte whose bits 5:0 count the
/// data bytes that FOLLOW it; C1h ends the list.
fn fru_field(area: &[u8], field: usize) -> String {
    let mut idx = 0usize;
    let mut n = 0usize;
    while idx < area.len() {
        let head = area[idx];
        if head == 0xc1 {
            break;
        }
        let len = (head & 0x3f) as usize;
        if n == field {
            let body = area.get(idx + 1..idx + 1 + len).unwrap_or(&[]);
            // Binary or BCD fields (type 00b/01b) aren't text.
            if head >> 6 != 0b11 {
                return String::new();
            }
            return String::from_utf8_lossy(body).trim_end_matches('\0').trim().to_string();
        }
        idx += 1 + len;
        n += 1;
    }
    String::new()
}

pub fn parse_fru(area: &[u8]) -> Fru {
    let mut fru = Fru::default();
    if area.len() < 8 {
        return fru;
    }
    let internal = (area[1] as usize) * 8;
    let chassis = (area[2] as usize) * 8;
    let board = (area[3] as usize) * 8;
    let product = (area[4] as usize) * 8;
    if let Some(slice) = area.get(board..).filter(|_| board > 0) {
        // 0: format version, 1: length, 2: language, 3-5: manufacture date,
        // then the fields.
        let rest = &slice[6.min(slice.len())..];
        fru.board_manufacturer = fru_field(rest, 0);
        fru.board_product = fru_field(rest, 1);
        fru.board_serial = fru_field(rest, 2);
        fru.board_part = fru_field(rest, 3);
    }
    if let Some(slice) = area.get(product..).filter(|_| product > 0) {
        // 0: format version, 1: length, 2: language, then the fields.
        let rest = &slice[3.min(slice.len())..];
        fru.product_manufacturer = fru_field(rest, 0);
        fru.product_name = fru_field(rest, 1);
        fru.product_part = fru_field(rest, 2);
        fru.product_version = fru_field(rest, 3);
        fru.product_serial = fru_field(rest, 4);
    }
    if let Some(slice) = area.get(chassis..).filter(|_| chassis > 0) {
        if slice.len() > 2 {
            fru.chassis_type = slice[2];
        }
    }
    if internal > 0 && internal < area.len() {
        // The internal area only carries the product asset tag in the original.
    }
    fru
}

// ---------------------------------------------------------------------------
// Users and LAN
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct UserEntry {
    pub id: u8,
    pub name: String,
    pub enabled: bool,
    pub privilege: u8,
    pub sol_enabled: bool,
}

/// The fields of a `Get User Access` answer (IPMI 2.0 §22.27), data bytes
/// after the completion code: 0 = maximum user ids (bits 5:0), 1 = enabled
/// count + the user's enable status in bits 7:6 (01b enabled, 10b disabled),
/// 2 = fixed-name count, 3 = this user's channel access (bit 6 IPMI
/// messaging, bits 3:0 privilege limit).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UserAccess {
    pub max_ids: u8,
    pub status: u8,
    pub messaging: bool,
    pub privilege: u8,
}

pub fn parse_user_access(d: &[u8]) -> Option<UserAccess> {
    if d.len() < 4 {
        return None;
    }
    Some(UserAccess {
        max_ids: d[0] & 0x3f,
        status: d[1] >> 6,
        messaging: d[3] & 0x40 != 0,
        privilege: d[3] & 0x0f,
    })
}

/// A user name answer: 16 bytes, NUL padded.
pub fn parse_user_name(d: &[u8]) -> String {
    let end = d.iter().position(|b| *b == 0).unwrap_or(d.len()).min(16);
    String::from_utf8_lossy(&d[..end]).trim().to_string()
}

/// `Get User Access` (0x06/0x44), `Get User Name` (0x06/0x46) and `Get User
/// Payload Access` (0x06/0x4D, bit 1 = SOL) for every user id the BMC has.
pub fn users(c: &mut Client, channel: u8) -> Result<Vec<UserEntry>, String> {
    let first = c.command(NETFN_APP, 0x44, &[channel, 1])?;
    let max_id = parse_user_access(&first)
        .map(|a| a.max_ids)
        .unwrap_or(10)
        .clamp(1, 63);
    let mut out = Vec::new();
    for id in 1..=max_id {
        let access = match c.command(NETFN_APP, 0x44, &[channel, id]).ok().as_deref().and_then(parse_user_access) {
            Some(a) => a,
            None => continue,
        };
        let name = c
            .command(NETFN_APP, 0x46, &[id])
            .map(|d| parse_user_name(&d))
            .unwrap_or_default();
        // Status 00b means "not reported": treat a named user with some
        // privilege as enabled, which is what boards that don't report mean.
        let enabled = match access.status {
            1 => true,
            2 => false,
            _ => !name.is_empty() && access.privilege != 0x0f && access.privilege != 0,
        };
        let sol = c
            .command(NETFN_APP, 0x4d, &[channel & 0x0f, id & 0x3f])
            .map(|d| d.first().map(|b| b & 0x02 != 0).unwrap_or(false))
            .unwrap_or(false);
        out.push(UserEntry {
            id,
            name,
            enabled,
            privilege: access.privilege,
            sol_enabled: sol,
        });
    }
    Ok(out)
}

/// `Set User Name` (0x06/0x45): 16 bytes, NUL padded. User 1 is the
/// anonymous user and cannot be renamed.
pub fn set_user_name(c: &mut Client, id: u8, name: &str) -> Result<(), String> {
    if name.len() > 16 {
        return Err("a user name has at most 16 characters".into());
    }
    let mut d = vec![id & 0x3f];
    let mut n = [0u8; 16];
    n[..name.len()].copy_from_slice(name.as_bytes());
    d.extend_from_slice(&n);
    c.command(NETFN_APP, 0x45, &d).map(|_| ())
}

/// `Set User Password` (0x06/0x47): operation 2 sets the password (20-byte
/// form when it is longer than 16), 1 enables and 0 disables the user.
pub fn set_user_password(c: &mut Client, id: u8, password: &str) -> Result<(), String> {
    if password.len() > 20 {
        return Err("a password has at most 20 characters".into());
    }
    let long = password.len() > 16;
    let mut d = vec![(id & 0x3f) | if long { 0x80 } else { 0 }, 0x02];
    let mut p = vec![0u8; if long { 20 } else { 16 }];
    p[..password.len()].copy_from_slice(password.as_bytes());
    d.extend_from_slice(&p);
    c.command(NETFN_APP, 0x47, &d).map(|_| ())
}

pub fn set_user_enabled(c: &mut Client, id: u8, on: bool) -> Result<(), String> {
    c.command(NETFN_APP, 0x47, &[id & 0x3f, if on { 0x01 } else { 0x00 }])
        .map(|_| ())
}

/// `Set User Access` (0x06/0x43): change the channel access bits, IPMI
/// messaging on unless the privilege is "No Access" (0x0F).
pub fn set_user_access(c: &mut Client, channel: u8, id: u8, privilege: u8) -> Result<(), String> {
    let messaging = if privilege == 0x0f { 0 } else { 0x10 };
    c.command(
        NETFN_APP,
        0x43,
        &[0x80 | messaging | (channel & 0x0f), id & 0x3f, privilege & 0x0f, 0],
    )
    .map(|_| ())
}

/// `Set User Payload Access` (0x06/0x4C): operation 0 enables, 1 disables
/// the standard payload bits given; bit 1 is SOL.
pub fn set_user_sol(c: &mut Client, channel: u8, id: u8, on: bool) -> Result<(), String> {
    let op = if on { 0x00 } else { 0x40 };
    c.command(NETFN_APP, 0x4c, &[channel & 0x0f, op | (id & 0x3f), 0x02, 0, 0, 0])
        .map(|_| ())
}

/// `Get LAN Configuration Parameters`, netFn 0x0C cmd 0x02 (IPMI 2.0 table
/// 23-4): 3 IP address, 4 IP address source (1 static, 2 DHCP), 5 MAC,
/// 6 subnet mask, 12 default gateway, 20 802.1q VLAN id (bit 15 = on).
pub const LAN_IP: u8 = 3;
pub const LAN_IP_SOURCE: u8 = 4;
pub const LAN_MAC: u8 = 5;
pub const LAN_MASK: u8 = 6;
pub const LAN_GATEWAY: u8 = 12;
pub const LAN_VLAN: u8 = 20;

pub fn get_lan_param(c: &mut Client, channel: u8, param: u8) -> Result<Vec<u8>, String> {
    let d = c.command(NETFN_TRANSPORT, 0x02, &[channel, param, 0, 0])?;
    // The answer starts with the parameter revision, then the data.
    Ok(d.get(1..).unwrap_or(&[]).to_vec())
}

/// `Set LAN Configuration Parameters`, netFn 0x0C cmd 0x01.
pub fn set_lan_param(c: &mut Client, channel: u8, param: u8, data: &[u8]) -> Result<(), String> {
    let mut d = vec![channel & 0x0f, param];
    d.extend_from_slice(data);
    c.command(NETFN_TRANSPORT, 0x01, &d).map(|_| ())
}

pub fn ip_text(v: &[u8]) -> String {
    if v.len() < 4 {
        return String::new();
    }
    format!("{}.{}.{}.{}", v[0], v[1], v[2], v[3])
}

pub fn parse_ip(s: &str) -> Option<[u8; 4]> {
    let parts: Vec<u8> = s.trim().split('.').map(|p| p.parse::<u8>().ok()).collect::<Option<Vec<_>>>()?;
    (parts.len() == 4).then(|| [parts[0], parts[1], parts[2], parts[3]])
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LanInfo {
    pub ip: String,
    pub mask: String,
    pub gateway: String,
    pub mac: String,
    pub dhcp: bool,
    pub vlan: Option<u16>,
}

pub fn lan_info(c: &mut Client, channel: u8) -> Result<LanInfo, String> {
    let ip = get_lan_param(c, channel, LAN_IP)?;
    let mask = get_lan_param(c, channel, LAN_MASK).unwrap_or_default();
    let gw = get_lan_param(c, channel, LAN_GATEWAY).unwrap_or_default();
    let mac = get_lan_param(c, channel, LAN_MAC).unwrap_or_default();
    let src = get_lan_param(c, channel, LAN_IP_SOURCE).unwrap_or_default();
    let vlan = get_lan_param(c, channel, LAN_VLAN).unwrap_or_default();
    Ok(LanInfo {
        ip: ip_text(&ip),
        mask: ip_text(&mask),
        gateway: ip_text(&gw),
        mac: mac.iter().take(6).map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(":"),
        dhcp: src.first().map(|b| b & 0x0f == 2).unwrap_or(false),
        vlan: (vlan.len() >= 2 && vlan[1] & 0x80 != 0)
            .then(|| u16::from_le_bytes([vlan[0], vlan[1] & 0x0f])),
    })
}

/// Writes the IPv4 settings: address source, then (static only) address,
/// mask and gateway, then the VLAN. The board may move to the new address
/// at once, which ends this session.
pub fn set_lan_info(c: &mut Client, channel: u8, want: &LanInfo) -> Result<(), String> {
    set_lan_param(c, channel, LAN_IP_SOURCE, &[if want.dhcp { 2 } else { 1 }])?;
    if !want.dhcp {
        let ip = parse_ip(&want.ip).ok_or("the IP address is not valid")?;
        let mask = parse_ip(&want.mask).ok_or("the subnet mask is not valid")?;
        let gw = parse_ip(&want.gateway).ok_or("the gateway is not valid")?;
        set_lan_param(c, channel, LAN_MASK, &mask)?;
        set_lan_param(c, channel, LAN_GATEWAY, &gw)?;
        set_lan_param(c, channel, LAN_IP, &ip)?;
    }
    let vlan = match want.vlan {
        Some(id) if (1..=4094).contains(&id) => [(id & 0xff) as u8, 0x80 | (id >> 8) as u8],
        Some(_) => return Err("a VLAN id is between 1 and 4094".into()),
        None => [0, 0],
    };
    set_lan_param(c, channel, LAN_VLAN, &vlan)
}

#[cfg(test)]
mod tests {
    #[test]
    fn boot_flags_follow_the_ipmi_standard() {
        // ipmitool chassis bootdev pxe options=efiboot → A0 04.
        assert_eq!(super::boot_flag_bytes(1), (0xA0, 0x04));
        assert_eq!(super::boot_flag_bytes(2), (0xA0, 0x08));
        assert_eq!(super::boot_flag_bytes(3), (0xA0, 0x14));
        assert_eq!(super::boot_flag_bytes(4), (0xA0, 0x18));
        assert_eq!(super::boot_flag_bytes(7), (0x80, 0x04));
        for i in 0..8 {
            let (a, b) = super::boot_flag_bytes(i);
            assert_eq!(super::boot_option_index(a, b), i, "option {i}");
        }
        // Not valid any more (used up by a boot): none.
        assert_eq!(super::boot_option_index(0x20, 0x04), 0);
    }

    use super::*;

    #[test]
    fn clear_sel_sends_reservation_and_clr() {
        assert_eq!(clear_sel_request(0x1234, 0xAA), [0x34, 0x12, 0x43, 0x4C, 0x52, 0xAA]);
        assert_eq!(clear_sel_request(0x0001, 0x00), [0x01, 0x00, b'C', b'L', b'R', 0x00]);
    }

    #[test]
    fn user_access_fields_come_from_the_right_bytes() {
        // 10 ids, 2 enabled + this user enabled (01b), 1 fixed name,
        // IPMI messaging on, Administrator.
        let a = parse_user_access(&[0x0a, 0x42, 0x01, 0x54]).unwrap();
        assert_eq!(a.max_ids, 10);
        assert_eq!(a.status, 1);
        assert!(a.messaging);
        assert_eq!(a.privilege, 4);
        assert_eq!(parse_user_access(&[0x0a, 0x82, 0x01, 0x0f]).unwrap().status, 2);
        assert!(parse_user_access(&[1, 2]).is_none());
    }

    #[test]
    fn user_names_stop_at_the_first_nul() {
        let mut d = [0u8; 16];
        d[..5].copy_from_slice(b"ADMIN");
        assert_eq!(parse_user_name(&d), "ADMIN");
        assert_eq!(parse_user_name(&[0u8; 16]), "");
    }

    #[test]
    fn addresses_parse_and_print() {
        assert_eq!(parse_ip("192.168.20.197"), Some([192, 168, 20, 197]));
        assert_eq!(parse_ip("300.1.1.1"), None);
        assert_eq!(parse_ip("1.2.3"), None);
        assert_eq!(ip_text(&[10, 0, 0, 1]), "10.0.0.1");
    }

    #[test]
    fn lan_parameter_numbers_match_ipmi_table_23_4() {
        assert_eq!((LAN_IP, LAN_IP_SOURCE, LAN_MAC, LAN_MASK, LAN_GATEWAY, LAN_VLAN), (3, 4, 5, 6, 12, 20));
    }

    fn full_record() -> Vec<u8> {
        let mut r = vec![0u8; 56];
        r[0] = 0x10;
        r[1] = 0x00;
        r[2] = 0x51;
        r[3] = 0x01; // full sensor record
        r[4] = 56 - 5; // bytes after the header
        r[7] = 0x0a; // sensor number
        r[12] = 0x01; // temperature
        r[20] = 0x00; // units 1
        r[21] = 0x01; // degrees C
        r[23] = 0x00; // linearisation
        r[24] = 0x01; // M = 1 LSB, so one count is one degree
        r[25] = 0x00;
        r[36] = 0x00;
        r[37] = 0x5a; // upper critical = 90
        r[38] = 0x50; // upper non critical = 80
        r[41] = 0x0a; // lower non critical = 10
        r[47] = 0x08 | 0xc0; // 8 character ASCII string
        r[48..56].copy_from_slice(b"CPU1Temp");
        r
    }

    #[test]
    fn full_sensor_fields_match_the_original_offsets() {
        let def = parse_sdr(&full_record()).expect("a type 01 record");
        assert_eq!(def.number, 0x0a);
        assert_eq!(def.kind, 0x01);
        assert_eq!(def.units2, 0x01);
        assert_eq!(def.m, 1);
        assert_eq!(def.b, 0);
        assert_eq!(def.name, "CPU1Temp");
        assert_eq!(def.upper_critical, 90);
        assert_eq!(unit_of(def.units2), "C");
        // (1 * 45 + 0) * 10^0
        assert!((reading_value(&def, 45) - 45.0).abs() < 1e-9);
    }

    #[test]
    fn negative_m_and_b_are_sign_extended() {
        let mut r = full_record();
        // 10 bit two's complement: the two top bits of the second byte hold
        // bits 8 and 9, so -2 is 0x3FE.
        r[24] = 0xfe;
        r[25] = 0xc0;
        r[26] = 0x0a;
        r[27] = 0x00;
        let def = parse_sdr(&r).unwrap();
        assert_eq!(def.m, -2);
        assert_eq!(def.b, 10);
    }

    #[test]
    fn compact_record_carries_a_name_and_number() {
        // A compact record as a board sends it: 32 bytes + the name, byte 4
        // counting what follows the 5-byte header.
        let mut r = vec![0u8; 39];
        r[0] = 0x22;
        r[3] = 0x02;
        r[4] = 39 - 5;
        r[7] = 0x30;
        r[12] = 0x04; // fan
        r[21] = 0x0c; // units 2 (table 43-2 byte 22): RPM
        r[31] = 0x07 | 0xc0; // byte 32: 7-character ASCII name
        r[32..39].copy_from_slice(b"FAN1   ");
        assert_eq!(sdr_total_len(&r), r.len());
        let def = parse_sdr(&r).unwrap();
        assert_eq!(def.number, 0x30);
        assert_eq!(def.name, "FAN1");
        assert_eq!(unit_of(def.units2), "RPM");
    }

    #[test]
    fn fru_areas_are_walked_field_by_field() {
        // Common header, then a board area at byte 8 (format, length,
        // language, 3-byte date, fields) and a product area after it
        // (format, length, language, fields), as the FRU spec lays them out.
        let field = |v: &mut Vec<u8>, t: &[u8]| {
            v.push(0xc0 | t.len() as u8);
            v.extend_from_slice(t);
        };
        let mut board = vec![0x01, 0, 0x00, 0x10, 0x20, 0x30];
        for t in [&b"Supermicro"[..], b"X11SSL-F", b"ZM12345678", b"MBD-X11SSL-F"] {
            field(&mut board, t);
        }
        board.push(0xc1);
        while (board.len() + 1) % 8 != 0 {
            board.push(0);
        }
        board.push(0);
        board[1] = (board.len() / 8) as u8;
        let mut product = vec![0x01, 0, 0x00];
        for t in [&b"Supermicro"[..], b"SYS-5019S", b"SYS-5019S-M", b"0123456789", b"S1234"] {
            field(&mut product, t);
        }
        product.push(0xc1);
        let mut area = vec![0x01, 0, 0, 1, 1 + board.len() as u8 / 8, 0, 0, 0];
        area.extend_from_slice(&board);
        area.extend_from_slice(&product);
        let fru = parse_fru(&area);
        assert_eq!(fru.board_manufacturer, "Supermicro");
        assert_eq!(fru.board_product, "X11SSL-F");
        assert_eq!(fru.board_serial, "ZM12345678");
        assert_eq!(fru.board_part, "MBD-X11SSL-F");
        assert_eq!(fru.product_name, "SYS-5019S");
        assert_eq!(fru.product_part, "SYS-5019S-M");
        assert_eq!(fru.product_version, "0123456789");
        assert_eq!(fru.product_serial, "S1234");
    }
}
