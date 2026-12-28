# RumoMail for Android

An experimental ARM64 client for Android 12 and later. It opens a local demo
mailbox until you connect an account. Tap **Demo account → Add Gmail account**
and enter your address and a [Google app password](https://myaccount.google.com/apppasswords).
Repeating this step with the same address updates its password. Demo drafts
stay local. Actions on connected accounts change real mail.

## Using the app

- Swipe left to archive or return a conversation to Inbox. Swipe right to
  toggle read status. Tap **Undo** to reverse the change. Use **Select** for
  bulk read, archive and trash actions.
- Pull down at the top of a connected mailbox to sync. Switch between accounts
  or choose All accounts. Search cached mail with operators like
  `from:maya` or `is:unread`. In one connected account, **Search Gmail**
  retrieves up to 50 server results.
- Swipe right in a conversation to go back. **More** includes labels,
  snooze, mute, importance, spam and trash. **Select text & view links**
  shows selectable text and web destinations. Remote images stay blocked.
- Compose, reply, reply all or forward. Select message text before using
  Bold, Italic or Plain. Attach files with the Android document picker
  (25 MB per file before encoding, subject to provider limits). **Close**
  saves changes. Find saved drafts and queued sends under **Folders**.
- Under **Contacts**, mark frequent correspondents as VIPs. Select an
  individual live account and open **Account settings** to edit your name,
  signature, notification permissions, rules and quiet hours.

## Architecture and limits

[GPUI Mobile](https://github.com/itsbalamurali/gpui-mobile) renders mail,
navigation and gestures. Android supplies keyboard editing, document pickers,
notifications and a Keystore key for encrypting app passwords. This standalone
Cargo workspace pins the mobile GPUI version independently of desktop. It uses
the shared core, SQLite store, Gmail service and IMAP/SMTP backend. Only the
live service starts sync workers. Demo and live databases are separate and
app-private. Mail and attachment files are not individually encrypted.

This is a development build. Sync, snooze wakeups, notifications and scheduled
sends depend on the process running. Android may suspend or terminate it.
There is no persistent background job. The reader displays text converted
from MIME, without desktop HTML layout. Gmail API OAuth, Gmail filter and
vacation settings, desktop integrations and AI are outside this build.
Testing used local TLS mail servers and an Android 16 ARM64 emulator.
Live Gmail and physical devices remain unverified.

## Build and install

Use macOS or x86-64 Linux with the repository Rust toolchain, JDK 17 or 21,
Python 3, zip and the Android SDK command-line tools. Set `ANDROID_HOME` to
the SDK directory and put `sdkmanager` and `adb` on PATH. From the repository root run

```sh
rustup target add aarch64-linux-android
sdkmanager 'platform-tools' 'platforms;android-36' 'build-tools;36.0.0' 'ndk;28.2.13676358'
./android/build.sh
adb install -r android/target/apk/RumoMail.apk
adb shell am start -n com.rumomail.preview/.MailActivity
```

The script builds the native library and the matching Java activity, packages
the app icon, and signs and verifies a development APK. The debug key lives in
`android/target/apk`. Cleaning that directory generates a new signing identity
on the next build. Keep the key for in-place upgrades.

## Check the preview

Run `cargo test --locked --manifest-path android/Cargo.toml` on the host for
SQLite, draft, snooze, label, sync and send tests. The test servers run on loopback. On an ARM64 emulator or device, open an unread
conversation, star it, then archive it. It should leave Inbox and remain in
Starred and All mail. Reopen the app, move it back to Inbox and use Android
Back from the reader. With a hardware keyboard, Tab and Shift+Tab move focus
and Enter activates the focused control.
