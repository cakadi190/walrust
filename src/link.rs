//! Links that the desktop hands to Walrust, such as `whatsapp://send?phone=62812…`, and
//! telling the desktop that Walrust takes them.

/// What a link asks for.
#[derive(Debug, PartialEq)]
pub enum Link {
    /// A chat with a number, and what to write there for the user to send.
    Chat { number: String, text: String },
    /// An invitation to a group or a channel, as its web address. The user confirms it.
    Invite(String),
    /// A link to a call.
    Call(String),
}

/// Whether the word is a link this program was started with.
fn is_link(word: &str) -> bool {
    const STARTS: [&str; 6] = [
        "whatsapp:",
        "https://wa.me/",
        "https://api.whatsapp.com/",
        "https://chat.whatsapp.com/",
        "https://call.whatsapp.com/",
        "https://whatsapp.com/channel/",
    ];
    STARTS.iter().any(|s| word.starts_with(s))
}

/// The link among the words the program was started with. The desktop puts it first;
/// what follows a link there is not to be obeyed, as anybody can write a link.
pub fn told(mut words: impl Iterator<Item = String>) -> Option<String> {
    words.next().filter(|w| is_link(w))
}

/// Nothing for a link that only asks to show Walrust, or that is not understood.
pub fn parse(link: &str) -> Option<Link> {
    let link = link.trim();
    let rest = match link.strip_prefix("whatsapp:") {
        Some(rest) => rest.trim_start_matches('/'),
        None => link.strip_prefix("https://")?,
    };
    let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
    let path = path.split('#').next().unwrap_or_default();
    let path = path.trim_end_matches('/');
    let value = |name: &str| {
        let mut pairs = query.split('&').filter_map(|p| p.split_once('='));
        pairs.find(|p| p.0 == name).map(|p| decoded(p.1))
    };
    let chat = |number: &str| {
        let number: String = number.chars().filter(char::is_ascii_digit).collect();
        let number = number.trim_start_matches('0');
        (8..=15).contains(&number.len()).then(|| Link::Chat {
            number: number.into(),
            text: value("text").unwrap_or_default(),
        })
    };
    let code = |code: &str| {
        let plain = |c: char| c.is_ascii_alphanumeric() || "-_".contains(c);
        (!code.is_empty() && code.len() <= 64 && code.chars().all(plain)).then(|| code.to_string())
    };
    let group = |c: &str| {
        Some(Link::Invite(format!(
            "https://chat.whatsapp.com/{}",
            code(c)?
        )))
    };
    let channel = |c: &str| {
        Some(Link::Invite(format!(
            "https://whatsapp.com/channel/{}",
            code(c)?
        )))
    };
    if let Some(c) = path.strip_prefix("chat.whatsapp.com/") {
        group(c)
    } else if let Some(c) = path.strip_prefix("whatsapp.com/channel/") {
        channel(c)
    } else if path.starts_with("call.whatsapp.com/") {
        crate::view::call_link(link).map(|(url, _)| Link::Call(url))
    } else if let Some(number) = path.strip_prefix("wa.me/") {
        number
            .starts_with(|c: char| c.is_ascii_digit() || c == '+')
            .then(|| chat(number))?
    } else {
        match path {
            "send" | "api.whatsapp.com/send" => chat(&value("phone")?),
            "chat" => group(&value("code")?),
            _ => channel(path.strip_prefix("channel/")?),
        }
    }
}

