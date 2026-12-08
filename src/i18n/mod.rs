// SPDX-License-Identifier: GPL-3.0-or-later
//! User interface language.
//!
//! The source strings are Turkish (InkBoard's original language). Every
//! user-visible literal goes through [`tr`] (or [`trf`] for text with
//! values), which looks it up in the table of the selected language
//! ([`en::EN`] for English). A missing entry falls back to the Turkish
//! text, and the test `every_ui_string_has_an_english_translation` scans
//! the sources so that cannot happen unnoticed.
//!
//! The language is a process-wide setting (`Settings::language`), applied
//! with [`set_lang`] at start-up and every frame, so a change in the
//! settings window takes effect immediately. Text that was stored earlier
//! (status messages, undo labels) keeps the language it was made in.

mod en;

use std::collections::HashMap;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

/// A user interface language.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Lang {
    #[default]
    Tr,
    En,
}

impl Lang {
    pub const ALL: [Lang; 2] = [Lang::Tr, Lang::En];

    /// The language's own name (never translated, so everyone finds theirs).
    pub fn native_name(self) -> &'static str {
        match self {
            Lang::Tr => "Türkçe",
            Lang::En => "English",
        }
    }

    /// The operating system's display language: Turkish when it is
    /// Turkish, English otherwise.
    pub fn system() -> Lang {
        if system_is_turkish() { Lang::Tr } else { Lang::En }
    }

    /// Settings files written before the language option existed were made
    /// by Turkish users: keep their interface as it was.
    pub fn legacy() -> Lang {
        Lang::Tr
    }
}

#[cfg(target_os = "windows")]
fn system_is_turkish() -> bool {
    // LANGID: the low 10 bits are the primary language (LANG_TURKISH 0x1F).
    // SAFETY: no arguments, no preconditions.
    let id = unsafe { windows_sys::Win32::Globalization::GetUserDefaultUILanguage() };
    id & 0x3ff == 0x1f
}

#[cfg(not(target_os = "windows"))]
fn system_is_turkish() -> bool {
    // POSIX precedence: LC_ALL, then LC_MESSAGES, then LANG. LANGUAGE is a
    // priority list ("tr:en") that GNU gettext puts above all of them.
    let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    let value = var("LANGUAGE")
        .and_then(|v| v.split(':').next().map(str::to_owned))
        .or_else(|| var("LC_ALL"))
        .or_else(|| var("LC_MESSAGES"))
        .or_else(|| var("LANG"));
    value.is_some_and(|v| v.to_ascii_lowercase().starts_with("tr"))
}

static LANG: AtomicU8 = AtomicU8::new(0);

/// Select the interface language.
pub fn set_lang(lang: Lang) {
    LANG.store(lang as u8, Ordering::Relaxed);
}

/// The current interface language.
pub fn lang() -> Lang {
    #[cfg(test)]
    if let Some(l) = THREAD_LANG.with(|c| c.get()) {
        return l;
    }
    match LANG.load(Ordering::Relaxed) {
        1 => Lang::En,
        _ => Lang::Tr,
    }
}

// Tests run in parallel threads: a test that needs another language sets it
// for its own thread only, so Turkish assertions elsewhere stay valid.
#[cfg(test)]
thread_local! {
    static THREAD_LANG: std::cell::Cell<Option<Lang>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
pub fn set_thread_lang(lang: Option<Lang>) {
    THREAD_LANG.with(|c| c.set(lang));
}

fn table(lang: Lang) -> Option<&'static HashMap<&'static str, &'static str>> {
    static EN: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    match lang {
        Lang::Tr => None,
        Lang::En => Some(EN.get_or_init(|| en::EN.iter().copied().collect())),
    }
}

/// `text` in the language `lang` (the Turkish text when there is no entry).
pub fn tr_in<'a>(lang: Lang, text: &'a str) -> &'a str {
    match table(lang).and_then(|t| t.get(text)) {
        Some(t) => t,
        None => text,
    }
}

/// Translate a Turkish UI text into the current language.
pub fn tr(text: &str) -> &str {
    tr_in(lang(), text)
}

/// Translate a text with values: `{}` in the (translated) text is replaced
/// by the next value, `{0}`, `{1}` … by that value (a translation may
/// reorder them). `{{` and `}}` are literal braces.
pub fn trf(text: &str, args: &[&dyn std::fmt::Display]) -> String {
    fill(tr(text), args)
}

