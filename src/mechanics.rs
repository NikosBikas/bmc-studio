//! Values, formulas and rules read out of the original IPMIView installation.
//!
//! Every item below names where it came from so a later change can be checked
//! instead of trusted:
//!
//! * `libSharedLibrary64.jnilib` — the native library that ships inside the app
//!   (Mach-O x86_64, sha256 `5456744548c4…`). Addresses are file addresses in
//!   that library, read with `native_function_pseudocode` / `native_xrefs_list`.
//! * `IPMIView20.jar` — its Java classes, read with `java_method_show`.
//!
//! Nothing here is estimated; where the original disagrees with the IPMI 2.0
//! specification the original wins, because this build has to look and behave
//! like it.

// ---------------------------------------------------------------------------
// Transport defaults (`com.supermicro.ipmi.IPMIInterfaceConfig.<init>`)
// ---------------------------------------------------------------------------

/// `sipush 623` in `IPMIInterfaceConfig.<init>`; `NetworkSettingProperties
/// Controller.getRMCPPort()` shows the same number in the BMC network page.
pub const DEFAULT_RMCP_PORT: u16 = 623;
/// `this.timeout = 4` in `IPMIInterfaceConfig.<init>`. The shipped
/// `timeout.properties` overrides it with 5 (line 1), which is what the
/// window actually uses.
pub const DEFAULT_TIMEOUT_S: u32 = 4;
/// `this.retry = 2` in the same constructor; `timeout.properties` line 2 = 2.
pub const DEFAULT_RETRY: u32 = 2;
/// The window's real timeout: the shipped `timeout.properties` (line 1 = 5,
/// line 2 = 2) overrides the class default of 4 seconds.
pub const SHIPPED_TIMEOUT_S: u32 = 5;

/// The timeout and retries chosen in Configure → Timeout (the shipped ones
/// until then). Every IPMI connection reads them when it opens.
static TIMEOUT_S: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(SHIPPED_TIMEOUT_S);
static RETRIES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(DEFAULT_RETRY);

/// How long to wait for each answer.
pub fn timeout() -> std::time::Duration {
    std::time::Duration::from_secs(TIMEOUT_S.load(std::sync::atomic::Ordering::Relaxed) as u64)
}

pub fn timeout_secs() -> u32 {
    TIMEOUT_S.load(std::sync::atomic::Ordering::Relaxed)
}

/// How many times a request is sent again when no answer comes.
pub fn retries() -> u32 {
    RETRIES.load(std::sync::atomic::Ordering::Relaxed)
}

/// Seconds 1–60, retries 0–10.
pub const TIMEOUT_RANGE: std::ops::RangeInclusive<u32> = 1..=60;
pub const RETRY_RANGE: std::ops::RangeInclusive<u32> = 0..=10;

pub fn set_timeout(secs: u32, retries: u32) {
    TIMEOUT_S.store(secs.clamp(*TIMEOUT_RANGE.start(), *TIMEOUT_RANGE.end()), std::sync::atomic::Ordering::Relaxed);
    RETRIES.store(retries.min(*RETRY_RANGE.end()), std::sync::atomic::Ordering::Relaxed);
}

/// `this.privilege = 4` — `PRIVILEGE_ADMINISTRATOR`.
pub const DEFAULT_PRIVILEGE: u8 = 4;
/// `IPMIInterfaceConfig.PRIVILEGE_CALLBACK … PRIVILEGE_OEM`, 1 to 5, named the
/// way the user guide names them.
pub const PRIVILEGE_NAMES: [&str; 5] = ["Callback", "User", "Operator", "Administrator", "OEM"];

pub fn privilege_name(level: u8) -> &'static str {
    if level == 0 {
        return "No Access";
    }
    PRIVILEGE_NAMES
        .get(level as usize - 1)
        .copied()
        .unwrap_or("No Access")
}
/// `this.cipherSuiteID = 3` — RAKP-HMAC-SHA1 + HMAC-SHA1-96 + AES-CBC-128.
pub const DEFAULT_CIPHER_SUITE: u8 = 3;

