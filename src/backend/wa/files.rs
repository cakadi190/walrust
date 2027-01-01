//! Moves files between WhatsApp and the media folder.
use super::Client;
use crate::media;
use crate::model::{Media, Preview, Sticker};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use whatsapp_rust::download::{DownloadLimits, Downloadable, MediaType};
use whatsapp_rust::media::{
    AudioOptions, DocumentOptions, ImageOptions, VideoOptions, audio_message, document_message,
    image_message, video_message,
};
use whatsapp_rust::prelude::*;
use whatsapp_rust::wacore::upload::{UploadSource, encrypt_media_streaming};
use whatsapp_rust::waproto::{protobuf::MessageField, whatsapp as wa};
use whatsapp_rust::{MediaRetryResult, MediaReuploadRequest};

/// Whom to ask for a file that WhatsApp has already deleted.
pub struct Origin {
    pub chat: Jid,
    pub id: String,
    pub author: Option<Jid>,
}

/// The file of a received message, if it can be downloaded.
pub fn describe(base: &wa::Message) -> Option<Media> {
    described(base, false)
}

/// Files of channels are not encrypted, so they come without a key; their hash is checked.
pub fn describe_channel(base: &wa::Message) -> Option<Media> {
    described(base, true)
}

fn described(base: &wa::Message, plain: bool) -> Option<Media> {
    if let Some(top) = super::business::file(base) {
        return described(&top, plain);
    }
    let mut kept = wa::Message::default();
    let video = [&base.video_message, &base.ptv_message];
    let mut media = if let Some(i) = base.image_message.as_option() {
        let mut image = i.clone();
        let thumbnail = image.jpeg_thumbnail.take().unwrap_or_default();
        image.context_info = Default::default();
        image.caption = None;
        kept.image_message = MessageField::some(image);
        Media {
            mime: i.mimetype.clone().unwrap_or_default(),
            size: i.file_length.unwrap_or(0),
            width: i.width.unwrap_or(0),
            height: i.height.unwrap_or(0),
            thumbnail,
            ..Media::default()
        }
    } else if let Some(v) = video.into_iter().find_map(|v| v.as_option()) {
        let mut video = v.clone();
        let thumbnail = video.jpeg_thumbnail.take().unwrap_or_default();
        video.context_info = Default::default();
        video.caption = None;
        kept.video_message = MessageField::some(video);
        Media {
            mime: typed(&v.mimetype, "video/mp4"),
            size: v.file_length.unwrap_or(0),
            width: v.width.unwrap_or(0),
            height: v.height.unwrap_or(0),
            seconds: v.seconds.unwrap_or(0),
            thumbnail,
            ..Media::default()
        }
    } else if let Some(a) = base.audio_message.as_option() {
        let mut audio = a.clone();
        audio.context_info = Default::default();
        kept.audio_message = MessageField::some(audio);
        Media {
            mime: typed(&a.mimetype, "audio/ogg"),
            size: a.file_length.unwrap_or(0),
            seconds: a.seconds.unwrap_or(0),
            thumbnail: a.waveform.clone().unwrap_or_default(),
            ..Media::default()
        }
    } else if let Some(s) = base.sticker_message.as_option() {
        let mut sticker = s.clone();
        sticker.context_info = Default::default();
        let picture = sticker.png_thumbnail.take().unwrap_or_default();
        let sounds = sound(s).is_some();
        kept.sticker_message = MessageField::some(sticker);
        Media {
            mime: "image/webp".into(),
            size: s.file_length.unwrap_or(0),
            width: s.width.unwrap_or(0),
            height: s.height.unwrap_or(0),
            // Of a drawing we may not be able to draw.
            thumbnail: match s.is_lottie {
                Some(true) => picture,
                _ => vec![],
            },
            sticker: Sticker {
                hash: match &s.file_sha256 {
                    Some(sum) if !sum.is_empty() => crate::sticker::name_of(sum),
                    _ => crate::sticker::hash(s.direct_path.as_deref().unwrap_or("").as_bytes()),
                },
                moves: s.is_animated == Some(true) || s.is_lottie == Some(true),
                sounds,
                sound: String::new(),
                feel: s.emojis.clone().unwrap_or_default(),
            },
            ..Media::default()
        }
    } else {
        let d = base.document_message.as_option()?;
        let mut document = d.clone();
        document.jpeg_thumbnail = None;
        document.context_info = Default::default();
        document.caption = None;
        kept.document_message = MessageField::some(document);
        let name = [&d.file_name, &d.title];
        let name = name.into_iter().flatten().find(|n| !n.is_empty());
        Media {
            name: name.cloned().unwrap_or_else(|| "Dokumen".into()),
            mime: d.mimetype.clone().unwrap_or_default(),
            size: d.file_length.unwrap_or(0),
            seconds: d.page_count.unwrap_or(0),
            ..Media::default()
        }
    };
    let file = downloadable(&kept)?;
    let checked = file.media_key().is_some() || (plain && file.file_sha256().is_some());
    if file.direct_path().is_none() || !checked {
        return None;
    }
    media.source = kept.encode_to_vec();
    Some(media)
}

