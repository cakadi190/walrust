//! Connects the window to a backend. Everything here runs on the UI thread except the
//! update callback, which only queues and wakes it.
use crate::backend::Backend;
use crate::model::{self, Chat, Command, Cursor, Mention, Message, MessageKey, UiUpdate};
use crate::toast::Toasts;
use crate::voice::{Player, Recorder};
use crate::{media, view};
use connect::connect;
use papers::Papers;
use pictures::{Avatars, Pictures, round_image, to_image};
use slint::winit_030::{
    EventResult, WinitWindowAccessor,
    winit::event::{ElementState, MouseButton, WindowEvent},
    winit::keyboard::{Key, NamedKey},
};
use slint::{ComponentHandle, Image, Model, ModelRc, Rgb8Pixel, SharedPixelBuffer, VecModel};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::mpsc,
    thread::JoinHandle,
};
use stickers::{Maker, Stickers};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use ui::{AppWindow, Bridge, ComposerMode, Connection, Palette, Tray};
use updates::replace;

mod actions;
mod begin;
mod cinema;
mod connect;
mod crowd;
mod extras;
mod guard;
mod links;
mod mini;
pub use mini::Shot;
mod more;
mod moving;
pub use moving::Move;
mod papers;
mod peek;
mod people;
mod pictures;
mod stickers;
mod stories;
mod updates;

#[allow(clippy::all)]
pub mod ui {
    slint::include_modules!();
}

enum Compose {
    New,
    Reply(MessageKey),
    Edit(MessageKey),
}

/// WhatsApp's own limit.
const FORWARD_LIMIT: usize = 5;

struct Forward {
    sources: Vec<MessageKey>,
    query: String,
    picked: Vec<String>,
}

/// What people are chosen for.
enum Purpose {
    NewGroup,
    /// A group in this community.
    Branch(String),
    AddTo(String),
    /// To send them as contacts to this chat.
    Contacts(String),
    /// To call members of this group, and whether with video.
    CallGroup(String, bool),
    /// To call several people who need not have a group.
    CallMany(bool),
    /// Into the call that goes on: members of its group, or anybody without one.
    CallMore(Option<String>),
}

impl Purpose {
    /// The group whose members are offered; anybody can be chosen without one.
    fn group(&self) -> Option<&str> {
        match self {
            Self::CallGroup(chat, _) | Self::CallMore(Some(chat)) => Some(chat),
            _ => None,
        }
    }
}

struct Picking {
    purpose: Purpose,
    /// The members of the group it is about, once they are known.
    members: Option<Vec<Mention>>,
    query: String,
    found: Vec<Mention>,
    picked: Vec<Mention>,
}

/// Most files sent at once.
const ATTACH_LIMIT: usize = 30;

/// Lets other threads, and dialogs, talk to the window.
#[derive(Clone)]
struct Queue {
    updates: mpsc::Sender<UiUpdate>,
    window: slint::Weak<AppWindow>,
    /// The window was told already and has not looked yet.
    told: Arc<AtomicBool>,
}

impl Queue {
    fn send(&self, update: UiUpdate) {
        // Both fail only while the app is closing.
        let _ = self.updates.send(update);
        if !self.told.swap(true, Ordering::AcqRel) {
            let _ = self
                .window
                .upgrade_in_event_loop(|w| w.global::<Bridge>().invoke_wake());
        }
    }
}

