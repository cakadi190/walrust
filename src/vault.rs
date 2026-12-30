//! Keeps the chats and the login session encrypted on this PC. SQLite reads and writes its
//! files through here, so every page on the disk is XTS-AES-256, as with a disk encryption.
//! The key is random and sealed by Windows for this account: a copy of the folder, or
//! another account, cannot read it. Programs of the same account can still ask Windows.
use crate::lang::t;
use crate::say;
use aes::Aes256;
use aes::cipher::{BlockCipherDecrypt, BlockCipherEncrypt, KeyInit};
use ring::rand::{SecureRandom, SystemRandom};
use rusqlite::ffi;
use std::ffi::{CStr, c_char, c_int, c_void};
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, RwLock};

const BLOCK: usize = 16;
const SECTOR: usize = 4096;
const PER_SECTOR: usize = SECTOR / BLOCK;
const KEY_FILE: &str = "data.key";
const KEY_SIZE: usize = 64;
const DATABASES: [&str; 2] = ["session.db", "messages.db"];
/// How a database starts that is not encrypted.
const PLAIN: &[u8] = b"SQLite format 3\0";

struct Keys {
    data: Aes256,
    tweak: Aes256,
}

impl Keys {
    fn new(key: &[u8; KEY_SIZE]) -> Self {
        let (data, tweak) = key.split_at(KEY_SIZE / 2);
        let cipher = |k| Aes256::new_from_slice(k).expect("half of a key is 32 bytes");
        Self {
            data: cipher(data),
            tweak: cipher(tweak),
        }
    }

    /// Whole blocks of a file, the first of which is number `first`. Files of another
    /// `kind` look different even with the same content.
    fn crypt(&self, kind: u8, first: u64, data: &mut [u8], seal: bool) {
        debug_assert!(data.len().is_multiple_of(BLOCK));
        let (mut blocks, _) = data.as_chunks_mut::<BLOCK>();
        let mut at = first;
        while !blocks.is_empty() {
            let skipped = at as usize % PER_SECTOR;
            let (now, rest) = blocks.split_at_mut(blocks.len().min(PER_SECTOR - skipped));
            let sector = u128::from(at / PER_SECTOR as u64) | u128::from(kind) << 64;
            let mut start = sector.to_le_bytes().into();
            self.tweak.encrypt_block(&mut start);
            let mut tweak = u128::from_le_bytes(start.into());
            let double = |t: u128| (t << 1) ^ ((t >> 127) * 0x87);
            for _ in 0..skipped {
                tweak = double(tweak);
            }
            let mut tweaks = [0u128; PER_SECTOR];
            for t in &mut tweaks[..now.len()] {
                *t = tweak;
                tweak = double(tweak);
            }
            let mix = |blocks: &mut [[u8; BLOCK]]| {
                for (b, t) in blocks.iter_mut().zip(&tweaks) {
                    *b = (u128::from_le_bytes(*b) ^ t).to_le_bytes();
                }
            };
            mix(now);
            let whole = aes::Block::cast_slice_from_core_mut(now);
            match seal {
                true => self.data.encrypt_blocks(whole),
                false => self.data.decrypt_blocks(whole),
            }
            mix(now);
            at += now.len() as u64;
            blocks = rest;
        }
    }
}

/// Folders whose databases are encrypted.
static FOLDERS: RwLock<Vec<(String, Arc<Keys>)>> = RwLock::new(vec![]);
/// Windows' own way to files, which this one passes everything on to.
static BELOW: OnceLock<Below> = OnceLock::new();

struct Below(*mut ffi::sqlite3_vfs);
// SAFETY: SQLite keeps the pointer valid for the whole process and lets every thread use it.
unsafe impl Send for Below {}
unsafe impl Sync for Below {}

/// Starts as SQLite wants it; the file of the layer below follows in the same memory.
#[repr(C)]
struct Sealed {
    methods: *const ffi::sqlite3_io_methods,
    keys: *const Keys,
    kind: u8,
}

const OK: c_int = ffi::SQLITE_OK;

fn comparable(path: &str) -> String {
    path.replace('/', "\\").to_lowercase()
}

fn keys_for(path: &str) -> Option<Arc<Keys>> {
    let path = comparable(path);
    let (folder, _) = path.rsplit_once('\\')?;
    let folders = FOLDERS.read().unwrap_or_else(|e| e.into_inner());
    let (_, keys) = folders.iter().find(|(f, _)| f == folder)?;
    Some(keys.clone())
}

