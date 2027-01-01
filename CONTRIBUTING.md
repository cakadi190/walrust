# Contributing

Fork the repository, change the code, and open a pull request. Once it is approved and merged, you are a contributor. English and Indonesian are both fine. For a bigger change, open an issue first so nobody works for nothing.

## Start

You need [Rust](https://rustup.rs) 1.95 or newer and the Visual Studio C++ build tools.

```powershell
cargo run -- --demo     # made-up chats: no account, no network
cargo test
cargo clippy --all-targets -- -D warnings
cargo run --example screenshots -- shots    # clicks through the app and saves pictures
```

Work in the demo whenever you can. If you need a real account, use a spare number: unofficial clients can get an account banned.

### Your first pull request

1. Press **Fork** on [GitHub](https://github.com/bahyra26/walrust), then get your copy: `git clone https://github.com/YOUR-NAME/walrust`
2. Make a branch: `git switch -c what-it-does`
3. Change something and look at it with `cargo run -- --demo`. The first build takes a few minutes, later ones are quicker.
4. Run the three checks: `cargo fmt`, `cargo clippy --all-targets -- -D warnings` and `cargo test`.
5. Push your branch and open a pull request. Say what changes for the user, and add a screenshot if it can be seen.

Small pull requests are read sooner. If a check fails or you are stuck, open it anyway and ask. The automatic checks start once we have looked at the pull request.

## What you can help with

| What | Where to begin | Size |
|---|---|---|
| A new language | [Add a language](#add-a-language) | small |
| A colour or a chat background | [Add a colour](#add-a-colour) | small |
| Trying it on Windows 7, 8, 8.1, 10 or a 32-bit PC | Install it, then [tell us](https://github.com/bahyra26/walrust/issues/new/choose) what works and what does not | small |
| Using it with a screen reader or only the keyboard | `accessible-*` in `ui/` | small to medium |
| `whatsapp:` links that open the right chat | `src/single.rs`, `src/main.rs` | medium |
| Answering messages with buttons and lists from businesses | `src/backend/wa/business.rs`, `ui/conversation.slint` | medium |
| Echo cancellation in calls | `Line` in `src/voice.rs` | large |
| Trying the Linux port on Debian, Ubuntu and others | `make demo`, `src/linux/` | small |
| Several accounts connected at once; now it is one at a time ([#1](https://github.com/bahyra26/walrust/issues/1)) | `src/accounts.rs`, `src/backend/wa/mod.rs` | large |

For everything large, please open an issue first so that the work is not done twice.

## Add a colour

One line in `PRESETS` in [`src/look.rs`](src/look.rs):

```rust
("Lavender", 0x9b_7ede),
```

Walrust works out the shades for light and dark itself. `cargo test look` tells you whether every text on them can be read. Wallpapers are in `Theme.wall` in [`ui/theme.slint`](ui/theme.slint), and the small drawings in `assets/doodles.svg` (`python assets/render.py` turns them into a PNG).

You can also share a theme without code: copy it in Settings > Tampilan and paste it in an issue.

## Add a language

Copy `lang/en/LC_MESSAGES/walrust.po` to a folder named after the language code and translate every `msgstr`. Add it to `FILES` in [`src/lang.rs`](src/lang.rs) and to the choices in [`ui/settings.slint`](ui/settings.slint). `cargo test lang` lists what is missing.

## Where things are

The window never touches the network or the database. It sends commands to a backend on another thread and gets updates back. The demo is a second backend with made-up chats, which the tests also use. Slint draws with its software renderer, which used about 8 MB in our prototype against 135 MB with the GPU one.

| Folder | What |
|---|---|
| `ui/` | The window, in Slint. It only shows what the bridge gives it. |
| `src/ui_bridge/` | Between window and backend: `connect` clicks, `actions` what they do, `updates` what comes back |
| `src/view.rs`, `src/look.rs` | From stored data to what is shown. Pure functions, easy to test. |
| `src/backend/wa/` | Everything that talks to WhatsApp |
| `src/backend/demo.rs` | The same commands with made-up data |
| `src/store/` | SQLite: schema, migrations, search |
| `src/vault.rs` | Encrypts the databases on disk |
| `src/net.rs`, `src/unfurl.rs`, `src/map.rs` | Connections other than WhatsApp's; link previews; the map |
| `src/ai.rs`, `src/update.rs` | Translation and summaries; looking for a new version and installing it |
| `src/older.rs`, `src/plain.rs`, `scripts/build.ps1` | The program for Windows 7 to 8.1 and 32-bit PCs, and what it does without newer Windows |
| `src/sticker.rs`, `src/camera.rs`, `src/place.rs` | Stickers, photos from the camera, places |
| `src/voice.rs`, `src/chorus.rs`, `src/faces.rs`, `src/screen.rs`, `src/devices.rs` | Sound and pictures of calls, the sound of several people, showing the own screen, and the devices to choose from |
| `src/accounts.rs` | The folder of each account, and who it belongs to |
| `src/invite.rs`, `ui/stars.slint` | Asks once for stars, which open the website |
| `docs/`, `scripts/reviews.sql` | The website, and the database of its reviews. Walrust never talks to it |
| `src/linux/`, `packaging/`, `Makefile` | What Linux does in its own way, and its packages |

A new feature usually needs a `Command` and a `UiUpdate` in `src/model.rs`, both backends, and a test.

## Rules that do not bend

- No server of ours, no analytics, no crash reports. Nothing leaves the PC except to WhatsApp, to Google when the user asks for a translation, summary or transcript, to GitHub to ask for the newest version, to OpenStreetMap while the user chooses a place, and to the page of a link that the user writes, for its preview.
- Ask before the first use of camera, location or microphone.
- What is behind the password stays there: no names or words from locked chats in search, notifications or logs.
- Never log message text, phone numbers, QR codes or keys.
- No bulk or automatic messages.
- No code, icons, sounds or texts copied from WhatsApp.
- Keep it light: measure with `bench\measure.ps1` before and after adding a library.
- Change a released migration in `src/store/schema.rs` never; add a new one.

By contributing you agree that your work is published under [GPL-3.0](LICENSE).
