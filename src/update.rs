//! Updates from the project's GitHub releases.
//!
//! The app asks GitHub for the newest published release (once a day, and
//! from Help ▸ Check for Updates…). When it is newer, the user is told (a
//! system notification and a note in the window) and can update in one
//! click: the right file for this computer is downloaded, checked against
//! the SHA-256 published with the release, installed the way this copy was
//! installed, and the app restarts.
//!
//! - Windows, installed: the new Setup.exe runs silently and reopens the app.
//! - Windows, portable zip: the programs next to the app are replaced.
//! - macOS: the app bundle is replaced (from the release's .zip).
//! - Linux AppImage: the AppImage file is replaced.
//! - Linux .deb / .rpm: the package is installed (asks for the password).
//! - Linux ~/.local (tar.gz + install.sh): install.sh runs again.
//! - Anything else (a development build): the download page opens.
//!
//! `BMC_UPDATE_URL` points the check at another JSON (testing), and
//! `BMC_UPDATE_TOKEN` is sent to GitHub (a private repository).

use crate::i18n::t;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

pub const RELEASES_API: &str = "https://api.github.com/repos/NikosBikas/bmc-studio/releases/latest";
pub const RELEASES_PAGE: &str = "https://github.com/NikosBikas/bmc-studio/releases/latest";

#[derive(Clone, Debug, PartialEq)]
pub struct Asset {
    pub name: String,
    /// The public download address.
    pub url: String,
    /// GitHub's API address for the file (used with a token).
    pub api_url: String,
    pub size: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: String,
    /// When it was published, "2026-12-22" (empty if unknown).
    pub published: String,
    pub notes: String,
    pub page: String,
    pub assets: Vec<Asset>,
}

/// "v1.2.3" / "1.2.3-beta" → (1, 2, 3).
pub fn parse_version(v: &str) -> Option<(u64, u64, u64)> {
    let v = v.trim().trim_start_matches(['v', 'V']);
    let core = v.split(['-', '+']).next()?;
    let mut it = core.split('.').map(|p| p.parse::<u64>().ok());
    let major = it.next()??;
    let minor = it.next().unwrap_or(Some(0))?;
    let patch = it.next().unwrap_or(Some(0))?;
    Some((major, minor, patch))
}

pub fn is_newer(candidate: &str, current: &str) -> bool {
    match (parse_version(candidate), parse_version(current)) {
        (Some(a), Some(b)) => a > b,
        _ => false,
    }
}

