//! Translations of the user interface: English (the program's own texts) and Arabic.
//!
//! Every text shown to the user goes through `tr("English text")` (or `trf` with `{placeholders}`),
//! or `lang.tr(...)` / `lang.trf(...)` where the language is given. `lang/ar.txt` is a plain UTF-8
//! text file, one translation per line:
//!
//! ```text
//! # comment
//! Exit = خروج
//! Display {number} = الشاشة {number}
//! ```
//!
//! The left side is the English text exactly as in the program (`\n` stands for a line break), the
//! right side its translation. Placeholders in braces are filled in by the program and stay as
//! they are. A missing or empty translation falls back to English. `lang/en.txt` lists every text
//! of the program.
//!
//! The language in use is `PrayerPrefs.language` (registry value "Language"), set with `set_lang`
//! at start and whenever the settings are saved.
use std::collections::HashMap;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};

use crate::prayer::Slot;
use crate::prefs::Lang;

/// Marks an English text for translation where it is kept in a table and translated later with
/// `tr(text)` (the test that checks `lang/en.txt` finds these too).
pub const fn n_(english: &'static str) -> &'static str {
    english
}

/// The built-in languages (code, file).
pub const BUILT_IN: &[(&str, &str)] = &[("en", include_str!("../lang/en.txt")), ("ar", include_str!("../lang/ar.txt"))];

/// One parsed language file.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Language {
    pub code: String,
    /// Name in the language itself ("العربية").
    pub name: String,
    pub texts: HashMap<String, String>,
}

fn unescape(s: &str) -> String {
    s.replace("\\n", "\n")
}

/// Parses a language file. Lines that are not `text = translation` are ignored.
pub fn parse(src: &str) -> Language {
    let mut l = Language::default();
    for line in src.lines() {
        let line = line.trim_start_matches('\u{FEFF}').trim_end();
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once(" = ").or_else(|| line.strip_suffix(" =").map(|k| (k, ""))) else {
            continue;
        };
        let (k, v) = (k.trim(), v.trim());
        match k {
            "@code" => l.code = v.to_string(),
            "@name" => l.name = v.to_string(),
            _ if k.starts_with('@') => {}
            _ if !v.is_empty() => {
                l.texts.insert(unescape(k), unescape(v));
            }
            _ => {}
        }
    }
    l
}

/// The Arabic texts, parsed once.
fn arabic() -> &'static HashMap<String, String> {
    static AR: OnceLock<HashMap<String, String>> = OnceLock::new();
    AR.get_or_init(|| parse(BUILT_IN[1].1).texts)
}

/// The language in use: 0 English, 1 Arabic.
static CURRENT: AtomicU8 = AtomicU8::new(0);

/// Switches the program's texts to `lang`.
pub fn set_lang(lang: Lang) {
    CURRENT.store((lang == Lang::Ar) as u8, Ordering::Relaxed);
}

/// The language in use (English until `set_lang` is called).
pub fn lang() -> Lang {
    if CURRENT.load(Ordering::Relaxed) == 1 { Lang::Ar } else { Lang::En }
}

impl Lang {
    /// The translation of an English text into this language, or the text itself.
    pub fn tr(self, english: &str) -> String {
        match self {
            Lang::En => english.to_string(),
            Lang::Ar => arabic().get(english).cloned().unwrap_or_else(|| english.to_string()),
        }
    }

    /// `tr` with `{placeholders}` filled in.
    pub fn trf(self, english: &str, args: &[(&str, &str)]) -> String {
        fill(&self.tr(english), args)
    }

    /// Right-to-left (Arabic).
    pub fn rtl(self) -> bool {
        self == Lang::Ar
    }

    /// The name of a prayer in this language.
    pub fn prayer(self, slot: Slot) -> &'static str {
        match self {
            Lang::En => slot.en(),
            Lang::Ar => slot.ar(),
        }
    }

    /// The strip's countdown: "Asr 1h 12m" / "Asr 42m" in English (`prayer::countdown_text`),
    /// "العصر 1س 12د" / "العصر 42د" in Arabic. Western digits in both languages, as UAE and
    /// Jordanian prayer apps show them.
    pub fn countdown(self, slot: Slot, minutes_left: i64) -> String {
        match self {
            Lang::En => crate::prayer::countdown_text(slot, minutes_left),
            Lang::Ar => {
                let m = minutes_left.max(0);
                if m >= 60 { format!("{} {}س {:02}د", slot.ar(), m / 60, m % 60) } else { format!("{} {}د", slot.ar(), m) }
            }
        }
    }
}

/// The translation of an English text into the language in use, or the text itself.
pub fn tr(english: &str) -> String {
    lang().tr(english)
}

/// `tr` with `{placeholders}` filled in: `trf("{name}: {level}%", &[("name", &n), ("level", &l)])`.
pub fn trf(english: &str, args: &[(&str, &str)]) -> String {
    lang().trf(english, args)
}

