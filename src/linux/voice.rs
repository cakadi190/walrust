//! Sound on Linux: ffmpeg reads and decodes, and speaks to PulseAudio or PipeWire.
use super::{Echo, PIECE, RATE, encode};
use crate::film::{Latest, fitting, within};
use crate::model::{Picture, Voice};
use crate::tool;
use std::io::{self, BufReader, Read, Write};
use std::os::fd::AsRawFd;
use std::path::Path;
use std::process::{Child, ChildStdin, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use whatsapp_rust::async_channel::Receiver;

/// Hands what the microphone hears to `heard`, `part` samples at a time, until that
/// returns false or `stop` is set.
pub fn listen(
    mic: i32,
    part: usize,
    stop: &AtomicBool,
    started: &std::sync::mpsc::Sender<bool>,
    mut heard: impl FnMut(&[i16]) -> bool,
) {
    let mut command = tool::ffmpeg();
    // Small fragments, so that little is lost at the end.
    // Without these ffmpeg holds sound back to look at it first, and it comes in late.
    command.args([
        "-fflags",
        "nobuffer",
        "-probesize",
        "32",
        "-analyzeduration",
        "0",
    ]);
    command.args(["-f", "pulse", "-fragment_size", "640"]);
    command.args(["-sample_rate", &RATE.to_string(), "-channels", "1", "-i"]);
    command.arg(crate::devices::microphone(mic));
    command.args(["-ac", "1", "-ar", &RATE.to_string()]);
    command.args(["-f", "s16le", "-flush_packets", "1", "pipe:1"]);
    let mut child = command.spawn().ok();
    let out = child.as_mut().and_then(|c| c.stdout.take());
    let mut bytes = vec![0; part * 2];
    // It runs only once something was heard: without a microphone it ends at once.
    let mut out = out.and_then(|mut out| out.read_exact(&mut bytes).ok().map(|()| out));
    let _ = started.send(out.is_some());
    while let Some(from) = &mut out {
        if !heard(&samples(&bytes))
            || stop.load(Ordering::Relaxed)
            || from.read_exact(&mut bytes).is_err()
        {
            out = None;
        }
    }
    if let Some(child) = child {
        tool::end(child);
    }
}

fn samples(bytes: &[u8]) -> Vec<i16> {
    let pairs = bytes.as_chunks::<2>().0.iter();
    pairs.map(|p| i16::from_le_bytes(*p)).collect()
}

/// A program that plays what is written to it.
fn speaker(device: &str, rate: u32, channels: u32) -> io::Result<(Child, ChildStdin)> {
    let mut command = tool::ffmpeg();
    command.stdin(Stdio::piped()).stdout(Stdio::null());
    command.args([
        "-fflags",
        "nobuffer",
        "-probesize",
        "32",
        "-analyzeduration",
        "0",
    ]);
    command.args(["-f", "s16le", "-ar", &rate.to_string()]);
    command.args(["-ch_layout", if channels == 1 { "mono" } else { "stereo" }]);
    command.args(["-i", "pipe:0", "-f", "pulse", "-buffer_duration", "100"]);
    command.args(["-name", "Walrust"]);
    if device != "default" {
        command.args(["-device", device]);
    }
    command.arg("Walrust");
    let mut child = command.spawn()?;
    let input = child
        .stdin
        .take()
        .ok_or_else(|| io::Error::other("no pipe"))?;
    Ok((child, input))
}

/// Room in the pipe to the speaker of a call: a quarter of a second. Linux gives two
/// seconds, which a speaker that is a little slow fills in a long call, and the voice then
/// comes later and later. With little room the pieces wait in the channel, which drops them.
const WAITING: i32 = 8192;

fn narrow(pipe: &ChildStdin) {
    unsafe extern "C" {
        fn fcntl(fd: std::ffi::c_int, command: std::ffi::c_int, ...) -> std::ffi::c_int;
    }
    const F_SETPIPE_SZ: std::ffi::c_int = 1031;
    // SAFETY: it takes a number for a pipe that stays open through the call. Where it is
    // refused the pipe stays as large as it was.
    unsafe {
        fcntl(pipe.as_raw_fd(), F_SETPIPE_SZ, WAITING);
    }
}

/// Silence put ahead of the sound of a call.
const CUSHION_MS: usize = 80;

/// Plays what comes in until the channel is closed or `stop` is set.
pub fn speak(
    chosen: i32,
    pieces: &Receiver<Vec<i16>>,
    stop: &AtomicBool,
    started: &std::sync::mpsc::Sender<bool>,
    echo: &Echo,
) {
    let speaker = speaker(&crate::devices::speaker(chosen), RATE, 1);
    let _ = started.send(speaker.is_ok());
    let Ok((child, mut input)) = speaker else {
        return;
    };
    narrow(&input);
    // The other side comes in pieces of 20 ms, as the network lets them through. With
    // nothing in hand every late one is heard as a gap, and the voice turns into a robot's.
    let cushion = vec![0u8; RATE as usize / 1000 * CUSHION_MS * 2];
    let mut last: Option<Instant> = None;
    while let Ok(piece) = pieces.recv_blocking() {
        // At the start, and again after the sound had run out.
        let ran_out = last.is_none_or(|at| at.elapsed() > Duration::from_millis(CUSHION_MS as u64));
        if ran_out && input.write_all(&cushion).is_err() {
            break;
        }
        last = Some(Instant::now());
        echo.played(&piece);
        let length = piece.len().min(PIECE);
        let bytes: Vec<u8> = piece[..length]
            .iter()
            .flat_map(|s| s.to_le_bytes())
            .collect();
        if stop.load(Ordering::Relaxed) || input.write_all(&bytes).is_err() {
            break;
        }
    }
    tool::end(child);
}

/// The first `seconds` of the sound in any file ffmpeg can read, films too.
pub fn convert(path: &Path, seconds: u32) -> Option<Voice> {
    let mut command = tool::ffmpeg();
    command.args(["-t", &seconds.to_string()]);
    tool::input(&mut command, path, 0.).ok()?;
    command.args(["-vn", "-ac", "1", "-ar", &RATE.to_string()]);
    command.args(["-f", "s16le", "pipe:1"]);
    let samples = samples(&tool::output(command).ok()?);
    (samples.len() >= RATE as usize / 10).then(|| encode(&samples))
}

/// How many seconds a sound file lasts, as far as ffmpeg knows.
pub fn length(path: &Path) -> Option<u32> {
    let info = tool::probe(path).ok()?;
    Some(crate::video::seconds_of(&info)? as u32)
}

/// Of what is played.
const OUT_RATE: u32 = 48_000;
/// 20 ms of both sides, in bytes.
const BLOCK: usize = OUT_RATE as usize / 50 * 4;
/// How far sound is written ahead of the clock.
const AHEAD: f64 = 0.2;
/// Pictures per second of a film.
const PICTURES: f64 = 25.;

struct State {
    /// Where the clock stood when it was last set, in seconds of the file.
    at: f64,
    /// Since when it runs; `None` while it stands.
    since: Option<Instant>,
    paused: bool,
    speed: f64,
    volume: f64,
    total: f64,
    /// Counts the jumps: what was started before the last one is thrown away.
    run: u64,
}

impl State {
    fn position(&self) -> f64 {
        let ran = self.since.map_or(0., |s| s.elapsed().as_secs_f64());
        (self.at + ran * self.speed).min(self.total)
    }

    /// Stops the clock where it is, to be started again by the sound.
    fn jump(&mut self, to: f64) {
        self.at = to.clamp(0., self.total);
        self.since = None;
        self.run += 1;
    }
}

struct Shared {
    state: Mutex<State>,
    closed: AtomicBool,
    failed: AtomicBool,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn closed(&self) -> bool {
        self.closed.load(Ordering::Relaxed)
    }

    /// Whether what was started for `run` is still wanted.
    fn wants(&self, run: u64) -> bool {
        !self.closed() && self.state().run == run
    }
}

/// Plays one sound, and the pictures of a film with it.
pub struct Player {
    shared: Arc<Shared>,
}

impl Player {
    pub fn play(path: &Path, speed: f64) -> io::Result<Self> {
        let info = tool::probe(path)?;
        Self::start(path, &info, speed)
    }

    /// Also with pictures: `tell` is called when there is one after the last was taken.
    pub fn film(path: &Path, latest: Latest, tell: impl Fn() + Send + 'static) -> io::Result<Self> {
        let info = tool::probe(path)?;
        let film = crate::video::film_of(&info).ok_or_else(|| io::Error::other("no video"))?;
        let natural = crate::video::size_of(film);
        let player = Self::start(path, &info, 1.)?;
        let (shared, path) = (player.shared.clone(), path.to_owned());
        std::thread::Builder::new()
            .name("film".into())
            .spawn(move || pictures(&shared, &path, natural, &latest, &tell))?;
        Ok(player)
    }

    fn start(path: &Path, info: &serde_json::Value, speed: f64) -> io::Result<Self> {
        let total = crate::video::seconds_of(info).filter(|t| *t > 0.);
        let total = total.ok_or_else(|| io::Error::other("no length"))?;
        let streams = info["streams"].as_array();
        let audible = streams.is_some_and(|s| s.iter().any(|s| s["codec_type"] == "audio"));
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                at: 0.,
                since: None,
                paused: false,
                speed,
                volume: 1.,
                total,
                run: 0,
            }),
            closed: AtomicBool::new(false),
            failed: AtomicBool::new(false),
        });
        let (own, path) = (shared.clone(), path.to_owned());
        std::thread::Builder::new()
            .name("player".into())
            .spawn(move || sound(&own, &path, audible))?;
        Ok(Self { shared })
    }

    pub fn set_speed(&self, speed: f64) -> io::Result<()> {
        let mut state = self.shared.state();
        if state.speed != speed {
            let at = state.position();
            state.jump(at);
            state.speed = speed;
        }
        Ok(())
    }

    pub fn set_volume(&self, volume: f64) -> io::Result<()> {
        self.shared.state().volume = volume.clamp(0., 1.);
        Ok(())
    }

    pub fn toggle(&self) -> io::Result<()> {
        let held = !self.paused();
        self.hold(held)
    }

    pub fn hold(&self, held: bool) -> io::Result<()> {
        let mut state = self.shared.state();
        if state.paused != held {
            let at = state.position();
            state.jump(at);
            state.paused = held;
        }
        Ok(())
    }

    pub fn paused(&self) -> bool {
        self.shared.state().paused
    }

    pub fn failed(&self) -> bool {
        self.shared.failed.load(Ordering::Relaxed)
    }

    pub fn ended(&self) -> bool {
        let state = self.shared.state();
        state.position() >= state.total
    }

    /// Tells how far it is, also to those that do not have the player.
    pub fn clock(&self) -> Option<Clock> {
        Some(Clock(self.shared.clone()))
    }

    /// Seconds played, and in total.
    pub fn progress(&self) -> (f64, f64) {
        let state = self.shared.state();
        (state.position(), state.total)
    }

    pub fn seek(&self, seconds: f64) -> io::Result<()> {
        self.shared.state().jump(seconds);
        Ok(())
    }
}