/// `%41` and `+` as the characters they stand for.
fn decoded(value: &str) -> String {
    let mut bytes = value.bytes();
    let mut out = Vec::with_capacity(value.len());
    let hex = |b: u8| char::from(b).to_digit(16);
    while let Some(b) = bytes.next() {
        match b {
            b'+' => out.push(b' '),
            b'%' => {
                let mut ahead = bytes.clone();
                match (ahead.next().and_then(hex), ahead.next().and_then(hex)) {
                    (Some(high), Some(low)) => {
                        out.push((high * 16 + low) as u8);
                        bytes = ahead;
                    }
                    _ => out.push(b'%'),
                }
            }
            b => out.push(b),
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Tells Windows that Walrust takes `whatsapp:` links. Done at every start, as the program
/// may have been moved. Another program that has them keeps them: Windows then lets the
/// user choose under "Default apps".
#[cfg(windows)]
pub fn register() -> Result<(), Box<dyn std::error::Error>> {
    use windows_registry::CURRENT_USER;

    let exe = std::env::current_exe()?;
    let command = format!("\"{}\" \"%1\"", exe.display());
    let handler = |name: &str| -> Result<(), Box<dyn std::error::Error>> {
        let key = CURRENT_USER.create(format!(r"Software\Classes\{name}"))?;
        key.set_string("", "URL:WhatsApp")?;
        key.set_string("URL Protocol", "")?;
        key.create(r"shell\open\command")?
            .set_string("", &command)?;
        Ok(())
    };
    handler("Walrust.Link")?;
    let taken = CURRENT_USER
        .open(r"Software\Classes\whatsapp\shell\open\command")
        .and_then(|k| k.get_string(""))
        .is_ok_and(|c| !c.to_lowercase().contains("walrust"));
    if !taken {
        handler("whatsapp")?;
    }
    let about = CURRENT_USER.create(r"Software\Walrust\Capabilities")?;
    about.set_string("ApplicationName", "Walrust")?;
    about.set_string("ApplicationDescription", "Unofficial WhatsApp client")?;
    about
        .create("URLAssociations")?
        .set_string("whatsapp", "Walrust.Link")?;
    CURRENT_USER
        .create(r"Software\RegisteredApplications")?
        .set_string("Walrust", r"Software\Walrust\Capabilities")?;
    Ok(())
}

/// The packages bring a desktop file that names `whatsapp:` links. An AppImage is not
/// installed, so it writes its own.
#[cfg(target_os = "linux")]
pub fn register() -> Result<(), Box<dyn std::error::Error>> {
    use std::process::Command;
    const NAME: &str = "walrust-appimage.desktop";
    const SCHEME: &str = "x-scheme-handler/whatsapp";

    if std::env::var_os("APPIMAGE").is_none() {
        return Ok(());
    }
    let data = crate::tool::base("XDG_DATA_HOME", ".local/share").ok_or("HOME is not set")?;
    let folder = data.join("applications");
    let entry = folder.join(NAME);
    let program = crate::tool::program()?;
    let text = format!(
        "[Desktop Entry]\nType=Application\nName=Walrust\nIcon=walrust\nNoDisplay=true\n\
         Exec={} %u\nMimeType={SCHEME};\n",
        crate::autostart::quoted(&program.display().to_string())
    );
    if std::fs::read_to_string(&entry).is_ok_and(|old| old == text) {
        return Ok(());
    }
    std::fs::create_dir_all(&folder)?;
    std::fs::write(&entry, text)?;
    // Not every desktop has these; without them the links stay as they were.
    let _ = Command::new("update-desktop-database")
        .arg(&folder)
        .status();
    let chosen = Command::new("xdg-mime")
        .args(["query", "default", SCHEME])
        .output()?;
    if chosen.stdout.trim_ascii().is_empty() {
        Command::new("xdg-mime")
            .args(["default", NAME, SCHEME])
            .status()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chat(number: &str, text: &str) -> Option<Link> {
        Some(Link::Chat {
            number: number.into(),
            text: text.into(),
        })
    }

    #[test]
    fn a_number_and_its_text() {
        for link in [
            "whatsapp://send?phone=6281234567890&text=Halo+kak%21",
            "whatsapp://send/?phone=%2B6281234567890&text=Halo%20kak!&type=phone_number",
            "https://wa.me/6281234567890?text=Halo%20kak%21",
            "https://api.whatsapp.com/send?phone=6281234567890&text=Halo+kak!",
        ] {
            assert_eq!(parse(link), chat("6281234567890", "Halo kak!"), "{link}");
        }
    }

    #[test]
    fn invitations_and_calls() {
        let group = Some(Link::Invite("https://chat.whatsapp.com/AbC123".into()));
        assert_eq!(parse("whatsapp://chat?code=AbC123"), group);
        assert_eq!(parse("https://chat.whatsapp.com/AbC123"), group);
        let channel = Some(Link::Invite("https://whatsapp.com/channel/XyZ".into()));
        assert_eq!(parse("whatsapp://channel/XyZ"), channel);
        assert!(matches!(
            parse("https://call.whatsapp.com/video/abc"),
            Some(Link::Call(_))
        ));
    }

    #[test]
    fn what_is_not_understood_does_nothing() {
        for link in [
            "whatsapp://",
            "whatsapp://send?text=hai",
            "whatsapp://send?phone=12",
            "whatsapp://chat?code=a%2Fb",
            "https://example.com/send?phone=6281234567890",
            "%",
        ] {
            assert_eq!(parse(link), None, "{link}");
        }
    }

    #[test]
    fn only_the_first_word_is_a_link() {
        let words = |w: &[&str]| told(w.iter().map(|w| w.to_string()));
        assert_eq!(words(&["whatsapp://x"]).as_deref(), Some("whatsapp://x"));
        assert_eq!(words(&["--demo", "whatsapp://x"]), None);
    }
}