/// The default BMC key (`KG`) the original starts a session with: 20 bytes,
/// copied byte for byte from `IPMIInterfaceConfig.<init>` (`bipush -6 … 80`).
pub const DEFAULT_KG: [u8; 20] = [
    0xF6, 0xB9, 0x79, 0xD8, 0x49, 0xBE, 0x93, 0x3D, 0xD0, 0xC4, 0x1F, 0xD2, 0xC9, 0xD7, 0x7A,
    0x30, 0xAA, 0x8D, 0x3F, 0x50,
];

/// RMCP+ session header payload type flags, from `RMCPPlus
/// .setIPMIMessagePayLoadTypeByCipherSuite`: 0x80 when the suite encrypts,
/// 0x40 when it signs.
pub const PAYLOAD_ENCRYPTED: u8 = 0x80;
pub const PAYLOAD_AUTHENTICATED: u8 = 0x40;

/// `CipherSuite.CIPHER_SUITES` (`<clinit>`): the shipped table has **15 rows**
/// (ids 0…14) of {authentication, integrity, confidentiality}. The class has
/// no RAKP-HMAC-SHA256 rows and no SHA-256 integrity, unlike the IPMI 2.0
/// table; `setCipherSuiteById` walks this array and nothing more.
pub const AUTH_NAMES: [&str; 3] = ["RAKP-none", "RAKP-HMAC-SHA1", "RAKP-HMAC-MD5"];
pub const INTEGRITY_NAMES: [&str; 4] = ["None", "HMAC-SHA1-96", "HMAC-MD5-128", "MD5-128"];
pub const CONFIDENTIALITY_NAMES: [&str; 4] = ["None", "AES-CBC-128", "xRC4-128", "xRC4-40"];

/// The 15 rows of `CipherSuite.CIPHER_SUITES`, as {auth, integrity, conf}.
pub const CIPHER_SUITES: [[u8; 3]; 15] = [
    [0, 0, 0],
    [1, 0, 0],
    [1, 1, 0],
    [1, 1, 1],
    [1, 1, 2],
    [1, 1, 3],
    [2, 0, 0],
    [2, 2, 0],
    [2, 2, 1],
    [2, 2, 2],
    [2, 2, 3],
    [2, 3, 0],
    [2, 3, 1],
    [2, 3, 2],
    [2, 3, 3],
];

/// One cipher suite as the original prints it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CipherSuite {
    pub id: u8,
    pub auth: &'static str,
    pub integrity: &'static str,
    pub confidentiality: &'static str,
}

pub fn cipher_suite(id: u8) -> Option<CipherSuite> {
    let row = *CIPHER_SUITES.get(id as usize)?;
    Some(CipherSuite {
        id,
        auth: AUTH_NAMES[row[0] as usize],
        integrity: INTEGRITY_NAMES[row[1] as usize],
        confidentiality: CONFIDENTIALITY_NAMES[row[2] as usize],
    })
}

impl CipherSuite {
    /// "3: RAKP-HMAC-SHA1, HMAC-SHA1-96, AES-CBC-128"
    pub fn line(&self) -> String {
        format!(
            "{}: {}, {}, {}",
            self.id, self.auth, self.integrity, self.confidentiality
        )
    }
}

// ---------------------------------------------------------------------------
// Sensor readings (`com.supermicro.ipmi.SDRRecord.calSensorReading`)
// ---------------------------------------------------------------------------

/// `calSensorReading(int)`:
/// `value = (M * raw + B * 10^Bexp) * 10^Rexp`, then the linearisation step.
///
/// The original leaves linearisation 3, 4 and 6 unchanged (in code they are
/// `dload_2; dstore_2`), where the IPMI spec says sqrt, cube and cube-root of
/// the value. This build copies the original.
pub fn sensor_reading(
    m: i32,
    b: i32,
    bexp: i8,
    rexp: i8,
    linearization: u8,
    raw: u8,
) -> f64 {
    sensor_reading_count(m, b, bexp, rexp, linearization, raw as i32)
}

/// [`sensor_reading`] for a count that may be negative (a threshold read
/// through [`numeric_count`]).
pub fn sensor_reading_count(
    m: i32,
    b: i32,
    bexp: i8,
    rexp: i8,
    linearization: u8,
    raw: i32,
) -> f64 {
    let v = (m as f64 * raw as f64 + b as f64 * 10f64.powi(bexp as i32))
        * 10f64.powi(rexp as i32);
    match linearization {
        1 => v.ln(),
        2 => v.log10(),
        5 => v.exp(),
        7 => 1.0 / v,
        8 => v * v,
        9 => v.cbrt(),
        10 => v.sqrt(),
        11 => 1.0 / v.cbrt(),
        _ => v,
    }
}

