//! Types shared by the store, the backends and the UI. No WhatsApp library types here.
use std::path::PathBuf;

/// Position of a message in a chat: newest first by `(timestamp, row)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Cursor {
    pub timestamp: i64,
    pub row: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Status {
    Failed = -1,
    Pending = 0,
    Sent = 1,
    Delivered = 2,
    Read = 3,
}

impl Status {
    pub fn from_i64(v: i64) -> Self {
        match v {
            i64::MIN..=-1 => Self::Failed,
            0 => Self::Pending,
            1 => Self::Sent,
            2 => Self::Delivered,
            _ => Self::Read,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Text = 0,
    Image = 1,
    Document = 2,
    Video = 3,
    /// Voice messages and other sound.
    Audio = 4,
    Sticker = 5,
    /// A place, contact or event, told in words.
    Card = 6,
    Poll = 7,
    /// A call nobody answered, told in words.
    Call = 8,
    /// A place on the map. Its text is the name and, below it, the address.
    Place = 9,
    /// Can be opened once, and only on the phone. Nothing of it is stored.
    Once = 97,
    /// Could not be decrypted yet; replaced if the sender's phone resends it.
    Waiting = 98,
    /// Not supported yet: shown as "open on your phone", never dropped.
    Unsupported = 99,
}

impl Kind {
    pub fn from_i64(v: i64) -> Self {
        match v {
            0 => Self::Text,
            1 => Self::Image,
            2 => Self::Document,
            3 => Self::Video,
            4 => Self::Audio,
            5 => Self::Sticker,
            6 => Self::Card,
            7 => Self::Poll,
            8 => Self::Call,
            9 => Self::Place,
            97 => Self::Once,
            98 => Self::Waiting,
            _ => Self::Unsupported,
        }
    }
}

/// `sender` is empty for our own messages: our JID has two forms (phone and LID),
/// and storing either would let the same message be saved twice.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct MessageKey {
    pub chat: String,
    pub sender: String,
    pub id: String,
}

impl MessageKey {
    pub fn from_me(&self) -> bool {
        self.sender.is_empty()
    }
}

/// A person mentioned in a text. Shown as `@name`, sent as `@<user part of address>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mention {
    pub address: String,
    pub name: String,
}

/// The address of a mention of the whole group, which WhatsApp writes as `@all`.
pub const EVERYONE: &str = "all";
/// In bigger groups only admins may mention everyone.
pub const MOST_FOR_EVERYONE: usize = 32;

impl Mention {
    pub fn everyone() -> Self {
        Mention {
            address: EVERYONE.into(),
            name: crate::lang::t("semua").into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewMessage {
    pub key: MessageKey,
    /// Unix seconds.
    pub timestamp: i64,
    pub kind: Kind,
    pub body: String,
    pub quoted_id: Option<String>,
    pub status: Status,
    /// The sender exactly as WhatsApp addressed them; needed to react, reply and send
    /// read receipts. Empty for our own messages.
    pub address: String,
    /// Addresses of mentioned people; `body` holds their `@<user>` form.
    pub mentions: Vec<String>,
    pub forwarded: bool,
    /// Unix seconds after which a disappearing message is deleted.
    pub expires_at: Option<i64>,
    pub media: Option<Media>,
}

/// The file of a photo or document message.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Media {
    /// Original file name; only documents have one.
    pub name: String,
    pub mime: String,
    pub size: u64,
    pub width: u32,
    pub height: u32,
    /// Length of a video or sound.
    pub seconds: u32,
    /// Path inside the media folder; empty until downloaded.
    pub file: String,
    /// Where WhatsApp keeps the file and its key, in the backend's own format. Empty
    /// while one of our own files is not uploaded yet. Secret: never log it.
    pub source: Vec<u8>,
    /// A tiny JPEG, or empty.
    pub thumbnail: Vec<u8>,
    /// Only of stickers.
    pub sticker: Sticker,
}

/// What a page says about itself, as the sender of its link saw it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Preview {
    pub title: String,
    pub text: String,
    pub url: String,
    /// Of its picture; 0 if it has none.
    pub width: u32,
    pub height: u32,
    /// JPEG.
    pub picture: Vec<u8>,
    /// Where a sharper picture can be downloaded; empty if there is none or it is here.
    pub source: Vec<u8>,
}

/// What a sticker is besides its picture.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sticker {
    /// SHA-256 of its file in Base64: the same sticker from anywhere has the same.
    pub hash: String,
    pub moves: bool,
    pub sounds: bool,
    /// Its sound inside the media folder; empty until downloaded.
    pub sound: String,
    /// The emoji it stands for; empty while unknown, "-" if it names none.
    pub feel: String,
}

/// One picture of a sticker.
#[derive(Clone, PartialEq, Eq)]
pub struct Frame {
    /// Four bytes per pixel, with the transparency already applied, compressed: a sticker
    /// can have a hundred of these.
    pub packed: Vec<u8>,
    /// Packed as a photo, because it looks like one: ten times smaller, nearly the same.
    photo: bool,
    /// When the next one follows, in milliseconds since the first.
    pub until: u32,
}

impl Frame {
    pub fn new(rgba: &[u8], width: u32, until: u32) -> Self {
        use std::io::Write;
        let level = flate2::Compression::fast();
        let mut packer = flate2::write::DeflateEncoder::new(vec![], level);
        let packed = packer.write_all(rgba).and_then(|()| packer.finish());
        let packed = packed.unwrap_or_default();
        // Drawings are small already, and stay exact.
        let photo = (packed.len() > rgba.len() / 8).then(|| as_photo(rgba, width));
        match photo.flatten() {
            Some(photo) => Self {
                packed: photo,
                photo: true,
                until,
            },
            None => Self {
                packed,
                photo: false,
                until,
            },
        }
    }

