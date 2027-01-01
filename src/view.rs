//! Pure conversion from stored data to what the UI shows.
use crate::lang::t;
use crate::model::{
    Business, Chat, Community, Cursor, Kind, Mention, Message, Open, Poll, Preview, PrivacyItem,
    STATUS, Status,
};
use crate::say;
use crate::ui_bridge::ui::{
    AlbumTile, ChatRow, FactRow, ForwardRow, MessageRow, PollRow, ResultRow, SharedItem, ShelfItem,
    ShelfRow, VoteRow, Voter,
};
use chrono::{DateTime, Datelike, NaiveDate, TimeZone};
use slint::StyledText;
use std::collections::HashSet;
use std::{collections::HashMap, fmt::Write, ops::Range};

pub(crate) const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "Mei", "Jun", "Jul", "Agu", "Sep", "Okt", "Nov", "Des",
];

/// From Monday on.
pub(crate) const WEEKDAYS: [&str; 7] = [
    "Senin", "Selasa", "Rabu", "Kamis", "Jumat", "Sabtu", "Minggu",
];

/// When a business is open: a line for each day, or for days that follow each other and
/// are alike. Days count from Monday. Empty if it does not tell.
pub fn hours(open: &[(usize, Open)]) -> String {
    if open.is_empty() {
        return String::new();
    }
    let clock = |minutes: u32| {
        // Midnight at the end of a day is told as such.
        let time = chrono::NaiveTime::from_hms_opt(minutes / 60 % 24, minutes % 60, 0);
        time.map_or(String::new(), |t| written_clock(t, crate::lang::now()))
    };
    let day = |i: usize| {
        let mut times: Vec<Open> = open.iter().filter(|o| o.0 == i).map(|o| o.1).collect();
        if times.contains(&Open::Always) {
            return t("Buka 24 jam").to_string();
        }
        times.sort_by_key(|o| match o {
            Open::Between(from, _) => *from,
            _ => 0,
        });
        let times = times.iter().map(|o| match o {
            Open::Between(from, to) => format!("{}–{}", clock(*from), clock(*to)),
            _ => t("Dengan janji").to_string(),
        });
        match times.collect::<Vec<_>>().join(", ") {
            none if none.is_empty() => t("Libur").to_string(),
            times => times,
        }
    };
    let days: Vec<String> = (0..WEEKDAYS.len()).map(day).collect();
    let mut lines = vec![];
    let mut first = 0;
    for i in 0..days.len() {
        if days.get(i + 1) == Some(&days[i]) {
            continue;
        }
        let name = match first == i {
            true => t(WEEKDAYS[i]).to_string(),
            false => format!("{}–{}", t(WEEKDAYS[first]), t(WEEKDAYS[i])),
        };
        lines.push(format!("{name}: {}", days[i]));
        first = i + 1;
    }
    lines.join("\n")
}

/// What a business tells about itself, except its kind, one below the other.
pub fn facts(b: &Business) -> Vec<FactRow> {
    let fact = |kind: i32, text: &str| FactRow {
        kind,
        words: styled(text, &[]),
        plain: text.into(),
    };
    let one = [(0, &b.about), (1, &b.address), (2, &b.hours), (3, &b.email)];
    let sites = b.sites.iter().map(|s| (4, s));
    let all = one.into_iter().chain(sites);
    all.filter(|(_, text)| !text.is_empty())
        .map(|(kind, text)| fact(kind, text))
        .collect()
}

fn day_label(day: NaiveDate, today: NaiveDate) -> String {
    match (today - day).num_days() {
        0 => t("Hari ini").into(),
        1 => t("Kemarin").into(),
        _ => format!(
            "{} {} {}",
            day.day(),
            t(MONTHS[day.month0() as usize]),
            day.year()
        ),
    }
}

fn local<Tz: TimeZone>(timestamp: i64, now: &DateTime<Tz>) -> DateTime<Tz> {
    let utc = DateTime::from_timestamp(timestamp, 0).unwrap_or_default();
    utc.with_timezone(&now.timezone())
}

fn clock<Tz: TimeZone>(t: &DateTime<Tz>) -> String {
    written_clock(t.naive_local().time(), crate::lang::now())
}

/// As people write it who speak `language`.
fn written_clock(time: chrono::NaiveTime, language: &str) -> String {
    let form = match language {
        "en" => "%-I:%M %P",
        "id" => "%H.%M",
        _ => "%H:%M",
    };
    time.format(form).to_string()
}

/// Time for today, otherwise the day: its name for the last week.
/// The calendar day of a time, where this PC is.
pub fn day_of(timestamp: i64) -> NaiveDate {
    local(timestamp, &chrono::Local::now()).date_naive()
}

pub fn short_time<Tz: TimeZone>(timestamp: i64, now: &DateTime<Tz>) -> String {
    if timestamp == 0 {
        return String::new();
    }
    let then = local(timestamp, now);
    let (day, today) = (then.naive_local().date(), now.naive_local().date());
    match (today - day).num_days() {
        0 => clock(&then),
        1 => t("Kemarin").into(),
        2..7 => t(WEEKDAYS[day.weekday().num_days_from_monday() as usize]).into(),
        _ => format!("{}/{}/{}", day.day(), day.month(), day.year()),
    }
}

pub fn initials(name: &str) -> String {
    name.split_whitespace()
        .filter_map(|w| w.chars().find(|c| c.is_alphanumeric()))
        .take(2)
        .flat_map(char::to_uppercase)
        .collect()
}

/// What stands in the circle of a person without a photo: the initials of those in the
/// address book, a drawing for everybody else.
pub fn face(name: &str) -> String {
    match name.starts_with(['~', '+']) {
        true => PERSON.into(),
        false => initials(name),
    }
}

// Drawings that `Avatar` knows.
pub const PERSON: &str = "#person";
pub const GROUP: &str = "#group";
pub const COMMUNITY: &str = "#community";
pub const NEWS: &str = "#news";

/// The same for a chat.
pub fn chat_face(c: &Chat) -> String {
    match c.community {
        Community::Itself => COMMUNITY.into(),
        Community::News => NEWS.into(),
        Community::None if c.is_group && !is_channel(&c.id) && c.id != STATUS => GROUP.into(),
        Community::None => face(&c.name),
    }
}

/// The digits of the phone number in an id, with the country code.
pub fn digits(id: &str) -> Option<&str> {
    match id.split_once('@') {
        Some((n, "s.whatsapp.net")) if n.bytes().all(|b| b.is_ascii_digit()) => Some(n),
        _ => None,
    }
}

/// The digits if someone looks for a number, however it is written.
pub fn digits_in(query: &str) -> Option<String> {
    let only = |c: char| c.is_ascii_digit() || " +-().".contains(c);
    let found: String = query.chars().filter(char::is_ascii_digit).collect();
    let found = found.trim_start_matches('0');
    (found.len() >= 3 && query.chars().all(only)).then(|| found.into())
}

/// The phone number in an id as people write it, or nothing if it does not have one.
pub fn number(id: &str) -> String {
    digits(id).map_or(String::new(), written_number)
}

/// "+62 812-3456-7890"
fn written_number(digits: &str) -> String {
    // Country codes have one digit, two for these, or else three.
    const TWO: &[&str] = &[
        "20", "27", "30", "31", "32", "33", "34", "36", "39", "40", "41", "43", "44", "45", "46",
        "47", "48", "49", "51", "52", "53", "54", "55", "56", "57", "58", "60", "61", "62", "63",
        "64", "65", "66", "81", "82", "84", "86", "90", "91", "92", "93", "94", "95", "98",
    ];
    let code = match digits.get(..2) {
        _ if digits.starts_with(['1', '7']) => 1,
        Some(two) if TWO.contains(&two) => 2,
        _ => 3,
    };
    let Some((code, rest)) = digits.split_at_checked(code) else {
        return format!("+{digits}");
    };
    match rest.len() {
        0 => format!("+{code}"),
        1..=4 => format!("+{code} {rest}"),
        5..=8 => format!("+{code} {}-{}", &rest[..4], &rest[4..]),
        9 => format!("+{code} {}-{}-{}", &rest[..3], &rest[3..6], &rest[6..]),
        10 if code == "1" => format!("+{code} {}-{}-{}", &rest[..3], &rest[3..6], &rest[6..]),
        _ => format!("+{code} {}-{}-{}", &rest[..3], &rest[3..7], &rest[7..]),
    }
}

/// The sender chooses what is mentioned, and only an address may become a link.
fn is_address(text: &str) -> bool {
    let plain = |c: char| c.is_ascii_alphanumeric() || "._:-".contains(c);
    text.split_once('@').is_some_and(|(user, server)| {
        !user.is_empty() && user.chars().all(plain) && matches!(server, "s.whatsapp.net" | "lid")
    })
}

/// The phone number in a link such as `wa.me/62812…`.
pub fn number_in_link(link: &str) -> Option<&str> {
    let link = link.trim();
    let link = link.strip_prefix("https://").unwrap_or(link);
    let link = link.strip_prefix("http://").unwrap_or(link);
    let rest = link
        .strip_prefix("wa.me/")
        .or_else(|| link.strip_prefix("api.whatsapp.com/send?phone="))
        .or_else(|| link.strip_prefix("api.whatsapp.com/send/?phone="))?;
    let rest = rest.trim_start_matches(['+', '0']);
    let end = rest.find(|c: char| !c.is_ascii_digit());
    let number = &rest[..end.unwrap_or(rest.len())];
    (number.len() >= 8).then_some(number)
}

/// The link of a call as WhatsApp writes it, and whether the call has video.
pub fn call_link(link: &str) -> Option<(String, bool)> {
    let link = link.trim();
    let link = link.strip_prefix("https://").unwrap_or(link);
    let link = link.strip_prefix("http://").unwrap_or(link);
    let rest = link.strip_prefix("call.whatsapp.com/")?;
    let rest = rest.split(['?', '#']).next().unwrap_or_default();
    let (kind, code) = rest.trim_end_matches('/').split_once('/')?;
    let video = match kind {
        "video" => true,
        "voice" | "audio" => false,
        _ => return None,
    };
    let plain = |c: char| c.is_ascii_alphanumeric() || "-_".contains(c);
    if code.is_empty() || code.len() > 64 || !code.chars().all(plain) {
        return None;
    }
    let kind = if video { "video" } else { "voice" };
    Some((format!("https://call.whatsapp.com/{kind}/{code}"), video))
}

/// Stable colour index for a person or chat.
pub fn tint(id: &str) -> i32 {
    (id.bytes()
        .fold(7u32, |h, b| h.wrapping_mul(31).wrapping_add(b.into()))
        % 6) as i32
}

