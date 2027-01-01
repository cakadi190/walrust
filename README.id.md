<p align="center"><img src="assets/logo.png" width="112" alt="Logo Walrust: kartun walrus"></p>
<h1 align="center">Walrust</h1>
<p align="center">Aplikasi WhatsApp yang kecil dan ringan untuk Windows dan Linux, ditulis dengan Rust.</p>
<p align="center"><a href="README.md">English</a> · <b>Bahasa Indonesia</b></p>
<p align="center"><a href="https://github.com/bahyra26/walrust/releases/latest">Unduh</a> · <a href="https://bahyra26.github.io/walrust/">Website</a> · <a href="https://bahyra26.github.io/walrust/#ulasan">Ulasan</a> · <a href="CONTRIBUTING.md">Ikut membangun</a> · <a href="SECURITY.md">Keamanan</a></p>

WhatsApp Desktop menjalankan sebuah website di dalam mesin browser. Walrust menggambar jendelanya sendiri dan bicara langsung dengan WhatsApp, jadi memorinya jauh lebih hemat.

> **Tidak resmi.** Walrust bukan buatan WhatsApp atau Meta, dan tidak terkait dengan mereka. Memakai aplikasi tidak resmi bisa membuat akun dibatasi atau diblokir. Coba dulu dengan nomor cadangan.

![Walrust dalam tema terang, dengan chat contoh](docs/light.png)

## Unduh