    /// Fills `rgba`; false if this was not a picture of that size.
    pub fn unpack(&self, rgba: &mut [u8]) -> bool {
        use std::io::Read;
        if self.photo {
            return from_photo(&self.packed, rgba).is_some();
        }
        let mut packed = flate2::read::DeflateDecoder::new(self.packed.as_slice());
        packed.read_exact(rgba).is_ok()
    }
}

fn as_photo(rgba: &[u8], width: u32) -> Option<Vec<u8>> {
    let height = (rgba.len() / 4) as u32 / width.max(1);
    let mut config = webp::WebPConfig::new().ok()?;
    config.quality = 85.;
    // The quickest: this happens for every picture of a sticker.
    config.method = 0;
    let packed = webp::Encoder::from_rgba(rgba, width, height).encode_advanced(&config);
    Some(packed.ok()?.to_vec())
}

fn from_photo(packed: &[u8], rgba: &mut [u8]) -> Option<()> {
    let photo = webp::Decoder::new(packed).decode()?;
    if photo.is_alpha() {
        let pixels = photo.as_chunks::<4>().0;
        let to = rgba.as_chunks_mut::<4>().0;
        (pixels.len() == to.len()).then_some(())?;
        for (to, &[r, g, b, a]) in to.iter_mut().zip(pixels) {
            // Packing changed the colours a little, but none may be brighter than this.
            *to = [r.min(a), g.min(a), b.min(a), a];
        }
    } else {
        let pixels = photo.as_chunks::<3>().0;
        let to = rgba.as_chunks_mut::<4>().0;
        (pixels.len() == to.len()).then_some(())?;
        for (to, &[r, g, b]) in to.iter_mut().zip(pixels) {
            *to = [r, g, b, 255];
        }
    }
    Some(())
}

/// A decoded sticker. One that does not move has a single frame.
#[derive(Clone, PartialEq, Eq)]
pub struct Moving {
    pub width: u32,
    pub height: u32,
    pub frames: Vec<Frame>,
    /// Only its first picture was read yet, and there are more.
    pub more: bool,
}

impl std::fmt::Debug for Moving {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self { width, height, .. } = self;
        write!(f, "Moving({width}x{height}, {} frames)", self.frames.len())
    }
}

/// How a picture is cut for a sticker.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Cut {
    #[default]
    Whole,
    Square,
    Circle,
}

/// A sticker about to be made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recipe {
    /// A photo, GIF, WebP or MP4.
    pub from: PathBuf,
    pub cut: Cut,
    /// Any sound file, or a video for the sound in it.
    pub sound: Option<PathBuf>,
}

/// A saved or used sticker, as the panel lists it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Kept {
    pub row: i64,
    pub hash: String,
    pub sounds: bool,
    pub moves: bool,
    /// As in [`Sticker`].
    pub feel: String,
}

/// Where a sticker comes from, as its file tells, and the others of it that are here.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Pack {
    pub name: String,
    pub maker: String,
    pub stickers: Vec<Kept>,
}

/// What the message list needs to know about a [`Media`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MediaInfo {
    pub name: String,
    pub size: u64,
    pub width: u32,
    pub height: u32,
    /// Of a document: its pages, 0 if they are not known.
    pub seconds: u32,
    /// Only of stickers, as in [`Sticker`].
    pub hash: String,
    pub sounds: bool,
}

/// A decoded photo, already scaled for its place on screen.
#[derive(Clone, PartialEq, Eq)]
pub struct Picture {
    pub row: i64,
    pub width: u32,
    pub height: u32,
    /// Three bytes per pixel.
    pub rgb: Vec<u8>,
    /// Only the tiny preview; the real one is on its way.
    pub preview: bool,
    /// For the viewer rather than for a bubble.
    pub full: bool,
}

impl std::fmt::Debug for Picture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Picture({}, {}x{})", self.row, self.width, self.height)
    }
}

/// What a status in words is written on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Paper {
    /// 0xRRGGBB
    pub color: u32,
    /// WhatsApp's number of the font.
    pub font: i32,
}

/// The message a reply points at. Fields are empty if it is not stored here.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Quote {
    pub from_me: bool,
    pub author: String,
    /// `None` if the message is not stored here.
    pub kind: Option<Kind>,
    pub body: String,
    /// It is a status that was answered.
    pub status: bool,
    /// Where the quoted message is stored, for its picture; 0 if it is not.
    pub row: i64,
    /// With `row`, where it is in its chat.
    pub timestamp: i64,
    /// How long a quoted video or sound lasts.
    pub seconds: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub cursor: Cursor,
    pub key: MessageKey,
    /// Empty for our own messages.
    pub sender_name: String,
    /// The name is the one they gave themselves: they are not in the address book.
    pub stranger: bool,
    pub address: String,
    pub kind: Kind,
    /// `None` for photos and documents stored before files were supported.
    pub media: Option<MediaInfo>,
    /// Mentions appear by name.
    pub body: String,
    pub mentions: Vec<Mention>,
    /// We are one of those mentioned.
    pub tags_me: bool,
    pub quote: Option<Quote>,
    pub status: Status,
    pub forwarded: bool,
    pub edited: bool,
    pub revoked: bool,
    pub starred: bool,
    pub poll: Option<Poll>,
    pub place: Option<Place>,
    /// The card of a link in the text, without its picture.
    pub link: Option<Preview>,
    /// Only a status in words has one.
    pub paper: Option<Paper>,
    /// `(emoji, count)`.
    pub reactions: Vec<(String, u32)>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Chat {
    pub id: String,
    pub name: String,
    pub is_group: bool,
    pub unread: u32,
    /// Marked as unread by hand.
    pub marked: bool,
    pub pinned: bool,
    pub archived: bool,
    /// Only listed in the folder behind the password.
    pub locked: bool,
    /// Unix seconds; 0 when not muted.
    pub muted_until: i64,
    /// The message pinned at the top, in one line.
    pub pinned_message: Option<Pinned>,
    /// Only admins may write here, and we are not one.
    pub quiet: bool,
    pub draft: String,
    /// The people mentioned in the draft.
    pub draft_mentions: Vec<Mention>,
    /// The unread messages that mention us, oldest first.
    pub tags: Vec<Cursor>,
    /// Who wrote the last message; empty if it was us.
    pub last_sender: String,
    /// The community this group belongs to; empty if none.
    pub parent: String,
    pub community: Community,
    /// How far our own last message has come.
    pub last_status: Option<Status>,
    pub last_body: String,
    pub last_kind: Option<Kind>,
    /// The last message answers a status.
    pub last_to_status: bool,
    pub last_timestamp: i64,
}