pub fn one_line(kind: Kind, body: &str) -> String {
    let text = plain(body).split_whitespace().collect::<Vec<_>>().join(" ");
    match (kind, text.is_empty()) {
        (Kind::Text, _) => text,
        (Kind::Card, _) => text,
        (Kind::Poll, _) => say!("Polling: {text}", text),
        (Kind::Image, true) => t("Foto").into(),
        (Kind::Video, true) => t("Video").into(),
        (Kind::Video, false) => say!("Video: {text}", text),
        (Kind::Audio, _) => t("Pesan suara").into(),
        (Kind::Sticker, _) => t("Stiker").into(),
        (Kind::Place, true) => t("Lokasi").into(),
        (Kind::Place, false) => say!("Lokasi: {text}", text),
        (Kind::Document, true) => t("Dokumen").into(),
        (Kind::Image, false) => say!("Foto: {text}", text),
        (Kind::Document, false) => say!("Dokumen: {text}", text),
        (Kind::Waiting, _) => t("Menunggu pesan ini. Cek WhatsApp di HP.").into(),
        (Kind::Call, _) => t(&text).into(),
        (Kind::Once, _) => {
            t("Pesan sekali lihat. Buka di HP: demi privasi, isinya tidak disimpan di PC ini.")
                .into()
        }
        (Kind::Unsupported, _) => t("Pesan ini hanya bisa dibuka di HP").into(),
    }
}

/// The text below a file. A document's body starts with its name, so it can be found.
pub fn caption<'a>(body: &'a str, name: &str) -> &'a str {
    match body.strip_prefix(name) {
        Some("") => "",
        Some(rest) if !name.is_empty() => rest.strip_prefix('\n').unwrap_or(body),
        _ => body,
    }
}

/// Longest side of a photo in a bubble, in logical pixels.
pub const PHOTO_SIDE: f32 = 330.;

/// The space a photo takes in a bubble. Very long ones are cropped by the bubble.
fn photo_size(width: u32, height: u32) -> (f32, f32) {
    if width == 0 || height == 0 {
        return (PHOTO_SIDE, 240.);
    }
    // All equally wide, as in WhatsApp. Of what is higher than that only the middle is seen.
    let high = PHOTO_SIDE * height as f32 / width as f32;
    (PHOTO_SIDE, high.clamp(110., PHOTO_SIDE))
}

pub fn file_size(bytes: u64) -> String {
    const KB: u64 = 1 << 10;
    const MB: u64 = 1 << 20;
    const GB: u64 = 1 << 30;
    // As Windows and WhatsApp count.
    let (value, unit) = match bytes {
        0..KB => return format!("{bytes} B"),
        KB..MB => (bytes as f64 / KB as f64, "KB"),
        MB..GB => (bytes as f64 / MB as f64, "MB"),
        _ => (bytes as f64 / GB as f64, "GB"),
    };
    let digits = usize::from(value < 10.);
    let size = format!("{value:.digits$} {unit}");
    match crate::lang::now() {
        "en" => size,
        _ => size.replace('.', ","),
    }
}

/// `pages` is 0 if nobody counted them.
fn file_info(name: &str, size: u64, pages: u32, busy: bool) -> String {
    if busy {
        return t("Mengunduh…").into();
    }
    let kind = crate::media::extension(name).to_uppercase();
    let pages = match pages {
        0 => String::new(),
        1 => t("1 halaman").into(),
        count => say!("{count} halaman", count),
    };
    let parts = [pages, kind, file_size(size)];
    let parts: Vec<_> = parts.into_iter().filter(|p| !p.is_empty()).collect();
    parts.join(" · ")
}

pub fn typing_text(names: &[String], is_group: bool) -> String {
    match names {
        [] => String::new(),
        [name] if is_group => say!("{name} mengetik…", name),
        [_] => t("mengetik…").into(),
        many => say!("{count} orang mengetik…", count = many.len()),
    }
}

/// Whether a chat has these small letters in its name, or its number has these digits.
fn fits(c: &Chat, words: &str) -> bool {
    let number = || digits_in(words).zip(digits(&c.id));
    c.name.to_lowercase().contains(words)
        || number().is_some_and(|(wanted, digits)| digits.contains(&wanted))
}

pub fn forward_rows(chats: &[Chat], filter: &str, picked: &[String]) -> Vec<ForwardRow> {
    let filter = filter.trim().to_lowercase();
    chats
        .iter()
        .filter(|c| !is_apart(c) && fits(c, &filter))
        .map(|c| ForwardRow {
            id: c.id.as_str().into(),
            number: "".into(),
            name: c.name.as_str().into(),
            initials: chat_face(c).into(),
            tint: tint(&c.id),
            picked: picked.contains(&c.id),
        })
        .collect()
}

/// Most people offered at once.
const OFFERED: usize = 50;
/// What the link of a mentioned name starts with; the address follows. Messages cannot
/// contain such a link themselves.
pub const MEMBER: &str = "walrust-person:";

/// The `@name` being written just before `cursor`, including the `@`.
pub fn mention_at(text: &str, cursor: usize) -> Option<Range<usize>> {
    let before = text.get(..cursor)?;
    let start = before.rfind('@')?;
    let starts_word = !before[..start].ends_with(char::is_alphanumeric);
    let name = &before[start + 1..];
    let valid = !name.contains('\n') && !name.starts_with(' ') && name.chars().count() <= 30;
    (starts_word && valid).then_some(start..cursor)
}

/// The members that names typed by hand stand for, besides those in `known`. With exactly
/// one possible person it is meant as a mention, as if picked from the list.
pub fn typed_mentions(text: &str, members: &[Mention], known: &[Mention]) -> Vec<Mention> {
    let mut found: Vec<Mention> = vec![];
    for (at, _) in text.match_indices('@') {
        let rest = &text[at + 1..];
        let inside = text[..at].ends_with(char::is_alphanumeric);
        if inside || known.iter().any(|m| rest.starts_with(&m.name)) {
            continue;
        }
        // As many letters as the name has, if they are the same and the word ends there.
        let same = |name: &str| {
            let end = rest.char_indices().nth(name.chars().count());
            let (typed, after) = rest.split_at(end.map_or(rest.len(), |(i, _)| i));
            let whole = !after.starts_with(char::is_alphanumeric);
            (whole && !name.is_empty() && typed.to_lowercase() == name.to_lowercase())
                .then_some(typed)
        };
        let full = |m: &Mention| m.name.trim_start_matches('~').to_string();
        let first = |m: &Mention| full(m).split(' ').next().unwrap_or_default().to_string();
        let mut fitting: Vec<(&Mention, &str)> = vec![];
        let longest = members.iter().filter_map(|m| Some((m, same(&full(m))?)));
        for (m, typed) in longest {
            if fitting.first().is_some_and(|f| f.1.len() < typed.len()) {
                fitting.clear();
            }
            if fitting.first().is_none_or(|f| f.1.len() == typed.len()) {
                fitting.push((m, typed));
            }
        }
        if fitting.is_empty() {
            let by_first = members.iter().filter_map(|m| Some((m, same(&first(m))?)));
            fitting = by_first.collect();
        }
        if let [(m, typed)] = fitting[..]
            && !found.iter().any(|f| f.name == typed)
        {
            found.push(Mention {
                address: m.address.clone(),
                name: typed.into(),
            });
        }
    }
    found
}

/// Members with a word starting with `query`.
pub fn matching_members<'a>(members: &'a [Mention], query: &str) -> Vec<&'a Mention> {
    let query = query.to_lowercase();
    let matches = |m: &&Mention| {
        let name = m.name.trim_start_matches('~').to_lowercase();
        name.starts_with(&query) || name.split(' ').any(|word| word.starts_with(&query))
    };
    members.iter().filter(matches).take(OFFERED).collect()
}

/// The updates of others, channels and communities are not chats: nobody can be answered
/// there. Those behind the password are not to be seen with the others.
pub fn is_apart(c: &Chat) -> bool {
    c.locked || c.id == STATUS || is_channel(&c.id) || c.community == Community::Itself
}

pub fn is_channel(id: &str) -> bool {
    id.ends_with("@newsletter")
}

pub fn privacy_title(item: PrivacyItem) -> &'static str {
    match item {
        PrivacyItem::LastSeen => t("Terakhir dilihat"),
        PrivacyItem::Photo => t("Foto profil"),
        PrivacyItem::About => t("Info"),
        PrivacyItem::Groups => t("Yang boleh menambahkanku ke grup"),
        PrivacyItem::ReadReceipts => t("Laporan dibaca"),
    }
}

/// The options of a new poll, or what is wrong with it. The limits are WhatsApp's.
pub fn poll_options(question: &str, options: &str) -> Result<Vec<String>, &'static str> {
    let mut found: Vec<String> = vec![];
    for line in options.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if found.iter().any(|o| o == line) {
            return Err(t("Ada pilihan yang sama. Setiap pilihan harus berbeda."));
        }
        found.push(line.into());
    }
    match found.len() {
        _ if question.trim().is_empty() => Err(t("Tulis dulu pertanyaannya.")),
        0 | 1 => Err(t("Tulis paling sedikit 2 pilihan.")),
        2..=12 => Ok(found),
        _ => Err(t("Paling banyak 12 pilihan.")),
    }
}

/// The options of a poll as a bubble shows them.
fn poll_rows(poll: &Poll) -> Vec<PollRow> {
    let all: u32 = poll.options.iter().map(|o| o.votes).sum();
    let row = |o: &crate::model::PollOption| PollRow {
        name: o.name.as_str().into(),
        votes: o.votes as i32,
        mine: o.mine,
        part: o.votes as f32 / all.max(1) as f32,
        // About as much as fits next to the circle and the faces.
        lines: o.name.chars().count().div_ceil(28).clamp(1, 4) as i32,
        voters: slint::ModelRc::new(slint::VecModel::from_iter(o.voters.iter().take(3).map(
            |v| Voter {
                id: v.address.as_str().into(),
                initials: face(&v.name).into(),
                tint: tint(&v.address),
            },
        ))),
    };
    poll.options.iter().map(row).collect()
}

/// Every option with the people below it who chose it. `me` is our own id.
pub fn vote_rows(poll: &Poll, me: &str) -> Vec<VoteRow> {
    let mut rows = vec![];
    for o in &poll.options {
        rows.push(VoteRow {
            name: o.name.as_str().into(),
            votes: o.votes as i32,
            ..Default::default()
        });
        let own = o.mine.then(|| (me, t("Kamu")));
        let others = o.voters.iter().map(|v| (&*v.address, &*v.name));
        rows.extend(own.into_iter().chain(others).map(|(id, name)| VoteRow {
            id: id.into(),
            name: name.into(),
            votes: 0,
            initials: face(name).into(),
            tint: tint(id),
            own: false,
        }));
    }
    rows
}

/// Each emoji, and below it those who chose it. `people` are sorted by emoji.
pub fn reaction_rows(people: &[(String, Mention)], me: &str) -> Vec<VoteRow> {
    let mut rows = vec![];
    for with in people.chunk_by(|a, b| a.0 == b.0) {
        rows.push(VoteRow {
            name: with[0].0.as_str().into(),
            votes: with.len() as i32,
            ..Default::default()
        });
        rows.extend(with.iter().map(|(_, p)| {
            let own = p.address.is_empty();
            let (id, name) = match own {
                true => (me, t("Kamu")),
                false => (&*p.address, &*p.name),
            };
            VoteRow {
                id: id.into(),
                name: name.into(),
                votes: 0,
                initials: face(name).into(),
                tint: tint(id),
                own,
            }
        }));
    }
    rows
}

