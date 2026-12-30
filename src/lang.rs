//! The languages the app is written in. The source is in Indonesian; the others are in
//! `lang/`, one file each for the window and for the texts made in Rust.
use std::collections::HashMap;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// Codes of the languages, each with its file. The first is that of the source.
const FILES: [(&str, &str); 5] = [
    ("id", ""),
    ("en", include_str!("../lang/en/LC_MESSAGES/walrust.po")),
    ("es", include_str!("../lang/es/LC_MESSAGES/walrust.po")),
    ("ms", include_str!("../lang/ms/LC_MESSAGES/walrust.po")),
    (
        "zh_TW",
        include_str!("../lang/zh_TW/LC_MESSAGES/walrust.po"),
    ),
];

/// Of [`FILES`].
static CHOSEN: AtomicUsize = AtomicUsize::new(0);

/// Whether the window was told at all. Until then it shows the language of the system, which
/// it picks by itself, whatever [`CHOSEN`] says.
static TOLD: AtomicBool = AtomicBool::new(false);

/// Takes what is chosen in the settings: 0 follows Windows, then come [`FILES`].
/// Returns the code the window needs, or `None` if nothing changed.
pub fn choose(shown_in: i32) -> Option<&'static str> {
    let wanted = match usize::try_from(shown_in).unwrap_or(0) {
        0 => of_windows(),
        n => (n - 1).min(FILES.len() - 1),
    };
    let other = CHOSEN.swap(wanted, Ordering::Relaxed) != wanted;
    let first = !TOLD.swap(true, Ordering::Relaxed);
    let changed = other || first;
    changed.then(|| code(wanted))
}

/// What the window calls the language; its own has no name.
fn code(index: usize) -> &'static str {
    if index == 0 { "" } else { FILES[index].0 }
}

/// The code of the language that is shown now.
pub fn now() -> &'static str {
    FILES[CHOSEN.load(Ordering::Relaxed)].0
}

/// English for everybody whose language is not there.
fn of_windows() -> usize {
    let name = sys_locale::get_locale().unwrap_or_default();
    let spoken = name.split(['-', '_']).next().unwrap_or("");
    // By the language alone: the only Chinese there is stands for all of them.
    let same = |f: &(&str, &str)| f.0.split('_').next() == Some(spoken);
    FILES.iter().position(same).unwrap_or(1)
}

type Words = HashMap<String, String>;

/// Reads a .po file with every text on one line.
fn words(file: &str) -> Words {
    let quoted = |line: &str, start: &str| {
        let text = line.strip_prefix(start)?.trim().strip_prefix('"')?;
        Some(
            text.strip_suffix('"')?
                .replace("\\n", "\n")
                .replace("\\\\", "\\"),
        )
    };
    let mut found = Words::new();
    let mut id = None;
    for line in file.lines() {
        if let Some(text) = quoted(line, "msgid ") {
            id = Some(text);
        } else if let (Some(text), Some(id)) = (quoted(line, "msgstr "), id.take()) {
            found.insert(id, text);
        }
    }
    found
}

/// `text` in the chosen language; as it is if there is no translation.
pub fn t(text: &str) -> &str {
    static WORDS: [OnceLock<Words>; FILES.len()] = [const { OnceLock::new() }; FILES.len()];
    let chosen = CHOSEN.load(Ordering::Relaxed);
    if chosen == 0 {
        return text;
    }
    let words = WORDS[chosen].get_or_init(|| words(FILES[chosen].1));
    words.get(text).map_or(text, String::as_str)
}

/// The name of the system, for texts: Windows, or that of the distribution, such as Ubuntu.
pub fn platform() -> &'static str {
    static NAME: OnceLock<String> = OnceLock::new();
    NAME.get_or_init(|| {
        if cfg!(windows) {
            return "Windows".into();
        }
        let release = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
        let name = release.lines().find_map(|l| l.strip_prefix("NAME="));
        let name = name.map(|n| n.trim_matches('"').trim_end_matches(" GNU/Linux"));
        name.filter(|n| !n.is_empty()).unwrap_or("Linux").into()
    })
}

/// Some things have another name on Linux, or are found elsewhere. Takes translated texts.
pub fn here<'a>(windows: &'a str, linux: &'a str) -> &'a str {
    if cfg!(windows) { windows } else { linux }
}