/// A newer version of Walrust.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    /// What is new, as written on GitHub.
    pub notes: String,
    pub url: String,
    /// Of the file at `url`, in small hexadecimal letters.
    pub sha256: String,
}

/// What came out of looking for a newer version, or of installing it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Update {
    /// This is the newest.
    Newest,
    Found(Release),
    /// It runs from the next start on.
    Installed,
    /// Told in words.
    Failed(String),
}

/// Where status updates of others arrive.
pub const STATUS: &str = "status@broadcast";

/// Saved stickers are the messages of this chat, which is never listed. Their ids are
/// the hashes.
pub const STICKERS: &str = "stickers@walrust";

/// What a group is to a community.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Community {
    #[default]
    None = 0,
    /// The community itself, where nobody can write.
    Itself = 1,
    /// Where its admins tell everybody something.
    News = 2,
}

impl Community {
    pub fn from_i64(v: i64) -> Self {
        match v {
            1 => Self::Itself,
            2 => Self::News,
            _ => Self::None,
        }
    }
}

/// A group of a community, joined or not.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Branch {
    pub id: String,
    pub name: String,
    pub members: u32,
    pub joined: bool,
    pub news: bool,
}

/// Degrees north and east, in millionths.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Place {
    pub north: i32,
    pub east: i32,
}

/// A place with a name, as the map knows it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Spot {
    pub place: Place,
    pub name: String,
    pub address: String,
}

/// How a call ended.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Outcome {
    #[default]
    Answered = 0,
    /// Nobody took it.
    Missed = 1,
    Declined = 2,
}

/// A call that is over.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PastCall {
    /// WhatsApp's id of it: the same one can be told about several times.
    pub id: String,
    /// The person or group.
    pub chat: String,
    /// Only when read.
    pub name: String,
    /// We made it.
    pub mine: bool,
    pub video: bool,
    pub started: i64,
    pub seconds: u32,
    pub outcome: Outcome,
}

/// Something to meet for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Meeting {
    pub name: String,
    pub about: String,
    pub place: String,
    /// In Unix seconds.
    pub starts: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pinned {
    pub cursor: Cursor,
    pub key: MessageKey,
    /// Its text in one line.
    pub line: String,
}

/// The question is the text of the message.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Poll {
    pub options: Vec<PollOption>,
    /// More than one option can be chosen.
    pub many: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PollOption {
    pub name: String,
    pub votes: u32,
    /// We voted for it.
    pub mine: bool,
    /// Everybody else who did, the latest first.
    pub voters: Vec<Mention>,
}

/// A recorded voice message.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Voice {
    /// Opus in an Ogg file.
    pub ogg: Vec<u8>,
    pub seconds: u32,
    /// How loud each part is, from 0 to 100.
    pub waveform: Vec<u8>,
}

/// What can be done with a whole chat; the phone follows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChatAction {
    Pin(bool),
    Archive(bool),
    /// Behind the password, or back to the others.
    Lock(bool),
    /// Until this time in Unix seconds, `i64::MAX` for always, 0 for no longer.
    Mute(i64),
    Unread(bool),
    Block(bool),
    Delete,
    /// All messages go, the chat stays.
    Clear,
    /// New messages disappear after this many seconds; 0 keeps them.
    Timer(u32),
    /// The rest is for groups.
    Rename(String),
    Add(Vec<String>),
    Remove(String),
    Admin(String, bool),
    /// An empty one is removed.
    Describe(String),
    /// Changes one of the [`Rules`].
    Rule(Rule, bool),
    /// Lets someone in who asked to join, or not.
    Admit(String, bool),
    Leave,
}

/// What a group allows its members. Admins may do everything.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rules {
    /// Only admins may change the name, the photo and the description.
    pub locked: bool,
    /// Only admins may write.
    pub quiet: bool,
    /// Admins decide who gets in.
    pub approval: bool,
    /// Members may add others.
    pub open: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rule {
    Locked,
    Quiet,
    Approval,
    Open,
}

impl Rules {
    pub fn set(&mut self, rule: Rule, on: bool) {
        *match rule {
            Rule::Locked => &mut self.locked,
            Rule::Quiet => &mut self.quiet,
            Rule::Approval => &mut self.approval,
            Rule::Open => &mut self.open,
        } = on;
    }

    pub fn to_i64(self) -> i64 {
        let all = [self.locked, self.quiet, self.approval, self.open];
        let bits = all.iter().enumerate();
        bits.map(|(i, on)| i64::from(*on) << i).sum()
    }

    pub fn from_i64(bits: i64) -> Self {
        let on = |i: i64| bits >> i & 1 == 1;
        Rules {
            locked: on(0),
            quiet: on(1),
            approval: on(2),
            open: on(3),
        }
    }
}

/// Who may see something, as WhatsApp's settings have it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Audience {
    #[default]
    Everyone,
    Contacts,
    /// Contacts, except some chosen on the phone.
    Except,
    Nobody,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrivacyItem {
    LastSeen,
    Photo,
    About,
    Groups,
    /// Off also hides those of others from us.
    ReadReceipts,
}

