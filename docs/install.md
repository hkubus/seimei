# Install

Install seimei from a signed release, or build it from source, then run `seimei setup`. Setup writes the config, sets the password and installs the user service.

## Requirements

seimei needs Linux on x86_64 and at least one logged-in agent CLI (Claude Code, Antigravity CLI, Codex, Mistral Vibe, or dsh). The phone needs HTTPS in front of seimei.

- At least one supported agent CLI is installed and logged in as the user seimei runs as: Claude Code, `agy`, Codex, Mistral Vibe, or `dsh`. seimei drives those tools with their own logins and settings, so it needs no API key.
- HTTPS in front of seimei lets the phone reach it. [reach.md](reach.md) has recipes for Tailscale and a Cloudflare tunnel. Without it, seimei works only in the server's own browser.
- The Android app needs Android 11 or later, and the watch app needs Wear OS 4 or later. The iPhone app needs iOS 17 or later, a paid Apple Developer Program membership and a Mac with Xcode 16 or later to build it. Without the app, an iPhone uses the web page, added to the Home Screen for notifications.
- The desktop app runs on Linux, macOS 11 or later and Windows 10 or later. A build needs Rust 1.92 or later and the packages in [The desktop app](#the-desktop-app).
- Each plugin needs its own programs, such as a supported window manager, playerctl, or the browser extension. See [plugins.md](plugins.md).
- A build from source needs Rust 1.86 or later (edition 2024) and a C compiler. openssl is vendored.
- seimei runs as a systemd or OpenRC user service. Without either, start `seimei serve` at login yourself.

## From a release

A release ships the signed static binary `seimei-x86_64-linux`, along with `seimei.apk`, `seimei-wear.apk`, and `seimei.xpi`. Check the server binary's signature, put it on your PATH, and run `seimei setup`.

1. Download `seimei-x86_64-linux` and `seimei-x86_64-linux.minisig` from the [releases page](https://github.com/hisamiii/seimei/releases/latest).
2. Check the signature with `minisign -V -p minisign.pub -m seimei-x86_64-linux`. The key is `contrib/minisign.pub` in this repo.
3. Put the binary where it stays, for example `~/.local/bin/seimei`, and make it executable.
4. Run `seimei setup`. It detects installed agent harnesses and asks how the phone reaches the server, your plan, the terminal, and the plugins. Then it writes `~/.config/seimei/config.toml`, sets the password, writes the user service, and offers to start it.
5. Open the address setup prints and log in. From Settings in the drawer, add a passkey, pair the phone app and turn on notifications. `seimei pair` prints the pairing code.

Running `seimei setup` again leaves what is there alone.

`seimei update` installs a newer release over the binary and keeps the old one as `seimei.old`. It checks the minisign signature first. A running server restarts on the new binary once no turn runs. `seimei update --check` only says whether there is a newer release.

## From source

Build the `seimei` package and run setup from the build.

```
cargo build --release -p seimei
target/release/seimei setup
```

A build from source does not update itself. Pull and build again.

## The Android app

The [releases page](https://github.com/hisamiii/seimei/releases/latest) ships `seimei.apk` for Android, `seimei-wear.apk` for Wear OS 4 or later, and `seimei.xpi` for the Firefox browser plugin. On first run the phone and watch apps ask for seimei's address, and `seimei pair` gives the code to pair them.

The foss build gets notifications through a UnifiedPush distributor, such as ntfy, when the phone has one. Otherwise it keeps a background connection to seimei.

### Your own build with Firebase (FCM)

FCM delivers through Google Play services, with no distributor app and no background connection. The server can push only to an FCM build made for its own Firebase project, so you build that app yourself.

1. In the Firebase console, make a project and add an Android app with the package name `com.hisamiowo.seimei`. Save its `google-services.json` as `~/.local/share/seimei/firebase/google-services.json`.
2. In the project's settings, under Service accounts, generate a private key. Save it as `~/.local/share/seimei/firebase/service-account.json` and `chmod 600` it. seimei sends with this key, and seimei always denies Claude Code sessions `firebase/`, whatever `deny_paths` holds.
3. Install JDK 21, `git`, `meson`, `ninja`, and the Android SDK, and point `ANDROID_HOME` at the SDK. The command-line tools are enough; Gradle installs the NDK and CMake for the echo canceller.
4. Run `android/publish.sh minor`. With the Firebase config in place it builds the fcm flavor and puts the APK where Settings' Phone app offers it.
5. Restart seimei so it picks up the service account.

`publish.sh` signs the APK with a key it makes once in `~/.local/share/seimei/signing/`. Back that folder up, because updates install only over the same key. The release APK has another key, so uninstall it from the phone before your build installs.

## The iPhone app

There is no App Store build: you build the iPhone app on a Mac with Xcode 16 or later and install it from Xcode. Push notifications need a paid Apple Developer Program membership, while the app and its Dynamic Island Live Activity also sign with a free personal Apple ID when you clear `SEIMEI_ENTITLEMENTS` in `ios/Local.xcconfig`.

1. Install XcodeGen with `brew install xcodegen`.
2. Make `ios/Local.xcconfig` with your team id and a bundle id of your own. The team id is under Membership in your Apple Developer account, and git ignores this file. Add `SEIMEI_ENTITLEMENTS =` if you sign with a free personal Apple ID without push notifications.

   ```
   DEVELOPMENT_TEAM = ABCDE12345
   SEIMEI_BUNDLE_ID = org.example.seimei
   ```

3. Run `cd ios && xcodegen`, open `Seimei.xcodeproj`, pick your iPhone and press Run. Xcode signs the app and turns on push and time-sensitive notifications for the bundle id.
4. Give seimei an APNs key for that bundle id, as [Notification keys](config.md#notification-keys) says. seimei reads it at the next push, with no restart.
5. On the iPhone, open seimei, type the server's address and the code that `seimei pair` prints, and tap Pair. Allow notifications when it asks.

The app shows seimei's web page, logged in with its own session. It keeps its key in the iPhone's Secure Enclave and its session token in memory only. With Unlock with Face ID on, the key signs each login only after Face ID: when the app opens, and when it comes back after 5 minutes in the background.

Allow, Deny and Reply on a notification open the app. While it is locked, the answer waits for that login and then goes to seimei.

A build that Xcode runs gets its notifications through Apple's sandbox, and a build exported for the App Store or Ad Hoc through production. The app tells seimei which one when it registers.

## The desktop app

The desktop app pairs a Linux, macOS or Windows computer with seimei. It shows seimei's web page in its own window, and lets the agent see the screen and use the mouse, keyboard, windows and clipboard of that computer through the `computer` plugin. Enable `computer` in `[plugins] enabled` on the server, see [plugins.md](plugins.md#other-computers).

### Build

The app is a Tauri 2 crate in `desktop/src-tauri`, with its own workspace and lock file.

```
cd desktop/src-tauri
cargo install tauri-cli --version "^2" --locked
cargo tauri build
```

`cargo tauri build` makes the installers in `desktop/src-tauri/target/release/bundle/`: a .deb, .rpm and AppImage on Linux, a .app and .dmg on macOS, an .msi and setup .exe on Windows. `cargo build --release` makes only the program, `target/release/seimei-desktop`, with the pairing page built in.

On Debian or Ubuntu, the build needs these packages:

```
sudo apt install build-essential pkg-config libwebkit2gtk-4.1-dev libayatana-appindicator3-dev librsvg2-dev libxdo-dev libdbus-1-dev libpipewire-0.3-dev libwayland-dev libegl-dev libgbm-dev libxcb1-dev libclang-dev
```

macOS needs the Xcode command line tools. Windows needs the MSVC build tools and the WebView2 runtime, which Windows 11 has.

### Pair

1. Run `seimei pair` on the server, or press Pair a phone in the web page's settings. Either gives a code that works for 5 minutes.
2. Start the app. Type seimei's address, the code and a name for this computer, then press Pair. The address is https, or http for the server's own computer only.
3. The window shows seimei's page, logged in as this computer. Closing the window hides it to the tray and lets notifications through.

The app keeps its device key in `device.pem` (mode 0600 on macOS and Linux) and the pairing in `seimei.json`, in its data folder: `~/.local/share/com.hisamiowo.seimei.desktop/` on Linux, `~/Library/Application Support/com.hisamiowo.seimei.desktop/` on macOS, `%LOCALAPPDATA%\com.hisamiowo.seimei.desktop\` on Windows, which does not roam with the profile. It logs in with the key, and a login lasts 12 hours.

### The tray

The tray menu holds the app's switches. The app keeps them whatever the server asks.

- **Open seimei** shows the window.
- **Allow control** lets the agent see and use this computer. It is on by default.
- **Allow commands** lets the agent run shell commands, each after your OK on a card. It is off until you turn it on.
- **Start at login** starts the app hidden in the tray when you log in.
- **Stop the agent** ends the dispatcher's turn, ends what the agent is doing on this computer and blocks input on every computer for a minute. A shikigami's turn goes on, but its input tools on the computers fail for that minute. The stop key Ctrl+Alt+Shift+Esc does the same where the desktop lets the app have it.
- **Unpair** removes this computer from seimei and deletes its key.
- **Quit** ends the app.

The first line of the tray menu says when the agent used this computer in the last 10 seconds, and so does the tray's tooltip on macOS and Windows. Turning Allow control or Allow commands off also ends what the agent is doing that the switch no longer allows, such as a running command.

### Permissions

Each OS asks for its own permissions before the agent can see or use the screen.

- **macOS:** allow seimei in System Settings > Privacy & Security > Screen Recording and > Accessibility, then start the app again. Until Screen Recording is allowed, a screenshot fails with that advice, and the first one asks macOS to show its prompt.
- **Windows:** input does not reach the windows of programs that run as administrator.
- **Linux:** X11 works. On Wayland, capture depends on the compositor and its screenshot portal, input reaches only apps that run on XWayland, and the stop key works only while an XWayland window has focus. GNOME shows the tray only with an AppIndicator extension.

## Remove

Stop and disable the service, then delete the binary, `~/.config/seimei/`, `~/.local/share/seimei/` and the service file setup wrote. Your agent CLIs keep their own sessions and transcripts untouched.

- systemd: `systemctl --user disable --now seimei`. The service file is `~/.config/systemd/user/seimei.service`.
- OpenRC: `rc-update --user del seimei default`, then `rc-service --user seimei stop`. The service file is `~/.config/rc/init.d/seimei`.
