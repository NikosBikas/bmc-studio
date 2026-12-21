//! The board's web settings without any window code: which page each
//! section is read from, and the form fields its save sends. Used by the
//! `bmcstudio` command-line tool; the field names and checks follow the
//! BMC Setting pages of the app (`webconfig`), which share the checks here.

use std::collections::BTreeMap;

use crate::web::{hex_num, parse_num, Web, Xml};

/// One settings section of the board's web interface.
pub struct Section {
    pub name: &'static str,
    pub title: &'static str,
    /// The XML page it is read from.
    pub read: &'static str,
    /// Only these elements belong to it (empty: every element of the page).
    pub elements: &'static [&'static str],
    /// Keys `set` accepts (empty: read-only from the command line).
    pub keys: &'static [&'static str],
}

pub const SECTIONS: &[Section] = &[
    Section { name: "time", title: "Date and time, NTP", read: "GET_DATE_TIME.XML", elements: &["INFO"], keys: &["timezone", "dst", "ntp", "ntp1", "ntp2", "ntp3", "date", "time"] },
    Section { name: "syslog", title: "Syslog server", read: "GET_SYSLOG_CONF.XML", elements: &["SYSLOG_CONF"], keys: &["enabled", "server", "port"] },
    Section { name: "smtp", title: "Mail server for alerts", read: "CONFIG_INFO.XML", elements: &["SERVICE"], keys: &["server", "port", "ssl", "user", "password", "sender"] },
    Section { name: "snmp", title: "SNMP agent", read: "SNMP_INFO.XML", elements: &[], keys: &["enabled", "version", "ro", "rw", "user", "auth", "authkey", "priv", "privkey"] },
    Section { name: "ldap", title: "LDAP sign-in", read: "CONFIG_INFO.XML", elements: &["LDAP"], keys: &["enabled", "ssl", "port", "server", "binddn", "bindpw", "base"] },
    Section { name: "radius", title: "RADIUS sign-in", read: "RADIUS_INFO.XML", elements: &[], keys: &["enabled", "server", "port", "secret"] },
    Section { name: "mouse", title: "Remote console mouse mode", read: "GET_MOUSE_MODE.XML", elements: &[], keys: &["mode"] },
    Section { name: "session", title: "Web session time-out", read: "GENERIC_INFO.XML", elements: &["GENERIC"], keys: &["timeout"] },
    Section { name: "alerts", title: "Alert destinations", read: "ALERT_INFO.XML", elements: &[], keys: &[] },
    Section { name: "ad", title: "Active Directory sign-in", read: "ACTIVE_DIRECTORY.XML", elements: &[], keys: &[] },
    Section { name: "ad-groups", title: "Active Directory groups", read: "ACTIVE_DIRECTORY_GROUP.XML", elements: &[], keys: &[] },
    Section { name: "ddns", title: "Dynamic DNS", read: "DDNS_INFO.XML", elements: &[], keys: &[] },
    Section { name: "ports", title: "Service ports", read: "GETPORTSINFO.XML", elements: &[], keys: &[] },
    Section { name: "ip-access", title: "IP access rules", read: "IP_ACCESS_CTRL.XML", elements: &[], keys: &[] },
    Section { name: "ssl", title: "SSL certificate", read: "SSL_STATUS.XML", elements: &[], keys: &[] },
];

pub fn section(name: &str) -> Option<&'static Section> {
    SECTIONS.iter().find(|s| s.name.eq_ignore_ascii_case(name))
}

/// Field names that hold a password, key or community: masked when shown.
pub fn is_secret(field: &str) -> bool {
    let f = field.to_ascii_uppercase();
    ["PWD", "PASS", "SECRET", "COMM", "KEY"].iter().any(|k| f.contains(k))
}

/// The section's fields as `(element, attribute, value)`, in page order.
pub fn fields(sec: &Section, x: &Xml) -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    for e in &x.items {
        if !sec.elements.is_empty() && !sec.elements.contains(&e.tag.as_str()) {
            continue;
        }
        let sorted: BTreeMap<_, _> = e.attrs.iter().collect();
        for (k, v) in sorted {
            out.push((e.tag.clone(), k.clone(), v.clone()));
        }
    }
    out
}