impl PrivacyItem {
    pub const ALL: [Self; 5] = [
        Self::LastSeen,
        Self::Photo,
        Self::About,
        Self::Groups,
        Self::ReadReceipts,
    ];
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Member {
    pub id: String,
    pub name: String,
    /// Empty if we may not know it.
    pub number: String,
    pub admin: bool,
    pub me: bool,
}

/// A call we take part in.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Call {
    pub chat: String,
    pub name: String,
    pub stage: Stage,
    pub muted: bool,
    /// Somebody is or was seen in it.
    pub video: bool,
    /// The other side gets the picture of our camera.
    pub camera: bool,
    /// We get theirs.
    pub sees: bool,
    /// They turned their camera on and ask whether we want to see it.
    pub asks: bool,
    /// With several people, so everybody is in `people`.
    pub group: bool,
    /// The others, in the order they are shown.
    pub people: Vec<Caller>,
    /// Our own hand is up.
    pub hand: bool,
    /// The emoji we show; empty for none.
    pub reaction: String,
    /// Our screen is shown instead of our camera.
    pub shares: bool,
    /// Volumes can be changed, and it is known who speaks.
    pub apart: bool,
    /// The link that others can join with; empty without one.
    pub link: String,
    /// We wait until somebody lets us in.
    pub lobby: bool,
    /// Those who wait until we let them in: id and name.
    pub waiting: Vec<(String, String)>,
    /// Whether people have to wait; `None` if that is not ours to say.
    pub approval: Option<bool>,
}

/// Somebody else in a call with several people.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Caller {
    /// As the call knows them.
    pub id: String,
    /// Whose name and photo it is.
    pub person: String,
    pub name: String,
    pub presence: Presence,
    pub muted: bool,
    pub hand: bool,
    /// Their camera is on, as far as they said.
    pub sees: bool,
    /// What we see is their screen.
    pub shares: bool,
    /// Empty for none.
    pub reaction: String,
    /// How loud we hear them, in percent.
    pub volume: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Presence {
    /// In the call.
    Here = 0,
    #[default]
    Ringing = 1,
    /// Did not answer, or left.
    Away = 2,
}

/// The most people that WhatsApp puts into one call, us included.
pub const MOST_CALLERS: usize = 32;

/// Something of this PC that can be shown in a call, as the system knows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Target {
    Screen(isize),
    Window(isize),
}

/// What is known of a link before joining.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkedCall {
    pub url: String,
    pub video: bool,
    /// Who made it.
    pub name: String,
    /// Somebody has to let us in.
    pub waits: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Stage {
    #[default]
    Calling = 1,
    Ringing = 2,
    Connecting = 3,
    Active = 4,
}

/// More about a person or group.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Info {
    pub id: String,
    /// What people write about themselves, or the description of a group.
    pub about: String,
    pub blocked: bool,
    pub name: String,
    /// The name comes from the address book.
    pub saved: bool,
    pub members: Vec<Member>,
    /// See [`ChatAction::Timer`].
    pub timer: u32,
    /// Groups that both of us are in.
    pub common: Vec<Common>,
    pub rules: Rules,
    /// `None` for everybody who has no business account.
    pub business: Option<Business>,
}

/// What a business tells about itself. What it leaves out is empty.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Business {
    /// Such as "Bakery".
    pub kind: String,
    pub about: String,
    pub address: String,
    pub email: String,
    pub sites: Vec<String>,
    /// In words, one line for days that are alike.
    pub hours: String,
    /// Where WhatsApp shows what it sells.
    pub catalog: String,
}

/// When a business is open on a day.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Open {
    Always,
    /// By appointment.
    Asked,
    /// Minutes after midnight, where the business is.
    Between(u32, u32),
}

/// A group that someone else is in too.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Common {
    pub id: String,
    /// The names of some members, us last.
    pub people: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Connection {
    Connecting,
    Online,
    Offline(Trouble),
    LoggedOut,
}

/// Why there is no connection, as far as that is known.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Trouble {
    #[default]
    Unknown,
    /// This PC has no way to the internet.
    NoInternet,
    /// There is one, but no server of WhatsApp answers.
    Unreachable,
    /// WhatsApp wants a newer version of the app.
    Outdated,
    /// Another program took over this session.
    Replaced,
    /// WhatsApp turned the account away.
    Refused,
}

/// Choices of the user. They stay on this PC, also after logging out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    pub theme: Theme,
    pub notify: bool,
    /// Show the text of a message in its notification.
    pub preview: bool,
    /// Enter sends; otherwise it starts a new line and Ctrl+Enter sends.
    pub enter_sends: bool,
    /// Closing the window keeps Walrust running next to the clock.
    pub keep_running: bool,
    /// Size of the text in chats, in percent.
    pub text_size: u32,
    /// Colour behind the messages, 0 for the usual one.
    pub wallpaper: i32,
    /// Small drawings on that colour.
    pub doodles: bool,
    /// The main colour, as 0xRRGGBB.
    pub accent: u32,
    /// What texts are translated to, as an index of [`crate::ai::LANGUAGES`].
    pub language: i32,
    /// What the app itself is written in, as an index of [`crate::lang::LANGUAGES`].
    pub shown_in: i32,
    /// Minutes without use until a set password is asked for again; 0 for never.
    pub lock_after: u32,
    /// Width of the chat list, in logical pixels.
    pub sidebar: u32,
    /// Asks GitHub once a day whether there is a newer version.
    pub check_updates: bool,
    /// Draws emoji with the font the user gave us.
    pub own_emoji: bool,
    /// Index of a font for all texts; 0 is Windows' own.
    pub font: i32,
    /// The icon next to the clock. Without it, closing the window ends Walrust.
    pub tray: bool,
    /// The button in the taskbar blinks when there is a message.
    pub blink: bool,
    /// Size of everything in the window, in percent.
    pub zoom: u32,
    /// Whether pages of links that are sent are asked for a title and picture.
    pub cards: bool,
    /// Of photos that are sent, as an index of `media::QUALITIES`.
    pub quality: i32,
    /// What is downloaded without being asked for.
    pub auto_photos: bool,
    pub auto_audio: bool,
    pub auto_videos: bool,
    pub auto_documents: bool,
    /// What the user has allowed; asked before the first use.
    pub camera: bool,
    pub location: bool,
    pub microphone: bool,
    /// The last messages of a chat are shown while the pointer rests on it.
    pub peek: bool,
    /// Names, photos and messages are covered until the pointer is on them.
    pub private_view: bool,
    /// Walrust's own sound when a message comes in.
    pub sound: bool,
    /// What calls and recordings use, as [`Device::id`]; 0 for what Windows uses.
    pub mic: i32,
    pub speaker: i32,
    pub webcam: i32,
    /// Calls ring and can be made here. The phone rings in any case.
    pub voice_calls: bool,
    pub video_calls: bool,
    /// A video call goes on in a small window while this one is away.
    pub mini: bool,
    /// The microphone is turned down while the other side speaks.
    pub less_echo: bool,
}