fn sound(s: &wa::message::StickerMessage) -> Option<&wa::message::AudioMessage> {
    use wa::message::sticker_message::Audio;
    match s.audio.as_ref()? {
        Audio::AudioMessage(audio) => Some(audio),
        _ => None,
    }
}

/// The sharper picture of a link.
struct CardPicture<'a>(&'a wa::message::ExtendedTextMessage);

impl Downloadable for CardPicture<'_> {
    fn direct_path(&self) -> Option<&str> {
        self.0.thumbnail_direct_path.as_deref()
    }
    fn media_key(&self) -> Option<&[u8]> {
        self.0.media_key.as_deref()
    }
    fn file_enc_sha256(&self) -> Option<&[u8]> {
        self.0.thumbnail_enc_sha256.as_deref()
    }
    fn file_sha256(&self) -> Option<&[u8]> {
        self.0.thumbnail_sha256.as_deref()
    }
    fn file_length(&self) -> Option<u64> {
        None
    }
    fn app_info(&self) -> MediaType {
        MediaType::LinkThumbnail
    }
}

/// The card of a link that came with a message.
pub fn card(t: &wa::message::ExtendedTextMessage) -> Option<Preview> {
    let title = t.title.as_deref().filter(|title| !title.is_empty())?;
    let mut kept = wa::message::ExtendedTextMessage::default();
    kept.thumbnail_direct_path = t.thumbnail_direct_path.clone();
    kept.thumbnail_sha256 = t.thumbnail_sha256.clone();
    kept.thumbnail_enc_sha256 = t.thumbnail_enc_sha256.clone();
    kept.media_key = t.media_key.clone();
    let sharper = kept.thumbnail_direct_path.is_some() && kept.media_key.is_some();
    let picture = t.jpeg_thumbnail.clone().unwrap_or_default();
    let size = match (t.thumbnail_width, t.thumbnail_height) {
        (Some(w), Some(h)) if sharper && w > 0 && h > 0 => (w.min(9999), h.min(9999)),
        _ => media::size_of(&picture).unwrap_or_default(),
    };
    Some(Preview {
        title: title.chars().take(300).collect(),
        text: t
            .description
            .iter()
            .flat_map(|d| d.chars())
            .take(1000)
            .collect(),
        url: t.matched_text.clone().unwrap_or_default(),
        width: size.0,
        height: size.1,
        picture,
        source: match sharper {
            true => kept.encode_to_vec(),
            false => vec![],
        },
    })
}

/// Downloads the picture that `card` told of.
pub async fn sharper(client: &Client, source: &[u8]) -> Option<Vec<u8>> {
    let kept = wa::message::ExtendedTextMessage::decode_from_slice(source).ok()?;
    let limits = DownloadLimits::new(4 << 20, 4 << 20);
    let bytes = client.download(&CardPicture(&kept), limits).await.ok()?;
    // Drawn again, so that nothing unusual is kept.
    media::card_photo(&bytes).map(|p| p.0)
}