/// `SDRRecord.getNumericDataFormatValue(byte)`: when the top two bits of
/// `sensorUnits1` are clear the reading is an unsigned byte; otherwise the
/// original keeps the sign (`sensorUnits1 & 0xC0`, then `& 0xFF`).
pub fn reading_is_unsigned(sensor_units1: u8) -> bool {
    sensor_units1 & 0xC0 == 0
}

/// The count `getNumericDataFormatValue` hands to `calSensorReading` for a
/// threshold (`getLowLimit`/`getHiLimit`): `byte & 0xFF` when the record is
/// unsigned, else the byte as a signed number (so 0xFB is −5, not 251).
pub fn numeric_count(sensor_units1: u8, raw: u8) -> i32 {
    if reading_is_unsigned(sensor_units1) {
        raw as i32
    } else {
        raw as i8 as i32
    }
}

#[cfg(test)]
mod signed_threshold_tests {
    use super::*;

    #[test]
    fn signed_records_give_negative_limits() {
        // A temperature record in two's complement: 0xFB is -5 C.
        assert_eq!(numeric_count(0x80, 0xFB), -5);
        assert_eq!(sensor_reading_count(1, 0, 0, 0, 0, numeric_count(0x80, 0xFB)), -5.0);
        // Unsigned records keep 251.
        assert_eq!(numeric_count(0x00, 0xFB), 251);
    }
}

// ---------------------------------------------------------------------------
// SEL records (`com.supermicro.ipmi.SELRecord.fromRaw`)
// ---------------------------------------------------------------------------

/// A system event log record: 16 bytes, exactly as `SELRecord.fromRaw`
/// unpacks them (it returns null for any other length).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SelRecord {
    pub id: u16,
    pub record_type: u8,
    /// Seconds since 1970-01-01 00:00:00 UTC, as the BMC counts them.
    pub timestamp: u32,
    pub generator_id: [u8; 2],
    pub evm_rev: u8,
    pub sensor_type: u8,
    pub sensor_number: u8,
    /// True when bit 7 of byte 12 is set (`eventDir = b[12] & 0x80`): a
    /// deassertion event (IPMI 2.0 table 32-1; 0 = assertion).
    pub deasserted: bool,
    pub event_type: u8,
    pub event_data: [u8; 3],
}

pub const SEL_RECORD_LEN: usize = 16;

pub fn sel_record(bytes: &[u8]) -> Option<SelRecord> {
    if bytes.len() != SEL_RECORD_LEN {
        return None;
    }
    Some(SelRecord {
        id: u16::from_le_bytes([bytes[0], bytes[1]]),
        record_type: bytes[2],
        timestamp: u32::from_le_bytes([bytes[3], bytes[4], bytes[5], bytes[6]]),
        generator_id: [bytes[7], bytes[8]],
        evm_rev: bytes[9],
        sensor_type: bytes[10],
        sensor_number: bytes[11],
        deasserted: bytes[12] & 0x80 != 0,
        event_type: bytes[12] & 0x7F,
        event_data: [bytes[13], bytes[14], bytes[15]],
    })
}

/// The inverse, used to build sample logs the same way a BMC would.
pub fn sel_record_bytes(rec: &SelRecord) -> [u8; SEL_RECORD_LEN] {
    let mut b = [0u8; SEL_RECORD_LEN];
    let id = rec.id.to_le_bytes();
    b[0] = id[0];
    b[1] = id[1];
    b[2] = rec.record_type;
    b[3..7].copy_from_slice(&rec.timestamp.to_le_bytes());
    b[7] = rec.generator_id[0];
    b[8] = rec.generator_id[1];
    b[9] = rec.evm_rev;
    b[10] = rec.sensor_type;
    b[11] = rec.sensor_number;
    b[12] = (if rec.deasserted { 0x80 } else { 0 }) | (rec.event_type & 0x7F);
    b[13] = rec.event_data[0];
    b[14] = rec.event_data[1];
    b[15] = rec.event_data[2];
    b
}

