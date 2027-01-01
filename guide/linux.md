# Linux

[Back to the README](../README.md)

The Linux port is new and has had far less use than the Windows version. Take the [.deb](https://github.com/bahyra26/walrust/releases/latest/download/walrust-linux-amd64.deb) or the [AppImage](https://github.com/bahyra26/walrust/releases/latest/download/walrust-linux-x86_64.AppImage), or build it yourself:

```bash
make deps       # build tools, ffmpeg and poppler (uses sudo apt)
make demo       # made-up chats, no account or network
make package    # dist/*.deb and dist/*.AppImage
sudo apt install ./dist/walrust-linux-amd64.deb
```

On Arch Linux and what is made from it (CachyOS, EndeavourOS, Manjaro), build and install a package of your own:

```bash
cd packaging/linux/arch && makepkg -si
```

Needs [Rust](https://rustup.rs) 1.95 or newer. A package starts only on systems whose C library is at least as new as that of the machine that built it, so build on the oldest release you want to support.

| Needed for | Program or service | In the .deb |
|---|---|---|
| Voice messages, video, camera, calls | `ffmpeg` with PulseAudio or PipeWire | required |
| PDF files | `poppler-utils` | required |
| Keeping the key of your chats | GNOME Keyring or KWallet | recommended |
| "Use my location" | GeoClue | recommended |
| File dialogs | xdg-desktop-portal | recommended |
| Showing your screen in a call, under Wayland | GStreamer (`gstreamer1.0-tools`, `gstreamer1.0-pipewire`) and xdg-desktop-portal | recommended |

The AppImage does not carry these: install them yourself.

What differs from Windows:

- Chats are in `~/.local/share/Walrust`, readable only by you. Their key is in your keyring. Without a keyring it is in `~/.config/walrust/master.key`, so a copy of your whole home folder can then read the chats.
- Walrust tells you when there is a newer version, but does not install it: take the newer .deb or AppImage.
- Your screen can be shown in calls with one person too. Under Wayland the desktop asks which screen or window.
- To take files dragged onto the window, Walrust runs through XWayland. `WALRUST_WAYLAND=1` keeps Wayland, without dragging files in.
- For another sound for new messages, put your own file in `~/.local/share/Walrust`, named `notification.ogg`, `.mp3`, `.m4a` or `.wav`.
- A call rings until it is answered. For another ringtone, name your file `ringtone.ogg`, `.mp3`, `.m4a` or `.wav`.
- Video calls use [OpenH264](https://github.com/cisco/openh264), compiled from source. Cisco's patent licence covers only the binaries Cisco ships, which matters if you hand packages to others.
- The tray icon on GNOME needs the AppIndicator extension, which Ubuntu has turned on.
- On COSMIC the tray icon needs the status area applet in the panel. Do not disturb is followed; the button for notification settings opens COSMIC Settings, where you choose the page. File dialogs and screen sharing need `xdg-desktop-portal-cosmic`. Walrust has not been tried on COSMIC yet.

## Check a download

Each file of a release has its SHA-256 beside it. With both in one folder:

```sh
sha256sum --check walrust-linux-amd64.deb.sha256
```
