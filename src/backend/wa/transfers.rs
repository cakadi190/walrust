//! Files on their way to and from WhatsApp, and what is done with them here.
use super::*;
use crate::lang::t;
use crate::say;

pub(super) const WALLPAPER: &str = "wallpaper.jpg";
const WALLPAPER_SIDE: u32 = 1600;
/// Larger files are only downloaded when they are opened.
const UNASKED_MOST: u64 = 64 << 20;

impl Engine<'_> {
    /// Keeps a copy, so that the original can be moved or deleted.
    pub(super) fn wallpaper(&self, file: Option<PathBuf>) {
        let kept = self.home.join(WALLPAPER);
        self.ask(|_| async move {
            let work = move || {
                if let Some(file) = file
                    && let Err(e) = crate::media::save_smaller(&file, &kept, WALLPAPER_SIDE)
                {
                    return Some(From::Problem(e));
                }
                let picture = crate::media::load(0, &kept, WALLPAPER_SIDE)?;
                Some(From::Told(vec![UiUpdate::Wallpaper(picture)]))
            };
            tokio::task::spawn_blocking(work).await.ok().flatten()
        });
    }

    /// Copies our files into the media folder, then queues them one after the other.
    pub(super) fn prepare(
        &self,
        chat: String,
        files: Vec<PathBuf>,
        kind: Kind,
        mut caption: String,
        mut quoted_id: Option<String>,
        mut mentions: Vec<String>,
    ) {
        let Some(n) = &self.network else { return };
        let (inbox, folder) = (n.inbox.clone(), self.folder.clone());
        let quality = self.store.settings().map_or(1, |s| s.quality);
        tokio::task::spawn_blocking(move || {
            for file in files {
                let prepared = match kind {
                    Kind::Image => media::prepare_photo(&folder, &file, quality),
                    Kind::Video => media::prepare_video(&folder, &file),
                    Kind::Audio => media::prepare_audio(&folder, &file),
                    _ => media::prepare_document(&folder, &file),
                };
                let answer = prepared.map(|media| {
                    let caption = std::mem::take(&mut caption);
                    Outgoing {
                        chat: chat.clone(),
                        // A sound that phones cannot play went as a document.
                        kind: match kind {
                            Kind::Audio if !media.name.is_empty() => Kind::Document,
                            _ => kind,
                        },
                        body: ingest::with_name(&media.name, &caption),
                        mentions: std::mem::take(&mut mentions),
                        quoted_id: quoted_id.take(),
                        forwarded: false,
                        media: Some(media),
                    }
                });
                let _ = inbox.send(match answer {
                    Ok(outgoing) => From::Prepared(Box::new(outgoing)),
                    Err(problem) => From::Problem(problem),
                });
            }
        });
    }

    pub(super) fn upload(&self, row: i64, id: String, media: Media) {
        let folder = self.folder.clone();
        self.ask(|client| async move {
            let limit = transfer_time(media.size);
            let sent = timeout(limit, files::upload(&client, &folder, row, &media)).await;
            let source = sent.ok().flatten();
            Some(From::Uploaded { row, id, source })
        });
    }

    /// Does `then` with a message's file, after downloading it if necessary.
    pub(super) fn with_file(&mut self, row: i64, then: Then) -> Result<()> {
        let Some(media) = self.store.media(row)? else {
            self.no_file(row, then);
            return Ok(());
        };
        if !media.file.is_empty() {
            let path = self.folder.join(&media.file);
            if path.exists() {
                self.use_file(row, path, &media, then);
                return Ok(());
            }
            self.store.forget_file(row)?;
        }
        if let (Then::Show { full: false, .. }, false) = (&then, media.thumbnail.is_empty())
            && media.sticker.hash.is_empty()
            && let Some(preview) = media::load_thumbnail(row, &media.thumbnail)
        {
            (self.updates)(UiUpdate::Picture(preview));
            // The rest of an update is fetched when it is looked at, and that of a photo
            // when it is opened, if the user wants to save data.
            if self.store.is_status(row)? || !self.store.settings()?.auto_photos {
                return Ok(());
            }
        }
        let message = self.store.message_at(row)?;
        let (true, false, Some(m)) = (self.online, media.source.is_empty(), message) else {
            self.no_file(row, then);
            return Ok(());
        };
        if !matches!(then, Then::Show { .. } | Then::Keep | Then::Pack) {
            (self.updates)(UiUpdate::Busy { row, busy: true });
        }
        let waiting = self.fetching.entry(row).or_default();
        waiting.push(then);
        if waiting.len() > 1 {
            return Ok(());
        }
        // A saved sticker comes from no chat, so nobody can be asked for it.
        let origin = m.key.chat.parse().ok().map(|chat| files::Origin {
            chat,
            author: m.address.parse().ok().filter(|_| !m.key.from_me()),
            id: m.key.id,
        });
        let folder = self.folder.clone();
        self.ask(|client| async move {
            let limit = transfer_time(media.size);
            let found = files::download(&client, &folder, row, &media, origin);
            let found = timeout(limit, found).await.ok().flatten();
            Some(From::Fetched(row, media.source, found))
        });
        Ok(())
    }

    /// Downloads what just came in, if the user wants that. Photos and stickers are
    /// downloaded when they are seen.
    pub(super) fn fetch_unasked(&mut self, key: &MessageKey) -> Result<()> {
        if key.chat == STATUS || key.chat.ends_with("@newsletter") {
            return Ok(());
        }
        let wanted = self.store.settings()?;
        if !(wanted.auto_audio || wanted.auto_videos || wanted.auto_documents) {
            return Ok(());
        }
        let key = self.current_key(key.clone())?;
        let Some(m) = self.store.message(&key)? else {
            return Ok(());
        };
        let wanted = match m.kind {
            Kind::Audio => wanted.auto_audio,
            Kind::Video => wanted.auto_videos,
            Kind::Document => wanted.auto_documents,
            _ => false,
        };
        // One that does not say how large it is could be of any size.
        let small = (m.media.as_ref()).is_some_and(|f| (1..=UNASKED_MOST).contains(&f.size));
        if wanted && small && !m.revoked {
            self.with_file(m.cursor.row, Then::Keep)?;
        }
        Ok(())
    }

    pub(super) fn no_file(&self, row: i64, then: Then) {
        match then {
            Then::Show { side, .. } => {
                // A sticker that WhatsApp no longer has can still have its small drawing.
                // Offline it is better to wait, and fetch the real one later.
                let media = self.store.media(row).ok().flatten().filter(|_| self.online);
                let small = media.filter(|m| !m.sticker.hash.is_empty());
                let drawn = small.and_then(|m| crate::sticker::show(&m.thumbnail, side));
                return (self.updates)(match drawn {
                    Some(moving) => UiUpdate::Sticker { row, side, moving },
                    None => UiUpdate::PictureFailed(row),
                });
            }
            Then::Keep => return,
            Then::Pack => return (self.updates)(UiUpdate::Pack { row, pack: None }),
            Then::Hear => (self.updates)(UiUpdate::Answer { row, text: None }),
            Then::Play => {
                let told = crate::pdf::Told::Failed;
                (self.updates)(UiUpdate::Paper { row, told });
            }
            _ => {}
        }
        self.error(if self.online {
            t("File ini sudah tidak ada di WhatsApp. Coba buka chat ini di HP.")
        } else {
            t("Sedang offline. Coba lagi setelah tersambung.")
        });
    }

    pub(super) fn fetched(
        &mut self,
        row: i64,
        asked: &[u8],
        found: Option<(String, Option<Vec<u8>>)>,
    ) -> Result<()> {
        let waiting = self.fetching.remove(&row).unwrap_or_default();
        // A sharper version came in the meantime.
        if self.store.media(row)?.is_some_and(|m| m.source != asked) {
            if let Some((file, _)) = found {
                media::delete(&self.folder, &file);
            }
            return waiting
                .into_iter()
                .try_for_each(|then| self.with_file(row, then));
        }
        (self.updates)(UiUpdate::Busy { row, busy: false });
        if let Some((file, source)) = found {
            if let Some(source) = source {
                self.store.set_source(row, &source)?;
            }
            // The message can be deleted while its file is on the way.
            if !self.store.set_file(row, &file)? {
                media::delete(&self.folder, &file);
            }
        }
        match self.store.media(row)?.filter(|m| !m.file.is_empty()) {
            Some(mut media) => {
                self.look_at_sticker(row, &mut media)?;
                for then in waiting {
                    self.use_file(row, self.folder.join(&media.file), &media, then);
                }
            }
            None => waiting.into_iter().for_each(|then| self.no_file(row, then)),
        }
        Ok(())
    }

    pub(super) fn use_file(&self, row: i64, path: PathBuf, media: &Media, then: Then) {
        let Some(n) = &self.network else { return };
        let inbox = n.inbox.clone();
        // What moves takes long, and must not hold up everything else.
        let decoding = match (&then, media.sticker.hash.is_empty()) {
            (Then::Show { full: true, .. }, false) => n.unrolling.clone(),
            _ => n.decoding.clone(),
        };
        let size = (media.width, media.height);
        let untrusted = !media.name.is_empty();
        // What to show of a sticker that cannot be drawn.
        let sticker = (!media.sticker.hash.is_empty()).then(|| media.thumbnail.clone());
        match then {
            Then::Play => return (self.updates)(UiUpdate::Play { row, path }),
            Then::Hear => return self.hear(row, &path),
            Then::Pack => return self.look_for_pack(row, path, media),
            _ => {}
        }
        tokio::spawn(async move {
            let _turn = match &then {
                Then::Show { .. } => decoding.acquire_owned().await.ok(),
                _ => None,
            };
            let work = tokio::task::spawn_blocking(move || match then {
                Then::Show { side, full } => {
                    if let Some(instead) = sticker {
                        let moving = match full {
                            true => crate::sticker::load(&path, side),
                            false => crate::sticker::first(&path, side)
                                .or_else(|| crate::sticker::show(&instead, side)),
                        };
                        return Some(From::Told(vec![match moving {
                            Some(moving) => UiUpdate::Sticker { row, side, moving },
                            None => UiUpdate::PictureFailed(row),
                        }]));
                    }
                    let side = if full { side } else { covering(side, size) };
                    let picture = media::load(row, &path, side);
                    Some(From::Decoded(row, picture.map(|p| Picture { full, ..p })))
                }
                Then::Play | Then::Keep | Then::Hear | Then::Pack => None,
                Then::Copy => media::copy_image(&path)
                    .err()
                    .map(|e| From::Problem(say!("Gambar tidak bisa disalin: {e}", e))),
                Then::Open => media::open(&path)
                    .err()
                    .map(|e| From::Problem(say!("File tidak bisa dibuka: {e}", e))),
                Then::Save(to) => {
                    let saved = std::fs::copy(&path, &to).map(|_| (to, true));
                    Some(From::Problem(told_saved(saved, untrusted)))
                }
                Then::SaveIn(folder, name) => {
                    let saved = media::keep(&path, &folder, &name);
                    Some(From::Problem(told_saved(saved, untrusted)))
                }
            });
            if let Ok(Some(answer)) = work.await {
                let _ = inbox.send(answer);
            }
        });
    }
}