struct State {
    window: slint::Weak<AppWindow>,
    queue: Queue,
    tray: Option<slint::Weak<Tray>>,
    toasts: Option<Toasts>,
    /// Chats with a notification, and whether their messages were seen as unread since.
    notified: HashMap<String, bool>,
    /// Files dropped while no chat was open, for the one opened next.
    dropped: Vec<PathBuf>,
    /// Where to go once it is clear what happens to what is not sent yet.
    away: Option<actions::Away>,
    /// How many messages the notification of each chat stands for, and the last of them.
    lines: HashMap<String, (usize, Vec<String>)>,
    pictures: Rc<RefCell<Pictures>>,
    avatars: Rc<RefCell<Avatars>>,
    stickers: Rc<RefCell<Stickers>>,
    /// All stickers the panel can show.
    shelf: stickers::Shelf,
    /// What a sticker is looked for by, in words.
    sticker_query: String,
    maker: Option<Maker>,
    camera: Option<crate::camera::Camera>,
    used_emoji: Vec<String>,
    /// The user's own, and whether it is used now.
    emoji_font: Option<PathBuf>,
    drawn_with: bool,
    /// The newer version that was found.
    release: RefCell<Option<model::Release>>,
    /// The user asked for the newest version, not the clock.
    update_asked: bool,
    /// The program is to be started again once it has ended.
    restart: Rc<Cell<bool>>,
    /// The place about to be sent.
    map: more::Map,
    /// Waits for a permission.
    asked: Option<more::Ask>,
    /// Pictures of the files about to be sent.
    previews: HashMap<PathBuf, Image>,
    /// Of the group whose page is open.
    info_members: Vec<model::Member>,
    /// Whose voters are listed.
    votes_of: Option<MessageKey>,
    /// Whose reactions are listed, and its row.
    reactions_of: Option<(MessageKey, i64)>,
    /// Of the sticker that was looked at last.
    pack: model::Pack,
    /// Whose profile photo is in the viewer.
    viewing_avatar: Option<String>,
    /// The photo in the viewer was asked for in the size it has.
    viewer_sharp: bool,
    /// Large profile photos seen last.
    faces: Vec<(String, model::Picture)>,
    settings: model::Settings,
    /// Started without a window; it appears only if the user has to sign in.
    hidden: bool,
    /// The size of everything that the window has now, in percent.
    zoomed: Cell<u32>,
    marks: view::Marks,
    /// Several messages are being chosen.
    selecting: bool,
    /// Messages of the open chat with the words looked for, newest first.
    found: Vec<Message>,
    /// Those words; `None` when nothing is looked for.
    find: Option<String>,
    found_at: usize,
    /// How many messages were unread in the chat being opened.
    opened_unread: u32,
    /// Whether each person is online, or when they last were.
    presence: HashMap<String, (bool, Option<i64>)>,
    /// The names under a group's name, without ourselves.
    group_names: HashMap<String, String>,
    /// Status updates of everybody, oldest first.
    updates_seen: Vec<Message>,
    /// The one being looked at.
    story: Option<stories::Story>,
    /// Communities whose groups are listed below them.
    open_communities: HashSet<String>,
    posting: stories::Posting,
    guard: guard::Guard,
    mini: mini::Mini,
    begin: begin::Begin,
    /// Another account is being opened by a second Walrust.
    leaving: Option<moving::Leaving>,
    /// This one was started for that, and its window waits to be shown.
    arriving: Option<Move>,
    /// Calls that ring, with their cards. The last one is shown.
    rings: Vec<(String, ui::CallView)>,
    /// A call we take part in goes on.
    talking: bool,
    /// With one person and without video, so there is only the small card of it.
    talking_to_one: bool,
    page: people::Page,
    peek: peek::Peek,
    /// Calls that ring now.
    ringing: HashSet<String>,
    ai_ready: bool,
    /// Our own id.
    me: String,
    /// The next photo for behind the messages was just picked.
    new_wallpaper: bool,
    /// Files to send, and what as.
    attachments: Vec<(PathBuf, model::Kind)>,
    filter: view::Filter,
    /// The one chat whose starred messages are listed; `None` for all.
    starred_in: Option<String>,
    /// The voice message being played, by row.
    player: Option<(i64, Player)>,
    /// The video or sound of the status on screen, and its pictures.
    film: Option<Player>,
    frames: crate::film::Latest,
    /// Of the video call that goes on.
    call_faces: crate::faces::Faces,
    /// Our camera or screen is part of a call.
    seen: bool,
    crowd: crowd::Crowd,
    /// How fast voice messages are played.
    speed: f64,
    recorder: Option<Recorder>,
    viewing: Option<i64>,
    /// Photos of the chat around the one in the viewer, as far as they were looked at.
    gallery: Vec<Message>,
    /// The PDF file that is open, and its pages.
    reading: Option<Message>,
    cinema: Option<cinema::Cinema>,
    papers: Rc<RefCell<Papers>>,
    picking: Option<Picking>,
    shared: Vec<Message>,
    /// Searches for people that are not answered yet.
    finding: u32,
    people: Vec<Mention>,
    /// Enter was pressed after this text.
    start_first: Option<String>,
    /// What each row of the privacy settings is about.
    privacy: Vec<model::PrivacyItem>,
    /// A chat just started, opened as soon as it is listed.
    to_open: Option<String>,
    /// A link that waits until its chat can be opened.
    link: Option<crate::link::Link>,
    /// The text a link brought for the chat that is about to open.
    link_text: Option<(std::time::Instant, String)>,
    /// Connected to WhatsApp.
    online: bool,
    /// What the next one chosen there is for, as `Bridge.start-for`.
    start_for: i32,
    calls: Vec<model::PastCall>,
    /// At the top of the calls: ids and names.
    favorites: Vec<(String, String)>,
    /// In small letters.
    call_query: String,
    logged_out: bool,
    commands: UnboundedSender<Command>,
    updates: mpsc::Receiver<UiUpdate>,
    chats: Vec<Chat>,
    results: Vec<Message>,
    query: String,
    current: String,
    messages: Vec<Message>,
    /// The messages of each visible row: several for an album.
    index: Vec<Option<Range<usize>>>,
    compose: Compose,
    /// Who is typing, per chat.
    typing: HashMap<String, Vec<String>>,
    focused: bool,
    /// Counts how often the window was entered or left.
    visits: u32,
    drawn: Rc<RefCell<pictures::Drawn>>,
    /// Members of the open group; loaded at the first "@".
    members: Option<Vec<Mention>>,
    /// Members now offered, and the text being replaced.
    offered: Vec<Mention>,
    /// People picked for the message being written.
    mentioned: Vec<Mention>,
    /// The messages of this chat that mention us and were not looked at yet, oldest first.
    tags: Vec<Cursor>,
    /// The text and cursor being written, for when the members arrive.
    writing: (String, i32),
    /// The link in it that a card is shown for.
    linked: String,
    forward: Option<Forward>,
    to_revoke: Option<MessageKey>,
    /// A page was requested, or there is nothing older.
    older_blocked: bool,
    /// The oldest message is loaded, as far as we know.
    complete: bool,
    scroll_to_end: bool,
}