/// GitHub's release JSON → `Release`.
pub fn parse_release(json: &str) -> Result<Release, String> {
    let v: serde_json::Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let tag = v["tag_name"].as_str().ok_or_else(|| t("The release has no version").to_string())?;
    let version = tag.trim_start_matches(['v', 'V']).to_string();
    let assets = v["assets"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| {
                    Some(Asset {
                        name: x["name"].as_str()?.to_string(),
                        url: x["browser_download_url"].as_str()?.to_string(),
                        api_url: x["url"].as_str().unwrap_or("").to_string(),
                        size: x["size"].as_u64().unwrap_or(0),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(Release {
        version,
        published: v["published_at"].as_str().unwrap_or("").chars().take(10).collect(),
        notes: v["body"].as_str().unwrap_or("").replace("\r\n", "\n"),
        page: v["html_url"].as_str().unwrap_or(RELEASES_PAGE).to_string(),
        assets,
    })
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(std::time::Duration::from_secs(10))
        .timeout_read(std::time::Duration::from_secs(30))
        .user_agent(&format!("BMC-Studio/{}", crate::APP_VERSION))
        .build()
}

fn token() -> Option<String> {
    std::env::var("BMC_UPDATE_TOKEN").ok().filter(|t| !t.trim().is_empty())
}

/// The newest published release.
pub fn latest() -> Result<Release, String> {
    let url = std::env::var("BMC_UPDATE_URL").unwrap_or_else(|_| RELEASES_API.to_string());
    let mut req = agent().get(&url).set("Accept", "application/vnd.github+json");
    if let Some(tok) = token() {
        req = req.set("Authorization", &format!("Bearer {tok}"));
    }
    match req.call() {
        Ok(r) => parse_release(&r.into_string().map_err(|e| e.to_string())?),
        Err(ureq::Error::Status(404, _)) => Err(t("No published release was found.").to_string()),
        Err(ureq::Error::Status(403 | 429, _)) => {
            Err(t("GitHub is limiting requests from this network; try again later.").to_string())
        }
        Err(e) => Err(crate::tr!("Could not reach GitHub: {e}", e = e)),
    }
}

/// How this copy of BMC Studio was installed, which decides how it updates.
#[derive(Clone, Debug, PartialEq)]
pub enum Install {
    /// Windows, from Setup.exe (`all_users`: installed for everyone).
    WindowsSetup { all_users: bool },
    /// Windows, unzipped: the folder holding the programs.
    WindowsPortable { dir: PathBuf },
    /// macOS: the .app bundle.
    MacApp { bundle: PathBuf },
    /// Linux: the AppImage file.
    AppImage { file: PathBuf },
    /// Linux: installed by the .deb package.
    Deb,
    /// Linux: installed by the .rpm package.
    Rpm,
    /// Linux: installed by install.sh into ~/.local.
    LocalTarball,
    /// A development build, or a layout not known: open the download page.
    Manual,
}

impl Install {
    pub fn detect() -> Install {
        let Ok(exe) = std::env::current_exe() else { return Install::Manual };
        let exe = exe.canonicalize().unwrap_or(exe);
        if exe.components().any(|c| c.as_os_str() == "target") {
            return Install::Manual; // cargo run
        }
        if cfg!(windows) {
            let dir = exe.parent().map(Path::to_path_buf).unwrap_or_default();
            if dir.join("unins000.exe").exists() {
                let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
                let per_user = local.map(|l| dir.starts_with(l)).unwrap_or(false);
                return Install::WindowsSetup { all_users: !per_user };
            }
            return Install::WindowsPortable { dir };
        }
        if cfg!(target_os = "macos") {
            // …/BMC Studio.app/Contents/MacOS/BMC Studio
            let bundle = exe.ancestors().nth(3).map(Path::to_path_buf);
            return match bundle {
                Some(b) if b.extension().map(|e| e == "app").unwrap_or(false) => Install::MacApp { bundle: b },
                _ => Install::Manual,
            };
        }
        if let Some(file) = std::env::var_os("APPIMAGE").map(PathBuf::from) {
            return Install::AppImage { file };
        }
        if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
            if exe.starts_with(home.join(".local/bin")) {
                return Install::LocalTarball;
            }
        }
        if exe.starts_with("/usr") {
            let owns = |cmd: &str, args: &[&str]| {
                std::process::Command::new(cmd)
                    .args(args)
                    .arg(&exe)
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .status()
                    .map(|s| s.success())
                    .unwrap_or(false)
            };
            if owns("dpkg", &["-S"]) {
                return Install::Deb;
            }
            if owns("rpm", &["-qf"]) {
                return Install::Rpm;
            }
        }
        Install::Manual
    }

    /// The release file this kind of install updates from.
    pub fn asset<'a>(&self, release: &'a Release) -> Option<&'a Asset> {
        let ends = |s: &str| release.assets.iter().find(|a| a.name.ends_with(s));
        match self {
            Install::WindowsSetup { .. } => ends("-Windows-x64-Setup.exe"),
            Install::WindowsPortable { .. } => ends("-Windows-x64-Portable.zip"),
            Install::MacApp { .. } => ends("-macOS.zip"),
            Install::AppImage { .. } => ends(".AppImage"),
            Install::Deb => ends("_amd64.deb"),
            Install::Rpm => ends(".x86_64.rpm"),
            Install::LocalTarball => ends("-Linux-x86_64.tar.gz"),
            Install::Manual => None,
        }
    }

    /// Whether it can update by itself (else the download page opens).
    pub fn automatic(&self) -> bool {
        !matches!(self, Install::Manual)
    }
}

/// The SHA-256 the release publishes for `name`: from `<name>.sha256` or a
/// `…SHA256SUMS…` list.
pub fn expected_sha256(release: &Release, name: &str, fetch: impl Fn(&Asset) -> Result<String, String>) -> Option<String> {
    let lists = release.assets.iter().filter(|a| a.name == format!("{name}.sha256") || a.name.contains("SHA256SUMS"));
    for list in lists {
        if let Ok(text) = fetch(list) {
            if let Some(sum) = sha_for(&text, name) {
                return Some(sum);
            }
        }
    }
    None
}

/// The hash on the line for `name` in a `sha256sum` style list.
pub fn sha_for(text: &str, name: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let mut parts = line.split_whitespace();
        let sum = parts.next()?;
        let file = parts.next()?.trim_start_matches('*');
        (file == name && sum.len() == 64 && sum.chars().all(|c| c.is_ascii_hexdigit())).then(|| sum.to_ascii_lowercase())
    })
}

