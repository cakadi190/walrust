//! The small window of a video call, and what calls use.
use super::*;
use crate::lang::t;
#[cfg(windows)]
use slint::winit_030::winit::platform::windows::WindowExtWindows;
use slint::winit_030::winit::window::ResizeDirection;
use ui::{CallTime, MiniCall};
#[cfg(windows)]
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, SetForegroundWindow};

#[derive(Default)]
pub(super) struct Mini {
    window: Option<MiniCall>,
    /// Asked for by hand, so it stays although the large window can be seen.
    asked: bool,
}

/// A picture of a window.
pub type Shot = slint::SharedPixelBuffer<slint::Rgba8Pixel>;

impl Mini {
    pub(super) fn is_open(&self) -> bool {
        self.window.is_some()
    }

    pub(super) fn shot(&self) -> Option<Shot> {
        self.window.as_ref()?.window().take_snapshot().ok()
    }
}

/// To be called after a window was handed to the desktop to move it or to change its size.
/// On Linux the desktop keeps the pointer then, and the window never hears that the button
/// was let go: it would go on following the pointer, and the next click would be lost.
pub(super) fn let_go(window: &(impl ComponentHandle + 'static)) {
    if !cfg!(target_os = "linux") {
        return;
    }
    use slint::platform::{PointerEventButton, WindowEvent as Event};
    let window = window.as_weak();
    // Not in the middle of the press that led here.
    slint::Timer::single_shot(std::time::Duration::ZERO, move || {
        let Some(w) = window.upgrade() else { return };
        // Outside, so that it is no click.
        let position = slint::LogicalPosition::new(-1., -1.);
        let button = PointerEventButton::Left;
        w.window()
            .dispatch_event(Event::PointerReleased { position, button });
        w.window().dispatch_event(Event::PointerExited);
    });
}

/// From the edges of the screen; below there is the taskbar.
const MARGIN: (f32, f32) = (24., 72.);

impl State {
    /// Minimized, or closed while the app goes on.
    pub(super) fn is_away(&self) -> bool {
        let Some(w) = self.window.upgrade() else {
            return false;
        };
        let small = |w: &slint::winit_030::winit::window::Window| w.is_minimized() == Some(true);
        !w.window().is_visible() || w.window().with_winit_window(small) == Some(true)
    }

    pub(super) fn ask_for_mini(&mut self) {
        self.mini.asked = true;
        self.bridge(|b| b.set_call_small(true));
        self.follow_mini();
    }

    /// Back to the large window.
    pub(super) fn leave_mini(&mut self) {
        self.mini.asked = false;
        self.bridge(|b| b.set_call_small(false));
        self.show_window();
        self.close_mini();
    }

    /// Closed by hand: the call is shown as a card again.
    pub(super) fn dismiss_mini(&mut self) {
        self.mini.asked = false;
        self.bridge(|b| b.set_call_small(true));
        self.show_window();
        self.close_mini();
    }

    fn close_mini(&mut self) {
        self.bridge(|b| b.set_call_popped(false));
        if let Some(mini) = self.mini.window.take() {
            // Fails only while closing.
            let _ = mini.hide();
        }
        self.look_at_tiles();
    }

    /// Shows, changes or closes the small window, as the call and the large window are now.
    pub(super) fn follow_mini(&mut self) {
        let Some(w) = self.window.upgrade() else {
            return;
        };
        let b = w.global::<Bridge>();
        let call = b.get_call();
        // Not one that only rings here.
        let going = self.talking && call.stage > 0;
        let active = call.stage == model::Stage::Active as i32;
        self.mini.asked &= going;
        // By itself it comes only for video.
        let wanted =
            self.mini.asked || call.video && active && self.settings.mini && self.is_away();
        // Behind the password nobody is to be seen.
        if !going || !wanted || self.guard.locked {
            return self.close_mini();
        }
        if self.mini.window.is_none() {
            self.mini.window = self.open_mini(w.global::<CallTime>().get_seconds()).ok();
        }
        let front = self.front_of_crowd().filter(|_| call.group);
        // The card makes way for the window, if there is one.
        b.set_call_popped(self.mini.is_open());
        if let Some(mini) = &self.mini.window {
            mini.set_muted(call.muted);
            mini.set_shares(call.shares);
            mini.set_video(call.video);
            mini.set_camera(call.camera);
            // As the large window offers them.
            mini.set_can_film((active || call.camera) && (call.video || !call.group));
            mini.set_can_share(active && call.video && call.can_share);
            if !active {
                mini.set_seconds(0);
            }
            mini.set_talking(active);
            match front {
                Some((who, face)) => {
                    mini.set_name(who.name);
                    mini.set_initials(match who.initials.starts_with('#') {
                        true => "".into(),
                        false => who.initials,
                    });
                    mini.set_sees(face.size().width > 0 && (who.sees || who.shares));
                    mini.set_theirs(face);
                }
                None => {
                    mini.set_name(call.name);
                    mini.set_initials(match call.group || call.initials.starts_with('#') {
                        true => "".into(),
                        false => call.initials,
                    });
                    mini.set_sees(call.sees);
                    mini.set_theirs(b.get_call_theirs());
                }
            }
        }
        self.look_at_tiles();
    }

    pub(super) fn show_mini_face(&self, picture: &Image) {
        if let Some(mini) = &self.mini.window {
            mini.set_theirs(picture.clone());
            mini.set_sees(true);
        }
    }

    fn open_mini(&self, seconds: i32) -> Result<MiniCall, slint::PlatformError> {
        let mini = MiniCall::new()?;
        mini.set_seconds(seconds);
        let commands = self.commands.clone();
        mini.on_mute(move |on| drop(commands.send(Command::MuteCall(on))));
        let commands = self.commands.clone();
        mini.on_hang_up(move || drop(commands.send(Command::HangUp)));
        // As in the large window, which may first have to ask whether the camera is allowed.
        let window = self.window.clone();
        mini.on_film(move |on| {
            if let Some(w) = window.upgrade() {
                let b = w.global::<Bridge>();
                b.invoke_film(on);
                if b.get_asking() > 0 {
                    b.invoke_leave_mini_for(2);
                }
            }
        });
        // What has to be chosen is chosen in the large window.
        let window = self.window.clone();
        mini.on_devices(move || {
            if let Some(w) = window.upgrade() {
                w.global::<Bridge>().invoke_leave_mini_for(0);
            }
        });
        let window = self.window.clone();
        mini.on_share(move || {
            if let Some(w) = window.upgrade() {
                w.global::<Bridge>().invoke_leave_mini_for(1);
            }
        });
        let commands = self.commands.clone();
        mini.on_stop_sharing(move || drop(commands.send(Command::ShareScreen(None))));
        let queue = self.queue.clone();
        mini.on_back(move || queue.send(UiUpdate::LeaveMini));
        let queue = self.queue.clone();
        mini.on_dismiss(move || queue.send(UiUpdate::CloseMini));
        // Also when the system closes it.
        let queue = self.queue.clone();
        mini.window().on_close_requested(move || {
            queue.send(UiUpdate::CloseMini);
            slint::CloseRequestResponse::KeepWindowShown
        });
        let window = mini.as_weak();
        mini.on_minimize(move || {
            if let Some(w) = window.upgrade() {
                // Without a button in the taskbar there would be no way back to the call.
                #[cfg(windows)]
                w.window().with_winit_window(|w| w.set_skip_taskbar(false));
                w.window().set_minimized(true);
            }
        });
        let window = mini.as_weak();
        mini.on_maximize(move || {
            if let Some(w) = window.upgrade() {
                // The window itself is asked: the desktop may have maximised it.
                let large = w.window().with_winit_window(|w| !w.is_maximized());
                let large = large.unwrap_or_else(|| !w.window().is_maximized());
                w.window().set_maximized(large);
                w.window().with_winit_window(|w| w.set_maximized(large));
            }
        });
        let window = mini.as_weak();
        mini.on_drag(move || {
            if let Some(w) = window.upgrade() {
                w.window().with_winit_window(|w| w.drag_window().ok());
                let_go(&w);
            }
        });
        let window = mini.as_weak();
        mini.on_stretch(move || {
            if let Some(w) = window.upgrade() {
                let corner = ResizeDirection::SouthEast;
                w.window()
                    .with_winit_window(|w| w.drag_resize_window(corner).ok());
                let_go(&w);
            }
        });
        // SAFETY: only asks which window has the keys.
        #[cfg(windows)]
        let used = unsafe { GetForegroundWindow() };
        mini.show()?;
        let window = mini.as_weak();
        slint::Timer::single_shot(std::time::Duration::ZERO, move || {
            let Some(w) = window.upgrade() else { return };
            w.window().with_winit_window(|w| {
                #[cfg(windows)]
                w.set_skip_taskbar(true);
                let Some(screen) = w.current_monitor().or_else(|| w.primary_monitor()) else {
                    return;
                };
                let (scale, at, room) = (w.scale_factor() as f32, screen.position(), screen.size());
                let own = w.outer_size();
                let corner = |at: i32, room: u32, own: u32, margin: f32| {
                    at + room as i32 - own as i32 - (margin * scale) as i32
                };
                w.set_outer_position(slint::winit_030::winit::dpi::PhysicalPosition::new(
                    corner(at.x, room.width, own.width, MARGIN.0),
                    corner(at.y, room.height, own.height, MARGIN.1),
                ));
            });
            // Whoever minimized the app wants to type somewhere else.
            // SAFETY: a window that is gone meanwhile is an error, nothing more.
            #[cfg(windows)]
            let _ = unsafe { SetForegroundWindow(used) };
        });
        Ok(mini)
    }

    /// Asks Windows what there is; the answer comes as an update.
    pub(super) fn look_for_devices(&self) {
        let queue = self.queue.clone();
        let look = move || queue.send(UiUpdate::Devices(crate::devices::all()));
        // Without a thread only the choices are missing.
        let _ = std::thread::Builder::new()
            .name("devices".into())
            .spawn(look);
    }

    pub(super) fn show_devices(&self, found: model::Devices) {
        let rows = |devices: Vec<model::Device>, chosen: i32| {
            let gone = chosen != 0 && devices.iter().all(|d| d.id != chosen);
            let row = |d: model::Device| ui::DeviceRow {
                id: d.id,
                name: d.name.into(),
            };
            let mut rows: Vec<_> = devices.into_iter().map(row).collect();
            // Still the choice, for when it is plugged in again.
            rows.extend(gone.then(|| ui::DeviceRow {
                id: chosen,
                name: t("Pilihanmu (sedang tidak terpasang)").into(),
            }));
            rows
        };
        let s = &self.settings;
        self.bridge(|b| {
            replace(b.get_mics(), rows(found.mics, s.mic), |m| b.set_mics(m));
            replace(b.get_speakers(), rows(found.speakers, s.speaker), |m| {
                b.set_speakers(m)
            });
            replace(b.get_webcams(), rows(found.webcams, s.webcam), |m| {
                b.set_webcams(m)
            });
        });
    }

    pub(super) fn choose_device(&mut self, kind: i32, id: i32) {
        let mut new = self.settings;
        match kind {
            0 => new.mic = id,
            1 => new.speaker = id,
            _ => new.webcam = id,
        }
        self.use_settings(new);
    }

    /// Calls can be turned off in the settings.
    pub(super) fn may_call(&self, video: bool) -> bool {
        let on = match video {
            true => self.settings.video_calls,
            false => self.settings.voice_calls,
        };
        if !on {
            self.error("Panggilan ini dimatikan di Pengaturan, Panggilan.");
        }
        on
    }
}