fn fill(template: &str, args: &[&dyn std::fmt::Display]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(template.len() + 16);
    let mut next = 0;
    let mut chars = template.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        match c {
            '{' if chars.peek().map(|(_, c)| *c) == Some('{') => {
                chars.next();
                out.push('{');
            }
            '}' if chars.peek().map(|(_, c)| *c) == Some('}') => {
                chars.next();
                out.push('}');
            }
            '{' => {
                let rest = &template[i + 1..];
                let Some(end) = rest.find('}') else {
                    out.push_str(&template[i..]);
                    break;
                };
                let inner = &rest[..end];
                let index = if inner.is_empty() {
                    next += 1;
                    Some(next - 1)
                } else {
                    inner.parse::<usize>().ok()
                };
                match index.and_then(|k| args.get(k)) {
                    Some(v) => {
                        let _ = write!(out, "{v}");
                    }
                    None => {
                        out.push('{');
                        out.push_str(inner);
                        out.push('}');
                    }
                }
                for _ in 0..inner.chars().count() + 1 {
                    chars.next();
                }
            }
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fill_replaces_placeholders_in_order_and_by_index() {
        assert_eq!(fill("{} / {}", &[&3, &"x"]), "3 / x");
        assert_eq!(fill("{1} before {0}", &[&"a", &"b"]), "b before a");
        assert_eq!(fill("{{literal}} {}", &[&1]), "{literal} 1");
        assert_eq!(fill("missing {}", &[]), "missing {}");
        assert_eq!(fill("ğüş {} İı", &[&"ç"]), "ğüş ç İı");
    }

    #[test]
    fn lookup_falls_back_to_turkish() {
        assert_eq!(tr_in(Lang::En, "Kalem"), "Pen");
        assert_eq!(tr_in(Lang::Tr, "Kalem"), "Kalem");
        assert_eq!(tr_in(Lang::En, "bu metin tabloda yok"), "bu metin tabloda yok");
    }

    #[test]
    fn table_has_no_duplicate_keys_and_keeps_placeholders() {
        let mut seen = std::collections::HashSet::new();
        for (tr_text, en_text) in en::EN {
            assert!(seen.insert(*tr_text), "duplicate key: {tr_text}");
            let count = |s: &str| s.replace("{{", "").matches('{').count();
            assert_eq!(count(tr_text), count(en_text), "placeholders differ: {tr_text} -> {en_text}");
            assert!(!en_text.is_empty(), "empty translation: {tr_text}");
        }
    }

    /// Unescape the body of a Rust string literal (the escapes used in this
    /// code base).
    fn unescape(s: &str) -> String {
        let mut out = String::new();
        let mut it = s.chars().peekable();
        while let Some(c) = it.next() {
            if c != '\\' {
                out.push(c);
                continue;
            }
            match it.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('"') => out.push('"'),
                Some('\'') => out.push('\''),
                Some('\\') => out.push('\\'),
                Some('u') => {
                    let hex: String = it.by_ref().skip(1).take_while(|c| *c != '}').collect();
                    out.extend(u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32));
                }
                Some('\n') => {
                    while it.peek().is_some_and(|c| c.is_whitespace()) {
                        it.next();
                    }
                }
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        }
        out
    }

    /// Every `tr("…")` / `trf("…", …)` literal in the sources has an English
    /// entry.
    #[test]
    fn every_ui_string_has_an_english_translation() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut stack = vec![root];
        let mut missing = Vec::new();
        let mut checked = 0;
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    stack.push(path);
                    continue;
                }
                if path.extension().is_none_or(|e| e != "rs") || path.ends_with("i18n/mod.rs") {
                    continue;
                }
                let src = std::fs::read_to_string(&path).unwrap();
                for needle in ["tr(\"", "trf(\""] {
                    let mut from = 0;
                    while let Some(pos) = src[from..].find(needle) {
                        let start = from + pos;
                        from = start + needle.len();
                        let prev = src[..start].chars().next_back();
                        if prev.is_some_and(|c| c.is_alphanumeric() || c == '_') {
                            continue;
                        }
                        let body_start = start + needle.len();
                        let bytes = src.as_bytes();
                        let mut i = body_start;
                        while i < bytes.len() && bytes[i] != b'"' {
                            i += if bytes[i] == b'\\' { 2 } else { 1 };
                        }
                        let key = unescape(&src[body_start..i]);
                        checked += 1;
                        if table(Lang::En).unwrap().get(key.as_str()).is_none() {
                            missing.push(format!("{}: {key:?}", path.display()));
                        }
                    }
                }
            }
        }
        assert!(checked > 100, "only {checked} strings found");
        assert!(missing.is_empty(), "{} strings without English:\n{}", missing.len(), missing.join("\n"));
    }
}