/// Sensor type codes as the original's own table names them
/// (`SensorTypeCodeSingleton.codeAddingHelper` adds "01" Temperature,
/// "02" Voltage, "03" Current, "04" Fan, "05" Physical Security,
/// "06" Platform Security; the rest follow IPMI 2.0 table 42-3).
pub fn sensor_type_name(code: u8) -> &'static str {
    match code {
        0x01 => "Temperature",
        0x02 => "Voltage",
        0x03 => "Current",
        0x04 => "Fan",
        0x05 => "Physical Security",
        0x06 => "Platform Security",
        0x07 => "Processor",
        0x08 => "Power Supply",
        0x09 => "Power Unit",
        0x0A => "Cooling Device",
        0x0B => "Other Units",
        0x0C => "Memory",
        0x0D => "Drive Slot",
        0x0E => "POST Memory Resize",
        0x0F => "System Firmware",
        0x10 => "Event Logging Disabled",
        0x11 => "Watchdog 1",
        0x12 => "System Event",
        0x13 => "Critical Interrupt",
        0x14 => "Button",
        0x15 => "Module / Board",
        0x16 => "Microcontroller",
        0x17 => "Add-in Card",
        0x18 => "Chassis",
        0x19 => "Chip Set",
        0x1A => "Other FRU",
        0x1B => "Cable / Interconnect",
        0x1C => "Terminator",
        0x1D => "System Boot",
        0x1F => "Fatal Hardware Error",
        0xC0..=0xFF => "OEM",
        _ => "Unknown",
    }
}

// ---------------------------------------------------------------------------
// Virtual media (`libSharedLibrary64.jnilib`)
// ---------------------------------------------------------------------------

/// ISO 9660 logical block size. `_CalculateISOFileBlockNum` (0xb9a0) seeks to
/// 0x8050 = 16 * 2048 + 80 — sector 16, byte 80 of the Primary Volume
/// Descriptor — and reads the volume space size there.
pub const ISO_BLOCK_SIZE: u64 = 2048;
/// File offset of the ISO volume space size (`_CalculateISOFileBlockNum`).
pub const ISO_VOLUME_SPACE_OFFSET: usize = 0x8050;
/// `_CalculateImgFileBlockNum` (0xf170) seeks to 0x1c6 and adds two 32-bit
/// little-endian counters; that sum is the image's total sector count.
pub const IMG_TOTAL_SECTORS_OFFSET: usize = 0x1c6;
/// `_MtMethod_UploadIMA` (0x39a0) refuses any image larger than 0x168000
/// bytes: 1,474,560 = 1.44 MB, the floppy limit.
pub const IMA_UPLOAD_LIMIT: usize = 0x16_8000;
/// `_Encrypt_RC4` (0x140a0) feeds these 20 bytes to `RC4_init`: the fixed key
/// every virtual-media packet on the wire is encrypted with.
pub const VM_RC4_KEY: [u8; 20] = *b"BX80570E3110Q814A447";
/// The CGI the original POSTs an ISO to (`_MtMethod_UploadIMA`, string at
/// 0x2b380) and GETs to eject it (0x2b450).
pub const VM_ISO_IN: &str = "/cgi-bin/uimapin.cgi?tagid=";
pub const VM_ISO_OUT: &str = "/cgi-bin/uimapout.cgi?tagid=";
/// The floppy pair (strings at 0x2b550 and 0x2b620).
pub const VM_FLOPPY_IN: &str = "/cgi-bin/uisopin.cgi?tagid=";
pub const VM_FLOPPY_OUT: &str = "/cgi-bin/uisopout.cgi?tagid=";
/// Every request carries `User-Agent: ATEN` and a `SID` cookie (0x2b3a0).
pub const VM_USER_AGENT: &str = "ATEN";
/// `Content-Length` is the file size plus 0x75 + 0x2f = 164 bytes of multipart
/// envelope (`_MtMethod_UploadIMA`).
pub const VM_HTTP_OVERHEAD: usize = 0x75 + 0x2f;
/// Device identification strings `_FillDevID` (0xc1a0) puts in the drive
/// record, so the guest sees a Supermicro drive.
pub const VM_DEVICE_IDS: [&str; 3] = [
    "ATEN    Virtual CDROM   YS0J",
    "ATEN    Virtual CDROM   3000",
    "ATEN    Virtual Floppy  3000",
];
/// `_MtVM_Engine` (0x13fd0) switches on the top three bits of the media type:
/// 0x20 selects the file-storage (drive) engine, 0x40 the optical engine, and
/// the low five bits index the slot (up to 32). Anything else returns -1.
pub const VM_MEDIA_CLASS_MASK: u8 = 0xE0;
pub const VM_MEDIA_DRIVE: u8 = 0x20;
pub const VM_MEDIA_OPTICAL: u8 = 0x40;
pub const VM_SLOTS: u8 = 32;

