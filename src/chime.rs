//! Walrust's own sounds for a new message, a call and what was sent, made by
//! `assets/notify.py`. On Linux a file of the user's own takes the place of the first two.
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

static MESSAGE: &[u8] = include_bytes!("../assets/notify.wav");
static RING: &[u8] = include_bytes!("../assets/ring.wav");
static SENT: &[u8] = include_bytes!("../assets/sent.wav");

#[derive(Clone, Copy)]
enum Sound {
    Message,
    Ring,
    Sent,
}

impl Sound {
    fn bytes(self) -> &'static [u8] {
        match self {
            Sound::Message => MESSAGE,
            Sound::Ring => RING,
            Sound::Sent => SENT,
        }
    }
}

/// Silence for ffmpeg to lose instead of the end of the sound.
#[cfg(target_os = "linux")]
const LOST: &str = "apad=pad_dur=2.5";

/// Messages that come in together are told of once.
const APART: Duration = Duration::from_millis(1500);
/// A file and its words are sent at once.
const TOGETHER: Duration = Duration::from_millis(300);
/// A call that is never said to be over stops ringing after this.
#[cfg(target_os = "linux")]
const LONGEST_RING: Duration = Duration::from_secs(90);

/// Odd while a call rings; every start and every end counts it up.
static RINGS: AtomicU64 = AtomicU64::new(0);

fn ringing() -> bool {
    RINGS.load(Ordering::Acquire) % 2 == 1
}

/// Whether this is soon after the last one that `last` remembers.
fn soon(last: &Mutex<Option<Instant>>, apart: Duration) -> bool {
    let mut last = last.lock().unwrap_or_else(PoisonError::into_inner);
    if last.is_some_and(|at| at.elapsed() < apart) {
        return true;
    }
    *last = Some(Instant::now());
    false
}

/// Tells of a message, without waiting for it. Not into a call that rings.
pub fn play() {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    if !ringing() && !soon(&LAST, APART) {
        start(Sound::Message);
    }
}

/// Something of ours is on its way.
pub fn sent() {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    if !ringing() && !soon(&LAST, TOGETHER) {
        start(Sound::Sent);
    }
}

/// Rings over and over while `on`. Saying the same again changes nothing.
pub fn ring(on: bool) {
    // Odd is ringing, so only a change counts it up.
    let before = RINGS.load(Ordering::Acquire);
    let next = before + 1;
    if (before % 2 == 1) == on
        || RINGS
            .compare_exchange(before, next, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
    {
        return;
    }
    match on {
        true => start_ringing(next),
        false => stop_ringing(),
    }
}

#[cfg(windows)]
fn start(sound: Sound) {
    use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};
    use windows::core::PCWSTR;

    // SAFETY: with SND_MEMORY the pointer is to the bytes of a sound file, and these are
    // there for as long as the program runs.
    unsafe {
        let sound = PCWSTR(sound.bytes().as_ptr().cast());
        let _ = PlaySoundW(sound, None, SND_MEMORY | SND_ASYNC | SND_NODEFAULT);
    }
}

#[cfg(windows)]
fn start_ringing(_: u64) {
    use windows::Win32::Media::Audio::{
        PlaySoundW, SND_ASYNC, SND_LOOP, SND_MEMORY, SND_NODEFAULT,
    };
    use windows::core::PCWSTR;

    // SAFETY: as in `start`.
    unsafe {
        let sound = PCWSTR(Sound::Ring.bytes().as_ptr().cast());
        let flags = SND_MEMORY | SND_ASYNC | SND_LOOP | SND_NODEFAULT;
        let _ = PlaySoundW(sound, None, flags);
    }
}

#[cfg(windows)]
fn stop_ringing() {
    use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC};
    use windows::core::PCWSTR;

    // SAFETY: without a sound it only ends the one that plays.
    unsafe {
        let _ = PlaySoundW(PCWSTR::null(), None, SND_ASYNC);
    }
}

