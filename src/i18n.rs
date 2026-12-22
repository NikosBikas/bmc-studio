//! The interface in English, Japanese or Simplified Chinese, as the
//! original IPMIView offers, and Greek.
//!
//! Text is written in English in the code and looked up when shown:
//! `t("Start scan")`, or `tr!("{n} found", n = count)` for text with values
//! in it. The translations are in `locales/<language>.tsv`, one line per
//! text: the English, a tab, the translation (`\n`, `\t` and `\\` escaped).
//! Text without a translation stays in English.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::OnceLock;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lang {
    English,
    Japanese,
    Chinese,
    Greek,
}

impl Lang {
    pub const ALL: [Lang; 4] = [Lang::English, Lang::Japanese, Lang::Chinese, Lang::Greek];

    /// The language's name in itself, as menus show it.
    pub fn native_name(self) -> &'static str {
        match self {
            Lang::English => "English",
            Lang::Japanese => "日本語",
            Lang::Chinese => "简体中文",
            Lang::Greek => "Ελληνικά",
        }
    }

    /// Short code: saved in settings and used in menu ids (`lang-ja`).
    pub fn code(self) -> &'static str {
        match self {
            Lang::English => "en",
            Lang::Japanese => "ja",
            Lang::Chinese => "zh-Hans",
            Lang::Greek => "el",
        }
    }

    pub fn from_code(code: &str) -> Option<Lang> {
        Lang::ALL.into_iter().find(|l| l.code().eq_ignore_ascii_case(code.trim()))
    }

    /// The computer's own language, when it is one of these.
    pub fn from_system() -> Lang {
        let tag = sys_locale::get_locale().unwrap_or_default().to_ascii_lowercase();
        if tag.starts_with("ja") {
            Lang::Japanese
        } else if tag.starts_with("zh") && !tag.contains("hant") && !tag.contains("tw") && !tag.contains("hk") {
            Lang::Chinese
        } else if tag.starts_with("el") {
            Lang::Greek
        } else {
            Lang::English
        }
    }

    fn table(self) -> Option<&'static HashMap<String, &'static str>> {
        static JA: OnceLock<HashMap<String, &'static str>> = OnceLock::new();
        static ZH: OnceLock<HashMap<String, &'static str>> = OnceLock::new();
        static EL: OnceLock<HashMap<String, &'static str>> = OnceLock::new();
        match self {
            Lang::English => None,
            Lang::Japanese => Some(JA.get_or_init(|| parse(include_str!("../locales/ja.tsv")))),
            Lang::Chinese => Some(ZH.get_or_init(|| parse(include_str!("../locales/zh-Hans.tsv")))),
            Lang::Greek => Some(EL.get_or_init(|| parse(include_str!("../locales/el.tsv")))),
        }
    }
}

static CURRENT: AtomicU8 = AtomicU8::new(0);

pub fn set(lang: Lang) {
    CURRENT.store(lang as u8, Ordering::Relaxed);
}

pub fn current() -> Lang {
    match CURRENT.load(Ordering::Relaxed) {
        1 => Lang::Japanese,
        2 => Lang::Chinese,
        3 => Lang::Greek,
        _ => Lang::English,
    }
}