/// The file of the layer below.
unsafe fn inner(file: *mut ffi::sqlite3_file) -> *mut ffi::sqlite3_file {
    // SAFETY: `open` was given room for both.
    unsafe { file.cast::<Sealed>().add(1).cast() }
}

/// Calls the same method of the layer below.
macro_rules! below {
    ($file:expr, $method:ident $(, $arg:expr)*) => {{
        let file = inner($file);
        match (*(*file).pMethods).$method {
            Some(call) => call(file $(, $arg)*),
            None => ffi::SQLITE_IOERR,
        }
    }};
}

unsafe extern "C" fn open(
    _: *mut ffi::sqlite3_vfs,
    name: ffi::sqlite3_filename,
    file: *mut ffi::sqlite3_file,
    flags: c_int,
    out: *mut c_int,
) -> c_int {
    // SAFETY: SQLite calls this with a file of `szOsFile` bytes and a name that is null or a
    // string; `BELOW` was set before this was registered.
    unsafe {
        let Some(vfs) = BELOW.get().map(|b| b.0) else {
            return ffi::SQLITE_CANTOPEN;
        };
        let Some(open) = (*vfs).xOpen else {
            return ffi::SQLITE_CANTOPEN;
        };
        let keys = match name.is_null() {
            true => None,
            false => CStr::from_ptr(name).to_str().ok().and_then(keys_for),
        };
        // Nothing of ours: as if this was not here.
        let Some(keys) = keys else {
            return open(vfs, name, file, flags, out);
        };
        (*file).pMethods = std::ptr::null();
        (*inner(file)).pMethods = std::ptr::null();
        let result = open(vfs, name, inner(file), flags, out);
        if result == OK {
            let kind = match flags {
                f if f & ffi::SQLITE_OPEN_MAIN_DB != 0 => 0,
                f if f & ffi::SQLITE_OPEN_WAL != 0 => 1,
                _ => 2,
            };
            file.cast::<Sealed>().write(Sealed {
                methods: &METHODS,
                keys: Arc::into_raw(keys),
                kind,
            });
        }
        result
    }
}

static METHODS: ffi::sqlite3_io_methods = ffi::sqlite3_io_methods {
    // Without the calls of version 3 SQLite never maps the file into memory.
    iVersion: 2,
    xClose: Some(close),
    xRead: Some(read),
    xWrite: Some(write),
    xTruncate: Some(truncate),
    xSync: Some(sync),
    xFileSize: Some(file_size),
    xLock: Some(lock_file),
    xUnlock: Some(unlock_file),
    xCheckReservedLock: Some(check_reserved_lock),
    xFileControl: Some(file_control),
    xSectorSize: Some(sector_size),
    xDeviceCharacteristics: Some(characteristics),
    xShmMap: Some(shm_map),
    xShmLock: Some(shm_lock),
    xShmBarrier: Some(shm_barrier),
    xShmUnmap: Some(shm_unmap),
    xFetch: None,
    xUnfetch: None,
};

// SAFETY, for all below: SQLite passes only files that `open` succeeded for, and buffers of
// the length it says.
unsafe extern "C" fn close(file: *mut ffi::sqlite3_file) -> c_int {
    unsafe {
        let result = below!(file, xClose);
        drop(Arc::from_raw((*file.cast::<Sealed>()).keys));
        (*file).pMethods = std::ptr::null();
        result
    }
}

/// Reads and opens whole blocks. What is past the end of the file is zero.
unsafe fn read_blocks(file: *mut ffi::sqlite3_file, first: u64, data: &mut [u8]) -> c_int {
    unsafe {
        let sealed = &*file.cast::<Sealed>();
        let at = (first * BLOCK as u64) as i64;
        let result = below!(
            file,
            xRead,
            data.as_mut_ptr().cast(),
            data.len() as c_int,
            at
        );
        let there = match result {
            OK => data.len(),
            ffi::SQLITE_IOERR_SHORT_READ => {
                let mut size = 0;
                let known = below!(file, xFileSize, &mut size);
                if known != OK {
                    return known;
                }
                (size - at).clamp(0, data.len() as i64) as usize / BLOCK * BLOCK
            }
            _ => return result,
        };
        let (there, rest) = data.split_at_mut(there);
        (*sealed.keys).crypt(sealed.kind, first, there, false);
        rest.fill(0);
        result
    }
}

