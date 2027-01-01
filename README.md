<p align="center"><img src="assets/logo.png" width="112" alt="Walrust logo: a cartoon walrus"></p>
<h1 align="center">Walrust</h1>
<p align="center">A small, native WhatsApp client for Windows and Linux, written in Rust.</p>
<p align="center"><b>English</b> · <a href="README.id.md">Bahasa Indonesia</a></p>
<p align="center"><a href="https://github.com/bahyra26/walrust/releases/latest">Download</a> · <a href="https://bahyra26.github.io/walrust/">Website</a> · <a href="https://bahyra26.github.io/walrust/#ulasan">Reviews</a> · <a href="CONTRIBUTING.md">Contributing</a> · <a href="SECURITY.md">Security</a></p>

WhatsApp Desktop runs a website inside a browser engine. Walrust draws its own window and talks to WhatsApp directly, so it needs a fraction of the memory.

> **Unofficial.** Walrust is not made by, or affiliated with, WhatsApp or Meta. Using an unofficial client can get an account restricted or banned. Try it with a spare number.

![Walrust in light mode, showing made-up chats](docs/light.png)

## Download

| Your PC | File |
|---|---|
| **Windows, not sure which** | **[walrust-setup.exe](https://github.com/bahyra26/walrust/releases/latest/download/walrust-setup.exe)** picks the right program, and needs no administrator |
| Windows 10 and 11, without installing | [walrust-windows-x64.zip](https://github.com/bahyra26/walrust/releases/latest/download/walrust-windows-x64.zip) |
| Windows 7, 8 and 32-bit, as a trial | [walrust-windows7-x86.zip](https://github.com/bahyra26/walrust/releases/latest/download/walrust-windows7-x86.zip) |
| Debian 13, Ubuntu and their derivatives | [.deb or AppImage](#linux-debian-ubuntu) |

Then open Walrust and link your phone, with the QR code or with a short code for your number.

**Windows warns about an unknown program?** Walrust has no paid signature yet. Choose **More info**, then **Run anyway**, and leave your antivirus on. [What to do step by step](guide/windows.md#when-the-download-is-blocked), or [watch it in one minute](https://bahyra26.github.io/walrust/#blokir).

## Memory

| The same real account, idle on Windows 11 | Private memory | Processes |
|---|---:|---:|
| **Walrust** (a test build of 0.6) | **38 MB** | 1 |
| WhatsApp Desktop | 500 MB | 9 |

It takes more while you use it, and gives most of that back a minute after you leave the window. [How this was measured, and how Walrust compares with ZapFast](guide/memory.md).

## What it can do

[The whole list](guide/features.md), and in short:

**Chats.** Reply, react, mention, forward, edit and delete. Photos, videos, voice messages, documents, contacts, places, polls and events. Business profiles, and their goods and orders in the chat. Search in all messages, drafts, pinned and disappearing messages. Peek at a chat without the sender knowing.

**Groups and communities.** Create them, manage people, admins, permissions and invite links. Mention everyone with `@all`.

**Calls** *(experimental)*. Voice and video, with one person or a group of up to 32. Add people during a call, set a volume for each, raise your hand, react, and join or make call links. On Windows, show your screen in a group video call.

**Photos and stickers.** Open photos, videos and PDF files inside Walrust. Make your own stickers from a photo, GIF or video.

**Status and channels.** View, answer, react and post. Follow and read channels.

**Your look.** Light and dark, ten colours or your own, chat backgrounds, fonts, and any size from 80% to 150%. In Indonesian, English and Spanish, and machine-translated into Malay and Traditional Chinese.

**Safety.** Your messages are encrypted on disk. Lock the app or single chats with a password. Change between several accounts.

**With your own Google Gemini key.** Translate a message, write down a voice message, or sum up a chat.

![A group video call with made-up people](docs/calls.png)

### Good to know

- **Used with a real account:** signing in, messages and history. Most of the rest was tested with made-up chats and calls only.
- **Still experimental:** all calls (use headphones, there is no echo cancellation), stickers with sound, the camera, creating communities and events, sending places, previews on links you send, Meta AI, and saving contacts to your phone.
- **Not there yet:** several accounts connected at the same time, live locations, separate chat windows, `whatsapp:` links, catalogs inside Walrust, and answering messages with buttons from businesses.
- **Only on your phone:** photos, videos and voice messages that can be viewed once.

Something odd, or something missing? [Tell us](https://github.com/bahyra26/walrust/issues/new/choose), in English or Indonesian.

## Privacy

- Your PC talks straight to WhatsApp. There is no Walrust server, account, analytics or crash report.
- Messages and your session are encrypted on your PC. Downloaded photos, videos and documents are not, so that other programs can open them.
- Microphone, camera, location and screen are used only after you say so. Calls are end-to-end encrypted and never recorded.
- Nothing goes to Google unless you add your own Gemini key and press the button.
- Once a day Walrust asks GitHub for a new version. You can turn that off.
- Reviews are written on the website, in your browser. Walrust sends nothing for them.

[Everything in detail](guide/privacy.md): what is stored where, and who sees your IP address.

## Linux (Debian, Ubuntu)

Take [walrust-linux-amd64.deb](https://github.com/bahyra26/walrust/releases/latest/download/walrust-linux-amd64.deb), then:

```bash
sudo apt install ./walrust-linux-amd64.deb
```

For other distributions there is an [AppImage](https://github.com/bahyra26/walrust/releases/latest/download/walrust-linux-x86_64.AppImage). The port was made and tried on Ubuntu 26.10. Every build is installed and started on Debian 12 and 13 and on Ubuntu 22.04, 24.04, 26.04 and 26.10; derivatives are not tried.

Or build it yourself:

```bash
make deps       # build tools, ffmpeg and poppler (uses sudo apt)
make package    # dist/*.deb and dist/*.AppImage
sudo apt install ./dist/walrust-linux-amd64.deb
```

Needs [Rust](https://rustup.rs) 1.95 or newer. The port is new: [what it needs and what is different](guide/linux.md).

## Build and take part

```powershell
cargo run -- --demo                             # made-up chats, no account or network
cargo build --release --locked --bin walrust    # needs the Visual Studio C++ build tools
```

Walrust is open, and anybody can join in: fork it, change something, look at it with `--demo`, and open a pull request. Once it is merged, you are a contributor. [CONTRIBUTING.md](CONTRIBUTING.md) shows each step, and what you could begin with.

It stands on [whatsapp-rust](https://crates.io/crates/whatsapp-rust) for the protocol, [Slint](https://slint.dev) for the window, and SQLite for the messages.

| Contributor | What |
|---|---|
| [bahyra26](https://github.com/bahyra26) | Started Walrust and looks after it |
| [cakadi190](https://github.com/cakadi190) | The Linux port and its packages, several accounts, a new look for sign-in and settings, and security fixes ([#2](https://github.com/bahyra26/walrust/pull/2)). Notifications with photos and buttons, lists in messages, and two more languages ([#3](https://github.com/bahyra26/walrust/pull/3)) |

Is your pull request merged? Then add yourself here.

## Licence

[GPL-3.0](LICENSE). The licences of all included libraries come with each download in `THIRD-PARTY-LICENSES.txt`. WhatsApp is a trademark of its owner, used here only to say what Walrust connects to.