/// What was shared in a chat, sorted for its page. Indices are those of the messages.
#[derive(Default)]
pub struct Shelf {
    pub media: usize,
    /// The newest few.
    pub first: Vec<i32>,
    pub rows: Vec<ShelfRow>,
    pub documents: Vec<SharedItem>,
    pub links: Vec<SharedItem>,
}

pub fn shelf<Tz: TimeZone>(messages: &[Message], now: &DateTime<Tz>) -> Shelf {
    let mut shelf = Shelf::default();
    let mut months: Vec<(String, Vec<ShelfItem>)> = vec![];
    for (i, m) in messages.iter().enumerate() {
        let index = i as i32;
        let time = local(m.cursor.timestamp, now);
        match (&m.media, m.kind) {
            (Some(file), Kind::Image | Kind::Video) => {
                let month = month_label(time.naive_local().date());
                let item = ShelfItem {
                    id: m.cursor.row as i32,
                    index,
                    length: match m.kind {
                        Kind::Video => length(file.seconds).into(),
                        _ => "".into(),
                    },
                };
                match months.last_mut().filter(|l| l.0 == month) {
                    Some(last) => last.1.push(item),
                    None => months.push((month, vec![item])),
                }
                shelf.media += 1;
                if shelf.first.len() < 4 {
                    shelf.first.push(m.cursor.row as i32);
                }
            }
            (Some(file), Kind::Document) => shelf.documents.push(SharedItem {
                name: crate::media::visible(&file.name).into(),
                detail: format!(
                    "{} · {}",
                    file_info(&file.name, file.size, file.seconds, false),
                    short_time(m.cursor.timestamp, now)
                )
                .into(),
                index,
            }),
            _ => {}
        }
        let who = if m.key.from_me() {
            t("Kamu")
        } else {
            &m.sender_name
        };
        shelf.links.extend(links(&m.body).map(|link| SharedItem {
            name: link.into(),
            detail: format!("{who} · {}", short_time(m.cursor.timestamp, now)).into(),
            index,
        }));
    }
    for (month, items) in months {
        shelf.rows.push(ShelfRow {
            month: month.into(),
            ..Default::default()
        });
        shelf.rows.extend(items.chunks(3).map(|line| ShelfRow {
            month: "".into(),
            items: slint::ModelRc::new(slint::VecModel::from(line.to_vec())),
        }));
    }
    shelf
}

fn month_label(day: NaiveDate) -> String {
    format!("{} {}", t(MONTHS[day.month0() as usize]), day.year())
}

/// What is being written, with mentions, addresses of the web and of mail, and telephone
/// numbers in `color` (`#rrggbb`). `None` without any of these.
///
/// It lies over the field where the text is written, so it has to have exactly the same
/// text: every space and new line is written so that Markdown keeps it.
pub fn highlight(text: &str, names: &[&str], color: &str) -> Option<StyledText> {
    let mut out = String::new();
    let (mut rest, mut before, mut found) = (text, ' ', false);
    while let Some(c) = rest.chars().next() {
        let length = (!before.is_alphanumeric())
            .then(|| special(rest, names))
            .flatten();
        let (part, after) = rest.split_at(length.unwrap_or(c.len_utf8()));
        if length.is_some() {
            let _ = write!(out, "<font color='{color}'>");
            found = true;
        }
        for c in part.chars() {
            match c {
                ' ' | '\t' | '\n' | '\r' => {
                    let _ = write!(out, "&#{};", u32::from(c));
                }
                _ => {
                    if c.is_ascii_punctuation() {
                        out.push('\\');
                    }
                    out.push(c);
                }
            }
        }
        if length.is_some() {
            out.push_str("</font>");
        }
        before = part.chars().next_back().unwrap_or(c);
        rest = after;
    }
    found
        .then(|| StyledText::from_markdown(&out).ok())
        .flatten()
}

/// How many bytes at the start of `s` are a mention, link, mail address or number.
fn special(s: &str, names: &[&str]) -> Option<usize> {
    if let Some(url) = link_at(s) {
        return Some(url.len());
    }
    if let Some(rest) = s.strip_prefix('@') {
        // As `typed_mentions` does: capitals do not matter.
        let same = |name: &&str| {
            let typed = rest.get(..name.len())?;
            let fits = !name.is_empty() && typed.to_lowercase() == name.to_lowercase();
            fits.then_some(1 + name.len())
        };
        return names.iter().filter_map(same).max();
    }
    mail_at(s).or_else(|| number_at(s))
}

fn mail_at(s: &str) -> Option<usize> {
    let of_name = |c: char| c.is_ascii_alphanumeric() || "._%+-".contains(c);
    let at = s.find(|c| !of_name(c))?;
    let domain = s[at..].strip_prefix('@')?;
    let end = domain
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '.' || c == '-'))
        .unwrap_or(domain.len());
    let domain = domain[..end].trim_end_matches(['.', '-']);
    let (_, ending) = domain.rsplit_once('.')?;
    let real = at > 0 && ending.len() >= 2 && ending.chars().all(|c| c.is_ascii_alphabetic());
    real.then_some(at + 1 + domain.len())
}

/// Only those that begin with `+` or `0`: otherwise prices and dates would count.
fn number_at(s: &str) -> Option<usize> {
    if !s.starts_with(['+', '0']) {
        return None;
    }
    let of_number = |c: char| c.is_ascii_digit() || " -.()".contains(c);
    let end = s[1..].find(|c| !of_number(c)).map_or(s.len(), |at| at + 1);
    let number = s[..end].trim_end_matches(|c: char| !c.is_ascii_digit());
    let digits = number.chars().filter(char::is_ascii_digit).count();
    let whole = !s[number.len()..].starts_with(char::is_alphanumeric);
    ((9..=15).contains(&digits) && whole).then_some(number.len())
}

/// A security code as phones show it: groups of five digits, four to a row.
pub fn code_rows(code: &str) -> Vec<String> {
    let digits: Vec<char> = code.chars().collect();
    let groups: Vec<String> = digits.chunks(5).map(|g| g.iter().collect()).collect();
    groups.chunks(4).map(|row| row.join("   ")).collect()
}

/// The web addresses in a text.
fn links(text: &str) -> impl Iterator<Item = &str> {
    text.split_whitespace().filter_map(|word| {
        let start = word.find("https://").or_else(|| word.find("http://"))?;
        let link = word[start..].trim_end_matches([
            '.', ',', ')', ']', '>', '*', '_', '~', '"', '\'', '!', '?', ';', ':',
        ]);
        (link.len() > 10).then_some(link)
    })
}

/// The link that a card is made for.
pub fn first_link(text: &str) -> Option<&str> {
    links(text).next()
}

/// Which chats are listed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Filter {
    #[default]
    All,
    Unread,
    Groups,
    Archived,
    /// Messages with a star instead of chats.
    Starred,
    Channels,
    /// People with status updates instead of chats.
    Status,
    /// Each with its groups below it.
    Communities,
    /// Calls that are over instead of chats.
    Calls,
    /// The folder behind the password.
    Locked,
}

impl Filter {
    pub fn from_index(i: i32) -> Self {
        match i {
            1 => Self::Unread,
            2 => Self::Groups,
            3 => Self::Archived,
            4 => Self::Starred,
            5 => Self::Channels,
            6 => Self::Status,
            7 => Self::Communities,
            8 => Self::Calls,
            9 => Self::Locked,
            _ => Self::All,
        }
    }
}

/// Minutes and seconds, or with hours if there are any.
pub fn length(seconds: u32) -> String {
    let (h, m, s) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    let between = if crate::lang::now() == "id" { '.' } else { ':' };
    match h {
        0 => format!("{m}{between}{s:02}"),
        _ => format!("{h}{between}{m:02}{between}{s:02}"),
    }
}

/// "Hari ini pukul 19.49"
pub fn day_and_time<Tz: TimeZone>(timestamp: i64, now: &DateTime<Tz>) -> String {
    let then = local(timestamp, now);
    let day = day_label(then.naive_local().date(), now.naive_local().date());
    say!("{day} pukul {time}", day, time = clock(&then))
}

pub fn presence_text<Tz: TimeZone>(
    online: bool,
    last_seen: Option<i64>,
    now: &DateTime<Tz>,
) -> String {
    let Some(seen) = last_seen.filter(|_| !online) else {
        return if online {
            t("online")
        } else {
            t("Chat pribadi")
        }
        .into();
    };
    let then = local(seen, now);
    let day = day_label(then.naive_local().date(), now.naive_local().date());
    say!(
        "terakhir dilihat {day} pukul {time}",
        day = day.to_lowercase(),
        time = clock(&then)
    )
}

pub fn chat_rows<Tz: TimeZone>(
    chats: &[Chat],
    typing: &HashMap<String, Vec<String>>,
    query: &str,
    filter: Filter,
    now: &DateTime<Tz>,
) -> Vec<ChatRow> {
    let query = query.trim().to_lowercase();
    // A search goes through everything.
    let wanted = |c: &&Chat| match filter {
        _ if c.id == STATUS || c.locked != (filter == Filter::Locked) => false,
        Filter::Channels => is_channel(&c.id),
        _ if is_channel(&c.id) => false,
        Filter::Communities => c.community == Community::Itself || !c.parent.is_empty(),
        _ if c.community == Community::Itself => false,
        _ if !query.is_empty() => fits(c, &query),
        Filter::All => !c.archived,
        Filter::Unread => !c.archived && (c.unread > 0 || c.marked),
        Filter::Groups => !c.archived && c.is_group,
        Filter::Archived => c.archived,
        Filter::Locked => true,
        Filter::Starred | Filter::Status | Filter::Calls => false,
    };
    let mut shown: Vec<&Chat> = chats.iter().filter(wanted).collect();
    if filter == Filter::Communities {
        let name_of = |id: &str| community_name(chats, id);
        // The groups keep their order, which is by their last message.
        shown.sort_by_cached_key(|c| {
            let roof = c.community == Community::Itself;
            let id = if roof { &c.id } else { &c.parent };
            let news = c.community == Community::News;
            (name_of(id).to_lowercase(), id.clone(), !roof, !news)
        });
    }
    let row = |c| chat_row(c, community_name(chats, &c.parent), typing, now);
    shown.into_iter().map(row).collect()
}