unsafe extern "C" fn read(
    file: *mut ffi::sqlite3_file,
    to: *mut c_void,
    size: c_int,
    at: i64,
) -> c_int {
    unsafe {
        let to = std::slice::from_raw_parts_mut(to.cast::<u8>(), size as usize);
        let before = at as usize % BLOCK;
        let first = at as u64 / BLOCK as u64;
        if before == 0 && to.len().is_multiple_of(BLOCK) {
            return read_blocks(file, first, to);
        }
        let mut whole = vec![0; (before + to.len()).next_multiple_of(BLOCK)];
        let result = read_blocks(file, first, &mut whole);
        to.copy_from_slice(&whole[before..before + to.len()]);
        match result {
            // Maybe only what was read beyond the wish is missing.
            ffi::SQLITE_IOERR_SHORT_READ => {
                let mut there = 0;
                let known = below!(file, xFileSize, &mut there);
                match known == OK && at + i64::from(size) <= there {
                    true => OK,
                    false => result,
                }
            }
            _ => result,
        }
    }
}

unsafe extern "C" fn write(
    file: *mut ffi::sqlite3_file,
    from: *const c_void,
    size: c_int,
    at: i64,
) -> c_int {
    unsafe {
        let from = std::slice::from_raw_parts(from.cast::<u8>(), size as usize);
        let before = at as usize % BLOCK;
        let first = at as u64 / BLOCK as u64;
        let mut whole = vec![0; (before + from.len()).next_multiple_of(BLOCK)];
        // What shares a block with the ends stays as it is.
        let last = whole.len() / BLOCK - 1;
        let after = before + from.len() < whole.len();
        for (block, shared) in [(0, before > 0), (last, after && (last > 0 || before == 0))] {
            if shared {
                let part = &mut whole[block * BLOCK..][..BLOCK];
                let result = read_blocks(file, first + block as u64, part);
                if result != OK && result != ffi::SQLITE_IOERR_SHORT_READ {
                    return result;
                }
            }
        }
        whole[before..before + from.len()].copy_from_slice(from);
        let sealed = &*file.cast::<Sealed>();
        (*sealed.keys).crypt(sealed.kind, first, &mut whole, true);
        let at = (first * BLOCK as u64) as i64;
        below!(
            file,
            xWrite,
            whole.as_ptr().cast(),
            whole.len() as c_int,
            at
        )
    }
}

unsafe extern "C" fn truncate(file: *mut ffi::sqlite3_file, size: i64) -> c_int {
    unsafe {
        below!(
            file,
            xTruncate,
            (size as u64).next_multiple_of(BLOCK as u64) as i64
        )
    }
}

unsafe extern "C" fn sync(file: *mut ffi::sqlite3_file, flags: c_int) -> c_int {
    unsafe { below!(file, xSync, flags) }
}

unsafe extern "C" fn file_size(file: *mut ffi::sqlite3_file, size: *mut i64) -> c_int {
    unsafe { below!(file, xFileSize, size) }
}

unsafe extern "C" fn lock_file(file: *mut ffi::sqlite3_file, level: c_int) -> c_int {
    unsafe { below!(file, xLock, level) }
}

unsafe extern "C" fn unlock_file(file: *mut ffi::sqlite3_file, level: c_int) -> c_int {
    unsafe { below!(file, xUnlock, level) }
}

unsafe extern "C" fn check_reserved_lock(file: *mut ffi::sqlite3_file, out: *mut c_int) -> c_int {
    unsafe { below!(file, xCheckReservedLock, out) }
}

unsafe extern "C" fn file_control(
    file: *mut ffi::sqlite3_file,
    what: c_int,
    with: *mut c_void,
) -> c_int {
    // A file in memory would show SQLite what is on the disk.
    if what == ffi::SQLITE_FCNTL_MMAP_SIZE {
        return ffi::SQLITE_NOTFOUND;
    }
    unsafe { below!(file, xFileControl, what, with) }
}

unsafe extern "C" fn sector_size(file: *mut ffi::sqlite3_file) -> c_int {
    unsafe { below!(file, xSectorSize) }
}