/// Puts `card` into a message with its link.
pub async fn add_card(client: &Client, message: &mut wa::Message, card: Preview, body: &str) {
    if message.extended_text_message.as_option().is_none() {
        let mut text = wa::message::ExtendedTextMessage::default();
        text.text = Some(body.into());
        message.conversation = None;
        message.extended_text_message = MessageField::some(text);
    }
    let sent = match card.picture.is_empty() || !card.source.is_empty() {
        true => None,
        false => {
            let kind = MediaType::LinkThumbnail;
            let up = client.upload(card.picture.clone(), kind, Default::default());
            up.await.ok()
        }
    };
    let Some(text) = message.extended_text_message.as_option_mut() else {
        return;
    };
    // The one that came with a message that is passed on.
    if let Ok(kept) = wa::message::ExtendedTextMessage::decode_from_slice(&card.source) {
        text.thumbnail_direct_path = kept.thumbnail_direct_path;
        text.thumbnail_sha256 = kept.thumbnail_sha256;
        text.thumbnail_enc_sha256 = kept.thumbnail_enc_sha256;
        text.media_key = kept.media_key;
    }
    if let Some(sent) = sent {
        text.thumbnail_direct_path = Some(sent.direct_path);
        text.thumbnail_sha256 = Some(sent.file_sha256.to_vec());
        text.thumbnail_enc_sha256 = Some(sent.file_enc_sha256.to_vec());
        text.media_key = Some(sent.media_key.to_vec());
        text.media_key_timestamp = Some(sent.media_key_timestamp);
    }
    if text.thumbnail_direct_path.is_some() {
        text.thumbnail_width = Some(card.width);
        text.thumbnail_height = Some(card.height);
    }
    text.jpeg_thumbnail = media::card_thumbnail(&card.picture);
    text.matched_text = Some(card.url);
    text.title = Some(card.title);
    text.description = Some(card.text);
}

/// What the sticker in `source` is, for those stored before this was kept.
pub fn sticker(source: &[u8]) -> Option<Sticker> {
    Some(describe(&wa::Message::decode_from_slice(source).ok()?)?.sticker)
}

/// A favourite sticker as the phone tells about it.
pub fn favourite(hash: &str, a: &wa::sync_action_value::StickerAction) -> Option<Media> {
    use base64::prelude::{BASE64_STANDARD, Engine};
    let mut sticker = wa::message::StickerMessage::default();
    sticker.file_sha256 = Some(BASE64_STANDARD.decode(hash).ok()?);
    sticker.url = a.url.clone();
    sticker.direct_path = a.direct_path.clone();
    sticker.file_enc_sha256 = a.file_enc_sha256.clone();
    sticker.media_key = a.media_key.clone();
    sticker.mimetype = a.mimetype.clone();
    sticker.file_length = a.file_length;
    sticker.width = a.width;
    sticker.height = a.height;
    sticker.is_lottie = a.is_lottie;
    let mut message = wa::Message::default();
    message.sticker_message = MessageField::some(sticker);
    describe(&message)
}

/// The same the other way round.
pub fn as_favourite(source: &[u8], on: bool) -> Option<wa::sync_action_value::StickerAction> {
    let message = wa::Message::decode_from_slice(source).ok()?;
    let s = message.sticker_message.as_option()?;
    let mut action = wa::sync_action_value::StickerAction::default();
    action.url = s.url.clone();
    action.direct_path = s.direct_path.clone();
    action.file_enc_sha256 = s.file_enc_sha256.clone();
    action.media_key = s.media_key.clone();
    action.mimetype = s.mimetype.clone();
    action.file_length = s.file_length;
    action.width = s.width;
    action.height = s.height;
    action.is_lottie = s.is_lottie;
    action.is_favorite = Some(on);
    Some(action)
}

/// Phones do not say of a favourite whether it moves; its file does.
pub fn set_moving(source: &[u8]) -> Option<Vec<u8>> {
    let mut message = wa::Message::decode_from_slice(source).ok()?;
    message.sticker_message.as_option_mut()?.is_animated = Some(true);
    Some(message.encode_to_vec())
}

