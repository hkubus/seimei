# Install

Install seimei from a signed release, or build it from source, then run `seimei setup`. Setup writes the config, sets the password and installs the user service.

## Requirements

seimei needs Linux on x86_64 and at least one logged-in agent CLI (Claude Code, Antigravity CLI, Codex, Mistral Vibe, or dsh). The phone needs HTTPS in front of seimei.

- At least one supported agent CLI is installed and logged in as the user seimei runs as: Claude Code, `agy`, Codex, Mistral Vibe, or `dsh`. seimei drives those tools with their own logins and settings, so it needs no API key.
- HTTPS in front of seimei lets the phone reach it. [reach.md](reach.md) has recipes for Tailscale and a Cloudflare tunnel. Without it, seimei works only in the server's own browser.
- The Android app needs Android 11 or later, and the watch app needs Wear OS 4 or later. The iPhone app needs iOS 17 or later, a paid Apple Developer Program membership and a Mac with Xcode 16 or later to build it. Without the app, an iPhone uses the web page, added to the Home Screen for notifications.
- The desktop app runs on Linux, macOS 11 or later and Windows 10 or later. A build needs Rust 1.95 or later and the packages in [The desktop app](#the-desktop-app).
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

The desktop app is a native client for seimei, built with GPUI. It shows the same chat, agents, tasks and settings as the web page, and logs in with the server's address and your password, like a browser. It does not pair as a device and gives the agent no access to the computer it runs on.

### Build

The app is the `seimei-gpui` crate in `desktop/`, a Rust workspace of its own with its own lock file.

```
cd desktop
cargo build --release -p seimei-gpui
```

The binary is `desktop/target/release/seimei-gpui`. On Debian or Ubuntu, the build needs these packages:

```
sudo apt install build-essential pkg-config libwayland-dev libegl-dev libgbm-dev libxcb1-dev libxcb-xkb-dev libfontconfig1-dev libxkbcommon-dev libxkbcommon-x11-dev libvulkan-dev libclang-dev libasound2-dev
```

macOS needs the Xcode command line tools. Windows needs the MSVC build tools.

### Use

Start the app, type seimei's address and your password, and press Log in. `--server` and `--password-stdin` (or `SEIMEI_PASSWORD`) skip the form, and `--hidden` starts it in the tray.

The tray menu holds **Open seimei**, **Start at login** and **Quit**. Closing the window hides the app to the tray; a second launch shows the running window instead of starting another instance. The settings sheet has the same **Start at login** switch, and its Paired devices sheet lists the paired phones, where a new phone gets its code from **Pair device**.

## Remove

Stop and disable the service, then delete the binary, `~/.config/seimei/`, `~/.local/share/seimei/` and the service file setup wrote. Your agent CLIs keep their own sessions and transcripts untouched.

- systemd: `systemctl --user disable --now seimei`. The service file is `~/.config/systemd/user/seimei.service`.
- OpenRC: `rc-update --user del seimei default`, then `rc-service --user seimei stop`. The service file is `~/.config/rc/init.d/seimei`.