unsafe extern "C" fn characteristics(file: *mut ffi::sqlite3_file) -> c_int {
    // The rest promises things about writes that are not passed on as they came.
    let kept = ffi::SQLITE_IOCAP_POWERSAFE_OVERWRITE | ffi::SQLITE_IOCAP_UNDELETABLE_WHEN_OPEN;
    unsafe { below!(file, xDeviceCharacteristics) & kept }
}

unsafe extern "C" fn shm_map(
    file: *mut ffi::sqlite3_file,
    page: c_int,
    size: c_int,
    extend: c_int,
    out: *mut *mut c_void,
) -> c_int {
    unsafe { below!(file, xShmMap, page, size, extend, out) }
}

unsafe extern "C" fn shm_lock(
    file: *mut ffi::sqlite3_file,
    at: c_int,
    count: c_int,
    flags: c_int,
) -> c_int {
    unsafe { below!(file, xShmLock, at, count, flags) }
}

unsafe extern "C" fn shm_barrier(file: *mut ffi::sqlite3_file) {
    unsafe {
        let file = inner(file);
        if let Some(call) = (*(*file).pMethods).xShmBarrier {
            call(file);
        }
    }
}

unsafe extern "C" fn shm_unmap(file: *mut ffi::sqlite3_file, delete: c_int) -> c_int {
    unsafe { below!(file, xShmUnmap, delete) }
}

/// Puts this layer in front of every database opened from now on.
fn register() -> Result<(), String> {
    static DONE: OnceLock<c_int> = OnceLock::new();
    let result = *DONE.get_or_init(|| {
        const NAME: &CStr = c"walrust";
        // SAFETY: SQLite keeps what it registered for the whole process, and so do we. The
        // copied functions of Windows' layer do not depend on which layer they are called for.
        unsafe {
            let start = ffi::sqlite3_initialize();
            if start != OK {
                return start;
            }
            let vfs = ffi::sqlite3_vfs_find(std::ptr::null());
            if vfs.is_null() {
                return ffi::SQLITE_ERROR;
            }
            BELOW.get_or_init(|| Below(vfs));
            let mut ours = std::ptr::read(vfs);
            ours.pNext = std::ptr::null_mut();
            ours.zName = NAME.as_ptr().cast::<c_char>();
            ours.szOsFile += size_of::<Sealed>() as c_int;
            ours.xOpen = Some(open);
            ffi::sqlite3_vfs_register(Box::leak(Box::new(ours)), 1)
        }
    });
    match result {
        OK => Ok(()),
        code => Err(say!("Enkripsi tidak bisa disiapkan ({code}).", code)),
    }
}

