## 0.9.2 2027-01-01

### New
- **Reviews.** The [website](https://bahyra26.github.io/walrust/#ulasan) now shows what people think of Walrust, and you can write your own there, without an account. In Settings, under Help and about, click the stars and the website opens. Walrust itself still sends nothing.
- After three days Walrust asks you once for stars, above your chats. Close it and it never comes back.
- Settings also tell who makes Walrust: enteng.dev, together with the contributors.

### Fixed
- **Sound files are sent.** Music and recordings chosen with Audio, or dropped on a chat, vanished without a word.
- **Your message goes to the chat you see.** After a click on a call from somebody you had never written to, the old chat stayed on screen, but what you wrote next went to the caller. Now their chat opens.
- **Writing never turns into calling.** If you had opened the list for a new call and closed it again, choosing to write to somebody later could ring them.
- **Files and recordings you have not sent** are no longer lost when you open another chat, a notification or the status page, or switch accounts. Walrust asks first.
- **The microphone can be turned off from the first moment** of a call with one person, and not only once it rings.
- Letting go of one pinned message no longer takes away another one.
- Very long messages full of marks like `*` and `~` could freeze the window.
- Linux: fixes for D-Bus, through which Walrust shows notifications.

## 0.9.1 2027-01-01

With four changes by [cakadi190](https://github.com/cakadi190). Thank you!

### New
- **Business profiles.** The info page of a business shows what kind it is, its address, opening hours, e-mail and website. A button opens its catalog in WhatsApp Web or the WhatsApp app: only WhatsApp itself can show the catalog of others.
- **Read what businesses write.** Goods with their picture and price, orders, and messages with buttons no longer say "open on your phone". You see where each button leads. To choose an answer you still need your phone.
- **Are you sure?** Walrust asks before you lose files, a recording, a poll, an event or a status you have not sent, and before you remove a member or a photo, or block someone.
- **Polls are easier to make:** a field for each choice, with buttons to add and remove them.
- **Open a PDF in another app** from its menu.

### Fixed
- **The language you choose stays** after a restart, also when it is Indonesian and your computer speaks another one.
- **Pasting a picture** works with Caps Lock on, and when the text field is not active. It no longer lands behind a page that is open.
- Some stickers had black patches where they should be see-through, or did not open at all.
- Choices in the settings all look alike now.
- Linux: Walrust follows "do not disturb" of COSMIC, and opens its settings.
- Linux: on computers without a keyring the first start could fail, saying that the key file is damaged.

## 0.9.0 2026-12-30

Most of this version is the work of [cakadi190](https://github.com/cakadi190). Thank you!

### New
- **Linux packages.** A .deb for Debian and Ubuntu and an AppImage for others, right here on the release page. GitHub installs and starts the .deb on six versions of Debian and Ubuntu, but few people have used it yet.
- **Notifications show the photo of the chat**, gather several messages of one chat, and have buttons: mark as read, answer, decline.
- **Quotes and lists in messages.** `> `, `- ` and `1. ` look as they should, and a list goes on by itself while you write.
- **Edit the caption** of a photo or video you sent.
- **A missed call is a card:** click it to call back.
- **See who is typing** below the messages, with photo and name in groups.
- **Drop files onto the window** also when no chat is open, then choose the chat.
- **Show your screen** in a call with one person, and in group calls, under Linux.
- **Save a status update**, or watch it without its sound.
- **Malay and Traditional Chinese.** Both were translated by a machine: tell us what sounds odd.
- **What changed in each version**, under Settings, Help and about.
- **Updates are hard to miss.** From this version on, Walrust asks in the middle of the window when there is a newer one, and updates itself with one click. It waits until you have finished your message or your call.

### Better
- **Calls sound smoother** when the network is uneven. "Reduce echo", under Settings, Calls, turns your microphone down while the other side speaks. It is off unless you want it.
- A reaction shows at once, and goes back if it could not be sent.
- A chat begins at the first new message, also after you were away.
- Chinese characters are no longer left out in chats when the Japanese font of Windows lacks them.
- The settings are tidier, and the tray menu lists your accounts.
- Linux: Walrust tells you about a newer version, and takes a message sound of your own.

## 0.8.1 2026-12-30

Fixes for what you told us about, above all signing in.

### Fixed
- **Signing in with the QR code.** Since 0.7.2 Walrust threw its own connection away about every 48 seconds while the code was on screen, so the code changed under your camera, and linking with a number could stop halfway. Now the code only changes when WhatsApp's own time for it is up.
- **The QR code is easier to scan:** larger, with fewer and even squares.
- **One photo, not two.** Phones send HD photos and videos twice, in two qualities. Walrust now shows them as one message, with the sharper one. Doubles from before stay in the chat, because they cannot be told apart from two real photos.
- **Saving the same file again** no longer makes a second copy in Downloads.
- **Messages at the top of the window go away by themselves** after a few seconds. A call whose end never reached this PC stops ringing, and is noted down as missed.

### New
- **Who reacted?** Click the reactions below a message to see the names. Yours can be taken back there.
- **The pack of a sticker.** Click a sticker to see the name of its pack, who made it, and the others from it that you got. Add any of them to your favourites.

## 0.8.0 2026-12-29

Group calls, right on your PC. They are **experimental**: tested with made-up calls, not yet with real people. [Tell us](https://github.com/bahyra26/walrust/issues) how your first one goes.

### New
- **Voice and video calls with a group**, or with several contacts without a group: up to 32 people, you included. Walrust always asks whom to call first.
- **Answer or decline a group call on your PC.** One that you missed is noted down in its group.
- **See everybody:** up to nine people on a page, with who speaks, who is muted and who still rings. Click somebody to make them large.
- **Add people** in the middle of a call, also to one with a single person, and ring again for those who did not answer.
- **A volume for each person**, only on your PC.
- **Raise your hand**, or send an emoji.
- **Call links:** make one, join one after a question, and let people in from the waiting room.
- **Show a screen or a window** in a group video call (Windows). A clear sign with a stop button stays while you do, the windows of Walrust are left out, and notifications hide their words.
- The small window follows whoever speaks.

### Better
- **Light, also with many people:** only those you see are drawn. A video call with nine people on the page took about 60 MB and 5% of the processor on our PC, and all of it is given back when you hang up. At rest Walrust takes as little as before.

### What group calls cannot do
- A voice call cannot become a video call.
- Whoever comes late has to be called again, or needs a link.
- In some very large groups WhatsApp only lets the phone answer.
- In a call that began with one person, you do not see who speaks and cannot change how loud each one is.
- Your screen cannot be shown from Linux yet, only seen there.
- There is no echo cancellation: use headphones.

### Not tried yet
- **With a real account:** all calls, stickers with sound, the camera, creating communities and events, sending places, previews on links you send, Meta AI and saving contacts are still experimental.
- **On a real PC with Windows 7 or 8, or with Linux.** Only the automatic tests ran there or on something close to it.

## 0.7.2 2026-12-29

Several accounts, a clearer start, and Walrust's first pull request from outside. Thank you, @cakadi190!

### New
- **Several accounts, one at a time.** Change between them from your picture at the bottom left. Each has its own chats, files and settings. Only the account in use gets messages.
- **Link your phone with its number** and a short code, if scanning the QR code does not work.
- **Lock single chats.** They move to a folder behind your password, and are left out of search, starred messages and notifications.
- **Mention everyone** with `@all`, see in the chat list who mentioned you, and jump to those messages.
- **Group permissions for admins:** who may write, change the group info and add people, and who asked to join.
- **Choose the microphone, speaker and camera**, also in the middle of a call. A video call stays in sight in a small window above other apps.
- **Sound waves while you record**, with a warning if the microphone hears nothing.
- A page for your chats while they load. After linking your phone you see how many have arrived.
- React to a status with an emoji and find one by name. Photos, videos and voice in channels. Type `:smile` for an emoji. A short sound for new messages, which can be turned off.
- A first [version for Linux](https://github.com/bahyra26/walrust#linux-debian-ubuntu), to build yourself.

### Better
- A new look for signing in and for the settings.
- Finds its way back sooner after a long time offline, and says why there is no connection.
- Slide from one photo to the next, by dragging or on the touchpad.
- The groups of a community are folded under it in the chat list.
- Turn voice or video calls off on this PC only.

### Safer
- Nothing is marked as read while Walrust is locked, and the lock covers open menus too.
- Pictures made to break an app are refused before they fill the memory.
- The name, number and photo of each account are stored encrypted.

### Not tried yet
- **With a real account:** most of what is new was tested with made-up chats only. Changing accounts has been tried with real ones. Voice and video calls, stickers with sound, the camera, creating communities and events, sending places, previews on links you send, Meta AI and saving contacts are still experimental. Group calls still have to be answered on the phone.
- **On a real PC with Windows 7 or 8, or with Linux.** Only the automatic tests ran there or on something close to it. [Tell us](https://github.com/bahyra26/walrust/issues) how it goes on yours.

## 0.7.1 2026-12-27

0.7.0 was never published. This version has everything that was meant for it, and what a check of the whole app turned up.

### New
- **Video calls with one person (experimental).** Turn the camera on or off during a call, or answer a video call without it. Walrust asks before it uses the camera. Calls are end-to-end encrypted, and Walrust never records them.
- **One installer for every supported Windows.** `walrust-setup.exe` picks the right program for your PC.
- **A trial for Windows 7 SP1, 8, 8.1 and 32-bit Windows 10.** There, your own camera, films and PDF files inside the window, your location, and notifications with text are missing. Windows XP and Vista are not possible.

### Better
- **Stickers show at once.** The first picture appears right away, and a sticker starts to move once you can see it.
- Sending a sticker no longer waits for the whole sticker panel.
- Stickers with sound start silent with a crossed-out speaker. Press it, and the sound plays along with the movement.
- The PC no longer goes to sleep during a call, and the screen stays on while there is video.
- When a second person calls, the first call no longer disappears.
- The camera goes off when Walrust is locked or its window is closed, also while it is just turning on.
- Voice messages also play in editions of Windows without media features.

### Fixed
- Turning the camera off and quickly on again could fail.
- After the question about the camera, what you typed could go to the chat behind the call.
- "Save to Downloads" failed on Windows 10 1703 and 1709.

### Not tried yet
- **With a real account:** voice and video calls, stickers with sound, the camera, creating communities and events, sending places, previews on links you send, Meta AI and saving contacts. Use headphones for calls, as there is no echo cancellation. Group calls still have to be answered on the phone.
- **On a real PC with Windows 7, 8 or 10.** The automatic tests run on Windows Server 2022 and 2025, and once more with everything switched off that Windows 7 lacks. [Tell us](https://github.com/bahyra26/walrust/issues) how it goes on yours.

## 0.6.0 2026-12-27

### New
- **Peek at a chat without opening it.** Rest the pointer on a chat for its last messages, or Alt + click to scroll through all of it. Nothing is marked as read, and the sender is not told.
- **Videos and PDF files open inside Walrust.**
- Documents show their kind, pages and size, with buttons to view and save. Save photos, videos and files straight to Downloads.
- Places show a small map in the chat. If a place came without one, the map is loaded only when you press "Show map".
- Two or more photos sent together are one album.
- Profile photos of group members, larger profile photos, and a clearer info page
- An installer, for those who prefer it to the zip
- The linked device is now called "Windows" on your phone, after you sign in again.

### Better
- **Less memory:** one minute after you leave the window, memory that is no longer needed goes back to Windows. In one test with a real account it fell from 122 to 39 MB.
- Sharper photos, above all high ones
- Escape closes the info page even when nothing in it has the focus.
- Photos of communities are asked for in the right way.

### Not tried with a real account yet
Stickers with sound, the camera, creating communities and events, sending places, previews on links you send, voice calls, Meta AI and saving contacts. Windows 10 has not been tried either.

## 0.5.0 2026-12-27

**Your chats are encrypted on this PC now.** The first start converts them. Older versions cannot read them afterwards, and there is no way back without signing in again.

### New
- Link previews with picture, title and description, for links you get and links you send
- Calls page: history, missed calls, favourites, search
- Community groups: move between them from the chat header, and see all members of a group
- Starred messages of one chat or of all
- Sum up a chat between two dates and times, or only the messages you select. Write down a voice message. Both use your own Gemini API key.
- Places: a map to search and move. Events: create them.
- Photo quality (data saver, standard, HD) and automatic downloads, under Settings, Media and data
- Size of everything from 70% to 160%, also with Ctrl and + or −
- Search in Settings, and many more keyboard shortcuts
- A clear message when there is no connection, with a button to reconnect
- Photo viewer with zoom, reply, star, pin, react, forward and save

### Privacy
- Session and messages are encrypted on disk. Downloaded photos, videos and documents are not.
- Camera, location and microphone are used only after you allow them.
- Files of status updates are deleted after you leave them. View-once messages open only on your phone.
- A link you write is opened by Walrust to make its preview, so that website sees your IP address. You can turn this off under Settings, Privacy.

### Not tried with a real account yet
Previews on links you send, creating communities and events, places, camera, voice calls, stickers with sound, Meta AI and saving contacts.

## 0.4.0 2026-12-26

- Stickers: still, moving or with sound. Save the ones you like, or make your own
- Communities: see their groups, join them, create one
- Take a photo with your camera, or send a place
- Polls show who voted for what
- Drag the edge of the chat list to make it wider
- Choose a font, or use your own emoji font
- Walrust tells you about new versions and installs them if you want
- Pinned chats no longer get lost after signing in
- Names of people you have not saved, and logging out only after a confirmation

Not tried with a real account yet: stickers with sound, creating communities, the camera, sending places, voice calls, Meta AI and saving contacts.

Coming from 0.3 or older? Download this one by hand; later versions can install themselves. If Windows blocks the download, see "When the download is blocked" in the README.

## 0.3.0 2026-12-26

**Unofficial WhatsApp client for Windows. Using one can get an account restricted or banned: try it with a spare number.**

New in 0.3
- Status updates with photos, videos, text and who viewed yours
- Notifications for reactions, missed and incoming calls
- Info pages with media, documents and links; full phone numbers
- App lock (Ctrl+L), which hides the window but does not encrypt files
- Indonesian, English and Spanish

Experimental, not yet tried with a real account: voice calls, Meta AI, saving contacts to the phone. Video calls are not supported.

## 0.2.0 2026-12-26

- WhatsApp-like layout with a navigation rail, status list, emoji and sticker panel, search inside a chat, and selecting several messages
- Settings laid out as pages, with profile photo, name and about
- Ten colours or any #RRGGBB, chat backgrounds, and theme codes to share
- Translate and summarise with your own Gemini API key, stored encrypted
- Send contacts and stickers, change a group's photo and description
- Logging out also deletes the API key and the background photo
- Opening a search result no longer jumps to the newest message
- Only group admins can delete what others wrote
- A website, a contributing guide, a security policy and issue forms

## 0.1.0 2026-12-26

The first version: a native WhatsApp client for Windows that draws its own window and talks to WhatsApp directly, without a browser engine.

- Sign in by scanning a QR code
- Private and group chats, with history from your phone
- Reply, react, mention, forward, edit and delete for everyone
- Photos, videos, voice messages, stickers and documents
- Polls, groups, status updates and channels
- Pin, archive, mute, star, block and disappearing messages
- Search, drafts, emoji, typing and read receipts
- Notifications, tray icon, light and dark mode
- A demo mode with made-up chats