fn get(asset: &Asset) -> Result<ureq::Response, String> {
    let req = match token() {
        Some(tok) if !asset.api_url.is_empty() => agent()
            .get(&asset.api_url)
            .set("Accept", "application/octet-stream")
            .set("Authorization", &format!("Bearer {tok}")),
        _ => agent().get(&asset.url),
    };
    req.call().map_err(|e| crate::tr!("Could not download {name}: {e}", name = asset.name, e = e))
}

fn get_text(asset: &Asset) -> Result<String, String> {
    get(asset)?.into_string().map_err(|e| e.to_string())
}

/// One line of release notes, from GitHub's Markdown.
#[derive(Debug, PartialEq)]
pub enum NoteLine {
    Heading(Vec<Span>),
    Bullet(Vec<Span>),
    Text(Vec<Span>),
    Gap,
}

/// A piece of a line: plain, **bold** or `code`.
#[derive(Debug, PartialEq)]
pub enum Span {
    Plain(String),
    Bold(String),
    Code(String),
}

/// Release notes as lines to draw (headings, bullets, bold and code).
pub fn note_lines(md: &str) -> Vec<NoteLine> {
    let mut out = Vec::new();
    for raw in md.lines() {
        let line = raw.trim();
        if line.is_empty() {
            if !matches!(out.last(), None | Some(NoteLine::Gap)) {
                out.push(NoteLine::Gap);
            }
            continue;
        }
        if let Some(h) = line.strip_prefix('#') {
            out.push(NoteLine::Heading(spans(h.trim_start_matches('#').trim())));
        } else if let Some(b) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
            out.push(NoteLine::Bullet(spans(b)));
        } else if line.len() > 4 && line.starts_with("**") && line.ends_with("**") && !line[2..line.len() - 2].contains("**") {
            out.push(NoteLine::Heading(spans(&line[2..line.len() - 2])));
        } else {
            out.push(NoteLine::Text(spans(line)));
        }
    }
    while matches!(out.last(), Some(NoteLine::Gap)) {
        out.pop();
    }
    out
}

fn spans(text: &str) -> Vec<Span> {
    let mut out = Vec::new();
    let mut plain = String::new();
    let mut rest = text;
    while !rest.is_empty() {
        let (mark, make): (&str, fn(String) -> Span) = if rest.starts_with("**") {
            ("**", Span::Bold)
        } else if rest.starts_with('`') {
            ("`", Span::Code)
        } else {
            let c = rest.chars().next().unwrap();
            plain.push(c);
            rest = &rest[c.len_utf8()..];
            continue;
        };
        match rest[mark.len()..].find(mark) {
            Some(end) => {
                if !plain.is_empty() {
                    out.push(Span::Plain(std::mem::take(&mut plain)));
                }
                out.push(make(rest[mark.len()..mark.len() + end].to_string()));
                rest = &rest[mark.len() * 2 + end..];
            }
            None => {
                plain.push_str(mark);
                rest = &rest[mark.len()..];
            }
        }
    }
    if !plain.is_empty() {
        out.push(Span::Plain(plain));
    }
    out
}

/// Shared with the window while an update runs.
#[derive(Default)]
pub struct Progress {
    pub done: AtomicU64,
    pub total: AtomicU64,
    pub cancel: AtomicBool,
    /// When the download began (for the speed shown).
    pub started: Mutex<Option<std::time::Instant>>,
    /// What it is doing now ("Downloading…", "Installing…").
    pub step: Mutex<String>,
}

impl Progress {
    fn set_step(&self, s: &str) {
        if let Ok(mut g) = self.step.lock() {
            *g = s.to_string();
        }
    }
}