fn starts_plain(path: &Path) -> io::Result<Option<bool>> {
    let mut start = vec![];
    match File::open(path) {
        Ok(f) => f.take(PLAIN.len() as u64).read_to_end(&mut start)?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    Ok((!start.is_empty()).then(|| start == PLAIN))
}

/// The key of `folder`, made on the first start.
fn key_of(folder: &Path) -> Result<[u8; KEY_SIZE], String> {
    let file = folder.join(KEY_FILE);
    let lost = || {
        let folder = folder.display();
        if cfg!(windows) {
            say!(
                "Chat di PC ini terkunci untuk akun Windows lain, atau kuncinya hilang. Untuk mulai lagi, hapus folder {folder}, lalu hubungkan ulang dari HP.",
                folder
            )
        } else {
            say!(
                "Chat di PC ini terkunci untuk akun lain, atau kuncinya hilang atau keyring masih terkunci. Untuk mulai lagi, hapus folder {folder}, lalu hubungkan ulang dari HP.",
                folder
            )
        }
    };
    let failed = |e: io::Error| say!("Kunci enkripsi tidak bisa disimpan: {e}", e);
    match std::fs::read(&file) {
        Ok(sealed) => {
            let key = crate::ai::sealed::open(&sealed).map_err(|e| match e.kind() {
                // Nothing is lost, so nothing should be deleted.
                io::ErrorKind::PermissionDenied => t(
                    "Keyring masih terkunci. Buka kuncinya, lalu jalankan Walrust lagi. Chat-mu aman, jangan hapus apa pun.",
                )
                .into(),
                _ => lost(),
            })?;
            key.try_into().map_err(|_| lost())
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            for name in DATABASES {
                if starts_plain(&folder.join(name)).map_err(failed)? == Some(false) {
                    return Err(lost());
                }
            }
            let mut key = [0; KEY_SIZE];
            let random = SystemRandom::new().fill(&mut key);
            random.map_err(|_| {
                crate::say!(
                    "{platform} tidak memberi angka acak.",
                    platform = crate::lang::platform()
                )
            })?;
            let sealed = crate::ai::sealed::seal(&key).map_err(|e| failed(io::Error::other(e)))?;
            // Written completely or not at all.
            let new = folder.join("data.key.new");
            let written = File::create(&new).and_then(|mut f| {
                f.write_all(&sealed)?;
                f.sync_all()
            });
            written
                .and_then(|()| std::fs::rename(&new, &file))
                .map_err(failed)?;
            Ok(key)
        }
        Err(e) => Err(failed(e)),
    }
}

fn beside(path: &Path, end: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(end);
    name.into()
}

/// Writes zeros over a file before it is deleted. A disk may still keep older copies.
fn shred(path: &Path) -> io::Result<()> {
    let mut file = std::fs::OpenOptions::new().write(true).open(path)?;
    let size = file.metadata()?.len();
    io::copy(&mut io::repeat(0).take(size), &mut file)?;
    file.sync_all()?;
    drop(file);
    std::fs::remove_file(path)
}

/// Writes an encrypted copy next to a database of an older version.
fn seal_copy(path: &Path, keys: &Keys) -> Result<PathBuf, String> {
    let odd = |e: rusqlite::Error| say!("Riwayat chat tidak bisa dibuka: {e}", e);
    {
        // Brings what is still in the log into the one file.
        let db = rusqlite::Connection::open(path).map_err(odd)?;
        let mode: String = db
            .query_row("PRAGMA journal_mode = DELETE", [], |r| r.get(0))
            .map_err(odd)?;
        if mode != "delete" {
            return Err(t(
                "Chat sedang dipakai program lain. Tutup dulu, lalu buka ulang Walrust.",
            )
            .into());
        }
    }
    let new = beside(path, ".new");
    let copy = || -> io::Result<()> {
        let (mut from, mut to) = (File::open(path)?, File::create(&new)?);
        let mut part = vec![0; 1 << 20];
        let mut first = 0;
        loop {
            // Every read but the last fills the buffer, so blocks stay whole.
            let mut size = 0;
            while size < part.len() {
                match from.read(&mut part[size..])? {
                    0 => break,
                    n => size += n,
                }
            }
            if size == 0 {
                return to.sync_all();
            }
            if !size.is_multiple_of(BLOCK) {
                return Err(io::ErrorKind::InvalidData.into());
            }
            keys.crypt(0, first, &mut part[..size], true);
            to.write_all(&part[..size])?;
            first += (size / BLOCK) as u64;
        }
    };
    copy().map_err(|e| say!("Chat tidak bisa dienkripsi: {e}", e))?;
    Ok(new)
}

fn is_sound(path: &Path) -> bool {
    let check = |db: rusqlite::Connection| {
        db.query_row("PRAGMA quick_check(1)", [], |r| r.get::<_, String>(0))
    };
    rusqlite::Connection::open(path)
        .and_then(check)
        .is_ok_and(|told| told == "ok")
}

/// Makes the databases in `folder` readable for this process, and encrypts those that an
/// older version left open. Must come before any of them is opened.
pub fn unlock(folder: &Path) -> Result<(), String> {
    // SQLite follows links before it opens a file, so the key has to be kept for where the
    // folder really is: otherwise nothing gets encrypted.
    #[cfg(unix)]
    let folder = std::fs::canonicalize(folder);
    #[cfg(not(unix))]
    let folder = std::path::absolute(folder);
    let folder = folder.map_err(|e| e.to_string())?;
    register()?;
    let keys = Arc::new(Keys::new(&key_of(&folder)?));
    let failed = |e: io::Error| say!("Chat tidak bisa dienkripsi: {e}", e);
    let mut copies = vec![];
    for name in DATABASES {
        let path = folder.join(name);
        // The last start was cut off after the encrypted one took its place.
        let old = beside(&path, ".old");
        let plain = starts_plain(&path).map_err(failed)?;
        if old.exists() && plain == Some(false) {
            shred(&old).map_err(failed)?;
        }
        if plain == Some(true) {
            copies.push((seal_copy(&path, &keys)?, path, old));
        }
    }
    let name = comparable(&folder.to_string_lossy());
    let mut folders = FOLDERS.write().unwrap_or_else(|e| e.into_inner());
    folders.retain(|(f, _)| *f != name);
    folders.push((name, keys));
    drop(folders);
    for (new, path, old) in copies {
        if !is_sound(&new) {
            let _ = std::fs::remove_file(&new);
            return Err(t(
                "Chat tidak bisa dienkripsi: salinannya tidak cocok. Data lamamu tidak diubah.",
            )
            .into());
        }
        let _ = std::fs::remove_file(&old);
        // The old content keeps a name, so that it can be overwritten afterwards.
        let kept = std::fs::hard_link(&path, &old).is_ok();
        std::fs::rename(&new, &path).map_err(failed)?;
        if kept {
            shred(&old).map_err(failed)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    fn bytes(hex: &str) -> Vec<u8> {
        let digit = |i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap();
        (0..hex.len()).step_by(2).map(digit).collect()
    }

    fn folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("walrust-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    fn contains(path: &Path, word: &str) -> bool {
        let data = std::fs::read(path).unwrap_or_default();
        data.windows(word.len()).any(|w| w == word.as_bytes())
    }

    /// Vector 10 of IEEE 1619, the start of its sector.
    #[test]
    fn it_is_the_xts_of_the_standard() {
        let key = "27182818284590452353602874713526624977572470936999595749669676273141592653589793238462643383279502884197169399375105820974944592";
        let keys = Keys::new(&bytes(key).try_into().unwrap());
        let plain: Vec<u8> = (0..64).collect();
        let mut data = plain.clone();
        keys.crypt(0, 0xff * PER_SECTOR as u64, &mut data, true);
        let sealed = "1c3b3a102f770386e4836c99e370cf9bea00803f5e482357a4ae12d414a3e63b5d31e276f8fe4a8d66b317f9ac683f44680a86ac35adfc3345befecb4bb188fd";
        assert_eq!(data, bytes(sealed));
        // From the middle of a sector too.
        keys.crypt(0, 0xff * PER_SECTOR as u64 + 2, &mut data[32..], false);
        assert_eq!(data[32..], plain[32..]);
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_behind_a_link_is_encrypted_too() {
        let real = folder("vault-real");
        let link = real.with_extension("link");
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(&real, &link).unwrap();
        unlock(&link).unwrap();
        let db = Connection::open(link.join("messages.db")).unwrap();
        db.execute_batch("CREATE TABLE t (x TEXT); INSERT INTO t VALUES ('rahasia');")
            .unwrap();
        drop(db);
        assert!(!contains(&real.join("messages.db"), "rahasia"));
        // And opens again.
        unlock(&link).unwrap();
        std::fs::remove_file(link).unwrap();
        std::fs::remove_dir_all(real).unwrap();
    }

    #[test]
    fn parts_of_any_size_come_back_as_written() {
        let home = folder("vault-parts");
        unlock(&home).unwrap();
        // A log takes its permissions from its database, so that has to be there.
        std::fs::write(home.join("x.db"), "").unwrap();
        let name = std::ffi::CString::new(home.join("x.db-wal").to_str().unwrap()).unwrap();
        // SAFETY: as SQLite does it, with room for one file.
        unsafe {
            let vfs = ffi::sqlite3_vfs_find(c"walrust".as_ptr());
            let mut room = vec![0u64; (*vfs).szOsFile as usize / 8 + 1];
            let file: *mut ffi::sqlite3_file = room.as_mut_ptr().cast();
            let flags = ffi::SQLITE_OPEN_WAL | ffi::SQLITE_OPEN_READWRITE | ffi::SQLITE_OPEN_CREATE;
            let mut out = 0;
            assert_eq!(
                (*vfs).xOpen.unwrap()(vfs, name.as_ptr(), file, flags, &mut out),
                OK
            );
            let mut twin: Vec<u8> = vec![];
            let mut seed = 7u64;
            let mut random = |below: usize| {
                seed = seed
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                (seed >> 33) as usize % below
            };
            for round in 0..4000 {
                // Never past the end, which SQLite does not rely on.
                let at = random(twin.len() + 1);
                let size = 1 + random(if round % 9 == 0 { 9000 } else { 40 });
                if round % 3 == 0 {
                    let part: Vec<u8> = (0..size).map(|_| random(256) as u8).collect();
                    assert_eq!(
                        write(file, part.as_ptr().cast(), size as i32, at as i64),
                        OK
                    );
                    twin.resize(twin.len().max(at + size), 0);
                    twin[at..at + size].copy_from_slice(&part);
                } else {
                    let mut part = vec![1; size];
                    let told = read(file, part.as_mut_ptr().cast(), size as i32, at as i64);
                    let there = twin.len().saturating_sub(at).min(size);
                    assert_eq!(part[..there], twin[at..at + there]);
                    assert!(part[there..].iter().all(|b| *b == 0));
                    let end = twin.len().next_multiple_of(BLOCK);
                    assert_eq!(told == OK, at + size <= end, "{at} {size} {}", twin.len());
                }
                if round % 500 == 499 {
                    twin.truncate(twin.len() / 2);
                    assert_eq!(truncate(file, twin.len() as i64), OK);
                    // The rest of the last block is not cut off.
                    let rest = twin.len().next_multiple_of(BLOCK) - twin.len();
                    let zeros = [0u8; BLOCK];
                    let at = twin.len() as i64;
                    if rest > 0 {
                        assert_eq!(write(file, zeros.as_ptr().cast(), rest as i32, at), OK);
                    }
                }
            }
            assert_eq!(close(file), OK);
        }
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn an_open_database_is_encrypted_once_and_stays_whole() {
        let home = folder("vault-old");
        let path = home.join("messages.db");
        let words = "rahasia di chat";
        {
            let db = Connection::open(&path).unwrap();
            db.execute_batch("PRAGMA journal_mode = WAL; CREATE TABLE a (b TEXT) STRICT;")
                .unwrap();
            for _ in 0..500 {
                db.execute("INSERT INTO a VALUES (?1)", [words]).unwrap();
            }
        }
        assert!(contains(&path, words));
        for _ in 0..2 {
            unlock(&home).unwrap();
            let db = Connection::open(&path).unwrap();
            db.execute_batch("PRAGMA journal_mode = WAL").unwrap();
            db.execute("INSERT INTO a VALUES (?1)", [words]).unwrap();
            assert!(!contains(&path, words) && !contains(&beside(&path, "-wal"), words));
            assert_eq!(starts_plain(&path).unwrap(), Some(false));
        }
        let db = Connection::open(&path).unwrap();
        let count: i64 = db
            .query_row("SELECT count(*) FROM a WHERE b = ?1", [words], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 502);
        drop(db);
        assert!(is_sound(&path));
        let mut left: Vec<_> = std::fs::read_dir(&home)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        left.sort();
        assert_eq!(left, ["data.key", "messages.db"]);
        // Without its key it is not replaced by an empty one.
        std::fs::remove_file(home.join(KEY_FILE)).unwrap();
        assert!(unlock(&home).is_err());
        assert!(!home.join(KEY_FILE).exists());
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn a_log_left_by_a_crash_is_read_again() {
        let home = folder("vault-crash");
        unlock(&home).unwrap();
        let path = home.join("messages.db");
        let db = Connection::open(&path).unwrap();
        db.execute_batch(
            "PRAGMA journal_mode = WAL; PRAGMA wal_autocheckpoint = 0; CREATE TABLE a (b) STRICT;"
                .replace("(b)", "(b INTEGER)")
                .as_str(),
        )
        .unwrap();
        for i in 0..300 {
            db.execute("INSERT INTO a VALUES (?1)", [i]).unwrap();
        }
        // As after a power cut: both files as they are now, without the index of the log.
        let after = folder("vault-after");
        std::fs::copy(home.join(KEY_FILE), after.join(KEY_FILE)).unwrap();
        for end in ["", "-wal"] {
            std::fs::copy(beside(&path, end), beside(&after.join("messages.db"), end)).unwrap();
        }
        unlock(&after).unwrap();
        let again = Connection::open(after.join("messages.db")).unwrap();
        let sum: i64 = again
            .query_row("SELECT sum(b) FROM a", [], |r| r.get(0))
            .unwrap();
        assert_eq!(sum, 299 * 150);
        drop((db, again));
        std::fs::remove_dir_all(&home).unwrap();
        std::fs::remove_dir_all(&after).unwrap();
    }
}