pub struct App {
    pub window: AppWindow,
    tray: Option<Tray>,
    queue: Queue,
    backend: JoinHandle<()>,
    state: std::rc::Weak<RefCell<State>>,
    restart: Rc<Cell<bool>>,
    _looks: Option<[slint::Timer; 2]>,
}

impl App {
    /// Brings the window to the front; can be called from any thread.
    pub fn shower(&self) -> impl Fn(String) + Send + 'static {
        let queue = self.queue.clone();
        move |link| queue.send(UiUpdate::Link(link))
    }

    /// Opens the sticker maker as if this file was picked; for the screenshot run.
    #[doc(hidden)]
    pub fn sticker_for_test(&self) -> impl Fn(PathBuf) + use<> {
        let state = self.state.clone();
        move |file| {
            let state = state.upgrade().expect("the app runs");
            let mut state = state.borrow_mut();
            state.maker = Some(Maker::default());
            state.bridge(|b| b.set_making_sticker(true));
            state.picked_for_maker(file, false);
        }
    }

    /// As if the window was left alone for a while.
    #[doc(hidden)]
    pub fn rest_for_test(&self) -> impl Fn() + use<> {
        let state = self.state.clone();
        move || state.upgrade().expect("the app runs").borrow_mut().rest()
    }

    /// As if the backend told this.
    #[doc(hidden)]
    pub fn tell_for_test(&self) -> impl Fn(UiUpdate) + use<> {
        let queue = self.state.upgrade().map(|s| s.borrow().queue.clone());
        move |update| queue.as_ref().expect("the app runs").send(update)
    }

    /// What the small window of a call shows, if it is there.
    #[doc(hidden)]
    pub fn mini_for_test(&self) -> impl Fn() -> Option<Shot> + use<> {
        let state = self.state.clone();
        move || {
            let state = state.upgrade().expect("the app runs");
            let state = state.borrow();
            state.mini.shot()
        }
    }

    /// As if Escape was pressed while nothing in the window had the keys.
    #[doc(hidden)]
    pub fn escape_for_test(&self) -> impl Fn() + use<> {
        let state = self.state.clone();
        move || escape_unheard(&state.upgrade().expect("the app runs"))
    }

    /// Whether the user wants the program to start again after it has ended.
    pub fn restart(&self) -> Rc<Cell<bool>> {
        self.restart.clone()
    }

    /// The window takes the place of another Walrust's, once there is something in it.
    pub fn arrive_like(&self, told: Move) {
        if let Some(state) = self.state.upgrade() {
            state.borrow_mut().wait_to_arrive(told);
        }
    }

    /// Shows the window until the app is closed. The backend may still be saving then.
    /// `hidden` starts in the tray.
    pub fn run(self, hidden: bool) -> Result<JoinHandle<()>, slint::PlatformError> {
        if self.tray.is_some() {
            // The window can be hidden while the app goes on in the tray.
            let state = self.state.upgrade();
            let waits = state
                .as_ref()
                .is_some_and(|s| s.borrow().arriving.is_some());
            if let (true, Some(state)) = (hidden, state) {
                state.borrow_mut().hidden = true;
            } else if !waits {
                self.window.show()?;
            }
            slint::run_event_loop_until_quit()?;
            self.window.hide()?;
        } else {
            self.window.run()?;
        }
        media::forget_pasted();
        Ok(self.backend)
    }
}