/// Downloads the update into a fresh folder and checks its SHA-256.
pub fn download(release: &Release, asset: &Asset, progress: &Progress) -> Result<PathBuf, String> {
    use sha2::{Digest, Sha256};
    progress.set_step(t("Checking the published checksum…"));
    let want = expected_sha256(release, &asset.name, get_text)
        .ok_or_else(|| t("The release has no checksum for this file, so it was not installed.").to_string())?;
    let dir = std::env::temp_dir().join(format!("bmc-studio-update-{}", release.version));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join(&asset.name);
    progress.set_step(t("Downloading…"));
    if let Ok(mut s) = progress.started.lock() {
        *s = Some(std::time::Instant::now());
    }
    progress.total.store(asset.size, Ordering::Relaxed);
    let resp = get(asset)?;
    if let Some(len) = resp.header("Content-Length").and_then(|l| l.parse().ok()) {
        progress.total.store(len, Ordering::Relaxed);
    }
    let mut body = resp.into_reader();
    let mut file = std::fs::File::create(&path).map_err(|e| e.to_string())?;
    let mut hash = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        if progress.cancel.load(Ordering::Relaxed) {
            return Err(t("Update cancelled").to_string());
        }
        let n = body.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        hash.update(&buf[..n]);
        progress.done.fetch_add(n as u64, Ordering::Relaxed);
    }
    file.sync_all().map_err(|e| e.to_string())?;
    let got: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if got != want {
        let _ = std::fs::remove_file(&path);
        return Err(t("The download does not match the published checksum, so it was not installed.").to_string());
    }
    Ok(path)
}

fn run(cmd: &mut std::process::Command) -> Result<(), String> {
    let out = cmd.output().map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        Err(err.lines().last().unwrap_or("failed").to_string())
    }
}

/// Installs the downloaded file. Returns the command that starts the new
/// version once this one has quit (None: the installer reopens it itself).
pub fn install(how: &Install, file: &Path, progress: &Progress) -> Result<Option<std::process::Command>, String> {
    use std::process::Command;
    progress.set_step(t("Installing…"));
    let dir = file.parent().unwrap_or(Path::new("."));
    match how {
        Install::WindowsSetup { all_users } => {
            // The installer closes this app, replaces it and starts it again.
            let mut c = Command::new(file);
            c.args(["/SILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/CLOSEAPPLICATIONS", "/RELAUNCH=yes"]);
            c.arg(if *all_users { "/ALLUSERS" } else { "/CURRENTUSER" });
            c.spawn().map_err(|e| e.to_string())?;
            Ok(None)
        }
        Install::WindowsPortable { dir: app_dir } => {
            let out = dir.join("unpacked");
            std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
            // tar.exe (bsdtar) comes with Windows 10 and later and reads zip.
            run(Command::new("tar").arg("-xf").arg(file).arg("-C").arg(&out))?;
            let src = std::fs::read_dir(&out)
                .map_err(|e| e.to_string())?
                .filter_map(|e| e.ok().map(|e| e.path()))
                .find(|p| p.is_dir())
                .unwrap_or(out.clone());
            for entry in std::fs::read_dir(&src).map_err(|e| e.to_string())? {
                let from = entry.map_err(|e| e.to_string())?.path();
                let Some(name) = from.file_name() else { continue };
                let to = app_dir.join(name);
                // A running program can be renamed, not overwritten.
                if to.exists() {
                    let old = app_dir.join(format!("{}.old", name.to_string_lossy()));
                    let _ = std::fs::remove_file(&old);
                    std::fs::rename(&to, &old).map_err(|e| e.to_string())?;
                }
                std::fs::copy(&from, &to).map_err(|e| e.to_string())?;
            }
            Ok(Some(Command::new(app_dir.join("BMC Studio.exe"))))
        }
        Install::MacApp { bundle } => {
            let out = dir.join("unpacked");
            std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
            run(Command::new("ditto").args(["-x", "-k"]).arg(file).arg(&out))?;
            let new_app = std::fs::read_dir(&out)
                .map_err(|e| e.to_string())?
                .filter_map(|e| e.ok().map(|e| e.path()))
                .find(|p| p.extension().map(|e| e == "app").unwrap_or(false))
                .ok_or_else(|| t("The download holds no app").to_string())?;
            let parent = bundle.parent().ok_or("no folder")?;
            // Next to the old one first (same disk), then swapped in.
            let staged = parent.join(".BMC Studio (update).app");
            let old = parent.join(".BMC Studio (old).app");
            let _ = std::fs::remove_dir_all(&staged);
            let _ = std::fs::remove_dir_all(&old);
            run(Command::new("ditto").arg(&new_app).arg(&staged)).map_err(|e| {
                crate::tr!("Could not write to {dir}: {e}", dir = parent.display(), e = e)
            })?;
            std::fs::rename(bundle, &old).map_err(|e| e.to_string())?;
            if let Err(e) = std::fs::rename(&staged, bundle) {
                let _ = std::fs::rename(&old, bundle);
                return Err(e.to_string());
            }
            let _ = std::fs::remove_dir_all(&old);
            let mut c = Command::new("open");
            c.arg("-n").arg(bundle);
            Ok(Some(c))
        }
        Install::AppImage { file: target } => {
            let staged = target.with_extension("AppImage.new");
            std::fs::copy(file, &staged).map_err(|e| e.to_string())?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
            }
            std::fs::rename(&staged, target).map_err(|e| e.to_string())?;
            Ok(Some(Command::new(target)))
        }
        Install::Deb | Install::Rpm => {
            // pkexec asks for the administrator password in a window.
            let mut c = Command::new("pkexec");
            if *how == Install::Deb {
                c.args(["apt-get", "install", "-y", "--allow-downgrades"]).arg(file);
            } else if Path::new("/usr/bin/dnf").exists() {
                c.args(["dnf", "install", "-y"]).arg(file);
            } else {
                c.args(["rpm", "-U", "--replacepkgs"]).arg(file);
            }
            run(&mut c)?;
            Ok(Some(Command::new("/usr/bin/bmc-studio")))
        }
        Install::LocalTarball => {
            let out = dir.join("unpacked");
            std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
            run(Command::new("tar").arg("-xzf").arg(file).arg("-C").arg(&out))?;
            let script = std::fs::read_dir(&out)
                .map_err(|e| e.to_string())?
                .filter_map(|e| e.ok().map(|e| e.path().join("install.sh")))
                .find(|p| p.exists())
                .ok_or_else(|| t("The download holds no install.sh").to_string())?;
            // install.sh replaces files with `install`, which works while
            // the old program runs.
            run(Command::new("sh").arg(&script))?;
            let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
            Ok(Some(Command::new(home.join(".local/bin/bmc-studio"))))
        }
        Install::Manual => Err(t("This copy of BMC Studio cannot update itself.").to_string()),
    }
}

