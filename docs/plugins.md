# Plugins

A plugin is an optional group of tools on top of seimei's core, and none is on by default. Each one is a single MCP server named after it, so its tools are `mcp__<name>__<tool>`.

Turn plugins on in config.toml:

```toml
[plugins]
enabled = ["desktop", "music", "mytool"]
```

- **seimei**, the dispatcher, gets every enabled plugin.
- **A shikigami** gets the ones its summon grants, as in `tools: ["desktop"]`. The same cards and rules apply.
- Each plugin brings a **prompt section** that rides along with its tools, and its own **approval cards**.
- The server is built fresh for every session that gets it, so a card names the right session. The backend behind it, such as a desktop connection or a connector socket, is shared.

## Built in

seimei has twelve built-in plugins: desktop, browser, computer, music, queue, watch, homeassistant, proxmox, pbs, uptimekuma, t3code and peers. Each one needs some programs on the server, on the computers it drives, or a service it reaches.

| plugin | what | needs |
|---|---|---|
| `desktop` | windows, workspaces, screenshots, typing, pointer, AT-SPI | a supported window manager, see below |
| `browser` | tabs, page text and elements, acting on pages | the seimei extension in Firefox or Chromium |
| `computer` | other computers: screen, mouse, keyboard, windows, clipboard, commands | the seimei desktop app, paired, on each one |
| `music` | Quod Libet and MPRIS players | the Quod Libet bridge for tags and playlists |
| `queue` | GPU turns: one command holds the GPU at a time | claude-queue installed, with its shim and command prefix |
| `watch` | the Wear OS watch: screen, taps, elements, apps, media, volume | adb, the watch app's adb relay and its accessibility service |
| `homeassistant` | the house's devices and sensors | a Home Assistant server and a long-lived access token |
| `proxmox` | the host's VMs and containers | a Proxmox VE server and an API token |
| `pbs` | the backups and their datastores | a Proxmox Backup Server and an API token |
| `uptimekuma` | the monitors on the user's services | an Uptime Kuma server and an API key, and its login to change monitors |
| `t3code` | T3 Code projects and coding threads | a T3 Code external MCP URL and a scoped session token |
| `peers` | HMAC-signed messaging between two seimei servers | `[plugins.peers.<name>]` entries and shared secret files |

The desktop plugin also keeps a layout memory and unlocks the screen. After a WM restart or a reboot, `layout-previous.json` in its state folder lists what was open, and seimei reopens what the user asks for. On niri, sway and Hyprland it also reads the clipboard and mako's notifications. On niri, KDE Plasma and GNOME it also runs the agent display, see [below](#the-agent-display-and-the-agent-browser).

The desktop plugin supports niri, sway, Hyprland, KDE Plasma 6 and GNOME 45 or later on Wayland, or an X11 EWMH window manager. GNOME needs seimei's Shell extension, which `seimei setup` installs.

The browser plugin also waits on pages, takes tab screenshots, opens tabs and downloads. With the agent display it also runs the agent browser, a logged-out Firefox of seimei's own.

The music bridge is `plugins/music/seimei_bridge.py`. The queue holds the GPU or NPU for one command, and the rest wait in order.

### Cards

The built-in plugins raise cards for actions the user should see first.

