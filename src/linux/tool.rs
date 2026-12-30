//! What Linux does with other programs: ffmpeg for sound and video, and the folders of the
//! desktop.
use image::RgbImage;
use std::io::{self, BufRead, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

/// Files come from strangers. ffmpeg may only read the file it is given, and only as
/// what it claims to be: a playlist in disguise could otherwise read other files or
/// fetch from the network.
const FORMATS: &str = "mov,matroska,webm,ogg,mp3,wav,aac,flac,amr,avi,gif,mpegts,asf";

/// A program that reads nothing from us and says nothing on the terminal.
pub fn quiet(program: &str) -> Command {
    let mut command = Command::new(program);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    command
}

pub fn ffmpeg() -> Command {
    let mut command = quiet("ffmpeg");
    command.args(["-hide_banner", "-loglevel", "error", "-nostdin"]);
    command
}

/// `-i` for a file somebody else made, from `from` seconds on.
pub fn input(command: &mut Command, path: &Path, from: f64) -> io::Result<()> {
    command.args(["-protocol_whitelist", "file,pipe"]);
    command.args(["-format_whitelist", FORMATS]);
    if from > 0. {
        command.args(["-ss", &format!("{from:.3}")]);
    }
    let mut named = std::ffi::OsString::from("file:");
    named.push(std::path::absolute(path)?);
    command.arg("-i").arg(named);
    Ok(())
}

/// What ffprobe knows about a file.
pub fn probe(path: &Path) -> io::Result<serde_json::Value> {
    let mut command = quiet("ffprobe");
    command.args(["-v", "error", "-of", "json"]);
    command.args(["-show_format", "-show_streams"]);
    input(&mut command, path, 0.)?;
    let done = command.output()?;
    if !done.status.success() {
        return Err(io::Error::other("ffprobe cannot read the file"));
    }
    Ok(serde_json::from_slice(&done.stdout)?)
}

/// Everything a program writes, if it ends well.
pub fn output(mut command: Command) -> io::Result<Vec<u8>> {
    let done = command.output()?;
    match done.status.success() {
        true => Ok(done.stdout),
        false => Err(io::Error::other("the program failed")),
    }
}

/// Ends a child and collects it.
pub fn end(mut child: Child) {
    let _ = child.kill();
    let _ = child.wait();
}

/// The next picture of a stream of PPM files, which say their own size.
pub fn ppm(from: &mut impl BufRead) -> Option<RgbImage> {
    let mut line = || {
        let mut line = String::new();
        (&mut *from).take(64).read_line(&mut line).ok()?;
        Some(line.trim().to_string())
    };
    if line()? != "P6" {
        return None;
    }
    let size = line()?;
    let (width, height) = size.split_once(' ')?;
    let (width, height): (u32, u32) = (width.parse().ok()?, height.parse().ok()?);
    if line()? != "255" || width == 0 || height == 0 || width.max(height) > 8192 {
        return None;
    }
    let mut rgb = vec![0; width as usize * height as usize * 3];
    from.read_exact(&mut rgb).ok()?;
    RgbImage::from_raw(width, height, rgb)
}

/// Whether this is that desktop, as in `XDG_CURRENT_DESKTOP`, which can name several.
pub fn desktop_is(name: &str) -> bool {
    std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| d.split(':').any(|d| d == name))
}

/// Whether the desktop holds notifications back. Only GNOME and COSMIC can be asked.
pub fn do_not_disturb() -> bool {
    if desktop_is("COSMIC") {
        // COSMIC has no file until this is switched for the first time.
        let file = base("XDG_CONFIG_HOME", ".config")
            .map(|c| c.join("cosmic/com.system76.CosmicNotifications/v1/do_not_disturb"));
        let kept = file.and_then(|f| std::fs::read_to_string(f).ok());
        return kept.is_some_and(|v| v.trim() == "true");
    }
    let mut ask = quiet("gsettings");
    ask.args(["get", "org.gnome.desktop.notifications", "show-banners"]);
    output(ask).is_ok_and(|b| b.starts_with(b"false"))
}

pub fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

/// A base folder of the XDG rules, such as `XDG_DATA_HOME`.
pub fn base(variable: &str, below_home: &str) -> Option<PathBuf> {
    let set = std::env::var_os(variable).map(PathBuf::from);
    set.filter(|p| p.is_absolute())
        .or_else(|| Some(home()?.join(below_home)))
}

/// What to start to start Walrust again: an AppImage is mounted somewhere else each time.
pub fn program() -> io::Result<PathBuf> {
    match std::env::var_os("APPIMAGE") {
        Some(image) => Ok(image.into()),
        None => std::env::current_exe(),
    }
}