impl Engine<'_> {
    /// Asks the page of a link that is being written, once the writing pauses.
    pub(super) fn look_up(&mut self, url: String) -> Result<()> {
        self.no_card = false;
        let turn = self.looking.fetch_add(1, Ordering::Relaxed) + 1;
        if let Some((known, Some(card))) = &self.looked
            && *known == url
        {
            (self.updates)(UiUpdate::Card(card.clone()));
            return Ok(());
        }
        if url.is_empty() || !self.store.settings()?.cards {
            return Ok(());
        }
        let looking = self.looking.clone();
        self.ask(|_| async move {
            tokio::time::sleep(Duration::from_millis(600)).await;
            if looking.load(Ordering::Relaxed) != turn {
                return None;
            }
            let asked = url.clone();
            let card = tokio::task::spawn_blocking(move || crate::unfurl::look(&asked)).await;
            let card = card.ok()?;
            (looking.load(Ordering::Relaxed) == turn).then_some(From::Looked(url, card))
        });
        Ok(())
    }

    /// The picture of a link. The small one first, while the sharper one is on its way.
    pub(super) fn show_card(&mut self, row: i64, side: u32) -> Result<()> {
        let Some(card) = self.store.preview(row)? else {
            (self.updates)(UiUpdate::PictureFailed(row));
            return Ok(());
        };
        let wanted = !card.source.is_empty() && self.online && self.sharpened.insert(row);
        if wanted {
            if let Some(small) = media::load_thumbnail(row, &card.picture) {
                (self.updates)(UiUpdate::Picture(small));
            }
            self.ask(|client| async move {
                let limit = Duration::from_secs(40);
                let found = timeout(limit, files::sharper(&client, &card.source)).await;
                Some(From::Sharper(row, side, found.ok().flatten()))
            });
            return Ok(());
        }
        (self.updates)(match media::load_card(row, &card.picture, side) {
            Some(picture) => UiUpdate::Picture(picture),
            None => UiUpdate::PictureFailed(row),
        });
        Ok(())
    }

    /// Files of updates are only needed while they are looked at. They can be fetched again
    /// until the update is gone.
    pub(super) fn forget_status_files(&mut self) -> Result<()> {
        self.store.forget_status_files()?;
        self.empty_trash()
    }

    pub(super) fn empty_trash(&self) -> Result<()> {
        for file in self.store.trash()? {
            // One that is open in another program is tried again later.
            if media::delete(&self.folder, &file) {
                self.store.trashed(&file)?;
            }
        }
        Ok(())
    }
}

