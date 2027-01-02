//! Starting when the desktop starts, for this user only, as XDG says.
use std::path::PathBuf;

/// Start in the tray, without a window.
pub const HIDDEN: &str = "--hidden";

fn entry() -> Option<PathBuf> {
    let config = crate::tool::base("XDG_CONFIG_HOME", ".config")?;
    Some(config.join("autostart/walrust.desktop"))
}

pub fn is_on() -> bool {
    entry().is_some_and(|e| e.is_file())
}

pub fn set(on: bool) -> Result<(), Box<dyn std::error::Error>> {
    let entry = entry().ok_or("HOME is not set")?;
    if !on {
        return match std::fs::remove_file(entry) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        };
    }
    let program = crate::tool::program()?;
    let text = format!(
        "[Desktop Entry]\nType=Application\nName=Walrust\nIcon=walrust\nExec={} {HIDDEN}\n",
        quoted(&program.display().to_string())
    );
    if let Some(folder) = entry.parent() {
        std::fs::create_dir_all(folder)?;
    }
    Ok(std::fs::write(entry, text)?)
}

/// One argument of `Exec`: quoted, with the characters escaped that keep their meaning
/// inside quotes, and once more as every value of a desktop file.
pub(crate) fn quoted(argument: &str) -> String {
    let mut inner = String::new();
    for c in argument.chars() {
        match c {
            '"' | '`' | '$' => inner.extend(['\\', '\\', c]),
            '\\' => inner.push_str(r"\\\\"),
            '%' => inner.push_str("%%"),
            c => inner.push(c),
        }
    }
    format!("\"{inner}\"")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_stays_one_argument() {
        assert_eq!(quoted("/opt/a b/walrust"), "\"/opt/a b/walrust\"");
        assert_eq!(quoted("/a$b%c"), r#""/a\\$b%%c""#);
    }
}
