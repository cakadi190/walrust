//! Turns what WhatsApp sends into changes in the store. No network and no clock here,
//! so all of it can be tested with made-up messages.
use super::files;
use crate::model::{EVERYONE, Kind, Media, MessageKey, NewMessage, Paper, STATUS, Status};
use crate::store::Store;
use rusqlite::Result;
use std::borrow::Cow;
use std::collections::BTreeSet;
use whatsapp_rust::prelude::{InboundMessage, MessageExt};
use whatsapp_rust::waproto::protobuf::Enumeration;
use whatsapp_rust::waproto::protobuf::Message as _;
use whatsapp_rust::waproto::whatsapp as wa;
use whatsapp_rust::{Jid, Server};

/// A vote in a poll we know. It is decrypted outside the store's transaction.
#[derive(Debug)]
pub struct Vote {
    pub poll: MessageKey,
    pub options: Vec<String>,
    pub secret: Vec<u8>,
    /// Addresses as they were written; empty for ourselves.
    pub creator: String,
    pub voter: String,
    pub payload: Vec<u8>,
    pub iv: Vec<u8>,
    pub time: i64,
}

/// What the caller has to do after the changes are committed.
#[derive(Debug, Default)]
pub struct Effects {
    pub changed: BTreeSet<String>,
    /// `(from, to)` chat ids that were merged.
    pub moved: Vec<(String, String)>,
    /// Hidden ids whose phone number is not known yet.
    pub unknown_lids: BTreeSet<String>,
    pub unnamed_groups: BTreeSet<String>,
    /// Known photos and videos whose sharper version came.
    pub better: Vec<MessageKey>,
    /// New messages from others that arrived just now.
    pub arrived: Vec<MessageKey>,
    /// The same, but sent while we were away.
    pub missed: Vec<MessageKey>,
    /// Our message, and who just reacted to it with what.
    pub reacted: Vec<(MessageKey, String, String)>,
    pub votes: Vec<Vote>,
    /// `(chat, person)` who just sent something, so is no longer typing.
    pub spoke: Vec<(String, String)>,
}

/// Direct chats, groups and status updates; no channels.
pub fn supported(chat: &Jid) -> bool {
    let people = [Server::Pn, Server::Lid, Server::Group, Server::Bot];
    people.contains(&chat.server) || is_status(chat)
}

/// Phones send some photos and videos more than once, each time as a message of its own.
#[derive(Debug, PartialEq)]
enum Twin<'a> {
    /// The sharp version of the message with this id.
    Better(&'a str),
    /// Another coding, the unchanged original, or the moment around a photo.
    Other,
}

fn twin(message: &wa::Message) -> Option<Twin<'_>> {
    use wa::message_association::AssociationType as A;
    let own = message.device_sent_message.as_option();
    let own = own.and_then(|m| m.message.as_option()).unwrap_or(message);
    let lasting = own.ephemeral_message.as_option();
    let lasting = lasting.and_then(|m| m.message.as_option()).unwrap_or(own);
    let places = [message, own, lasting, message.get_base_message()];
    let mut linked = places.into_iter().filter_map(|m| {
        let context = m.message_context_info.as_option()?;
        context.message_association.as_option()
    });
    let link = linked.next()?;
    match link.association_type? {
        A::HD_IMAGE_DUAL_UPLOAD | A::HD_VIDEO_DUAL_UPLOAD => {
            let first = link.parent_message_key.as_option()?.id.as_deref()?;
            (!first.is_empty()).then_some(Twin::Better(first))
        }
        A::MOTION_PHOTO
        | A::HEVC_VIDEO_DUAL_UPLOAD
        | A::AV1_VIDEO_DUAL_UPLOAD
        | A::STREAMED_HD_VIDEO_DUAL_UPLOAD
        | A::ORIGINAL_VIDEO_DUAL_UPLOAD
        | A::ORIGINAL_IMAGE_DUAL_UPLOAD => Some(Twin::Other),
        _ => None,
    }
}

/// What a post of a channel is; `None` if there is nothing to show.
pub fn told(message: &wa::Message) -> Option<(Kind, String)> {
    if twin(message).is_some() {
        return None;
    }
    match content(message) {
        Content::New { kind, body, .. } => Some((kind, body)),
        _ => None,
    }
}

pub fn is_status(chat: &Jid) -> bool {
    id(chat) == STATUS
}

/// How long a status can be seen, in seconds.
pub const STATUS_SHOWN: i64 = 24 * 60 * 60;

