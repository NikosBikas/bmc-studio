//! Reading sensors and the event log from a board, without any window code:
//! shared by the app (`live`) and the `bmcstudio` command-line tool.

use crate::ipmi_cmds;
use crate::mechanics;
use crate::model::{Kind, SelEntry, Sensor, Status};

fn kind_of(sensor_type: u8) -> Kind {
    match sensor_type {
        0x01 => Kind::Temp,
        0x02 => Kind::Voltage,
        0x03 => Kind::Current,
        0x04 => Kind::Fan,
        0x08 | 0x09 | 0x0b | 0x0e | 0x1d..=0x2b => Kind::Power,
        _ => Kind::Other,
    }
}

fn threshold(def: &ipmi_cmds::SensorDef, raw: u8) -> Option<f32> {
    if raw == 0 {
        None
    } else {
        // Limits keep their sign on signed records (`getLowLimit` →
        // `getNumericDataFormatValue`), so 0xFB on a temperature is -5 C.
        let count = mechanics::numeric_count(def.units1, raw);
        Some(mechanics::sensor_reading_count(def.m, def.b, def.bexp, def.rexp, def.linearization, count) as f32)
    }
}

/// The board's sensor records, from the cache in the settings folder when
/// the repository is unchanged (same entry count and add/erase times from
/// `Get SDR Repository Info`), else read and cached. The records change only
/// with a firmware update, so most loads skip the slow part.
fn sdr_records(c: &mut crate::ipmi::Client) -> Result<Vec<Vec<u8>>, String> {
    let key = ipmi_cmds::sdr_repo_info(c)
        .ok()
        .map(|i| format!("v1 {} {} {}", i.entries, i.last_add, i.last_erase));
    let name = format!("sdr-{}", c.host);
    if let (Some(k), Some(text)) = (key.as_ref(), crate::store::load_cache(&name)) {
        let mut lines = text.lines();
        if lines.next() == Some(k.as_str()) {
            let recs: Option<Vec<Vec<u8>>> = lines
                .filter(|l| !l.trim().is_empty())
                .map(crate::store::from_hex)
                .collect();
            if let Some(r) = recs.filter(|r| !r.is_empty()) {
                return Ok(r);
            }
        }
    }
    let records = ipmi_cmds::read_all_sdr(c, 160)?;
    if let Some(k) = key {
        let mut text = k;
        text.push('\n');
        for r in &records {
            text.push_str(&crate::store::to_hex(r));
            text.push('\n');
        }
        crate::store::save_cache(&name, &text);
    }
    Ok(records)
}

/// Sensor names by number, for naming events, without reading any values.
fn sensor_names_from_sdr(c: &mut crate::ipmi::Client) -> std::collections::HashMap<u8, String> {
    sdr_records(c)
        .unwrap_or_default()
        .iter()
        .filter_map(|r| ipmi_cmds::parse_sdr(r))
        .filter(|d| !d.name.is_empty())
        .map(|d| (d.number, d.name))
        .collect()
}

/// Reads every full and compact sensor record and its current reading. Kept
/// apart from the model so it can be exercised against a board on a socket.
pub fn sensors_from(c: &mut crate::ipmi::Client) -> Result<Vec<Sensor>, String> {
    let records = sdr_records(c)?;
    let mut defs: Vec<ipmi_cmds::SensorDef> = records
        .iter()
        .filter_map(|r| ipmi_cmds::parse_sdr(r))
        .filter(|d| !d.name.is_empty())
        .collect();
    // A board can repeat a sensor number across record types; keep the first.
    // The same number on another LUN is a different sensor.
    let mut seen = std::collections::HashSet::new();
    defs.retain(|d| seen.insert((d.owner, d.lun, d.number)));

    let mut out: Vec<Sensor> = Vec::with_capacity(defs.len());
    let mut summary = Vec::new();
    for def in &defs {
        let reading = ipmi_cmds::get_sensor_reading_at(c, def.lun, def.number).ok();
        summary.push(format!(
            "{}#{:02x}/lun{}/owner{:02x}/type{:02x}={}",
            def.name,
            def.number,
            def.lun,
            def.owner,
            def.kind,
            reading.as_ref().map(|r| format!("{}{}", r.raw, if r.unavailable { "(n/a)" } else if !r.scanning { "(off)" } else { "" })).unwrap_or_else(|| "none".into())
        ));
        let raw = reading.as_ref().map(|r| r.raw).unwrap_or(0);
        let value = ipmi_cmds::reading_value(def, raw) as f32;
        let unavailable = reading
            .as_ref()
            .map(|r| r.unavailable || !r.scanning)
            .unwrap_or(reading.is_none());
        let kind = kind_of(def.kind);
        let mut s = Sensor::new(&def.name, kind, value, 0.0, 255.0);
        s.number = def.number;
        s.lun = def.lun;
        s.raw = raw;
        s.m = def.m;
        s.b = def.b;
        s.bexp = def.bexp;
        s.rexp = def.rexp;
        s.linearization = def.linearization;
        s.units1 = def.units1;
        s.reading = value;
        s.history = vec![value];
        // Thresholds go through the same calibration as the reading, so a
        // board's raw limit lands on the same scale as the number shown.
        if let Some(v) = threshold(def, def.lower_non_critical) {
            s.low_warn = Some(v);
        }
        if let Some(v) = threshold(def, def.lower_critical) {
            s.low_crit = Some(v);
        }
        if let Some(v) = threshold(def, def.upper_non_critical) {
            s.high_warn = Some(v);
        }
        if let Some(v) = threshold(def, def.upper_critical) {
            s.high_crit = Some(v);
        }
        let top = s.high_crit.or(s.high_warn).unwrap_or(value.max(1.0));
        s.scale_max = (top * 1.1).max(value * 1.15).max(1.0);
        s.scale_min = 0.0;
        if unavailable {
            s = s.na();
        }
        out.push(s);
    }
    // What the board described, for the diagnostic log (names and readings
    // only), so a missing sensor can be traced.
    crate::store::log(&format!("sensors read ({}): {}", out.len(), summary.join(", ")));
    Ok(out)
}

