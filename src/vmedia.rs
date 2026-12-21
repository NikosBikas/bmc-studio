//! Virtual CD-ROM for ATEN-firmware Supermicro boards (X9/X10/X11 class).
//!
//! The original's "Virtual Media" panel for these boards does everything over
//! the IPMI session, not over the web pages: one Supermicro OEM command,
//! NetFn 0x30 (request byte 0xC0), command 0x68, whose first data byte picks
//! the operation:
//!
//! | sub  | request data                      | answer                        |
//! |------|-----------------------------------|-------------------------------|
//! | 0x0C | `0C`                              | one status byte per device    |
//! | 0x0D | `0D <param> <ASCII, no NUL>`      | -                             |
//! | 0x0E | `0E <mode>`                       | -                             |
//! | 0x0F | `0F`                              | -                             |
//! | 0x17 | `17`                              | share (SMB) state byte        |
//!
//! Param 0 = share host, 1 = path to image, 2 = user, 3 = password. User and
//! password are only sent when filled in. Mount mode is 2 when the board's
//! System GUID starts with the ASCII bytes "7001MS" (an ATEN BMC), else 0.
//! A mount is confirmed by polling the device status once a second for up to
//! 12 s; a device byte of 4 means "an ISO image is mounted".
//!
//! Completion code 0xD5 means the board wants the SFT-OOB-LIC key; 0xCC on
//! the mount means an image is already mounted.

use std::sync::mpsc::{channel, Receiver};
use std::time::Duration;

pub const NETFN: u8 = 0x30;
pub const CMD: u8 = 0x68;
pub const SUB_DEVICE_STATUS: u8 = 0x0C;
pub const SUB_SET_PARAM: u8 = 0x0D;
pub const SUB_MOUNT: u8 = 0x0E;
pub const SUB_UNMOUNT: u8 = 0x0F;
pub const SUB_SHARE_STATUS: u8 = 0x17;

pub const PARAM_HOST: u8 = 0;
pub const PARAM_PATH: u8 = 1;
pub const PARAM_USER: u8 = 2;
pub const PARAM_PASSWORD: u8 = 3;

/// Device status byte meaning "an ISO image is mounted".
pub const DEVICE_ISO: u8 = 4;
/// Completion code for a missing SFT-OOB-LIC licence.
pub const CC_NO_LICENSE: u8 = 0xD5;
/// Completion code on mount when an image is already mounted.
pub const CC_ALREADY_MOUNTED: u8 = 0xCC;

/// How many one-second polls a mount waits for the image to show up.
pub const MOUNT_POLLS: u32 = 12;

const LICENSE_TEXT: &str = "Please activate the SFT-OOB-LIC node product key for this command";

// ---------------------------------------------------------------------------
// Request building and answer reading (pure).

pub fn status_request() -> Vec<u8> {
    vec![SUB_DEVICE_STATUS]
}

pub fn set_param_request(param: u8, value: &str) -> Vec<u8> {
    let mut v = vec![SUB_SET_PARAM, param];
    v.extend_from_slice(value.as_bytes());
    v
}

pub fn mount_request(mode: u8) -> Vec<u8> {
    vec![SUB_MOUNT, mode]
}

pub fn unmount_request() -> Vec<u8> {
    vec![SUB_UNMOUNT]
}

pub fn share_status_request() -> Vec<u8> {
    vec![SUB_SHARE_STATUS]
}

/// An ATEN BMC's System GUID begins with the ASCII text "7001MS".
pub fn is_aten_guid(guid: &[u8]) -> bool {
    guid.starts_with(b"7001MS")
}

/// The mount mode byte for a board with this GUID (none if it was unreadable).
pub fn mount_mode(guid: Option<&[u8]>) -> u8 {
    match guid {
        Some(g) if is_aten_guid(g) => 2,
        _ => 0,
    }
}