pub fn id(jid: &Jid) -> String {
    jid.to_non_ad_string()
}

/// The device-free form of a JID that arrives as text.
fn parse(jid: &str) -> Option<Jid> {
    jid.parse().ok()
}

/// WhatsApp gives the end of a mute in seconds or milliseconds, and -1 for "always".
pub fn muted_until(end: i64) -> i64 {
    match end {
        ..0 => i64::MAX,
        100_000_000_000.. => end / 1000,
        _ => end,
    }
}

#[derive(Debug, PartialEq)]
enum Content<'a> {
    New {
        kind: Kind,
        body: String,
        context: Option<&'a wa::ContextInfo>,
    },
    Edit {
        id: &'a str,
        body: Cow<'a, str>,
        mentions: Vec<String>,
    },
    Revoke(&'a wa::MessageKey),
    React(&'a wa::MessageKey, &'a str),
    Vote(&'a wa::MessageKey, &'a wa::message::PollEncValue),
    Pin(&'a wa::MessageKey, bool),
    /// New messages disappear after this many seconds.
    Timer(u32),
    /// Protocol traffic with nothing to show.
    Nothing,
}

/// The addresses of those a message mentions.
fn mentioned(context: Option<&wa::ContextInfo>) -> Vec<String> {
    let Some(context) = context else {
        return vec![];
    };
    let all = context.non_jid_mentions.is_some_and(|n| n > 0);
    let people = context.mentioned_jid.iter().cloned();
    people.chain(all.then(|| EVERYONE.into())).collect()
}

fn text(message: &wa::Message) -> &str {
    message
        .text_content()
        .or_else(|| message.get_caption())
        .unwrap_or_default()
}

/// The stored text of a file message: its name, if any, and the caption below it.
pub fn with_name(name: &str, caption: &str) -> String {
    match (name, caption) {
        (name, "") => name.into(),
        ("", caption) => caption.into(),
        (name, caption) if name == caption => name.into(),
        (name, caption) => format!("{name}\n{caption}"),
    }
}

fn content(message: &wa::Message) -> Content<'_> {
    use wa::message::protocol_message::Type;
    let new = |kind, body: &str, context| Content::New {
        kind,
        body: body.into(),
        context,
    };
    // Shown on the phone only, and never stored.
    if message.is_view_once() {
        return new(Kind::Once, "", None);
    }
    let base = message.get_base_message();
    let context = base.context_info();
    if let Some(p) = base.protocol_message.as_option() {
        return match (p.r#type, p.key.as_option()) {
            (Some(Type::MESSAGE_EDIT), Some(key)) => {
                let edited = p.edited_message.get_base_message();
                let body = match edited.rich_response_message.as_option() {
                    Some(answer) => match super::agent::words(answer) {
                        Some(words) => Cow::Owned(words),
                        // Keeps what was read before.
                        None => return Content::Nothing,
                    },
                    None => Cow::Borrowed(text(edited)),
                };
                Content::Edit {
                    id: key.id.as_deref().unwrap_or_default(),
                    body,
                    mentions: mentioned(edited.context_info()),
                }
            }
            (Some(Type::REVOKE), Some(key)) => Content::Revoke(key),
            (Some(Type::EPHEMERAL_SETTING), _) => {
                Content::Timer(p.ephemeral_expiration.unwrap_or(0))
            }
            _ => Content::Nothing,
        };
    }
    if let Some(r) = base.reaction_message.as_option() {
        return match r.key.as_option() {
            Some(key) => Content::React(key, r.text.as_deref().unwrap_or_default()),
            None => Content::Nothing,
        };
    }
    if let Some(t) = base.text_content() {
        return new(Kind::Text, t, context);
    }
    if let Some(answer) = base.rich_response_message.as_option()
        && let Some(words) = super::agent::words(answer)
    {
        return new(Kind::Text, &words, answer.context_info.as_option());
    }
    if base.image_message.is_set() {
        return new(Kind::Image, text(base), context);
    }
    if base.video_message.is_set() || base.ptv_message.is_set() {
        return new(Kind::Video, text(base), context);
    }
    if base.audio_message.is_set() {
        return new(Kind::Audio, "", context);
    }
    if base.sticker_message.is_set() {
        return new(Kind::Sticker, "", context);
    }
    if let Some(p) = super::cards::poll(base) {
        let question = p.name.as_deref().unwrap_or_default();
        return new(Kind::Poll, question, context);
    }
    if let Some(v) = base.poll_update_message.as_option() {
        return match (v.poll_creation_message_key.as_option(), v.vote.as_option()) {
            (Some(poll), Some(vote)) => Content::Vote(poll, vote),
            _ => Content::Nothing,
        };
    }
    if let Some(p) = base.pin_in_chat_message.as_option() {
        use wa::message::pin_in_chat_message::Type as Pin;
        return match (p.key.as_option(), p.r#type) {
            (Some(key), Some(Pin::PIN_FOR_ALL)) => Content::Pin(key, true),
            (Some(key), Some(Pin::UNPIN_FOR_ALL)) => Content::Pin(key, false),
            _ => Content::Nothing,
        };
    }
    if let Some((_, words)) = super::cards::place(base) {
        return new(Kind::Place, &words, context);
    }
    if let Some(words) = super::cards::card(base) {
        return new(Kind::Card, &words, context);
    }
    if let Some(words) = super::business::words(base) {
        let top = super::business::file(base).unwrap_or_default();
        if let Some(d) = top.document_message.as_option() {
            let name = d.file_name.as_deref().unwrap_or_default();
            return new(Kind::Document, &with_name(name, &words), context);
        }
        let kind = match (top.image_message.is_set(), top.video_message.is_set()) {
            (true, _) => Kind::Image,
            (_, true) => Kind::Video,
            _ => Kind::Text,
        };
        return new(kind, &words, context);
    }
    if let Some(d) = base.document_message.as_option() {
        let caption = text(base);
        let name = d.file_name.as_deref().unwrap_or_default();
        return new(Kind::Document, &with_name(name, caption), context);
    }
    let hidden = base.keep_in_chat_message.is_set()
        || base.enc_reaction_message.is_set()
        || base.enc_event_response_message.is_set()
        || base.secret_encrypted_message.is_set()
        // The pictures of an album follow as messages of their own.
        || base.album_message.is_set()
        || base.message_history_notice.is_set()
        || base.message_history_bundle.is_set()
        || base.group_root_key_share.is_set();
    if hidden || is_only_keys(base) {
        Content::Nothing
    } else {
        new(Kind::Unsupported, "", None)
    }
}

