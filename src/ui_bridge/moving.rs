//! Changing accounts: a second Walrust opens the other one, in the place of this window.
//! This one goes once that can be seen, so there is a window all the time.
use super::*;
use crate::accounts;
use crate::model::Look;
use crate::say;
use slint::winit_030::winit::{dpi::PhysicalSize, window::Window};
use std::io::{BufRead, Write};
use std::process::{Child, Stdio};
use std::time::Duration;
#[cfg(windows)]
use {
    slint::winit_030::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle},
    windows::Win32::Foundation::{HWND, RECT},
    windows::Win32::UI::WindowsAndMessaging::{
        GetWindowPlacement, SW_SHOWMAXIMIZED, SetWindowPlacement, WINDOWPLACEMENT,
    },
};

/// Before the numbers that the second Walrust is started with.
const MOVED: &str = "--moved=";
/// What it writes when its window can be seen.
const SEEN: &str = "seen";
/// Its window comes after this even if there is nothing in it yet.
const LATEST: Duration = Duration::from_secs(4);
/// Windows lets a new window fade in; the old one lies behind it that long.
const FADES: Duration = Duration::from_millis(300);
/// If there is no sign of it for this long, it is given up.
const GIVEN_UP: Duration = Duration::from_secs(15);

/// Where the window of the Walrust before is, in pixels of the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Place {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    /// It fills the screen, and has this place otherwise: its edges, if they are known.
    maximized: Option<[i32; 4]>,
}

/// What the Walrust before tells the one that takes its place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Move {
    place: Option<Place>,
    /// Of the account before. Until its own settings are read, the next one looks the same.
    look: Option<Look>,
    /// Nothing was linked there yet.
    new: bool,
}

impl Move {
    /// From the words the program was started with; `None` if it was started by the user.
    pub fn told(words: impl IntoIterator<Item = String>) -> Option<Self> {
        let words = words.into_iter();
        let told = words.filter_map(|w| w.strip_prefix(MOVED).map(String::from));
        let told = told.last()?;
        let mut lists = told.split(';').map(|list| -> Vec<i64> {
            let found: Result<_, _> = list.split(',').map(str::parse).collect();
            found.unwrap_or_default()
        });
        let mut next = || lists.next().unwrap_or_default();
        let place = match next()[..] {
            [x, y, width, height, ref edges @ ..] => Some(Place {
                x: x as i32,
                y: y as i32,
                width: width.clamp(1, 20_000) as u32,
                height: height.clamp(1, 20_000) as u32,
                maximized: edges.try_into().ok().map(|e: [i64; 4]| e.map(|n| n as i32)),
            }),
            _ => None,
        };
        let look = next().try_into().ok();
        let new = next() == [1];
        Some(Self { place, look, new })
    }

    /// What an account that is new here begins with.
    pub fn first_look(&self) -> Option<Look> {
        self.look.filter(|_| self.new)
    }

    fn word(&self) -> String {
        let list = |numbers: &[i64]| {
            let numbers: Vec<_> = numbers.iter().map(i64::to_string).collect();
            numbers.join(",")
        };
        let place = self.place.map(|p| {
            let mut numbers = vec![p.x.into(), p.y.into(), p.width.into(), p.height.into()];
            numbers.extend(p.maximized.into_iter().flatten().map(i64::from));
            list(&numbers)
        });
        let look = self.look.map(|l| list(&l));
        let (place, look) = (place.unwrap_or_default(), look.unwrap_or_default());
        format!("{MOVED}{place};{look};{}", i32::from(self.new))
    }
}

/// The Walrust that opens the other account.
pub(super) struct Leaving {
    program: Child,
    /// The account to go back to if that does not work.
    before: u32,
    _patience: slint::Timer,
}

impl State {
    /// `None` is for an account that is new here.
    /// Picked in the menu of the tray: opens it, changing to it first if need be.
    pub(super) fn open_account(&mut self, id: i32) {
        // So that the change, or why it cannot be, is seen.
        self.show_window();
        let id = u32::try_from(id).unwrap_or(0);
        if !self.guard.locked && id != accounts::in_use() {
            self.change_account(Some(id));
        }
    }