/// Text for one device status byte, as the panel shows it.
pub fn device_text(b: u8) -> String {
    match b {
        0x00 => "IMA File".into(),
        0x03 => "Disk Device".into(),
        DEVICE_ISO => "There is an iso file mounted".into(),
        0xFF => "Empty device".into(),
        other => format!("({other:02X})"),
    }
}

/// True when the status answer shows a mounted image on a device the given
/// mount mode can use (mode 2: devices 1-2; mode 0: devices 1-3).
pub fn iso_mounted_for(status: &[u8], mode: u8) -> bool {
    let n = if mode == 2 { 2 } else { 3 };
    status.iter().take(n).any(|b| *b == DEVICE_ISO)
}

/// True when any device reports a mounted image.
pub fn any_iso_mounted(status: &[u8]) -> bool {
    status.iter().any(|b| *b == DEVICE_ISO)
}

/// Text for the share-connection state byte (sub-command 0x17).
pub fn share_status_text(b: u8) -> Option<&'static str> {
    Some(match b {
        0 => "unmounted",
        1 => "in progress",
        2 => "success",
        3 => "connection failure",
        4 => "logon failure",
        5 => "iso not exist",
        6 => "vm internal error",
        _ => return None,
    })
}

// ---------------------------------------------------------------------------
// Field checks (the same character rules the original applies before mounting).

fn host_chars_ok(s: &str) -> bool {
    s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.' || c == ':')
}

/// Share host: a name/IPv4/IPv6 made of letters, digits, `-`, `.`, `:`; or an
/// `http:`/`https:` prefix (with optional `//`) followed by the same.
pub fn valid_host(host: &str) -> bool {
    if host.starts_with("http") {
        let rest = host
            .strip_prefix("https:")
            .or_else(|| host.strip_prefix("http:"));
        match rest {
            Some(r) => host_chars_ok(r.strip_prefix("//").unwrap_or(r)),
            None => false,
        }
    } else {
        !host.is_empty() && host_chars_ok(host)
    }
}

/// Path to image: starts with `/` or `\`, ends in `.iso` (any case), uses
/// only letters, digits and `@^.-_/\`, and never has two separators in a row.
pub fn valid_image_path(path: &str) -> bool {
    let b = path.as_bytes();
    if b.len() < 5 || !(b[0] == b'/' || b[0] == b'\\') {
        return false;
    }
    if !path.to_ascii_lowercase().ends_with(".iso") {
        return false;
    }
    let ok_chars = path.chars().all(|c| {
        c.is_ascii_alphanumeric() || matches!(c, '@' | '^' | '.' | '-' | '_' | '/' | '\\')
    });
    let sep = |c: u8| c == b'/' || c == b'\\';
    let doubled = b.windows(2).any(|w| sep(w[0]) && sep(w[1]));
    ok_chars && !doubled
}

/// User / password: letters, digits and `^` only.
pub fn valid_account(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '^')
}

/// The share settings typed into the panel.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Share {
    pub host: String,
    pub path: String,
    pub user: String,
    pub password: String,
}

impl Share {
    pub fn trimmed(host: &str, path: &str, user: &str, password: &str) -> Share {
        Share {
            host: host.trim().into(),
            path: path.trim().into(),
            user: user.trim().into(),
            password: password.trim().into(),
        }
    }