impl State {
    /// Who is in use comes first in the menu of the picture, so that nobody has to guess.
    fn show_accounts(&self) {
        let accounts = crate::accounts::list();
        let rows = accounts.iter().map(|a| ui::AccountRow {
            id: a.id as i32,
            name: a.name.as_str().into(),
            number: a.number.as_str().into(),
            current: a.current,
            photo: face(&a.photo),
        });
        let rows: Vec<_> = rows.collect();
        let others = || rows.iter().filter(|a| !a.current);
        let before = crate::accounts::before().map(|id| id as i32);
        let last = others().find(|a| Some(a.id) == before);
        let last = last.or_else(|| others().next()).cloned();
        let last = last.unwrap_or_else(|| ui::AccountRow {
            id: -1,
            ..Default::default()
        });
        self.bridge(|b| b.set_last_account(last));
        let row = |label: &str, detail: &str, action: String, icon: &str| ui::MenuRow {
            label: label.into(),
            detail: detail.into(),
            action: action.into(),
            icon: icon.into(),
            ..Default::default()
        };
        const PERSON: &str =
            "M 12 4.5 A 3.7 3.7 0 1 0 12 11.9 A 3.7 3.7 0 1 0 12 4.5 M 5 19.5 A 7 7 0 0 1 19 19.5";
        self.bridge(|b| {
            let (mut name, number) = (b.get_me_name(), b.get_me_number());
            if let Some(tray) = self.tray.as_ref().and_then(|t| t.upgrade()) {
                let rows = accounts.iter().map(|a| {
                    let own = if a.current {
                        number.as_str()
                    } else {
                        &a.number
                    };
                    let known = [own, &a.name].into_iter().find(|s| !s.is_empty());
                    ui::TrayAccount {
                        id: a.id as i32,
                        label: known
                            .unwrap_or_else(|| crate::lang::t("Belum ditautkan"))
                            .into(),
                    }
                });
                // With one account there is nothing to choose from.
                let rows: Vec<_> = rows.filter(|_| accounts.len() > 1).collect();
                tray.set_accounts(ModelRc::new(VecModel::from(rows)));
            }
            if name.is_empty() {
                name = crate::lang::t("Profil").into();
            }
            let own = accounts.iter().find(|a| a.current);
            let mut menu = vec![
                ui::MenuRow {
                    photo: own.map(|a| face(&a.photo)).unwrap_or_default(),
                    ..row(&name, &number, "profile".into(), PERSON)
                },
                ui::MenuRow {
                    line: true,
                    hidden: accounts.is_empty(),
                    ..Default::default()
                },
            ];
            for account in accounts.iter().filter(|a| !a.current) {
                let label = match account.name.is_empty() {
                    true => crate::lang::t("Belum ditautkan").to_string(),
                    false => account.name.clone(),
                };
                let action = format!("switch:{}", account.id);
                menu.push(ui::MenuRow {
                    photo: face(&account.photo),
                    ..row(&label, &account.number, action, PERSON)
                });
            }
            // The demo has no accounts.
            if !accounts.is_empty() {
                let add = crate::lang::t("Tambah akun");
                menu.push(row(add, "", "add".into(), "M 12 5 V 19 M 5 12 H 19"));
            }
            // As `ActionMenu` draws them, to put the menu above the picture.
            let tall = |r: &ui::MenuRow| match r {
                r if r.hidden => 0.0,
                r if r.line => 9.0,
                r if !r.detail.is_empty() => 50.0,
                _ => 38.0,
            };
            b.set_account_menu_height(menu.iter().map(tall).sum::<f32>() + 28.0);
            b.set_accounts(ModelRc::new(VecModel::from(rows)));
            b.set_account_menu(ModelRc::new(VecModel::from(menu)));
        });
    }
}