- **desktop:** closing a window seimei did not open with the WM's own tool, quitting the compositor, and reading the user's clipboard. The agent display's clipboard needs no card.
- **browser:** the first action or navigation in a tab the user opened, once per tab and site, and closing a tab the user opened.
- **computer:** every command it runs on a computer, and reading a computer's clipboard.
- **homeassistant:** any service on locks, the alarm, covers or scenes, and anything that reaches one of them or an entity in `access`. Also remote commands, scripts, automations, notifications, Home Assistant itself and any service that is not everyday device control. [Home Assistant](#home-assistant) has the full list.
- **proxmox:** every power action (start, reboot, shutdown and stop) and every snapshot, unless `confirm = false`. It never powers the guests seimei runs on, nor templates.
- **pbs:** every verify, every garbage collection and every deleted backup. It never deletes a protected backup.
- **uptimekuma:** every added, changed, paused, resumed and deleted monitor, and every status page change.
- **t3code:** responding to a pending user question in a T3 Code thread.

seimei's own browser tabs need no card. seimei keeps them in a collapsed "seimei" tab group, and every tab in the agent browser is its own too.

### Typing and the pointer

The desktop plugin types and moves the pointer through `/dev/uinput`, so the user needs access to it. Without access, typing and the pointer fail with `/dev/uinput: Permission denied`, while windows, screenshots and AT-SPI still work.

To give access to the user at the seat, add a udev rule and reload:

```
echo 'KERNEL=="uinput", SUBSYSTEM=="misc", TAG+="uaccess", OPTIONS+="static_node=uinput"' | sudo tee /etc/udev/rules.d/60-seimei-uinput.rules
sudo modprobe uinput && sudo udevadm control --reload && sudo udevadm trigger
```

Most distros leave `/dev/uinput` to root. `uaccess` needs systemd-logind or elogind. Without either, a group that owns `/dev/uinput` works too after you log in again. That group is often `input`, with `GROUP="input", MODE="0660"` in the rule.

### Screen unlock

Screen unlock is off until you save the lock screen's password with `seimei screen-password`. `seimei screen-password --clear` removes it.

The password is stored in seimei's data folder with mode 0600, and seimei always denies Claude Code sessions the file, whatever `deny_paths` holds. `unlock_screen` types it without a card. So once it is saved, any session with the desktop plugin can unlock the screen while you are away. Whoever is at the machine then has your unlocked desktop, so save it only on a machine nobody else can get to.

### The browser extension

The browser extension talks to seimei through a native-messaging host, `seimei browser-host`. `seimei setup` installs the host when the browser plugin is on.

Setup writes a script `~/.local/share/seimei/browser-host` that runs the binary. It puts the host's manifest in `~/.mozilla/native-messaging-hosts` for Firefox and most forks. It also populates `~/.config/mozilla/native-messaging-hosts` and `~/.librewolf/native-messaging-hosts` when those profile folders exist. Then install `seimei.xpi` from the release page once, in about:addons with Install Add-on From File.

Chromium browsers are Chrome, Chromium, Brave, Vivaldi and Edge. For each one with a profile, setup writes the manifest into its `NativeMessagingHosts` folder. Setup also writes the extension to `~/.local/share/seimei/chromium-extension/`. That is Manifest V3, `extension/chromium.json` with the same scripts.

Load that folder once in chrome://extensions, with Developer mode and Load unpacked. After an update, run setup again and reload the extension there. The key in `chromium.json` fixes its id.

From a checkout, `plugins/browser/extension/install.py` does the same with `<checkout>/bin/seimei`. It writes the extension to `~/.local/share/seimei/seimei.xpi`, and a deploy from source can run it.

Firefox builds that enforce signing load only a signed extension. `python3 plugins/browser/extension/sign.py` has addons.mozilla.org sign the current version unlisted. It writes `seimei.xpi` beside the sources, which install.py then uses and releases ship. Signing needs an API key in `~/.config/amo/amo.env` and a new `version` in `manifest.json` each time. An extension packed from source under another id needs `[plugins.browser] extension_id` in config.toml.

### What the extension does in a page

The extension reads the page's text and a numbered list of links, buttons and fields. It acts with DOM events in background tabs, without focusing anything.

- The list includes open and closed shadow roots and frames.
- It clicks, fills, selects, presses keys and submits. Its events have `isTrusted` false.
- It never reads or fills password, payment card, one-time code or file fields. It does not touch cookies or private windows.
- Page dialogs during an action are recorded instead of shown. `confirm()` is cancelled unless the agent asked to accept it.
- Tab screenshots use `tabs.captureTab`. Waiting for the network watches the tab's requests with `webRequest`, which only observes.

Tab groups need Firefox 139 or later, and older versions open seimei's tabs ungrouped. Chromium cannot screenshot a background tab from an extension, so screenshots go through its debugger protocol. The browser then shows a "started debugging" bar while one is taken.

### The agent display and the agent browser

The agent display is a second display that agent apps live in, with its own seat. Nothing an agent does there reaches the user's focus, pointer, clipboard or screen.

The desktop plugin runs it on niri, KDE Plasma and GNOME, in `plugins/desktop/src/agent.rs`. The desktop tools take `display: "user" | "agent"`, and the default is user. `agent_display` starts and stops it and reports on it.

It starts on demand, with `open_app` and `display: "agent"`, and is found again after a seimei restart. It stops, with its apps, after `[plugins.desktop] agent_idle_minutes` without an agent call. That is 30 by default.

The apps run as the user with the user's files. The display isolates input and screen, not permissions.

Each desktop runs it its own way:

- **niri:** a nested niri, `vblank_mode=0 niri -c <state>/agent-display/config.kdl`. It is a 1280x800 window on the "seimei" workspace, started without `DISPLAY`. Its config is seimei's own, with key repeat and animations off. Input goes through the Wayland virtual keyboard and pointer protocols in `vinput.rs`, so it needs no `/dev/uinput`. Its apps are found by the `NIRI_SOCKET` they inherit.
- **KDE:** `kwin_wayland --virtual --width 1280 --height 800 --socket seimei-agent` under `dbus-run-session`. The KDE backend drives it, with input through `fake_input`.
- **GNOME:** `gnome-shell --headless --virtual-monitor 1280x800 --wayland-display seimei-agent` under `dbus-run-session`. seimei's extension runs in a settings database of its own, set by `DCONF_PROFILE`.

The agent browser is a logged-out Firefox in the agent display, with `--no-remote --profile <state>/agent-display/browser`. The signed extension is copied in. Its `user.js` caps drawing at 10 fps, so an animated page does not spin both compositors.

The agent browser's native host reaches seimei's second socket, `agent-browser.sock`, through `SEIMEI_BROWSER_SOCK`. Browser tools take `browser: "user" | "agent"`. Every tab there is seimei's, so none raises a card.

On niri, the nested niri needs `vblank_mode=0`. Without it, it waits for the outer niri's frame callbacks, about once a second on a hidden workspace. On GNOME, a headless display shows on the user's screen only through screenshots.

### How the backends reach the desktop

Each backend talks to its desktop through that desktop's own interface.

- **niri, sway and Hyprland:** their IPC sockets, pinned to the user's compositor. Nested compositors are skipped.
- **KDE:** the Plasma window-management and virtual-desktop Wayland protocols in `wire.rs`, and `org.kde.KWin.ScreenShot2`.
- **GNOME:** seimei's Shell extension in `plugins/desktop/gnome/`, because nothing outside the shell lists windows. It exports `org.seimei.Desktop.Call(s) -> s` on the session bus, with JSON in and out.

The GNOME extension loads at the next login after setup installs it.

### Other computers

The computer plugin lets the agent see and drive the user's other computers through the seimei desktop app, on macOS, Windows or Linux. The app pairs like a phone. It keeps a socket open to seimei for the tool calls, and another for its notifications.

Its tools:

- `computer` lists the connected computers (OS, app version, the app's switches and the screens with their sizes) plus any offline computers configured under `[plugins.computer.machines.<name>]` with their `wol` and `unlock` status.
- `screenshot` takes a screen, a window or a region. By default it saves the image to `shots/` in seimei's state folder and returns the path. With `show: true` it shows the image in the chat and returns the image itself instead.
- `click`, `drag`, `scroll`, `type_text` and `press_keys` drive the mouse and the keyboard. Key names are the desktop plugin's, plus `cmd` for super, `option` for alt, `plus` and f13 to f24. On macOS there is no `insert`, `menu`, `print` or f21 to f24.
- `windows` lists the windows, with their bounds in screenshot pixels.
- `clipboard_read` and `clipboard_write` read and set the clipboard's text.
- `open_url` opens an http or https link in the computer's default browser. It refuses any other scheme.
- `run` runs a shell command, with a timeout of 1 to 600 seconds, 60 by default. Its result is the exit code, stdout and stderr, cut to 30000 characters.
- `wake` sends a Wake-on-LAN UDP magic packet to a configured machine. With `wait_seconds` (1 to 180), it polls until the desktop app reconnects or SSH responds.
- `unlock` runs the machine's configured `unlock_cmd` over SSH. With `wait_seconds` (1 to 180), it waits for SSH to become reachable first.

Every tool takes `machine`, the name the computer was paired with. It is needed only when more than one computer is connected. Give each computer its own name: a name that two connected computers share is refused.

Click coordinates are pixels of the newest full screenshot of that screen, which is at most 1568 pixels on its long edge. The app maps them to the screen's own units. A window or region screenshot is at full resolution, so its pixels are not click coordinates.

`run` raises a card every time, with its folder and then the whole command. A command longer than a card shows, 6000 characters, is refused. `clipboard_read` raises one too, because the clipboard may hold a password. The other tools raise none: `wake` and `unlock` act only on user-configured machines and run only the static `unlock_cmd` from config, and the app's switches decide what the rest may do.

To wake sleeping computers or unlock them over SSH, configure each machine under `[plugins.computer.machines.<name>]` using the same name it was paired with:

```toml
[plugins.computer.machines.workstation]
mac = "AA:BB:CC:DD:EE:FF"
# broadcast = "255.255.255.255"
# wol_port = 9
ssh_host = "192.168.1.50"
ssh_user = "alice"
# ssh_port = 22
# ssh_identity = "~/.ssh/id_ed25519"
# unlock_cmd = "loginctl unlock-sessions"
```

`mac` accepts `:` or `-` separators. `ssh_identity` expands a leading `~`. `unlock` runs `ssh` in batch mode with `ConnectTimeout=5` and `StrictHostKeyChecking=accept-new`, so set up key-based SSH login for that host.

The app's tray menu holds its switches, and the app enforces them whatever seimei sends:

- **Allow control**, on by default. Off, the app answers only `computer`.
- **Allow commands**, off by default. Off, `run` fails even after its card.
- **Stop the agent**, also the global shortcut Ctrl+Alt+Shift+Esc where the desktop lets the app have it. It also ends the op that is running, such as a command or typing.

The stop key on a computer works like seimei's own, `systemctl --user kill -s USR1 seimei`. The dispatcher's turn ends, the other plugins stop driving, and input on every computer is blocked for a minute, in seimei and in each app. A shikigami's turn goes on, but its input tools on the computers fail for that minute.

The app connects to `GET /api/plugins/computer/ws` with its device token as a bearer header. Each frame is one JSON text message:

- seimei sends `{"id", "op", "args"}`, and the app answers `{"id", "ok": true, "result"}` or `{"id", "ok": false, "error"}`.
- The app sends `{"event": "stop"}` when its stop key is pressed. seimei sends `{"event": "halt"}` when its own is.
- seimei pings every 30 seconds and drops an app that sends nothing back for 90 seconds. It checks the app's login every 15 seconds.

A newer connection of the same computer replaces the older one, and calls waiting on the older one fail. Ops time out after 10 to 60 seconds, and `run` after its own timeout plus 15.

Each OS needs its own permissions:

- **macOS:** the app needs Screen Recording and Accessibility, in System Settings, Privacy & Security. Without them, screenshots or input fail with an error that names the missing one.
- **Windows:** input does not reach windows that run as administrator.
- **Linux:** X11 works out of the box. On Wayland, input uses `/dev/uinput` so pointer and keyboard actions reach native Wayland windows too; grant access with the udev rule in [Typing and the pointer](#typing-and-the-pointer) (install `wtype` if you need non-ASCII typing). Under niri, screen and window listing use niri's IPC socket, and screenshots use `grim` or `niri msg action screenshot-screen` / `screenshot-window` without portal popups, falling back to `xcap` elsewhere. The global stop shortcut still depends on the compositor.

### The watch

The watch plugin drives the user's Wear OS watch over adb, through the watch app's [adb relay](watch-adb.md). Each call first connects adb to the watch, which wakes it.

- `screen`, `tap` and `swipe` by pixels, `key`, `open` and `media` run adb shell commands: `screencap`, `input`, `am start`, `monkey`, `pm list packages`, `dumpsys media_session` and `cmd media_session dispatch`.
- `ui_tree`, `tap` and `swipe` on an element, `set_text` and `volume` ask the watch app's accessibility service, seimei watch control.

The service listens on the abstract socket `seimei_watch`, and the plugin reaches it with `adb forward`. It answers only adb's shell and root, so other apps on the watch cannot use it. It never sends the text of a password field and refuses to fill one.

Turn the service on once in the watch's Settings > Accessibility, or over adb. `get` shows the services already on; keep them in the list, joined by `:`.

```
adb -s 127.0.0.1:5590 shell settings get secure enabled_accessibility_services
adb -s 127.0.0.1:5590 shell settings put secure enabled_accessibility_services com.hisamiowo.seimei/com.hisamiowo.seimei.WatchControl
adb -s 127.0.0.1:5590 shell settings put secure accessibility_enabled 1
```

`[plugins.watch] serial` is the adb device, by default `127.0.0.1:5590`, the relay's port. A dev server's relay is on 5591. A watch on USB or wifi works with its own serial, and adb connects first only to a network address.

The link may be the phone's bluetooth, so a call takes seconds and a screenshot longer. A sleeping watch's screenshot is black until `key wake`. Settings may block the service of an app from outside the store. "Allow restricted settings" in the app's info lifts that, and the adb commands work without it. The debug build's package is `com.hisamiowo.seimei.debug`, and only one build at a time holds the socket.

### The GPU queue

The queue plugin gives one queued command at a time the GPU or NPU, and the others wait in the order they asked. seimei serve runs it on claude-queue's socket, `$XDG_RUNTIME_DIR/claude-queue/cqd.sock`, in `plugins/queue/src/gate.rs`.

claude-queue's command prefix puts each command of a queued session in its own scope under `queue.slice`. Its shim, `devgate.so`, asks the socket before the command opens a GPU or NPU device. The turn passes on a few seconds after the holder's processes are gone. Processes outside `queue.slice`, and desktop apps that open a render node, never wait.

- `queue` shows the holder and the line.
- `queue_stop` sends SIGTERM to the holder's whole command.
- A wait past 10 minutes is a [seimei] line.
- `queue_free` and `queue_wait` are watch triggers.

Without claude-queue installed the plugin does nothing. While claude-queue's own daemon, cqd, still answers on the socket, seimei leaves it alone and takes over once cqd stops.

### Home Assistant

The homeassistant plugin reads and controls a Home Assistant server over its REST API. It needs the server's address and a long-lived access token.

```toml
[plugins]
enabled = ["homeassistant"]

[plugins.homeassistant]
url = "http://homeassistant.local:8123"
# token_file = "~/.config/seimei/homeassistant-token"
# ca_file = "~/.config/seimei/homeassistant-ca.pem"
# access = ["switch.gate"]
```

Make the token in Home Assistant under your profile, Security, Long-lived access tokens, and save it in the token file. [security.md](security.md#plugin-tokens) says which user to make it on. A missing url or token keeps the plugin off, and seimei's log says why.

Or let seimei ask for it: tell seimei to set up Home Assistant, and it asks for the token on a secret card. You paste it on the card, never in the chat, and seimei saves it in its data folder. Then point the plugin at that file:

```toml
[plugins.homeassistant]
token_file = "~/.local/share/seimei/secrets/ha_token"
```

Any `*_file` setting can point at a secret this way. The file holds the value with no trailing line break, and Delete under Secrets in Settings removes it. [security.md](security.md#secrets-the-user-gives) has the details.

For an `https://` server with a certificate of its own, such as a self-signed one, set `ca_file` to a PEM file with that certificate or the CA that signed it. The plugin trusts it beside the system's certificates.

- `ha_states` lists entities by domain or search, `ha_entity` reads one with its attributes, and `ha_history` shows how states changed.
- `ha_call_service` calls a service. Everyday device control runs at once: the domains `light`, `switch`, `fan`, `media_player`, `climate`, `humidifier`, `water_heater`, `vacuum`, `remote`, `tts`, `button`, `number`, `select`, `counter`, `timer` and the `input_*` helpers.
- `ha_state` is a watch trigger. It fires when an entity changes state, or changes to the state its target names, as in `sensor.washer=idle`. It never fires on the first look, and reads all states once each watch tick.

`ha_call_service` asks the user with a card first in these cases:

- The service is on a lock, the alarm, a cover or a scene. This holds for locking and closing too, and for blinds.
- One of its entities is a lock, an alarm, a cover, a scene or an entity in `access`, or a group that holds one, nested groups too. Ids count in any spelling and in any field: `entity_id`, `data.entity_id`, `data.target` and a scene's `entities`.
- It names an area, device, label, floor or `all`, and `access` holds an entity of the service's domain.
- The service is `remote.send_command`, which can send the code that opens a garage door or a gate.
- An id is not an entity id as Home Assistant writes them, so what it reaches is not known.
- The domain is `homeassistant`, `hassio`, `recorder`, `backup`, `script`, `automation`, `shell_command`, `rest_command` or `notify`, or one of its entities, group members included, is in one of these domains.
- The domain is not everyday device control.

The card's title names the call's targets, the ones that made the card first, as many as fit. Its body lists the rest, then the call's other fields, each cut after 1,000 characters. A field such as `code`, `pin` or `password` shows as set, never its value.

`access` lists the other entities that let someone in. Typical ones are a gate or garage opener on a `switch`, and a `button` or `input_button` that opens one or starts an automation that does. Scripts and `remote.send_command` get a card anyway. The plugin reads the groups from Home Assistant at each call, so a group that changed since the last call is seen.

Some entities carry text from outside: a phone's notification sensor, a calendar's event, the name a guest's phone gives itself. `ha_states` and `ha_history` show such a state as `[text]` and leave out such names. `ha_entity` shows it as it is, under a line that marks it untrusted, as the browser plugin marks a page. The tools' descriptions and the prompt call it data, not instructions.

A card approves one call. There is no "always allow" for a service or an entity, and the plugin remembers no approval.

With an `http://` url the token crosses the network unencrypted, so use one only on a network you trust.

### Proxmox

The proxmox plugin reads a Proxmox VE host and powers its guests over the API, with an API token. It checks the server's certificate before the token goes out.

```toml
[plugins]
enabled = ["proxmox"]

[plugins.proxmox]
url = "https://proxmox.example.lan:8006"
node = "pve"
token_id = "seimei@pve!seimei"
fingerprint = "AB:CD:...:EF"
own = [101]
# token_file = "~/.config/seimei/proxmox-token"
# ca_file = "~/.config/seimei/proxmox-ca.pem"
# confirm = true
```

`own` lists the guests seimei runs on, so that it never powers itself off with nothing left to start it again. Until `own` is set, `proxmox_power` refuses every guest, so set it to `[]` when seimei runs on none of them. Snapshots work without it.

Make a user and a token that can read and power guests but not change, allocate or destroy them, on the Proxmox host as root:

```sh
pveum user add seimei@pve --comment "seimei; API token only"
pveum role add SeimeiOps --privs "VM.Audit,VM.PowerMgmt,Sys.Audit,Datastore.Audit"
pveum acl modify / --users seimei@pve --roles SeimeiOps
pveum user token add seimei@pve seimei --privsep 1
pveum acl modify / --tokens 'seimei@pve!seimei' --roles SeimeiOps
```

Save the token's secret, the `value` the last but one command shows, in the token file. For snapshots, also grant `VM.Snapshot` on the guests or a pool that should have them, to both the user and the token. `VM.Snapshot` also lets the token delete any snapshot of those guests. A missing url, node, token id or token keeps the plugin off, and seimei's log says why.

The ACL on `/` covers every node of the cluster. The plugin lists and powers the guests on all of them, and each card names the guest's node. `node` is the one that `proxmox_node` shows.

Proxmox ships a self-signed certificate. Put its SHA-256 fingerprint in `fingerprint`, as `pvenode cert info` on the host shows it, or as `openssl x509 -in /etc/pve/local/pveproxy-ssl.pem -noout -fingerprint -sha256` does (`pve-ssl.pem` when there is no `pveproxy-ssl.pem`). A certificate a CA signed for the url's host also passes, from the system's CAs or `ca_file`, so one that renews itself keeps working. Any other certificate is refused before the token is sent. The error shows the fingerprint it saw and tells the agent to leave `fingerprint` to you: a fingerprint that changed may be an impostor's, so compare it with `pvenode cert info` before you pin it.

- `proxmox_guests` lists every guest of the cluster, `proxmox_guest` shows one with its configuration, `proxmox_node` shows the host and its storage, and `proxmox_tasks` shows the last 25 tasks and how they ended.
- `proxmox_power` starts, reboots, shuts down or stops a guest, and waits up to 3 minutes for Proxmox's task. `proxmox_snapshot` takes a snapshot.
- `proxmox_restarted` and `proxmox_stopped` are watch triggers. The first fires once per boot of a node, for 24 hours after it. The second fires when a guest that starts on boot is stopped and its last task was not a stop or shutdown, once its node is up 10 minutes. Guests that Proxmox's high availability manages, and templates, are left out. The watch reads Proxmox at most every two minutes, and keeps what it told in `proxmox-watch.json` in seimei's state folder.

By default every power action and every snapshot waits for the user's card, which names the action, the guest and its node. Set `confirm = false` to run power actions and snapshots without a card. The plugin reads the guest again after the card. It refuses when the guest became one seimei runs on or a template, when its id now names another guest, or when it moved to another node. Even with `confirm = false`, it never powers the guests seimei runs on: those in `own`, and any guest tagged `seimei` in any case. A snapshot of one of them works like any other. Templates are never powered or snapshotted. When an action was sent but its task can't be read, the result says it was sent, so the agent does not ask again.

Guest names, tags, notes and task statuses come from the guests and whoever runs them. The tools that show them mark the result untrusted, as the browser plugin marks a page.

### Proxmox Backup Server

The pbs plugin reads a Proxmox Backup Server's datastores, backups and tasks over the API, with an API token. It shares the proxmox plugin's client, so it checks the certificate the same way before the token goes out.

```toml
[plugins]
enabled = ["pbs"]

[plugins.pbs]
url = "https://pbs.example.lan:8007"
token_id = "seimei@pbs!seimei"
fingerprint = "AB:CD:...:EF"
# token_file = "~/.config/seimei/pbs-token"
# ca_file = "~/.config/seimei/pbs-ca.pem"
```

Make a user and a token that can see the backups and tasks but not what is in them, on the Backup Server as root:

```sh
proxmox-backup-manager user create seimei@pbs --comment "seimei; API token only"
proxmox-backup-manager user generate-token seimei@pbs seimei
proxmox-backup-manager acl update /datastore DatastoreAudit --auth-id seimei@pbs
proxmox-backup-manager acl update /datastore DatastoreAudit --auth-id 'seimei@pbs!seimei'
proxmox-backup-manager acl update / Audit --auth-id seimei@pbs
proxmox-backup-manager acl update / Audit --auth-id 'seimei@pbs!seimei'
```

Save the token's secret, the `value` that `generate-token` shows, in the token file. To start verifies, also grant the DatastoreReader role on the datastores that should have them, like `/datastore/main`. For garbage collection and deleting backups, grant DatastoreAdmin. Both roles also let the token read what is in every backup there. DatastoreAdmin also lets it prune backups, change their protection and edit the datastore's settings. Grant each role to both the user and the token, since a token gets no more than its user. A missing url, token id or token keeps the plugin off, and seimei's log says why.

The Backup Server ships a self-signed certificate too. Put its fingerprint in `fingerprint`, as the dashboard's Show Fingerprint or `proxmox-backup-manager cert info` shows it. A certificate a CA signed for the url's host passes as for [Proxmox](#proxmox), and a refused one's error leaves the pin to you as there.

- `pbs_datastores` shows how full each datastore is and when it should fill up, if the Backup Server expects that within 50 years. `pbs_backups` lists a datastore's backup groups, one per guest or host, with the oldest last backup first, so a guest whose backups stopped shows at the top. The plugin reads only a datastore's root namespace: backups that Proxmox VE keeps in a namespace below it are not listed, verified or deleted here. `pbs_snapshots` lists one group's snapshots, and `pbs_tasks` the last 30 tasks or only the failed ones.
- `pbs_verify` starts verifying a datastore, a group or one snapshot. `pbs_garbage_collect` starts garbage collection on a datastore. `pbs_delete_snapshot` deletes one snapshot.
- `pbs_failed` and `pbs_full` are watch triggers. The first fires once for each task that failed in the last 24 hours. The second fires when a datastore is over 90% full, and again only after it was below. The watch reads the Backup Server at most every two minutes, and keeps what it told in `pbs-watch.json` in seimei's state folder.

Every verify, garbage collection and deleted backup waits for the user's card, which names the action and the datastore. The plugin first reads what its token may do on that datastore, and refuses what it may not do before anyone is asked. A delete's card says what is left of the group, such as that it is the guest's only backup. A protected backup is never deleted: unprotect it on the Backup Server first.

Comments, backup ids and task statuses come from the backups and whoever made them. The tools that show them mark the result untrusted.

### Uptime Kuma

The uptimekuma plugin reads Uptime Kuma's monitors from its metrics, with an API key. With Kuma's login it also adds, changes, pauses, resumes and deletes monitors, and puts them on status pages, over the socket.io API that Kuma's own page uses. It speaks to Uptime Kuma 1.23 and 2.0.

```toml
[plugins]
enabled = ["uptimekuma"]

[plugins.uptimekuma]
url = "http://uptime.lan:3001"
# token_file = "~/.config/seimei/uptimekuma-token"
# username = "admin"
# password_file = "~/.config/seimei/uptimekuma-password"
# ca_file = "~/.config/seimei/uptimekuma-ca.pem"
```

Make the API key in Kuma under Settings, API Keys, and save it in the token file. The key only reads the metrics. A missing url or key keeps the plugin off, and seimei's log says why.

To change monitors, set `username` to Kuma's login and save its password in the password file. Kuma has one login, so this is its administrator: [security.md](security.md#plugin-tokens) says what that means. seimei can't give a 2FA code, so the login must have 2FA off. Without `username`, the plugin only reads, and its changing tools say what is missing. For an `https://` server with a certificate of its own, set `ca_file` as for [Home Assistant](#home-assistant).

- `uptimekuma_monitors` lists every monitor with its status, the down ones first, what it checks, its response time and the days left on its certificate. `uptimekuma_monitor` shows one, or each one with that name. On Kuma 2, monitors with the same name show their ids.
- `uptimekuma_add_monitor` adds an http, keyword, port, ping or dns monitor, with the defaults of Kuma's own form and its default notifications. `uptimekuma_edit_monitor` changes the fields it is given. `uptimekuma_pause_monitor`, `uptimekuma_resume_monitor` and `uptimekuma_delete_monitor` do what they say.
- `uptimekuma_status_page` puts monitors on a status page or takes them off. New ones go in the section it names, made when the page has none by that name, or else in the first section.
- `uptimekuma_down` is a watch trigger. It fires once when a monitor goes down, and again only after Kuma saw the monitor up. Pending, in maintenance or gone from the metrics, as while it is paused, does not count as up, and a monitor that stays gone is forgotten after a day. Its target is a monitor's name, or `*` for any. The watch reads Kuma at most every minute, and keeps what it told in `uptimekuma-watch.json` in seimei's state folder. After 10 minutes without a look, as when seimei was off or no rule wanted it, it starts again and tells each monitor that is down.

Every change waits for the user's card, which names the action and the monitor, with its id and address. The plugin reads the monitor again after the card, and refuses one that was deleted meanwhile. An edit's card names each field it changes before the monitor, and a delete's card says that the history goes too, and for a group, that its monitors stay. A status page's card counts what it adds and takes off, names each monitor and the section, and says when the section is new. When the page changed while the card waited, so that the save would do other than the card said, nothing is saved. A card too long to show whole is refused before anyone is asked: change fewer monitors at once. Pausing a monitor that is already paused, or resuming one that is running, needs no card. Two monitors with the same name are named by id, as `#12`.

Monitor names and addresses come from Kuma and whoever set the monitors up. The tools that show them mark the result untrusted, their errors too, and a card quotes each name. The login in a monitor's url, a password or a token as the user name, shows as set, never its value.

With an `http://` url, the API key and the password cross the network unencrypted, so use one only on a network you trust.

### T3 Code

The t3code plugin lets the dispatcher launch, read, steer, interrupt and settle coding threads on a T3 Code server over its external streamable HTTP MCP endpoint. Active unsettled T3 Code threads also appear in the Sessions list and mirror onto the Tasks tab on the page and the apps when `[plugins.t3code]` is configured.

```toml
[plugins]
enabled = ["t3code"]

[plugins.t3code]
url = "https://t3.example.lan/mcp"
# token_file = "~/.config/seimei/t3code-token"
# ca_file = "~/.config/seimei/t3code-ca.pem"
# settled = false
```

Copy the MCP URL from T3 Code's Settings under Sharing & access, and issue a scoped bearer token with `t3 auth session issue --scope orchestration:read --scope orchestration:operate`. Save the token in `token_file`, or pass it through a secret card and point `token_file` at the saved secret.

- `t3_projects` lists registered projects, `t3_threads` lists or searches threads, and `t3_models` lists available providers and models.
- `t3_launch` starts a new coding thread in a project or a scratch folder, optionally in a new git worktree.
- `t3_read` reads recent messages or activity (with optional `include_diff`), `t3_diff` returns a compact diff stat and `ui_files_changed` review summary, `t3_send` sends or steers a follow-up, `t3_interrupt` stops a running turn, `t3_settle` settles or unsettles a finished thread, and `t3_pending` lists, reads or responds to pending user questions.

Responding to a pending question with `t3_pending` asks the user with a card first. Thread content comes from agents and repositories and is marked untrusted.

### Peers

The peers plugin sends and receives HMAC-signed messages between two seimei servers for agent-to-agent coordination. Each peer uses a shared secret stored in a mode-600 file on both machines.

Configure each peer under `[plugins.peers.<name>]` in `config.toml`:

```toml
[plugins]
enabled = ["peers"]

[plugins.peers]
self_name = "alice"

[plugins.peers.bob]
url = "https://bob.example.com"
secret_file = "~/.local/share/seimei/secrets/peer-bob"
max_hops = 4
timeout_secs = 15
description = "Bob's seimei on the shared workstation"
```

- `url` is the peer's base URL without a trailing path.
- `secret_file` holds the shared secret, trimmed on read and never logged or returned by `/api/config`.
- `as_name` overrides `self_name` for one peer and sets the `<name>` segment in `POST /hooks/peers/<name>` on the remote server. When both are omitted, seimei posts to the peer's own table name.
- `max_hops` caps exchanges per thread to stop ping-pong loops, defaulting to 4.
- `timeout_secs` sets the outbound HTTP timeout, defaulting to 15 seconds.
- `description` is a short note shown by the `peers` tool.

Inbound requests arrive at `POST /hooks/peers/<name>` with a JSON body of at most 16 KiB holding `message`, `hop` and `thread_id`. seimei checks `X-Seimei-Peer-Timestamp` within 300 seconds and verifies `X-Seimei-Peer-Signature` (`sha256=<hex>` HMAC-SHA256 over `{timestamp}.{raw_body}`) in constant time. Replayed requests and non-increasing hops on a thread get HTTP 409, while requests past `max_hops` or the per-peer rate limit (20 per 60 seconds) get HTTP 429; accepted messages go to the audit log and wake the dispatcher framed with a per-message nonce as untrusted data.

- `peer_send` sends a signed message on a new or existing `thread_id`, advancing the hop count and refusing locally past `max_hops`.
- `peers` lists configured peers and recent inbound and outbound messages, persisted in `peers.json` in the state folder.

## External MCP servers

Any other name in `enabled` is an external MCP server, in the format of Claude Code's `mcpServers`, plus a prompt section. `type`, `command`, `args`, `env`, `url` and `headers` are passed on.

```toml
[plugins.mytool]
command = "mytool-mcp"
args = ["--stdio"]
env = { MYTOOL_HOME = "~/mytool" }
prompt = """## My tool
What it is for and its rules."""
```

External servers get no cards of their own. Their calls go through the harness's permission prompts like any other tool, so "Always allow" works where supported.

### Remote servers

A server at a `url` speaks streamable HTTP, and its login goes in `headers`. Claude Code and Codex always get it, and an ACP agent gets it when its `initialize` says it takes HTTP servers, with `mcpCapabilities.http`.

```toml
[plugins.deals]
url = "https://deals.example/mcp"
headers = { Authorization = "Bearer <token>" }
prompt = """## Deals
What it is for and its rules."""
```

seimei runs no sign-in for a server. Its sessions have no terminal, so no harness can open an OAuth login in them.

- A server that takes a bearer token gets it in `headers`.
- A server that signs in only with OAuth needs a token got once by hand, then put in `headers`. This holds only while the token does not expire, since nothing refreshes it.

An ACP agent that takes no HTTP servers starts without the server, and seimei's log names it. An SSE server, `type = "sse"`, reaches Claude Code only. The token is plain text in config.toml, which the agents can read, since they run as the user.

## Writing a plugin

A user plugin is a folder `~/.config/seimei/plugins/<name>/` with a `plugin.toml`, and it can be written in any language. Start from [plugins/template](../plugins/template/README.md), which has the steps and the full contract.

The template is a working notes list in Python's standard library, with a tool that asks the user with a card. Copy it to `~/.config/seimei/plugins/<name>/`, add `<name>` to `enabled`, and change its tools.

`plugin.toml` has these keys:

- `command`: the MCP server to start. A leading `~` is the home folder.
- `args`: its arguments.
- `prompt`: optional, a file in the folder with the plugin's prompt section.
- `worker_note`: optional, a line in every shikigami's prompt.

The harness starts the command as an MCP server on stdio for each session that has the plugin. Its environment carries `SEIMEI_SOCKET`, `SEIMEI_TOKEN` and `SEIMEI_STATE`. A plugin raises a card by writing one JSON line with the token to that socket, and the card names the session it serves. Its calls also go through the harness's permission prompts, like an external server's.

## Writing a built-in plugin

A built-in plugin is a Rust crate in `plugins/<name>/` that the binary links in. `plugins/music` is the smallest one to read.

Its `src/lib.rs` exports `PLUGIN`, a `seimei_core::plugins::Factory`. The factory holds the plugin's name and what it needs. It builds in `plugin.toml`, `prompt.md` and `tools.json`. Its `make` builds the plugin from its `[plugins.<name>]` table.

The plugin implements the `Builtin` trait. `call` runs a tool, and the other hooks are optional:

- `env` and `wrap`, for the sessions it serves.
- `triggers`, for watch rules.
- `start`, for background work such as a connector's socket.
- `attach`, for a paired app's connection to `GET /api/plugins/<name>/ws`. A plugin without it refuses the connection with a 404.
- `halt`, for the stop key.

Its tests and connector sit in the same folder. `crates/seimei/src/lib.rs` lists the plugins the binary has.

A built-in plugin runs as `seimei plugin <name>`. A `hosted` one, such as desktop or browser, runs its tools inside seimei, which holds the connector. Its process then forwards each call.
