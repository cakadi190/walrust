#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::{path::PathBuf, thread, time::Duration};
use walrust::backend::{Backend, demo::DemoBackend, wa::WaBackend};
use walrust::{link, media, single, ui_bridge, update};

/// Started by the version before, which is just closing.
const UPDATED: &str = "--updated";

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // A link the desktop opened Walrust with. Nothing else is then obeyed.
    let link = link::told(std::env::args().skip(1));
    let words: Vec<String> = match link {
        Some(_) => Vec::new(),
        None => std::env::args().skip(1).collect(),
    };
    let told = |word: &str| words.iter().any(|a| a == word);
    // `--demo` uses made-up chats and no network.
    let demo = told("--demo");
    let hidden = told(walrust::autostart::HIDDEN);
    let updated = told(UPDATED);
    // Opens another account, in the place of the Walrust before.
    let moved = ui_bridge::Move::told(words.iter().cloned()).filter(|_| !demo);
    if !demo && !updated && moved.is_none() && single::show_running(link.as_deref()) {
        return Ok(());
    }
    if !demo && moved.is_none() {
        update::tidy();
        // Left behind if the last run did not end by itself.
        media::forget_pasted();
        // A build that is only being tried must not take the links.
        if !cfg!(debug_assertions)
            && let Err(e) = link::register()
        {
            eprintln!("whatsapp: links are not registered: {e}");
        }
    }
    let backend: Box<dyn Backend> = if demo {
        Box::new(DemoBackend::new(700)?)
    } else {
        let folder = walrust::accounts::start(data_folder()?.join("Walrust"));
        let look = moved.and_then(|m| m.first_look());
        Box::new(WaBackend::new(folder).looking_like(look))
    };
    let app = ui_bridge::start(backend, true)?;
    if let Some(moved) = moved {
        app.arrive_like(moved);
    }
    if !demo {
        single::listen(app.shower());
    }
    if let Some(link) = link {
        app.shower()(link);
    }
    let restart = app.restart();
    let backend = app.run(hidden)?;
    for _ in 0..120 {
        if backend.is_finished() {
            break;
        }
        thread::sleep(Duration::from_millis(100));
    }
    if restart.get() {
        // An update is in the place of this program by now.
        std::process::Command::new(std::env::current_exe()?)
            .arg(UPDATED)
            .spawn()?;
    }
    Ok(())
}

#[cfg(windows)]
fn data_folder() -> Result<PathBuf, &'static str> {
    let data = std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA is not set")?;
    Ok(data.into())
}

#[cfg(target_os = "linux")]
fn data_folder() -> Result<PathBuf, &'static str> {
    let set = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from);
    set.filter(|p| p.is_absolute())
        .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".local/share")))
        .ok_or("HOME is not set")
}