/// Which engine `_MtVM_Engine` picks for a media type byte, or None for the
/// -1 it returns for everything it does not know.
pub fn vm_engine(media_type: u8) -> Option<(&'static str, u8)> {
    match media_type & VM_MEDIA_CLASS_MASK {
        VM_MEDIA_DRIVE => Some(("drive", media_type & !VM_MEDIA_CLASS_MASK)),
        VM_MEDIA_OPTICAL => Some(("optical", media_type & !VM_MEDIA_CLASS_MASK)),
        _ => None,
    }
}

/// Volume space size of an ISO 9660 image, as `_CalculateISOFileBlockNum`
/// reads it: a big-endian 64-bit count of 2048-byte blocks at 0x8050.
pub fn iso_total_blocks(image: &[u8]) -> Option<u64> {
    let at = ISO_VOLUME_SPACE_OFFSET;
    let bytes = image.get(at..at + 8)?;
    let mut v = [0u8; 8];
    v.copy_from_slice(bytes);
    Some(u64::from_be_bytes(v))
}

/// Total sectors of an IMA/IMG image, as `_CalculateImgFileBlockNum` reads it:
/// two 32-bit little-endian counters at 0x1c6 and 0x1ca, added together.
pub fn img_total_sectors(image: &[u8]) -> Option<u32> {
    let at = IMG_TOTAL_SECTORS_OFFSET;
    let bytes = image.get(at..at + 8)?;
    let lo = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    let hi = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    Some(lo.wrapping_add(hi))
}

/// `_MtMethod_UploadIMA` writes `Content-Length: size + 0x75 + 0x2f`.
pub fn vm_content_length(image_len: usize) -> usize {
    image_len + VM_HTTP_OVERHEAD
}