/// What makes two accounts look alike: theme, colour, language, font, size of the texts and
/// of everything, and width of the chat list.
pub type Look = [i64; 7];

impl Settings {
    pub fn look(&self) -> Look {
        [
            self.theme as i64,
            self.accent.into(),
            self.shown_in.into(),
            self.font.into(),
            self.text_size.into(),
            self.zoom.into(),
            self.sidebar.into(),
        ]
    }

    /// The same choices, except for how it looks.
    pub fn with_look(self, look: Look) -> Self {
        let [theme, accent, shown_in, font, text_size, zoom, sidebar] = look;
        Self {
            theme: Theme::from_i64(theme),
            accent: accent as u32 & 0xff_ffff,
            shown_in: shown_in as i32,
            font: font as i32,
            text_size: text_size.clamp(80, 160) as u32,
            zoom: zoom.clamp(70, 160) as u32,
            sidebar: sidebar.clamp(0, 2000) as u32,
            ..self
        }
    }
}

/// Something that hears, speaks or sees.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub id: i32,
    pub name: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Devices {
    pub mics: Vec<Device>,
    pub speakers: Vec<Device>,
    pub webcams: Vec<Device>,
}

/// Something that must not show up in logs.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(pub String);

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret")
    }
}

/// What the AI helper can do with a message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wish {
    Translate,
    Shorten,
    /// Write down a voice message.
    Transcribe,
}

/// Which messages of a chat to sum up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Span {
    Newest(u32),
    /// Sent from the first time to the second, both included.
    Between(i64, i64),
    Rows(Vec<i64>),
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: Theme::System,
            notify: true,
            preview: true,
            enter_sends: true,
            keep_running: true,
            text_size: 100,
            wallpaper: 0,
            doodles: true,
            accent: 0x1d_aa61,
            language: 0,
            shown_in: 0,
            lock_after: 0,
            sidebar: 380,
            check_updates: true,
            own_emoji: false,
            tray: true,
            blink: false,
            zoom: 100,
            font: 0,
            cards: true,
            quality: 1,
            auto_photos: true,
            auto_audio: false,
            auto_videos: false,
            auto_documents: false,
            camera: false,
            location: false,
            microphone: false,
            peek: true,
            private_view: false,
            sound: true,
            mic: 0,
            speaker: 0,
            webcam: 0,
            voice_calls: true,
            video_calls: true,
            mini: true,
            less_echo: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Theme {
    System = 0,
    Light = 1,
    Dark = 2,
}

impl Theme {
    pub fn from_i64(v: i64) -> Self {
        match v {
            1 => Self::Light,
            2 => Self::Dark,
            _ => Self::System,
        }
    }
}