/// Downloads the sound of a sticker into the media folder and returns its name there.
pub async fn download_sound(
    client: &Client,
    folder: &Path,
    row: i64,
    media: &Media,
) -> Option<String> {
    let message = wa::Message::decode_from_slice(&media.source).ok()?;
    let sound = sound(message.sticker_message.as_option()?)?;
    let part = temporary(folder, "sound", row).ok()?;
    let file = std::fs::File::create(&part.0).ok()?;
    let limits = DownloadLimits::new(16 << 20, 16 << 20);
    let done = client.download_to_writer(sound, file, limits).await;
    done.ok()?;
    let mime = typed(&sound.mimetype, "audio/ogg");
    let (name, path) = media::new_file(folder, "", &mime).ok()?;
    if std::fs::rename(&part.0, &path).is_err() {
        media::delete(folder, &name);
        return None;
    }
    media::mark_untrusted(&path);
    Some(name)
}

/// The type WhatsApp named, as long as it is of the same family as `usual`.
fn typed(named: &Option<String>, usual: &str) -> String {
    let family = usual.split('/').next().unwrap_or_default();
    let named = named.as_deref().filter(|n| n.starts_with(family));
    named.unwrap_or(usual).into()
}

fn downloadable(m: &wa::Message) -> Option<&dyn Downloadable> {
    fn any<T: Downloadable>(m: &T) -> &dyn Downloadable {
        m
    }
    (m.image_message.as_option().map(any))
        .or_else(|| m.video_message.as_option().map(any))
        .or_else(|| m.audio_message.as_option().map(any))
        .or_else(|| m.sticker_message.as_option().map(any))
        .or_else(|| m.document_message.as_option().map(any))
}

/// Where the phone has put a file that it uploaded again.
fn set_path(m: &mut wa::Message, path: String) {
    let (direct, url) = if let Some(m) = m.image_message.as_option_mut() {
        (&mut m.direct_path, &mut m.url)
    } else if let Some(m) = m.video_message.as_option_mut() {
        (&mut m.direct_path, &mut m.url)
    } else if let Some(m) = m.audio_message.as_option_mut() {
        (&mut m.direct_path, &mut m.url)
    } else if let Some(m) = m.sticker_message.as_option_mut() {
        (&mut m.direct_path, &mut m.url)
    } else if let Some(m) = m.document_message.as_option_mut() {
        (&mut m.direct_path, &mut m.url)
    } else {
        return;
    };
    (*direct, *url) = (Some(path), None);
}

/// The message to send for an uploaded file.
pub fn message(
    media: &Media,
    caption: String,
    context: Option<wa::ContextInfo>,
) -> Option<wa::Message> {
    let mut message = wa::Message::decode_from_slice(&media.source).ok()?;
    let caption = (!caption.is_empty()).then_some(caption);
    let context = context.map(MessageField::some).unwrap_or_default();
    let thumbnail = (!media.thumbnail.is_empty()).then(|| media.thumbnail.clone());
    if let Some(image) = message.image_message.as_option_mut() {
        image.caption = caption;
        image.context_info = context;
        image.jpeg_thumbnail = thumbnail;
    } else if let Some(video) = message.video_message.as_option_mut() {
        video.caption = caption;
        video.context_info = context;
        video.jpeg_thumbnail = thumbnail;
    } else if let Some(audio) = message.audio_message.as_option_mut() {
        audio.context_info = context;
    } else if let Some(sticker) = message.sticker_message.as_option_mut() {
        sticker.context_info = context;
        let (drawn, sounds) = (sticker.is_lottie == Some(true), sound(sticker).is_some());
        // Apps that do not know these kinds then ask for an update instead of showing
        // nothing.
        if drawn || sounds {
            let mut around = wa::message::FutureProofMessage::default();
            around.message = MessageField::some(message);
            let around = MessageField::some(around);
            message = wa::Message::default();
            match drawn {
                true => message.lottie_sticker_message = around,
                false => message.audio_sticker_message = around,
            }
        }
    } else {
        let document = message.document_message.as_option_mut()?;
        document.caption = caption;
        document.context_info = context;
    }
    Some(message)
}

/// Deletes an unfinished file however the transfer ends.
struct Temporary(PathBuf);