/// The photo of an account; an empty picture without one.
fn face(jpeg: &[u8]) -> Image {
    let picture = (!jpeg.is_empty()).then(|| media::load_avatar(jpeg));
    let picture = picture.flatten();
    picture.map(|p| round_image(&p)).unwrap_or_default()
}

/// The window library takes dropped files only through X11, so under Wayland XWayland is
/// used. `WALRUST_WAYLAND=1` keeps Wayland, without dragging files in.
#[cfg(target_os = "linux")]
fn through_x11() {
    use slint::winit_030::winit::{event_loop::EventLoop, platform::x11::EventLoopBuilderExtX11};

    let set = |name| std::env::var_os(name).is_some_and(|v| !v.is_empty());
    if !set("WAYLAND_DISPLAY") || !set("DISPLAY") || set("WALRUST_WAYLAND") {
        return;
    }
    let mut events = EventLoop::<slint::winit_030::SlintEvent>::with_user_event();
    events.with_x11();
    // Failing leaves what Slint would choose by itself.
    let _ = slint::BackendSelector::new()
        .with_winit_event_loop_builder(events)
        .select();
}

/// Creates the window and starts `backend` on its own thread, which ends after the
/// window is dropped. `desktop` adds the tray icon and notifications.
pub fn start(backend: Box<dyn Backend>, desktop: bool) -> Result<App, Box<dyn std::error::Error>> {
    // Before there is any window.
    #[cfg(target_os = "linux")]
    if desktop {
        through_x11();
    }
    let window = AppWindow::new()?;
    // Wayland and X11 find the icon and the name of the window by this.
    #[cfg(target_os = "linux")]
    if desktop {
        slint::set_xdg_app_id("walrust")?;
    }
    let (commands, receiver) = unbounded_channel();
    let (queue, updates) = mpsc::channel();
    let queue = Queue {
        updates: queue,
        window: window.as_weak(),
        told: Default::default(),
    };
    let pictures = Rc::new(RefCell::new(Pictures {
        commands: commands.clone(),
        window: window.as_weak(),
        shown: HashMap::new(),
        waiting: HashSet::new(),
        failed: HashSet::new(),
        round: HashMap::new(),
        clock: 0,
    }));
    let avatars = Rc::new(RefCell::new(Avatars {
        commands: commands.clone(),
        shown: HashMap::new(),
        waiting: HashSet::new(),
        clock: 0,
    }));
    let stickers = Stickers::new(commands.clone(), window.as_weak());
    let stickers = Rc::new(RefCell::new(stickers));
    let papers = Rc::new(RefCell::new(Papers::default()));
    let restart = Rc::new(Cell::new(false));
    let tray = if desktop { Some(Tray::new()?) } else { None };
    let drawn = Rc::new(RefCell::new(pictures::Drawn::default()));
    let state = Rc::new(RefCell::new(State {
        window: window.as_weak(),
        queue: queue.clone(),
        tray: tray.as_ref().map(|t| t.as_weak()),
        // Without them everything else still works.
        toasts: desktop.then(Toasts::new).and_then(Result::ok),
        notified: HashMap::new(),
        lines: HashMap::new(),
        dropped: vec![],
        away: None,
        pictures: pictures.clone(),
        avatars: avatars.clone(),
        stickers: stickers.clone(),
        shelf: Default::default(),
        sticker_query: String::new(),
        maker: None,
        camera: None,
        used_emoji: vec![],
        emoji_font: None,
        drawn_with: false,
        release: Default::default(),
        update_asked: false,
        restart: restart.clone(),
        map: Default::default(),
        asked: None,
        previews: HashMap::new(),
        info_members: vec![],
        votes_of: None,
        reactions_of: None,
        pack: Default::default(),
        viewing_avatar: None,
        viewer_sharp: false,
        faces: vec![],
        settings: Default::default(),
        hidden: false,
        zoomed: Cell::new(100),
        marks: Default::default(),
        selecting: false,
        found: vec![],
        find: None,
        found_at: 0,
        opened_unread: 0,
        presence: HashMap::new(),
        group_names: HashMap::new(),
        updates_seen: vec![],
        story: None,
        open_communities: Default::default(),
        posting: Default::default(),
        guard: guard::Guard::new(),
        mini: Default::default(),
        crowd: Default::default(),
        begin: begin::Begin::new(),
        leaving: None,
        arriving: None,
        rings: vec![],
        talking: false,
        talking_to_one: false,
        page: Default::default(),
        peek: Default::default(),
        ringing: HashSet::new(),
        ai_ready: false,
        me: String::new(),
        new_wallpaper: false,
        attachments: vec![],
        filter: Default::default(),
        starred_in: None,
        player: None,
        film: None,
        frames: Default::default(),
        call_faces: Default::default(),
        seen: false,
        speed: 1.,
        recorder: None,
        viewing: None,
        gallery: vec![],
        reading: None,
        cinema: None,
        papers: papers.clone(),
        picking: None,
        shared: vec![],
        finding: 0,
        people: vec![],
        start_first: None,
        privacy: vec![],
        to_open: None,
        link: None,
        link_text: None,
        online: false,
        start_for: 0,
        calls: vec![],
        favorites: vec![],
        call_query: String::new(),
        logged_out: false,
        commands,
        updates,
        chats: vec![],
        results: vec![],
        query: String::new(),
        current: String::new(),
        messages: vec![],
        index: vec![],
        compose: Compose::New,
        typing: HashMap::new(),
        focused: false,
        visits: 0,
        drawn: drawn.clone(),
        members: None,
        offered: vec![],
        mentioned: vec![],
        tags: vec![],
        writing: Default::default(),
        linked: String::new(),
        forward: None,
        to_revoke: None,
        older_blocked: true,
        complete: false,
        scroll_to_end: false,
    }));
    connect(&window, &state);
    let small = pictures.clone();
    window
        .global::<Bridge>()
        .on_thumb(move |id, _| small.borrow_mut().thumb(id));
    window
        .global::<Bridge>()
        .on_picture(move |id, _| pictures.borrow_mut().get(id));
    window
        .global::<Bridge>()
        .on_avatar(move |id, _| avatars.borrow_mut().get(&id));
    window
        .global::<Bridge>()
        .on_paper_page(move |page, width, _| papers.borrow_mut().get(page, width));
    window
        .global::<Bridge>()
        .on_fine(move |photo, w, h, whole, corner| {
            drawn.borrow_mut().get(&photo, (w, h), whole, corner)
        });
    window
        .global::<Bridge>()
        .on_fine_part(|photo, x, y, w, h, width, height| {
            pictures::fine_part(&photo, (x, y, w, h), (width, height))
        });
    window
        .global::<Bridge>()
        .on_sticker(move |id, side, _, _| Stickers::get(&stickers, id, side));
    window
        .global::<Bridge>()
        .set_version(env!("CARGO_PKG_VERSION").into());
    let bridge = window.global::<Bridge>();
    let papers = crate::story::PAPERS.map(|p| actions::color(p.color));
    bridge.set_story_colors(ModelRc::new(VecModel::from(papers.to_vec())));
    bridge.set_story_fonts(ModelRc::new(VecModel::from(crate::story::FONTS.to_vec())));
    let fonts = extras::FONTS.map(slint::SharedString::from);
    bridge.set_linux(cfg!(target_os = "linux"));
    // Windows has its bar already. Not for tests and screenshots, which have no desktop.
    bridge.set_own_frame(desktop && cfg!(target_os = "linux"));
    bridge.set_platform(crate::lang::platform().into());
    state.borrow().show_accounts();
    bridge.set_fonts(ModelRc::new(VecModel::from(fonts.to_vec())));
    state.borrow().name_choices();
    // In colour from the start; a font of the user's own comes later, with the settings.
    if cfg!(target_os = "linux") {
        crate::emoji::use_font(None);
    }
    #[cfg(windows)]
    crate::emoji::read_chinese(false);
    if let Some(tray) = &tray {
        let show = queue.clone();
        tray.on_open(move || show.send(UiUpdate::Show(None)));
        let choosing = state.clone();
        tray.on_open_account(move |id| choosing.borrow_mut().open_account(id));
        tray.on_quit(|| {
            let _ = slint::quit_event_loop();
        });
        let closing = state.clone();
        window.window().on_close_requested(move || {
            let mut state = closing.borrow_mut();
            // Logged out there is nothing to wait for in the background.
            let stays = state.settings.keep_running && state.settings.tray;
            if state.logged_out || !stays {
                let _ = slint::quit_event_loop();
            }
            state.set_focus(false);
            if state.camera.is_some() {
                state.close_camera();
            }
            // Whoever closes the window does not expect to be filmed, nor their screen to be
            // seen. The call goes on.
            if state.crowd.shares {
                state.send(Command::ShareScreen(None));
            }
            state.send(Command::Film(false));
            // Nor goes a video on that nobody sees.
            state.close_film();
            if state.story.is_some() {
                state.close_story();
            }
            // Once it is hidden, a video call can go on in the small one.
            let hidden = closing.clone();
            slint::Timer::single_shot(std::time::Duration::ZERO, move || {
                if let Ok(mut state) = hidden.try_borrow_mut() {
                    state.follow_mini();
                }
            });
            slint::CloseRequestResponse::HideWindow
        });
    }
    let focus = state.clone();
    let mut pointer = slint::LogicalPosition::default();
    // The left click before this one, which a second one soon after makes a double click.
    let mut clicked: Option<(std::time::Instant, slint::LogicalPosition)> = None;
    window.window().on_winit_window_event(move |w, event| {
        match event {
            WindowEvent::CursorMoved { position, .. } => {
                let position = slint::PhysicalPosition::new(position.x as i32, position.y as i32);
                pointer = position.to_logical(w.scale_factor());
            }
            // Menus open wherever the click lands, also on links and photos.
            WindowEvent::MouseInput {
                state: ElementState::Released,
                button: MouseButton::Right,
                ..
            } => {
                let (state, at) = (focus.clone(), pointer);
                slint::Timer::single_shot(std::time::Duration::ZERO, move || {
                    let state = state.borrow();
                    // Nothing behind the lock takes clicks.
                    if !state.guard.locked {
                        state.bridge(|b| right_click(&b, at));
                    }
                });
            }
            // Seen here, because words that can be selected keep their clicks to themselves.
            WindowEvent::MouseInput {
                state: ElementState::Released,
                button: MouseButton::Left,
                ..
            } => {
                let again = clicked.is_some_and(|(when, at)| {
                    when.elapsed() < std::time::Duration::from_millis(500)
                        && (at.x - pointer.x).abs() < 10.0
                        && (at.y - pointer.y).abs() < 10.0
                });
                clicked = (!again).then(|| (std::time::Instant::now(), pointer));
                if again {
                    let (state, at) = (focus.clone(), pointer);
                    slint::Timer::single_shot(std::time::Duration::ZERO, move || {
                        let state = state.borrow();
                        if !state.guard.locked {
                            state.bridge(|b| double_click(&b, at));
                        }
                    });
                }
            }
            // Windows sets its own scale again.
            WindowEvent::Resized(_)
            | WindowEvent::ScaleFactorChanged { .. }
            | WindowEvent::Focused(true) => {
                let state = focus.clone();
                // The button of our own bar follows, whoever changed the size.
                let large = w.with_winit_window(|w| w.is_maximized());
                slint::Timer::single_shot(std::time::Duration::ZERO, move || {
                    if let Ok(mut state) = state.try_borrow_mut() {
                        if let Some(large) = large {
                            state.bridge(|b| b.set_window_large(large));
                        }
                        state.fit_zoom();
                        state.follow_mini();
                    }
                });
            }
            WindowEvent::KeyboardInput { event: key, .. }
                if key.state == ElementState::Pressed
                    && key.logical_key == Key::Named(NamedKey::Escape) =>
            {
                // What had the keys may be gone from the window; then nothing hears this.
                let heard = w_heard(&focus);
                let state = focus.clone();
                slint::Timer::single_shot(std::time::Duration::ZERO, move || {
                    if w_heard(&state) == heard {
                        escape_unheard(&state);
                    }
                });
            }
            _ => {}
        }
        let input = matches!(
            event,
            WindowEvent::CursorMoved { .. }
                | WindowEvent::KeyboardInput { .. }
                | WindowEvent::MouseWheel { .. }
        );
        // Busy means that something is being done anyway.
        if let (true, Ok(mut state)) = (input, focus.try_borrow_mut()) {
            state.used();
        }
        if let WindowEvent::Focused(focused) = event {
            // Windows can report this while we are in the middle of something else.
            let (focus, focused) = (focus.clone(), *focused);
            slint::Timer::single_shot(std::time::Duration::ZERO, move || {
                focus.borrow_mut().set_focus(focused);
            });
        }
        // Windows reports several files one by one.
        let hovering = matches!(event, WindowEvent::HoveredFile(_));
        if hovering
            || matches!(
                event,
                WindowEvent::HoveredFileCancelled | WindowEvent::DroppedFile(_)
            )
        {
            let (state, event) = (focus.clone(), event.clone());
            slint::Timer::single_shot(std::time::Duration::ZERO, move || {
                let mut state = state.borrow_mut();
                let open = !state.guard.locked;
                state.bridge(|b| b.set_dropping(hovering && open));
                if let (WindowEvent::DroppedFile(file), true) = (event, open) {
                    state.dropped_file(file);
                }
            });
        }
        EventResult::Propagate
    });
    let shower = queue.clone();
    let thread = std::thread::Builder::new()
        .name("backend".into())
        .spawn(move || {
            backend.run(receiver, Arc::new(move |update| queue.send(update)));
        })?;
    state.borrow().show_settings();
    state.borrow().send(Command::LoadSettings);
    // Before anything that could be seen.
    state.borrow().send(Command::LoadLock);
    state.borrow().send(Command::LoadChats);
    state.borrow().send(Command::LoadCalls);
    state.borrow().send(Command::LoadAi);
    state.borrow().send(Command::Wallpaper(None));
    state.borrow().send(Command::LoadEmoji);
    state.borrow().send(Command::LoadStickers);
    state.borrow().send(Command::LoadStatuses);
    Ok(App {
        window,
        tray,
        queue: shower,
        backend: thread,
        state: Rc::downgrade(&state),
        restart,
        _looks: desktop.then(|| extras::look_daily(&state)),
    })
}