/// UI to backend.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    LoadChats,
    LoadMessages {
        chat: String,
        before: Option<Cursor>,
    },
    /// The same for a look at a chat that is not opened: nothing in it counts as read.
    Peek {
        chat: String,
        before: Option<Cursor>,
    },
    /// Loads from a little before `target` up to the newest message.
    LoadFrom {
        chat: String,
        target: Cursor,
    },
    /// Loads everything from `from` on again, after something in the chat changed.
    Reload {
        chat: String,
        from: Cursor,
    },
    LoadSettings,
    SaveSettings(Settings),
    /// The profile photo of a person or group, small.
    LoadAvatar {
        id: String,
    },
    /// The same in full, no side longer than `side` pixels.
    ViewAvatar {
        id: String,
        side: u32,
    },
    Search {
        /// Only in this chat.
        chat: Option<String>,
        query: String,
    },
    SaveDraft {
        chat: String,
        text: String,
        mentions: Vec<Mention>,
    },
    MarkRead {
        chat: String,
    },
    SendText {
        chat: String,
        text: String,
        quoted: Option<MessageKey>,
        mentions: Vec<Mention>,
    },
    SendFiles {
        chat: String,
        files: Vec<PathBuf>,
        /// Photos are made smaller; videos and documents stay as they are.
        kind: Kind,
        /// Goes with the first file.
        caption: String,
        quoted: Option<MessageKey>,
        mentions: Vec<Mention>,
    },
    /// Shows a photo, no side longer than `side` pixels, downloading it if needed. Of a
    /// sticker `full` means all its pictures, not only the first.
    LoadPicture {
        row: i64,
        side: u32,
        full: bool,
    },
    OpenFile {
        row: i64,
    },
    SendVoice {
        chat: String,
        voice: Voice,
        quoted: Option<MessageKey>,
    },
    /// Fetches a voice message, to be played here.
    PlayFile {
        row: i64,
    },
    Chat {
        chat: String,
        action: ChatAction,
    },
    Star {
        target: MessageKey,
        on: bool,
    },
    /// Of one chat, or of all.
    LoadStarred {
        chat: Option<String>,
    },
    DeleteForMe {
        target: MessageKey,
    },
    LoadInfo {
        id: String,
    },
    CreatePoll {
        chat: String,
        question: String,
        options: Vec<String>,
        many: bool,
    },
    /// Replaces what we voted for before.
    Vote {
        target: MessageKey,
        options: Vec<String>,
    },
    Pin {
        target: MessageKey,
        on: bool,
    },
    CreateGroup {
        name: String,
        people: Vec<String>,
    },
    /// Who asked to join a group.
    LoadRequests {
        chat: String,
    },
    /// The link that lets people join a group.
    LoadInvite {
        chat: String,
    },
    SaveName(String),
    SaveAbout(String),
    /// `None` removes the photo; `group` is a group we manage, or else it is our own.
    SavePhoto {
        group: Option<String>,
        file: Option<PathBuf>,
    },
    /// Status updates of everybody.
    LoadStatuses,
    /// Keeps a name for a number or id, here and on the phone.
    SaveContact {
        who: String,
        first: String,
        /// May be empty.
        last: String,
        /// Also in the address book of the phone.
        on_phone: bool,
    },
    ForgetContact(String),
    /// The numbers two people compare to see that nobody sits between them.
    SecurityCode(String),
    StartCall {
        chat: String,
        /// With our camera.
        video: bool,
    },
    /// Calls several people at once.
    StartGroupCall {
        /// The group it belongs to; without one the people are called on their own.
        chat: Option<String>,
        people: Vec<String>,
        video: bool,
    },
    /// Makes a link that others can join a call with.
    MakeCallLink {
        video: bool,
    },
    /// Looks up what a link leads to. Nobody notices.
    LookAtCallLink(String),
    JoinCallLink {
        url: String,
        /// With our camera, if it is a video call.
        camera: bool,
    },
    /// Calls more people into the call that goes on.
    CallMore(Vec<String>),
    /// Rings again for somebody who did not answer.
    RingAgain(String),
    RaiseHand(bool),
    /// An emoji for everybody in the call; empty takes it back.
    ReactInCall(String),
    /// How loud we hear somebody, in percent.
    Volume {
        who: String,
        percent: u32,
    },
    /// Lets somebody in who waits, or not.
    Admit {
        who: String,
        yes: bool,
    },
    /// Whether people have to wait until somebody lets them in.
    Approval(bool),
    /// Lists what of this PC could be shown.
    LookForScreens,
    /// Shows a screen or window instead of the camera, or stops that.
    ShareScreen(Option<Target>),
    AnswerCall {
        call: String,
        /// With our camera, if they called with theirs.
        camera: bool,
    },
    DeclineCall(String),
    HangUp,
    MuteCall(bool),
    /// Turns our camera on or off in the call that goes on.
    Film(bool),
    /// They ask for video: look at it with or without our own camera, or `None` for neither.
    AnswerVideo(Option<bool>),
    /// Opens the chat with Meta AI.
    StartMeta,
    LoadLock,
    /// Empty to remove it. The old one has to be right.
    SetLock {
        old: Secret,
        new: Secret,
    },
    Unlock(Secret),
    /// A status in words.
    PostStatus {
        text: String,
        paper: Paper,
    },
    /// We looked at a status of someone else.
    SeeStatus {
        target: MessageKey,
    },
    /// Who looked at a status of ours.
    LoadViewers {
        row: i64,
    },
    /// Who reacted to a message.
    LoadReactions {
        row: i64,
    },
    /// The pack of a sticker.
    LoadPack {
        row: i64,
    },
    /// Those the user saved, and those sent last.
    LoadStickers,
    SendSticker {
        chat: String,
        row: i64,
        quoted: Option<MessageKey>,
    },
    /// Keeps the sticker of a message, or no longer.
    KeepSticker {
        row: i64,
        on: bool,
    },
    /// Shows what would come out of it.
    TrySticker(Recipe),
    /// Saves it, and sends it to `chat` if there is one.
    MakeSticker {
        recipe: Recipe,
        chat: Option<String>,
    },
    /// Fetches the sound of a sticker, to be played here.
    PlaySticker {
        row: i64,
    },
    /// Looks for a newer version of Walrust.
    LookForUpdate,
    InstallUpdate(Release),
    LoadEmoji,
    UseEmoji(String),
    /// Takes over a font for emoji.
    EmojiFont(PathBuf),
    /// Asks Windows where this PC is.
    FindPlace,
    /// The map around a place, in pixels.
    LoadMap {
        middle: Place,
        zoom: u8,
        width: u32,
        height: u32,
    },
    /// The map for a message about a place that came without one.
    DrawPlace {
        row: i64,
    },
    /// Places with this name.
    SearchPlace(String),
    /// Places around this one.
    Nearby(Place),
    LoadCalls,
    /// The list of calls was looked at, so none of them is new any more.
    CallsSeen,
    /// Writes the text of a whole chat into a file.
    Export {
        chat: String,
        to: PathBuf,
    },
    /// Someone at the top of the list of calls.
    Favorite {
        chat: String,
        on: bool,
    },
    /// Does not wait for the next try by itself.
    Reconnect,
    CreateEvent {
        chat: String,
        meeting: Meeting,
    },
    /// A new group in a community we manage.
    AddBranch {
        community: String,
        name: String,
        people: Vec<String>,
    },
    SendPlace {
        chat: String,
        place: Place,
        name: String,
    },
    LoadCommunity {
        id: String,
    },
    CreateCommunity {
        name: String,
        about: String,
    },
    JoinBranch {
        community: String,
        id: String,
    },
    SendContacts {
        chat: String,
        people: Vec<Mention>,
    },
    /// `None` loads the one saved before.
    Wallpaper(Option<PathBuf>),
    /// Whether there is a key for the AI helper.
    LoadAi,
    /// An empty one is forgotten.
    SaveAiKey(Secret),
    Ask {
        row: i64,
        wish: Wish,
    },
    Digest {
        chat: String,
        span: Span,
    },
    /// The first link in what is being written; empty if there is none.
    LookUp {
        url: String,
    },
    /// The link being written is sent without a card.
    DropCard,
    /// Downloads it before it is looked at.
    FetchFile {
        row: i64,
    },
    /// Nobody looks at updates any more.
    ForgetStatusFiles,
    LoadPrivacy,
    LoadChannels,
    /// Files in a chat.
    LoadShared {
        chat: String,
    },
    /// The photos of a chat right before and after the one at this place.
    LoadBeside {
        chat: String,
        at: Cursor,
    },
    SetPrivacy(PrivacyItem, Audience),
    /// People in the address book whose name or number contains this.
    FindPeople {
        query: String,
    },
    /// Opens a chat with a known id, or with a phone number as typed.
    StartChat {
        who: String,
    },
    /// Puts a photo on the clipboard.
    CopyImage {
        row: i64,
    },
    SaveFile {
        row: i64,
        to: PathBuf,
    },
    /// The same without asking where. What is there already is not saved again.
    KeepFile {
        row: i64,
        folder: PathBuf,
        name: String,
    },
    /// Sends a failed message again.
    Retry {
        target: MessageKey,
    },
    Forward {
        /// Oldest first.
        sources: Vec<MessageKey>,
        chats: Vec<String>,
    },
    React {
        target: MessageKey,
        emoji: String,
    },
    Edit {
        target: MessageKey,
        text: String,
        mentions: Vec<Mention>,
    },
    Revoke {
        target: MessageKey,
    },
    LoadMembers {
        chat: String,
    },
    /// The user is writing in this chat.
    Typing {
        chat: String,
    },
    /// Whether the window has focus: only then do we appear online.
    Focus(bool),
    /// Pairing codes ran out; start over.
    NewQr,
    /// Link with a code for the phone of this number instead of scanning.
    LinkNumber(Secret),
    /// Unlinks the device and deletes all local data.
    LogOut,
}