/// Puts the groups of a community under one row for it, where its latest group would
/// be. They show only while the community is in `open`.
pub fn nest<Tz: TimeZone>(
    chats: &[Chat],
    rows: Vec<ChatRow>,
    open: &HashSet<String>,
    typing: &HashMap<String, Vec<String>>,
    now: &DateTime<Tz>,
) -> Vec<ChatRow> {
    let under = |row: &ChatRow| match row.roof {
        true => row.id.clone(),
        false => row.parent_id.clone(),
    };
    // Looked up for every row, and there can be thousands of chats.
    let roofs: HashMap<&str, &Chat> = chats
        .iter()
        .filter(|c| c.community == Community::Itself)
        .map(|c| (c.id.as_str(), c))
        .collect();
    let mut done = HashSet::new();
    let mut nested = Vec::with_capacity(rows.len());
    for row in &rows {
        let id = under(row);
        let Some(&roof) = roofs.get(id.as_str()) else {
            nested.push(row.clone());
            continue;
        };
        if !done.insert(id.clone()) {
            continue;
        }
        let mut groups: Vec<&ChatRow> = rows
            .iter()
            .filter(|r| !r.roof && r.parent_id == id)
            .collect();
        // Announcements first; the others keep their order.
        let news = |id: &str| {
            let mut all = chats.iter();
            all.any(|c| c.id == id && c.community == Community::News)
        };
        groups.sort_by_key(|g| !news(g.id.as_str()));
        let mut top = chat_row(roof, "", typing, now);
        top.folded = !open.contains(id.as_str());
        // Only what is listed: a locked chat must not show through its community.
        let listed = |c: &&Chat| groups.iter().any(|g| g.id.as_str() == c.id.as_str());
        let ours = chats.iter().filter(listed);
        if let Some(latest) = ours.max_by_key(|c| c.last_timestamp) {
            let latest = chat_row(latest, "", typing, now);
            top.sender = format!("{}:", latest.name).into();
            top.preview = latest.preview;
            top.kind = latest.kind;
            top.typing = latest.typing;
            top.time = latest.time;
            (top.status, top.is_draft, top.story) = (-2, false, false);
        }
        top.unread = groups.iter().map(|g| g.unread).sum();
        top.marked = groups.iter().any(|g| g.marked);
        top.tagged = groups.iter().any(|g| g.tagged);
        top.muted = !groups.is_empty() && groups.iter().all(|g| g.muted);
        let folded = top.folded;
        nested.push(top);
        if !folded {
            nested.extend(groups.into_iter().map(|g| ChatRow {
                // It is under the name already.
                parent: Default::default(),
                ..g.clone()
            }));
        }
    }
    nested
}

/// Selected messages as they are copied: the words alone if it is one, otherwise each on a
/// line of its own with day, time and name, as in `[28/12/2026 05.54] Adi: Pagi`.
pub fn transcript<Tz: TimeZone>(messages: &[&Message], me: &str, now: &DateTime<Tz>) -> String {
    let text = |m: &Message| {
        let name = m.media.as_ref().map_or("", |f| &f.name);
        caption(&m.body, name).to_string()
    };
    if let [only] = messages {
        return text(only);
    }
    let line = |m: &&Message| {
        let at = local(m.cursor.timestamp, now);
        let day = format!("{}/{}/{}", at.day(), at.month(), at.year());
        let who = if m.key.from_me() { me } else { &m.sender_name };
        let said = match text(m) {
            said if said.is_empty() => one_line(m.kind, &m.body),
            said => said,
        };
        format!("[{day} {}] {who}: {said}", clock(&at))
    };
    let lines: Vec<_> = messages.iter().map(line).collect();
    lines.join("\n")
}

pub fn community_name<'a>(chats: &'a [Chat], id: &str) -> &'a str {
    let itself = chats.iter().find(|c| c.id == id);
    itself.map_or("", |c| &c.name)
}

/// The groups of one community that we are in, its news first.
pub fn branch_rows<Tz: TimeZone>(
    chats: &[Chat],
    typing: &HashMap<String, Vec<String>>,
    community: &str,
    now: &DateTime<Tz>,
) -> Vec<ChatRow> {
    let ours = |c: &&Chat| !community.is_empty() && c.parent == community && !c.locked;
    let mut found: Vec<&Chat> = chats.iter().filter(ours).collect();
    found.sort_by_key(|c| c.community != Community::News);
    // Whose they are is above them.
    let row = |c| chat_row(c, "", typing, now);
    found.into_iter().map(row).collect()
}

/// `parent` is the name of the community, or nothing if it is not to be shown.
fn chat_row<Tz: TimeZone>(
    c: &Chat,
    parent: &str,
    typing: &HashMap<String, Vec<String>>,
    now: &DateTime<Tz>,
) -> ChatRow {
    let types = typing.get(&c.id);
    let plain = types.is_none() && c.draft.is_empty();
    ChatRow {
        story: plain && c.last_to_status,
        folded: false,
        id: c.id.as_str().into(),
        roof: c.community == Community::Itself,
        parent: parent.into(),
        parent_id: c.parent.as_str().into(),
        parent_initials: COMMUNITY.into(),
        parent_tint: tint(&c.parent),
        // It is called like the community otherwise.
        name: match c.community {
            Community::News => t("Pengumuman").into(),
            _ => c.name.as_str().into(),
        },
        initials: chat_face(c).into(),
        tint: tint(&c.id),
        typing: types.is_some(),
        sender: match c.last_sender.as_str() {
            name if plain && !name.is_empty() => format!("{name}:").into(),
            _ if plain && c.is_group && c.last_status.is_some() => format!("{}:", t("Kamu")).into(),
            _ => "".into(),
        },
        kind: c.last_kind.filter(|_| plain).map_or(0, sign),
        preview: match (types, c.last_kind) {
            (Some(names), _) => typing_text(names, c.is_group).into(),
            _ if !c.draft.is_empty() => one_line(Kind::Text, &c.draft).into(),
            (_, Some(kind)) => one_line(kind, &c.last_body).into(),
            _ => "".into(),
        },
        is_draft: !c.draft.is_empty(),
        status: c.last_status.map_or(-2, |s| s as i32),
        time: short_time(c.last_timestamp, now).into(),
        unread: c.unread.min(i32::MAX as u32) as i32,
        tagged: !c.tags.is_empty(),
        marked: c.marked,
        pinned: c.pinned,
        archived: c.archived,
        locked: c.locked,
        muted: c.muted_until > now.timestamp(),
    }
}

/// Which small drawing stands before a preview, 0 for none.
pub fn sign(kind: Kind) -> i32 {
    match kind {
        Kind::Text | Kind::Unsupported => 0,
        Kind::Once => 9,
        Kind::Image => 1,
        Kind::Video => 2,
        Kind::Audio => 3,
        Kind::Sticker => 4,
        Kind::Document => 5,
        Kind::Place => 6,
        Kind::Poll => 7,
        Kind::Call => 8,
        Kind::Waiting => 9,
        Kind::Card => 10,
    }
}

pub fn result_rows<Tz: TimeZone>(
    found: &[Message],
    chats: &[Chat],
    now: &DateTime<Tz>,
) -> Vec<ResultRow> {
    found
        .iter()
        .map(|m| {
            let chat = chats.iter().find(|c| c.id == m.key.chat);
            let seen = matches!(m.kind, Kind::Image | Kind::Video);
            ResultRow {
                chat: m.key.chat.as_str().into(),
                name: chat.map_or("", |c| &c.name).into(),
                initials: chat.map_or(String::new(), chat_face).into(),
                tint: tint(&m.key.chat),
                sender: match m.key.from_me() {
                    true => t("Kamu").into(),
                    false => m.sender_name.as_str().into(),
                },
                kind: sign(m.kind),
                picture: if seen { m.cursor.row as i32 } else { -1 },
                preview: one_line(m.kind, &m.body).into(),
                time: short_time(m.cursor.timestamp, now).into(),
            }
        })
        .collect()
}

/// What the window knows about messages besides what is stored.
#[derive(Default)]
pub struct Marks {
    /// Where a search or link led to.
    pub focus: Option<Cursor>,
    /// Files being fetched.
    pub busy: HashSet<i64>,
    pub selected: HashSet<i64>,
    /// Hashes of the saved stickers.
    pub kept: HashSet<String>,
    /// From the AI helper; `None` while it is working.
    pub answers: HashMap<i64, Option<String>>,
    /// Nothing is older than what is shown.
    pub from_start: bool,
    /// Rows of messages that are not to be shown as an album.
    pub unfolded: HashSet<i64>,
    /// The first message that was not read when the chat was opened, and how many there were.
    pub unread: Option<(Cursor, u32)>,
}

/// 1 for words only, 2 with a small picture beside them, 3 with a wide one above.
pub fn link_shape(link: &Preview) -> i32 {
    match (link.width, link.height) {
        (0, _) | (_, 0) => 1,
        (w, h) if w >= 300 && w * 10 >= h * 12 => 3,
        _ => 2,
    }
}

/// From this many photos and videos in a row on, they may lie further apart in time.
const MANY: usize = 4;
/// And as many of them are seen at once.
const TILES: usize = 4;
/// At most so many seconds between two of them. Nothing tells whether only a few were sent
/// together, so those have to follow each other at once.
const TOGETHER: i64 = 300;
const AT_ONCE: i64 = 60;

fn told_with(m: &Message) -> &str {
    caption(&m.body, m.media.as_ref().map_or("", |f| &f.name))
}

/// How many of the first messages were sent together as an album; 1 if there is none.
fn album(messages: &[Message], marks: &Marks) -> usize {
    let fits = |m: &Message| {
        matches!(m.kind, Kind::Image | Kind::Video)
            && m.media.is_some()
            && m.quote.is_none()
            && !m.revoked
            && !marks.unfolded.contains(&m.cursor.row)
            && !marks.answers.contains_key(&m.cursor.row)
    };
    let first = &messages[0];
    if !fits(first) {
        return 1;
    }
    // Words belong to a single photo, unless there are no others.
    let mut words = usize::from(!told_with(first).is_empty());
    let mut count = 1;
    // How many follow each other at once.
    let mut close = 1;
    for pair in messages.windows(2) {
        let (a, b) = (&pair[0], &pair[1]);
        words += usize::from(!told_with(b).is_empty());
        let goes_on = fits(b)
            && a.key.sender == b.key.sender
            && a.forwarded == b.forwarded
            && b.cursor.timestamp - a.cursor.timestamp <= TOGETHER
            && marks.unread.is_none_or(|(first, _)| first != b.cursor)
            && words <= 1;
        if !goes_on {
            break;
        }
        if close == count && b.cursor.timestamp - a.cursor.timestamp <= AT_ONCE {
            close += 1;
        }
        count += 1;
    }
    if count < MANY { close } else { count }
}