    pub(super) fn change_account(&mut self, to: Option<u32>) {
        if self.leaving.is_some() {
            return;
        }
        if self.talking {
            return self.error("Tutup teleponnya dulu, lalu ganti akun.");
        }
        if self.keeps_unsent(super::actions::Away::Account(to)) {
            return;
        }
        let (before, accounts) = (accounts::in_use(), accounts::list());
        let chosen = match to {
            Some(id) => accounts::choose(id),
            None => accounts::add(),
        };
        let word = Move {
            place: self.place(),
            look: Some(self.settings.look()),
            new: to.is_none(),
        }
        .word();
        match chosen.and_then(|()| self.open_other(&word, before)) {
            Ok(leaving) => self.leaving = Some(leaving),
            Err(e) => {
                let _ = accounts::choose(before);
                return self.error(&say!("Akun tidak bisa diganti: {e}", e));
            }
        }
        let other = to.and_then(|id| accounts.iter().find(|a| a.id == id));
        let photo = other.map(|a| face(&a.photo)).unwrap_or_default();
        self.show_tray(false);
        self.bridge(|b| {
            b.set_moving_name(other.map(|a| a.name.as_str()).unwrap_or_default().into());
            b.set_moving_photo(photo);
            b.set_moving(true);
        });
    }

    fn open_other(&self, word: &str, before: u32) -> std::io::Result<Leaving> {
        #[cfg(windows)]
        let walrust = std::env::current_exe()?;
        #[cfg(target_os = "linux")]
        let walrust = crate::tool::program()?;
        let mut program = std::process::Command::new(walrust)
            .arg(word)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let told = program.stdout.take();
        let queue = self.queue.clone();
        let listens = std::thread::Builder::new()
            .name("moving".into())
            .stack_size(256 << 10)
            .spawn(move || {
                let mut line = String::new();
                // Nothing comes if it ended before its window was there.
                let read = told.map(|t| std::io::BufReader::new(t).read_line(&mut line));
                let seen = matches!(read, Some(Ok(_))) && line.trim() == SEEN;
                queue.send(UiUpdate::Moved(seen));
            });
        if let Err(e) = listens {
            let _ = program.kill();
            return Err(e);
        }
        let patience = slint::Timer::default();
        let queue = self.queue.clone();
        patience.start(slint::TimerMode::SingleShot, GIVEN_UP, move || {
            queue.send(UiUpdate::Moved(false));
        });
        Ok(Leaving {
            program,
            before,
            _patience: patience,
        })
    }

    /// The other window is there, or will never be.
    pub(super) fn moved(&mut self, seen: bool) {
        let Some(mut leaving) = self.leaving.take() else {
            return;
        };
        if seen {
            if let Some(w) = self.window.upgrade() {
                let _ = w.hide();
            }
            // The loop has to run once more to take the window away.
            slint::Timer::single_shot(Duration::from_millis(50), || {
                let _ = slint::quit_event_loop();
            });
            return;
        }
        let _ = leaving.program.kill();
        let _ = leaving.program.wait();
        self.bridge(|b| b.set_moving(false));
        self.show_tray(self.settings.tray);
        match accounts::choose(leaving.before) {
            Ok(()) => self.error("Akun itu belum bisa dibuka. Coba lagi."),
            Err(e) => self.error(&say!("Akun tidak bisa diganti: {e}", e)),
        }
    }

    /// The other one has an icon next to the clock from its start.
    fn show_tray(&self, shown: bool) {
        if let Some(tray) = self.tray.as_ref().and_then(|t| t.upgrade()) {
            tray.set_shown(shown);
        }
    }

    fn place(&self) -> Option<Place> {
        let window = self.window.upgrade()?;
        let place = window.window().with_winit_window(|w| {
            // Wayland does not tell.
            let at = w.outer_position().unwrap_or_default();
            let size = w.inner_size();
            Place {
                x: at.x,
                y: at.y,
                width: size.width,
                height: size.height,
                maximized: w.is_maximized().then(|| edges(w)),
            }
        });
        place.filter(|p| p.width > 0 && p.height > 0)
    }

    /// Takes the place of another Walrust: the window waits until there is something in it.
    pub(super) fn wait_to_arrive(&mut self, told: Move) {
        self.arriving = Some(told);
        self.begin.at_once();
        if let Some(look) = told.look {
            self.settings = self.settings.with_look(look);
            self.follow_settings();
        }
        let queue = self.queue.clone();
        slint::Timer::single_shot(LATEST, move || queue.send(UiUpdate::Arrive));
    }

