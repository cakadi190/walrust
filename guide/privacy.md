# Privacy in detail

[Back to the README](../README.md)

- Walrust connects from your PC straight to WhatsApp. There is no Walrust server, account, analytics or crash reporting.
- Your session, messages and files are kept in `%LOCALAPPDATA%\Walrust`. The databases with your **session and messages are encrypted** (XTS-AES-256) with a key that Windows seals for your account. A copied file or another Windows account cannot read them. Programs that run as you can still ask Windows for the key.
- **Downloaded photos, videos and documents are not encrypted**, so that other programs can open them.
- Notifications show the profile photo of the chat. Windows reads it from a file in the same folder, which goes when the notification does. Behind a password there is no photo.
- The app lock hides the window behind a password, and locked chats in the same way. It does not add encryption.
- **Calls are end-to-end encrypted**, sound and picture alike, by the same library that encrypts the messages. Walrust never records them, and the camera goes off as soon as you turn it off, hang up or close the window. Your screen is shown to nobody until you chose it, and no longer once you stop, close the window or lock Walrust.
- Files of status updates are deleted when you leave the update, close Walrust, or the update ends.
- Logging out deletes the session, messages, downloaded files and API key.
- **Translate, summarise and transcribe send content to Google**, only when you press them: that message, that voice message, or the messages you chose to sum up. Senders become P1, P2 and so on, but names and numbers written inside messages stay. On the free tier Google may use the text to improve its products. Without an API key nothing is ever sent.
- The API key is stored with Windows' own encryption for your account.
- Once a day Walrust asks GitHub for the newest version. GitHub sees your IP address, as with any website, and nothing else about you. You can turn this off under Settings, About.
- **Reviews are on the website, not in Walrust.** The stars in Walrust only open your browser. The website keeps the name, stars and words you send in a database at [Supabase](https://supabase.com/privacy), and everybody can read them. So that nobody floods it, your IP address is kept as a hash and deleted after a day. Your browser remembers a random number, with which you can change or delete your review. Whoever opens the website connects to Supabase, which sees their IP address. [`scripts/reviews.sql`](../scripts/reviews.sql) shows all of it.
- After three days Walrust asks you once for stars, above your chats. Nothing is sent for that either.
- Stickers you save are also saved in WhatsApp on your phone, as in the official app.
- The camera is on only while its page is open, without the microphone. A photo is a temporary file until you send it, and is deleted when Walrust closes.
- Camera, location and microphone are asked for before their first use, and can be turned off under Settings, Privacy.
- Your location is asked from Windows only when you press the button, and sent only when you press send. The map comes from OpenStreetMap, which sees your IP address and the part of the map you look at: while that page is open, and once for the small map that goes with the message. A place that others send shows the map that came with it. If there is none, Walrust asks OpenStreetMap only when you press **Show map**.
- **Peeking at a chat** (Alt + click, or resting the pointer on it) reads only what is already on your PC. Nothing is marked as read until you open the chat or say so.
- **Links you write are opened by Walrust** to get their title and picture, so that website sees your IP address. No cookies are sent. You can turn this off under Settings, Privacy. Links others send are never opened by themselves: their preview comes with the message.
- Photos are made smaller before sending, which also removes the location stored in them. Documents are sent unchanged.