/// How far the history of a phone is that was just linked.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HistoryPart {
    /// The chats that were stored so far.
    pub chats: u32,
    /// How much of all is stored, if the phone tells.
    pub percent: Option<u32>,
    /// No more chats follow.
    pub last: bool,
}

/// What was pressed on a notification.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tap {
    /// The notification itself.
    Open,
    Read,
    Answer,
    Decline,
}

impl Tap {
    /// The name it has in the notification.
    pub fn key(self) -> &'static str {
        match self {
            Tap::Open => "default",
            Tap::Read => "read",
            Tap::Answer => "answer",
            Tap::Decline => "decline",
        }
    }

    pub fn from_key(key: &str) -> Self {
        [Tap::Read, Tap::Answer, Tap::Decline]
            .into_iter()
            .find(|tap| tap.key() == key)
            .unwrap_or(Tap::Open)
    }

    pub fn label(self) -> &'static str {
        use crate::lang::t;
        match self {
            Tap::Open => "Walrust",
            Tap::Read => t("Tandai sudah dibaca"),
            Tap::Answer => t("Angkat"),
            Tap::Decline => t("Tolak"),
        }
    }
}

/// The photo of a person or group, as RGBA.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Face {
    pub rgba: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

/// What a notification says and offers.
pub struct Note<'a> {
    pub title: &'a str,
    pub body: &'a str,
    /// Without one the logo is shown.
    pub face: Option<&'a Face>,
    pub taps: &'a [Tap],
}