#[cfg(target_os = "linux")]
fn start(sound: Sound) {
    let _ = std::thread::Builder::new()
        .name("chime".into())
        .spawn(move || {
            // Without ffmpeg or a sound server there is only the notification.
            let _ = through_ffmpeg(sound, None);
        });
}

#[cfg(target_os = "linux")]
fn start_ringing(turn: u64) {
    let _ = std::thread::Builder::new()
        .name("ring".into())
        .spawn(move || {
            let begun = Instant::now();
            let on = || RINGS.load(Ordering::Acquire) == turn && begun.elapsed() < LONGEST_RING;
            // One time after the other, so that nothing goes on for long if Walrust ends.
            while on() {
                if through_ffmpeg(Sound::Ring, Some(&on)).is_err() {
                    return;
                }
            }
        });
}

/// The thread that rings sees it by itself.
#[cfg(target_os = "linux")]
fn stop_ringing() {}

/// Ends early once `wanted` says no.
#[cfg(target_os = "linux")]
fn through_ffmpeg(sound: Sound, wanted: Option<&dyn Fn() -> bool>) -> std::io::Result<()> {
    use std::io::{Error, Write};

    // Do not disturb keeps this quiet too.
    if crate::tool::do_not_disturb() {
        return Err(Error::other("do not disturb"));
    }
    let mut command = crate::tool::ffmpeg();
    command
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null());
    let own = match sound {
        Sound::Message => own_sound("notification"),
        Sound::Ring => own_sound("ringtone"),
        Sound::Sent => None,
    };
    // At the pace it is heard, with silence behind it: ffmpeg ends without waiting for the
    // sound server, and what it handed over last is thrown away. Without this a short sound
    // is not heard at all.
    command.arg("-re");
    match &own {
        Some(file) => command.arg("-i").arg(file),
        None => command.args(["-f", "wav", "-i", "pipe:0"]),
    };
    command.args(["-af", LOST]);
    command.args(["-f", "pulse"]);
    command.args(["-name", "Walrust", "Walrust"]);
    let mut child = command.spawn()?;
    // On its own thread: the pipe holds less than the ringing, and stopping must not wait.
    if let Some(mut input) = child.stdin.take()
        && own.is_none()
    {
        std::thread::spawn(move || input.write_all(sound.bytes()));
    }
    let Some(wanted) = wanted else {
        child.wait()?;
        return Ok(());
    };
    loop {
        if let Some(status) = child.try_wait()? {
            return match status.success() {
                true => Ok(()),
                false => Err(Error::other("ffmpeg could not play")),
            };
        }
        if !wanted() {
            child.kill()?;
            child.wait()?;
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// `name` as `.ogg`, `.mp3`, `.m4a` or `.wav` in Walrust's data folder.
#[cfg(target_os = "linux")]
fn own_sound(name: &str) -> Option<std::path::PathBuf> {
    use std::path::PathBuf;

    let set = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from);
    let data = set
        .filter(|p| p.is_absolute())
        .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".local/share")))?;
    ["ogg", "mp3", "m4a", "wav"]
        .iter()
        .map(|kind| data.join("Walrust").join(format!("{name}.{kind}")))
        .find(|file| file.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Windows plays them from memory and takes only plain PCM.
    #[test]
    fn every_sound_is_a_plain_wave_file_with_something_to_hear() {
        for sound in [Sound::Message, Sound::Ring, Sound::Sent] {
            let bytes = sound.bytes();
            assert_eq!(
                (&bytes[..4], &bytes[8..16]),
                (&b"RIFF"[..], &b"WAVEfmt "[..])
            );
            // 1 is PCM, with 16 bits for each sample.
            assert_eq!((bytes[20], bytes[34]), (1, 16));
            assert_eq!(&bytes[36..40], b"data");
            let (samples, _) = bytes[44..].as_chunks::<2>();
            let loudest = samples
                .iter()
                .map(|s| i16::from_le_bytes(*s).unsigned_abs())
                .max();
            assert!(loudest > Some(8000), "{loudest:?}");
        }
    }
}
