//! The systems a person adds by hand, kept between runs.
//!
//! The original keeps its system list in `IPMIView.properties` next to the
//! program. This rebuild writes a small text file in the platform's settings
//! folder instead: one system per line, tab-separated name, address,
//! description and login name. Passwords are never written to that file;
//! "save ID and Password" keeps them in the Keychain on macOS (see
//! `save_password`).

use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Saved {
    pub name: String,
    pub ip: String,
    pub description: String,
    pub user: String,
}

/// `~/Library/Application Support/BMC Studio` on macOS, `%APPDATA%\BMC
/// Studio` on Windows, `$XDG_CONFIG_HOME/bmc-studio` (or `~/.config/…`)
/// elsewhere. `BMC_STUDIO_HOME` (or the older `IPMI_CONSOLE_HOME`)
/// overrides it (used by the tests).
pub fn folder() -> Option<PathBuf> {
    if let Some(p) = home_override() {
        return Some(p);
    }
    let (new, _) = folders()?;
    Some(new)
}

fn home_override() -> Option<PathBuf> {
    std::env::var_os("BMC_STUDIO_HOME").or_else(|| std::env::var_os("IPMI_CONSOLE_HOME")).map(PathBuf::from)
}

/// (settings folder, the folder of the app's earlier name "IPMI Console").
fn folders() -> Option<(PathBuf, PathBuf)> {
    if cfg!(target_os = "macos") {
        let base = PathBuf::from(std::env::var_os("HOME")?).join("Library/Application Support");
        return Some((base.join("BMC Studio"), base.join("IPMI Console")));
    }
    if cfg!(windows) {
        let base = PathBuf::from(std::env::var_os("APPDATA")?);
        return Some((base.join("BMC Studio"), base.join("IPMI Console")));
    }
    let base = match std::env::var_os("XDG_CONFIG_HOME") {
        Some(x) => PathBuf::from(x),
        None => PathBuf::from(std::env::var_os("HOME")?).join(".config"),
    };
    Some((base.join("bmc-studio"), base.join("ipmi-console")))
}

/// The app was called "IPMI Console": its settings folder (systems, cache,
/// certificates, log) moves to the new name once, at start.
pub fn migrate_old_name() {
    if cfg!(test) || home_override().is_some() {
        return;
    }
    if let Some((new, old)) = folders() {
        if !new.exists() && old.is_dir() {
            let _ = std::fs::rename(&old, &new);
        }
    }
}

fn file() -> Option<PathBuf> {
    folder().map(|f| f.join("systems.tsv"))
}

fn escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\t', "\\t").replace('\n', "\\n").replace('\r', "")
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c == '\\' {
            match it.next() {
                Some('t') => out.push('\t'),
                Some('n') => out.push('\n'),
                Some(other) => out.push(other),
                None => {}
            }
        } else {
            out.push(c);
        }
    }
    out
}

pub fn encode(list: &[Saved]) -> String {
    let mut out = String::from("# BMC Studio systems: name, address, description, user\n");
    for s in list {
        out.push_str(&format!(
            "{}\t{}\t{}\t{}\n",
            escape(&s.name),
            escape(&s.ip),
            escape(&s.description),
            escape(&s.user)
        ));
    }
    out
}

pub fn decode(text: &str) -> Vec<Saved> {
    text.lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .filter_map(|l| {
            let f: Vec<String> = l.split('\t').map(unescape).collect();
            let name = f.first()?.trim().to_string();
            let ip = f.get(1)?.trim().to_string();
            if name.is_empty() || ip.is_empty() {
                return None;
            }
            Some(Saved {
                name,
                ip,
                description: f.get(2).cloned().unwrap_or_default(),
                user: f.get(3).cloned().unwrap_or_default(),
            })
        })
        .collect()
}

pub fn load() -> Vec<Saved> {
    file()
        .and_then(|f| std::fs::read_to_string(f).ok())
        .map(|t| decode(&t))
        .unwrap_or_default()
}

pub fn save(list: &[Saved]) -> Result<(), String> {
    let path = file().ok_or("no settings folder on this computer")?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    // Write next to it, then move over, so a crash never leaves half a list.
    let tmp = path.with_extension("tsv.new");
    std::fs::write(&tmp, encode(list)).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| e.to_string())
}

/// A group of systems as kept on disk: members by system name, because
/// system ids are handed out afresh at every start.
#[derive(Clone, Debug, PartialEq)]
pub struct SavedGroup {
    pub name: String,
    pub description: String,
    pub members: Vec<String>,
}

fn groups_file() -> Option<PathBuf> {
    folder().map(|f| f.join("groups.tsv"))
}

