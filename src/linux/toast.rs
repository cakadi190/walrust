//! Desktop notifications, as freedesktop.org describes them. They are taken back when the
//! chat is read.
use crate::model::{Note, Tap};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use zbus::blocking::{Connection, MessageIterator, Proxy};
use zbus::zvariant::Value;
use zbus::{MatchRule, message::Type};

const SERVER: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";

/// Why the desktop does not show our notifications on screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Silence {
    /// Do not disturb is on: they only go to the notification list.
    DoNotDisturb,
    /// Nothing on this desktop shows notifications.
    Off,
}

type Clicked = Box<dyn Fn(Tap) + Send>;

#[derive(Default)]
struct Shown {
    /// The number of the notification of each chat or call.
    numbers: HashMap<String, u32>,
    clicked: HashMap<u32, Clicked>,
}

pub struct Toasts {
    bus: Connection,
    server: Proxy<'static>,
    shown: Arc<Mutex<Shown>>,
    /// Some servers read the text as markup, so it has to be escaped for them.
    markup: bool,
    /// The logo as a file, as not every way of running Walrust installs it as an icon.
    icon: String,
    /// Calls are rung by Walrust itself.
    quiet: AtomicBool,
}

impl Toasts {
    pub fn new() -> zbus::Result<Self> {
        let bus = Connection::session()?;
        let server = Proxy::new(&bus, SERVER, PATH, SERVER)?;
        let able: Vec<String> = server.call("GetCapabilities", &()).unwrap_or_default();
        let shown = Arc::<Mutex<Shown>>::default();
        let rule = MatchRule::builder()
            .msg_type(Type::Signal)
            .interface(SERVER)?
            .member("ActionInvoked")?
            .build();
        let signals = MessageIterator::for_match_rule(rule, &bus, None)?;
        let own = shown.clone();
        let _ = std::thread::Builder::new()
            .name("notifications".into())
            .spawn(move || {
                for signal in signals.flatten() {
                    let Ok((number, key)) = signal.body().deserialize::<(u32, String)>() else {
                        continue;
                    };
                    let own = own.lock().unwrap_or_else(PoisonError::into_inner);
                    if let Some(clicked) = own.clicked.get(&number) {
                        clicked(Tap::from_key(&key));
                    }
                }
            });
        Ok(Self {
            bus,
            server,
            shown,
            markup: able.iter().any(|a| a == "body-markup"),
            icon: logo_file().unwrap_or_else(|| "walrust".into()),
            quiet: AtomicBool::new(false),
        })
    }

    /// What keeps notifications off the screen right now, if anything does.
    pub fn silence(&self) -> Option<Silence> {
        let info: zbus::Result<(String, String, String, String)> =
            self.server.call("GetServerInformation", &());
        if info.is_err() {
            return Some(Silence::Off);
        }
        crate::tool::do_not_disturb().then_some(Silence::DoNotDisturb)
    }

    /// Replaces the previous notification of this chat. `clicked` runs on another thread.
    pub fn show(
        &self,
        chat: &str,
        note: Note<'_>,
        clicked: impl Fn(Tap) + Send + 'static,
    ) -> zbus::Result<()> {
        self.present(false, chat, note, Box::new(clicked))
    }

    /// Whether notifications of calls are to make no sound.
    pub fn leave_sound_to_us(&self, ours: bool) {
        self.quiet.store(ours, Ordering::Relaxed);
    }

    /// Stays until [`Self::remove`] is called with the same `call`.
    pub fn ring(
        &self,
        call: &str,
        note: Note<'_>,
        clicked: impl Fn(Tap) + Send + 'static,
    ) -> zbus::Result<()> {
        self.present(true, call, note, Box::new(clicked))
    }

    fn present(
        &self,
        ringing: bool,
        chat: &str,
        note: Note<'_>,
        clicked: Clicked,
    ) -> zbus::Result<()> {
        let mut hints = HashMap::from([("desktop-entry", Value::from("walrust"))]);
        if ringing {
            hints.insert("urgency", Value::from(2u8));
            match self.quiet.load(Ordering::Relaxed) {
                true => hints.insert("suppress-sound", Value::from(true)),
                false => hints.insert("sound-name", Value::from("phone-incoming-call")),
            };
        } else {
            // Walrust has its own.
            hints.insert("suppress-sound", Value::from(true));
        }
        match note.face {
            // Width, height, bytes in a row, alpha, bits, channels and the pixels.
            Some(face) => {
                let (width, height) = (face.width as i32, face.height as i32);
                let pixels = face.rgba.clone();
                let image = (width, height, width * 4, true, 8i32, 4i32, pixels);
                let image = zbus::zvariant::Structure::from(image);
                hints.insert("image-data", Value::from(image));
            }
            None => {
                hints.insert("image-path", Value::from(self.icon.as_str()));
            }
        }
        // Pairs of a key and what the button says.
        let actions: Vec<&str> = std::iter::once(Tap::Open)
            .chain(note.taps.iter().copied())
            .flat_map(|tap| [tap.key(), tap.label()])
            .collect();
        let mut body = clean(note.body, 300);
        if self.markup {
            body = body
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;");
        }
        let mut shown = self.shown.lock().unwrap_or_else(PoisonError::into_inner);
        let replaces = shown.numbers.get(chat).copied().unwrap_or(0);
        // 0 stays until it is closed, -1 is up to the desktop.
        let lasts: i32 = if ringing { 0 } else { -1 };
        let number: u32 = self.server.call(
            "Notify",
            &(
                "Walrust",
                replaces,
                self.icon.as_str(),
                clean(note.title, 100),
                body,
                actions.as_slice(),
                hints,
                lasts,
            ),
        )?;
        shown.numbers.insert(chat.into(), number);
        shown.clicked.insert(number, clicked);
        Ok(())
    }

    pub fn remove(&self, chat: &str) {
        let mut shown = self.shown.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(number) = shown.numbers.remove(chat) {
            shown.clicked.remove(&number);
            self.close(number);
        }
    }

    pub fn clear(&self) {
        let mut shown = self.shown.lock().unwrap_or_else(PoisonError::into_inner);
        shown.clicked.clear();
        for (_, number) in shown.numbers.drain() {
            self.close(number);
        }
    }

    fn close(&self, number: u32) {
        // Fails when it is gone already.
        let _ = self.bus.call_method(
            Some(SERVER),
            PATH,
            Some(SERVER),
            "CloseNotification",
            &(number,),
        );
    }
}

/// Where the logo was written for the desktop to read, in the folder of this sign-in.
fn logo_file() -> Option<String> {
    let folder = std::path::PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?);
    let file = folder.join("walrust-logo.png");
    std::fs::write(&file, include_bytes!("../../assets/logo.png")).ok()?;
    Some(file.to_str()?.to_string())
}

/// Shortens the text and drops control characters.
fn clean(text: &str, limit: usize) -> String {
    let allowed = |c: &char| !c.is_control() || *c == '\n';
    text.chars().filter(allowed).take(limit).collect()
}