/// Backend to UI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UiUpdate {
    /// About the PDF file of this message.
    Paper {
        row: i64,
        told: crate::pdf::Told,
    },
    Connection(Connection),
    /// The data of the app cannot be opened yet, for this reason. It is tried again.
    NotStarted(String),
    /// There is no code for the phone: it is being made, or this keeps it from us.
    NoCode(Option<Trouble>),
    /// Secret pairing payload: render it, never log it.
    PairingQr(String),
    PairingExpired,
    /// To be typed on the phone instead of scanning. Secret as well.
    LinkCode(String),
    /// There is no such code, for this reason.
    LinkCodeFailed(String),
    /// The phone has just linked this PC; its chats are on their way.
    Linked,
    /// Something of the history came.
    History(HistoryPart),
    Chats(Vec<Chat>),
    /// Oldest first. `before` echoes the request; `focus` is the message to scroll to.
    Messages {
        chat: String,
        before: Option<Cursor>,
        focus: Option<Cursor>,
        /// Echoes [`Command::Reload`]: the messages replace all from here on.
        since: Option<Cursor>,
        messages: Vec<Message>,
    },
    /// Of a chat that is only looked at. `before` echoes the request.
    Peeked {
        chat: String,
        before: Option<Cursor>,
        messages: Vec<Message>,
    },
    /// The pointer has rested on a chat; counts the chats it was on.
    Rested(u32),
    /// The window was left a while ago; counts how often.
    Alone(u32),
    Settings(Settings),
    /// Whose account this is.
    Me {
        id: String,
        name: String,
    },
    /// `None` if there is no photo, or we may not see it.
    Avatar {
        id: String,
        picture: Option<Picture>,
    },
    AvatarFull {
        id: String,
        picture: Option<Picture>,
    },
    SearchResults {
        chat: Option<String>,
        query: String,
        messages: Vec<Message>,
    },
    /// Stored data for these chats changed; reload what is visible.
    ChatsChanged(Vec<String>),
    /// Two ids turned out to be the same person.
    ChatMoved {
        from: String,
        to: String,
    },
    /// Everyone writing in the chat right now; empty when they stop.
    Typing {
        chat: String,
        names: Vec<String>,
    },
    /// Whether a person has WhatsApp open, or when they last had. Both can be hidden.
    Presence {
        chat: String,
        online: bool,
        last_seen: Option<i64>,
    },
    /// Oldest first.
    Statuses(Vec<Message>),
    /// Time passed; the window may have to be locked.
    Tick,
    /// Whether a password is set.
    Lock(bool),
    /// Whether the password was right.
    Unlocked(bool),
    /// The password stays as it is. `wrong`: the one given for it was not right.
    LockRefused {
        wrong: bool,
        why: String,
    },
    /// The address book changed.
    ContactSaved,
    /// Who will see what we post, in words; empty while that is unknown.
    StatusAudience(String),
    Viewers {
        row: i64,
        people: Vec<Mention>,
    },
    /// Everybody who reacted to a message and with what, in the order of its bubble. The
    /// address is empty for ourselves.
    Reactions {
        row: i64,
        people: Vec<(String, Mention)>,
    },
    /// `None` if the sticker does not say where it is from.
    Pack {
        row: i64,
        pack: Option<Pack>,
    },
    /// The first file about to be posted as a status, or another one, was loaded.
    StatusPreview(PathBuf, Option<Picture>),
    /// Picked to be posted as a status.
    StatusFiles(Vec<PathBuf>),
    /// The photo behind the messages.
    Wallpaper(Picture),
    Update(Update),
    /// The latest first.
    Stickers {
        saved: Vec<Kept>,
        used: Vec<Kept>,
        /// Sent by others.
        received: Vec<Kept>,
    },
    /// The sticker of a message, ready to be shown.
    Sticker {
        row: i64,
        /// Echoes [`Command::LoadPicture`].
        side: u32,
        moving: Moving,
    },
    /// What the camera sees; `None` if there is none.
    Camera(Option<Picture>),
    /// The video being watched has another picture.
    Film,
    /// Picked for the sticker being made, as its picture or (`true`) as its sound.
    ForSticker(PathBuf, bool),
    /// Answers [`Command::TrySticker`]; `None` if it cannot be made.
    StickerTried(Option<Moving>),
    /// It was made and saved, and sent if that was asked; `false` if that failed.
    StickerMade(bool),
    /// Used last, the latest first.
    Emoji(Vec<String>),
    /// A font for emoji is there; `true` if it was just picked.
    EmojiFont(PathBuf, bool),
    /// Where this PC is, and within how many metres; `None` if Windows does not tell.
    Found(Option<(Place, u32)>),
    Community {
        id: String,
        name: String,
        about: String,
        groups: Vec<Branch>,
    },
    /// The card for a link being written.
    Card(Preview),
    /// Whether the AI helper can be used.
    Ai(bool),
    /// `None` if that failed; why is told as an error.
    Answer {
        row: i64,
        text: Option<String>,
    },
    Digest {
        chat: String,
        text: Option<String>,
    },
    /// Members of a group except us, by name.
    Members {
        chat: String,
        members: Vec<Mention>,
    },
    Picture(Picture),
    PictureFailed(i64),
    Play {
        row: i64,
        path: PathBuf,
    },
    Info(Info),
    /// Those who asked to join this group.
    Requests {
        chat: String,
        people: Vec<Member>,
    },
    Invite(String),
    /// What the account says about itself, when it was asked for or changed on the phone.
    /// `None` leaves what is shown.
    Profile {
        about: Option<String>,
        username: Option<String>,
    },
    /// Our own line about ourselves, and who may see what.
    Privacy {
        about: String,
        items: Vec<(PrivacyItem, Audience)>,
        blocked: Vec<Mention>,
    },
    /// Messages with photos, videos and documents, newest first.
    Shared(Vec<Message>),
    /// What can be chosen for calls.
    Devices(Devices),
    /// Back from the small window of a call to this one.
    LeaveMini,
    /// The small window was closed: back to the card.
    CloseMini,
    /// The Walrust that opens another account has its window on the screen, or has failed.
    Moved(bool),
    /// This one has waited long enough to show its window.
    Arrive,
    /// The photo at `at`, with the one before and the one after it.
    Beside {
        at: Cursor,
        photos: Vec<Message>,
    },
    Blocked {
        id: String,
        blocked: bool,
    },
    People(Vec<Mention>),
    /// A chat that was asked for is ready to be opened.
    Started(String),
    Calls {
        calls: Vec<PastCall>,
        /// Their ids and names.
        favorites: Vec<(String, String)>,
        /// Missed since the list was last looked at.
        missed: u32,
    },
    CallsChanged,
    /// What a file about to be sent looks like.
    Preview(PathBuf, Picture),
    /// `None` if it could not be loaded.
    Map(Option<Picture>),
    /// `None` without internet.
    Spots(Option<Vec<Spot>>),
    Starred {
        chat: Option<String>,
        messages: Vec<Message>,
        /// How many more are only on the phone.
        elsewhere: u32,
    },
    /// A file is being fetched for the user, or no longer is.
    Busy {
        row: i64,
        busy: bool,
    },
    /// A new message in a chat that is not muted.
    Arrived {
        chat_name: String,
        is_group: bool,
        message: Box<Message>,
    },
    /// Something else worth a notification; `body` is private.
    Notice {
        chat: String,
        title: String,
        body: String,
        /// Shown instead when the user keeps messages out of notifications.
        discreet: String,
    },
    /// Someone calls.
    Ringing {
        /// Calls from one person; others only on the phone.
        can_answer: bool,
        video: bool,
        call: String,
        chat: String,
        name: String,
        /// "Panggilan video masuk" and the like.
        what: String,
    },
    /// Answered elsewhere, declined or given up.
    RingingOver(String),
    /// Our own call, or one we answered; `None` once it is over.
    Call(Option<Call>),
    /// Where the pictures of the call will be.
    Faces(crate::faces::Faces),
    /// There is a new one.
    Seen,
    /// Who speaks in the call now.
    Speaking(Vec<String>),
    /// A link was made for a call.
    CallLink(String),
    /// The 60 digits for a person, in both ways phones count them; empty where there is none.
    SecurityCode {
        id: String,
        codes: [String; 2],
    },
    /// What the link leads to that somebody opened.
    LinkedCall(LinkedCall),
    /// What of this PC can be shown in the call.
    Screens(Vec<crate::screen::Source>),
    /// Bring the window to the front, and open this chat if there is one.
    Show(Option<String>),
    /// Walrust was started again, with this link or with an empty one.
    Link(String),
    /// A button of a notification. `call` is empty for one about messages.
    Tapped {
        chat: String,
        call: String,
        tap: Tap,
    },
    /// Picked in a file dialog.
    Picked {
        chat: String,
        files: Vec<PathBuf>,
        /// Photos and videos are to be shown as such, rather than sent as documents.
        shown: bool,
    },
    Error(String),
}