pub fn is_ipv4(s: &str) -> bool {
    let parts: Vec<&str> = s.split('.').collect();
    parts.len() == 4 && parts.iter().all(|p| !p.is_empty() && p.len() <= 3 && p.bytes().all(|b| b.is_ascii_digit()) && p.parse::<u16>().map(|n| n <= 255).unwrap_or(false))
}

pub fn port_of(s: &str) -> Option<u16> {
    s.trim().parse::<u16>().ok().filter(|p| *p > 0)
}

pub fn is_email(s: &str) -> bool {
    let Some((user, domain)) = s.split_once('@') else { return false };
    !user.is_empty() && domain.contains('.') && !domain.starts_with('.') && !domain.ends_with('.') && !s.contains(char::is_whitespace)
}

/// Characters the board's forms refuse (`#`, `%`).
pub fn plain(s: &str) -> bool {
    !s.contains(['#', '%'])
}

/// `on`/`off` style answers from the command line.
pub fn yes(v: &str) -> Result<bool, String> {
    match v.to_ascii_lowercase().as_str() {
        "on" | "yes" | "true" | "1" | "enable" | "enabled" => Ok(true),
        "off" | "no" | "false" | "0" | "disable" | "disabled" => Ok(false),
        _ => Err(format!("'{v}' is not on or off")),
    }
}

/// Refuses while the board is writing firmware (its own upgrade flag).
pub fn not_upgrading(web: &Web) -> Result<(), String> {
    let r = web.post_form("/cgi/upgrade_process.cgi", "fwtype=255")?;
    let x = Xml::parse(&r.text());
    let busy = x.root_text().trim().parse::<i64>().unwrap_or(0);
    if busy != 0 {
        return Err("the board is updating its firmware; try again when that has finished".into());
    }
    Ok(())
}