/// Rows for the conversation, plus the messages of each row (`None` for a day).
pub fn message_rows<Tz: TimeZone>(
    messages: &[Message],
    is_group: bool,
    marks: &Marks,
    now: &DateTime<Tz>,
) -> (Vec<MessageRow>, Vec<Option<Range<usize>>>) {
    let (mut rows, mut index) = (Vec::new(), Vec::new());
    let mut next = 0;
    let mut previous: Option<(NaiveDate, &str)> = None;
    if marks.from_start && !messages.is_empty() {
        rows.push(MessageRow {
            day: t("Terenkripsi dari ujung ke ujung, dan tersimpan terenkripsi di PC ini").into(),
            ..Default::default()
        });
        index.push(None);
    }
    for (i, m) in messages.iter().enumerate() {
        // Part of the album before it.
        if i < next {
            continue;
        }
        let then = local(m.cursor.timestamp, now);
        let day = then.naive_local().date();
        let same_day = |o: &&Message| local(o.cursor.timestamp, now).naive_local().date() == day;
        let rest = &messages[i..];
        let today = rest.iter().take_while(same_day).count();
        next = i + album(&rest[..today], marks);
        let all = &messages[i..next];
        if previous.is_none_or(|(d, _)| d != day) {
            let label = day_label(day, now.naive_local().date());
            rows.push(MessageRow {
                day: label.into(),
                ..Default::default()
            });
            index.push(None);
            previous = None;
        }
        if let Some((_, count)) = marks.unread.filter(|(first, _)| *first == m.cursor) {
            rows.push(MessageRow {
                day: say!("{count} pesan belum dibaca", count).into(),
                unread: true,
                ..Default::default()
            });
            index.push(None);
            previous = None;
        }
        let starts_run = previous.is_none_or(|(_, sender)| sender != m.key.sender);
        previous = Some((day, &m.key.sender));

        let mine = m.key.from_me();
        let name = if m.sender_name.is_empty() {
            &m.key.sender
        } else {
            &m.sender_name
        };
        let media = m.media.as_ref().filter(|_| !m.revoked);
        let told = matches!(
            m.kind,
            Kind::Text | Kind::Card | Kind::Poll | Kind::Call | Kind::Place
        );
        let poll = m.poll.as_ref().filter(|_| !m.revoked);
        let place = m.place.filter(|_| !m.revoked);
        let placeholder = m.revoked || (!told && media.is_none());
        let text = if m.revoked {
            t("Pesan ini dihapus").into()
        } else if placeholder {
            one_line(m.kind, &m.body)
        } else if poll.is_some() {
            format!("*{}*", m.body.trim())
        } else {
            caption(&m.body, media.map_or("", |f| &f.name)).to_string()
        };
        let link = m.link.as_ref().filter(|_| !m.revoked);
        let address = match link {
            // Never another one than the text shows.
            Some(l) if !l.url.is_empty() && m.body.contains(&l.url) => {
                match l.url.contains("://") {
                    true => l.url.clone(),
                    false => format!("https://{}", l.url),
                }
            }
            Some(_) => first_link(&m.body).unwrap_or_default().into(),
            None => String::new(),
        };
        let spoken = match media {
            Some(_) => one_line(m.kind, &m.body),
            None if place.is_some() => one_line(m.kind, &m.body),
            None => text.clone(),
        };
        let options = poll.map_or(vec![], poll_rows);
        let size = media.map_or((0., 0.), |f| photo_size(f.width, f.height));
        let size = match m.kind {
            Kind::Place => (PHOTO_SIDE, 170.),
            Kind::Sticker => (150., 150.),
            _ => size,
        };
        let time = clock(&then);
        rows.push(MessageRow {
            day: "".into(),
            body: if placeholder {
                StyledText::from_plain_text(&text)
            } else {
                styled(&text, &m.mentions)
            },
            single_line: !text.contains('\n'),
            big: !placeholder && is_big_emoji(&text),
            placeholder,
            spoken: format!("{}: {spoken}, {time}", if mine { t("Kamu") } else { name }).into(),
            time: time.into(),
            mine,
            starts_run,
            author: if is_group && !mine && starts_run {
                name.as_str().into()
            } else {
                "".into()
            },
            author_number: match is_group && !mine && starts_run && m.stranger {
                true => Some(number(&m.key.sender)).filter(|n| n != name),
                false => None,
            }
            .unwrap_or_default()
            .into(),
            author_tint: tint(&m.key.sender),
            has_quote: m.quote.is_some() && !m.revoked,
            quote_author: match &m.quote {
                Some(q) => {
                    let who = if q.from_me { t("Kamu") } else { &q.author };
                    match q.status {
                        true if who.is_empty() => t("Status").into(),
                        true => format!("{who} • {}", t("Status")).into(),
                        false => who.into(),
                    }
                }
                None => "".into(),
            },
            // Only what has a picture: photos, videos and stickers.
            quote_picture: match &m.quote {
                Some(q) if matches!(q.kind, Some(Kind::Image | Kind::Video | Kind::Sticker)) => {
                    q.row as i32
                }
                _ => 0,
            },
            quote_kind: match m.quote.as_ref().and_then(|q| q.kind) {
                Some(Kind::Image) => 1,
                Some(Kind::Video) => 2,
                Some(Kind::Audio) => 3,
                Some(Kind::Sticker) => 4,
                Some(Kind::Document) => 5,
                Some(Kind::Place) => 6,
                Some(Kind::Poll) => 7,
                _ => 0,
            },
            link_shape: link.map_or(0, link_shape),
            link_ratio: link.map_or(0., |l| l.height as f32 / l.width.max(1) as f32),
            link_title: link.map_or("", |l| &l.title).into(),
            link_text: link
                .map_or(String::new(), |l| one_line(Kind::Text, &l.text))
                .into(),
            link_site: crate::unfurl::site(&address).into(),
            link_url: address.into(),
            poll: poll.is_some() && !placeholder,
            poll_many: poll.is_some_and(|p| p.many),
            poll_lines: options.iter().map(|o| o.lines).sum(),
            // Two lists are never the same to Slint, so without this every row would be drawn
            // again whenever one of them changes.
            poll_options: match options.is_empty() {
                true => Default::default(),
                false => slint::ModelRc::new(slint::VecModel::from(options)),
            },
            // Of a call: it was one with video. What is stored are only the words.
            sounds: match m.kind {
                Kind::Call => tells_of_video(&text),
                _ => media.is_some_and(|f| f.sounds),
            },
            kept: media.is_some_and(|f| marks.kept.contains(&f.hash)),
            place: place.map_or(String::new(), crate::place::link).into(),
            quote_body: m
                .quote
                .as_ref()
                .map_or(String::new(), |q| match q.kind {
                    Some(Kind::Text) if q.body.is_empty() => t("Pesan ini dihapus").into(),
                    Some(kind @ (Kind::Video | Kind::Audio)) if q.seconds > 0 => {
                        format!("{} ({})", one_line(kind, &q.body), length(q.seconds))
                    }
                    Some(kind) => one_line(kind, &q.body),
                    None => t("Pesan asli tidak tersedia").into(),
                })
                .into(),
            status: m.status as i32,
            edited: m.edited && !m.revoked,
            // A call that was missed has a card of its own.
            has_text: !text.is_empty() && !(m.kind == Kind::Call && !m.revoked),
            media: match (media, m.kind) {
                (None, Kind::Call) if !m.revoked => 8,
                (None, _) if place.is_some() => 6,
                (None, _) => 0,
                (Some(_), Kind::Image) => 1,
                (Some(_), Kind::Video) => 3,
                (Some(_), Kind::Audio) => 4,
                (Some(_), Kind::Sticker) => 5,
                (Some(_), _) => 2,
            },
            media_id: m.cursor.row as i32,
            media_width: size.0,
            media_height: size.1,
            file_name: match m.kind {
                Kind::Call if !m.revoked => text.as_str().into(),
                _ => media.map_or("", |f| &f.name).into(),
            },
            file_info: media
                .map_or(String::new(), |f| {
                    let busy = marks.busy.contains(&m.cursor.row);
                    match m.kind {
                        Kind::Video | Kind::Audio if !busy => length(f.seconds),
                        Kind::Document => file_info(&f.name, f.size, f.seconds, busy),
                        _ => file_info(&f.name, f.size, 0, busy),
                    }
                })
                .into(),
            file_kind: match m.kind {
                Kind::Document => media.map_or(String::new(), |f| crate::media::extension(&f.name)),
                _ => String::new(),
            }
            .to_uppercase()
            .into(),
            // About as many letters fit into one line.
            file_lines: media.map_or(1, |f| 1 + i32::from(f.name.chars().count() > 31)),
            can_edit: mine
                && matches!(m.kind, Kind::Text | Kind::Image | Kind::Video)
                && !placeholder
                && m.status >= Status::Sent,
            can_forward: !placeholder && !matches!(m.kind, Kind::Poll | Kind::Call),
            actionable: !m.revoked && !matches!(m.kind, Kind::Waiting | Kind::Call),
            forwarded: m.forwarded && !m.revoked,
            starred: m.starred,
            reactions: m
                .reactions
                .iter()
                .map(|(e, n)| {
                    if *n > 1 {
                        format!("{e} {n}")
                    } else {
                        e.clone()
                    }
                })
                .collect::<Vec<_>>()
                .join("  ")
                .into(),
            focused: marks.focus == Some(m.cursor),
            unread: false,
            in_group: is_group && !mine,
            author_id: match is_group && !mine {
                true => m.key.sender.as_str().into(),
                false => "".into(),
            },
            author_initials: face(name).into(),
            selected: marks.selected.contains(&m.cursor.row),
            answer: match marks.answers.get(&m.cursor.row) {
                Some(Some(answer)) if !m.revoked => answer.as_str().into(),
                Some(None) => t("Sebentar…").into(),
                _ => "".into(),
            },
            long: text.chars().count() > 200,
            album: Default::default(),
            album_more: 0,
        });
        if all.len() > 1
            && let Some(row) = rows.last_mut()
        {
            show_album(row, all, marks, now);
        }
        index.push(Some(i..next));
    }
    (rows, index)
}

/// Makes the row of the first of `all` stand for all of them.
fn show_album<Tz: TimeZone>(
    row: &mut MessageRow,
    all: &[Message],
    marks: &Marks,
    now: &DateTime<Tz>,
) {
    let last = all.last().map_or(0, |m| m.cursor.timestamp);
    let time = clock(&local(last, now));
    let count = all.len();
    let words = all.iter().find(|m| !told_with(m).is_empty());
    let text = words.map_or("", |m| told_with(m));
    let who = row.spoken.split(':').next().unwrap_or_default();
    row.spoken = format!(
        "{who}: {}, {text} {time}",
        say!("Album {count} foto dan video", count)
    )
    .into();
    row.time = time.into();
    row.body = styled(text, words.map_or(&[], |m| &m.mentions));
    row.has_text = !text.is_empty();
    row.single_line = !text.contains('\n');
    row.big = is_big_emoji(text);
    row.long = false;
    row.media = 7;
    let high = |m: &Message| m.media.as_ref().is_some_and(|f| f.height > f.width);
    // Two beside each other: high ones need the room, others are squares.
    row.media_width = PHOTO_SIDE;
    row.media_height = match count == 2 && !all.iter().all(high) {
        true => PHOTO_SIDE / 2.,
        false => PHOTO_SIDE,
    };
    row.starred = all.iter().all(|m| m.starred);
    // As far as the slowest of them.
    row.status = all.iter().map(|m| m.status as i32).min().unwrap_or(0);
    row.focused = all.iter().any(|m| marks.focus == Some(m.cursor));
    row.selected = all.iter().all(|m| marks.selected.contains(&m.cursor.row));
    // The last one that is seen lies under the number, so it counts too.
    row.album_more = if count > TILES { count - TILES + 1 } else { 0 } as i32;
    let tile = |m: &Message| AlbumTile {
        id: m.cursor.row as i32,
        video: m.kind == Kind::Video,
        info: m
            .media
            .as_ref()
            .map_or(String::new(), |f| length(f.seconds))
            .into(),
    };
    let tiles: Vec<_> = all.iter().take(TILES).map(tile).collect();
    row.album = slint::ModelRc::new(slint::VecModel::from(tiles));
}