/// What to say about a file that was to be saved, and whether it had to be.
fn told_saved(saved: std::io::Result<(PathBuf, bool)>, untrusted: bool) -> String {
    match saved {
        Ok((to, true)) => {
            if untrusted {
                media::mark_untrusted(&to);
            }
            let to = to.display();
            say!("Tersimpan: {to}", to)
        }
        Ok((to, false)) => {
            let to = to.display();
            say!("Sudah tersimpan: {to}", to)
        }
        Err(e) => say!("File tidak bisa disimpan: {e}", e),
    }
}

/// How long the longest side must be so that a photo is sharp in a bubble, which shows only
/// the middle of high ones. `side` is enough for those that are not.
fn covering(side: u32, (width, height): (u32, u32)) -> u32 {
    let (short, long) = (width.min(height).max(1), width.max(height).max(1));
    let shape = (long as f32 / short as f32).min(3.);
    side.max((side as f32 / 1.5 * shape) as u32)
}

/// Generous, but a stalled transfer must end some day: 64 kB per second at least.
fn transfer_time(size: u64) -> Duration {
    Duration::from_secs(120 + size / (64 << 10))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn high_photos_are_loaded_sharp_enough() {
        assert_eq!(covering(495, (1600, 1600)), 495);
        assert_eq!(covering(495, (1600, 1200)), 495);
        // 330 across, as the bubble shows it.
        assert_eq!(covering(495, (900, 1800)), 660);
        assert_eq!(covering(495, (100, 9000)), 990);
        assert_eq!(covering(495, (0, 0)), 495);
    }
}