/// The save for one section: the operation and the form fields, from the
/// values read now (`pages` holds each page the section needs) with the
/// changes applied. Fields not changed keep the board's current values.
pub fn build(
    sec: &Section,
    pages: &BTreeMap<&str, Xml>,
    changes: &BTreeMap<String, String>,
) -> Result<(&'static str, Vec<(&'static str, String)>), String> {
    for k in changes.keys() {
        if !sec.keys.contains(&k.as_str()) {
            return Err(if sec.keys.is_empty() {
                format!("'{}' can only be read from the command line; change it in the app", sec.name)
            } else {
                format!("'{}' has no setting '{k}'; it has: {}", sec.name, sec.keys.join(", "))
            });
        }
    }
    let page = |name: &str| pages.get(name).cloned().unwrap_or_default();
    let elem = |name: &str, tag: &str| page(name).first(tag).cloned().unwrap_or_default();
    let get = |k: &str| changes.get(k).map(|v| v.trim().to_string());
    let flag = |b: bool| if b { "on" } else { "off" }.to_string();
    match sec.name {
        "time" => {
            let i = elem("GET_DATE_TIME.XML", "INFO");
            let ntp = match get("ntp") { Some(v) => yes(&v)?, None => i.get("NTP") == "1" };
            let n1 = get("ntp1").unwrap_or_else(|| i.get("NTP_SERVER_PRI").to_string());
            let n2 = get("ntp2").unwrap_or_else(|| i.get("NTP_SERVER_2ND").to_string());
            if ntp && n1.is_empty() && n2.is_empty() {
                return Err("enter at least one NTP server (ntp1=…), or set ntp=off".into());
            }
            let tz = get("timezone").unwrap_or_else(|| i.get("TIME_ZONE").to_string());
            if tz.parse::<i32>().map(|t| !(-43200..=50400).contains(&t)).unwrap_or(true) {
                return Err("timezone is the offset from UTC in seconds, e.g. 7200 for UTC+2".into());
            }
            let dst = match get("dst") { Some(v) => yes(&v)?, None => !matches!(i.get("DST_EN"), "" | "0") };
            let mut fields = vec![
                ("timezone", tz),
                ("dst_en", if dst { "1" } else { "0" }.to_string()),
                ("ntp", flag(ntp)),
                ("ntp_server_pri", n1),
                ("ntp_server_2nd", n2),
            ];
            if i.has("NTP_SERVER_3RD") || get("ntp3").is_some() {
                fields.push(("ntp_server_3rd", get("ntp3").unwrap_or_else(|| i.get("NTP_SERVER_3RD").to_string())));
            }
            let mut ymd = [i.get("YEAR"), i.get("MONTH"), i.get("DAY")].map(|v| v.trim().parse::<u32>().unwrap_or(0));
            let mut hms = [i.get("HOUR"), i.get("MIN"), i.get("SEC")].map(|v| v.trim().parse::<u32>().unwrap_or(0));
            if let Some(d) = get("date") {
                let p: Vec<u32> = d.split('-').filter_map(|x| x.parse().ok()).collect();
                if p.len() != 3 || chrono::NaiveDate::from_ymd_opt(p[0] as i32, p[1], p[2]).is_none() || !(2000..=2099).contains(&p[0]) {
                    return Err("date must be YYYY-MM-DD".into());
                }
                ymd = [p[0], p[1], p[2]];
            }
            if let Some(t) = get("time") {
                let p: Vec<u32> = t.split(':').filter_map(|x| x.parse().ok()).collect();
                if p.len() != 3 || p[0] > 23 || p[1] > 59 || p[2] > 59 {
                    return Err("time must be HH:MM:SS".into());
                }
                hms = [p[0], p[1], p[2]];
            }
            if !ntp && (get("date").is_some() || get("time").is_some()) && ymd[0] == 0 {
                return Err("the board sent no current date; give both date= and time=".into());
            }
            for (k, v) in [("year", ymd[0]), ("month", ymd[1]), ("day", ymd[2]), ("hour", hms[0]), ("min", hms[1]), ("sec", hms[2])] {
                fields.push((k, v.to_string()));
            }
            Ok(("config_date_time", fields))
        }
        "syslog" => {
            let c = elem("GET_SYSLOG_CONF.XML", "SYSLOG_CONF");
            let en = match get("enabled") { Some(v) => yes(&v)?, None => c.get("ENADIS") == "1" };
            let ip = get("server").unwrap_or_else(|| c.get("IPADDR1").trim().to_string());
            let port = get("port").unwrap_or_else(|| match c.get("PORTNUM1").trim() { "" | "0" => "514".into(), p => p.to_string() });
            if en && !is_ipv4(&ip) {
                return Err("server must be the syslog server's IPv4 address".into());
            }
            let port = port_of(&port).ok_or("port must be a number from 1 to 65535")?;
            let keep = |a: &str| c.get(a).trim().to_string();
            let zero = |v: String| if v.is_empty() { "0".to_string() } else { v };
            Ok(("config_syslog", vec![
                ("syslogport1", port.to_string()),
                ("syslogport2", zero(keep("PORTNUM2"))),
                ("syslogport3", zero(keep("PORTNUM3"))),
                ("syslogip1", ip),
                ("syslogip2", keep("IPADDR2")),
                ("syslogip3", keep("IPADDR3")),
                ("enable", if en { "1" } else { "0" }.to_string()),
            ]))
        }
        "smtp" => {
            let s = elem("CONFIG_INFO.XML", "SERVICE");
            let from = page("ALERT_INFO.XML").first("SMTP").map(|e| e.get("FROM0").trim().to_string()).unwrap_or_default();
            let server = get("server").unwrap_or_else(|| s.get("SMTP_SERVER").trim().to_string());
            let port = get("port").unwrap_or_else(|| s.get("SMTP_PORT").trim().to_string());
            let ssl = match get("ssl") { Some(v) => yes(&v)?, None => !matches!(s.get("SMTP_SSL"), "0" | "") };
            let user = get("user").unwrap_or_else(|| if s.get("MAIL_USR") == "0" { String::new() } else { s.get("MAIL_USR").to_string() });
            let pwd = get("password").unwrap_or_else(|| s.get("MAIL_PWD").trim().to_string());
            let sender = get("sender").unwrap_or(from);
            let port = port_of(&port).ok_or("port must be a number from 1 to 65535")?;
            if server.is_empty() || server.contains(char::is_whitespace) {
                return Err("server must be the SMTP server's name or address".into());
            }
            if !sender.is_empty() && !is_email(&sender) {
                return Err("sender does not look like an e-mail address".into());
            }
            if !plain(&user) || !plain(&pwd) {
                return Err("user and password cannot contain # or %".into());
            }
            Ok(("config_smtp", vec![
                ("auth_en", flag(!(user.is_empty() && pwd.is_empty()))),
                ("smtpSSL_en", flag(ssl)),
                ("smtpaddr", server),
                ("smtpport", port.to_string()),
                ("user", user),
                ("pwd", pwd),
                ("sender", sender),
            ]))
        }
        "snmp" => {
            let i = elem("SNMP_INFO.XML", "SNMP_INFO");
            let en = match get("enabled") { Some(v) => yes(&v)?, None => parse_num(i.get("SNMP_EN")) != 0 };
            let mut fields = vec![("en_snmp", flag(en))];
            if !en {
                return Ok(("config_snmp", fields));
            }
            let v3 = match get("version").as_deref() {
                Some("v3" | "3") => true,
                Some("v2" | "v2c" | "2") => false,
                Some(v) => return Err(format!("version must be v2 or v3, not '{v}'")),
                None => parse_num(i.get("SNMP_VER")) != 0,
            };
            if !v3 {
                let ro = get("ro").unwrap_or_else(|| i.get("SNMP_ROCOMM").to_string());
                let rw = get("rw").unwrap_or_else(|| i.get("SNMP_RWCOMM").to_string());
                if ro.is_empty() || rw.is_empty() {
                    return Err("SNMP v2c needs both communities: ro=… rw=…".into());
                }
                if !plain(&ro) || !plain(&rw) {
                    return Err("communities cannot contain # or %".into());
                }
                fields.extend([("ver_snmp", "v2".to_string()), ("rocommunity", ro), ("rwcommunity", rw)]);
            } else {
                let user = get("user").unwrap_or_else(|| i.get("SNMP_USERNAME").to_string());
                let auth = get("auth").unwrap_or_else(|| if parse_num(i.get("SNMP_AUTHPROT")) != 0 { "SHA" } else { "MD5" }.into()).to_ascii_uppercase();
                let privp = get("priv").unwrap_or_else(|| if parse_num(i.get("SNMP_PRIVPROT")) != 0 { "AES" } else { "DES" }.into()).to_ascii_uppercase();
                let (ak, pk) = (get("authkey").unwrap_or_default(), get("privkey").unwrap_or_default());
                let strong = |k: &str| k.len() >= 8 && k.chars().any(|c| c.is_ascii_uppercase()) && k.chars().any(|c| c.is_ascii_lowercase()) && k.chars().any(|c| c.is_ascii_digit()) && plain(k);
                if user.is_empty() {
                    return Err("SNMP v3 needs a user: user=…".into());
                }
                if !matches!(auth.as_str(), "MD5" | "SHA") || !matches!(privp.as_str(), "DES" | "AES") {
                    return Err("auth is MD5 or SHA, priv is DES or AES".into());
                }
                if !strong(&ak) || !strong(&pk) {
                    return Err("the board never shows the keys, so give both on every save: authkey=… privkey=… (8+ characters with upper case, lower case and a digit)".into());
                }
                fields.extend([("ver_snmp", "v3".to_string()), ("user_snmp", user), ("authprot", auth), ("privprot", privp), ("authkey", ak), ("privkey", pk)]);
            }
            Ok(("config_snmp", fields))
        }
        "ldap" => {
            let l = elem("CONFIG_INFO.XML", "LDAP");
            let en = match get("enabled") { Some(v) => yes(&v)?, None => parse_num(l.get("LDAP_EN")) != 0 };
            let ssl = match get("ssl") { Some(v) => yes(&v)?, None => parse_num(l.get("LDAP_SSL")) != 0 };
            let port = get("port").unwrap_or_else(|| match l.get("LDAP_PORT") { "" | "0" => if ssl { "636" } else { "389" }.into(), p => p.to_string() });
            let ip = get("server").unwrap_or_else(|| l.get("LDAP_IP").to_string());
            let binddn = get("binddn").unwrap_or_else(|| l.get("BINDDN").to_string());
            let base = get("base").unwrap_or_else(|| l.get("BASE_DN").to_string());
            let bindpw = get("bindpw").unwrap_or_default();
            if en {
                let ok: &[&str] = if ssl { &["636", "3269"] } else { &["389", "3268"] };
                if !ok.contains(&port.as_str()) {
                    return Err(if ssl { "with ssl=on the port must be 636 or 3269" } else { "with ssl=off the port must be 389 or 3268" }.into());
                }
                if !is_ipv4(&ip) {
                    return Err("server must be the LDAP server's IPv4 address".into());
                }
                if binddn.is_empty() || base.is_empty() {
                    return Err("give the bind DN and the search base: binddn=… base=…".into());
                }
                if bindpw.is_empty() {
                    return Err("the board never shows the bind password, so give it on every save: bindpw=…".into());
                }
            }
            Ok(("config_ldap", vec![
                ("en_ldap", flag(en)),
                ("enSSL", if ssl { "1" } else { "0" }.to_string()),
                ("ldapip", ip),
                ("basedn", base),
                ("ldapport", port.parse::<u16>().unwrap_or(389).to_string()),
                ("bind_dn", binddn),
                ("bind_pwd", bindpw),
            ]))
        }
        "radius" => {
            let r = elem("RADIUS_INFO.XML", "RADIUS");
            let en = match get("enabled") { Some(v) => yes(&v)?, None => parse_num(r.get("enable")) != 0 };
            let ip = get("server").unwrap_or_else(|| r.get("ip").to_string());
            let port = get("port").unwrap_or_else(|| match r.get("port") { "" | "0" => "1812".into(), p => p.to_string() });
            let secret = get("secret").unwrap_or_else(|| r.get("secret").to_string());
            let port = port_of(&port);
            if en {
                if port.is_none() {
                    return Err("port must be a number from 1 to 65535".into());
                }
                if !is_ipv4(&ip) {
                    return Err("server must be the RADIUS server's IPv4 address".into());
                }
                if secret.is_empty() || secret.len() > 31 || !plain(&secret) {
                    return Err("secret must be up to 31 characters, without # or %".into());
                }
            }
            Ok(("config_radius", vec![("enable", flag(en)), ("ip", ip), ("secret", secret), ("port", port.unwrap_or(1812).to_string())]))
        }
        "mouse" => {
            let m = match get("mode").as_deref().map(str::to_ascii_lowercase).as_deref() {
                Some("absolute" | "1") => "1",
                Some("relative" | "2") => "2",
                Some("single" | "3") => "3",
                _ => return Err("mode is absolute, relative or single".into()),
            };
            Ok(("config_mouse", vec![("mouse_mode", m.to_string())]))
        }
        "session" => {
            let now = page("GENERIC_INFO.XML").first("GENERIC").map(|g| hex_num(g.get("SESSION_TIMEOUT"))).unwrap_or(0);
            let m = get("timeout").unwrap_or_else(|| now.to_string());
            match m.parse::<u32>() {
                Ok(m) if m <= 30 => Ok(("config_session", vec![("session_timeout", m.to_string())])),
                _ => Err("timeout is 1 to 30 minutes, or 0 to never sign out".into()),
            }
        }
        _ => Err(format!("'{}' can only be read from the command line; change it in the app", sec.name)),
    }
}

