//! The real backend: connects this PC straight to WhatsApp. All use of the protocol
//! library is inside this folder. Message text, numbers and pairing codes are never logged.
mod account;
mod agent;
mod avatars;
mod business;
mod calls;
mod cards;
mod communities;
mod contacts;
mod files;
mod group_calls;
pub(super) mod groups;
mod helper;
mod ingest;
mod net;
mod outbox;
mod polls;
mod status;
mod stickers;
#[cfg(test)]
mod tests;
mod transfers;

use super::{Backend, Updates, handle_local};
use crate::lang::t;
use crate::media;
use crate::model::{
    Business, ChatAction, Command, Connection, HistoryPart, Info, Kind, Look, Media, Member,
    Mention, Message, MessageKey, NewMessage, Picture, Preview, STATUS, Status, Trouble, UiUpdate,
    Update,
};
use crate::say;
use crate::store::{Avatar, Store, mention_token, replace_word};
use groups::change_group;
use ingest::{Effects, Ingest};
use outbox::{Change, Job, Quoted};
use rusqlite::Result;
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tokio::sync::{Semaphore, mpsc, oneshot};
use tokio::time::{Instant, timeout};
use whatsapp_rust::prelude::*;
use whatsapp_rust::types::events::ConnectFailureReason;
use whatsapp_rust::wacore::iq::business::BusinessProfile;
use whatsapp_rust::wacore::store::device::DevicePropsOverride;
use whatsapp_rust::wacore::types::presence::{ChatActivity, ReceiptType};
use whatsapp_rust::wacore_binary::JidExt;
use whatsapp_rust::waproto::whatsapp as wa;
use whatsapp_rust::{AppStateResyncMode, WAPatchName};

/// Fast bursts, such as history sync, reach the UI at most this often.
const UI_INTERVAL: Duration = Duration::from_millis(100);
/// Phones repeat "typing" about every 10 seconds and may never say it stopped.
const TYPING_SHOWN: Duration = Duration::from_secs(15);
const TYPING_REPEAT: Duration = Duration::from_secs(8);
const TYPING_PAUSE: Duration = Duration::from_secs(4);
/// Messages from while we were away come one by one; this long after the last they are told.
const MISSED_PAUSE: Duration = Duration::from_secs(2);
/// Between two times that the user asks to connect at once.
const RECONNECT_PAUSE: Duration = Duration::from_secs(10);
/// After this it is said again that there is no connection.
const RECONNECT_WAIT: Duration = Duration::from_secs(8);
/// How often the network is looked at while there is no connection.
const LOOK_AROUND: Duration = Duration::from_secs(4);
/// Most connections come back sooner than this, so only then it is told why there is none.
const PATIENCE: Duration = Duration::from_secs(15);
/// The library waits up to 15 minutes between its tries, which is meant for a server that
/// turns us away. While no server answers at all, it is asked to try again after this.
const HURRY: Duration = Duration::from_secs(45);
/// Before a session that ended for no known reason starts again, each time longer.
const AGAIN: [u64; 5] = [5, 20, 60, 120, 300];
/// An app that was just closed, replaced by a new version or left for another account may
/// need a moment to let go of its data. It ends after 12 seconds at the latest.
const LET_GO: Duration = Duration::from_secs(13);
/// Between two times the window hears how many chats came.
const COUNTED: Duration = Duration::from_millis(100);
/// Between two tries to open the data.
const REOPEN: Duration = Duration::from_secs(5);
const PURGE_INTERVAL: Duration = Duration::from_secs(60);
/// How long the list of our groups holds; changes are told anyway.
const GROUPS_FRESH: Duration = Duration::from_secs(60 * 60);
/// How long a profile photo is taken to be current, in seconds. Changes are usually
/// reported at once.
const AVATAR_FRESH: i64 = 24 * 60 * 60;
/// WhatsApp deletes files after a few weeks. Older ones are uploaded again when forwarded.
const FILE_KEPT: i64 = 14 * 24 * 60 * 60;

pub struct WaBackend {
    folder: PathBuf,
    look: Option<Look>,
}

impl WaBackend {
    /// `folder` holds the login session and the chat history; nothing is stored elsewhere.
    pub fn new(folder: PathBuf) -> Self {
        Self { folder, look: None }
    }

    /// For an account that is new here: it begins with this look.
    pub fn looking_like(self, look: Option<Look>) -> Self {
        Self { look, ..self }
    }
}

impl Backend for WaBackend {
    fn run(self: Box<Self>, commands: mpsc::UnboundedReceiver<Command>, updates: Updates) {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("net")
            .enable_all()
            .build();
        let result = match &runtime {
            Ok(runtime) => {
                runtime.block_on(keep_running(&self.folder, self.look, commands, &updates));
                Ok(())
            }
            Err(e) => Err(e.to_string()),
        };
        if let Err(e) = result {
            updates(UiUpdate::NotStarted(e));
        }
        if let Ok(runtime) = runtime {
            runtime.shutdown_timeout(Duration::from_secs(2));
        }
    }
}

/// The app was called Enteng at first. Moves its session and history to the new folder.
fn adopt_old_data(folder: &Path) -> Result<(), String> {
    let old = folder.with_file_name("Enteng");
    if folder.exists() || !old.exists() {
        return Ok(());
    }
    // Fails while the old app is open. Starting empty instead would strand the session.
    std::fs::rename(&old, folder).map_err(|e| {
        say!(
            "Tutup dulu aplikasi Enteng, lalu buka ulang Walrust. ({e})",
            e
        )
    })
}

/// Only one process may use a session, or WhatsApp keeps disconnecting both.
#[cfg(windows)]
fn lock(folder: &Path) -> std::io::Result<std::fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .open(folder.join("walrust.lock"))
}

#[cfg(target_os = "linux")]
fn lock(folder: &Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::PermissionsExt;
    // Nobody else may look at the chats or the files in them.
    std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o700))?;
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(folder.join("walrust.lock"))?;
    file.try_lock()?;
    Ok(file)
}

/// The font for emoji that the user picked. It says nothing about them, so it stays.
const EMOJI_FONT: &str = "emoji.ttf";
/// The login session with WhatsApp.
const SESSION: &str = "session.db";
/// Next to the history, which is emptied, and the media folder.
const PERSONAL: [&str; 6] = [
    SESSION,
    "session.db-wal",
    "session.db-shm",
    crate::accounts::CARD,
    "ai.key",
    transfers::WALLPAPER,
];

fn media_folder(folder: &Path) -> PathBuf {
    folder.join("media")
}