/// The board's whole event log as rows, newest records fetched and older
/// ones from the cache in the settings folder. `known` names sensors by
/// number; when empty the names come from the sensor records.
pub fn events(
    c: &mut crate::ipmi::Client,
    known: std::collections::HashMap<u8, String>,
) -> Result<(ipmi_cmds::SelInfo, Vec<SelEntry>), String> {
    // The log only grows until it is cleared, so what was read last time is
    // kept in the settings folder and only newer records are fetched.
    let name = format!("sel-{}", c.host);
    let (cached_erase, cached): (Option<u32>, Vec<[u8; 16]>) = crate::store::load_cache(&name)
        .and_then(|text| {
            let mut lines = text.lines();
            let erase = lines.next()?.strip_prefix("v1 ")?.trim().parse::<u32>().ok()?;
            let recs: Option<Vec<[u8; 16]>> = lines
                .filter(|l| !l.trim().is_empty())
                .map(|l| crate::store::from_hex(l).and_then(|v| <[u8; 16]>::try_from(v).ok()))
                .collect();
            Some((Some(erase), recs?))
        })
        .unwrap_or((None, Vec::new()));
    let (info, records, fetched) = ipmi_cmds::sel_entries_since(c, &cached, cached_erase, 4096)?;
    {
        let mut text = format!("v1 {}\n", info.last_erase);
        for r in &records {
            text.push_str(&crate::store::to_hex(r));
            text.push('\n');
        }
        crate::store::save_cache(&name, &text);
    }
    crate::store::log(&format!(
        "{} event log: {} records ({} fetched, {} from cache)",
        c.host,
        records.len(),
        fetched,
        records.len() - fetched
    ));
    // Sensor names, so events name "CPU1 Temp" instead of a number: from
    // the sensors already read, else straight from the (cached) records.
    let mut sensor_names = known;
    if sensor_names.is_empty() {
        sensor_names = sensor_names_from_sdr(c);
    }
    let mut rows = Vec::with_capacity(records.len());
    for record in records.iter() {
        let rec = mechanics::sel_record(record);
        let Some(rec) = rec else { continue };
        use crate::event_text;
        let offset = rec.event_data[0] & 0x0f;
        // A deassertion means the condition went away: shown as information.
        let severity = if rec.deasserted {
            Status::Ok
        } else {
            match event_text::severity(rec.sensor_type, rec.event_type, offset) {
                event_text::Severity::Critical => Status::Critical,
                event_text::Severity::Warning => Status::Warning,
                event_text::Severity::Info => Status::Ok,
            }
        };
        // Plain-language text from the IPMI 2.0 event tables (the original's
        // own table is 26,455 instructions of vendor wording).
        let name = sensor_names
            .get(&rec.sensor_number)
            .cloned()
            .unwrap_or_else(|| format!("Sensor #{}", rec.sensor_number));
        let desc = format!(
            "{name}: {} - {}",
            event_text::describe(
                rec.sensor_type,
                rec.event_type,
                rec.event_data[0],
                rec.event_data[1],
                rec.event_data[2],
                rec.deasserted
            ),
            if rec.deasserted { "Deassert" } else { "Assert" }
        );
        // The board's System Event Log holds health events; the original's
        // "Maintenance event" view is a separate Supermicro log.
        rows.push(SelEntry::from_record(*record, severity, &desc, false));
    }
    Ok((info, rows))
}