/// Group encryption keys travel as messages without content. A message that looks empty
/// for any other reason is of a type unknown to us, and must be shown as such.
fn is_only_keys(message: &wa::Message) -> bool {
    let keys = message.sender_key_distribution_message.is_set()
        || message
            .fast_ratchet_key_sender_key_distribution_message
            .is_set();
    let mut rest = message.clone();
    rest.sender_key_distribution_message = Default::default();
    rest.fast_ratchet_key_sender_key_distribution_message = Default::default();
    rest.message_context_info = Default::default();
    keys && rest.encoded_len() == 0
}

/// Applies messages to the store. `me` holds both of our own ids.
pub struct Ingest<'a> {
    pub store: &'a Store,
    pub me: &'a [String],
    pub effects: &'a mut Effects,
}

/// Where a message came from, in stored ids.
struct Origin {
    chat: String,
    is_group: bool,
    /// Empty for ourselves.
    sender: String,
    address: String,
}

impl Ingest<'_> {
    /// The id we store a person under; empty for ourselves.
    fn person(&mut self, address: &str) -> Result<String> {
        let person = self.store.canonical(address)?;
        if person.ends_with("@lid") {
            self.effects.unknown_lids.insert(person.clone());
        }
        let is_me = self.me.iter().any(|m| m == address || *m == person);
        Ok(if is_me { String::new() } else { person })
    }

    /// Records that two ids belong together, whichever way round they come.
    pub fn link(&mut self, a: &Jid, b: &Jid) -> Result<()> {
        let (lid, pn) = match (a.server, b.server) {
            (Server::Lid, Server::Pn) => (id(a), id(b)),
            (Server::Pn, Server::Lid) => (id(b), id(a)),
            _ => return Ok(()),
        };
        let moved = self.store.has_chat(&lid)?;
        if self.store.link(&lid, &pn)? {
            if moved {
                self.effects.changed.insert(pn.clone());
                self.effects.moved.push((lid.clone(), pn));
            }
            self.effects.unknown_lids.remove(&lid);
        }
        Ok(())
    }

    fn link_text(&mut self, a: Option<&str>, b: Option<&str>) -> Result<()> {
        match (a.and_then(parse), b.and_then(parse)) {
            (Some(a), Some(b)) => self.link(&a, &b),
            _ => Ok(()),
        }
    }

    fn chat_exists(&mut self, chat: &str, name: &str, is_group: bool) -> Result<()> {
        if chat == STATUS {
            return self.store.upsert_chat(chat, "Status", true);
        }
        self.store.upsert_chat(chat, name, is_group)?;
        if is_group && self.store.is_unnamed(chat)? {
            self.effects.unnamed_groups.insert(chat.into());
        }
        Ok(())
    }

    pub fn live(&mut self, m: &InboundMessage) -> Result<()> {
        let source = &m.info.source;
        if !supported(&source.chat) {
            return Ok(());
        }
        if let Some(alt) = &source.sender_alt {
            self.link(&source.sender, alt)?;
        }
        if let Some(alt) = &source.recipient_alt {
            self.link(&source.chat, alt)?;
        }
        let origin = self.origin(source)?;
        let sent_as = m.info.id.as_str();
        let first = self.twin(&origin.chat, &origin.sender, sent_as, &m.message)?;
        if m.info.is_offline {
            self.effects.better.clear();
        }
        let Some(message_id) = first else {
            return Ok(());
        };
        // Businesses have a verified name instead of one they chose in the app.
        let verified = m
            .info
            .verified_name
            .as_ref()
            .and_then(|v| v.name.as_deref());
        let name = match m.info.push_name.as_str() {
            "" => verified.unwrap_or_default(),
            name => name,
        };
        if !source.is_from_me && !name.is_empty() {
            let known = self.store.set_push_name(&origin.sender, name)?;
            if known {
                // Lists and open chats show this name too.
                self.effects.changed.insert(origin.sender.clone());
            }
        }
        let timestamp = m.info.timestamp.as_secs();
        let content = content(&m.message);
        if let Content::New { .. } = content {
            self.chat_exists(&origin.chat, "", origin.is_group)?;
            self.store
                .set_expiration(&origin.chat, m.ephemeral_expiration.unwrap_or(0))?;
            self.effects
                .spoke
                .push((origin.chat.clone(), origin.sender.clone()));
        }
        let expires_at = m
            .ephemeral_expiration
            .filter(|&s| s > 0)
            .map(|s| timestamp + i64::from(s));
        let media =
            files::describe(m.message.get_base_message()).filter(|_| !m.message.is_view_once());
        let (arrived, reacted) = (self.effects.arrived.len(), self.effects.reacted.len());
        let status = is_status(&source.chat);
        let expires_at = match status {
            true => Some(timestamp + STATUS_SHOWN),
            false => expires_at,
        };
        let key = MessageKey {
            chat: origin.chat.clone(),
            sender: origin.sender.clone(),
            id: message_id.into(),
        };
        self.apply(origin, message_id, timestamp, content, expires_at, media)?;
        self.poll(&key, &m.message, None)?;
        self.preview(&key, &m.message)?;
        if status {
            // Looked at when the user feels like it.
            self.store.set_unread(STATUS, 0)?;
            self.effects.arrived.truncate(arrived);
        }
        if status {
            self.paper(&key, &m.message)?;
        }
        if m.info.is_offline {
            // Sent while we were away: told together, not with a sound each.
            let missed = self.effects.arrived.split_off(arrived);
            self.effects.missed.extend(missed);
            self.effects.reacted.truncate(reacted);
        }
        Ok(())
    }

    /// The id under which a message is stored; `None` if that is done, or it adds nothing.
    /// What was sent twice is one message here, whichever comes first.
    fn twin<'m>(
        &mut self,
        chat: &str,
        sender: &str,
        id: &'m str,
        m: &'m wa::Message,
    ) -> Result<Option<&'m str>> {
        let key = |id: &str| MessageKey {
            chat: chat.into(),
            sender: sender.into(),
            id: id.into(),
        };
        let first = match twin(m) {
            None => {
                // The sharp version may have come before it, without what is written below it.
                if let Content::New {
                    kind: Kind::Image | Kind::Video,
                    body,
                    context,
                } = content(m)
                    && !body.is_empty()
                    && self
                        .store
                        .add_caption(&key(id), &body, &mentioned(context))?
                {
                    self.effects.changed.insert(chat.into());
                }
                return Ok(Some(id));
            }
            Some(Twin::Better(first)) => Some(first),
            Some(Twin::Other) => None,
        };
        // It could not be read at first, or an earlier version showed it on its own.
        if self.store.delete_message(&key(id))? {
            self.effects.changed.insert(chat.into());
        }
        let Some(first) = first else {
            return Ok(None);
        };
        let known = self.store.message(&key(first))?;
        if known.is_none_or(|known| known.kind == Kind::Waiting && !known.revoked) {
            return Ok(Some(first));
        }
        let media = files::describe(m.get_base_message()).filter(|_| !m.is_view_once());
        if let Some(media) = media
            && (self.store.better_media(&key(first), &media)?
                || self.store.add_media(&key(first), &media)?)
        {
            self.effects.changed.insert(chat.into());
            self.effects.better.push(key(first));
        }
        Ok(None)
    }

    /// What a status in words is written on.
    fn paper(&self, key: &MessageKey, m: &wa::Message) -> Result<()> {
        let base = m.get_base_message();
        let Some(t) = base.extended_text_message.as_option() else {
            return Ok(());
        };
        match t.background_argb {
            Some(color) => self.store.set_paper(
                key,
                Paper {
                    color: color & 0xff_ffff,
                    font: t.font.map_or(0, |f| Enumeration::to_i32(&f)),
                },
            ),
            None => Ok(()),
        }
    }

    /// Keeps where a place is, or what is needed to show a poll and to read its votes.
    fn poll(&self, key: &MessageKey, m: &wa::Message, secret: Option<&[u8]>) -> Result<()> {
        let base = m.get_base_message();
        if let Some((place, _)) = super::cards::place(base) {
            self.store.set_place(key, place)?;
            if let (Some(map), Some(row)) = (super::cards::place_map(base), self.store.row_of(key)?)
            {
                self.store.set_map(row, map)?;
            }
            return Ok(());
        }
        let Some(poll) = super::cards::poll(base) else {
            return Ok(());
        };
        let context = [&m.message_context_info, &base.message_context_info];
        let mut context = context.into_iter().filter_map(|c| c.as_option());
        let inside = context.find_map(|c| c.message_secret.as_deref());
        let (options, many) = super::cards::poll_options(poll);
        let secret = secret.or(inside).unwrap_or_default();
        self.store.add_poll(key, &options, many, secret)
    }

    fn preview(&self, key: &MessageKey, m: &wa::Message) -> Result<()> {
        let Some(t) = m.get_base_message().extended_text_message.as_option() else {
            return Ok(());
        };
        match files::card(t) {
            Some(card) => self.store.set_preview(key, &card),
            None => Ok(()),
        }
    }

    fn origin(
        &mut self,
        source: &whatsapp_rust::wacore::types::message::MessageSource,
    ) -> Result<Origin> {
        let chat = id(&source.chat);
        let address = if source.is_from_me {
            String::new()
        } else {
            id(&source.sender)
        };
        Ok(Origin {
            chat: self.chat_id(&chat)?,
            is_group: source.chat.server == Server::Group || is_status(&source.chat),
            sender: if source.is_from_me {
                String::new()
            } else {
                self.person(&address)?
            },
            address,
        })
    }

    pub fn chat_id(&mut self, chat: &str) -> Result<String> {
        let chat = self.store.canonical(chat)?;
        if chat.ends_with("@lid") {
            self.effects.unknown_lids.insert(chat.clone());
        }
        Ok(chat)
    }

    /// A message this device could not decrypt. Its sender may still send it again.
    pub fn undecryptable(
        &mut self,
        info: &whatsapp_rust::wacore::types::message::MessageInfo,
    ) -> Result<()> {
        if !supported(&info.source.chat) || is_status(&info.source.chat) {
            return Ok(());
        }
        let origin = self.origin(&info.source)?;
        // The name can be read all the same.
        if !origin.sender.is_empty() && !info.push_name.is_empty() {
            self.store.set_push_name(&origin.sender, &info.push_name)?;
        }
        self.chat_exists(&origin.chat, "", origin.is_group)?;
        let content = Content::New {
            kind: Kind::Waiting,
            body: String::new(),
            context: None,
        };
        self.apply(
            origin,
            &info.id,
            info.timestamp.as_secs(),
            content,
            None,
            None,
        )
    }

    fn apply(
        &mut self,
        from: Origin,
        message_id: &str,
        timestamp: i64,
        content: Content,
        expires_at: Option<i64>,
        media: Option<Media>,
    ) -> Result<()> {
        let key = |sender: String, id: &str| MessageKey {
            chat: from.chat.clone(),
            sender,
            id: id.into(),
        };
        let changed = match content {
            Content::New {
                kind,
                body,
                context,
            } => {
                let mentions = mentioned(context);
                // Asks who the hidden ones are.
                for person in mentions.iter().filter(|m| *m != EVERYONE) {
                    self.person(person)?;
                }
                let new = self.store.receive_message(&NewMessage {
                    key: key(from.sender.clone(), message_id),
                    timestamp,
                    kind,
                    body,
                    quoted_id: context.and_then(|c| c.stanza_id.clone()),
                    status: Status::Sent,
                    address: from.address.clone(),
                    mentions,
                    forwarded: context.is_some_and(|c| c.is_forwarded == Some(true)),
                    expires_at,
                    media,
                })?;
                if context.is_some_and(to_status) {
                    self.store
                        .mark_status_reply(&key(from.sender.clone(), message_id))?;
                }
                if new && !from.sender.is_empty() && kind != Kind::Waiting {
                    let key = key(from.sender.clone(), message_id);
                    self.effects.arrived.push(key);
                }
                // Writing from another device means having read the chat there.
                if new && from.sender.is_empty() {
                    self.store.set_unread(&from.chat, 0)?;
                }
                new
            }
            Content::Edit { id, body, mentions } => {
                self.store
                    .edit_message(&key(from.sender.clone(), id), &body, &mentions)?
            }
            Content::Revoke(target) => {
                // Only admins of a group can delete what others wrote.
                let author = match &target.participant {
                    Some(p) if from.is_group => self.person(p)?,
                    _ => from.sender.clone(),
                };
                let id = target.id.as_deref().unwrap_or_default();
                let sender = &from.sender;
                let allowed = author == *sender
                    || sender.is_empty()
                    || self.store.may_manage(&from.chat, sender)?;
                allowed && self.store.revoke_message(&key(author, id))?
            }
            Content::React(target, emoji) => {
                let author = self.reaction_target(&from, target)?;
                let id = target.id.as_deref().unwrap_or_default();
                let target = key(author, id);
                let new = self.store.react(&target, &from.sender, emoji)?;
                if new && target.from_me() && !from.sender.is_empty() && !emoji.is_empty() {
                    let reacted = (target, from.sender.clone(), emoji.to_string());
                    self.effects.reacted.push(reacted);
                }
                new
            }
            Content::Vote(target, vote) => {
                let author = self.reaction_target(&from, target)?;
                let poll = key(author, target.id.as_deref().unwrap_or_default());
                if let Some((options, secret)) = self.store.poll(&poll)?
                    && let Some(m) = self.store.message(&poll)?
                {
                    self.effects.votes.push(Vote {
                        poll,
                        options,
                        secret,
                        creator: m.address,
                        voter: from.address.clone(),
                        payload: vote.enc_payload.clone().unwrap_or_default(),
                        iv: vote.enc_iv.clone().unwrap_or_default(),
                        time: timestamp,
                    });
                }
                false
            }
            Content::Timer(seconds) => {
                self.store.set_expiration(&from.chat, seconds)?;
                false
            }
            Content::Pin(target, on) => {
                let id = target.id.as_deref().unwrap_or_default();
                if on {
                    self.store.set_pinned_message(&from.chat, id)?;
                    true
                } else {
                    self.store.unpin_message(&from.chat, id)?
                }
            }
            Content::Nothing => false,
        };
        if changed {
            self.effects.changed.insert(from.chat);
        }
        Ok(())
    }

    /// Who wrote the message a reaction points at. The key is written from the point of
    /// view of the person reacting.
    fn reaction_target(&mut self, from: &Origin, target: &wa::MessageKey) -> Result<String> {
        if target.from_me == Some(true) {
            return Ok(from.sender.clone());
        }
        match (&target.participant, from.is_group) {
            (Some(p), true) => self.person(p),
            // In a direct chat it is the other one of the two.
            _ if from.sender.is_empty() => Ok(from.chat.clone()),
            _ => Ok(String::new()),
        }
    }

    /// One chat from the history the phone sends after linking.
    pub fn history(&mut self, c: &wa::Conversation) -> Result<()> {
        let Some(jid) = parse(&c.id).filter(supported) else {
            return Ok(());
        };
        for alias in [&c.pn_jid, &c.lid_jid] {
            self.link_text(Some(&c.id), alias.as_deref())?;
        }
        let is_group = jid.server == Server::Group || is_status(&jid);
        let chat = self.chat_id(&id(&jid))?;
        // The phone can tell that a chat is pinned before it sends the chat itself.
        let known = self.store.newest(&chat)? > 0;
        let name = c.name.as_deref().or(c.display_name.as_deref());
        // A stranger's number with dots in the middle; the whole one is known.
        let name = name.filter(|n| !n.contains("∙∙"));
        self.chat_exists(&chat, name.unwrap_or_default(), is_group)?;
        self.store
            .set_expiration(&chat, c.ephemeral_expiration.unwrap_or(0))?;
        if let Some(until) = c.mute_end_time {
            self.store.set_muted(&chat, muted_until(until as i64))?;
        }
        if !known {
            if let Some(pinned) = c.pinned.filter(|p| *p > 0) {
                self.store.set_pinned(&chat, pinned.into())?;
            }
            if c.archived == Some(true) {
                self.store.set_archived(&chat, true)?;
            }
            if c.locked == Some(true) {
                self.store.set_chat_locked(&chat, true)?;
            }
            if c.marked_as_unread == Some(true) {
                self.store.set_marked(&chat, true)?;
            }
        }
        let mut messages: Vec<&wa::WebMessageInfo> = c
            .messages
            .iter()
            .filter_map(|m| m.message.as_option())
            .collect();
        // They come newest first; same-second messages must keep their order.
        messages.reverse();
        messages.sort_by_key(|m| m.message_timestamp);
        for m in messages {
            self.history_message(&chat, &id(&jid), is_group, m)?;
        }
        // Later parts of the history repeat the chat; by then we may have read it here.
        if !known && chat != STATUS {
            self.store.set_unread(&chat, c.unread_count.unwrap_or(0))?;
        }
        self.effects.changed.insert(chat);
        Ok(())
    }

    fn history_message(
        &mut self,
        chat: &str,
        chat_address: &str,
        is_group: bool,
        m: &wa::WebMessageInfo,
    ) -> Result<()> {
        use wa::web_message_info::{Status as Wire, StubType};
        let from_me = m.key.from_me == Some(true);
        let Some(message_id) = m.key.id.as_deref() else {
            return Ok(());
        };
        let author = m.participant.as_deref().or(m.key.participant.as_deref());
        let address = match (from_me, is_group, author.and_then(parse)) {
            (true, ..) => String::new(),
            (false, true, Some(author)) => id(&author),
            // A group notice such as "Rani joined"; shown in a later version.
            (false, true, None) => return Ok(()),
            (false, false, _) => chat_address.into(),
        };
        let sender = if from_me {
            String::new()
        } else {
            self.person(&address)?
        };
        if let (false, Some(name)) = (sender.is_empty(), m.push_name.as_deref())
            && !name.is_empty()
        {
            self.store.set_push_name(&sender, name)?;
        }
        let message_id = match m.message.as_option() {
            Some(message) => match self.twin(chat, &sender, message_id, message)? {
                Some(id) => id,
                None => {
                    // Old files are only downloaded when they are looked at.
                    self.effects.better.clear();
                    return Ok(());
                }
            },
            None => message_id,
        };
        let timestamp = m.message_timestamp.unwrap_or(0) as i64;
        let status = chat == STATUS;
        let key = MessageKey {
            chat: chat.into(),
            sender: sender.clone(),
            id: message_id.into(),
        };
        let message = match (m.message.as_option().map(content), m.message_stub_type) {
            (_, Some(StubType::REVOKE)) => (Kind::Text, String::new(), None),
            (
                Some(Content::New {
                    kind,
                    body,
                    context,
                }),
                _,
            ) => (kind, body, context),
            (Some(Content::Nothing) | None, _) => return Ok(()),
            (Some(other), _) => {
                let from = Origin {
                    chat: chat.into(),
                    is_group,
                    sender,
                    address,
                };
                let reacted = self.effects.reacted.len();
                self.apply(from, message_id, timestamp, other, None, None)?;
                // Old news.
                self.effects.reacted.truncate(reacted);
                return Ok(());
            }
        };
        let (kind, body, context) = message;
        let lifetime = m.ephemeral_duration.filter(|&s| s > 0).map(i64::from);
        self.store.insert_message(&NewMessage {
            key: key.clone(),
            timestamp,
            kind,
            body,
            quoted_id: context.and_then(|c| c.stanza_id.clone()),
            status: match m.status {
                Some(Wire::ERROR) if from_me => Status::Failed,
                Some(Wire::DELIVERY_ACK) => Status::Delivered,
                Some(Wire::READ | Wire::PLAYED) => Status::Read,
                _ => Status::Sent,
            },
            address,
            mentions: mentioned(context),
            forwarded: context.is_some_and(|c| c.is_forwarded == Some(true)),
            expires_at: match status {
                true => Some(timestamp + STATUS_SHOWN),
                false => lifetime.map(|s| timestamp + s),
            },
            media: (m.message.as_option())
                .filter(|m| !m.is_view_once())
                .and_then(|m| files::describe(m.get_base_message())),
        })?;
        if context.is_some_and(to_status) {
            self.store.mark_status_reply(&key)?;
        }
        if m.message_stub_type == Some(StubType::REVOKE) {
            self.store.revoke_message(&key)?;
        }
        if m.starred == Some(true) {
            self.store.set_starred(&key, true)?;
        }
        if let Some(message) = m.message.as_option() {
            self.poll(&key, message, m.message_secret.as_deref())?;
            self.preview(&key, message)?;
            self.history_votes(&key, chat, m)?;
            if status {
                self.paper(&key, message)?;
            }
        }
        for r in &m.reactions {
            let who = match (r.key.from_me, r.key.participant.as_deref().and_then(parse)) {
                (Some(true), _) => String::new(),
                (_, Some(p)) => self.person(&id(&p))?,
                (_, None) => chat.into(),
            };
            self.store
                .react(&key, &who, r.text.as_deref().unwrap_or_default())?;
        }
        Ok(())
    }

    /// The phone has already decrypted these.
    fn history_votes(
        &mut self,
        key: &MessageKey,
        chat: &str,
        m: &wa::WebMessageInfo,
    ) -> Result<()> {
        if m.poll_updates.is_empty() {
            return Ok(());
        }
        let Some((options, _)) = self.store.poll(key)? else {
            return Ok(());
        };
        for update in &m.poll_updates {
            let (Some(from), Some(vote)) = (
                update.poll_update_message_key.as_option(),
                update.vote.as_option(),
            ) else {
                continue;
            };
            let voter = match (from.from_me, from.participant.as_deref().and_then(parse)) {
                (Some(true), _) => String::new(),
                (_, Some(p)) => self.person(&id(&p))?,
                (_, None) => chat.into(),
            };
            let hashes: Vec<Vec<u8>> = vote.selected_options.iter().map(|h| h.to_vec()).collect();
            let time = update.sender_timestamp_ms.unwrap_or(0) / 1000;
            let chosen = super::polls::chosen(&options, &hashes);
            self.store.vote(key, &voter, &chosen, time)?;
        }
        Ok(())
    }

    /// Names and id pairs that come at the end of each part of the history.
    pub fn history_people(&mut self, h: &wa::HistorySync) -> Result<()> {
        for m in &h.phone_number_to_lid_mappings {
            self.link_text(m.lid_jid.as_deref(), m.pn_jid.as_deref())?;
        }
        if !h.status_v3_messages.is_empty() {
            self.chat_exists(STATUS, "", true)?;
            for m in &h.status_v3_messages {
                self.history_message(STATUS, STATUS, true, m)?;
            }
            self.effects.changed.insert(STATUS.into());
        }
        for p in &h.pushnames {
            if let (Some(jid), Some(name)) = (p.id.as_deref().and_then(parse), &p.pushname) {
                let person = self.person(&id(&jid))?;
                // WhatsApp writes "-" for people without a name.
                if !person.is_empty()
                    && !name.is_empty()
                    && name != "-"
                    && self.store.set_push_name(&person, name)?
                {
                    self.effects.changed.insert(person);
                }
            }
        }
        Ok(())
    }

    /// An address book entry.
    pub fn contact(&mut self, jid: &Jid, c: &wa::sync_action_value::ContactAction) -> Result<()> {
        let address = id(jid);
        for alias in [&c.pn_jid, &c.lid_jid] {
            self.link_text(Some(&address), alias.as_deref())?;
        }
        let person = self.store.canonical(&address)?;
        let name = c.full_name.as_deref().or(c.first_name.as_deref());
        if let Some(name) = name.filter(|n| !n.is_empty()) {
            self.store.set_person(&person, name)?;
            self.effects.changed.insert(person);
        }
        Ok(())
    }
}
/// Whether a message answers a status.
fn to_status(context: &wa::ContextInfo) -> bool {
    context.remote_jid.as_deref() == Some(crate::model::STATUS)
}