pub fn fill(text: &str, args: &[(&str, &str)]) -> String {
    let mut s = text.to_string();
    for (k, v) in args {
        s = s.replace(&format!("{{{k}}}"), v);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn english_keys() -> BTreeSet<String> {
        parse(BUILT_IN[0].1).texts.into_keys().collect()
    }

    /// Every `tr("...")` / `trf("...")` text in the sources (string literals, `\n` and `\"` read).
    fn source_keys() -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        let mut files = vec![std::path::PathBuf::from("src/bin/taskbar.rs")];
        let dirs = ["src", "installer/src", "installer/src/bin"];
        for e in dirs.iter().flat_map(|d| std::fs::read_dir(d).unwrap().flatten()) {
            if e.path().extension().is_some_and(|x| x == "rs") && !e.path().ends_with("i18n.rs") {
                files.push(e.path());
            }
        }
        for f in files {
            let src = std::fs::read_to_string(&f).unwrap();
            // The text may start on the next line (rustfmt breaks long calls).
            for pat in ["tr(", "trf(", "n_("] {
                let mut rest = src.as_str();
                while let Some(i) = rest.find(pat) {
                    let before = rest[..i].chars().last();
                    rest = &rest[i + pat.len()..];
                    if before.is_some_and(|c| c.is_alphanumeric() || c == '_') {
                        continue; // e.g. "attr("
                    }
                    let Some(r) = rest.trim_start().strip_prefix('"') else { continue };
                    rest = r;
                    let mut s = String::new();
                    let mut chars = rest.chars();
                    while let Some(c) = chars.next() {
                        match c {
                            '"' => break,
                            '\\' => match chars.next() {
                                Some('n') => s.push('\n'),
                                Some(o) => s.push(o),
                                None => break,
                            },
                            c => s.push(c),
                        }
                    }
                    out.insert(s);
                }
            }
        }
        out
    }

    #[test]
    fn english_lists_every_text_of_the_program() {
        let (src, en) = (source_keys(), english_keys());
        let missing: Vec<_> = src.difference(&en).collect();
        assert!(missing.is_empty(), "add to lang/en.txt: {missing:#?}");
    }

    #[test]
    fn no_unused_strings() {
        let (src, en) = (source_keys(), english_keys());
        let unused: Vec<_> = en.difference(&src).collect();
        assert!(unused.is_empty(), "not used any more: {unused:#?}");
    }

    #[test]
    fn every_language_is_complete_and_keeps_placeholders() {
        let en = english_keys();
        let ph = |s: &str| -> BTreeSet<String> {
            let mut v = BTreeSet::new();
            let mut r = s;
            while let Some(i) = r.find('{') {
                let Some(j) = r[i..].find('}') else { break };
                v.insert(r[i..i + j + 1].to_string());
                r = &r[i + j + 1..];
            }
            v
        };
        for (code, src) in BUILT_IN {
            let l = parse(src);
            assert_eq!(&l.code, code, "@code of lang/{code}.txt");
            assert!(!l.name.is_empty(), "@name of lang/{code}.txt");
            let keys: BTreeSet<String> = l.texts.keys().cloned().collect();
            let missing: Vec<_> = en.difference(&keys).collect();
            let extra: Vec<_> = keys.difference(&en).collect();
            assert!(missing.is_empty(), "lang/{code}.txt misses {missing:#?}");
            assert!(extra.is_empty(), "lang/{code}.txt has unknown texts {extra:#?}");
            for (k, v) in &l.texts {
                assert_eq!(ph(k), ph(v), "placeholders in lang/{code}.txt: {k}");
                assert_eq!(k.matches('\n').count() > 0, v.matches('\n').count() > 0, "line breaks in lang/{code}.txt: {k}");
            }
        }
    }

    #[test]
    fn ar_covers_every_en_key() {
        let ar = parse(include_str!("../lang/ar.txt"));
        let missing: Vec<_> = english_keys().into_iter().filter(|k| ar.texts.get(k).is_none_or(|v| v.trim().is_empty())).collect();
        assert!(missing.is_empty(), "lang/ar.txt misses {missing:#?}");
    }

    #[test]
    fn parse_and_fallback() {
        let l = parse("\u{FEFF}# c\n@code = xx\n@name = Test\nRefresh = Odswiez\nEmpty =\nA\\nB = C\\nD\nnot a line\n");
        assert_eq!((l.code.as_str(), l.name.as_str()), ("xx", "Test"));
        assert_eq!(l.texts.get("Refresh").map(String::as_str), Some("Odswiez"));
        assert!(!l.texts.contains_key("Empty"));
        assert_eq!(l.texts.get("A\nB").map(String::as_str), Some("C\nD"));
        assert_eq!(fill("{name}: {level}%", &[("name", "Mouse"), ("level", "40")]), "Mouse: 40%");
        assert_eq!(tr("Text that has no translation"), "Text that has no translation");
    }

    #[test]
    fn languages_and_countdown() {
        assert_eq!(Lang::Ar.tr("Exit"), "خروج");
        assert_eq!(Lang::En.tr("Exit"), "Exit");
        assert_eq!(Lang::Ar.trf("Display {number}", &[("number", "2")]), "الشاشة 2");
        assert_eq!(Lang::Ar.prayer(Slot::Asr), "العصر");
        assert_eq!(Lang::En.prayer(Slot::Asr), "Asr");
        assert_eq!(Lang::En.countdown(Slot::Asr, 72), "Asr 1h 12m");
        assert_eq!(Lang::En.countdown(Slot::Asr, 42), "Asr 42m");
        assert_eq!(Lang::Ar.countdown(Slot::Asr, 72), "العصر 1س 12د");
        assert_eq!(Lang::Ar.countdown(Slot::Asr, 42), "العصر 42د");
        assert_eq!(Lang::Ar.countdown(Slot::Fajr, -5), "الفجر 0د");
        assert!(Lang::Ar.rtl() && !Lang::En.rtl());
        // The two files name themselves.
        assert_eq!(parse(BUILT_IN[1].1).code, "ar");
        assert_eq!(BUILT_IN.len(), 2);
    }
}