pub struct Clock(Arc<Shared>);

impl Clock {
    /// Zero until something is heard.
    pub fn position(&self) -> Duration {
        Duration::from_secs_f64(self.0.state().position().max(0.))
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.shared.closed.store(true, Ordering::Relaxed);
    }
}

/// Plays the sound from wherever the last jump went, and lets the clock run with it.
fn sound(shared: &Shared, path: &Path, audible: bool) {
    let mut played = None;
    while !shared.closed() {
        let (run, from, speed, paused) = {
            let s = shared.state();
            (s.run, s.position(), s.speed, s.paused)
        };
        if paused || played == Some(run) {
            std::thread::sleep(Duration::from_millis(20));
            continue;
        }
        played = Some(run);
        if audible && stretch(shared, path, run, from, speed).is_err() {
            shared.failed.store(true, Ordering::Relaxed);
        }
        // A file without sound, or one whose sound is shorter than its pictures.
        let mut state = shared.state();
        if state.run == run && state.since.is_none() {
            state.since = Some(Instant::now());
        }
    }
}

/// One stretch of sound without jumps.
fn stretch(shared: &Shared, path: &Path, run: u64, from: f64, speed: f64) -> io::Result<()> {
    let mut command = tool::ffmpeg();
    tool::input(&mut command, path, from)?;
    command.args(["-vn", "-af", &format!("atempo={}", speed.clamp(0.5, 4.))]);
    command.args(["-ac", "2", "-ar", &OUT_RATE.to_string()]);
    command.args(["-f", "s16le", "pipe:1"]);
    let mut decoder = command.spawn()?;
    let mut decoded = decoder
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("no pipe"))?;
    let mut output: Option<(Child, ChildStdin)> = None;
    let mut block = vec![0; BLOCK];
    // Seconds of the file that were handed to the speaker.
    let mut written = from;
    let played = loop {
        if !shared.wants(run) {
            break Ok(());
        }
        let (position, volume) = {
            let s = shared.state();
            (s.position(), s.volume)
        };
        if written > position + AHEAD * speed {
            std::thread::sleep(Duration::from_millis(5));
            continue;
        }
        if decoded.read_exact(&mut block).is_err() {
            break Ok(());
        }
        let quieter = samples(&block)
            .into_iter()
            .flat_map(|s| ((f64::from(s) * volume) as i16).to_le_bytes())
            .collect::<Vec<u8>>();
        if output.is_none() {
            match speaker("default", OUT_RATE, 2) {
                Ok(started) => output = Some(started),
                Err(e) => break Err(e),
            }
            let mut state = shared.state();
            if state.run == run {
                state.since = Some(Instant::now());
            }
        }
        if let Some((_, to)) = &mut output
            && let Err(e) = to.write_all(&quieter)
        {
            break Err(e);
        }
        written += 0.02 * speed;
    };
    tool::end(decoder);
    if let Some((mut child, to)) = output {
        // What is left is still heard, unless somebody jumped away.
        drop(to);
        while shared.wants(run) && matches!(child.try_wait(), Ok(None)) {
            std::thread::sleep(Duration::from_millis(10));
        }
        tool::end(child);
    }
    played
}