/// Pages a section's save reads first.
pub fn pages_for(sec: &Section) -> Vec<&'static str> {
    match sec.name {
        "smtp" => vec!["CONFIG_INFO.XML", "ALERT_INFO.XML"],
        "mouse" => vec![],
        _ => vec![sec.read],
    }
}

/// The other directory sign-in that is on, if any (only one may be on).
pub fn other_directory(web: &Web, me: &str) -> Option<&'static str> {
    let read = |op: &str, tag: &str, attr: &str| {
        web.read(op, "(0,0)").ok().and_then(|x| x.first(tag).map(|e| parse_num(e.get(attr)) != 0)).unwrap_or(false)
    };
    [
        ("ldap", "LDAP", read("CONFIG_INFO.XML", "LDAP", "LDAP_EN")),
        ("ad", "Active Directory", read("ACTIVE_DIRECTORY.XML", "AD_INFO", "EN")),
        ("radius", "RADIUS", read("RADIUS_INFO.XML", "RADIUS", "enable")),
    ]
    .into_iter()
    .find(|(n, _, on)| *on && *n != me)
    .map(|(_, title, _)| title)
}

/// Downloads all BMC settings (the board's own backup file).
pub fn backup(web: &Web) -> Result<Vec<u8>, String> {
    web.op("main_saveipmi", &[])?;
    let r = web.redirect("save_config.bin", Some("file"))?;
    if r.status != 200 || r.body.is_empty() || r.content_type.contains("html") {
        return Err("the board did not hand out its configuration file".into());
    }
    Ok(r.body)
}

