//! Starting Walrust again brings the running one to the front.
use std::io::Write;
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::net::windows::named_pipe::ServerOptions;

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

/// Pipes are shared by everyone signed in to this PC, so the name includes the user.
fn pipe() -> String {
    let user = std::env::var("USERNAME").unwrap_or_default();
    let name = crate::media::safe_name(&user);
    // The tests leave a running Walrust alone.
    let test = if cfg!(test) { "-test" } else { "" };
    format!(r"\\.\pipe\Walrust-{name}{test}")
}

/// Returns whether Walrust was already running, and has been asked to show itself.
pub fn show_running(link: Option<&str>) -> bool {
    let words = [SHOW, link.unwrap_or_default().as_bytes()].concat();
    use std::os::windows::fs::OpenOptionsExt;
    // Whoever owns the pipe may learn who we are, but not act in our name.
    const SECURITY_IDENTIFICATION: u32 = 0x0001_0000;
    std::fs::OpenOptions::new()
        .write(true)
        .security_qos_flags(SECURITY_IDENTIFICATION)
        .open(pipe())
        .is_ok_and(|mut p| ours(&p) && p.write_all(&words).is_ok())
}

/// Whether the other end of the pipe runs as this user. Someone else on the PC could have
/// taken the name first, and Walrust would then never start.
fn ours(pipe: &std::fs::File) -> bool {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::{
        EqualSid, GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser,
    };
    use windows::Win32::System::Pipes::GetNamedPipeServerProcessId;
    use windows::Win32::System::Threading::{
        GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    /// Room for a `TOKEN_USER` and the id it points to, aligned for both.
    fn user(process: HANDLE) -> Option<[u64; 32]> {
        let mut token = HANDLE::default();
        let mut found = [0u64; 32];
        let mut length = 0;
        // SAFETY: the buffer is as large as said, and the token is closed again.
        unsafe {
            OpenProcessToken(process, TOKEN_QUERY, &mut token).ok()?;
            let read = GetTokenInformation(
                token,
                TokenUser,
                Some(found.as_mut_ptr().cast()),
                size_of_val(&found) as u32,
                &mut length,
            );
            let _ = CloseHandle(token);
            read.ok()?;
        }
        Some(found)
    }

    let mut id = 0;
    // SAFETY: the pipe is open, and both handles are only used while they are.
    unsafe {
        if GetNamedPipeServerProcessId(HANDLE(pipe.as_raw_handle()), &mut id).is_err() {
            return false;
        }
        let Ok(server) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, id) else {
            return false;
        };
        let theirs = user(server);
        let _ = CloseHandle(server);
        let (Some(theirs), Some(own)) = (theirs, user(GetCurrentProcess())) else {
            return false;
        };
        let sid = |found: &[u64; 32]| (*found.as_ptr().cast::<TOKEN_USER>()).User.Sid;
        EqualSid(sid(&theirs), sid(&own)).is_ok()
    }
}

/// Calls `show` whenever Walrust is started again, with the link it was started with.
pub fn listen(show: impl Fn(String) + Send + 'static) {
    let serve = async move {
        let (mut first, mut tries) = (true, 0);
        loop {
            let server = ServerOptions::new()
                .access_outbound(false)
                .first_pipe_instance(first)
                .create(pipe());
            match server {
                Ok(mut server) => {
                    if server.connect().await.is_ok() {
                        // The other end closes after its words, which ends the reading
                        // with an error; what was read by then stays.
                        let mut words = Vec::new();
                        let _ = (&mut server).take(MOST).read_to_end(&mut words).await;
                        if let Some(link) = said(&words) {
                            show(link);
                        }
                    }
                    first = false;
                }
                // The Walrust with the account before is just ending.
                Err(_) if first && tries < TRIES => {
                    tries += 1;
                    std::thread::sleep(BETWEEN);
                }
                // Another program took the name; starting twice then only shows an error.
                Err(_) => break,
            }
        }
    };
    let _ = std::thread::Builder::new()
        .name("single".into())
        .stack_size(256 << 10)
        .spawn(move || {
            if let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                .enable_io()
                .build()
            {
                runtime.block_on(serve);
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
            let reached = (0..100).any(|_| {
                std::thread::sleep(Duration::from_millis(20));
                show_running(None)
            });
            assert!(reached);
            rx.recv_timeout(Duration::from_secs(2)).unwrap();
        }
    }
}