/// The tag the original puts in the URL: 12 characters from `[0-9a-f]`, with
/// the first one replaced by the device index + 1 ('1'..'9').
pub fn vm_tag(device_index: u8, pick: &mut dyn FnMut(u8) -> u8) -> String {
    let mut s = String::with_capacity(12);
    s.push((b'1' + device_index.min(8)) as char);
    for _ in 1..12 {
        let n = pick(16) % 16;
        s.push(if n < 10 { (b'0' + n) as char } else { (b'a' + n - 10) as char });
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_volume_space_is_read_from_sector_16() {
        let mut img = vec![0u8; ISO_VOLUME_SPACE_OFFSET + 8];
        img[ISO_VOLUME_SPACE_OFFSET..ISO_VOLUME_SPACE_OFFSET + 8]
            .copy_from_slice(&1234u64.to_be_bytes());
        assert_eq!(iso_total_blocks(&img), Some(1234));
        // 1234 blocks of 2048 bytes
        assert_eq!(iso_total_blocks(&img).unwrap() * ISO_BLOCK_SIZE, 2_527_232);
        assert_eq!(iso_total_blocks(&img[..100]), None);
    }

    #[test]
    fn img_sectors_are_the_sum_of_the_two_counters() {
        let mut img = vec![0u8; IMG_TOTAL_SECTORS_OFFSET + 8];
        img[IMG_TOTAL_SECTORS_OFFSET..IMG_TOTAL_SECTORS_OFFSET + 4]
            .copy_from_slice(&2880u32.to_le_bytes());
        img[IMG_TOTAL_SECTORS_OFFSET + 4..IMG_TOTAL_SECTORS_OFFSET + 8]
            .copy_from_slice(&0u32.to_le_bytes());
        assert_eq!(img_total_sectors(&img), Some(2880)); // 1.44 MB floppy
        assert_eq!(2880 * 512, IMA_UPLOAD_LIMIT as u32);
    }

    #[test]
    fn sel_record_round_trips_the_original_layout() {
        let rec = SelRecord {
            id: 0x0102,
            record_type: 0x02,
            timestamp: 1_700_000_000,
            generator_id: [0x20, 0x00],
            evm_rev: 0x04,
            sensor_type: 0x01,
            sensor_number: 0x31,
            deasserted: true,
            event_type: 0x01,
            event_data: [0x00, 0x85, 0xFF],
        };
        let bytes = sel_record_bytes(&rec);
        assert_eq!(bytes[0], 0x02);
        assert_eq!(bytes[1], 0x01);
        assert_eq!(bytes[12], 0x81);
        assert_eq!(sel_record(&bytes), Some(rec));
        assert_eq!(sel_record(&bytes[..15]), None);
    }

    #[test]
    fn sensor_reading_matches_the_original_formula() {
        // Temperature: M=1, B=0, K1=K2=0, raw 31 -> 31.0
        assert_eq!(sensor_reading(1, 0, 0, 0, 0, 31), 31.0);
        // Fan: M=25, raw 168 -> 4200 RPM
        assert_eq!(sensor_reading(25, 0, 0, 0, 0, 168), 4200.0);
        // +12 V rail: M=5, K2=-2, raw 242 -> 12.10 V
        assert!((sensor_reading(5, 0, 0, -2, 0, 242) - 12.10).abs() < 1e-9);
        // B term: M=1, raw 100, B=231, K2=-2 -> 3.31 V
        assert!((sensor_reading(1, 231, 0, -2, 0, 100) - 3.31).abs() < 1e-9);
        // linearisation 10 is sqrt, 7 is 1/x, 9 is cbrt
        assert!((sensor_reading(1, 0, 0, 0, 10, 4) - 2.0).abs() < 1e-9);
        assert!((sensor_reading(1, 0, 0, 0, 7, 4) - 0.25).abs() < 1e-9);
        assert!((sensor_reading(1, 0, 0, 0, 9, 27) - 3.0).abs() < 1e-9);
        // ... but 3, 4 and 6 are left alone, as the original does
        assert_eq!(sensor_reading(1, 0, 0, 0, 3, 27), 27.0);
        assert_eq!(sensor_reading(1, 0, 0, 0, 6, 27), 27.0);
    }

    #[test]
    fn cipher_suite_table_matches_the_original() {
        let s = cipher_suite(3).unwrap();
        assert_eq!(s.auth, "RAKP-HMAC-SHA1");
        assert_eq!(s.integrity, "HMAC-SHA1-96");
        assert_eq!(s.confidentiality, "AES-CBC-128");
        assert_eq!(s.line(), "3: RAKP-HMAC-SHA1, HMAC-SHA1-96, AES-CBC-128");
        assert_eq!(cipher_suite(0).unwrap().confidentiality, "None");
        // `CipherSuite.<clinit>` ships 15 rows: 14 is the last, and RC4 is
        // the confidentiality of 4, 9 and 14.
        assert_eq!(cipher_suite(14).unwrap().confidentiality, "xRC4-40");
        assert_eq!(cipher_suite(4).unwrap().confidentiality, "xRC4-128");
        assert!(cipher_suite(15).is_none());
        assert!(cipher_suite(18).is_none());
    }

    #[test]
    fn vm_engine_and_tag_follow_the_original() {
        assert_eq!(vm_engine(0x20), Some(("drive", 0)));
        assert_eq!(vm_engine(0x41), Some(("optical", 1)));
        assert_eq!(vm_engine(0x60), None);
        let tag = vm_tag(1, &mut |n| n);
        assert_eq!(tag.len(), 12);
        assert!(tag.starts_with('2'));
        assert_eq!(vm_content_length(1_474_560), 1_474_560 + 164);
        assert_eq!(VM_RC4_KEY.len(), 20);
    }

    #[test]
    fn payload_flags_match_setipmimessagepayloadtypebyciphersuite() {
        assert_eq!(PAYLOAD_ENCRYPTED | PAYLOAD_AUTHENTICATED, 0xC0);
    }
}