impl Drop for Temporary {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn temporary(folder: &Path, kind: &str, row: i64) -> std::io::Result<Temporary> {
    std::fs::create_dir_all(folder)?;
    Ok(Temporary(folder.join(format!("{UNFINISHED}{kind}-{row}"))))
}

const UNFINISHED: &str = "part-";

/// Deletes what an interrupted run left behind.
pub fn delete_unfinished(folder: &Path) {
    let Ok(files) = std::fs::read_dir(folder) else {
        return;
    };
    for file in files.flatten() {
        if file.file_name().to_string_lossy().starts_with(UNFINISHED) {
            let _ = std::fs::remove_file(file.path());
        }
    }
}

/// Downloads into the media folder and returns the file's name there, and the new
/// source if the sender's phone had to upload the file again.
pub async fn download(
    client: &Client,
    folder: &Path,
    row: i64,
    media: &Media,
    origin: Option<Origin>,
) -> Option<(String, Option<Vec<u8>>)> {
    let part = temporary(folder, "in", row).ok()?;
    let mut message = wa::Message::decode_from_slice(&media.source).ok()?;
    let mut renewed = false;
    let mut fetched = fetch(client, &part.0, &message).await;
    if fetched.is_none() {
        // Most failures pass by themselves.
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        fetched = fetch(client, &part.0, &message).await;
    }
    if fetched.is_none() {
        let path = ask_again(client, &message, origin.as_ref()?).await?;
        set_path(&mut message, path);
        fetch(client, &part.0, &message).await?;
        renewed = true;
    }
    let (name, path) = media::new_file(folder, &media.name, &media.mime).ok()?;
    if std::fs::rename(&part.0, &path).is_err() {
        media::delete(folder, &name);
        return None;
    }
    if !media.mime.starts_with("image/") || !media.name.is_empty() {
        media::mark_untrusted(&path);
    }
    Some((name, renewed.then(|| message.encode_to_vec())))
}

async fn fetch(client: &Client, to: &Path, message: &wa::Message) -> Option<()> {
    let file = std::fs::File::create(to).ok()?;
    // A little more than the file itself, for a retry.
    let limit = match message.image_message.is_set() || message.sticker_message.is_set() {
        true => 64 << 20,
        false => 2 * media::MAX_FILE + (1 << 20),
    };
    let source = downloadable(message)?;
    // Nor much more than the sender said it would be.
    let limit = match source.file_length() {
        Some(said) if said > 0 => limit.min(said.saturating_add(1 << 20)),
        _ => limit,
    };
    client
        .download_to_writer(source, file, DownloadLimits::new(limit, limit))
        .await
        .ok()
        .map(drop)
}

/// WhatsApp keeps files for a few weeks; after that the phone has to upload it again.
async fn ask_again(client: &Client, message: &wa::Message, origin: &Origin) -> Option<String> {
    let key: [u8; 32] = downloadable(message)?.media_key()?.try_into().ok()?;
    let id = MessageId::new(&origin.id).ok()?;
    let author = origin.author.as_ref();
    let request = MediaReuploadRequest {
        target: MessageRef::new(&origin.chat, id, author, author.is_none()).ok()?,
        media_key: &key,
    };
    match client.media_reupload().request(&request).await {
        Ok(MediaRetryResult::Success { direct_path, .. }) => Some(direct_path),
        _ => None,
    }
}

struct Encrypted {
    path: PathBuf,
    size: u64,
}

impl UploadSource for Encrypted {
    fn len(&self) -> u64 {
        self.size
    }