fn is_big_emoji(text: &str) -> bool {
    // Covers emoji plus the joiners, variation selectors and keycaps inside them.
    let emoji = |c: char| matches!(c, '\u{200d}' | '\u{fe0f}' | '\u{2600}'..='\u{27bf}' | '\u{1f000}'..='\u{1faff}');
    !text.is_empty() && text.chars().count() <= 6 && text.chars().all(emoji)
}

/// WhatsApp formatting: `*bold*`, `_italic_`, `~strike~`, `` `code` ``, `> quote`, `- ` and
/// `1. ` lists, and web links.
pub fn styled(text: &str, mentions: &[Mention]) -> StyledText {
    let markdown = to_markdown(text, mentions);
    match markdown.map(|m| StyledText::from_markdown(&m)) {
        Some(Ok(t)) => t,
        _ => StyledText::from_plain_text(text),
    }
}

/// `None` when there is nothing to format, so most messages skip the parser.
fn to_markdown(text: &str, mentions: &[Mention]) -> Option<String> {
    let mut out = String::new();
    let mut formatted = false;
    for (n, line) in text.split('\n').enumerate() {
        if n > 0 {
            out.push_str("\\\n");
        }
        // Slint has no block quotes, so a bar stands at the start of the line.
        let line = match line.strip_prefix("> ") {
            Some(quoted) => {
                out.push_str("▎ ");
                formatted = true;
                quoted
            }
            None => line,
        };
        // Lists keep their lines: Markdown's own would swallow the empty ones around them.
        let line = match list_marker(line) {
            Some((marker, item)) => {
                let shown = match marker {
                    "- " | "* " => "•",
                    number => number.trim_end(),
                };
                out.push_str("\u{a0}\u{a0}");
                escape(shown, &mut out);
                out.push_str("\u{a0}\u{a0}");
                formatted = true;
                item
            }
            None => line,
        };
        formatted |= inline(line, &mut out, true, mentions);
    }
    formatted.then_some(out)
}

/// Whether a missed call was one with video. It was told in the language of that time.
pub(crate) fn tells_of_video(call: &str) -> bool {
    let call = call.to_lowercase();
    ["video", "vídeo", "視訊"].iter().any(|v| call.contains(v))
}

/// The `- `, `* ` or `12. ` a list line begins with, and what follows.
fn list_marker(line: &str) -> Option<(&str, &str)> {
    let digits = line.len() - line.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let length = match line.as_bytes() {
        [b'-' | b'*', b' ', ..] => 2,
        // Longer numbers are years and the like.
        _ if (1..=2).contains(&digits) && line[digits..].starts_with(". ") => digits + 2,
        _ => return None,
    };
    Some(line.split_at(length))
}

/// What a new line does in a list that is being written: the next item begins, or an
/// empty item ends the list. Returns the text and the cursor, or `None` outside a list.
pub fn list_break(text: &str, cursor: usize) -> Option<(String, usize)> {
    let before = text.get(..cursor)?;
    let start = before.rfind('\n').map_or(0, |at| at + 1);
    let (marker, item) = list_marker(&before[start..])?;
    let after = &text[cursor..];
    if item.trim().is_empty() && (after.is_empty() || after.starts_with('\n')) {
        return Some((format!("{}{after}", &text[..start]), start));
    }
    let next = match marker.trim_end().trim_end_matches('.').parse::<u32>() {
        Ok(number) => format!("{}. ", number + 1),
        Err(_) => marker.into(),
    };
    let new = format!("{before}\n{next}{after}");
    Some((new, cursor + 1 + next.len()))
}

/// The text without formatting marks, for one-line previews.
fn plain(text: &str) -> String {
    let mut out = String::new();
    for line in text.split('\n') {
        inline(line, &mut out, false, &[]);
        out.push('\n');
    }
    out
}

fn escape(text: &str, out: &mut String) {
    for c in text.chars() {
        if c.is_ascii_punctuation() {
            out.push('\\');
        }
        out.push(c);
    }
}

/// Appends `line` with its formatting as Markdown, or without it if `markdown` is false.
/// Returns whether there was any.
fn inline(line: &str, out: &mut String, markdown: bool, mentions: &[Mention]) -> bool {
    let escape = |s: &str, out: &mut String| {
        if markdown {
            escape(s, out)
        } else {
            out.push_str(s)
        }
    };
    let mut formatted = false;
    let mut rest = line;
    let mut before = ' ';
    // Marks that have no twin anymore. Looking for it at each of them would take very long
    // in a long text that is full of them.
    let mut alone = String::new();
    while let Some(c) = rest.chars().next() {
        if !before.is_alphanumeric() {
            if let Some(url) = link_at(rest) {
                if markdown {
                    out.push('[');
                    escape(url, out);
                    let _ = write!(out, "](<{url}>)");
                } else {
                    out.push_str(url);
                }
                rest = &rest[url.len()..];
                before = '/';
                formatted = true;
                continue;
            }
            let mentioned = |m: &&Mention| rest[1..].starts_with(&m.name);
            if c == '@'
                && let Some(m) = mentions
                    .iter()
                    .filter(mentioned)
                    .max_by_key(|m| m.name.len())
            {
                let person = markdown && is_address(&m.address);
                out.push_str(if person { "[**@" } else { "**@" });
                escape(&m.name, out);
                out.push_str("**");
                if person {
                    let _ = write!(out, "](<{MEMBER}{}>)", m.address);
                }
                rest = &rest[1 + m.name.len()..];
                before = ' ';
                formatted = true;
                continue;
            }
            // Pac-Man, for which there is no emoji. Only on screen: what is sent stays `:v`.
            if markdown
                && before == ' '
                && (rest.starts_with(":v") || rest.starts_with(":V"))
                && rest[2..].chars().next().is_none_or(char::is_whitespace)
            {
                out.push_str("<font color='#f5b800'>ᗧ</font>");
                rest = &rest[2..];
                before = 'v';
                formatted = true;
                continue;
            }
            let mut mark = match c {
                '*' => "**",
                '_' => "*",
                '~' => "~~",
                '`' => "`",
                _ => "",
            };
            let inner = (!mark.is_empty() && !alone.contains(c)).then(|| delimited(rest, c));
            if inner == Some(None) && !rest[1..].starts_with(' ') {
                alone.push(c);
            }
            if let Some(Some(inner)) = inner {
                if !markdown {
                    mark = "";
                }
                out.push_str(mark);
                if c == '`' {
                    out.push_str(inner)
                } else {
                    inline(inner, out, markdown, mentions);
                }
                out.push_str(mark);
                rest = &rest[inner.len() + 2..];
                before = c;
                formatted = true;
                continue;
            }
        }
        escape(&rest[..c.len_utf8()], out);
        rest = &rest[c.len_utf8()..];
        before = c;
    }
    formatted
}

/// Text between `mark` at the start of `s` and its closing twin.
fn delimited(s: &str, mark: char) -> Option<&str> {
    let body = &s[1..];
    if body.starts_with(' ') {
        return None;
    }
    body.match_indices(mark)
        .map(|(end, _)| (&body[..end], &body[end + 1..]))
        .find_map(|(inner, after)| {
            let tight = !inner.is_empty() && !inner.ends_with(' ');
            let closed = !after.starts_with(char::is_alphanumeric);
            (tight && closed).then_some(inner)
        })
}

