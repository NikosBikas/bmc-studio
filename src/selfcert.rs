//! "Make the web page trusted": a certificate made for one board, uploaded
//! to it, and trusted on this computer, so browsers open the BMC's web page
//! without a warning.
//!
//! Each board gets its own self-signed certificate that names only its
//! address. No certificate authority is made, so nothing on this computer
//! could vouch for any other site, and the private key is not kept: it
//! goes to the board and is then forgotten.

use sha1::Digest;
use std::net::IpAddr;
use std::path::PathBuf;

/// A certificate for one board, ready to upload.
pub struct Made {
    pub cert_pem: String,
    /// PKCS#1 ("BEGIN RSA PRIVATE KEY"), what Supermicro boards expect.
    pub key_pem: String,
    /// SHA-1 of the certificate, upper-case hex: how the Keychain and the
    /// Windows store name it.
    pub sha1: String,
    pub until: String,
}

/// Days a certificate lasts: just under the 825 days macOS accepts.
const DAYS: i64 = 820;

/// Makes a certificate for `host` (an IP address or a name).
pub fn make(host: &str) -> Result<Made, String> {
    use rsa::pkcs1::EncodeRsaPrivateKey;
    use rsa::pkcs8::EncodePrivateKey;
    let host = host.trim().trim_matches(|c| c == '[' || c == ']');
    if host.is_empty() {
        return Err("The board has no address.".into());
    }
    // RSA 2048: older Supermicro firmware takes nothing else.
    let key = rsa::RsaPrivateKey::new(&mut rand_core::OsRng, 2048).map_err(|e| format!("Could not make a key: {e}"))?;
    let pkcs8 = key.to_pkcs8_der().map_err(|e| e.to_string())?;
    let pair = rcgen::KeyPair::try_from(pkcs8.as_bytes()).map_err(|e| e.to_string())?;
    let key_pem = key.to_pkcs1_pem(rsa::pkcs8::LineEnding::LF).map_err(|e| e.to_string())?.to_string();

    let mut p = rcgen::CertificateParams::default();
    p.subject_alt_names = vec![match host.parse::<IpAddr>() {
        Ok(ip) => rcgen::SanType::IpAddress(ip),
        Err(_) => rcgen::SanType::DnsName(host.to_string().try_into().map_err(|_| format!("{host} is not a valid name"))?),
    }];
    let mut dn = rcgen::DistinguishedName::new();
    dn.push(rcgen::DnType::CommonName, host);
    dn.push(rcgen::DnType::OrganizationName, "BMC Studio");
    p.distinguished_name = dn;
    p.is_ca = rcgen::IsCa::ExplicitNoCa;
    p.key_usages = vec![rcgen::KeyUsagePurpose::DigitalSignature, rcgen::KeyUsagePurpose::KeyEncipherment];
    p.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
    let now = time::OffsetDateTime::now_utc();
    p.not_before = now - time::Duration::days(1); // a board clock a little behind
    p.not_after = now + time::Duration::days(DAYS);
    let mut serial = [0u8; 16];
    rand_core::RngCore::fill_bytes(&mut rand_core::OsRng, &mut serial);
    serial[0] &= 0x7F; // positive
    p.serial_number = Some(rcgen::SerialNumber::from_slice(&serial));
    let cert = p.self_signed(&pair).map_err(|e| format!("Could not make the certificate: {e}"))?;
    let until = chrono::Local::now() + chrono::Duration::days(DAYS);
    Ok(Made { cert_pem: cert.pem(), key_pem, sha1: sha1_hex(cert.der()), until: until.format("%-d %b %Y").to_string() })
}

pub fn sha1_hex(der: &[u8]) -> String {
    sha1::Sha1::digest(der).iter().map(|b| format!("{b:02X}")).collect()
}

/// SHA-1 of the certificate the board's web server is showing now.
pub fn served_sha1(host: &str) -> Result<String, String> {
    let config = crate::tls::client_config(None)?;
    let tls = crate::tls::connect_tls(host, 443, config)?;
    let der = tls.conn.peer_certificates().and_then(|c| c.first()).ok_or("The board sent no certificate.")?;
    Ok(sha1_hex(der))
}

/// Where the certificate (not the key) for `host` is kept, for trusting it
/// again or on another computer.
pub fn saved_path(host: &str) -> Option<PathBuf> {
    let safe: String = host.chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' { c } else { '_' }).collect();
    crate::store::folder().map(|f| f.join("certificates").join(format!("{safe}.pem")))
}

/// What is remembered about the certificate made for a board.
pub struct Record {
    pub sha1: String,
    pub until: String,
    pub trusted: bool,
}

pub fn record(host: &str) -> Option<Record> {
    let t = crate::store::load_cache(&format!("webcert-{host}"))?;
    let mut l = t.lines();
    Some(Record { sha1: l.next()?.into(), until: l.next()?.into(), trusted: l.next() == Some("trusted") })
}

