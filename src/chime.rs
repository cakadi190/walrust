//! Walrust's own sound for a new message, made by `assets/notify.py`. On Linux a file of
//! the user's own takes its place.
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

static SOUND: &[u8] = include_bytes!("../assets/notify.wav");

/// Messages that come in together are told of once.
const APART: Duration = Duration::from_millis(1500);

/// Plays it without waiting for it.
pub fn play() {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
    if last.is_some_and(|at| at.elapsed() < APART) {
        return;
    }
    *last = Some(Instant::now());
    start();
}

#[cfg(windows)]
fn start() {
    use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};
    use windows::core::PCWSTR;

    // SAFETY: with SND_MEMORY the pointer is to the bytes of a sound file, and these are
    // there for as long as the program runs.
    unsafe {
        let sound = PCWSTR(SOUND.as_ptr().cast());
        let _ = PlaySoundW(sound, None, SND_MEMORY | SND_ASYNC | SND_NODEFAULT);
    }
}

#[cfg(target_os = "linux")]
fn start() {
    let _ = std::thread::Builder::new().name("chime".into()).spawn(|| {
        // Without ffmpeg or a sound server there is only the notification.
        let _ = through_ffmpeg();
    });
}

#[cfg(target_os = "linux")]
fn through_ffmpeg() -> std::io::Result<()> {
    use std::io::Write;

    // Do not disturb keeps this quiet too.
    if crate::tool::do_not_disturb() {
        return Ok(());
    }
    let mut command = crate::tool::ffmpeg();
    command
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null());
    let own = own_sound();
    match &own {
        Some(file) => command.arg("-i").arg(file),
        None => command.args(["-f", "wav", "-i", "pipe:0"]),
    };
    command.args(["-f", "pulse"]);
    command.args(["-name", "Walrust", "Walrust"]);
    let mut child = command.spawn()?;
    if let Some(mut input) = child.stdin.take()
        && own.is_none()
    {
        input.write_all(SOUND)?;
    }
    child.wait()?;
    Ok(())
}

/// `notification.ogg`, `.mp3`, `.m4a` or `.wav` in Walrust's data folder.
#[cfg(target_os = "linux")]
fn own_sound() -> Option<std::path::PathBuf> {
    use std::path::PathBuf;

    let set = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from);
    let data = set
        .filter(|p| p.is_absolute())
        .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".local/share")))?;
    ["ogg", "mp3", "m4a", "wav"]
        .iter()
        .map(|kind| data.join("Walrust").join(format!("notification.{kind}")))
        .find(|file| file.is_file())
}