pub fn encode_groups(list: &[SavedGroup]) -> String {
    let mut out = String::from("# BMC Studio groups: name, description, then the member systems' names\n");
    for g in list {
        let mut line = format!("{}\t{}", escape(&g.name), escape(&g.description));
        for m in &g.members {
            line.push('\t');
            line.push_str(&escape(m));
        }
        out.push_str(&line);
        out.push('\n');
    }
    out
}

pub fn decode_groups(text: &str) -> Vec<SavedGroup> {
    text.lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .filter_map(|l| {
            let f: Vec<String> = l.split('\t').map(unescape).collect();
            let name = f.first()?.trim().to_string();
            (!name.is_empty()).then(|| SavedGroup {
                name,
                description: f.get(1).cloned().unwrap_or_default(),
                members: f.iter().skip(2).filter(|m| !m.is_empty()).cloned().collect(),
            })
        })
        .collect()
}

/// The groups saved earlier; `None` before the first save, so the sample
/// groups show on a fresh install.
pub fn load_groups() -> Option<Vec<SavedGroup>> {
    groups_file().and_then(|f| std::fs::read_to_string(f).ok()).map(|t| decode_groups(&t))
}

pub fn save_groups(list: &[SavedGroup]) -> Result<(), String> {
    let path = groups_file().ok_or("no settings folder on this computer")?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let tmp = path.with_extension("tsv.new");
    std::fs::write(&tmp, encode_groups(list)).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| e.to_string())
}

/// A cache file in the settings folder (`cache/<name>`), used to keep what a
/// board's sensor list and event log looked like so the next load only asks
/// for what changed. Never holds passwords.
fn cache_path(name: &str) -> Option<PathBuf> {
    let safe: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '.' { c } else { '_' })
        .collect();
    folder().map(|f| f.join("cache").join(safe))
}

pub fn load_cache(name: &str) -> Option<String> {
    if cfg!(test) {
        return None;
    }
    std::fs::read_to_string(cache_path(name)?).ok()
}

pub fn save_cache(name: &str, text: &str) {
    if cfg!(test) {
        return;
    }
    let Some(path) = cache_path(name) else { return };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let tmp = path.with_extension("new");
    if std::fs::write(&tmp, text).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    }
}

/// Lower-case hex of `b` and back, for the cache files.
pub fn to_hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn from_hex(s: &str) -> Option<Vec<u8>> {
    let s = s.trim();
    if s.len() % 2 != 0 {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok())
        .collect()
}

/// Where "save ID and Password" keeps passwords. On macOS that is the
/// login Keychain (through Apple's `security` tool), so no password is ever
/// written to a plain file there. Elsewhere it is `passwords.tsv` in the
/// settings folder, readable only by the person who owns it.
const KEYCHAIN_SERVICE: &str = "BMC Studio";
/// Passwords saved under the app's earlier name are still found (and saved
/// again under the new one on first use).
const OLD_KEYCHAIN_SERVICE: &str = "IPMI Console";

fn account(ip: &str, user: &str) -> String {
    format!("{}@{}", user.trim(), ip.trim())
}

fn use_keychain() -> bool {
    cfg!(target_os = "macos") && !cfg!(test) && home_override().is_none()
}

fn password_file() -> Option<PathBuf> {
    folder().map(|f| f.join("passwords.tsv"))
}