/// How many keys something in the window has heard.
fn w_heard(state: &Rc<RefCell<State>>) -> Option<i32> {
    let state = state.try_borrow().ok()?;
    let window = state.window.upgrade()?;
    Some(window.global::<ui::Theme>().get_heard())
}

/// Closes what is on top, or gives the keys back to what should have them and tries again.
fn escape_unheard(state: &Rc<RefCell<State>>) {
    let Ok(mut s) = state.try_borrow_mut() else {
        return;
    };
    if s.guard.locked || s.close_top() {
        return;
    }
    s.focus_back();
    let window = s.window.clone();
    // Not before it has the keys.
    slint::Timer::single_shot(std::time::Duration::from_millis(40), move || {
        if let Some(w) = window.upgrade() {
            let text: slint::SharedString = slint::platform::Key::Escape.into();
            use slint::platform::WindowEvent as Event;
            w.window()
                .dispatch_event(Event::KeyPressed { text: text.clone() });
            w.window().dispatch_event(Event::KeyReleased { text });
        }
    });
}

#[doc(hidden)]
pub fn right_click(b: &Bridge, at: slint::LogicalPosition) {
    b.set_right_x(at.x);
    b.set_right_y(at.y);
    b.set_right_clicks(b.get_right_clicks().wrapping_add(1));
}

#[doc(hidden)]
pub fn double_click(b: &Bridge, at: slint::LogicalPosition) {
    b.set_double_x(at.x);
    b.set_double_y(at.y);
    b.set_double_clicks(b.get_double_clicks().wrapping_add(1));
}

/// As if these photos were picked in the file dialog; for the screenshot run.
#[doc(hidden)]
pub fn attach_for_test(window: &AppWindow, files: Vec<PathBuf>) {
    window
        .global::<Bridge>()
        .invoke_attach_files(ModelRc::new(VecModel::from(
            files
                .iter()
                .map(|f| f.display().to_string().into())
                .collect::<Vec<slint::SharedString>>(),
        )));
}