| PC kamu | File |
|---|---|
| **Windows, tidak yakin yang mana** | **[walrust-setup.exe](https://github.com/bahyra26/walrust/releases/latest/download/walrust-setup.exe)** memilih program yang cocok, dan tidak butuh admin |
| Windows 10 dan 11, tanpa dipasang | [walrust-windows-x64.zip](https://github.com/bahyra26/walrust/releases/latest/download/walrust-windows-x64.zip) |
| Windows 7, 8, dan 32-bit, masih percobaan | [walrust-windows7-x86.zip](https://github.com/bahyra26/walrust/releases/latest/download/walrust-windows7-x86.zip) |
| Debian 13, Ubuntu, dan turunannya | [.deb atau AppImage](#linux-debian-ubuntu) |

Setelah itu buka Walrust dan tautkan HP kamu, dengan kode QR atau dengan kode pendek untuk nomormu.

**Windows memperingatkan soal program tak dikenal?** Walrust belum punya tanda tangan berbayar. Pilih **More info**, lalu **Run anyway**, dan biarkan antivirusmu menyala. [Langkah lengkapnya](guide/windows.md#when-the-download-is-blocked) (bahasa Inggris), atau [tonton caranya satu menit](https://bahyra26.github.io/walrust/#blokir).

## Memori

| Akun asli yang sama, dibiarkan terbuka di Windows 11 | Memori | Proses |
|---|---:|---:|
| **Walrust** (versi uji 0.6) | **38 MB** | 1 |
| WhatsApp Desktop | 500 MB | 9 |

Saat dipakai memorinya naik, lalu sebagian besar dikembalikan semenit setelah jendelanya kamu tinggalkan. [Cara mengukurnya, dan perbandingan dengan ZapFast](guide/memory.md) (bahasa Inggris).

## Yang bisa dilakukan

[Daftar lengkapnya](guide/features.md) (bahasa Inggris). Singkatnya:

**Chat.** Balas, beri reaksi, sebut nama, teruskan, edit, dan hapus. Foto, video, pesan suara, dokumen, kontak, lokasi, polling, dan acara. Profil akun bisnis, serta produk dan pesanan di dalam chat. Cari di semua pesan, draf, pesan yang disematkan dan yang hilang sendiri. Intip chat tanpa ketahuan pengirimnya.

**Grup dan komunitas.** Buat, atur anggota, admin, izin, dan link undangan. Panggil semua orang dengan `@semua`.

**Telepon** *(masih percobaan)*. Suara dan video, dengan satu orang atau grup sampai 32 orang. Tambah orang di tengah telepon, atur volume tiap orang, angkat tangan, beri reaksi, dan buat atau buka link panggilan. Di Windows, layarmu bisa dibagikan di video call grup.

**Foto dan stiker.** Buka foto, video, dan PDF di dalam Walrust. Buat stiker sendiri dari foto, GIF, atau video.

**Status dan channel.** Lihat, balas, beri reaksi, dan posting. Ikuti dan baca channel.

**Tampilan.** Terang dan gelap, sepuluh warna atau warnamu sendiri, latar chat, jenis huruf, dan ukuran 80% sampai 150%. Dalam bahasa Indonesia, Inggris, dan Spanyol, serta terjemahan mesin ke bahasa Melayu dan Mandarin Tradisional.

**Keamanan.** Pesanmu terenkripsi di disk. Kunci aplikasi atau chat tertentu dengan kata sandi. Pindah di antara beberapa akun.

**Dengan kunci Google Gemini milikmu.** Terjemahkan pesan, ubah pesan suara jadi tulisan, atau rangkum chat.

![Video call grup dengan orang contoh](docs/calls.png)

### Perlu diketahui

- **Sudah dipakai dengan akun sungguhan:** masuk, pesan, dan riwayat. Sebagian besar yang lain baru diuji dengan chat dan panggilan contoh.
- **Masih percobaan:** semua telepon (pakai headphone, belum ada peredam gema), stiker bersuara, kamera, buat komunitas dan acara, kirim lokasi, preview di link yang kamu kirim, Meta AI, dan simpan kontak ke HP.
- **Belum ada:** beberapa akun yang tersambung bersamaan, lokasi langsung, jendela chat terpisah, link `whatsapp:`, katalog di dalam Walrust, dan menjawab pesan bertombol dari bisnis.
- **Hanya di HP:** foto, video, dan pesan suara sekali lihat.

Ada yang aneh atau kurang? [Kabari kami](https://github.com/bahyra26/walrust/issues/new/choose), boleh dalam bahasa Indonesia.

## Privasi

- PC kamu bicara langsung dengan WhatsApp. Tidak ada server, akun, pelacakan, atau laporan kerusakan Walrust.
- Pesan dan sesi masukmu terenkripsi di PC. Foto, video, dan dokumen yang diunduh tidak, supaya bisa dibuka program lain.
- Mikrofon, kamera, lokasi, dan layar baru dipakai setelah kamu izinkan. Telepon terenkripsi end-to-end dan tidak pernah direkam.
- Tidak ada yang dikirim ke Google, kecuali kamu memasang kunci Gemini sendiri dan menekan tombolnya.
- Sekali sehari Walrust menanyakan versi baru ke GitHub. Ini bisa dimatikan.
- Ulasan ditulis di website, lewat browser kamu. Walrust sendiri tidak mengirim apa pun untuk itu.

[Rincian lengkapnya](guide/privacy.md) (bahasa Inggris): apa yang disimpan di mana, dan siapa yang melihat alamat IP kamu.

## Linux (Debian, Ubuntu)

Unduh [walrust-linux-amd64.deb](https://github.com/bahyra26/walrust/releases/latest/download/walrust-linux-amd64.deb), lalu:

```bash
sudo apt install ./walrust-linux-amd64.deb
```

Untuk distribusi lain ada [AppImage](https://github.com/bahyra26/walrust/releases/latest/download/walrust-linux-x86_64.AppImage). Versi ini dikerjakan dan dicoba di Ubuntu 26.10. Tiap build dipasang dan dibuka di Debian 12 dan 13 serta Ubuntu 22.04, 24.04, 26.04, dan 26.10; turunannya belum dicoba.

Atau bangun sendiri:

```bash
make deps       # alat build, ffmpeg, dan poppler (memakai sudo apt)
make package    # dist/*.deb dan dist/*.AppImage
sudo apt install ./dist/walrust-linux-amd64.deb
```

Butuh [Rust](https://rustup.rs) 1.95 atau lebih baru. Versi Linux masih baru: [yang dibutuhkan dan yang berbeda](guide/linux.md) (bahasa Inggris).

## Bangun sendiri dan ikut serta

```powershell
cargo run -- --demo                             # chat contoh, tanpa akun atau internet
cargo build --release --locked --bin walrust    # butuh Visual Studio C++ build tools
```

Walrust terbuka, dan siapa saja boleh ikut: fork, ubah sesuatu, lihat hasilnya dengan `--demo`, lalu buka pull request. Begitu digabungkan, kamu jadi kontributor. [CONTRIBUTING.md](CONTRIBUTING.md) menjelaskan tiap langkah dan ide untuk memulai.

Walrust dibangun di atas [whatsapp-rust](https://crates.io/crates/whatsapp-rust) untuk protokolnya, [Slint](https://slint.dev) untuk jendelanya, dan SQLite untuk pesannya.

| Kontributor | Apa |
|---|---|
| [bahyra26](https://github.com/bahyra26) | Memulai dan merawat Walrust |
| [cakadi190](https://github.com/cakadi190) | Versi Linux dan paketnya, beberapa akun, tampilan baru untuk masuk dan pengaturan, dan perbaikan keamanan ([#2](https://github.com/bahyra26/walrust/pull/2)). Notifikasi berfoto dan bertombol, daftar di pesan, dan dua bahasa lagi ([#3](https://github.com/bahyra26/walrust/pull/3)) |

Pull request-mu sudah digabungkan? Tambahkan namamu di sini.

## Lisensi

[GPL-3.0](LICENSE). Lisensi semua pustaka yang dipakai ikut di setiap unduhan, di `THIRD-PARTY-LICENSES.txt`. WhatsApp adalah merek milik pemiliknya, disebut di sini hanya untuk menjelaskan ke mana Walrust terhubung.