    fn reader_from(&self, offset: u64) -> std::io::Result<Box<dyn Read + Send>> {
        let mut file = std::fs::File::open(&self.path)?;
        file.seek(SeekFrom::Start(offset))?;
        Ok(Box::new(file))
    }
}

/// Uploads one of our own files, a piece at a time, and returns its source.
pub async fn upload(client: &Client, folder: &Path, row: i64, media: &Media) -> Option<Vec<u8>> {
    let kind = match media.mime.split('/').next() {
        _ if !media.sticker.hash.is_empty() => MediaType::Sticker,
        _ if !media.name.is_empty() => MediaType::Document,
        Some("video") => MediaType::Video,
        Some("audio") if media.thumbnail.is_empty() => MediaType::Audio,
        Some("audio") => MediaType::Ptt,
        _ => MediaType::Image,
    };
    let uploaded = send_up(client, folder, row, &media.file, kind).await?;
    let message = if !media.sticker.hash.is_empty() {
        let mut sticker = sticker_message(uploaded, media);
        if !media.sticker.sound.is_empty() {
            let sound = &media.sticker.sound;
            let sent = send_up(client, folder, row, sound, MediaType::Audio).await?;
            let mut options = AudioOptions::default();
            options.mimetype = Some("audio/ogg; codecs=opus".into());
            options.duration_seconds = Some(media.seconds);
            let mut sound = audio_message(sent, options);
            let sound = sound.audio_message.take()?;
            sticker.audio = Some(wa::message::sticker_message::Audio::AudioMessage(
                sound.into(),
            ));
        }
        let mut message = wa::Message::default();
        message.sticker_message = MessageField::some(sticker);
        message
    } else if media.name.is_empty() && media.mime.starts_with("video/") {
        let mut options = VideoOptions::default();
        options.mimetype = Some(media.mime.clone());
        options.duration_seconds = Some(media.seconds);
        let mut message = video_message(uploaded, options);
        if let Some(video) = message.video_message.as_option_mut()
            && media.width > 0
        {
            video.width = Some(media.width);
            video.height = Some(media.height);
        }
        message
    } else if media.name.is_empty() && media.mime.starts_with("audio/") {
        let mut options = AudioOptions::default();
        options.mimetype = Some(media.mime.clone());
        options.duration_seconds = Some(media.seconds);
        if !media.thumbnail.is_empty() {
            options.ptt = Some(true);
            options.waveform = Some(media.thumbnail.clone());
        }
        audio_message(uploaded, options)
    } else if media.name.is_empty() {
        let options = ImageOptions::default().with_mimetype(&*media.mime);
        let mut message = image_message(uploaded, options);
        if let Some(image) = message.image_message.as_option_mut() {
            image.width = Some(media.width);
            image.height = Some(media.height);
        }
        message
    } else {
        let mut options = DocumentOptions::default();
        options.mimetype = Some(media.mime.clone());
        options.file_name = Some(media.name.clone());
        options.title = Some(media.name.clone());
        options.page_count = (media.seconds > 0).then_some(media.seconds);
        document_message(uploaded, options)
    };
    Some(message.encode_to_vec())
}

/// Encrypts a file in the media folder and uploads that.
async fn send_up(
    client: &Client,
    folder: &Path,
    row: i64,
    file: &str,
    kind: MediaType,
) -> Option<whatsapp_rust::upload::UploadResponse> {
    let part = temporary(folder, "out", row).ok()?;
    let (from, to) = (folder.join(file), part.0.clone());
    let encrypted = tokio::task::spawn_blocking(move || {
        let from = std::fs::File::open(from).ok()?;
        let to = std::io::BufWriter::new(std::fs::File::create(to).ok()?);
        encrypt_media_streaming(std::io::BufReader::new(from), to, kind).ok()
    });
    let info = encrypted.await.ok()??;
    let size = std::fs::metadata(&part.0).ok()?.len();
    let source = Encrypted {
        path: part.0.clone(),
        size,
    };
    client.upload_stream(source, info, kind).await.ok()
}

fn sticker_message(
    up: whatsapp_rust::upload::UploadResponse,
    media: &Media,
) -> wa::message::StickerMessage {
    let mut sticker = wa::message::StickerMessage::default();
    sticker.url = Some(up.url);
    sticker.direct_path = Some(up.direct_path);
    sticker.media_key = Some(up.media_key.to_vec());
    sticker.file_sha256 = Some(up.file_sha256.to_vec());
    sticker.file_enc_sha256 = Some(up.file_enc_sha256.to_vec());
    sticker.file_length = Some(up.file_length);
    sticker.media_key_timestamp = Some(up.media_key_timestamp);
    sticker.mimetype = Some(media.mime.clone());
    sticker.width = Some(media.width);
    sticker.height = Some(media.height);
    sticker.is_animated = Some(media.sticker.moves);
    sticker
}