    /// The first problem with the fields, if any.
    pub fn check(&self) -> Result<(), String> {
        if self.host.is_empty() {
            return Err("Share host cannot be empty".into());
        }
        if !valid_host(&self.host) {
            return Err("Share host contains characters the board does not accept".into());
        }
        if self.path.is_empty() {
            return Err("Path to image cannot be empty".into());
        }
        if !valid_image_path(&self.path) {
            return Err(
                "Path to image must start with / or \\, end in .iso and use only letters, digits and @^.-_/\\"
                    .into(),
            );
        }
        if !self.user.is_empty() && !valid_account(&self.user) {
            return Err("User may only contain letters, digits and ^".into());
        }
        if !self.password.is_empty() && !valid_account(&self.password) {
            return Err("Password may only contain letters, digits and ^".into());
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// The operations, over anything that can send a raw IPMI command.

/// Sends one IPMI request and returns (completion code, data).
pub trait Raw {
    fn raw(&mut self, netfn: u8, cmd: u8, data: &[u8]) -> Result<(u8, Vec<u8>), String>;
}

impl Raw for crate::ipmi::Client {
    fn raw(&mut self, netfn: u8, cmd: u8, data: &[u8]) -> Result<(u8, Vec<u8>), String> {
        self.command_cc(netfn, cmd, data)
    }
}

fn oem(bmc: &mut dyn Raw, data: &[u8]) -> Result<(u8, Vec<u8>), String> {
    bmc.raw(NETFN, CMD, data)
}

fn cc_text(cc: u8) -> String {
    format!("completion code {cc:02X}h")
}

/// Reads the per-device status bytes.
pub fn read_status(bmc: &mut dyn Raw) -> Result<Vec<u8>, String> {
    let (cc, data) = oem(bmc, &status_request())?;
    match cc {
        0 => Ok(data),
        CC_NO_LICENSE => Err(LICENSE_TEXT.into()),
        _ => Err(format!(
            "This device doesn't support the virtual media function ({})",
            cc_text(cc)
        )),
    }
}

/// Stores host, path and (when given) user and password on the board.
/// `between` runs after the host is stored (the mount reads the GUID there).
fn store_share(bmc: &mut dyn Raw, share: &Share, between: &mut dyn FnMut(&mut dyn Raw)) -> Result<(), String> {
    let set = |bmc: &mut dyn Raw, param: u8, value: &str, what: &str| -> Result<(), String> {
        let (cc, _) = oem(bmc, &set_param_request(param, value))
            .map_err(|e| format!("Set {what} error: {e}"))?;
        match cc {
            0 => Ok(()),
            CC_NO_LICENSE => Err(LICENSE_TEXT.into()),
            _ => Err(format!("Set {what} error ({})", cc_text(cc))),
        }
    };
    set(bmc, PARAM_HOST, &share.host, "share host")?;
    between(bmc);
    set(bmc, PARAM_PATH, &share.path, "path to image")?;
    if !share.user.is_empty() {
        set(bmc, PARAM_USER, &share.user, "user name")?;
    }
    if !share.password.is_empty() {
        set(bmc, PARAM_PASSWORD, &share.password, "password")?;
    }
    Ok(())
}

/// Stores the share settings without mounting.
pub fn save_share(bmc: &mut dyn Raw, share: &Share) -> Result<(), String> {
    share.check()?;
    store_share(bmc, share, &mut |_| {})
}

/// Stores the share settings, mounts, and waits for the image to appear.
/// `sleep` is called before each status poll (one second on a real board).
/// Returns the last device status.
pub fn mount(bmc: &mut dyn Raw, share: &Share, sleep: &mut dyn FnMut()) -> Result<Vec<u8>, String> {
    share.check()?;
    let mut mode = 0;
    store_share(bmc, share, &mut |bmc| {
        // Get System GUID (App 0x06, cmd 0x37); unreadable means mode 0.
        let guid = match bmc.raw(0x06, 0x37, &[]) {
            Ok((0, g)) => Some(g),
            _ => None,
        };
        mode = mount_mode(guid.as_deref());
    })?;

    let (cc, _) = oem(bmc, &mount_request(mode)).map_err(|e| format!("Mount ISO image failed: {e}"))?;
    match cc {
        0 => {}
        CC_ALREADY_MOUNTED => {
            return Err("An ISO file is already mounted. Please unmount it first".into())
        }
        CC_NO_LICENSE => return Err(LICENSE_TEXT.into()),
        _ => return Err(format!("Mount ISO image failed ({})", cc_text(cc))),
    }

    for _ in 0..MOUNT_POLLS {
        sleep();
        if let Ok((0, status)) = oem(bmc, &status_request()) {
            if iso_mounted_for(&status, mode) {
                return Ok(status);
            }
        }
    }
    // Not mounted: ask the board what happened with the share.
    let why = match oem(bmc, &share_status_request()) {
        Ok((0, d)) => d.first().and_then(|b| share_status_text(*b)),
        _ => None,
    };
    Err(match why {
        Some(w) => format!("Mount ISO image failed: share status \"{w}\""),
        None => "Mount ISO image failed".into(),
    })
}

/// Ejects the mounted image.
pub fn unmount(bmc: &mut dyn Raw) -> Result<(), String> {
    let (cc, _) = oem(bmc, &unmount_request()).map_err(|e| format!("Unmount ISO image failed: {e}"))?;
    match cc {
        0 => Ok(()),
        CC_NO_LICENSE => Err(LICENSE_TEXT.into()),
        _ => Err(format!("Unmount ISO image failed ({})", cc_text(cc))),
    }
}

// ---------------------------------------------------------------------------
// Background worker for the page.

#[derive(Clone, Debug)]
pub enum Job {
    Refresh,
    Save(Share),
    Mount(Share),
    Unmount,
}

/// What a background job reports back to the page.
#[derive(Clone, Debug)]
pub struct Outcome {
    pub ok: bool,
    pub message: String,
    /// Device status read at the end, when it could be read.
    pub devices: Option<Vec<u8>>,
}

/// Runs one job on its own IPMI session (as the original does: a fresh
/// session per action) on a worker thread.
pub fn run_in_background(host: String, user: String, password: String, job: Job) -> Receiver<Outcome> {
    let (tx, rx) = channel();
    let _ = std::thread::Builder::new()
        .name("vmedia".into())
        .spawn(move || {
            let out = run(&host, &user, &password, job);
            let _ = tx.send(out);
        });
    rx
}

fn run(host: &str, user: &str, password: &str, job: Job) -> Outcome {
    let timeout = Duration::from_secs(crate::mechanics::DEFAULT_TIMEOUT_S as u64);
    let mut client = match crate::ipmi::Client::open(
        host,
        user,
        password,
        crate::mechanics::DEFAULT_CIPHER_SUITE,
        timeout,
        crate::mechanics::DEFAULT_RETRY,
    ) {
        Ok(c) => c,
        Err(e) => {
            return Outcome {
                ok: false,
                message: format!("Can not connect to the BMC: {e}"),
                devices: None,
            }
        }
    };
    let out = run_on(&mut client, job, &mut || std::thread::sleep(Duration::from_secs(1)));
    client.close();
    out
}

/// One job on an open session; the device status is re-read afterwards.
pub fn run_on(bmc: &mut dyn Raw, job: Job, sleep: &mut dyn FnMut()) -> Outcome {
    let (result, done) = match job {
        Job::Refresh => match read_status(bmc) {
            Ok(s) => {
                return Outcome {
                    ok: true,
                    message: "Virtual media status refreshed".into(),
                    devices: Some(s),
                }
            }
            Err(e) => {
                return Outcome {
                    ok: false,
                    message: e,
                    devices: None,
                }
            }
        },
        Job::Save(share) => (save_share(bmc, &share), "Virtual media share settings saved on the board"),
        Job::Mount(share) => (mount(bmc, &share, sleep).map(|_| ()), "Mount ISO image successfully"),
        Job::Unmount => (unmount(bmc), "Unmount ISO image successfully"),
    };
    let devices = read_status(bmc).ok();
    match result {
        Ok(()) => Outcome {
            ok: true,
            message: done.into(),
            devices,
        },
        Err(e) => Outcome {
            ok: false,
            message: e,
            devices,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    /// Answers queued in order; records every request.
    struct Fake {
        answers: VecDeque<Result<(u8, Vec<u8>), String>>,
        sent: Vec<(u8, u8, Vec<u8>)>,
    }

    impl Fake {
        fn new(answers: Vec<Result<(u8, Vec<u8>), String>>) -> Fake {
            Fake {
                answers: answers.into(),
                sent: Vec::new(),
            }
        }
    }

    impl Raw for Fake {
        fn raw(&mut self, netfn: u8, cmd: u8, data: &[u8]) -> Result<(u8, Vec<u8>), String> {
            self.sent.push((netfn, cmd, data.to_vec()));
            self.answers.pop_front().unwrap_or(Ok((0, vec![])))
        }
    }

    fn share() -> Share {
        Share::trimmed(" 192.168.1.5 ", "/isos/ubuntu.iso", "bob", "pw1")
    }

    #[test]
    fn requests_have_the_original_bytes() {
        assert_eq!(status_request(), vec![0x0C]);
        assert_eq!(mount_request(2), vec![0x0E, 0x02]);
        assert_eq!(unmount_request(), vec![0x0F]);
        assert_eq!(share_status_request(), vec![0x17]);
        assert_eq!(
            set_param_request(PARAM_PATH, "/a.iso"),
            vec![0x0D, 0x01, b'/', b'a', b'.', b'i', b's', b'o']
        );
        assert_eq!(NETFN << 2, 0xC0);
        assert_eq!(CMD, 0x68);
    }

    #[test]
    fn aten_guid_picks_mode_2() {
        let mut g = b"7001MS".to_vec();
        g.extend_from_slice(&[0; 10]);
        assert!(is_aten_guid(&g));
        assert_eq!(mount_mode(Some(&g)), 2);
        assert_eq!(mount_mode(Some(&[0x37, 0x30, 0x30])), 0);
        assert_eq!(mount_mode(None), 0);
    }

    #[test]
    fn device_bytes_read_like_the_panel() {
        assert_eq!(device_text(0xFF), "Empty device");
        assert_eq!(device_text(4), "There is an iso file mounted");
        assert_eq!(device_text(0), "IMA File");
        assert_eq!(device_text(3), "Disk Device");
        assert_eq!(device_text(0x01), "(01)");
        assert!(iso_mounted_for(&[0xFF, 4, 0xFF], 2));
        assert!(!iso_mounted_for(&[0xFF, 0xFF, 4], 2));
        assert!(iso_mounted_for(&[0xFF, 0xFF, 4], 0));
        assert_eq!(share_status_text(5), Some("iso not exist"));
        assert_eq!(share_status_text(9), None);
    }

    #[test]
    fn field_rules() {
        assert!(valid_host("192.168.1.5"));
        assert!(valid_host("fe80::1"));
        assert!(valid_host("nas-01.local"));
        assert!(valid_host("http://srv.example"));
        assert!(valid_host("https:srv"));
        assert!(!valid_host("srv name"));
        assert!(!valid_host("\\\\srv"));
        assert!(!valid_host("httpx://srv"));
        assert!(valid_image_path("/isos/ubuntu-22.04_x.ISO"));
        assert!(valid_image_path("\\share\\win.iso"));
        assert!(!valid_image_path("isos/a.iso"));
        assert!(!valid_image_path("/isos//a.iso"));
        assert!(!valid_image_path("/isos/a b.iso"));
        assert!(!valid_image_path("/isos/a.img"));
        assert!(valid_account("Admin^1"));
        assert!(!valid_account("a b"));
        assert!(share().check().is_ok());
        assert!(Share::trimmed("", "/a.iso", "", "").check().is_err());
    }

    #[test]
    fn save_sends_host_path_user_password() {
        let mut f = Fake::new(vec![]);
        save_share(&mut f, &share()).unwrap();
        let datas: Vec<Vec<u8>> = f.sent.iter().map(|s| s.2.clone()).collect();
        assert!(f.sent.iter().all(|s| s.0 == 0x30 && s.1 == 0x68));
        assert_eq!(datas[0], set_param_request(0, "192.168.1.5"));
        assert_eq!(datas[1], set_param_request(1, "/isos/ubuntu.iso"));
        assert_eq!(datas[2], set_param_request(2, "bob"));
        assert_eq!(datas[3], set_param_request(3, "pw1"));
        assert_eq!(datas.len(), 4);
    }

    #[test]
    fn empty_user_and_password_are_not_sent() {
        let mut f = Fake::new(vec![]);
        save_share(&mut f, &Share::trimmed("h", "/a.iso", "", "")).unwrap();
        assert_eq!(f.sent.len(), 2);
    }

    #[test]
    fn mount_on_aten_board_polls_until_mounted() {
        let mut guid = b"7001MS".to_vec();
        guid.extend_from_slice(&[1; 10]);
        let mut f = Fake::new(vec![
            Ok((0, vec![])),              // host
            Ok((0, guid)),                // GUID
            Ok((0, vec![])),              // path
            Ok((0, vec![])),              // user
            Ok((0, vec![])),              // password
            Ok((0, vec![])),              // mount
            Ok((0, vec![0xFF, 0xFF])),    // poll 1
            Ok((0, vec![4, 0xFF])),       // poll 2
        ]);
        let mut sleeps = 0;
        let st = mount(&mut f, &share(), &mut || sleeps += 1).unwrap();
        assert_eq!(st, vec![4, 0xFF]);
        assert_eq!(sleeps, 2);
        assert_eq!((f.sent[1].0, f.sent[1].1), (0x06, 0x37));
        assert_eq!(f.sent[5].2, vec![0x0E, 0x02]);
    }

    #[test]
    fn mount_failure_reports_share_state() {
        let mut answers = vec![
            Ok((0, vec![])),
            Err("no guid".to_string()),
            Ok((0, vec![])),
            Ok((0, vec![])),
            Ok((0, vec![])),
            Ok((0, vec![])),
        ];
        for _ in 0..MOUNT_POLLS {
            answers.push(Ok((0, vec![0xFF, 0xFF, 0xFF])));
        }
        answers.push(Ok((0, vec![4])));
        let mut f = Fake::new(answers);
        let e = mount(&mut f, &share(), &mut || {}).unwrap_err();
        assert!(e.contains("logon failure"), "{e}");
        assert_eq!(f.sent[5].2, vec![0x0E, 0x00]);
        assert_eq!(f.sent.last().unwrap().2, vec![0x17]);
    }

    #[test]
    fn completion_codes_become_messages() {
        let mut f = Fake::new(vec![Ok((0xD5, vec![]))]);
        assert!(read_status(&mut f).unwrap_err().contains("SFT-OOB-LIC"));
        let mut f = Fake::new(vec![
            Ok((0, vec![])),
            Ok((0, b"7001MSxxxxxxxxxx".to_vec())),
            Ok((0, vec![])),
            Ok((0, vec![])),
            Ok((0, vec![])),
            Ok((0xCC, vec![])),
        ]);
        assert!(mount(&mut f, &share(), &mut || {}).unwrap_err().contains("already mounted"));
        let mut f = Fake::new(vec![Ok((0xC1, vec![]))]);
        assert!(unmount(&mut f).unwrap_err().contains("C1h"));
    }

    #[test]
    fn jobs_reread_status_afterwards() {
        let mut f = Fake::new(vec![Ok((0, vec![])), Ok((0, vec![0xFF, 0xFF]))]);
        let out = run_on(&mut f, Job::Unmount, &mut || {});
        assert!(out.ok);
        assert_eq!(out.devices, Some(vec![0xFF, 0xFF]));
        assert_eq!(f.sent[0].2, vec![0x0F]);
        assert_eq!(f.sent[1].2, vec![0x0C]);

        let mut f = Fake::new(vec![Ok((0, vec![0xFF, 4]))]);
        let out = run_on(&mut f, Job::Refresh, &mut || {});
        assert!(out.ok && any_iso_mounted(out.devices.as_ref().unwrap()));
    }
}