/// Hands over the picture that belongs to the clock.
fn pictures(shared: &Shared, path: &Path, natural: (u32, u32), latest: &Latest, tell: &impl Fn()) {
    while !shared.closed() {
        let (run, from, size) = {
            let room = latest.room();
            let s = shared.state();
            let size = room.map_or_else(
                || fitting(natural.0, natural.1),
                |room| within(natural, room),
            );
            (s.run, s.position(), size)
        };
        let shown = show_from(shared, path, run, from, size, latest, tell);
        if shown.is_err() {
            shared.failed.store(true, Ordering::Relaxed);
            return;
        }
        while shared.wants(run) {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

fn show_from(
    shared: &Shared,
    path: &Path,
    run: u64,
    from: f64,
    size: (u32, u32),
    latest: &Latest,
    tell: &impl Fn(),
) -> io::Result<()> {
    let mut command = tool::ffmpeg();
    tool::input(&mut command, path, from)?;
    let filters = format!("fps={PICTURES},scale={}:{}", size.0, size.1);
    command.args(["-an", "-sn", "-vf", &filters]);
    command.args(["-f", "image2pipe", "-vcodec", "ppm", "pipe:1"]);
    let mut decoder = command.spawn()?;
    let decoded = decoder
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("no pipe"))?;
    let mut decoded = BufReader::new(decoded);
    let mut number = 0u32;
    'pictures: while let Some(image) = tool::ppm(&mut decoded) {
        let due = from + f64::from(number) / PICTURES;
        // The first is shown at once, also while paused.
        while number > 0 && shared.state().position() < due {
            if !shared.wants(run) {
                break 'pictures;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        if !shared.wants(run) {
            break;
        }
        let new = latest.put(Picture {
            row: 0,
            width: image.width(),
            height: image.height(),
            rgb: image.into_raw(),
            preview: false,
            full: true,
        });
        if new {
            tell();
        }
        number += 1;
    }
    tool::end(decoder);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_recording_can_be_read_back() {
        let tone: Vec<i16> = (0..RATE * 2)
            .map(|i| ((i as f32 * 0.17).sin() * 8000.) as i16)
            .collect();
        let path = std::env::temp_dir().join(format!("walrust tes ä {}.ogg", std::process::id()));
        std::fs::write(&path, encode(&tone).ogg).unwrap();
        // Without ffmpeg there is nothing to test.
        if tool::output(tool::quiet("ffmpeg")).is_err() && tool::probe(&path).is_err() {
            return eprintln!("no ffmpeg here");
        }
        assert_eq!(convert(&path, 60).map(|v| v.seconds), Some(2));
        assert_eq!(length(&path), Some(2));
        std::fs::remove_file(&path).unwrap();
    }

    /// Without sound, because the volume is 0.
    #[test]
    #[ignore = "needs a sound server"]
    fn a_film_plays_with_its_sound_and_pictures() {
        let film = std::env::temp_dir().join(format!("walrust-play-{}.mp4", std::process::id()));
        let mut make = tool::ffmpeg();
        make.args([
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=320x240:rate=25:duration=3",
        ]);
        make.args(["-f", "lavfi", "-i", "sine=duration=3", "-shortest"]);
        tool::output({
            make.arg(&film);
            make
        })
        .unwrap();
        let latest = Latest::default();
        let (out, told) = std::sync::mpsc::channel();
        let player = Player::film(&film, latest.clone(), move || {
            let _ = out.send(());
        })
        .unwrap();
        player.set_volume(0.).unwrap();
        for _ in 0..10 {
            told.recv_timeout(Duration::from_secs(10))
                .expect("a picture");
            assert_eq!(latest.take().map(|p| p.width), Some(320));
        }
        let (at, total) = player.progress();
        assert!((2.9..3.2).contains(&total) && at > 0.2, "{at} of {total}");
        player.toggle().unwrap();
        let held = player.progress().0;
        std::thread::sleep(Duration::from_millis(300));
        assert!(player.paused() && player.progress().0 == held);
        player.seek(2.5).unwrap();
        player.set_speed(2.).unwrap();
        player.toggle().unwrap();
        std::thread::sleep(Duration::from_millis(1500));
        assert!(
            player.ended() && !player.failed(),
            "{:?}",
            player.progress()
        );
        drop(player);
        std::fs::remove_file(&film).unwrap();
    }
}