    /// There is something to see now, if the window was waiting for that.
    pub(super) fn arrive(&mut self) {
        let Some(told) = self.arriving.take() else {
            return;
        };
        let Some(w) = self.window.upgrade() else {
            return;
        };
        if let Some(p) = told.place {
            let size = slint::PhysicalSize::new(p.width, p.height);
            w.window()
                .set_position(slint::PhysicalPosition::new(p.x, p.y));
            w.window().set_size(size);
        }
        if w.show().is_err() {
            // The Walrust before notices that, and stays.
            let _ = slint::quit_event_loop();
            return;
        }
        let window = w.as_weak();
        slint::Timer::single_shot(Duration::ZERO, move || {
            let Some(w) = window.upgrade() else { return };
            w.window().with_winit_window(|w| {
                if let Some(p) = told.place {
                    let size = PhysicalSize::new(p.width, p.height);
                    // Asked for before, it would be on the screen before anything is drawn.
                    if let Some(edges) = p.maximized {
                        maximize(w, edges);
                    // A screen with another scale changes it.
                    } else if w.inner_size() != size {
                        let _ = w.request_inner_size(size);
                    }
                }
                w.focus_window();
            });
        });
        slint::Timer::single_shot(FADES, || {
            let mut out = std::io::stdout();
            // Nobody listens if the one before has gone already.
            let _ = writeln!(out, "{SEEN}").and_then(|()| out.flush());
        });
    }
}

/// Where Windows keeps the place of a window for when it does not fill the screen.
#[cfg(windows)]
fn placement(w: &Window) -> Option<(HWND, WINDOWPLACEMENT)> {
    let RawWindowHandle::Win32(handle) = w.window_handle().ok()?.as_raw() else {
        return None;
    };
    let hwnd = HWND(handle.hwnd.get() as _);
    let mut found = WINDOWPLACEMENT {
        length: size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    // SAFETY: the window is borrowed, and the length is that of what is written to.
    unsafe { GetWindowPlacement(hwnd, &mut found) }.ok()?;
    Some((hwnd, found))
}

/// Of the window while it does not fill the screen.
#[cfg(windows)]
fn edges(w: &Window) -> [i32; 4] {
    let r = placement(w).map(|(_, p)| p.rcNormalPosition);
    r.map_or([0; 4], |r| [r.left, r.top, r.right, r.bottom])
}

/// Fills the screen with the window that has these edges otherwise.
#[cfg(windows)]
fn maximize(w: &Window, [left, top, right, bottom]: [i32; 4]) {
    let Some((hwnd, mut place)) = placement(w).filter(|_| left < right && top < bottom) else {
        return w.set_maximized(true);
    };
    place.showCmd = SW_SHOWMAXIMIZED.0 as u32;
    place.rcNormalPosition = RECT {
        left,
        top,
        right,
        bottom,
    };
    // SAFETY: the window is borrowed, and the length is set.
    if unsafe { SetWindowPlacement(hwnd, &place) }.is_err() {
        w.set_maximized(true);
    }
}

#[cfg(target_os = "linux")]
fn edges(_: &Window) -> [i32; 4] {
    [0; 4]
}

#[cfg(target_os = "linux")]
fn maximize(w: &Window, _: [i32; 4]) {
    w.set_maximized(true);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_next_walrust_hears_where_the_window_was_and_how_it_looked() {
        let place = Some(Place {
            x: -1200,
            y: 40,
            width: 1080,
            height: 720,
            maximized: None,
        });
        let large = place.map(|p| Place {
            maximized: Some([-1200, 40, -120, 760]),
            ..p
        });
        let look = Some(model::Settings::default().look());
        for (place, look, new) in [
            (place, look, true),
            (large, look, false),
            (place, None, false),
            (None, look, false),
        ] {
            let told = Move { place, look, new };
            let words = ["walrust.exe".to_string(), told.word()];
            assert_eq!(Move::told(words), Some(told));
            assert_eq!(told.first_look(), look.filter(|_| new));
        }
        assert_eq!(Move::told(["--hidden".to_string()]), None);
        let half = Move::told(["--moved=1,2,300,400,5".to_string()]).unwrap();
        assert!(half.place.is_some_and(|p| p.maximized.is_none()));
        let broken = Move::told(["--moved=1,x;".to_string()]).unwrap();
        assert_eq!((broken.place, broken.look, broken.new), (None, None, false));
    }

    #[test]
    fn only_the_look_goes_along() {
        let here = model::Settings {
            theme: model::Theme::Dark,
            shown_in: 2,
            zoom: 120,
            microphone: true,
            lock_after: 15,
            ..Default::default()
        };
        let there = model::Settings {
            notify: false,
            ..Default::default()
        };
        let there = there.with_look(here.look());
        assert_eq!(there.look(), here.look());
        // What was allowed or chosen for one account is not for the other.
        assert!(!there.microphone && there.lock_after == 0 && !there.notify);
    }
}