fn link_at(s: &str) -> Option<&str> {
    let scheme = ["https://", "http://"]
        .into_iter()
        .find(|p| s.starts_with(p))?;
    let end = s
        .find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\\'))
        .unwrap_or(s.len());
    let url = s[..end].trim_end_matches(['.', ',', '!', '?', ')', ';', ':', '*', '_', '~', '\'']);
    (url.len() > scheme.len()).then_some(url)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{MessageKey, Status};
    use chrono::FixedOffset;
    use slint::Model as _;

    #[test]
    fn a_long_text_full_of_marks_does_not_hold_up_the_window() {
        let begun = std::time::Instant::now();
        for bit in ["@~Yoga", "*a", " _b", "~ ", "`x ", "*a _b ~c "] {
            let text = bit.repeat(65_000 / bit.len());
            assert_eq!(one_line(Kind::Text, &text), text.trim());
        }
        assert!(begun.elapsed().as_secs() < 5, "{:?}", begun.elapsed());
        // A mark without a twin says nothing about those before it, or about other marks.
        let plain = |text| one_line(Kind::Text, text);
        assert_eq!(plain("* a* *b* _c *d* ~e~ *f"), "* a* b _c d e *f");
        assert_eq!(plain("~a *b* _c_ ~"), "~a b c ~");
    }

    fn jakarta(timestamp: i64) -> DateTime<FixedOffset> {
        FixedOffset::east_opt(7 * 3600)
            .unwrap()
            .timestamp_opt(timestamp, 0)
            .unwrap()
    }

    fn message(sender: &str, timestamp: i64, body: &str) -> Message {
        Message {
            cursor: Cursor {
                timestamp,
                row: timestamp,
            },
            key: MessageKey {
                chat: "a".into(),
                sender: sender.into(),
                id: timestamp.to_string(),
            },
            sender_name: String::new(),
            stranger: false,
            tags_me: false,
            address: String::new(),
            mentions: vec![],
            media: None,
            kind: Kind::Text,
            body: body.into(),
            quote: None,
            status: Status::Read,
            forwarded: false,
            edited: false,
            revoked: false,
            poll: None,
            place: None,
            link: None,
            paper: None,
            starred: false,
            reactions: vec![],
        }
    }

    #[test]
    fn selected_messages_are_copied_with_day_time_and_name() {
        let jakarta = chrono::FixedOffset::east_opt(7 * 3600).unwrap();
        let now = jakarta.timestamp_opt(1_767_300_000, 0).unwrap();
        // Thursday 2026-01-01 00:00 in Jakarta.
        let mut theirs = message("1@lid", 1_767_200_400, "Pagi\nPak");
        theirs.sender_name = "Adi".into();
        let ours = message("", 1_767_200_460, "Pagi, Mas.");
        assert_eq!(
            transcript(&[&theirs, &ours], "Klien", &now),
            "[1/1/2026 00.00] Adi: Pagi\nPak\n[1/1/2026 00.01] Klien: Pagi, Mas."
        );
        // One is wanted for its words, such as a code or an address.
        assert_eq!(transcript(&[&theirs], "Klien", &now), "Pagi\nPak");
    }

    #[test]
    fn times_are_written_as_people_do() {
        let at = |h, m| chrono::NaiveTime::from_hms_opt(h, m, 0).unwrap();
        assert_eq!(written_clock(at(8, 47), "id"), "08.47");
        assert_eq!(written_clock(at(8, 47), "en"), "8:47 am");
        assert_eq!(written_clock(at(0, 5), "en"), "12:05 am");
        assert_eq!(written_clock(at(20, 47), "es"), "20:47");
        // 1767200400 is Thursday 2026-01-01 00:00 in Jakarta.
        let now = 1_767_200_400;
        let days = |n: i64| short_time(now - n * 86_400, &jakarta(now));
        assert_eq!([days(1), days(2), days(6)], ["Kemarin", "Selasa", "Jumat"]);
        assert_eq!(days(7), "25/12/2025");
    }

    #[test]
    fn days_split_at_local_midnight_and_runs_group_senders() {
        // 1767200400 is 2026-01-01 00:00 in Jakarta.
        let midnight = 1_767_200_400;
        let m = [
            message("x", midnight - 60, "a"),
            message("x", midnight, "b"),
            message("x", midnight + 60, "c"),
            message("", midnight + 120, "d"),
        ];
        let (rows, index) = message_rows(&m, true, &Marks::default(), &jakarta(midnight + 3600));
        let days: Vec<_> = rows.iter().map(|r| r.day.as_str()).collect();
        assert_eq!(days, ["Kemarin", "", "Hari ini", "", "", ""]);
        let at = |i: usize| Some(i..i + 1);
        assert_eq!(index, [None, at(0), None, at(1), at(2), at(3)]);
        assert_eq!(rows[1].time, "23.59");
        let authors: Vec<_> = rows.iter().map(|r| r.author.as_str()).collect();
        assert_eq!(authors, ["", "x", "", "x", "", ""]);
        assert!(rows[5].mine && rows[5].starts_run);
    }

    #[test]
    fn formatting_becomes_markdown_and_everything_else_is_escaped() {
        let md = |s| to_markdown(s, &[]);
        assert_eq!(md("biasa saja 2 * 3 * 4"), None);
        assert_eq!(md("snake_case_name"), None);
        assert_eq!(md("ini *tebal* ya").unwrap(), "ini **tebal** ya");
        assert_eq!(md("_a_ ~b~ `c*d*`").unwrap(), "*a* ~~b~~ `c*d*`");
        assert_eq!(
            md("*x* <font color='red'>").unwrap(),
            "**x** \\<font color\\=\\'red\\'\\>"
        );
        assert_eq!(md("*a*\n# b").unwrap(), "**a**\\\n\\# b");
        assert_eq!(
            md("cek https://a.id/x_y.").unwrap(),
            "cek [https\\:\\/\\/a\\.id\\/x\\_y](<https://a.id/x_y>)\\."
        );
        assert_eq!(md("javascript:alert(1)"), None);
    }

    #[test]
    fn quoted_lines_get_a_bar() {
        let md = |s| to_markdown(s, &[]);
        assert_eq!(md("> Lorem").unwrap(), "▎ Lorem");
        assert_eq!(md("> *a*\nb").unwrap(), "▎ **a**\\\nb");
        assert_eq!(md("2 > 1"), None);
        assert_eq!(md(">_<"), None);
        StyledText::from_markdown(&md("> # a\n> - b\n>  c").unwrap()).unwrap();
    }

    #[test]
    fn lists_are_shown_and_go_on() {
        let md = |s| to_markdown(s, &[]).unwrap();
        assert_eq!(md("- a"), "\u{a0}\u{a0}•\u{a0}\u{a0}a");
        assert_eq!(md("2. *b*"), "\u{a0}\u{a0}2\\.\u{a0}\u{a0}**b**");
        assert_eq!(to_markdown("2026. Tahun baru", &[]), None);
        assert_eq!(to_markdown("-5 derajat", &[]), None);
        StyledText::from_markdown(&md("- a\n\n1. b\n> c")).unwrap();
        let after = |s: &str| list_break(s, s.len()).map(|r| r.0);
        assert_eq!(after("- a").unwrap(), "- a\n- ");
        assert_eq!(after("x\n9. a").unwrap(), "x\n9. a\n10. ");
        assert_eq!(after("- a\n- ").unwrap(), "- a\n");
        assert_eq!(after("biasa"), None);
        assert_eq!(list_break("- a", 1), None);
    }

    #[test]
    fn pacman_stands_alone() {
        let md = |s| to_markdown(s, &[]);
        let pacman = "<font color='#f5b800'>ᗧ</font>";
        assert_eq!(md(":v").unwrap(), pacman);
        assert!(md("wkwk :V ya").unwrap().contains(pacman));
        assert_eq!(md("a:v"), None);
        assert_eq!(md(":vespa"), None);
        StyledText::from_markdown(&md("*a* :v").unwrap()).unwrap();
        StyledText::from_markdown(&md(":v").unwrap()).unwrap();
    }

    #[test]
    fn what_is_being_written_is_coloured_without_changing_it() {
        let names = ["Budi", "Budi Santoso"];
        assert_eq!(special("@budi santoso ya", &names), Some(13));
        assert_eq!(special("@Rani", &names), None);
        assert_eq!(special("a.b@contoh.co.id.", &names), Some(16));
        assert_eq!(special("+62 812-0000-0000 ya", &names), Some(17));
        assert_eq!(special("081200000000.", &names), Some(12));
        assert_eq!(special("1.000.000.000", &names), None);
        assert_eq!(special("2026-12-31", &names), None);
        assert_eq!(highlight("halo  *dunia*", &names, "#0b57b0"), None);
        let text = "  - @Budi  <b> # 1.\n\n    https://contoh.id/a_b & x@y.id\n";
        let coloured = highlight(text, &names, "#0b57b0").unwrap();
        let plain = StyledText::from_plain_text(text);
        // The same letters; only the colours make them differ.
        assert_ne!(coloured, plain);
        assert_eq!(
            format!("{coloured:?}").split("formatting").next(),
            format!("{plain:?}").split("formatting").next()
        );
    }

    #[test]
    fn a_security_code_stands_in_rows() {
        let rows = code_rows(&"1234567890".repeat(6));
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0], "12345   67890   12345   67890");
        assert!(code_rows("").is_empty());
    }

    #[test]
    fn mentioned_names_stand_out() {
        let person = |name: &str| Mention {
            address: String::new(),
            name: name.into(),
        };
        let people = [person("Ani"), person("Anita (kos)")];
        let md = |s| to_markdown(s, &people);
        assert_eq!(
            md("hai @Anita (kos)!").unwrap(),
            "hai **@Anita \\(kos\\)**\\!"
        );
        assert_eq!(md("hai @Ani ya").unwrap(), "hai **@Ani** ya");
        assert_eq!(md("hai @Budi"), None);
        let known = [Mention {
            address: "7@lid".into(),
            name: "Budi".into(),
        }];
        assert_eq!(
            to_markdown("@Budi ya", &known).unwrap(),
            "[**@Budi**](<walrust-person:7@lid>) ya"
        );
        StyledText::from_markdown(&to_markdown("@Budi", &known).unwrap()).unwrap();
        // Nobody can write such a link into a message.
        assert_eq!(md("walrust-person:7@lid"), None);
        styled("*a* @Anita (kos)", &people);
    }

    #[test]
    fn slint_accepts_generated_markdown() {
        for s in [
            "*a*\n# b\n- c",
            "cek https://a.id/x_y?q=1&b=(2)",
            "*tebal _miring_* `x`",
            "1. *a*\n2. b",
            "*😂*",
        ] {
            StyledText::from_markdown(&to_markdown(s, &[]).unwrap())
                .unwrap_or_else(|e| panic!("{s}: {e}"));
        }
    }

    #[test]
    fn hidden_content_is_never_shown() {
        let mut revoked = message("x", 1, "");
        revoked.revoked = true;
        let mut other = message("x", 2, "");
        other.kind = Kind::Unsupported;
        let (rows, _) = message_rows(&[revoked, other], false, &Marks::default(), &jakarta(3));
        assert!(rows[1].placeholder && rows[1].spoken.contains("dihapus"));
        assert!(rows[2].placeholder && rows[2].spoken.contains("di HP"));
    }

    #[test]
    fn previews_drop_formatting_marks() {
        let text = "*a _b_*\n~c~ `*d*` 2*3 https://a.id/x_y_";
        assert_eq!(
            one_line(Kind::Text, text),
            "a b c *d* 2*3 https://a.id/x_y_"
        );
    }

    #[test]
    fn names_typed_by_hand_are_mentions_if_they_are_clear() {
        let person = |name: &str, address: &str| Mention {
            address: address.into(),
            name: name.into(),
        };
        let members = [
            person("Rani Putri", "1"),
            person("~Bagas", "2"),
            person("Budi", "3"),
            person("Budi Santoso", "4"),
            person("Ani", "5"),
            person("Ani", "6"),
            person("Dewi A", "7"),
            person("Dewi B", "8"),
        ];
        let found = |text: &str| -> Vec<(String, String)> {
            let found = typed_mentions(text, &members, &[]).into_iter();
            found.map(|m| (m.name, m.address)).collect()
        };
        let one = |name: &str, address: &str| vec![(name.to_string(), address.to_string())];
        assert_eq!(found("halo @rani putri, siap?"), one("rani putri", "1"));
        assert_eq!(found("halo @Rani siap"), one("Rani", "1"));
        assert_eq!(found("@BAGAS!"), one("BAGAS", "2"));
        assert_eq!(found("@budi santoso"), one("budi santoso", "4"));
        assert_eq!(found("@budi santai"), one("budi", "3"));
        assert_eq!(found("@Ani"), vec![], "two people");
        assert_eq!(found("@dewi"), vec![], "two people");
        assert_eq!(found("@bagasku a@budi @ @semua"), vec![]);
        let known = [person("Rani", "9")];
        assert_eq!(typed_mentions("@Rani", &members, &known), vec![]);
    }

    #[test]
    fn mentions_are_found_at_the_cursor() {
        let at = |text: &str| mention_at(text, text.len()).map(|r| text[r].to_string());
        assert_eq!(at("halo @ra").as_deref(), Some("@ra"));
        assert_eq!(at("@").as_deref(), Some("@"));
        assert_eq!(at("@Rani Putri").as_deref(), Some("@Rani Putri"));
        assert_eq!(at("a@b"), None);
        assert_eq!(at("@ jam 7"), None);
        assert_eq!(at("@ra\nbaru"), None);
        assert_eq!(mention_at("halo @ra ya", 8), Some(5..8));
        assert_eq!(mention_at("é", 1), None);
        let person = |name: &str| Mention {
            address: name.into(),
            name: name.into(),
        };
        let members = [person("Rani Putri"), person("Bagas"), person("Putra")];
        let names = |q| -> Vec<_> {
            let found = matching_members(&members, q);
            found.into_iter().map(|m| m.name.as_str()).collect()
        };
        assert_eq!(names("put"), ["Rani Putri", "Putra"]);
        assert_eq!(names("rani p"), ["Rani Putri"]);
        assert_eq!(names("").len(), 3);
    }

    #[test]
    fn files_show_their_name_once_and_captions_below() {
        let mut file = message("x", 1, "nota.pdf\nini ya");
        file.kind = Kind::Document;
        file.media = Some(crate::model::MediaInfo {
            name: "nota.pdf".into(),
            size: 1_234_567,
            ..Default::default()
        });
        let mut old = message("x", 2, "lama.pdf");
        old.kind = Kind::Document;
        let shown = |busy: &[i64]| {
            let marks = Marks {
                busy: busy.iter().copied().collect(),
                ..Marks::default()
            };
            message_rows(&[file.clone(), old.clone()], false, &marks, &jakarta(3)).0
        };
        let rows = shown(&[]);
        assert_eq!((rows[1].media, rows[1].media_id), (2, 1));
        assert_eq!(rows[1].file_info, "PDF · 1,2 MB");
        assert!(rows[1].spoken.contains("Dokumen: nota.pdf ini ya"));
        assert!(rows[1].has_text && rows[1].can_forward && !rows[1].can_edit);
        assert!(rows[2].placeholder && rows[2].media == 0);
        assert_eq!(shown(&[1])[1].file_info, "Mengunduh…");
        assert_eq!(caption("nota.pdf", "nota.pdf"), "");
        assert_eq!(caption("halo", ""), "halo");
        assert_eq!(caption("nota.pdfx", "nota.pdf"), "nota.pdfx");
        assert_eq!(photo_size(1600, 800), (330., 165.));
        assert_eq!(photo_size(900, 1600), (330., 330.));
        assert_eq!(photo_size(0, 0), (330., 240.));
        assert_eq!(file_size(12_345), "12 KB");
        assert_eq!(file_size(578_560), "565 KB");
        assert_eq!(
            file_info("a.PDF", 578_560, 3, false),
            "3 halaman · PDF · 565 KB"
        );
        assert_eq!(file_info("a.pdf", 10, 1, false), "1 halaman · PDF · 10 B");
        assert_eq!((rows[1].file_kind.as_str(), rows[1].file_lines), ("PDF", 1));
        file.media.as_mut().unwrap().name = "Laporan praktikum minggu ketiga.docx".into();
        let rows = message_rows(&[file], false, &Marks::default(), &jakarta(3)).0;
        assert_eq!(
            (rows[1].file_kind.as_str(), rows[1].file_lines),
            ("DOCX", 2)
        );
    }

    #[test]
    fn photos_sent_together_are_one_album() {
        let photo = |sender, at, words: &str| Message {
            kind: Kind::Image,
            media: Some(Default::default()),
            ..message(sender, at, words)
        };
        let mut m = vec![message("x", 1, "halo")];
        m.extend((2..9).map(|i| photo("x", i, "")));
        m.push(photo("y", 9, ""));
        let rows = |m: &[Message], marks: &Marks| message_rows(m, true, marks, &jakarta(20));
        let (shown, index) = rows(&m, &Marks::default());
        assert_eq!(index[1..], [Some(0..1), Some(1..8), Some(8..9)]);
        assert_eq!((shown[2].media, shown[2].album_more), (7, 4));
        assert_eq!(shown[2].album.row_count(), 4);
        // Two are enough, if the second follows at once.
        let two = |after: i64| vec![photo("x", 1, ""), photo("x", 1 + after, "")];
        let few = rows(&two(50), &Marks::default()).0;
        assert_eq!((few.len(), few[1].media, few[1].album_more), (2, 7, 0));
        assert_eq!(rows(&two(90), &Marks::default()).0.len(), 3);
        // Unfolded, they stay on their own.
        let marks = Marks {
            unfolded: (2..9).collect(),
            ..Marks::default()
        };
        assert_eq!(rows(&m, &marks).0.len(), 10);
        // Of two with words the second begins anew; the words of one are shown below.
        m[1].body = "satu".into();
        assert!(rows(&m, &Marks::default()).0[2].has_text);
        m[3].body = "dua".into();
        let index = rows(&m, &Marks::default()).1;
        assert_eq!(index[1..], [Some(0..1), Some(1..3), Some(3..8), Some(8..9)]);
    }

    #[test]
    fn small_helpers() {
        assert_eq!(initials("Pak Joko Susilo"), "PJ");
        assert_eq!(initials("+62 812"), "68");
        assert!(is_big_emoji("👋🏽") && !is_big_emoji("ok 👍") && !is_big_emoji(""));
    }

    #[test]
    fn unread_messages_are_marked_and_answers_shown() {
        let m = [message("x", 1, "a"), message("x", 2, "b")];
        let marks = Marks {
            unread: Some((m[1].cursor, 1)),
            answers: [(1, None), (2, Some("ok".into()))].into(),
            selected: [2].into(),
            ..Marks::default()
        };
        let (rows, index) = message_rows(&m, true, &marks, &jakarta(3));
        assert_eq!(index, [None, Some(0..1), None, Some(1..2)]);
        assert!(rows[2].unread && rows[2].day == "1 pesan belum dibaca");
        assert!(rows[3].starts_run && rows[3].selected && !rows[1].selected);
        assert_eq!((&*rows[1].answer, &*rows[3].answer), ("Sebentar…", "ok"));
    }

    #[test]
    fn last_seen_is_told_in_words() {
        let now = jakarta(1_767_200_400 + 36_000);
        let seen = |t| presence_text(false, t, &now);
        assert_eq!(
            seen(Some(1_767_200_400)),
            "terakhir dilihat hari ini pukul 00.00"
        );
        assert_eq!(presence_text(true, Some(1), &now), "online");
        assert_eq!(seen(None), "Chat pribadi");
    }

    #[test]
    fn calls_are_read_from_links() {
        let voice = Some(("https://call.whatsapp.com/voice/Ab-1_z".into(), false));
        for link in [
            "https://call.whatsapp.com/voice/Ab-1_z",
            " call.whatsapp.com/audio/Ab-1_z/ ",
            "http://call.whatsapp.com/voice/Ab-1_z?from=chat#top",
        ] {
            assert_eq!(call_link(link), voice, "{link}");
        }
        let video = Some(("https://call.whatsapp.com/video/x".into(), true));
        assert_eq!(call_link("https://call.whatsapp.com/video/x"), video);
        for other in [
            "https://call.whatsapp.com/video/",
            "https://call.whatsapp.com/video/a/b",
            "https://call.whatsapp.com/other/abc",
            "https://call.whatsapp.com.example.org/video/abc",
            "https://example.org/call.whatsapp.com/video/abc",
            "https://call.whatsapp.com/video/a%20b",
        ] {
            assert_eq!(call_link(other), None, "{other}");
        }
    }

    #[test]
    fn numbers_are_read_from_links() {
        for link in [
            "https://wa.me/6281234567890",
            "wa.me/+6281234567890?text=hai",
            "https://api.whatsapp.com/send?phone=6281234567890&text=a",
        ] {
            assert_eq!(number_in_link(link), Some("6281234567890"), "{link}");
        }
        assert_eq!(number_in_link("081234567890"), None);
        assert_eq!(number_in_link("https://wa.me/message/ABC"), None);
    }

    #[test]
    fn filters_and_searches_list_the_right_chats() {
        let chat = |id: &str, unread, is_group, archived| Chat {
            id: id.into(),
            name: id.into(),
            unread,
            is_group,
            archived,
            ..Chat::default()
        };
        let mut chats = vec![
            chat("Budi", 0, false, false),
            chat("Keluarga", 3, true, false),
            chat("Lama", 1, true, true),
        ];
        chats[0].muted_until = i64::MAX;
        let now = chrono::Utc::now();
        let shown = |query: &str, filter| {
            let rows = chat_rows(&chats, &HashMap::new(), query, filter, &now);
            rows.iter().map(|r| r.name.to_string()).collect::<Vec<_>>()
        };
        assert_eq!(shown("", Filter::All), ["Budi", "Keluarga"]);
        assert_eq!(shown("", Filter::Unread), ["Keluarga"]);
        assert_eq!(shown("", Filter::Groups), ["Keluarga"]);
        assert_eq!(shown("", Filter::Archived), ["Lama"]);
        assert!(shown("", Filter::Starred).is_empty());
        assert_eq!(
            shown("LAM", Filter::Unread),
            ["Lama"],
            "a search ignores it"
        );
        assert!(chat_rows(&chats, &HashMap::new(), "", Filter::All, &now)[0].muted);
    }

    #[test]
    fn lengths_and_numbers_are_readable() {
        assert_eq!(
            [length(0), length(83), length(3723)],
            ["0.00", "1.23", "1.02.03"]
        );
        assert_eq!(number("62811@s.whatsapp.net"), "+62 811");
        assert_eq!(number("62811@lid"), "");
    }

    #[test]
    fn a_poll_shows_who_leads_and_what_we_chose() {
        let option = |name: &str, votes, mine| crate::model::PollOption {
            name: name.into(),
            votes,
            mine,
            voters: vec![],
        };
        let mut poll = Poll {
            options: vec![option("Soto", 3, true), option("Bakso", 1, false)],
            many: false,
        };
        assert_eq!(
            poll_rows(&poll).iter().map(|r| r.part).collect::<Vec<_>>(),
            [0.75, 0.25]
        );
        let told = |poll: &Poll| -> Vec<_> {
            let rows = vote_rows(poll, "me").into_iter();
            rows.map(|r| (r.name.to_string(), r.votes)).collect()
        };
        let row = |name: &str, votes| (name.to_string(), votes);
        assert_eq!(
            told(&poll),
            [row("Soto", 3), row("Kamu", 0), row("Bakso", 1)]
        );
        poll.options.iter_mut().for_each(|o| o.votes = 0);
        assert!(poll_rows(&poll).iter().all(|r| r.part == 0.));
    }

    #[test]
    fn a_new_poll_needs_a_question_and_different_options() {
        assert_eq!(
            poll_options("Kapan?", " Senin \n\nSelasa"),
            Ok(vec!["Senin".into(), "Selasa".into()])
        );
        assert!(poll_options(" ", "a\nb").is_err());
        assert!(poll_options("Kapan?", "a").is_err());
        assert!(poll_options("Kapan?", "a\na").is_err());
        let many: Vec<_> = (0..13).map(|i| i.to_string()).collect();
        assert!(poll_options("Kapan?", &many.join("\n")).is_err());
    }
}