/// Loads a backup made earlier. The BMC restarts afterwards.
pub fn restore(web: &Web, file_name: &str, data: &[u8]) -> Result<(), String> {
    if data.len() > 1024 * 1024 {
        return Err("the file is larger than 1 MB; it is not a BMC configuration".into());
    }
    if !file_name.ends_with(".bin") {
        return Err("the configuration file must end with .bin".into());
    }
    not_upgrading(web)?;
    let r = web.upload("/cgi/load_IPMI_preserve_config.cgi", &[], "form1", file_name, data)?;
    match r.cookie("RELOAD").as_deref() {
        Some("0") => Err("the board refused the file: it says the configuration file is damaged".into()),
        _ if r.status >= 400 => Err(format!("the board refused the file (HTTP {})", r.status)),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pages(op: &'static str, xml: &str) -> BTreeMap<&'static str, Xml> {
        BTreeMap::from([(op, Xml::parse(xml))])
    }

    fn change(kv: &[(&str, &str)]) -> BTreeMap<String, String> {
        kv.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn syslog_keeps_unchanged_fields() {
        let p = pages("GET_SYSLOG_CONF.XML", r#"<IPMI><SYSLOG_CONF ENADIS="0" IPADDR1="10.0.0.5" PORTNUM1="514" IPADDR2="10.0.0.6" PORTNUM2="515" IPADDR3="" PORTNUM3="0"/></IPMI>"#);
        let (op, f) = build(section("syslog").unwrap(), &p, &change(&[("enabled", "on")])).unwrap();
        assert_eq!(op, "config_syslog");
        let get = |k: &str| f.iter().find(|(n, _)| *n == k).map(|(_, v)| v.clone()).unwrap();
        assert_eq!(get("enable"), "1");
        assert_eq!(get("syslogip1"), "10.0.0.5");
        assert_eq!(get("syslogip2"), "10.0.0.6");
        assert_eq!(get("syslogport2"), "515");
        assert!(build(section("syslog").unwrap(), &p, &change(&[("enabled", "on"), ("server", "nope")])).is_err());
        assert!(build(section("syslog").unwrap(), &p, &change(&[("colour", "red")])).is_err());
    }

    #[test]
    fn read_only_sections_refuse_changes() {
        let e = build(section("ddns").unwrap(), &BTreeMap::new(), &change(&[("enable", "on")])).unwrap_err();
        assert!(e.contains("only be read"), "{e}");
    }

    #[test]
    fn snmp_v3_needs_strong_keys_and_time_checks_dates() {
        let p = pages("SNMP_INFO.XML", r#"<IPMI><SNMP_INFO SNMP_EN="1" SNMP_VER="1" SNMP_USERNAME="mon"/></IPMI>"#);
        assert!(build(section("snmp").unwrap(), &p, &change(&[])).is_err());
        let (_, f) = build(section("snmp").unwrap(), &p, &change(&[("authkey", "Abcdefg1"), ("privkey", "Hijklmn2")])).unwrap();
        assert!(f.iter().any(|(k, v)| *k == "ver_snmp" && v == "v3"));
        let t = pages("GET_DATE_TIME.XML", r#"<IPMI><TIME><INFO NTP="0" TIME_ZONE="7200" DST_EN="1" YEAR="2026" MONTH="12" DAY="18" HOUR="14" MIN="32" SEC="05"/></TIME></IPMI>"#);
        assert!(build(section("time").unwrap(), &t, &change(&[("date", "2026-02-30")])).is_err());
        let (_, f) = build(section("time").unwrap(), &t, &change(&[("date", "2027-01-02"), ("time", "03:04:05")])).unwrap();
        assert!(f.contains(&("year", "2027".into())) && f.contains(&("min", "4".into())));
    }

    #[test]
    fn secrets_are_recognised() {
        for f in ["MAIL_PWD", "secret", "SNMP_ROCOMM", "bind_pwd", "PRIVKEY"] {
            assert!(is_secret(f), "{f}");
        }
        assert!(!is_secret("SMTP_SERVER"));
    }
}
