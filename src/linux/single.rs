//! Starting Walrust again brings the running one to the front.
use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// What a second start says first; a link may follow.
const SHOW: &[u8] = b"show";
/// No link is longer.
const MOST: u64 = 4096;

/// The link after the word, empty without one. Nothing if it is something else.
fn said(words: &[u8]) -> Option<String> {
    let link = words.strip_prefix(SHOW)?;
    Some(String::from_utf8_lossy(link).into_owned())
}

/// How often the name is tried while another Walrust still has it, and how long after.
const TRIES: u32 = 60;
const BETWEEN: Duration = Duration::from_millis(500);

/// The runtime folder belongs to this user alone.
fn socket() -> Option<PathBuf> {
    let folder = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .or_else(|| crate::tool::base("XDG_CACHE_HOME", ".cache"))?;
    // The tests leave a running Walrust alone.
    let test = if cfg!(test) { "-test" } else { "" };
    Some(folder.join(format!("walrust{test}.sock")))
}

/// Returns whether Walrust was already running, and has been asked to show itself.
pub fn show_running(link: Option<&str>) -> bool {
    let words = [SHOW, link.unwrap_or_default().as_bytes()].concat();
    let running = socket().and_then(|s| UnixStream::connect(s).ok());
    running.is_some_and(|mut s| s.write_all(&words).is_ok())
}

fn serve(path: &Path) -> Option<UnixListener> {
    // Somebody listens already: leave their socket where it is.
    if UnixStream::connect(path).is_ok() {
        return None;
    }
    // What is left of a run that did not end by itself.
    let _ = std::fs::remove_file(path);
    UnixListener::bind(path).ok()
}

/// Calls `show` whenever Walrust is started again, with the link it was started with.
pub fn listen(show: impl Fn(String) + Send + 'static) {
    let Some(path) = socket() else { return };
    let server = serve(&path);
    let _ = std::thread::Builder::new()
        .name("single".into())
        .stack_size(256 << 10)
        .spawn(move || {
            // The Walrust with the account before may be just ending.
            let later = || {
                (0..TRIES).find_map(|_| {
                    std::thread::sleep(BETWEEN);
                    serve(&path)
                })
            };
            let Some(server) = server.or_else(later) else {
                return;
            };
            for mut client in server.incoming().flatten() {
                // Whoever says nothing must not keep the others waiting.
                let _ = client.set_read_timeout(Some(Duration::from_secs(2)));
                let mut words = Vec::new();
                let read = (&mut client).take(MOST).read_to_end(&mut words);
                if let (Ok(_), Some(link)) = (read, said(&words)) {
                    show(link);
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn a_second_start_reaches_the_first_every_time() {
        let (tx, rx) = mpsc::channel();
        listen(move |link| tx.send(link).unwrap());
        for _ in 0..3 {
            assert!(show_running(None));
            assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), "");
        }
        assert!(show_running(Some("whatsapp://send?phone=1")));
        let told = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(told, "whatsapp://send?phone=1");
    }
}