fn read_password_file() -> Vec<(String, String)> {
    password_file()
        .and_then(|f| std::fs::read_to_string(f).ok())
        .map(|t| {
            t.lines()
                .filter_map(|l| {
                    let (a, p) = l.split_once('\t')?;
                    Some((unescape(a), unescape(p)))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn write_password_file(list: &[(String, String)]) -> Result<(), String> {
    let path = password_file().ok_or("no settings folder on this computer")?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let text: String = list
        .iter()
        .map(|(a, p)| format!("{}\t{}\n", escape(a), escape(p)))
        .collect();
    let tmp = path.with_extension("tsv.new");
    {
        use std::io::Write;
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(&tmp).map_err(|e| e.to_string())?;
        f.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
    }
    std::fs::rename(&tmp, &path).map_err(|e| e.to_string())
}

/// Remembers the password for `user` on the board at `ip`.
pub fn save_password(ip: &str, user: &str, password: &str) -> Result<(), String> {
    let acct = account(ip, user);
    if use_keychain() {
        let out = std::process::Command::new("/usr/bin/security")
            .args(["add-generic-password", "-U", "-s", KEYCHAIN_SERVICE, "-a", &acct, "-w", password])
            .output()
            .map_err(|e| e.to_string())?;
        return if out.status.success() {
            Ok(())
        } else {
            Err(format!(
                "the Keychain refused it: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ))
        };
    }
    let mut list = read_password_file();
    list.retain(|(a, _)| *a != acct);
    list.push((acct, password.to_string()));
    write_password_file(&list)
}

/// The remembered password for `user` on `ip`, if there is one.
pub fn load_password(ip: &str, user: &str) -> Option<String> {
    let acct = account(ip, user);
    if use_keychain() {
        let find = |service: &str| {
            let out = std::process::Command::new("/usr/bin/security")
                .args(["find-generic-password", "-s", service, "-a", &acct, "-w"])
                .output()
                .ok()?;
            if !out.status.success() {
                return None;
            }
            let mut p = String::from_utf8(out.stdout).ok()?;
            if p.ends_with('\n') {
                p.pop();
            }
            Some(p)
        };
        if let Some(p) = find(KEYCHAIN_SERVICE) {
            return Some(p);
        }
        let p = find(OLD_KEYCHAIN_SERVICE)?;
        let _ = save_password(ip, user, &p);
        return Some(p);
    }
    read_password_file().into_iter().find(|(a, _)| *a == acct).map(|(_, p)| p)
}

/// Forgets the password for `user` on `ip` (the box was unticked).
pub fn forget_password(ip: &str, user: &str) {
    let acct = account(ip, user);
    if use_keychain() {
        let _ = std::process::Command::new("/usr/bin/security")
            .args(["delete-generic-password", "-s", KEYCHAIN_SERVICE, "-a", &acct])
            .output();
        let _ = std::process::Command::new("/usr/bin/security")
            .args(["delete-generic-password", "-s", OLD_KEYCHAIN_SERVICE, "-a", &acct])
            .output();
        return;
    }
    let mut list = read_password_file();
    let before = list.len();
    list.retain(|(a, _)| *a != acct);
    if list.len() != before {
        let _ = write_password_file(&list);
    }
}

/// Appends one line to `ipmi.log` in the settings folder (kept under 1 MB):
/// failed board commands, so a problem on real hardware can be traced.
/// Never called with passwords.
pub fn log(line: &str) {
    if cfg!(test) {
        return;
    }
    let Some(dir) = folder() else { return };
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("ipmi.log");
    if std::fs::metadata(&path).map(|m| m.len() > 1 << 20).unwrap_or(false) {
        let _ = std::fs::rename(&path, dir.join("ipmi.log.old"));
    }
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(f, "{} {}", chrono::Local::now().format("%Y-%m-%d %H:%M:%S"), line);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_round_trip() {
        let list = vec![
            SavedGroup { name: "Rack\t1".into(), description: "two\nlines".into(), members: vec!["a".into(), "b\\c".into()] },
            SavedGroup { name: "Empty".into(), description: String::new(), members: vec![] },
        ];
        assert_eq!(decode_groups(&encode_groups(&list)), list);
    }

    #[test]
    fn systems_round_trip_with_awkward_characters() {
        let list = vec![
            Saved { name: "rack 1\tA".into(), ip: "192.168.20.197".into(), description: "line\nbreak \\ ok".into(), user: "ADMIN".into() },
            Saved { name: "b".into(), ip: "10.0.0.2".into(), description: String::new(), user: String::new() },
        ];
        assert_eq!(decode(&encode(&list)), list);
    }

    #[test]
    fn broken_lines_are_skipped() {
        let got = decode("# c\n\nonly-a-name\nok\t1.2.3.4\n");
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].ip, "1.2.3.4");
    }

    #[test]
    fn saved_passwords_round_trip_and_can_be_forgotten() {
        let dir = std::env::temp_dir().join(format!("ipmi-console-pw-{}", std::process::id()));
        std::env::set_var("IPMI_CONSOLE_HOME", &dir);
        save_password("10.0.0.9", "ADMIN", "p\tw\\x").unwrap();
        save_password("10.0.0.9", "ADMIN", "second").unwrap();
        save_password("10.0.0.8", "ADMIN", "other\tone").unwrap();
        assert_eq!(load_password("10.0.0.9", "ADMIN").as_deref(), Some("second"));
        assert_eq!(load_password("10.0.0.8", "ADMIN").as_deref(), Some("other\tone"));
        assert_eq!(load_password("10.0.0.9", "root"), None);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.join("passwords.tsv")).unwrap().permissions().mode();
            assert_eq!(mode & 0o077, 0, "only the owner may read the password file");
        }
        forget_password("10.0.0.9", "ADMIN");
        assert_eq!(load_password("10.0.0.9", "ADMIN"), None);
        assert_eq!(load_password("10.0.0.8", "ADMIN").as_deref(), Some("other\tone"));
    }

    #[test]
    fn passwords_are_not_part_of_the_format() {
        let s = Saved { name: "n".into(), ip: "1.1.1.1".into(), description: "d".into(), user: "u".into() };
        assert_eq!(encode(&[s]).lines().nth(1).unwrap().split('\t').count(), 4);
    }
}