/// `english` in the chosen language.
pub fn t(english: &'static str) -> &'static str {
    match current().table().and_then(|m| m.get(english)) {
        Some(s) => s,
        None => english,
    }
}

/// `t` for text that is not `'static` (names from tables, for example).
pub fn t_owned(english: &str) -> String {
    match current().table().and_then(|m| m.get(english)) {
        Some(s) => (*s).to_string(),
        None => english.to_string(),
    }
}

/// Puts values into translated text: `{name}` becomes the value given for
/// `name`; `{{` and `}}` are braces.
pub fn fill(template: &str, values: &[(&str, String)]) -> String {
    let mut out = String::with_capacity(template.len() + 16);
    let mut rest = template;
    while let Some(i) = rest.find(['{', '}']) {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        if tail.starts_with("{{") || tail.starts_with("}}") {
            out.push_str(&tail[..1]);
            rest = &tail[2..];
            continue;
        }
        if tail.starts_with('{') {
            if let Some(end) = tail.find('}') {
                let name = &tail[1..end];
                if let Some((_, v)) = values.iter().find(|(k, _)| *k == name) {
                    out.push_str(v);
                    rest = &tail[end + 1..];
                    continue;
                }
            }
        }
        out.push_str(&tail[..1]);
        rest = &tail[1..];
    }
    out.push_str(rest);
    out
}

/// `tr!("{n} of {total}", n = a, total = b)`: translated, with values in.
#[macro_export]
macro_rules! tr {
    ($text:literal $(, $name:ident = $value:expr)* $(,)?) => {
        $crate::i18n::fill($crate::i18n::t($text), &[$((stringify!($name), ($value).to_string())),*])
    };
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some(other) => out.push(other),
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn parse(text: &'static str) -> HashMap<String, &'static str> {
    let mut map = HashMap::new();
    for line in text.lines() {
        if line.starts_with('#') || line.trim().is_empty() {
            continue;
        }
        let Some((en, tr)) = line.split_once('\t') else { continue };
        if tr.trim().is_empty() {
            continue;
        }
        let tr: &'static str = if tr.contains('\\') { Box::leak(unescape(tr).into_boxed_str()) } else { tr };
        map.insert(unescape(en), tr);
    }
    map
}

/// A font with Japanese or Chinese characters, from the computer (they are
/// large, so none is shipped): regular and semibold.
pub fn cjk_fonts(lang: Lang) -> Option<(egui::FontData, Option<egui::FontData>)> {
    // English and Greek are in the app's own fonts, but the language menu
    // (drawn by the app on Windows and Linux) and release notes show
    // 日本語 and 简体中文 in any language: a Chinese font, which also has
    // those Japanese characters, is loaded as a fallback for them.
    // (file, index in a collection) candidates, regular then semibold.
    #[cfg(target_os = "macos")]
    let (regular, bold): (&[(&str, u32)], &[(&str, u32)]) = match lang {
        Lang::Japanese => (
            &[("/System/Library/Fonts/ヒラギノ角ゴシック W3.ttc", 0), ("/System/Library/Fonts/Hiragino Sans GB.ttc", 0)],
            &[("/System/Library/Fonts/ヒラギノ角ゴシック W6.ttc", 0)],
        ),
        _ => (
            &[("/System/Library/Fonts/Hiragino Sans GB.ttc", 0), ("/System/Library/Fonts/STHeiti Light.ttc", 0)],
            &[("/System/Library/Fonts/Hiragino Sans GB.ttc", 1), ("/System/Library/Fonts/STHeiti Medium.ttc", 0)],
        ),
    };
    #[cfg(windows)]
    let (regular, bold): (&[(&str, u32)], &[(&str, u32)]) = match lang {
        Lang::Japanese => (
            &[(r"C:\Windows\Fonts\YuGothR.ttc", 0), (r"C:\Windows\Fonts\meiryo.ttc", 0), (r"C:\Windows\Fonts\msgothic.ttc", 0)],
            &[(r"C:\Windows\Fonts\YuGothB.ttc", 0), (r"C:\Windows\Fonts\meiryob.ttc", 0)],
        ),
        _ => (
            &[(r"C:\Windows\Fonts\msyh.ttc", 0), (r"C:\Windows\Fonts\simsun.ttc", 0)],
            &[(r"C:\Windows\Fonts\msyhbd.ttc", 0)],
        ),
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let (regular, bold): (&[(&str, u32)], &[(&str, u32)]) = {
        // Noto Sans CJK collections hold JP (0), KR (1), SC (2), TC (3).
        const R: &[&str] = &[
            "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/google-noto-cjk/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/google-noto-sans-cjk-fonts/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/noto/NotoSansCJK-Regular.ttc",
        ];
        const B: &[&str] = &[
            "/usr/share/fonts/opentype/noto/NotoSansCJK-Bold.ttc",
            "/usr/share/fonts/noto-cjk/NotoSansCJK-Bold.ttc",
            "/usr/share/fonts/google-noto-cjk/NotoSansCJK-Bold.ttc",
            "/usr/share/fonts/google-noto-sans-cjk-fonts/NotoSansCJK-Bold.ttc",
        ];
        let i = if lang == Lang::Japanese { 0 } else { 2 };
        let r: &'static [(&str, u32)] = Box::leak(
            R.iter().map(|p| (*p, i)).chain([("/usr/share/fonts/truetype/wqy/wqy-microhei.ttc", 0), ("/usr/share/fonts/wqy-microhei/wqy-microhei.ttc", 0)]).collect::<Vec<_>>().into_boxed_slice(),
        );
        let b: &'static [(&str, u32)] = Box::leak(B.iter().map(|p| (*p, i)).collect::<Vec<_>>().into_boxed_slice());
        (r, b)
    };
    let load = |list: &[(&str, u32)]| {
        list.iter().find_map(|(path, index)| {
            let bytes = std::fs::read(path).ok()?;
            let mut f = egui::FontData::from_owned(bytes);
            f.index = *index;
            Some(f)
        })
    };
    Some((load(regular)?, load(bold)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The fallback is there in every language (the language menu and
    /// release notes show 日本語 and 简体中文 whatever is chosen).
    #[test]
    fn cjk_fallback_in_every_language() {
        if cjk_fonts(Lang::Chinese).is_none() {
            return; // this computer has no CJK font installed
        }
        for lang in Lang::ALL {
            assert!(cjk_fonts(lang).is_some(), "{lang:?}");
        }
    }

    #[test]
    fn fills_values_and_keeps_braces() {
        assert_eq!(fill("{n} of {total}", &[("n", "3".into()), ("total", "9".into())]), "3 of 9");
        assert_eq!(fill("{{x}} {n}", &[("n", "1".into())]), "{x} 1");
        assert_eq!(fill("{unknown} stays", &[]), "{unknown} stays");
    }

    #[test]
    fn reads_tsv_lines() {
        let m = parse("# comment\nHello\tこんにちは\nTwo\\nlines\t二\\n行\nEmpty\t\n");
        assert_eq!(m["Hello"], "こんにちは");
        assert_eq!(m["Two\nlines"], "二\n行");
        assert!(!m.contains_key("Empty"));
    }

    /// Every translation keeps the `{name}` places of its English.
    #[test]
    fn translations_keep_their_placeholders() {
        let names = |s: &str| {
            let mut v: Vec<String> = s.split('{').skip(1).filter_map(|p| p.split_once('}').map(|(n, _)| n.to_string())).filter(|n| !n.is_empty() && !n.contains(' ')).collect();
            v.sort();
            v
        };
        for lang in [Lang::Japanese, Lang::Chinese, Lang::Greek] {
            for (en, tr) in lang.table().unwrap() {
                assert_eq!(names(en), names(tr), "{lang:?}: {en:?} → {tr:?}");
            }
        }
    }

    /// Texts shown through tables (menus, sensor kinds, fan modes…), which
    /// are drawn with `t(value)` rather than written as `t("…")`.
    pub fn indirect_texts() -> Vec<String> {
        let mut v: Vec<&'static str> = Vec::new();
        for (title, items) in crate::MENUS {
            v.push(title);
            v.extend(items.iter().filter(|(id, _, _)| *id != "-" && !id.starts_with("lang-")).map(|(_, l, _)| *l));
        }
        use crate::model::{Kind, Status};
        v.extend([Kind::Fan, Kind::Temp, Kind::Voltage, Kind::Current, Kind::Power, Kind::Other].map(Kind::label));
        v.extend([Status::Ok, Status::Warning, Status::Critical, Status::Na].map(Status::text));
        v.extend(crate::model::FAN_MODES);
        v.extend(crate::model::BOOT_OPTIONS);
        v.extend(crate::model::PRIVILEGES);
        use crate::event_text::Severity;
        v.extend([Severity::Info, Severity::Warning, Severity::Critical].map(Severity::label));
        v.push(crate::tls::NEEDS_CERT);
        v.into_iter().map(str::to_string).collect()
    }

    /// Every text the translators need, one per line (`\n` escaped):
    /// `KEYS_OUT=file cargo test dump_translation_keys -- --ignored`.
    #[test]
    #[ignore]
    fn dump_translation_keys() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut all = std::collections::BTreeSet::new();
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().and_then(|e| e.to_str()) == Some("rs") {
                all.extend(marked_texts(&std::fs::read_to_string(&path).unwrap()));
            }
        }
        all.extend(indirect_texts());
        let text: Vec<String> = all.iter().map(|k| k.replace('\\', "\\\\").replace('\n', "\\n").replace('\t', "\\t")).collect();
        std::fs::write(std::env::var("KEYS_OUT").unwrap(), text.join("\n") + "\n").unwrap();
    }

    /// Every text marked for translation in the code has a translation.
    #[test]
    fn every_marked_text_is_translated() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut missing: Vec<String> = Vec::new();
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().and_then(|e| e.to_str()) != Some("rs") {
                continue;
            }
            for text in marked_texts(&std::fs::read_to_string(&path).unwrap()) {
                for lang in [Lang::Japanese, Lang::Chinese, Lang::Greek] {
                    if !lang.table().unwrap().contains_key(&text) {
                        missing.push(format!("{lang:?} {}: {text:?}", path.file_name().unwrap().to_string_lossy()));
                    }
                }
            }
        }
        for text in indirect_texts() {
            for lang in [Lang::Japanese, Lang::Chinese, Lang::Greek] {
                if !lang.table().unwrap().contains_key(&text) {
                    missing.push(format!("{lang:?} (table): {text:?}"));
                }
            }
        }
        assert!(missing.is_empty(), "{} untranslated:\n{}", missing.len(), missing.join("\n"));
    }

    /// The literals inside `t("…")` and `tr!("…"` in a source file.
    pub fn marked_texts(src: &str) -> Vec<String> {
        // Comments (like this module's examples) are not shown text.
        let code: String = src.lines().filter(|l| !l.trim_start().starts_with("//")).collect::<Vec<_>>().join("\n");
        let src = code.as_str();
        let mut out = Vec::new();
        for opener in ["t(\"", "tr!(\""] {
            let mut rest = src;
            while let Some(i) = rest.find(opener) {
                let before = rest[..i].chars().last();
                rest = &rest[i + opener.len()..];
                if before.is_some_and(|c| c.is_alphanumeric() || c == '_') {
                    continue; // e.g. `split("` or `format("`
                }
                let mut lit = String::new();
                let mut chars = rest.char_indices();
                let mut end = rest.len();
                while let Some((j, c)) = chars.next() {
                    match c {
                        '"' => {
                            end = j + 1;
                            break;
                        }
                        '\\' => match chars.next() {
                            Some((_, 'n')) => lit.push('\n'),
                            Some((_, 't')) => lit.push('\t'),
                            Some((_, '\n')) => {
                                // A line continuation: skip the next line's indent.
                                let skip = rest[j + 2..].len() - rest[j + 2..].trim_start().len();
                                for _ in 0..skip {
                                    chars.next();
                                }
                            }
                            Some((_, other)) => lit.push(other),
                            None => {}
                        },
                        c => lit.push(c),
                    }
                }
                rest = &rest[end..];
                if !lit.is_empty() {
                    out.push(lit);
                }
            }
        }
        out
    }
}