/// Deletes the login session, the API key and all photos and documents. The session's database may need a moment to close.
async fn delete_session(folder: &Path) -> std::io::Result<()> {
    crate::accounts::forget(folder);
    let mut tries = 0;
    loop {
        let failed = PERSONAL
            .iter()
            .filter_map(|f| std::fs::remove_file(folder.join(f)).err())
            .find(|e| e.kind() != std::io::ErrorKind::NotFound);
        match failed {
            None => break,
            Some(e) if tries == 20 => return Err(e),
            Some(_) => {
                tries += 1;
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        }
    }
    match std::fs::remove_dir_all(media_folder(folder)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// What the user asked for. While the data cannot be opened it waits here.
struct Orders {
    held: VecDeque<Command>,
    next: mpsc::UnboundedReceiver<Command>,
}

impl Orders {
    /// `None` once the window is closed.
    async fn recv(&mut self) -> Option<Command> {
        match self.held.pop_front() {
            Some(command) => Some(command),
            None => self.next.recv().await,
        }
    }

    /// Waits until the user asks to try again, or for `time`. Returns whether the window
    /// is still open.
    async fn pause(&mut self, time: Duration) -> bool {
        let until = Instant::now() + time;
        loop {
            match tokio::time::timeout_at(until, self.next.recv()).await {
                Ok(Some(Command::Reconnect)) | Err(_) => return true,
                Ok(Some(command)) => self.held.push_back(command),
                Ok(None) => return false,
            }
        }
    }
}

/// Whatever keeps the data from being opened can pass, so it is tried again until the
/// window is closed.
async fn keep_running(
    folder: &Path,
    mut look: Option<Look>,
    commands: mpsc::UnboundedReceiver<Command>,
    updates: &Updates,
) {
    let mut orders = Orders {
        held: VecDeque::new(),
        next: commands,
    };
    let mut told = String::new();
    while let Err(problem) = run(folder, &mut look, &mut orders, updates).await {
        updates(UiUpdate::Connection(Connection::Offline(Trouble::Unknown)));
        if problem != told {
            told.clone_from(&problem);
            updates(UiUpdate::NotStarted(problem));
        }
        if !orders.pause(REOPEN).await {
            break;
        }
    }
}

/// Waits a moment for a Walrust that is just closing.
async fn lock_soon(folder: &Path, wait: Duration) -> Result<std::fs::File, String> {
    let until = Instant::now() + wait;
    loop {
        match lock(folder) {
            Ok(lock) => return Ok(lock),
            Err(_) if Instant::now() < until => {
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
            Err(_) => {
                return Err(
                    t("Walrust sudah terbuka di jendela lain. Tutup salah satunya.").into(),
                );
            }
        }
    }
}

async fn run(
    folder: &Path,
    look: &mut Option<Look>,
    commands: &mut Orders,
    updates: &Updates,
) -> Result<(), String> {
    adopt_old_data(folder)?;
    std::fs::create_dir_all(folder).map_err(|e| say!("Folder data tidak bisa dibuat: {e}", e))?;
    let _lock = lock_soon(folder, LET_GO).await?;
    crate::vault::unlock(folder)?;
    let database = |e: rusqlite::Error| say!("Riwayat chat tidak bisa dibuka: {e}", e);
    let mut store = Store::open(&folder.join("messages.db")).map_err(database)?;
    // Left behind when the PC or the app stopped in the middle of logging out.
    let marker = folder.join("logout");
    if marker.exists() {
        store.wipe().map_err(database)?;
        delete_session(folder)
            .await
            .map_err(|e| say!("Sesi lama tidak bisa dihapus: {e}", e))?;
        let _ = std::fs::remove_file(&marker);
    }
    if let Some(look) = look.take() {
        let settings = store.settings().map_err(database)?.with_look(look);
        store.save_settings(&settings).map_err(database)?;
    }
    files::delete_unfinished(&media_folder(folder));
    let mut past = Past::default();
    loop {
        let end = session(folder, &mut store, commands, updates, &mut past).await?;
        past.doubted = end == End::Doubted;
        past.outdated = end == End::Outdated;
        match end {
            End::Closed => return Ok(()),
            End::Restart | End::Doubted | End::Outdated => {}
            End::LoggedOut => {
                let failed = |e: String| {
                    say!(
                        "Data lokal belum terhapus semua: {e}. Buka ulang Walrust.",
                        e
                    )
                };
                let _ = std::fs::write(&marker, "");
                store.wipe().map_err(|e| failed(e.to_string()))?;
                updates(UiUpdate::Connection(Connection::LoggedOut));
                delete_session(folder)
                    .await
                    .map_err(|e| failed(e.to_string()))?;
                let _ = std::fs::remove_file(&marker);
            }
        }
    }
}

#[derive(Debug, PartialEq)]
enum End {
    /// The window was closed.
    Closed,
    /// Connect again with the same session.
    Restart,
    LoggedOut,
    /// WhatsApp says we are logged out. All data goes with that, so it is asked again.
    Doubted,
    /// WhatsApp says our version is too old, so the current one is looked up first.
    Outdated,
}

/// What a session has to know about those before it.
#[derive(Clone, Debug, Default)]
struct Past {
    /// WhatsApp said that we are logged out, and we are asking once more.
    doubted: bool,
    /// WhatsApp wanted a newer version, and we come with the current one.
    outdated: bool,
    /// Sessions in a row that ended for no known reason.
    ends: usize,
    /// When the user last asked to connect at once.
    pushed: Option<Instant>,
    /// The number to link with, once WhatsApp talks to us.
    number: Option<crate::model::Secret>,
    /// The history of a phone that was linked since the start, until all of it is here.
    coming: Option<Coming>,
}

/// What reaches the engine from the network, in order.
pub(crate) enum From {
    /// Answered once the messages are safely stored; only then does WhatsApp forget them.
    Messages(Vec<InboundMessage>, oneshot::Sender<bool>),
    Event(Arc<Event>),
    SendFailed(String),
    /// A reaction that was shown already could not be sent.
    Unreacted {
        target: MessageKey,
        sent: String,
        before: String,
    },
    Changed(MessageKey, Change),
    ReadsSent(String, u32),
    /// The authors of these statuses know that we looked.
    ViewsSent(Vec<String>),
    Problem(String),
    /// A file of ours is ready to be queued.
    Prepared(Box<Outgoing>),
    /// The source of an uploaded file, or `None` if that failed.
    Uploaded {
        row: i64,
        id: String,
        source: Option<Vec<u8>>,
    },
    /// The source that was asked for, then the name of the downloaded file and its new source,
    /// or `None` if that failed.
    Fetched(i64, Vec<u8>, Option<(String, Option<Vec<u8>>)>),
    /// `None` if the file could not be read as a photo.
    Decoded(i64, Option<Picture>),
    /// The user asked to connect some time ago.
    StillAway,
    /// The library stopped for good; it connects no more in this session.
    Ended,
    /// What the page of a link says, if anything.
    Looked(String, Option<Preview>),
    Carded(MessageKey, Preview),
    /// The map for a message, if it could be drawn.
    Mapped(i64, Option<Vec<u8>>),
    /// The sharper picture of a card, if it could be downloaded.
    Sharper(i64, u32, Option<Vec<u8>>),
    /// `None` if it could not be found out.
    Avatar(String, Option<avatars::Found>),
    AvatarFull(String, Option<Picture>),
    Resynced,
    /// WhatsApp accepted it.
    ChatChanged(String, ChatAction),
    Starred(MessageKey, bool),
    DeletedForMe(MessageKey),
    /// What someone writes about themselves, if it was found out, whether we blocked them,
    /// and what they tell if they are a business.
    About(String, Option<String>, bool, Option<Box<BusinessProfile>>),
    /// A number that is on WhatsApp, and the other id of that account.
    Found(Jid, Option<Jid>),
    /// The phone took over a new name; empty if it was removed.
    ContactKept(String, String),
    SecurityCode(String, [String; 2]),
    /// Or why there is no call.
    CallUp(
        u64,
        std::result::Result<Box<whatsapp_rust::voip::CallHandle>, &'static str>,
    ),
    CallStage(u64, crate::model::Stage),
    CallDown(u64),
    /// The first picture of the other side is there.
    CallSees(u64),
    CallTold(u64, whatsapp_rust::voip::CallEvent),
    /// The other side is to send a whole picture, as those that build on others are no use.
    CallLost(u64),
    /// Our camera is off again: it does not work, or nobody wanted to see it.
    CallBlind(u64, &'static str),
    /// Our screen is not shown any more, though nobody asked for that here.
    ShareOver(u64, &'static str),
    /// The link of a call that was made, or `None` if that failed.
    CallLinked(Option<String>),
    /// What a link leads to, and who made it.
    LinkSeen {
        url: String,
        video: bool,
        creator: Jid,
        link: group_calls::Link,
    },
    /// Who is in the call has to be looked up again.
    CallPeople(u64),
    Meta(Jid),
    Linked(Jid, Jid),
    PollMade(polls::Made),
    Voted(MessageKey, Vec<String>, i64),
    Account(account::Account),
    AccountChanged,
    Profile {
        about: Option<String>,
        username: Option<String>,
    },
    Named(String),
    PhotoSaved(Option<String>),
    /// A contact of ours that was sent: chat, id and words.
    Made(String, String, String),
    /// For the UI as it is.
    Told(Vec<UiUpdate>),
    Invite(String),
    /// A group just made or joined.
    Joined(String, String),
    Channels(Vec<(String, String)>),
    Posts(String, Vec<status::Post>),
    Groups(Vec<Joined>),
    /// A community: id, description and groups.
    Branches(String, String, Vec<crate::model::Branch>),
    /// Id and name of a new one.
    CommunityMade(String, String),
    /// A new sticker, and the chat to send it to.
    StickerMade(Result<Box<crate::sticker::Made>, String>, Option<String>),
    /// The name of a downloaded sound of a sticker, or `None` if that failed.
    SoundFetched(i64, Option<String>),
    Group(Box<whatsapp_rust::GroupMetadata>),
    /// Who asked to join this group, and their numbers.
    Requests(String, Vec<(Jid, Option<Jid>)>),
    /// Several, and the sizes of those that are too large to be told in full.
    ManyGroups(Vec<whatsapp_rust::GroupMetadata>, Vec<(String, u32)>),
    /// Whether WhatsApp confirmed that this device was unlinked.
    LoggedOut(bool),
}

/// A group we are in.
pub(crate) struct Joined {
    pub id: String,
    pub name: String,
    /// If WhatsApp said so.
    pub members: Option<u32>,
    pub parent: String,
    pub community: crate::model::Community,
}

/// A message of ours before it is stored.
pub(crate) struct Outgoing {
    chat: String,
    kind: Kind,
    body: String,
    mentions: Vec<String>,
    quoted_id: Option<String>,
    forwarded: bool,
    media: Option<Media>,
}

/// What to do with a file once it is on disk.
#[derive(PartialEq)]
enum Then {
    Show {
        side: u32,
        full: bool,
    },
    Open,
    Play,
    Save(PathBuf),
    /// Under this name in a folder, unless it is there already.
    SaveIn(PathBuf, String),
    /// A photo, to the clipboard.
    Copy,
    /// Only have it here.
    Keep,
    /// Write down what is said.
    Hear,
    /// Tell which pack this sticker is from.
    Pack,
}

enum History {
    Chat(Box<wa::Conversation>),
    Rest(Box<wa::HistorySync>),
    /// All of this part was unpacked: its kind, and how far the phone says it is.
    Part(i32, Option<u32>),
}

/// How far the history is after a part of this kind. The first one, with the newest
/// chats, can already say that it is complete, which is true only of itself.
fn part_told(kind: i32, percent: Option<u32>) -> (Option<u32>, bool) {
    use wa::message::HistorySyncType as Kind;
    if kind == Kind::NO_HISTORY as i32 {
        return (None, true);
    }
    let main = kind == Kind::RECENT as i32 || kind == Kind::FULL as i32;
    let percent = percent.filter(|_| main).map(|p| p.min(100));
    (percent, percent == Some(100))
}

struct Hook(mpsc::UnboundedSender<From>);

#[whatsapp_rust::async_trait]
impl whatsapp_rust::InboundDurabilityHook for Hook {
    async fn on_messages(
        &self,
        _: Arc<Client>,
        batch: &[InboundMessage],
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let (done, stored) = oneshot::channel();
        self.0
            .send(From::Messages(batch.to_vec(), done))
            .map_err(|_| "closing")?;
        if stored.await? {
            Ok(())
        } else {
            Err("not stored".into())
        }
    }
}

struct Forward(mpsc::UnboundedSender<From>);

impl EventHandler for Forward {
    fn handle_event(&self, event: Arc<Event>) {
        // Fails only while closing.
        let _ = self.0.send(From::Event(event));
    }
}

/// Unpacks history one chat at a time, so a large one never sits in memory whole.
fn unpack_history(events: std::sync::mpsc::Receiver<Arc<Event>>, out: mpsc::Sender<History>) {
    for event in events {
        let Event::HistorySync(sync) = &*event else {
            continue;
        };
        let mut stream = sync.stream();
        while let Ok(Some(chat)) = stream.next_conversation() {
            if out.blocking_send(History::Chat(Box::new(chat))).is_err() {
                return;
            }
        }
        if let Ok(rest) = stream.remainder()
            && out.blocking_send(History::Rest(Box::new(rest))).is_err()
        {
            return;
        }
        let part = History::Part(sync.sync_type(), sync.progress());
        if out.blocking_send(part).is_err() {
            return;
        }
    }
}

async fn session(
    folder: &Path,
    store: &mut Store,
    commands: &mut Orders,
    updates: &Updates,
    past: &mut Past,
) -> Result<End, String> {
    let path = folder.join(PERSONAL[0]);
    let path = path
        .to_str()
        .ok_or(t("Nama folder data tidak didukung."))?
        .to_string();
    let failed = |e: String| say!("Sesi WhatsApp tidak bisa dibuka: {e}", e);
    let sessions = SqliteStore::open(&path)
        .await
        .map_err(|e| failed(e.to_string()))?;
    let (inbox, mut from) = mpsc::unbounded_channel();
    let way = Arc::new(net::Way::default());
    let mut builder = Bot::builder()
        .with_backend(sessions)
        .with_transport_factory(net::transport(&way))
        .with_http_client(net::Http::new(folder.to_owned()))
        .with_inbound_durability_hook(Hook(inbox.clone()))
        .with_event_handler(Forward(inbox.clone()))
        // Appearing online all day would silence the phone's notifications.
        .with_presence_policy(whatsapp_rust::PresencePolicy::Manual)
        // The name in the list of linked devices on the phone.
        .with_device_props(DevicePropsOverride::new().with_os(if cfg!(windows) {
            "Windows"
        } else {
            "Linux"
        }));
    if past.outdated
        && let Some(version) = net::newest_version(folder.to_owned()).await
    {
        builder = builder.with_version(version);
    }
    let bot = builder.build().await.map_err(|e| failed(e.to_string()))?;
    let client = bot.client();
    let released = client.store_release();
    updates(UiUpdate::Connection(match client.pn() {
        Some(_) => Connection::Connecting,
        None => Connection::LoggedOut,
    }));
    let (jobs, queue) = mpsc::unbounded_channel();
    let worker = tokio::spawn(outbox::run(client.clone(), queue, inbox.clone()));
    let (wanted, faces) = mpsc::unbounded_channel();
    let faces = tokio::spawn(avatars::run(client.clone(), faces, inbox.clone()));
    let (history_events, events) = std::sync::mpsc::channel();
    let (unpacked, mut history) = mpsc::channel(2);
    std::thread::Builder::new()
        .name("history".into())
        .spawn(move || unpack_history(events, unpacked))
        .map_err(|e| e.to_string())?;

    let mut engine = Engine::new(store, updates);
    engine.folder = media_folder(folder);
    engine.home = folder.to_owned();
    engine.past = past.clone();
    engine.load_ai();
    engine.describe_stickers().map_err(|e| e.to_string())?;
    // Left behind if the app was closed while looking at updates.
    engine.forget_status_files().map_err(|e| e.to_string())?;
    engine.network = Some(Network {
        client,
        decoding: Arc::new(Semaphore::new(3)),
        unrolling: Arc::new(Semaphore::new(2)),
        jobs,
        avatars: wanted,
        inbox: inbox.clone(),
        history: history_events,
        way,
    });
    // Known before there is a connection.
    engine.show_me().map_err(|e| e.to_string())?;
    engine.emoji_font(None);
    let mut handle = bot.spawn();
    let mut over = false;
    let end = loop {
        let next = engine.next_tick();
        let result = tokio::select! {
            _ = &mut handle, if !over => {
                over = true;
                // After what it still told, which can say why.
                let _ = inbox.send(From::Ended);
                Ok(())
            }
            command = commands.recv() => match command {
                Some(command) => engine.command(command),
                None => break End::Closed,
            },
            Some(input) = from.recv() => engine.input(input),
            Some(part) = history.recv() => engine.history(part),
            () = tokio::time::sleep_until(next) => Ok(()),
        };
        let result = result.and_then(|()| {
            let time = engine.server_now();
            engine.tick(Instant::now(), time)
        });
        if let Err(e) = result {
            updates(UiUpdate::Error(say!("Database error: {e}", e)));
        }
        if let Some(end) = engine.end.take() {
            break end;
        }
    };
    // Nobody would take a call from the screen, or end it, after this.
    engine.hang_up();
    engine.stop_ringing();
    *past = engine.past.clone();
    // Unanswered batches fail here, so WhatsApp delivers them again next time.
    drop((from, history));
    engine.network = None;
    worker.abort();
    faces.abort();
    let _ = timeout(Duration::from_secs(5), handle.shutdown()).await;
    let _ = timeout(Duration::from_secs(5), released.wait()).await;
    Ok(end)
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

struct Network {
    client: Arc<Client>,
    jobs: mpsc::UnboundedSender<Job>,
    avatars: mpsc::UnboundedSender<avatars::Wanted>,
    inbox: mpsc::UnboundedSender<From>,
    history: std::sync::mpsc::Sender<Arc<Event>>,
    way: Arc<net::Way>,
    /// A decoded photo can take 100 MB for a moment, so only a few at a time.
    decoding: Arc<Semaphore>,
    /// The same for stickers that move.
    unrolling: Arc<Semaphore>,
}

/// The history of a phone that was just linked, as far as it is stored.
#[derive(Clone, Debug, Default)]
struct Coming {
    /// Their ids: one chat can be in several parts.
    chats: HashSet<String>,
    /// When the window last heard of it.
    told: Option<Instant>,
}

/// Decides what every command and event does. `network` is absent in tests.
struct Engine<'a> {
    store: &'a mut Store,
    updates: &'a Updates,
    network: Option<Network>,
    me: Vec<String>,
    online: bool,
    focused: bool,
    logging_out: bool,
    past: Past,
    /// How far WhatsApp's clock is ahead of this PC's, in seconds.
    clock_skew: i64,
    changed: BTreeSet<String>,
    shown_at: Instant,
    purge_at: Instant,
    typing: HashMap<(String, String), Instant>,
    /// Chat we are writing in, when we last typed and when we last said so.
    writing: Option<(String, Instant, Instant)>,
    /// Already handed to the outbox since the last disconnect.
    sending: HashSet<String>,
    asked: HashSet<String>,
    watched: HashSet<String>,
    /// Where all data is.
    home: PathBuf,
    /// Privacy settings were asked for before there was a connection.
    wants_account: bool,
    ai_key: Option<crate::model::Secret>,
    /// Photos and documents.
    folder: PathBuf,
    fetching: HashMap<i64, Vec<Then>>,
    /// Why WhatsApp ended the session, if only the user can change that.
    stopped: Option<Trouble>,
    /// The library stopped for good: only another session can connect.
    over: bool,
    /// A code for the phone was shown, so WhatsApp talks to us.
    codes_there: bool,
    /// They ran out; the user asks for more.
    codes_over: bool,
    /// When another session is to start by itself.
    again_at: Option<Instant>,
    /// Since when there is no connection, and what was told about that.
    away_since: Instant,
    told: Option<Connection>,
    /// When to look at the network again, and how it was the last time.
    look_at: Instant,
    way_out: Option<[Option<std::net::IpAddr>; 2]>,
    /// When the library was last asked to hurry.
    hurried: Instant,
    /// The last link that was looked up while writing, and its card.
    looked: Option<(String, Option<Preview>)>,
    /// Counts what is looked up, so that an answer that comes too late is dropped.
    looking: Arc<AtomicU64>,
    /// The user wants the next message without a card.
    no_card: bool,
    /// Links sent before their page answered, by the id of the message.
    unlooked: HashMap<String, String>,
    /// Messages about a place whose map is still to be drawn.
    unmapped: HashSet<String>,
    /// Cards whose sharper picture was asked for.
    sharpened: HashSet<i64>,
    /// Stickers without a file whose message was asked already what they stand for.
    felt: HashSet<String>,
    uploading: HashSet<i64>,
    /// The chat on screen.
    open: String,
    /// Profile photos to ask for once connected.
    faces: BTreeSet<String>,
    /// Other ids that photos were asked for with, by the one they are stored under.
    also_asked: HashMap<String, BTreeSet<String>>,
    /// Groups to ask about together, and when.
    regroup: BTreeSet<String>,
    regroup_at: Instant,
    /// When all our groups were listed.
    listed: Option<Instant>,
    /// Whose page is open or was last.
    about: String,
    /// What the businesses told whose page was opened since the start.
    businesses: HashMap<String, Business>,
    blocked: HashSet<String>,
    maps: Arc<crate::map::Maps>,
    /// The list of calls is out of date on screen.
    calls_changed: bool,
    /// Calls that ring now, by their id.
    ringing: HashMap<String, calls::Ringing>,
    /// The call we take part in.
    talk: Option<calls::Talk>,
    /// Tells late answers about a call before from those about this one.
    talks: u64,
    /// Links of calls that we made or looked at.
    links: HashMap<String, group_calls::Link>,
    /// Messages from while we were away, and when to tell about them.
    missed: Vec<MessageKey>,
    missed_at: Instant,
    end: Option<End>,
    #[cfg(test)]
    sent: std::cell::RefCell<Vec<Job>>,
}

impl<'a> Engine<'a> {
    fn new(store: &'a mut Store, updates: &'a Updates) -> Self {
        let now = Instant::now();
        Self {
            store,
            updates,
            network: None,
            me: vec![],
            online: false,
            focused: false,
            logging_out: false,
            past: Past::default(),
            clock_skew: 0,
            changed: BTreeSet::new(),
            shown_at: now,
            purge_at: now,
            typing: HashMap::new(),
            writing: None,
            sending: HashSet::new(),
            asked: HashSet::new(),
            watched: HashSet::new(),
            home: PathBuf::new(),
            ai_key: None,
            folder: PathBuf::new(),
            wants_account: false,
            fetching: HashMap::new(),
            stopped: None,
            over: false,
            codes_there: false,
            codes_over: false,
            again_at: None,
            away_since: now,
            told: None,
            look_at: now + LOOK_AROUND,
            way_out: None,
            hurried: now,
            looked: None,
            looking: Default::default(),
            no_card: false,
            unlooked: HashMap::new(),
            unmapped: HashSet::new(),
            sharpened: HashSet::new(),
            felt: HashSet::new(),
            uploading: HashSet::new(),
            open: String::new(),
            faces: BTreeSet::new(),
            also_asked: HashMap::new(),
            regroup: BTreeSet::new(),
            regroup_at: now,
            listed: None,
            about: String::new(),
            businesses: HashMap::new(),
            blocked: HashSet::new(),
            maps: Default::default(),
            calls_changed: false,
            ringing: HashMap::new(),
            talk: None,
            talks: 0,
            links: HashMap::new(),
            missed: vec![],
            missed_at: Instant::now(),
            end: None,
            #[cfg(test)]
            sent: Default::default(),
        }
    }

    /// The time in WhatsApp's clock. The PC's own can be hours off, which would sort our
    /// messages above older ones.
    fn server_now(&self) -> i64 {
        now() + self.clock_skew
    }

    /// The same message under the ids in use now; the UI may still hold older ones.
    fn current_key(&self, key: MessageKey) -> Result<MessageKey> {
        Ok(MessageKey {
            chat: self.store.canonical(&key.chat)?,
            sender: self.store.canonical(&key.sender)?,
            id: key.id,
        })
    }

    /// `false` after telling that this needs a connection.
    fn connected_or_error(&self) -> bool {
        if !self.online {
            self.error("Sedang offline. Coba lagi setelah tersambung.");
        }
        self.online
    }

    fn error(&self, text: &str) {
        (self.updates)(UiUpdate::Error(text.into()));
    }

    fn job(&self, job: Job) {
        #[cfg(test)]
        if self.network.is_none() {
            return self.sent.borrow_mut().push(job);
        }
        if let Some(n) = &self.network {
            let _ = n.jobs.send(job);
        }
    }

    /// Runs `f` on the network and feeds its answer back into the engine.
    fn ask<F>(&self, f: impl FnOnce(Arc<Client>) -> F)
    where
        F: Future<Output = Option<From>> + Send + 'static,
    {
        if let Some(n) = &self.network {
            let (work, inbox) = (f(n.client.clone()), n.inbox.clone());
            tokio::spawn(async move {
                if let Some(answer) = work.await {
                    let _ = inbox.send(answer);
                }
            });
        }
    }

    fn next_tick(&self) -> Instant {
        let flush = (!self.changed.is_empty()).then(|| self.shown_at + UI_INTERVAL);
        let pause = self.writing.as_ref().map(|w| w.1 + TYPING_PAUSE);
        let typing = self.typing.values().copied();
        typing
            .chain(flush)
            .chain(pause)
            .chain([self.purge_at])
            .chain((!self.missed.is_empty()).then_some(self.missed_at))
            .chain((self.online && !self.regroup.is_empty()).then_some(self.regroup_at))
            .chain((!self.online).then_some(self.look_at))
            .chain(self.ringing.values().map(|r| r.until))
            .chain(self.again_at)
            .min()
            .unwrap_or(self.purge_at)
    }

    fn tick(&mut self, at: Instant, now: i64) -> Result<()> {
        if at >= self.purge_at {
            self.purge_at = at + PURGE_INTERVAL;
            self.changed.extend(self.store.purge_expired(now)?);
            self.empty_trash()?;
        }
        if !self.missed.is_empty() && at >= self.missed_at {
            self.tell_missed()?;
        }
        if !self.online && at >= self.look_at {
            self.look_at = at + LOOK_AROUND;
            let reached = self.network.as_ref().is_some_and(|n| n.way.take_reached());
            self.look_around(at, net::way_out(), reached);
        }
        self.stop_long_ringing(at)?;
        if self.again_at.is_some_and(|t| at >= t) {
            self.again_at = None;
            self.end.get_or_insert(End::Restart);
        }
        if self.online && !self.regroup.is_empty() && at >= self.regroup_at {
            self.fetch_groups();
        }
        if let Some((chat, typed, _)) = &self.writing
            && at >= *typed + TYPING_PAUSE
        {
            let chat = chat.clone();
            self.writing = None;
            self.say_typing(&chat, false);
        }
        let typing = self.typing.iter();
        let stopped: Vec<_> = typing
            .filter(|(_, until)| at >= **until)
            .map(|(who, _)| who.clone())
            .collect();
        for (chat, person) in stopped {
            self.stopped_typing(&chat, &person)?;
        }
        if !self.changed.is_empty() && at >= self.shown_at + UI_INTERVAL {
            self.shown_at = at;
            let chats = std::mem::take(&mut self.changed).into_iter().collect();
            (self.updates)(UiUpdate::ChatsChanged(chats));
        }
        if std::mem::take(&mut self.calls_changed) {
            (self.updates)(UiUpdate::CallsChanged);
        }
        Ok(())
    }

    /// Stores something in one transaction, then acts on what it revealed.
    fn ingest(&mut self, f: impl FnOnce(&mut Ingest) -> Result<()>) -> Result<()> {
        let mut effects = Effects::default();
        let me = &self.me;
        self.store.batch(|store| {
            f(&mut Ingest {
                store,
                me,
                effects: &mut effects,
            })
        })?;
        for (from, to) in effects.moved {
            self.changed.remove(&from);
            (self.updates)(UiUpdate::ChatMoved { from, to });
        }
        self.changed.extend(effects.changed);
        for key in effects.better {
            self.fetch_unasked(&key)?;
        }
        for key in effects.arrived {
            self.arrived(&key)?;
            self.fetch_unasked(&key)?;
        }
        if !effects.missed.is_empty() {
            self.missed.extend(effects.missed);
            self.missed_at = Instant::now() + MISSED_PAUSE;
        }
        for (key, person, emoji) in effects.reacted {
            self.reacted(&key, &person, &emoji)?;
        }
        for (chat, person) in effects.spoke {
            self.stopped_typing(&chat, &person)?;
        }
        for vote in effects.votes {
            self.count_vote(vote)?;
        }
        for lid in effects.unknown_lids {
            if self.asked.insert(lid.clone())
                && let Ok(jid) = lid.parse::<Jid>()
            {
                self.ask(|client| async move {
                    let known = client.get_lid_pn_entry(&jid).await.ok()??;
                    Some(From::Linked(
                        jid,
                        Jid::new(&*known.phone_number, Server::Pn),
                    ))
                });
            }
        }
        for group in effects.unnamed_groups {
            if self.asked.insert(group.clone()) {
                self.ask_about(group);
            }
        }
        Ok(())
    }

    /// Whether nothing in this chat may disturb.
    fn is_quiet(&self, chat: &str) -> Result<bool> {
        Ok(self.store.is_muted(chat, self.server_now())? || self.store.is_archived(chat)?)
    }

    /// Someone reacted to a message of ours.
    fn reacted(&self, key: &MessageKey, person: &str, emoji: &str) -> Result<()> {
        let key = self.current_key(key.clone())?;
        let Some(message) = self.store.message(&key)? else {
            return Ok(());
        };
        if message.revoked || self.is_quiet(&key.chat)? {
            return Ok(());
        }
        let who = self.store.person_name(person)?;
        let line = crate::view::one_line(message.kind, &message.body);
        let (title, said) = match key.chat.as_str() {
            STATUS => (who, t("Bereaksi pada statusmu").to_string()),
            chat if chat.ends_with("@g.us") => {
                (self.store.chat_name(chat)?, say!("{who} bereaksi", who))
            }
            _ => (who, t("Bereaksi").into()),
        };
        (self.updates)(UiUpdate::Notice {
            chat: key.chat,
            title,
            body: format!("{said} {emoji}: {line}"),
            discreet: said,
        });
        Ok(())
    }

    /// Tells about the messages from while we were away: the latest of each chat, or only
    /// how many there are if that would be a lot.
    fn tell_missed(&mut self) -> Result<()> {
        let mut latest: Vec<(MessageKey, usize)> = vec![];
        let mut tagged = HashSet::new();
        for key in std::mem::take(&mut self.missed) {
            let key = self.current_key(key)?;
            let tags_me = self.store.message(&key)?.is_some_and(|m| m.tags_me);
            // One that mentions us matters more than those after it.
            let kept = !tags_me && tagged.contains(&key.chat);
            if tags_me {
                tagged.insert(key.chat.clone());
            }
            match latest.iter_mut().find(|(k, _)| k.chat == key.chat) {
                Some(found) if kept => found.1 += 1,
                Some(found) => *found = (key, found.1 + 1),
                None => latest.push((key, 1)),
            }
        }
        // Read on the phone in the meantime, or not to be told.
        let mut told = vec![];
        for (key, count) in latest {
            let loud = tagged.contains(&key.chat) || !self.is_quiet(&key.chat)?;
            if self.store.unread(&key.chat)? > 0 && loud {
                told.push((key, count));
            }
        }
        if told.len() <= 3 {
            return told.iter().try_for_each(|(key, _)| self.arrived(key));
        }
        let count: usize = told.iter().map(|t| t.1).sum();
        let body = say!(
            "{count} pesan baru dari {chats} chat",
            count,
            chats = told.len()
        );
        (self.updates)(UiUpdate::Notice {
            chat: String::new(),
            title: "Walrust".into(),
            discreet: body.clone(),
            body,
        });
        Ok(())
    }

    /// Tells the UI about a new message, unless its chat is muted and it does not mention us.
    fn arrived(&self, key: &MessageKey) -> Result<()> {
        // The chat may have moved to another id in the same batch.
        let key = self.current_key(key.clone())?;
        let Some(message) = self.store.message(&key)? else {
            return Ok(());
        };
        if message.revoked || !message.tags_me && self.is_quiet(&key.chat)? {
            return Ok(());
        }
        (self.updates)(UiUpdate::Arrived {
            chat_name: self.store.chat_name(&key.chat)?,
            is_group: key.chat.ends_with("@g.us"),
            message: Box::new(message),
        });
        Ok(())
    }

    fn history(&mut self, part: History) -> Result<()> {
        match part {
            History::Chat(chat) => {
                self.ingest(|i| i.history(&chat))?;
                let Some(coming) = &mut self.past.coming else {
                    return Ok(());
                };
                coming.chats.insert(chat.id);
                // The window does not have to draw every single one.
                if coming.told.is_none_or(|at| at.elapsed() >= COUNTED) {
                    self.tell_history(None, false);
                }
            }
            History::Rest(rest) => self.ingest(|i| i.history_people(&rest))?,
            History::Part(kind, percent) => {
                let (percent, last) = part_told(kind, percent);
                self.tell_history(percent, last);
            }
        }
        Ok(())
    }

    /// Only right after linking: later on, history comes without anybody waiting for it.
    fn tell_history(&mut self, percent: Option<u32>, last: bool) {
        if let Some(coming) = &mut self.past.coming {
            coming.told = Some(Instant::now());
            (self.updates)(UiUpdate::History(HistoryPart {
                chats: coming.chats.len() as u32,
                percent,
                last,
            }));
            if last {
                self.past.coming = None;
            }
        }
    }

    fn input(&mut self, input: From) -> Result<()> {
        match input {
            From::Messages(batch, stored) => {
                let result = self.ingest(|i| batch.iter().try_for_each(|m| i.live(m)));
                let _ = stored.send(result.is_ok());
                // Nothing is sent in the future, so a later time means our clock is slow.
                if let Some(latest) = batch.iter().map(|m| m.info.timestamp.as_secs()).max() {
                    self.clock_skew = self.clock_skew.max(latest - now());
                }
                result?;
            }
            From::Event(event) => self.event(&event)?,
            From::SendFailed(id) => {
                self.sending.remove(&id);
                // Without a connection it stays pending and is sent after reconnecting.
                if self.online {
                    self.changed
                        .extend(self.store.set_status(&id, Status::Failed)?);
                }
            }
            From::Unreacted {
                target,
                sent,
                before,
            } => {
                // Not if another one was picked meanwhile.
                if self.store.reaction(&target, "")? == sent
                    && self.store.react(&target, "", &before)?
                {
                    self.changed.insert(target.chat);
                }
                self.error("Reaksi gagal dikirim. Coba lagi.");
            }
            From::Changed(target, change) => {
                let changed = match &change {
                    Change::React(emoji) => self.store.react(&target, "", emoji)?,
                    Change::Edit { body, mentions } => {
                        self.store.edit_message(&target, body, mentions)?
                    }
                    Change::Revoke => self.store.revoke_message(&target)?,
                    Change::Pin(true) => {
                        self.store.set_pinned_message(&target.chat, &target.id)?;
                        true
                    }
                    Change::Pin(false) => self.store.unpin_message(&target.chat, &target.id)?,
                };
                if changed {
                    self.changed.insert(target.chat);
                }
            }
            From::ReadsSent(chat, count) => self.store.reads_sent(&chat, count)?,
            From::ViewsSent(ids) => {
                for id in ids {
                    self.store.view_sent(&id)?;
                }
            }
            From::Problem(text) => self.error(&text),
            From::Prepared(outgoing) => {
                self.queue(*outgoing)?;
                self.send_pending()?;
            }
            From::Uploaded { row, id, source } => {
                self.uploading.remove(&row);
                match source {
                    Some(source) => {
                        self.store.set_source(row, &source)?;
                        // The saved one it was sent from need not be uploaded again.
                        let hash = self.store.media(row)?.map(|m| m.sticker.hash);
                        self.store
                            .sticker_uploaded(&hash.unwrap_or_default(), &source)?;
                    }
                    None if self.online => {
                        self.changed
                            .extend(self.store.set_status(&id, Status::Failed)?);
                    }
                    // Stays pending, and is uploaded after reconnecting.
                    None => {}
                }
                self.send_pending()?;
            }
            From::Fetched(row, source, found) => self.fetched(row, &source, found)?,
            From::Decoded(_, Some(picture)) => (self.updates)(UiUpdate::Picture(picture)),
            From::Decoded(row, None) => (self.updates)(UiUpdate::PictureFailed(row)),
            From::StillAway => {
                if !self.online && !self.logging_out {
                    self.tell_away();
                }
            }
            From::Ended => self.ended(),
            From::Looked(url, card) => {
                if let Some(card) = &card {
                    (self.updates)(UiUpdate::Card(card.clone()));
                }
                self.looked = Some((url, card));
            }
            From::Carded(key, card) => {
                self.store.set_preview(&key, &card)?;
                self.changed.insert(key.chat);
            }
            From::Mapped(row, map) => match map {
                Some(map) => {
                    self.store.set_map(row, &map)?;
                    if let Some(picture) = media::load_card(row, &map, u32::MAX) {
                        (self.updates)(UiUpdate::Picture(picture));
                    }
                }
                None => {
                    (self.updates)(UiUpdate::PictureFailed(row));
                    self.error(t("Peta tidak bisa dimuat. Cek internetmu, lalu coba lagi."));
                }
            },
            From::Sharper(row, side, picture) => {
                if let Some(picture) = &picture {
                    self.store.sharpen_preview(row, picture)?;
                }
                self.show_card(row, side)?;
            }
            From::Avatar(id, found) => self.avatar_found(id, found)?,
            From::AvatarFull(id, picture) => {
                (self.updates)(UiUpdate::AvatarFull { id, picture });
            }
            From::Resynced => self.store.todo_done("resync")?,
            From::ChatChanged(chat, action) => self.chat_changed(chat, action)?,
            From::Starred(key, on) => {
                if self.store.set_starred(&key, on)? {
                    self.changed.insert(key.chat);
                }
            }
            From::DeletedForMe(key) => {
                if self.store.delete_message(&key)? {
                    self.changed.insert(key.chat);
                }
            }
            From::About(id, about, blocked, business) => {
                let id = self.store.canonical(&id)?;
                if let Some(about) = about {
                    self.store.set_about(&id, &about)?;
                }
                if let Some(business) = business {
                    let told = business::profile(&id, *business);
                    self.businesses.insert(id.clone(), told);
                }
                match blocked {
                    true => self.blocked.insert(id.clone()),
                    false => self.blocked.remove(&id),
                };
                self.show_info(&id)?;
            }
            From::CallUp(talk, handle) => self.call_up(talk, handle.map(|h| *h))?,
            From::CallStage(talk, stage) => self.call_stage(talk, stage),
            From::CallDown(talk) => self.call_down(talk),
            From::CallTold(talk, event) => self.call_told(talk, event)?,
            From::CallPeople(talk) => self.show_people(talk)?,
            From::CallSees(talk) => self.call_sees(talk),
            From::CallLost(talk) => self.call_lost(talk),
            From::CallBlind(talk, why) => self.call_blind(talk, why),
            From::ShareOver(talk, why) => self.share_over(talk, why),
            From::CallLinked(url) => self.call_linked(url),
            From::LinkSeen {
                url,
                video,
                creator,
                link,
            } => self.link_seen(url, video, &creator, link)?,
            From::SecurityCode(id, codes) => (self.updates)(UiUpdate::SecurityCode { id, codes }),
            From::ContactKept(id, name) => {
                self.store.set_person(&id, &name)?;
                self.changed.insert(id);
                (self.updates)(UiUpdate::ContactSaved);
            }
            From::Meta(bot) => {
                let id = ingest::id(&bot);
                self.store.set_person(&id, "Meta AI")?;
                self.store.upsert_chat(&id, "Meta AI", false)?;
                self.start_chat(&id)?;
            }
            From::Found(pn, lid) => {
                if let Some(lid) = lid {
                    self.ingest(|i| i.link(&lid, &pn))?;
                }
                self.start_chat(&ingest::id(&pn))?;
            }
            From::PollMade(poll) => self.poll_made(poll)?,
            From::Voted(key, options, time) => {
                if self.store.vote(&key, "", &options, time)? {
                    self.changed.insert(key.chat);
                }
            }
            From::Account(account) => self.show_account(account)?,
            From::AccountChanged => self.load_account(),
            From::Profile { about, username } => {
                (self.updates)(UiUpdate::Profile { about, username });
            }
            From::Named(name) => self.named(&name)?,
            From::PhotoSaved(group) => self.photo_saved(group)?,
            From::Made(chat, id, body) => {
                self.made(chat, id, Kind::Card, body)?;
            }
            From::Told(updates) => updates.into_iter().for_each(&**self.updates),
            From::Invite(link) => (self.updates)(UiUpdate::Invite(link)),
            From::Joined(chat, name) => {
                self.store.upsert_chat(&chat, &name, true)?;
                if chat.ends_with("@g.us") {
                    self.ask_about(chat.clone());
                }
                self.changed.insert(chat.clone());
                (self.updates)(UiUpdate::Started(chat));
            }
            From::Channels(channels) => {
                let listed = channels.iter().map(|c| c.0.as_str()).collect::<Vec<_>>();
                // Unfollowed on the phone.
                for gone in self.store.channels()? {
                    if !listed.contains(&gone.as_str()) {
                        self.store.delete_chat(&gone)?;
                        self.changed.insert(gone);
                    }
                }
                for (id, name) in &channels {
                    self.store.upsert_chat(id, name, true)?;
                    self.changed.insert(id.clone());
                }
            }
            From::Posts(chat, posts) => self.posts(chat, posts)?,
            From::Linked(lid, pn) => self.ingest(|i| i.link(&lid, &pn))?,
            From::Groups(groups) => self.groups(groups)?,
            From::Branches(id, about, groups) => self.branches(id, about, groups)?,
            From::CommunityMade(id, name) => self.community_made(id, name)?,
            From::StickerMade(made, chat) => self.sticker_made(made, chat)?,
            From::SoundFetched(row, file) => self.sound_fetched(row, file)?,
            From::Group(group) => self.groups_told(vec![*group], vec![])?,
            From::ManyGroups(groups, sizes) => self.groups_told(groups, sizes)?,
            From::Requests(chat, people) => self.requests_told(chat, people)?,
            From::LoggedOut(confirmed) => {
                if !confirmed {
                    self.error(
                        "Data di PC ini dihapus, tapi WhatsApp belum mengonfirmasi. Cek Perangkat tertaut di HP dan keluarkan Walrust dari sana.",
                    );
                }
                self.end = Some(End::LoggedOut);
            }
        }
        Ok(())
    }

    fn is_me(&self, address: &str) -> Result<bool> {
        let id = self.store.canonical(address)?;
        Ok(self.me.iter().any(|m| m == address || *m == id))
    }

    fn event(&mut self, event: &Arc<Event>) -> Result<()> {
        match &**event {
            Event::Connected(_) => self.connected()?,
            Event::Disconnected(_) => {
                (self.online, self.codes_there) = (false, false);
                self.sending.clear();
                self.watched.clear();
                self.asked.clear();
                // How they end will not be heard.
                self.stop_ringing();
                // Nobody will tell us that they stopped.
                for (chat, _) in std::mem::take(&mut self.typing).into_keys() {
                    (self.updates)(UiUpdate::Typing {
                        chat,
                        names: vec![],
                    });
                }
                self.away_since = Instant::now();
                self.look_at = self.away_since;
                if !self.logging_out {
                    self.show(Connection::Connecting);
                }
            }
            // While logging out ourselves, wait for the result of that instead.
            Event::LoggedOut(info) if !self.logging_out => self.sent_away(info.reason)?,
            Event::PairingQrCode(qr) => {
                (self.codes_there, self.codes_over) = (true, false);
                self.told = None;
                self.answered();
                (self.updates)(UiUpdate::PairingQr(qr.code.clone()));
                if let Some(number) = self.past.number.take() {
                    self.link_number(number);
                }
            }
            Event::PairingQrCodesExhausted(_) => {
                self.codes_over = true;
                (self.updates)(UiUpdate::PairingExpired);
            }
            Event::PairSuccess(_) => {
                // WhatsApp now has the library connect again, which gets its time.
                self.codes_there = false;
                (self.away_since, self.hurried) = (Instant::now(), Instant::now());
                self.told = Some(Connection::Connecting);
                (self.updates)(UiUpdate::Connection(Connection::Connecting));
                (self.updates)(UiUpdate::Linked);
                self.past.coming = Some(Coming::default());
            }
            Event::PairingCode(c) => (self.updates)(UiUpdate::LinkCode(c.code.clone())),
            Event::PairingCodeRefresh(_) => (self.updates)(UiUpdate::LinkCodeFailed(
                t("Kode ini tidak berlaku lagi. Minta kode baru.").into(),
            )),
            Event::PairingCodeError(e) => {
                use whatsapp_rust::pair_code::PairCodeRejection as Said;
                let why = match e.rejection {
                    Some(Said::FeatureNotAvailable | Said::Forbidden) => {
                        t("Nomor ini belum bisa ditautkan dengan kode. Pakai kode QR.")
                    }
                    Some(r) if r.is_throttled() => t(
                        "Nomornya tidak dikenali WhatsApp, atau terlalu sering minta kode. Cek nomornya, atau tunggu beberapa menit.",
                    ),
                    _ => t("Kode belum bisa dibuat. Coba lagi, atau pakai kode QR."),
                };
                (self.updates)(UiUpdate::LinkCodeFailed(why.into()));
            }
            Event::PairError(_) => self.error("HP belum berhasil ditautkan. Scan kodenya lagi."),
            Event::QrScannedWithoutMultidevice(_) => {
                self.error("WhatsApp di HP terlalu lama. Perbarui dulu, lalu scan lagi.");
            }
            Event::ClientOutdated(_) => self.stopped = Some(Trouble::Outdated),
            Event::TemporaryBan(_) => {
                self.stopped = Some(Trouble::Refused);
                self.error(
                    "WhatsApp memblokir nomor ini untuk sementara. Tutup Walrust dan cek WhatsApp di HP.",
                );
            }
            Event::ConnectFailure(f) if f.reason == ConnectFailureReason::TempBanned => {
                self.stopped = Some(Trouble::Refused);
            }
            Event::StreamReplaced(_) => {
                self.stopped = Some(Trouble::Replaced);
                self.error("Sesi ini dipakai aplikasi lain, jadi Walrust terputus.");
            }
            // Anything the hook already stored is skipped.
            Event::Messages(batch) if !batch.hook_committed => {
                self.ingest(|i| batch.iter().try_for_each(|m| i.live(m)))?;
            }
            Event::UndecryptableMessage(m) => self.ingest(|i| i.undecryptable(&m.info))?,
            Event::HistorySync(_) => {
                self.tell_history(None, false);
                if let Some(n) = &self.network {
                    let _ = n.history.send(event.clone());
                }
            }
            Event::ServerAck(ack) if ack.class.as_deref() == Some("message") => {
                self.sending.remove(&ack.id);
                let status = if ack.error.is_some() {
                    Status::Failed
                } else {
                    Status::Sent
                };
                self.changed.extend(self.store.set_status(&ack.id, status)?);
                if let Some(time) = ack.timestamp.map(|t| t.as_secs()) {
                    self.clock_skew = time - now();
                    self.changed.extend(self.store.set_time(&ack.id, time)?);
                }
            }
            Event::Receipt(r) => self.receipt(r)?,
            Event::IncomingCall(call) => self.call(call)?,
            Event::CallLogSync(c) => {
                self.past_call(
                    Some(&c.call_id),
                    Some(&c.call_creator_jid),
                    c.from_me,
                    &c.record,
                )?;
            }
            Event::CallLogHistory(c) => {
                let mine = c.from_me == Some(true);
                self.past_call(None, c.call_creator_jid.as_ref(), mine, &c.record)?;
            }
            Event::MissedCall(call) => {
                let time = call.timestamp.as_secs();
                self.call_over(&call.call_id, true, time)?;
                // This only names the caller, but one of a group belongs where it rang.
                let chat = self.store.call_chat(&call.call_id)?;
                let chat = chat.unwrap_or_else(|| ingest::id(&call.from));
                self.missed_call(&call.call_id, chat, None, time)?;
            }
            Event::CallEndedElsewhere(call) => {
                self.call_over(&call.call_id, false, call.timestamp.as_secs())?;
            }
            // Changed on the phone or another device.
            Event::SelfPushNameUpdated(e) => self.named(&e.new_name)?,
            Event::UserAboutUpdate(e) => {
                let address = ingest::id(&e.jid);
                if self.is_me(&address)? {
                    (self.updates)(UiUpdate::Profile {
                        about: Some(e.status.clone()),
                        username: None,
                    });
                } else {
                    let person = self.store.canonical(&address)?;
                    self.store.set_about(&person, &e.status)?;
                    self.show_info(&person)?;
                }
            }
            Event::OwnUsernameUpdate(_) => self.load_profile(),
            Event::ChatPresence(p) => {
                let chat = self.store.canonical(&ingest::id(&p.source.chat))?;
                let address = ingest::id(&p.source.sender);
                if self.is_me(&address)? {
                    return Ok(());
                }
                let person = self.store.canonical(&address)?;
                if p.state == ChatActivity::Idle {
                    self.stopped_typing(&chat, &person)?;
                } else {
                    let until = Instant::now() + TYPING_SHOWN;
                    if self.typing.insert((chat.clone(), person), until).is_none() {
                        self.show_typing(&chat)?;
                    }
                }
            }
            Event::Presence(p) => {
                let online = p.status == whatsapp_rust::PresenceStatus::Available;
                (self.updates)(UiUpdate::Presence {
                    chat: self.store.canonical(&ingest::id(&p.from))?,
                    online,
                    last_seen: p.last_seen.map(|t| t.as_secs()).filter(|_| !online),
                });
            }
            Event::GroupUpdate(g) => {
                // Names and members both can have changed; ask instead of guessing.
                self.ask_about(ingest::id(&g.group_jid));
            }
            Event::PictureUpdate(p) => {
                let id = self.store.canonical(&ingest::id(&p.jid))?;
                if p.removed {
                    self.avatar_found(id, Some(avatars::Found::Nothing))?;
                } else if self.store.avatar(&id)?.is_some() {
                    self.asked.remove(&format!("avatar {id}"));
                    self.want_avatar(id)?;
                }
            }
            Event::ContactUpdate(c) => self.ingest(|i| i.contact(&c.jid, &c.action))?,
            Event::MarkChatAsReadUpdate(m) => {
                let chat = self.store.canonical(&ingest::id(&m.jid))?;
                let read = m.action.read == Some(true);
                if read {
                    self.store.set_unread(&chat, 0)?;
                }
                self.store.set_marked(&chat, !read)?;
                self.changed.insert(chat);
            }
            Event::PinUpdate(p) => {
                let chat = self.known_chat(&p.jid)?;
                let since = match p.action.pinned {
                    Some(true) => p.timestamp.as_secs().max(1),
                    _ => 0,
                };
                self.store.set_pinned(&chat, since)?;
                self.changed.insert(chat);
            }
            Event::ArchiveUpdate(a) => {
                let chat = self.known_chat(&a.jid)?;
                self.store
                    .set_archived(&chat, a.action.archived == Some(true))?;
                self.changed.insert(chat);
            }
            Event::LockChatUpdate(l) => {
                let chat = self.known_chat(&l.jid)?;
                self.store
                    .set_chat_locked(&chat, l.action.locked == Some(true))?;
                self.changed.insert(chat);
            }
            Event::StarUpdate(s) => {
                let who = s.participant_jid.as_ref();
                let key = self.key(&s.chat_jid, who, s.from_me, &s.message_id)?;
                if self
                    .store
                    .set_starred(&key, s.action.starred == Some(true))?
                {
                    self.changed.insert(key.chat);
                }
            }
            Event::MuteUpdate(m) => {
                let chat = self.known_chat(&m.jid)?;
                let until = match m.action.muted {
                    Some(true) => ingest::muted_until(m.action.mute_end_timestamp.unwrap_or(-1)),
                    _ => 0,
                };
                self.store.set_muted(&chat, until)?;
                self.changed.insert(chat);
            }
            Event::FavoriteStickerUpdate(f) => {
                self.favourite(&f.filehash, &f.action, f.timestamp.as_secs())?;
            }
            Event::ClearChatUpdate(c) => {
                let chat = self.store.canonical(&ingest::id(&c.jid))?;
                self.store.clear_chat(&chat)?;
                self.changed.insert(chat);
            }
            Event::DeleteChatUpdate(c) => {
                let chat = self.store.canonical(&ingest::id(&c.jid))?;
                self.store.delete_chat(&chat)?;
                self.changed.insert(chat);
            }
            Event::DeleteMessageForMeUpdate(d) => {
                let who = d.participant_jid.as_ref();
                let key = self.key(&d.chat_jid, who, d.from_me, &d.message_id)?;
                if self.store.delete_message(&key)? {
                    self.changed.insert(key.chat);
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// The stored id of a chat. After linking, the phone tells what is pinned or muted
    /// before it sends the chats, so one still missing is made.
    fn known_chat(&mut self, jid: &Jid) -> Result<String> {
        let chat = self.store.canonical(&ingest::id(jid))?;
        if !self.store.has_chat(&chat)? {
            self.store.upsert_chat(&chat, "", jid.is_group())?;
        }
        Ok(chat)
    }

    /// WhatsApp says this device is logged out. Believed only when it says so twice, and
    /// only for reasons that mean it: everything here is deleted then.
    fn sent_away(&mut self, reason: ConnectFailureReason) -> Result<()> {
        self.online = false;
        if reason != ConnectFailureReason::LoggedOut {
            self.stopped = Some(Trouble::Refused);
            self.show(Connection::Offline(Trouble::Refused));
            self.error(
                "WhatsApp menolak akun ini untuk sementara. Chat di PC ini tetap disimpan. Cek WhatsApp di HP, lalu coba sambungkan lagi.",
            );
        } else if self.past.doubted {
            self.error(
                "Perangkat ini dikeluarkan lewat HP atau oleh WhatsApp, jadi datanya di PC ini dihapus.",
            );
            self.end = Some(End::LoggedOut);
        } else {
            self.end = Some(End::Doubted);
        }
        Ok(())
    }

    /// Asks for the code to type on the phone. The one before is of no use then.
    fn link_number(&self, number: crate::model::Secret) {
        self.ask(|client| async move {
            client.cancel_pair_code().await;
            let options = whatsapp_rust::pair_code::PairCodeOptions {
                phone_number: number.0,
                ..Default::default()
            };
            // Events tell how it went.
            let _ = client.pair_with_code(options).await;
            None
        });
    }

    /// Tells how the connection is, once. Without an account that is about its code.
    fn show(&mut self, connection: Connection) {
        if self.told == Some(connection) {
            return;
        }
        self.told = Some(connection);
        let client = self.network.as_ref().map(|n| &n.client);
        let unlinked = client.is_some_and(|c| c.pn().is_none());
        (self.updates)(match connection {
            Connection::Connecting if unlinked => UiUpdate::NoCode(None),
            Connection::Offline(trouble) if unlinked => UiUpdate::NoCode(Some(trouble)),
            _ => UiUpdate::Connection(connection),
        });
    }

    /// Says that there is no connection, and why.
    fn tell_away(&mut self) {
        let trouble = match (self.stopped, self.way_out) {
            (Some(trouble), _) => trouble,
            (None, Some([None, None])) => Trouble::NoInternet,
            (None, Some(_)) => Trouble::Unreachable,
            (None, None) => Trouble::Unknown,
        };
        self.show(Connection::Offline(trouble));
    }

    /// WhatsApp talks to us, so what was wrong before is over.
    fn answered(&mut self) {
        self.stopped = None;
        self.again_at = None;
        self.past.doubted = false;
        self.past.outdated = false;
        self.past.ends = 0;
        if let Some(n) = &self.network {
            n.way.proven();
        }
    }

    /// The library ended by itself, and will not connect again.
    fn ended(&mut self) {
        self.online = false;
        self.over = true;
        if self.logging_out || self.codes_over || self.end.is_some() {
            return;
        }
        match self.stopped {
            // Once with the version that is current now.
            Some(Trouble::Outdated) if !self.past.outdated => self.end = Some(End::Outdated),
            Some(trouble) => {
                self.show(Connection::Offline(trouble));
                if trouble == Trouble::Outdated {
                    self.error("WhatsApp menolak versi ini. Pakai Walrust versi terbaru.");
                    self.look_for_update();
                }
            }
            None => {
                let pause = AGAIN[self.past.ends.min(AGAIN.len() - 1)];
                self.past.ends += 1;
                self.again_at = Some(Instant::now() + Duration::from_secs(pause));
                self.tell_away();
            }
        }
    }

    /// While there is no connection: finds out why, and does not wait once the network is
    /// back. `way` are our addresses on it, and `reached` whether a server answered since.
    fn look_around(&mut self, at: Instant, way: [Option<std::net::IpAddr>; 2], reached: bool) {
        if self.logging_out || self.codes_over || self.stopped.is_some() {
            return;
        }
        let before = self.way_out.replace(way);
        let away = way == [None, None];
        let mut changed = !away && before.is_some_and(|b| b != way);
        if self.codes_there {
            // The connection stands, and the library itself renews the code. Another one would
            // throw away the code that is being scanned, or the number that is being linked, so
            // it is left alone while any address it can go by is still ours.
            let ours = |b: &std::net::IpAddr| way.contains(&Some(*b));
            changed &= !before.is_some_and(|b| b.iter().flatten().any(ours));
            if !changed && !away {
                return;
            }
        }
        if changed && self.over {
            self.end.get_or_insert(End::Restart);
        } else if changed || (!away && !reached && at >= self.hurried + HURRY) {
            self.hurry(at);
        }
        if changed {
            self.away_since = at;
            self.show(Connection::Connecting);
        } else if away || at >= self.away_since + PATIENCE {
            self.tell_away();
        }
    }

    /// Has the library try to connect now. It keeps the pauses that WhatsApp asked for.
    fn hurry(&mut self, at: Instant) {
        self.hurried = at;
        self.ask(|client| async move {
            client.reconnect_immediately().await;
            None
        });
    }

    fn look_for_update(&self) {
        self.ask(|_| async {
            let found = tokio::task::spawn_blocking(crate::update::look).await;
            let update = match found {
                Ok(Ok(Some(release))) => Update::Found(release),
                Ok(Ok(None)) => Update::Newest,
                Ok(Err(problem)) => Update::Failed(problem),
                Err(_) => return None,
            };
            Some(From::Told(vec![UiUpdate::Update(update)]))
        });
    }

    fn install_update(&self, release: crate::model::Release) {
        self.ask(|_| async move {
            let work = move || crate::update::install(&release);
            let update = match tokio::task::spawn_blocking(work).await {
                Ok(Ok(())) => Update::Installed,
                Ok(Err(problem)) => Update::Failed(problem),
                Err(_) => return None,
            };
            Some(From::Told(vec![UiUpdate::Update(update)]))
        });
    }

    /// Takes over a font for emoji, or tells about the one from before.
    fn emoji_font(&self, new: Option<PathBuf>) {
        let kept = self.home.join(EMOJI_FONT);
        self.ask(|_| async move {
            let picked = new.is_some();
            let work = move || match new {
                Some(new) => crate::emoji::keep_font(&new, &kept).map(|()| kept),
                None if kept.is_file() => Ok(kept),
                None => Err(String::new()),
            };
            let told = match tokio::task::spawn_blocking(work).await.ok()? {
                Ok(font) => UiUpdate::EmojiFont(font, picked),
                Err(problem) if picked => UiUpdate::Error(problem),
                Err(_) => return None,
            };
            Some(From::Told(vec![told]))
        });
    }

    /// The stored key of a message as the phone names it.
    fn key(&self, chat: &Jid, who: Option<&Jid>, from_me: bool, id: &str) -> Result<MessageKey> {
        let chat = self.store.canonical(&ingest::id(chat))?;
        let sender = match (who, from_me) {
            (_, true) => String::new(),
            (Some(p), false) => self.store.canonical(&ingest::id(p))?,
            (None, false) => chat.clone(),
        };
        Ok(MessageKey {
            chat,
            sender,
            id: id.into(),
        })
    }

    fn start_chat(&mut self, id: &str) -> Result<()> {
        let id = self.store.canonical(id)?;
        self.store.start_chat(&id)?;
        self.changed.insert(id.clone());
        (self.updates)(UiUpdate::Started(id));
        Ok(())
    }

    fn chat_changed(&mut self, chat: String, action: ChatAction) -> Result<()> {
        match action {
            ChatAction::Pin(on) => {
                let since = if on { self.server_now() } else { 0 };
                self.store.set_pinned(&chat, since)?;
            }
            ChatAction::Archive(on) => {
                self.store.set_archived(&chat, on)?;
                // WhatsApp unpins what is archived.
                if on {
                    self.store.set_pinned(&chat, 0)?;
                }
            }
            ChatAction::Lock(on) => self.store.set_chat_locked(&chat, on)?,
            ChatAction::Mute(until) => self.store.set_muted(&chat, until)?,
            ChatAction::Unread(on) => {
                self.store.set_marked(&chat, on)?;
            }
            ChatAction::Block(blocked) => {
                let id = chat.clone();
                (self.updates)(UiUpdate::Blocked { id, blocked });
            }
            ChatAction::Delete => self.store.delete_chat(&chat)?,
            ChatAction::Clear => self.store.clear_chat(&chat)?,
            ChatAction::Timer(seconds) => self.store.set_expiration(&chat, seconds)?,
            ChatAction::Rename(name) => self.store.upsert_chat(&chat, &name, true)?,
            ChatAction::Describe(_) => self.load_info(&chat)?,
            ChatAction::Leave if chat.ends_with("@newsletter") => self.store.delete_chat(&chat)?,
            // What was written there stays readable.
            ChatAction::Leave => {}
            ChatAction::Add(_) | ChatAction::Remove(_) | ChatAction::Admin(..) => {
                self.load_info(&chat)?;
            }
            ChatAction::Rule(rule, on) => {
                let mut rules = self.store.rules(&chat)?;
                rules.set(rule, on);
                self.store.set_rules(&chat, rules)?;
                self.show_info(&chat)?;
                self.load_requests(&chat)?;
            }
            ChatAction::Admit(..) => {
                self.load_requests(&chat)?;
                self.fetch_group(&chat);
            }
        }
        self.changed.insert(chat);
        Ok(())
    }

    /// Asks WhatsApp first: the phone and this PC must not disagree.
    fn chat_action(&mut self, chat: &str, action: ChatAction) -> Result<()> {
        let chat = self.store.canonical(chat)?;
        let Ok(jid) = chat.parse::<Jid>() else {
            return Ok(());
        };
        if !self.online {
            self.error("Sedang offline. Coba lagi setelah tersambung.");
            return Ok(());
        }
        let newest = self.store.newest(&chat)?;
        #[cfg(test)]
        if self.network.is_none() {
            return self.chat_changed(chat, action);
        }
        self.ask(move |client| async move {
            let range = || Some(whatsapp_rust::message_range(newest, None, []));
            let actions = client.chat_actions();
            let done = match action {
                ChatAction::Pin(true) => actions.pin_chat(&jid).await.is_ok(),
                ChatAction::Pin(false) => actions.unpin_chat(&jid).await.is_ok(),
                ChatAction::Archive(true) => actions.archive_chat(&jid, range()).await.is_ok(),
                ChatAction::Archive(false) => actions.unarchive_chat(&jid, range()).await.is_ok(),
                ChatAction::Lock(true) => actions.lock_chat(&jid).await.is_ok(),
                ChatAction::Lock(false) => actions.unlock_chat(&jid).await.is_ok(),
                ChatAction::Mute(0) => actions.unmute_chat(&jid).await.is_ok(),
                ChatAction::Mute(i64::MAX) => actions.mute_chat(&jid).await.is_ok(),
                ChatAction::Mute(until) => {
                    let until = until.saturating_mul(1000);
                    actions.mute_chat_until(&jid, until).await.is_ok()
                }
                ChatAction::Unread(on) => {
                    let marked = actions.mark_chat_as_read(&jid, !on, range()).await;
                    marked.is_ok()
                }
                ChatAction::Block(true) => client.blocking().block(&jid).await.is_ok(),
                ChatAction::Block(false) => client.blocking().unblock(&jid).await.is_ok(),
                ChatAction::Delete => actions.delete_chat(&jid, true, range()).await.is_ok(),
                ChatAction::Clear => {
                    use whatsapp_rust::{ClearChatOptions, MediaDeletion, StarredMessages};
                    let all = ClearChatOptions::default()
                        .with_starred_messages(StarredMessages::Delete)
                        .with_media(MediaDeletion::Delete);
                    let cleared = actions.clear_chat_with_options(&jid, all, range()).await;
                    cleared.is_ok()
                }
                ChatAction::Timer(seconds) if jid.is_group() => {
                    let set = client.groups().set_ephemeral(&jid, seconds).await;
                    set.is_ok()
                }
                ChatAction::Timer(seconds) => {
                    let chat = jid.clone();
                    let set = client.set_chat_disappearing_timer(chat, seconds).await;
                    set.is_ok()
                }
                ChatAction::Leave if jid.is_newsletter() => {
                    client.newsletter().leave(&jid).await.is_ok()
                }
                ChatAction::Leave => client.groups().leave(&jid).await.is_ok(),
                ref change => change_group(&client, &jid, change).await,
            };
            Some(match done {
                true => From::ChatChanged(chat, action),
                false => From::Problem("WhatsApp belum menerima perubahan ini. Coba lagi.".into()),
            })
        });
        Ok(())
    }

    /// Stars a message, or deletes it on our own devices only.
    fn own_change(&mut self, target: MessageKey, star: Option<bool>) -> Result<()> {
        let key = self.current_key(target)?;
        let Some(m) = self.store.message(&key)? else {
            return Ok(());
        };
        let done = match star {
            Some(on) => From::Starred(key.clone(), on),
            None => From::DeletedForMe(key.clone()),
        };
        // WhatsApp does not know it, so there is nothing to tell.
        if m.status == Status::Failed && star.is_none() {
            return self.input(done);
        }
        if !self.online {
            self.error("Sedang offline. Coba lagi setelah tersambung.");
            return Ok(());
        }
        let (Ok(chat), author) = (key.chat.parse::<Jid>(), m.address.parse::<Jid>().ok()) else {
            return Ok(());
        };
        let time = m.cursor.timestamp;
        self.ask(move |client| async move {
            let id = whatsapp_rust::MessageId::new(&key.id).ok()?;
            let from_me = key.from_me();
            let author = author.filter(|_| !from_me && chat.is_group());
            let target =
                whatsapp_rust::MessageRef::new(&chat, id, author.as_ref(), from_me).ok()?;
            let actions = client.chat_actions();
            let accepted = match star {
                Some(true) => actions.star_message(&target).await.is_ok(),
                Some(false) => actions.unstar_message(&target).await.is_ok(),
                None => {
                    let deleted = actions.delete_message_for_me(&target, true, Some(time));
                    deleted.await.is_ok()
                }
            };
            Some(match accepted {
                true => done,
                false => From::Problem("WhatsApp belum menerima perubahan ini. Coba lagi.".into()),
            })
        });
        Ok(())
    }

    fn load_info(&mut self, id: &str) -> Result<()> {
        let id = self.store.canonical(id)?;
        let Ok(jid) = id.parse::<Jid>() else {
            return Ok(());
        };
        // What is known at once; news follow.
        self.about.clone_from(&id);
        self.show_info(&id)?;
        if jid.is_group() {
            self.load_requests(&id)?;
        }
        if !self.online || !self.asked.insert(format!("about {id}")) {
            return Ok(());
        }
        if jid.is_group() {
            if self.asked.insert(format!("members {id}")) {
                self.fetch_group(&id);
            }
            return Ok(());
        }
        self.ask(move |client| async move {
            let (contacts, blocking) = (client.contacts(), client.blocking());
            let (found, blocked) =
                tokio::join!(contacts.get_user_info(std::slice::from_ref(&jid)), async {
                    blocking.is_blocked(&jid).await.unwrap_or(false)
                },);
            let found = found.ok().and_then(|all| all.into_values().next());
            // Nobody else is asked for a page that only businesses have.
            let business = match found.as_ref().is_some_and(|f| f.is_business) {
                true => {
                    let asked = client.get_business_profile(&jid);
                    let told = timeout(Duration::from_secs(10), asked).await;
                    told.ok().and_then(Result::ok).flatten()
                }
                false => None,
            };
            let about = found.map(|f| f.status.unwrap_or_default());
            Some(From::About(id, about, blocked, business.map(Box::new)))
        });
        Ok(())
    }

    /// From what is stored, if this is still the page that is open.
    fn show_info(&self, id: &str) -> Result<()> {
        if self.about != id {
            return Ok(());
        }
        (self.updates)(UiUpdate::Info(Info {
            about: self.store.about(id)?,
            blocked: self.blocked.contains(id),
            name: self.store.chat_name(id)?,
            saved: self.store.is_saved(id)?,
            members: self.store.member_list(id)?,
            common: match self.store.is_me(id) {
                true => vec![],
                false => self.store.common_groups(id)?,
            },
            timer: self.store.expiration(id)?,
            rules: self.store.rules(id)?,
            business: self.businesses.get(id).cloned(),
            id: id.into(),
        }));
        Ok(())
    }

    fn own_number(&self) -> String {
        let own = self.me.iter().find(|id| id.ends_with("@s.whatsapp.net"));
        own.map_or("", |id| id.split('@').next().unwrap_or(""))
            .into()
    }

    /// `who` is an id, or a phone number as people write it.
    fn find_and_start(&mut self, who: &str) -> Result<()> {
        if who.contains('@') {
            return self.start_chat(who);
        }
        if let Some((_, code)) = who.split_once("chat.whatsapp.com/") {
            self.join_group(code.into());
            return Ok(());
        }
        if let Some((_, code)) = who.split_once("whatsapp.com/channel/") {
            self.follow_channel(code.into());
            return Ok(());
        }
        let who = crate::view::number_in_link(who).unwrap_or(who);
        let Some(number) = full_number(who, &self.own_number()) else {
            self.error("Tulis nomor dengan kode negara, misalnya +62 812 3456 7890.");
            return Ok(());
        };
        if !self.online {
            self.error("Sedang offline. Coba lagi setelah tersambung.");
            return Ok(());
        }
        self.ask(|client| async move {
            let asked = [Jid::pn(number)];
            Some(match client.contacts().is_on_whatsapp(&asked).await {
                Ok(found) => match found.into_iter().find(|f| f.is_registered) {
                    Some(f) => {
                        let pn = f.pn_jid.unwrap_or(f.jid);
                        From::Found(pn, f.lid)
                    }
                    None => From::Problem("Nomor ini tidak memakai WhatsApp.".into()),
                },
                Err(_) => From::Problem("Nomor belum bisa dicek. Coba lagi.".into()),
            })
        });
        Ok(())
    }

    fn connected(&mut self) -> Result<()> {
        self.online = true;
        self.answered();
        if let Some(n) = &self.network {
            let own = [n.client.pn(), n.client.lid()];
            self.me = own.iter().flatten().map(ingest::id).collect();
            self.store.set_me(&self.me);
            let name = n.client.push_name();
            if let [Some(pn), Some(lid)] = own {
                self.ingest(|i| i.link(&lid, &pn))?;
            }
            // So that people mentioning us appear to mention a name.
            if let (Some(me), false) = (self.me.first(), name.is_empty()) {
                self.store.set_push_name(me, &name)?;
            }
        }
        self.show_me()?;
        self.store.upsert_chat(STATUS, "Status", true)?;
        self.changed.insert(STATUS.into());
        self.load_profile();
        if std::mem::take(&mut self.wants_account) {
            self.load_account();
        }
        self.show(Connection::Online);
        self.job(Job::Online(self.focused));
        self.watch_open();
        for id in std::mem::take(&mut self.faces) {
            self.want_avatar(id)?;
        }
        // A connection that comes and goes is no reason to ask for everything again.
        if self.listed.is_none_or(|at| at.elapsed() > GROUPS_FRESH) {
            self.load_groups();
        }
        // Contacts, mutes, pins and stars, which earlier versions did not keep.
        if self.store.has_todo("resync")? && self.asked.insert("resync".into()) {
            self.ask(|client| async move {
                let wanted = [
                    WAPatchName::CriticalUnblockLow,
                    WAPatchName::RegularHigh,
                    WAPatchName::RegularLow,
                    // Calls.
                    WAPatchName::Regular,
                ];
                let report = client
                    .resync_app_state(wanted, AppStateResyncMode::Snapshot)
                    .await;
                report.ok()?.all_synced().then_some(From::Resynced)
            });
        }
        self.send_pending()?;
        self.send_reads()
    }

    fn receipt(&mut self, r: &whatsapp_rust::types::events::Receipt) -> Result<()> {
        let person = ingest::id(&r.source.sender);
        let ours = r.source.is_from_me || self.is_me(&person)?;
        let status = match r.r#type {
            ReceiptType::ReadSelf | ReceiptType::PlayedSelf => return self.read_on_another(r),
            // A group can tell of several readers at once, us among them, without saying
            // which of them is ourselves.
            ReceiptType::Read | ReceiptType::Played if ours => return self.read_on_another(r),
            ReceiptType::Delivered | ReceiptType::Inactive => Status::Delivered,
            ReceiptType::Read | ReceiptType::Played => Status::Read,
            _ => return Ok(()),
        };
        // Our own other devices report back too; that is not the recipient.
        if ours {
            return Ok(());
        }
        let person = self.store.canonical(&person)?;
        for id in &r.message_ids {
            let status_of_ours = ingest::id(&r.source.chat) == STATUS;
            let changed = if status_of_ours {
                self.store.group_receipt(id, &person, status)?;
                Some(STATUS.into())
            } else if r.source.chat.server == Server::Group {
                self.store.group_receipt(id, &person, status)?
            } else {
                self.store.set_status(id, status)?
            };
            self.changed.extend(changed);
        }
        Ok(())
    }

    /// Read or looked at on the phone, or another of our devices.
    fn read_on_another(&mut self, r: &whatsapp_rust::types::events::Receipt) -> Result<()> {
        let chat = self.store.canonical(&ingest::id(&r.source.chat))?;
        let ids: Vec<String> = r.message_ids.iter().map(|i| i.to_string()).collect();
        if chat == STATUS {
            for id in &ids {
                if self.store.seen_elsewhere(id)? {
                    self.changed.insert(STATUS.into());
                }
            }
        } else if self.store.read_elsewhere(&chat, &ids)? {
            self.changed.insert(chat);
        }
        Ok(())
    }

    fn stopped_typing(&mut self, chat: &str, person: &str) -> Result<()> {
        if self
            .typing
            .remove(&(chat.to_string(), person.to_string()))
            .is_some()
        {
            self.show_typing(chat)?;
        }
        Ok(())
    }

    fn show_typing(&self, chat: &str) -> Result<()> {
        let mut names = Vec::new();
        for (_, person) in self.typing.keys().filter(|(c, _)| c == chat) {
            names.push(self.store.person_name(person)?);
        }
        names.sort();
        (self.updates)(UiUpdate::Typing {
            chat: chat.into(),
            names,
        });
        Ok(())
    }

    fn say_typing(&self, chat: &str, active: bool) {
        if self.online
            && let Ok(chat) = chat.parse()
        {
            self.job(Job::Typing { chat, active });
        }
    }

    /// Keeps up with the chat on screen; both kinds of news end with the connection.
    fn watch_open(&mut self) {
        let chat = self.open.clone();
        if !self.online || chat.is_empty() || chat == STATUS {
            return;
        }
        if chat.ends_with("@newsletter") {
            if self.watched.insert(chat.clone()) {
                self.load_posts(&chat);
            }
            return;
        }
        if chat.ends_with("@g.us") {
            // Names, members and size of a group.
            if self.asked.insert(format!("members {chat}")) {
                self.regroup.remove(&chat);
                self.fetch_group(&chat);
            }
        } else if let Ok(jid) = chat.parse()
            && self.watched.insert(chat)
        {
            // Someone typing is reported only for people we asked about.
            self.job(Job::Watch(jid));
        }
    }

    /// Tells the UI whose account this is.
    fn show_me(&mut self) -> Result<()> {
        let Some(own) = self.network.as_ref().and_then(|n| n.client.pn()) else {
            return Ok(());
        };
        let id = ingest::id(&own);
        if self.me.is_empty() {
            self.store.set_me(std::slice::from_ref(&id));
        }
        // Our own name, and not the one we are saved under in the address book, which would
        // hide every change of it.
        let own_name = self.network.as_ref().map(|n| n.client.push_name());
        let name = match own_name.filter(|name| !name.is_empty()) {
            Some(name) => name,
            None => self.store.person_name(&id)?,
        };
        crate::accounts::remember(&self.home, |card| {
            card.name.clone_from(&name);
            card.number = crate::view::number(&id);
        });
        (self.updates)(UiUpdate::Me { id, name });
        Ok(())
    }

    /// For the menu of the accounts, which cannot look into the history of one that is not
    /// in use.
    fn keep_own_photo(&self, id: &str, jpeg: &[u8]) -> Result<()> {
        let Some(own) = self.network.as_ref().and_then(|n| n.client.pn()) else {
            return Ok(());
        };
        if self.store.canonical(&ingest::id(&own))? == id {
            crate::accounts::remember(&self.home, |card| card.photo = jpeg.to_vec());
        }
        Ok(())
    }

    fn load_avatar(&mut self, id: &str) -> Result<()> {
        let asked = id;
        let id = self.store.canonical(id)?;
        if id == STATUS {
            let picture = None;
            (self.updates)(UiUpdate::Avatar { id, picture });
            return Ok(());
        }
        if asked != id {
            let names = self.also_asked.entry(id.clone()).or_default();
            names.insert(asked.into());
        }
        let stored = self.store.avatar(&id)?;
        // Earlier versions never asked for the photo of a channel, and noted that it has none.
        let unasked = |a: &Avatar| id.ends_with("@newsletter") && a.jpeg.is_empty();
        let checked = stored
            .as_ref()
            .filter(|a| !unasked(a))
            .map_or(0, |a| a.checked);
        if let Some(stored) = stored {
            self.keep_own_photo(&id, &stored.jpeg)?;
            self.tell_avatar(&id, media::load_avatar(&stored.jpeg));
        }
        if (now() - checked).abs() >= AVATAR_FRESH {
            self.want_avatar(id)?;
        }
        Ok(())
    }

    /// Under every id that the window asked with: groups know people by another one.
    fn tell_avatar(&self, id: &str, picture: Option<Picture>) {
        for other in self.also_asked.get(id).into_iter().flatten() {
            (self.updates)(UiUpdate::Avatar {
                id: other.clone(),
                picture: picture.clone(),
            });
        }
        let id = id.into();
        (self.updates)(UiUpdate::Avatar { id, picture });
    }

    fn want_avatar(&mut self, id: String) -> Result<()> {
        if !self.online {
            self.faces.insert(id);
        } else if self.asked.insert(format!("avatar {id}"))
            && let Some(n) = &self.network
        {
            let known = self.store.avatar(&id)?.map(|a| a.picture);
            let known = known.filter(|picture| !picture.is_empty());
            let common = self.store.common_group(&id)?;
            let community = self.store.is_community(&id)?;
            let _ = n.avatars.send(avatars::Wanted {
                id,
                known,
                common,
                community,
            });
        }
        Ok(())
    }

    fn avatar_found(&mut self, id: String, found: Option<avatars::Found>) -> Result<()> {
        let (picture, jpeg) = match found {
            // Asked again with the next connection.
            None => {
                self.faces.insert(id);
                return Ok(());
            }
            Some(avatars::Found::Same) => return self.store.avatar_checked(&id, now()),
            Some(avatars::Found::Nothing) => (String::new(), vec![]),
            Some(avatars::Found::New { picture, jpeg }) => (picture, jpeg),
        };
        let shown = media::load_avatar(&jpeg);
        let avatar = Avatar {
            picture,
            jpeg,
            checked: now(),
        };
        self.store.set_avatar(&id, &avatar)?;
        self.keep_own_photo(&id, &avatar.jpeg)?;
        self.tell_avatar(&id, shown);
        Ok(())
    }

    fn command(&mut self, command: Command) -> Result<()> {
        if let Command::LoadMessages { chat, before: None } | Command::LoadFrom { chat, .. } =
            &command
        {
            if self.open != *chat {
                // The next visit to a channel looks for news again.
                self.watched.retain(|c| !c.ends_with("@newsletter"));
            }
            if self.open != *chat {
                self.open.clone_from(chat);
                self.show_members(chat)?;
            }
            self.watch_open();
        }
        if command == Command::LoadStatuses {
            self.tell_audience()?;
        }
        if let Command::FindPeople { query } = &command
            && let Some(number) = full_number(query, &self.own_number())
        {
            // Whoever is not saved can be chosen by number.
            let address = format!("{number}@s.whatsapp.net");
            let mut found = self.store.find_people(&number)?;
            if found.iter().all(|p| p.address != address) {
                let name = self.store.person_name(&address)?;
                found.push(crate::model::Mention { address, name });
            }
            (self.updates)(UiUpdate::People(found));
            return Ok(());
        }
        if handle_local(self.store, &command, self.updates)? {
            return Ok(());
        }
        match command {
            Command::SaveContact {
                who,
                first,
                last,
                on_phone,
            } => self.save_contact(&who, &first, &last, on_phone)?,
            Command::ForgetContact(id) => self.forget_contact(&id)?,
            Command::SecurityCode(id) => self.security_code(id),
            Command::StartMeta => self.start_meta(),
            Command::StartCall { chat, video } => self.start_call(&chat, video)?,
            Command::StartGroupCall {
                chat,
                people,
                video,
            } => self.start_group_call(chat, people, video)?,
            Command::MakeCallLink { video } => self.make_call_link(video),
            Command::LookAtCallLink(url) => self.look_at_call_link(url),
            Command::JoinCallLink { url, camera } => self.join_call_link(url, camera)?,
            Command::CallMore(people) => self.call_more(people)?,
            Command::RingAgain(who) => self.ring_again(&who)?,
            Command::RaiseHand(up) => self.raise_hand(up),
            Command::ReactInCall(emoji) => self.react_in_call(emoji),
            Command::Volume { who, percent } => self.set_volume(&who, percent),
            Command::Admit { who, yes } => self.admit(&who, yes),
            Command::Approval(on) => self.set_approval(on),
            Command::LookForScreens => self.look_for_screens(),
            Command::ShareScreen(target) => self.share_screen(target),
            Command::AnswerCall { call, camera } => self.answer_call(&call, camera)?,
            Command::DeclineCall(call) => self.decline_call(&call)?,
            Command::HangUp => self.hang_up(),
            Command::SaveSettings(new) => self.use_devices(&new),
            Command::MuteCall(on) => self.mute_call(on),
            Command::Film(on) => self.film(on),
            Command::AnswerVideo(how) => self.answer_video(how),
            Command::PostStatus { text, paper } => self.post_status(text, paper)?,
            Command::SeeStatus { target } => self.see_status(target)?,
            Command::SendText {
                chat,
                text,
                quoted,
                mentions,
            } => {
                let chat = self.store.canonical(&chat)?;
                let chat = self.answer_status(chat, quoted.as_ref())?;
                if !self.may_post(&chat)? {
                    return Ok(());
                }
                if self.writing.take().is_some() {
                    self.say_typing(&chat, false);
                }
                let url = crate::view::first_link(&text)
                    .unwrap_or_default()
                    .to_string();
                let (body, mentions) = self.wire(&chat, text, mentions)?;
                let carded = !url.is_empty()
                    && chat != STATUS
                    && !std::mem::take(&mut self.no_card)
                    && self.store.settings()?.cards;
                let key = self.queue(Outgoing {
                    chat,
                    kind: Kind::Text,
                    body,
                    mentions,
                    quoted_id: quoted.map(|q| q.id),
                    forwarded: false,
                    media: None,
                })?;
                if carded {
                    match self.looked.take().filter(|(u, _)| *u == url) {
                        Some((_, Some(card))) => self.store.set_preview(&key, &card)?,
                        // The page says nothing.
                        Some(_) => {}
                        None => {
                            self.unlooked.insert(key.id, url);
                        }
                    }
                }
                self.send_pending()?;
            }
            Command::SendFiles {
                chat,
                files,
                kind,
                caption,
                quoted,
                mentions,
            } => {
                let chat = self.store.canonical(&chat)?;
                let chat = self.answer_status(chat, quoted.as_ref())?;
                if !self.may_post(&chat)? {
                    return Ok(());
                }
                let (caption, mentions) = self.wire(&chat, caption, mentions)?;
                self.prepare(chat, files, kind, caption, quoted.map(|q| q.id), mentions);
            }
            Command::SendVoice {
                chat,
                voice,
                quoted,
            } => {
                let chat = self.store.canonical(&chat)?;
                let chat = self.answer_status(chat, quoted.as_ref())?;
                match media::prepare_voice(&self.folder, voice) {
                    Ok(file) => {
                        self.queue(Outgoing {
                            chat,
                            kind: Kind::Audio,
                            body: String::new(),
                            mentions: vec![],
                            quoted_id: quoted.map(|q| q.id),
                            forwarded: false,
                            media: Some(file),
                        })?;
                        self.send_pending()?;
                    }
                    Err(e) => self.error(&say!("Pesan suara tidak bisa disimpan: {e}", e)),
                }
            }
            Command::LoadPicture { row, side, full } => {
                // A video is fetched only to be played.
                if let Some(video) = self.store.media(row)?
                    && video.mime.starts_with("video/")
                {
                    let preview = media::load_thumbnail(row, &video.thumbnail);
                    let shown = preview.map_or_else(
                        || media::dark(row),
                        |p| Picture {
                            preview: false,
                            ..p
                        },
                    );
                    (self.updates)(UiUpdate::Picture(shown));
                    return Ok(());
                }
                if self.store.media(row)?.is_none() && self.store.preview(row)?.is_some() {
                    return self.show_card(row, side);
                }
                if let Some(map) = self.store.map(row)? {
                    (self.updates)(match media::load_card(row, &map, side * 2) {
                        Some(picture) => UiUpdate::Picture(picture),
                        None => UiUpdate::PictureFailed(row),
                    });
                    return Ok(());
                }
                self.with_file(row, Then::Show { side, full })?;
            }
            Command::LookUp { url } => self.look_up(url)?,
            Command::DropCard => {
                self.no_card = true;
                self.looking.fetch_add(1, Ordering::Relaxed);
            }
            Command::LoadAvatar { id } => self.load_avatar(&id)?,
            Command::ViewAvatar { id, side } => {
                if !self.online {
                    let picture = None;
                    (self.updates)(UiUpdate::AvatarFull { id, picture });
                    return Ok(());
                }
                let person = self.store.canonical(&id)?;
                let wanted = avatars::Wanted {
                    common: self.store.common_group(&person)?,
                    community: self.store.is_community(&person)?,
                    id: person,
                    known: None,
                };
                self.ask(|client| async move {
                    let kind = whatsapp_rust::ProfilePictureType::Full;
                    let picture = match avatars::fetch(&client, &wanted, kind).await {
                        Some(avatars::Found::New { jpeg, .. }) => {
                            let decoding =
                                tokio::task::spawn_blocking(move || media::load_bytes(&jpeg, side));
                            decoding.await.ok().flatten()
                        }
                        _ => None,
                    };
                    Some(From::AvatarFull(id, picture))
                });
            }
            Command::OpenFile { row } => self.with_file(row, Then::Open)?,
            Command::CopyImage { row } => self.with_file(row, Then::Copy)?,
            Command::PlayFile { row } => self.with_file(row, Then::Play)?,
            Command::Chat { chat, action } => self.chat_action(&chat, action)?,
            Command::Star { target, on } => self.own_change(target, Some(on))?,
            Command::DeleteForMe { target } => self.own_change(target, None)?,
            Command::LoadInfo { id } => self.load_info(&id)?,
            Command::CreatePoll {
                chat,
                question,
                options,
                many,
            } => self.create_poll(&chat, question, options, many)?,
            Command::Vote { target, options } => self.vote(target, options)?,
            Command::Pin { target, on } => self.change(target, Change::Pin(on))?,
            Command::CreateGroup { name, people } => self.create_group(name, people),
            Command::LoadInvite { chat } => self.load_invite(&chat),
            Command::LoadRequests { chat } => self.load_requests(&chat)?,
            Command::SaveName(name) => self.save_name(name),
            Command::SaveAbout(about) => self.save_about(about),
            Command::SavePhoto { group, file } => self.save_photo(group, file),
            Command::SendSticker { chat, row, quoted } => self.send_sticker(&chat, row, quoted)?,
            Command::LoadStickers => self.show_stickers()?,
            Command::KeepSticker { row, on } => self.keep_sticker(row, on)?,
            Command::TrySticker(recipe) => self.try_sticker(recipe),
            Command::MakeSticker { recipe, chat } => self.make_sticker(recipe, chat),
            Command::PlaySticker { row } => self.play_sticker(row)?,
            Command::LoadCommunity { id } => self.load_community(id)?,
            Command::CreateCommunity { name, about } => self.create_community(name, about),
            Command::JoinBranch { community, id } => self.join_branch(community, id),
            Command::LookForUpdate => self.look_for_update(),
            Command::InstallUpdate(release) => self.install_update(release),
            Command::EmojiFont(file) => self.emoji_font(Some(file)),
            Command::FindPlace => self.ask(|_| async {
                let found = tokio::task::spawn_blocking(crate::place::find).await;
                Some(From::Told(vec![UiUpdate::Found(found.ok().flatten())]))
            }),
            Command::SendPlace { chat, place, name } => {
                let chat = self.store.canonical(&chat)?;
                if !self.may_post(&chat)? {
                    return Ok(());
                }
                let key = self.queue(Outgoing {
                    chat,
                    kind: Kind::Place,
                    body: name.trim().into(),
                    mentions: vec![],
                    quoted_id: None,
                    forwarded: false,
                    media: None,
                })?;
                self.store.set_place(&key, place)?;
                self.unmapped.insert(key.id);
                self.send_pending()?;
            }
            Command::LoadMap {
                middle,
                zoom,
                width,
                height,
            } => {
                let maps = self.maps.clone();
                self.ask(|_| async move {
                    let draw = move || maps.draw(middle, zoom, width, height);
                    let map = tokio::task::spawn_blocking(draw).await.ok().flatten();
                    Some(From::Told(vec![UiUpdate::Map(map)]))
                });
            }
            Command::DrawPlace { row } => {
                if let Some(place) = self.store.place(row)? {
                    let maps = self.maps.clone();
                    self.ask(|_| async move {
                        let draw = move || maps.small(place);
                        let map = tokio::task::spawn_blocking(draw).await.ok().flatten();
                        Some(From::Mapped(row, map))
                    });
                }
            }
            Command::SearchPlace(words) => self.ask(|_| async move {
                let search = move || crate::map::search(&words);
                let found = tokio::task::spawn_blocking(search).await.ok().flatten();
                Some(From::Told(vec![UiUpdate::Spots(found)]))
            }),
            Command::Nearby(place) => self.ask(|_| async move {
                let search = move || crate::map::nearby(place);
                let found = tokio::task::spawn_blocking(search).await.ok().flatten();
                Some(From::Told(vec![UiUpdate::Spots(found)]))
            }),
            Command::CreateEvent { chat, meeting } => self.create_event(&chat, meeting)?,
            Command::AddBranch {
                community,
                name,
                people,
            } => self.add_branch(community, name, people)?,
            Command::SendContacts { chat, people } => self.send_contacts(&chat, people)?,
            Command::Wallpaper(file) => self.wallpaper(file),
            Command::LoadAi => self.load_ai(),
            Command::SaveAiKey(key) => self.save_ai_key(key),
            Command::Ask { row, wish } => self.ask_ai(row, wish)?,
            Command::Digest { chat, span } => self.digest(chat, span)?,
            Command::FetchFile { row } => self.with_file(row, Then::Keep)?,
            Command::ForgetStatusFiles => self.forget_status_files()?,
            // Asked too early it could only fail, so it waits for the connection.
            Command::LoadPrivacy if !self.online => self.wants_account = true,
            Command::LoadPrivacy => self.load_account(),
            Command::SetPrivacy(item, who) => self.set_privacy(item, who),
            Command::LoadChannels => self.load_channels(),
            Command::StartChat { who } => self.find_and_start(&who)?,
            Command::SaveFile { row, to } => self.with_file(row, Then::Save(to))?,
            Command::LoadPack { row } => self.with_file(row, Then::Pack)?,
            Command::KeepFile { row, folder, name } => {
                self.with_file(row, Then::SaveIn(folder, name))?;
            }
            Command::Forward { sources, chats } => {
                for source in sources {
                    if !self.forward(source, &chats)? {
                        break;
                    }
                }
                self.send_pending()?;
            }
            Command::Retry { target } => {
                if self.store.retry(&target.id)? {
                    self.changed.insert(self.store.canonical(&target.chat)?);
                    self.send_pending()?;
                }
            }
            Command::React { target, emoji } => self.change(target, Change::React(emoji))?,
            Command::Edit {
                target,
                text,
                mentions,
            } => {
                let (body, mentions) = self.wire(&target.chat, text, mentions)?;
                self.change(target, Change::Edit { body, mentions })?;
            }
            Command::Revoke { target } => {
                match self.store.message(&self.current_key(target.clone())?)? {
                    // WhatsApp never got it, so there is nothing to take back.
                    Some(m) if m.status == Status::Failed && target.from_me() => {
                        self.store.delete_message(&m.key)?;
                        self.changed.insert(m.key.chat);
                    }
                    _ => self.change(target, Change::Revoke)?,
                }
            }
            Command::MarkRead { chat } => {
                let chat = self.store.canonical(&chat)?;
                if self.store.mark_read(&chat)? {
                    self.changed.insert(chat);
                    self.send_reads()?;
                }
            }
            Command::LoadMembers { chat } => {
                // Those who wrote here are known at once; the full list may follow.
                if self.store.member_list(&chat)?.is_empty() {
                    let members = self.store.senders(&chat)?;
                    (self.updates)(UiUpdate::Members {
                        chat: chat.clone(),
                        members,
                    });
                } else {
                    self.show_members(&chat)?;
                }
                // Asked again as long as nobody answered.
                let known = self.store.has_member_list(&chat)?;
                if self.asked.insert(format!("members {chat}")) || !known && self.online {
                    self.fetch_group(&chat);
                }
            }
            Command::Typing { chat } => {
                let now = Instant::now();
                let said = match &self.writing {
                    Some((c, _, said)) if *c == chat && now < *said + TYPING_REPEAT => *said,
                    _ => {
                        self.say_typing(&chat, true);
                        now
                    }
                };
                self.writing = Some((chat, now, said));
            }
            Command::Focus(focused) => {
                self.focused = focused;
                if self.online {
                    self.job(Job::Online(focused));
                }
            }
            Command::NewQr => self.end = Some(End::Restart),
            Command::LinkNumber(number) => {
                let Some(number) = to_link(&number.0) else {
                    (self.updates)(UiUpdate::LinkCodeFailed(
                        t("Tulis nomor dengan kode negara, misalnya +62 812 3456 7890.").into(),
                    ));
                    return Ok(());
                };
                let number = crate::model::Secret(number);
                if self.over {
                    self.past.number = Some(number);
                    self.end = Some(End::Restart);
                } else if self.codes_there {
                    self.link_number(number);
                } else {
                    self.past.number = Some(number);
                }
            }
            // Not in a hurry: that would look like a robot.
            Command::Reconnect if !self.online && !self.logging_out => {
                let now = Instant::now();
                let next = self.past.pushed.map(|t| t + RECONNECT_PAUSE);
                if self.over {
                    self.show(Connection::Connecting);
                    self.again_at = Some(next.map_or(now, |t| t.max(now)));
                    self.past.pushed = self.again_at;
                } else if next.is_none_or(|t| now > t) {
                    self.past.pushed = Some(now);
                    self.show(Connection::Connecting);
                    self.hurry(now);
                    self.ask(|_| async {
                        tokio::time::sleep(RECONNECT_WAIT).await;
                        Some(From::StillAway)
                    });
                }
            }
            Command::Reconnect => {}
            Command::LogOut => {
                self.hang_up();
                self.logging_out = true;
                (self.updates)(UiUpdate::Connection(Connection::Connecting));
                self.ask(|client| async move {
                    let report = timeout(Duration::from_secs(20), client.logout()).await;
                    let confirmed = report.is_ok_and(|r| {
                        matches!(r.deregistration, DeregistrationOutcome::Confirmed)
                    });
                    Some(From::LoggedOut(confirmed))
                });
            }
            // Handled by `handle_local`.
            Command::LoadChats
            | Command::Peek { .. }
            | Command::LoadMessages { .. }
            | Command::LoadFrom { .. }
            | Command::Reload { .. }
            | Command::LoadSettings
            | Command::LoadStarred { .. }
            | Command::LoadCalls
            | Command::CallsSeen
            | Command::Favorite { .. }
            | Command::Export { .. }
            | Command::LoadStatuses
            | Command::LoadViewers { .. }
            | Command::LoadReactions { .. }
            | Command::LoadLock
            | Command::SetLock { .. }
            | Command::Unlock(_)
            | Command::LoadEmoji
            | Command::UseEmoji(_)
            | Command::FindPeople { .. }
            | Command::LoadShared { .. }
            | Command::LoadBeside { .. }
            | Command::Search { .. }
            | Command::SaveDraft { .. } => {}
        }
        Ok(())
    }

    /// Queues a copy for each chat. `false` after telling why that is not possible.
    fn forward(&mut self, source: MessageKey, chats: &[String]) -> Result<bool> {
        let source = self.current_key(source)?;
        let Some(m) = self.store.message(&source)? else {
            self.error("Pesan ini sudah tidak ada, jadi tidak bisa diteruskan.");
            return Ok(false);
        };
        let media = self.store.media(m.cursor.row)?;
        let known = matches!(m.kind, Kind::Text | Kind::Card | Kind::Place) || media.is_some();
        if !known || m.revoked {
            self.error("Pesan jenis ini belum bisa diteruskan.");
            return Ok(false);
        }
        if media.as_ref().is_some_and(|m| m.source.is_empty()) {
            self.error("File ini belum selesai dikirim. Teruskan setelah terkirim.");
            return Ok(false);
        }
        // A file of a channel has no key, so others cannot be pointed to it.
        let old = self.server_now() - m.cursor.timestamp > FILE_KEPT
            || source.chat.ends_with("@newsletter");
        // Names instead of mentions: forwarding must not notify anyone.
        for chat in chats {
            let chat = self.store.canonical(chat)?;
            if !self.may_post(&chat)? {
                return Ok(false);
            }
            let media = match media.clone() {
                // WhatsApp may have deleted it, so ours is uploaded again.
                Some(m) if old => match media::duplicate(&self.folder, &m) {
                    Ok(file) => Some(Media {
                        file,
                        source: vec![],
                        ..m
                    }),
                    Err(_) => {
                        self.error("File ini sudah lama. Buka dulu, lalu teruskan lagi.");
                        return Ok(false);
                    }
                },
                // WhatsApp already has the file. It is fetched here again if looked at.
                media => media.map(|m| Media {
                    file: String::new(),
                    ..m
                }),
            };
            let key = self.queue(Outgoing {
                chat,
                // Contacts are passed on in words.
                kind: if m.kind == Kind::Card {
                    Kind::Text
                } else {
                    m.kind
                },
                body: m.body.clone(),
                mentions: vec![],
                quoted_id: None,
                forwarded: true,
                media,
            })?;
            if let Some(place) = m.place {
                self.store.set_place(&key, place)?;
                if let (Some(map), Some(row)) =
                    (self.store.map(m.cursor.row)?, self.store.row_of(&key)?)
                {
                    self.store.set_map(row, &map)?;
                }
            }
            if let Some(card) = self.store.preview(m.cursor.row)? {
                self.store.set_preview(&key, &card)?;
            }
        }
        Ok(true)
    }

    /// Stores a message of ours as pending.
    fn queue(&mut self, m: Outgoing) -> Result<MessageKey> {
        let chat = m.chat;
        let id = match &self.network {
            Some(n) => n.client.generate_message_id().into_string(),
            None => format!("test-{}", self.store.pending()?.len()),
        };
        let expiration = match chat.as_str() {
            STATUS => ingest::STATUS_SHOWN as u32,
            _ => self.store.expiration(&chat)?,
        };
        // Always below what is already there, whatever the clocks say. The server's
        // acknowledgement brings the exact time.
        let timestamp = self.server_now().max(self.store.newest(&chat)?);
        let key = MessageKey {
            chat: chat.clone(),
            sender: String::new(),
            id,
        };
        self.store.insert_message(&NewMessage {
            key: key.clone(),
            timestamp,
            kind: m.kind,
            body: m.body,
            quoted_id: m.quoted_id,
            status: Status::Pending,
            address: String::new(),
            mentions: m.mentions,
            forwarded: m.forwarded,
            expires_at: (expiration > 0).then(|| timestamp + i64::from(expiration)),
            media: m.media,
        })?;
        self.changed.insert(chat);
        Ok(key)
    }

    /// Hands every pending message to the outbox, oldest first. One left over from an
    /// earlier attempt keeps its id, so recipients never see it twice.
    fn send_pending(&mut self) -> Result<()> {
        if !self.online {
            return Ok(());
        }
        for m in self.store.pending()? {
            // Ticks in a group need to know how many people are in it.
            let group = &m.key.chat;
            if group.ends_with("@g.us")
                && !self.store.has_members(group)?
                && self.asked.insert(format!("members {group}"))
            {
                self.regroup.insert(group.clone());
            }
            let row = m.cursor.row;
            let key = m.key.clone();
            let media = self.store.media(row)?;
            if m.kind != Kind::Text && media.is_none() && m.place.is_none() {
                self.store.set_status(&m.key.id, Status::Failed)?;
                continue;
            }
            if let Some(media) = &media
                && media.source.is_empty()
            {
                // Uploads run on their own, so a large file does not hold up the rest.
                if self.uploading.insert(row) {
                    self.upload(row, m.key.id, media.clone());
                }
                continue;
            }
            if !self.sending.insert(m.key.id.clone()) {
                continue;
            }
            let Ok(chat) = m.key.chat.parse() else {
                self.store.set_status(&m.key.id, Status::Failed)?;
                continue;
            };
            if m.key.chat == STATUS {
                let body = match &media {
                    Some(media) => crate::view::caption(&m.body, &media.name).into(),
                    None => m.body,
                };
                match self.status_people()? {
                    Some(people) => self.job(Job::Status {
                        id: m.key.id,
                        body,
                        media,
                        paper: m.paper.unwrap_or(crate::story::PAPERS[0]),
                        people,
                    }),
                    None => {
                        self.store.set_status(&m.key.id, Status::Failed)?;
                    }
                }
                continue;
            }
            let quoted = match self.store.quoted_id(&m.key.id)? {
                Some(id) => match self.store.message_by_id(&m.key.chat, &id)? {
                    Some(m) => Some(quoted_message(m)),
                    None => self.store.message_by_id(STATUS, &id)?.map(quoted_message),
                },
                None => None,
            };
            let expiration = self.store.expiration(&m.key.chat)?;
            let body = match &media {
                Some(media) => crate::view::caption(&m.body, &media.name).into(),
                None => m.body,
            };
            let (body, mentions) = to_wire(body, m.mentions);
            let draw = self.unmapped.remove(&m.key.id);
            let look = self
                .unlooked
                .remove(&key.id)
                .map(|url| Box::new((key, url)));
            self.job(Job::Text {
                id: m.key.id,
                chat,
                body,
                mentions,
                quoted,
                forwarded: m.forwarded,
                expiration,
                media,
                place: m.place,
                map: self.store.map(row)?.unwrap_or_default().into(),
                draw: draw.then(|| Box::new((self.maps.clone(), row))),
                card: self.store.preview(row)?.map(Box::new),
                look,
            });
        }
        Ok(())
    }

    fn send_reads(&self) -> Result<()> {
        if !self.online {
            return Ok(());
        }
        for reads in self.store.unsent_reads()? {
            let Ok(jid) = reads.chat.parse() else {
                continue;
            };
            let by_sender = reads.by_sender.into_iter();
            self.job(Job::Read {
                chat: reads.chat,
                jid,
                count: reads.count,
                by_sender: by_sender
                    .filter_map(|(address, ids)| Some((address.parse().ok()?, ids)))
                    .collect(),
            });
        }
        self.send_views()
    }

    fn change(&mut self, target: MessageKey, change: Change) -> Result<()> {
        if !self.online {
            self.error("Sedang offline. Coba lagi setelah tersambung.");
            return Ok(());
        }
        if !target.from_me() && !matches!(change, Change::React(_) | Change::Pin(_)) {
            self.error("Hanya pesan sendiri yang bisa diubah.");
            return Ok(());
        }
        let target = self.current_key(target)?;
        let Some(m) = self.store.message(&target)? else {
            self.error("Pesan ini sudah tidak ada.");
            return Ok(());
        };
        if m.status <= Status::Pending && target.from_me() {
            self.error("Pesan ini belum terkirim.");
            return Ok(());
        }
        if target.chat == STATUS && change == Change::Revoke {
            return self.revoke_status(&m);
        }
        let captioned =
            matches!(change, Change::Edit { .. }) && matches!(m.kind, Kind::Image | Kind::Video);
        let media = match captioned {
            true => self.store.media(m.cursor.row)?.map(Box::new),
            false => None,
        };
        if let Ok(chat) = target.chat.parse() {
            // A reaction shows at once: the answer can take long, behind an upload even
            // very long. It is put back if it is not sent.
            let mut before = None;
            if let Change::React(emoji) = &change {
                before = Some(self.store.reaction(&target, "")?);
                if self.store.react(&target, "", emoji)? {
                    self.changed.insert(target.chat.clone());
                }
            }
            self.job(Job::Change {
                chat,
                author: m.address.parse().ok().filter(|_| !target.from_me()),
                target,
                change,
                media,
                before,
            });
        }
        Ok(())
    }
}

/// The number to link with. Nothing is known about us yet, so the country is that of
/// Windows.
fn to_link(written: &str) -> Option<String> {
    let region = sys_locale::get_locale().unwrap_or_default();
    full_number(written, if region.ends_with("ID") { "62" } else { "" })
}

/// Digits with the country code. Numbers written the local way get that of `own`.
fn full_number(written: &str, own: &str) -> Option<String> {
    let digits: String = written.chars().filter(char::is_ascii_digit).collect();
    let odd = |c: char| !c.is_ascii_digit() && !" +-().".contains(c);
    let number = match digits.strip_prefix('0') {
        _ if written.chars().any(odd) => return None,
        Some(rest) if rest.starts_with('0') => rest[1..].into(),
        // Which part of our number is the country code is known only for Indonesia.
        Some(rest) if own.starts_with("62") => format!("62{rest}"),
        Some(_) => return None,
        None => digits,
    };
    (8..=15).contains(&number.len()).then_some(number)
}

fn quoted_message(m: Message) -> Quoted {
    let from_me = m.key.from_me();
    let seconds = m.media.as_ref().map_or(0, |f| f.seconds);
    Quoted {
        id: m.key.id,
        status: m.key.chat == STATUS,
        author: m.address.parse().ok().filter(|_| !from_me),
        quote: Box::new(crate::model::Quote {
            from_me,
            author: String::new(),
            kind: Some(m.kind),
            body: m.body,
            status: m.key.chat == STATUS,
            row: m.cursor.row,
            timestamp: m.cursor.timestamp,
            seconds,
        }),
    }
}

impl Engine<'_> {
    /// As `to_wire`, and with the members of the group whose names were typed by hand.
    fn wire(
        &self,
        chat: &str,
        text: String,
        mut mentions: Vec<Mention>,
    ) -> Result<(String, Vec<String>)> {
        if chat.ends_with("@g.us") && text.contains('@') {
            let list = self.store.member_list(chat)?;
            let members = match list.is_empty() {
                true => self.store.senders(chat)?,
                false => groups::others(list),
            };
            mentions.extend(crate::view::typed_mentions(&text, &members, &mentions));
        }
        Ok(to_wire(text, mentions))
    }
}

/// Turns `@name` into the `@<user>` form WhatsApp uses, for people still in the text.
fn to_wire(mut text: String, mut mentions: Vec<Mention>) -> (String, Vec<String>) {
    // Longest first, so "@Ani" does not cut "@Anita" in half.
    mentions.sort_by_key(|m| std::cmp::Reverse(m.name.len()));
    let mut used = Vec::new();
    for m in mentions {
        let shown = format!("@{}", m.name);
        if text.contains(&shown) {
            let token = mention_token(&m.address);
            let whole = replace_word(&text, &shown, &token);
            // "@Raninya" is Rani too, but not if she is mentioned properly elsewhere.
            text = match whole == text {
                true => text.replace(&shown, &token),
                false => whole,
            };
            if !used.contains(&m.address) {
                used.push(m.address);
            }
        }
    }
    (text, used)
}