pub fn remember(host: &str, r: &Record) {
    let t = format!("{}\n{}\n{}", r.sha1, r.until, if r.trusted { "trusted" } else { "not trusted" });
    crate::store::save_cache(&format!("webcert-{host}"), &t);
}

/// Saves the certificate where `saved_path` says.
pub fn save(host: &str, cert_pem: &str) -> Result<PathBuf, String> {
    let path = saved_path(host).ok_or("No folder to keep the certificate in.")?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    std::fs::write(&path, cert_pem).map_err(|e| e.to_string())?;
    Ok(path)
}

/// Whether this computer can be told to trust a certificate by the app.
pub const CAN_TRUST: bool = cfg!(any(target_os = "macos", windows));

/// Trusts the certificate at `path` for web pages, for this user only, and
/// forgets the one it replaces. The system asks the person to confirm.
#[allow(unused_variables)]
pub fn trust(path: &std::path::Path, replaces: Option<&str>) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        let keychain = std::env::var("HOME").map(|h| format!("{h}/Library/Keychains/login.keychain-db")).map_err(|e| e.to_string())?;
        let out = std::process::Command::new("/usr/bin/security")
            .args(["add-trusted-cert", "-r", "trustRoot", "-p", "ssl", "-k", &keychain])
            .arg(path)
            .output()
            .map_err(|e| e.to_string())?;
        if !out.status.success() {
            let why = String::from_utf8_lossy(&out.stderr).trim().to_string();
            return Err(if why.contains("authorization") || why.contains("canceled") || why.contains("cancelled") {
                "Not trusted: the request was cancelled.".into()
            } else {
                format!("macOS did not trust it: {why}")
            });
        }
        if let Some(old) = replaces {
            let _ = std::process::Command::new("/usr/bin/security").args(["delete-certificate", "-Z", old, &keychain]).output();
        }
        return Ok(());
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let out = std::process::Command::new("certutil")
            .args(["-user", "-addstore", "Root"])
            .arg(path)
            .creation_flags(0x0800_0000)
            .output()
            .map_err(|e| e.to_string())?;
        if !out.status.success() {
            return Err("Not trusted: Windows refused or the request was cancelled.".into());
        }
        if let Some(old) = replaces {
            let _ = std::process::Command::new("certutil").args(["-user", "-delstore", "Root", old]).creation_flags(0x0800_0000).output();
        }
        return Ok(());
    }
    #[allow(unreachable_code)]
    Err("On Linux, import the saved certificate in your browser's certificate settings.".into())
}

#[cfg(test)]
mod tests {
    #[test]
    fn makes_a_certificate_for_an_address() {
        let m = super::make("192.168.20.197").unwrap();
        assert!(m.cert_pem.starts_with("-----BEGIN CERTIFICATE-----"));
        assert!(m.key_pem.starts_with("-----BEGIN RSA PRIVATE KEY-----"));
        assert_eq!(m.sha1.len(), 40);
        let der = rustls_pemfile_like(&m.cert_pem);
        // The address is in it as an IP address (tag 0x87, 4 bytes).
        assert!(der.windows(6).any(|w| w == [0x87, 4, 192, 168, 20, 197]));
        assert!(super::make("bmc1.example.lan").is_ok());
        assert!(super::make("").is_err());
    }

    fn rustls_pemfile_like(pem: &str) -> Vec<u8> {
        let b64: String = pem.lines().filter(|l| !l.starts_with("-----")).collect();
        let mut out = Vec::new();
        let (mut acc, mut bits) = (0u32, 0);
        for c in b64.bytes() {
            let v = match c {
                b'A'..=b'Z' => c - b'A',
                b'a'..=b'z' => c - b'a' + 26,
                b'0'..=b'9' => c - b'0' + 52,
                b'+' => 62,
                b'/' => 63,
                _ => continue,
            } as u32;
            acc = acc << 6 | v;
            bits += 6;
            if bits >= 8 {
                bits -= 8;
                out.push((acc >> bits) as u8);
            }
        }
        out
    }
}

/// `CERT_OUT=dir cargo test write_sample_certificate -- --ignored`: writes a
/// certificate and key for 192.168.20.197 to look at with other tools.
#[cfg(test)]
mod sample {
    #[test]
    #[ignore]
    fn write_sample_certificate() {
        let dir = std::path::PathBuf::from(std::env::var("CERT_OUT").unwrap());
        let m = super::make(&std::env::var("CERT_HOST").unwrap_or("192.168.20.197".into())).unwrap();
        std::fs::write(dir.join("cert.pem"), &m.cert_pem).unwrap();
        std::fs::write(dir.join("key.pem"), &m.key_pem).unwrap();
    }
}