/// Like `format!` in the chosen language: `say!("Dari {name}", name = who)`.
#[macro_export]
macro_rules! say {
    ($text:literal $(, $name:ident $(= $value:expr)?)* $(,)?) => {{
        let text = $crate::lang::t($text).to_string();
        $(let text = text.replace(
            concat!("{", stringify!($name), "}"),
            &$crate::say!(@value $name $(, $value)?).to_string(),
        );)*
        text
    }};
    (@value $name:ident) => { $name };
    (@value $name:ident, $value:expr) => { $value };
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use std::path::Path;

    fn sources(folder: &Path, end: &str, out: &mut Vec<String>) {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                sources(&path, end, out);
            } else if path.extension().is_some_and(|e| e == end) && !path.ends_with("tests.rs") {
                let text = std::fs::read_to_string(&path).unwrap().replace('\r', "");
                out.push(text.split("mod tests {").next().unwrap().into());
            }
        }
    }

    /// The texts that stand right after `call`.
    fn after(source: &str, call: &str, out: &mut BTreeSet<String>) {
        for (at, _) in source.match_indices(call) {
            let own_word = !source[..at].ends_with(|c: char| c.is_alphanumeric() || c == '_');
            let rest = source[at + call.len()..].trim_start();
            let Some(rest) = rest.strip_prefix('"').filter(|_| own_word) else {
                continue;
            };
            let text = rest.split('"').next().unwrap();
            out.insert(text.replace("\\n", "\n").replace("\\\\", "\\"));
        }
    }

    #[test]
    fn every_text_is_translated_with_the_same_blanks() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let (mut slint, mut rust, mut texts) = (vec![], vec![], BTreeSet::new());
        sources(&root.join("ui"), "slint", &mut slint);
        sources(&root.join("src"), "rs", &mut rust);
        for source in &slint {
            after(source, "@tr(", &mut texts);
        }
        for source in rust.iter().filter(|s| !s.contains("macro_rules! say")) {
            for call in ["say!(", "t(", "error(", "Problem(", "shelf("] {
                after(source, call, &mut texts);
            }
        }
        assert!(texts.len() > 400, "{}", texts.len());
        let own = crate::look::PRESETS.map(|p| p.0);
        let spoken = crate::ai::LANGUAGES.map(|l| l.0);
        let names = own.iter().chain(&spoken).chain(&crate::view::MONTHS);
        let names = names.chain(&crate::view::WEEKDAYS);
        texts.extend(names.map(|s| s.to_string()));
        let blanks = |s: &str| -> BTreeSet<String> {
            let parts = s.split('{').skip(1);
            parts.map(|p| p.split('}').next().unwrap().into()).collect()
        };
        for (language, file) in &FILES[1..] {
            let words = words(file);
            let missing: Vec<_> = texts.iter().filter(|t| !words.contains_key(*t)).collect();
            assert!(missing.is_empty(), "{language}: {missing:#?}");
            let unused: Vec<_> = words
                .keys()
                .filter(|w| !w.is_empty() && !texts.contains(*w))
                .collect();
            assert!(unused.is_empty(), "{language} no longer needs {unused:#?}");
            for (from, to) in &words {
                assert_eq!(blanks(from), blanks(to), "{language}: {from}");
                assert!(!to.is_empty() || from.is_empty(), "{language}: {from}");
                let edge = |s: &str| (s.starts_with(' '), s.ends_with(' '));
                assert_eq!(edge(from), edge(to), "{language}: {from}");
            }
        }
    }

    #[test]
    fn a_missed_video_call_is_known_in_every_language() {
        for (code, file) in &FILES[1..] {
            let words = words(file);
            for (call, video) in [
                ("Panggilan video tak terjawab", true),
                ("Panggilan suara tak terjawab", false),
                ("Panggilan tak terjawab", false),
            ] {
                assert_eq!(
                    crate::view::tells_of_video(&words[call]),
                    video,
                    "{code}: {call}"
                );
            }
        }
    }

    #[test]
    fn blanks_are_filled() {
        let name = "Rani";
        assert_eq!(crate::say!("{name} mengetik…", name), "Rani mengetik…");
        assert_eq!(crate::say!("Polling: {text}", text = 1 + 1), "Polling: 2");
    }
}
