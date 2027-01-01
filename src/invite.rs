//! Once, after a few days, Walrust asks for stars. They open the website in the browser,
//! where the review is written: nothing is sent from here.
use std::io::ErrorKind;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

/// Belongs to no account. Holds the second in which the waiting began, or [`DONE`].
const FILE: &str = "invite";
const DONE: &str = "done";
const WAIT: u64 = 3 * 24 * 3600;

/// Whether it is time to ask. The first call begins the waiting. Never in the demo.
pub fn is_due() -> bool {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let now = now.map_or(0, |d| d.as_secs());
    crate::accounts::root().is_some_and(|root| due(root, now))
}

fn due(root: &Path, now: u64) -> bool {
    let file = root.join(FILE);
    let written = match std::fs::read_to_string(&file) {
        Ok(written) => written,
        Err(e) if e.kind() == ErrorKind::NotFound => String::new(),
        // Rather never than again and again.
        Err(_) => return false,
    };
    match written.trim() {
        DONE => false,
        begun => match begun.parse::<u64>() {
            Ok(begun) if begun <= now => now - begun >= WAIT,
            // Nothing yet, or from a clock that was wrong.
            _ => {
                let _ = std::fs::write(file, now.to_string());
                false
            }
        },
    }
}

/// Answered or put away: it is not asked again.
pub fn done() {
    if let Some(root) = crate::accounts::root() {
        answered(root);
    }
}

fn answered(root: &Path) {
    let _ = std::fs::write(root.join(FILE), DONE);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asks_once_after_three_days() {
        let root = std::env::temp_dir().join(format!("walrust-invite-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let begun = 1_800_000_000;
        assert!(!due(&root, begun), "not at the first start");
        assert!(!due(&root, begun + WAIT - 1));
        assert!(due(&root, begun + WAIT));
        assert!(due(&root, begun + 9 * WAIT), "until there is an answer");
        answered(&root);
        assert!(!due(&root, begun + 99 * WAIT));

        // A clock that ran ahead begins anew, and so does a file that says nothing.
        for odd in [(begun + 9 * WAIT).to_string(), "?".into(), String::new()] {
            std::fs::write(root.join(FILE), odd).unwrap();
            assert!(!due(&root, begun));
            assert!(due(&root, begun + WAIT));
        }
        std::fs::remove_dir_all(&root).unwrap();
        assert!(
            !due(&root, begun),
            "a folder that is gone is no reason to ask"
        );
    }
}