/// Starts `cmd` once this process has quit (so two copies don't overlap).
pub fn relaunch_after_exit(cmd: std::process::Command) {
    #[cfg(unix)]
    {
        // sh waits for this process to end, then runs the command, which
        // is passed as separate arguments (no quoting to get wrong).
        let _ = std::process::Command::new("sh")
            .arg("-c")
            .arg(r#"pid=$1; shift; while kill -0 "$pid" 2>/dev/null; do sleep 0.2; done; exec "$@""#)
            .arg("sh")
            .arg(std::process::id().to_string())
            .arg(cmd.get_program())
            .args(cmd.get_args())
            .spawn();
    }
    #[cfg(not(unix))]
    {
        let mut cmd = cmd;
        let _ = cmd.spawn();
    }
}

/// Removes what a portable Windows update left behind (`*.old`).
pub fn tidy_up() {
    if let Ok(Install::WindowsPortable { dir }) = std::panic::catch_unwind(Install::detect) {
        if let Ok(list) = std::fs::read_dir(dir) {
            for e in list.flatten() {
                if e.path().extension().map(|x| x == "old").unwrap_or(false) {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
    }
}

/// A desktop notification (best effort; nothing happens if the system has
/// no notification service).
pub fn notify(title: &str, body: &str) {
    #[cfg(target_os = "macos")]
    {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            let _ = notify_rust::set_application("gr.thecreators.bmc-studio");
        });
    }
    let mut n = notify_rust::Notification::new();
    n.summary(title).body(body).appname("BMC Studio");
    #[cfg(windows)]
    n.app_id(WINDOWS_APP_ID);
    let _ = n.show();
}

/// Matches AppUserModelID on the Start menu shortcut (bmc-studio.iss).
#[cfg(windows)]
pub const WINDOWS_APP_ID: &str = "TheCreators.BMCStudio";

/// Whether a day has passed since `last` (unix seconds).
pub fn due(last: Option<u64>, now: u64) -> bool {
    last.map(|l| now.saturating_sub(l) >= 20 * 3600).unwrap_or(true)
}

pub fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// What the background check found.
pub enum Found {
    Newer(Release),
    UpToDate(String),
    Failed(String),
}

/// Checks in the background; the answer arrives on the returned slot.
pub fn check_in_background(ctx: eframe::egui::Context) -> Arc<Mutex<Option<Found>>> {
    let slot = Arc::new(Mutex::new(None));
    let out = slot.clone();
    std::thread::spawn(move || {
        let found = match latest() {
            Ok(r) if is_newer(&r.version, crate::APP_VERSION) => Found::Newer(r),
            Ok(r) => Found::UpToDate(r.version),
            Err(e) => Found::Failed(e),
        };
        if let Ok(mut s) = out.lock() {
            *s = Some(found);
        }
        ctx.request_repaint();
    });
    slot
}

/// Downloads and installs in the background.
pub fn update_in_background(
    ctx: eframe::egui::Context,
    release: Release,
    how: Install,
) -> (Arc<Progress>, Arc<Mutex<Option<Result<Option<std::process::Command>, String>>>>) {
    let progress = Arc::new(Progress::default());
    let result = Arc::new(Mutex::new(None));
    let (p, r) = (progress.clone(), result.clone());
    std::thread::spawn(move || {
        let outcome = (|| {
            let asset = how.asset(&release).ok_or_else(|| t("The release has no file for this computer.").to_string())?;
            let file = download(&release, asset, &p)?;
            install(&how, &file, &p)
        })();
        if let Ok(mut s) = r.lock() {
            *s = Some(outcome);
        }
        ctx.request_repaint();
    });
    (progress, result)
}

/// The whole update on a real release JSON, without the window:
/// `UPD_URL=http://…/release.json UPD_BUNDLE=/path/BMC\ Studio.app cargo test
/// update::live -- --ignored --nocapture` (macOS; replaces that bundle).
#[cfg(all(test, target_os = "macos"))]
mod live {
    use super::*;

    #[test]
    #[ignore]
    fn updates_a_bundle_from_a_release() {
        std::env::set_var("BMC_UPDATE_URL", std::env::var("UPD_URL").unwrap());
        let bundle = PathBuf::from(std::env::var("UPD_BUNDLE").unwrap());
        let before = std::fs::metadata(bundle.join("Contents/MacOS/BMC Studio")).unwrap().modified().unwrap();
        let release = latest().unwrap();
        assert!(is_newer(&release.version, crate::APP_VERSION), "{}", release.version);
        let how = Install::MacApp { bundle: bundle.clone() };
        let asset = how.asset(&release).unwrap();
        let progress = Progress::default();
        let file = download(&release, asset, &progress).unwrap();
        println!("downloaded {} bytes, checksum ok", progress.done.load(Ordering::Relaxed));
        let relaunch = install(&how, &file, &progress).unwrap();
        println!("relaunch: {:?}", relaunch);
        let after = std::fs::metadata(bundle.join("Contents/MacOS/BMC Studio")).unwrap().modified().unwrap();
        assert_ne!(before, after, "the bundle was not replaced");
        assert!(!bundle.parent().unwrap().join(".BMC Studio (old).app").exists());
        assert!(!bundle.parent().unwrap().join(".BMC Studio (update).app").exists());

        // A file that doesn't match its checksum is refused.
        let mut bad = release.clone();
        for a in &mut bad.assets {
            if a.name.contains("SHA256SUMS") {
                a.url = std::env::var("UPD_BAD_SUMS").unwrap();
            }
        }
        let err = download(&bad, how.asset(&bad).unwrap(), &Progress::default()).unwrap_err();
        println!("tampered file: {err}");
        assert!(err.contains("checksum"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const JSON: &str = r#"{
        "tag_name": "v0.2.0", "html_url": "https://github.com/x/y/releases/tag/v0.2.0",
        "body": "Fixes\r\n- one",
        "assets": [
          {"name": "BMC-Studio-0.2.0-Windows-x64-Setup.exe", "browser_download_url": "https://d/s.exe", "url": "https://api/1", "size": 10},
          {"name": "BMC-Studio-0.2.0-Windows-x64-Setup.exe.sha256", "browser_download_url": "https://d/s.sha", "url": "https://api/2", "size": 1},
          {"name": "BMC-Studio-0.2.0-macOS.zip", "browser_download_url": "https://d/m.zip", "url": "https://api/3", "size": 20},
          {"name": "BMC-Studio-0.2.0-Linux-x86_64.AppImage", "browser_download_url": "https://d/a", "url": "https://api/4", "size": 30},
          {"name": "bmc-studio_0.2.0_amd64.deb", "browser_download_url": "https://d/d", "url": "https://api/5", "size": 30},
          {"name": "bmc-studio-0.2.0.x86_64.rpm", "browser_download_url": "https://d/r", "url": "https://api/6", "size": 30}
        ]}"#;

    #[test]
    fn compares_versions() {
        assert!(is_newer("0.2.0", "0.1.0"));
        assert!(is_newer("v1.0", "0.9.9"));
        assert!(is_newer("0.1.10", "0.1.9"));
        assert!(!is_newer("0.1.0", "0.1.0"));
        assert!(!is_newer("0.0.9", "0.1.0"));
        assert!(!is_newer("nightly", "0.1.0"));
        assert_eq!(parse_version("v2.3.4-beta.1"), Some((2, 3, 4)));
    }

    #[test]
    fn reads_a_github_release() {
        let r = parse_release(JSON).unwrap();
        assert_eq!(r.version, "0.2.0");
        assert_eq!(r.notes, "Fixes\n- one");
        assert_eq!(r.assets.len(), 6);
        assert_eq!(r.assets[0].api_url, "https://api/1");
    }

    #[test]
    fn picks_the_file_for_each_install() {
        let r = parse_release(JSON).unwrap();
        let name = |i: Install| i.asset(&r).map(|a| a.name.clone());
        assert_eq!(name(Install::WindowsSetup { all_users: false }).unwrap(), "BMC-Studio-0.2.0-Windows-x64-Setup.exe");
        assert_eq!(name(Install::MacApp { bundle: "/A.app".into() }).unwrap(), "BMC-Studio-0.2.0-macOS.zip");
        assert_eq!(name(Install::AppImage { file: "/a".into() }).unwrap(), "BMC-Studio-0.2.0-Linux-x86_64.AppImage");
        assert_eq!(name(Install::Deb).unwrap(), "bmc-studio_0.2.0_amd64.deb");
        assert_eq!(name(Install::Rpm).unwrap(), "bmc-studio-0.2.0.x86_64.rpm");
        assert_eq!(name(Install::WindowsPortable { dir: "C:/x".into() }), None);
        assert_eq!(name(Install::Manual), None);
    }

    #[test]
    fn finds_checksums_in_both_formats() {
        let sum = "a".repeat(64);
        assert_eq!(sha_for(&format!("{sum}  file.exe\n"), "file.exe"), Some(sum.clone()));
        assert_eq!(sha_for(&format!("{}  other\n{sum} *file.exe\n", "b".repeat(64)), "file.exe"), Some(sum.clone()));
        assert_eq!(sha_for("short  file.exe", "file.exe"), None);
        let r = parse_release(JSON).unwrap();
        let got = expected_sha256(&r, "BMC-Studio-0.2.0-Windows-x64-Setup.exe", |a| {
            assert!(a.name.ends_with(".sha256"));
            Ok(format!("{sum}  BMC-Studio-0.2.0-Windows-x64-Setup.exe\n"))
        });
        assert_eq!(got, Some(sum));
    }

    #[test]
    fn reads_release_notes() {
        let lines = note_lines("First line\n\n**Highlights**\n- Power `bmcstudio` and **more**\n\n\n## Downloads\n* a **b\n\n");
        assert_eq!(
            lines,
            vec![
                NoteLine::Text(vec![Span::Plain("First line".into())]),
                NoteLine::Gap,
                NoteLine::Heading(vec![Span::Plain("Highlights".into())]),
                NoteLine::Bullet(vec![
                    Span::Plain("Power ".into()),
                    Span::Code("bmcstudio".into()),
                    Span::Plain(" and ".into()),
                    Span::Bold("more".into())
                ]),
                NoteLine::Gap,
                NoteLine::Heading(vec![Span::Plain("Downloads".into())]),
                NoteLine::Bullet(vec![Span::Plain("a **b".into())]),
            ]
        );
        assert_eq!(parse_release(JSON).unwrap().published, "");
    }

    #[test]
    fn checks_once_a_day() {
        assert!(due(None, 100_000));
        assert!(!due(Some(100_000), 100_000 + 3600));
        assert!(due(Some(100_000), 100_000 + 21 * 3600));
    }
}
