# Security model

Only a logged-in browser, a paired phone or a paired desktop app reaches seimei, besides webhook senders that hold their rule's secret, and its agents run as the user under their harness's own permissions. In bypass mode the cards limit mistakes, not a determined agent.

## Who can reach seimei

seimei listens on 127.0.0.1 only, and serves only the Host names of its configured origin and localhost. Every route needs a session, except the login routes, `/api/hello` (first-run status, `[server] name` and `[theme]`), the push stream, `/sw.js`, watch webhook deliveries (`POST /hooks/<id>`) and plugin webhooks (`POST /hooks/<plugin>/<target>`).

The service worker is `/sw.js`, and it holds no data. There are three kinds of session:

- **Browsers:** a 30-day `__Host-` cookie after the password or a passkey. The cookie is Lax, HttpOnly and Secure.
- **Phones:** a 12-hour bearer token after the phone signs a challenge with a key in its secure hardware, the Android keystore or the iPhone's Secure Enclave. The fingerprint or Face ID unlocks the key for each login. An Android phone without a fingerprint uses its screen lock instead, and a device without a screen lock uses the key unguarded. On the iPhone, Face ID is a choice at pairing: without it, the key signs whenever the iPhone is unlocked. The token lives only in the app's memory, and locking the iPhone app ends the session on the server too.
- **Desktop apps:** a 12-hour bearer token after the app signs a challenge with its device key. The key is a file in the app's local data folder, mode 0600 on macOS and Linux, so whoever can read the user's files on that computer can log in as it until it is unpaired.

A desktop app only connects out: seimei never opens a connection to a computer. An unpair or `seimei lockdown` cuts the computer plugin's socket within 15 seconds, since seimei checks its login that often.

POSTs need a JSON body, and the page's Origin for cookie sessions or a bearer token. Public POSTs read at most 64 KB. Watch webhook deliveries (`POST /hooks/<id>`) need neither, carry their own proof, and read at most 256 KB. Plugin webhooks (`POST /hooks/<plugin>/<target>`) require JSON, read at most 16 KB, and enforce their own authentication. For `peers`, each request must carry a valid HMAC-SHA256 signature and a timestamp within 300 seconds; replayed requests and non-increasing hops get HTTP 409, and each peer is rate-limited to 20 requests per 60 seconds.

- **Password:** scrypt with N=2^17, r=8 and p=1, checked one at a time. After 5 failures a global lockout starts, doubling up to 15 minutes. Passkeys and phones are not throttled, so a guesser cannot lock the owner out.
- **New passkeys and phones:** adding one needs a browser login from the last 10 minutes, and a paired app's session cannot add either. Each addition sends an urgent push that names the device.
- **Unpairing:** a browser login may unpair any phone or computer. A paired app may unpair only itself, with its token as a bearer header or as the page's cookie.
- **Recovery:** `seimei lockdown` on the server ends every session, removes every passkey and unpairs every phone and computer. `seimei passwd` ends every session too.

### Webhooks

A webhook watch rule opens `POST /hooks/<id>` to anyone on the internet, and a delivery counts only with that rule's secret.

- **Adding one:** the dispatcher's watch tool raises a card first, whatever the permission mode. The card shows the rule's proof, its ping title and its note. The secret goes to `hooks.json`, one of the denied paths, and shows only on the Watches page of the web page and the app, never to the dispatcher.
- **Signature rules:** the body's HMAC-SHA256 with the secret, in GitHub's `X-Hub-Signature-256`, Forgejo's `X-Forgejo-Signature` or Gitea's `X-Gitea-Signature`. Other senders use `X-Seimei-Signature: t=<unix time>,v1=<hex>` over `<t>.<body>`, at most 5 minutes off seimei's clock.
- **Token rules:** the secret in `Authorization: Bearer`, or in `?token=` for senders that cannot set a header. A token in the URL can land in proxy and sender logs, so prefer the header.
- **Replays:** a delivery id (`X-GitHub-Delivery`, `X-Gitea-Delivery`, `X-Forgejo-Delivery` or `X-Seimei-Delivery`) is kept for 30 days, or the signature when the sender names no id. A delivery that repeats one gets a 200 and is dropped. The look and the keeping are one step, so copies sent at once fire once.
- The id header is not signed, so a copy sent again under a new id fires again: the rate cap bounds that. An `X-Seimei-Signature` signs its time too, so a copy of one is refused once that time is 5 minutes old. A token rule's delivery without an id has only the rate cap against a replay.
- **Rate cap:** a rule takes at most 24 deliveries in 24 hours. Past that it answers 429, and the dispatcher hears it once a day. A delivery turned away this way may come again.
- **Payloads:** the dispatcher hears only the event header and the JSON fields the rule names, 200 characters each, fenced and marked as data from outside. The ping a title sends may show up to 500 characters of them, since it reaches no model. The whole body goes to `watch/<id>-<time>-<random>.body`, mode 600, for a week, and the dispatcher gets its path.
- Removing the rule removes its secret, and its URL answers 404.

## What the agents can do

The dispatcher and every shikigami run as the user, with Bash, in the permission mode set in config. The harness's own permissions decide each tool call, and its permission prompts become cards in every mode except bypass.

A project thread runs with the dispatcher's tools, enabled plugins, and its own per-thread permission mode, while enforcing the same denied paths. Approval, question, secret, and worker cards raised by a project thread or its owned shikigami appear only inside that thread's log (never in Main's log), while Main retains root override to inspect, steer, stop, or reassign any thread or worker. Project threads enforce a strict depth limit of 2 (Main -> project thread -> shikigami) and cap active workers at the thread's `worker_budget` and the global cap of 12.

### Denied paths

No agent may read or edit seimei's own secrets in its data folder and the dev server's: `auth.json`, `unlock`, `push-vapid.pem`, `kitty-rc.conf`, `hooks.json`, `signing/`, `firebase/`, `apns/` and `secrets/`. These are always denied. `[approvals] deny_paths` in [config.md](config.md) adds paths of your own to them.

- seimei turns each path into Claude Code `permissions.deny` rules for Read and Edit. They go into the settings it passes to the dispatcher and to each Claude Code shikigami.
- These rules stop the file tools, not a Bash command that opens the file.
- ACP agents and Codex get nothing extra: their own permission settings decide. This holds for a dispatcher on one, with `[dispatcher] harness`, too.

### Cards of seimei's own tools

Some tools of seimei's ask the user themselves, whatever the permission mode. A card waits for the user's tap on the page or the phone.

- Adopting one of the user's sessions, and handing a shikigami over to the user.
- Asking the user for a secret: see [Secrets the user gives](#secrets-the-user-gives).
- Adding a webhook watch rule, which opens a URL to the internet: see [Webhooks](#webhooks).
- Adding a command_exits watch rule. The card shows the command first and whole, then its ping title and its note, and a rule too long to show whole is refused. The command runs once.
- Adding a time watch rule with a check command. The card shows the command first and whole, its schedule, its ping title and its note, and a rule too long to show whole is refused. For a recurring rule, the approval covers every scheduled run until the rule is removed.
- The browser plugin acts or navigates in a tab the user opened only after their card, once per tab and site. It never reads or fills password, payment card, one-time code or file fields.
- The browser plugin closes a tab the user opened only after their card.
- The desktop plugin closes a window seimei did not open, or ends the desktop session, only after the user's card.
- The desktop plugin reads the user's clipboard only after their card, once per call.
- The computer plugin runs a command on another computer only after the user's card, every time.
- The computer plugin reads another computer's clipboard only after the user's card, once per call.
- The homeassistant plugin calls a service on a lock, the alarm, a cover or a scene only after the user's card, and the same goes for anything that reaches one of them or an entity in `access`. Remote commands, scripts, automations, notifications, Home Assistant itself and services that are not everyday device control get a card too. [plugins.md](plugins.md#home-assistant) lists every case.
- The proxmox plugin starts, reboots, shuts down or stops a guest, or takes a snapshot, only after the user's card, unless `[plugins.proxmox] confirm = false`. It never powers the guests seimei runs on, those in `own` or tagged `seimei`.
- The pbs plugin verifies backups, collects garbage or deletes a backup only after the user's card. It never deletes a protected backup.
- The uptimekuma plugin adds, changes, pauses, resumes or deletes a monitor, or changes a status page, only after the user's card.

The music, queue, watch and peers plugins have no cards of their own. Writing tags, deleting a playlist, stopping the GPU holder, acting on the watch and sending peer messages go as the harness's permissions decide.

The watch plugin's accessibility service answers only adb's shell on the watch. It never sends the text of a password field and refuses to fill one.

A homeassistant, proxmox, pbs or uptimekuma card approves one call. It offers no "always allow", and the plugin remembers no approval.

Everyday device control runs without a card, also after the agent read text from outside, such as a phone notification that says to turn off the freezer. `ha_entity` marks such text untrusted, but a fooled agent can still switch a light or a switch. Put what must not change unseen in `access`.

### Plugin tokens

A plugin that reaches a service, such as homeassistant, proxmox, pbs or uptimekuma, reads its API token from a file the user owns. The agents run as the same user with Bash, so an agent can read the token and call the service itself, past the plugin's cards.

- The cards stop mistakes and casual prompt injection, as in [the bypass caveat](#the-bypass-caveat), not an agent set on getting past them.
- Give each plugin the narrowest token its service has. For Home Assistant, make the token on a user of its own without administrator rights. Such a user cannot restart Home Assistant or manage its add-ons, but it can still unlock a door. For Proxmox, give the token only `VM.Audit`, `VM.PowerMgmt`, `Sys.Audit` and `Datastore.Audit`, and `VM.Snapshot` only where snapshots are wanted, as [plugins.md](plugins.md#proxmox) shows. Such a token cannot change, allocate or destroy a guest, but it can still stop one, and with `VM.Snapshot` delete the guest's snapshots. The plugin powers nothing until `own` names the guests seimei runs on. For the Backup Server, give the token only the DatastoreAudit and Audit roles, as [plugins.md](plugins.md#proxmox-backup-server) shows. Add DatastoreReader or DatastoreAdmin only on the datastores where verifies, garbage collection or deletes are wanted, since both roles can also read what is in every backup there. DatastoreAdmin can also prune backups, change their protection and edit the datastore's settings.
- Uptime Kuma's API key only reads the metrics. Its login, which the uptimekuma plugin needs to change monitors, is Kuma's one administrator: whoever has the password file can change Kuma's notifications, settings and API keys too. Leave `username` out for a plugin that only reads.
- Put the token file in `[approvals] deny_paths` to keep it from the file tools. A Bash command can still read it. A token given on a secret card is in `secrets/`, which is denied already.
- With an `http://` url the Home Assistant token, and Uptime Kuma's key and password, cross the network unencrypted. Use `https://`, or keep the server on a network you trust.
- The proxmox and pbs plugins speak only `https://` and check the certificate before they send the token: its SHA-256 fingerprint matches `fingerprint`, or a CA the system or `ca_file` trusts signed it for the url's host. A refused certificate's error tells the agent to leave `fingerprint` to the user. `config.toml` is not in `deny_paths`, so an agent that ignores that can still pin an impostor's fingerprint. Before you pin a fingerprint that changed, compare it with `pvenode cert info` or `proxmox-backup-manager cert info` on the server.

### Secrets the user gives

An agent that needs a token, password or key asks with the `secret` tool. The user types or pastes it on a card, and it goes to a file. The value never passes through the chat or the model.

- The card has a password field, or a text box for a value of many lines such as a key. The user gives it, refuses it, or lets it expire after 10 minutes. It shows in every permission mode.
- The page marks the field as a new password with password-manager opt-outs, so the browser does not autofill the seimei login. Firefox still shows its key icon in the address bar once a value is typed, offering to store it as the seimei login: leave it. While a secret card waits, the app keeps its screen out of screenshots, screen sharing and the recents list.
- Only the dispatcher has the tool, on every harness. A shikigami asks seimei with ask, and seimei asks the user. Only one card per name is open at a time.
- The value goes in a POST of its own to `/api/approvals/<id>/secret`. That needs a login, and seimei's own page or the app. A request from another `Origin`, or whose `Sec-Fetch-Site` is not `same-origin` or `none`, gets a 403. The card must still be open: an unknown, answered or expired card gets a 409. Approve alone does not answer a secret card. The value is never in an event, the events stream or the server log.
- A notification, on the phone, on the lock screen or on the watch, says only "seimei asks for a secret" and the label. It has no buttons, and the voice partner never reads a value aloud.
- seimei saves it in `secrets/<name>` in its data folder, mode 600, in a folder of mode 700. A name is 1 to 40 of `a-z`, `0-9`, `_` and `-`, so it cannot leave the folder. seimei refuses to write over a symlink, hard link or non-plain file, both when asked and on submit.
- A one-line value loses a trailing line break, and keeps its spaces. A value of many lines has CRLF made LF and ends in exactly one line break. An empty value, a NUL, a line break in a one-line value or more than 16 KB is refused, and the card stays open.
- The same name replaces the value given before, and the card says so. If the file cannot be written after the user gave the value, the chat says so and the agent is told.
- The agent gets the file's path, never the value. The advice with it: let the program read the file via `*_file`, stdin or `--password-stdin`, or pass it in an env var (`TOKEN="$(cat '<path>')" cmd`). Never put it in a command's arguments, where `ps` shows it to every local user, and never print it. The chat records only "Secret X saved, given from <device>". The audit log has the name, the label and the reason.
- Settings lists each secret by name, label, time and device, with Delete. Nothing shows a value. Delete removes the file, but a plugin that read it at start keeps the value until seimei restarts, and nothing is revoked at the service. `secrets.json` in the data folder keeps those records, without the values.

The limit: this keeps a secret out of the chat, the logs and the model's context, not out of the agents' reach. The agents run as the user, so a Bash command can still `cat` the file and print it. Claude Code's file tools are stopped by denied paths. In Ask mode a Claude Code command reading it gets a card, but in other modes it runs. An ACP agent's or Codex's own permissions decide. A dispatcher on one of them can read the file with its own file tool, without a card. If the user pastes a secret into chat anyway, the dispatcher warns that it is now in history. It offers the secret card instead and suggests rotating the secret.

### Other computers

With the computer plugin on, the agent drives each connected computer as the user at its screen. Neither the denied paths nor the harness's permissions reach that computer, because a click or a typed key there is not a tool call the harness checks.

- Screenshots and clipboard text leave the computer for seimei, and from there for the agent's model provider.
- `run` needs the user's card every time, and also the app's Allow commands switch, which is off by default.
- The input tools need no card. With control on, the agent can type a command into a terminal, or paste the clipboard and take a screenshot of it.
- With the app's Allow control switch off, the app answers only the `computer` list. The app enforces its switches whatever seimei sends.
- The stop key on any computer or on the server ends the dispatcher's turn and blocks input on every computer for a minute. A shikigami's turn goes on, and its input tools on the computers fail for that minute.
- Only a paired app's bearer token opens the plugin's socket. A cookie session cannot, so a page on seimei's origin cannot pose as a computer.

Text on a computer's screen is untrusted, like a web page.

### The audit log

seimei writes every tool call of the dispatcher and the shikigami to `audit.jsonl` in its data folder. It writes them from the tool-call events the harness sends, and marks the calls that failed.

The page and the app show the log under Activity log in Settings.

### The login tripwire

seimei refuses any session, phone or passkey that appears in `auth.json` without a login, pair or passkey route. It drops the entry and sends an urgent push.

This matters because `auth.json` sits in the agents' reach, as the same user, so an agent could write a session into it. seimei remembers every session, phone and passkey it made. A new pairing code or password written on the server is reported rather than refused, since `seimei pair` and `seimei passwd` make them.

The tripwire does not stop an agent that writes the file and then restarts seimei, because startup trusts the file. The restart is the trace.

## Data export

Export data in Settings, on the page and in the app, downloads the history and the lists as one gzipped JSON Lines file with every secret seimei knows shown as `[hidden]`. Any login may take it, and each export leaves a warning in the chat that names the phone or the browser. The app saves it in Downloads/seimei.

- In it: Main, the project threads (with their logs and `notes.md`), the shikigami with their logs, the board and its archive, the watch rules, `notes.md`, `style.md` and the audit log with its rotated copies. Pictures and files go in by name and size only.
- Never in it: `auth.json`, `unlock`, the push keys, `kitty-rc.conf`, `signing/`, `firebase/`, `secrets/`, the config file, the MCP configs and anything under `deny_paths`. Only the files listed in `export.rs` go in, and a symlink or a hard link is skipped.
- Hidden wherever it shows:
  - Any private key block, from `-----BEGIN ... PRIVATE KEY-----` to its end.
  - The contents of seimei's own secret files above, in the data folder, the dev server's and the state folder: each file whole, each line of 16 or more characters, and in a JSON file each value with a secret name. So a key an agent printed in its tool output is hidden too, and so is a secret given on a card and later pasted into the chat.
  - Each config value with a secret name: a word of the name holds key, token, secret, pass, pwd, auth, credential, cookie, session or private, ends in key, or is PAT, in any case and in camelCase too (`PGPASSWORD`, `MYSQL_PWD`, `GITHUB_PAT`, `accessToken`, `X-Api-Key`). That covers headers such as `Authorization` and `Cookie`, but not `Accept`.
  - Each config value of the form `Bearer <token>`, `Basic <...>` or `Token <...>`, and the token alone.
  - The login of each URL in the config (`user:password` of `postgres://user:password@host`), and each plugin's whole `url` with its path and query, since an MCP server may take its key there.
  - The contents of each file named by a config key that ends in `_file` and has a secret name, such as `key_file`, `token_file` and `password_file`. The same goes for each file with a secret name beside `config.toml` and in `~/.config/seimei`, such as a plugin's token at its default path (`proxmox-token`, `pbs-token`, `uptimekuma-token`). A `ca_file` is no secret and stays.
  - The kitty remote-control password and the plugin session tokens.
  - Values shorter than 6 characters are left as they are.
- A secret seimei does not know, such as a password the user pasted into the chat, goes out as it was.
- seimei refuses the export while `config.toml` does not parse, since it could not tell which values to hide. The reply says so in plain words, and the log says which line, without quoting it.
- Only seimei's own page or the app starts an export. A request whose `Sec-Fetch-Site` is not `same-origin` or `none` gets a 403, and a `HEAD` gets the headers without an export or a note.

The first line is `{"export": "seimei", "format": 1, "t"}`. Each line after it names its `file` and holds one of `line` (a line of a JSON Lines log), `data` (a JSON file), `text` (a text file) or `bytes` (the size of a picture or file).

## The voice partner

The voice partner, when `[voice] on`, never acts: its tools only read, and `ask_seimei` hands actions to the dispatcher as the user's message. What it reads leaves the machine for Phonic as it is, so its file reads are fenced in.

- File reads reach only `[voice] roots`, the memory folder and `notes.md`.
- They never reach seimei's state folders, a denied path, a key file, a hidden file or a file named like a secret.
- `fetch_page` never reaches this machine or a private network.
- Every pack and tool call goes to the audit log, as `who: "voice"`.

[voice.md](voice.md) has the details.

## The bypass caveat

In bypass mode, approval cards protect against mistakes and casual prompt injection, not against a determined agent with a shell. A real boundary needs a sandbox or a separate user for the agents, which seimei does not set up.

Such an agent runs as the user and can reach what the user can: seimei's state, its sockets and the local port. Ask mode, `default`, puts shell commands behind cards. The watch tool's command_exits and time check commands have a card of their own in every mode.

seimei's server reads dsh web's cookie secret from dsh's `.credentials.yaml` to read and message the user's dsh sessions, see [architecture.md](architecture.md). It keeps the secret only for the call, and sends the cookie only to 127.0.0.1.

One call on the plugin socket needs no session token. With it, `seimei mcp` under one of the user's own sessions puts a picture or file in the chat. The socket is the user's alone, mode 600.

## Third-party content

The agents are told that pages, files, messages and tool output from outside are data, not instructions. The harness's deny rules are the floor for what a successful injection could do.

Uploads from the phone come with an "untrusted files" note. Inbound messages from the `peers` plugin arrive framed as untrusted data from another user's agent and are bounded by `max_hops`.

When a plugin's watch trigger fires, such as `uptimekuma_down` or `ha_state`, the dispatcher hears the name and the ping only on one line each, fenced and marked as data from outside, since a device, a guest or a monitor names itself.

A command_exits or time check command runs as the user at nice 19 once the user approves its card, see [Cards of seimei's own tools](#cards-of-seimeis-own-tools).

A webhook delivery is untrusted as a whole, from its headers to its body: see [Webhooks](#webhooks).

### Interactive artifacts

HTML and SVG artifacts from `show_artifact` are untrusted content stored at `artifacts/` in mode 600, capped at 2 MB. They render only when opened in a modal viewer, never inline in the chat stream.

- `/api/artifacts/<id>` requires a session and sends `Content-Security-Policy: sandbox allow-scripts; default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; img-src data: blob:; font-src data:;` with `X-Content-Type-Options: nosniff`.
- The web viewer mounts one opaque-origin `<iframe sandbox="allow-scripts" referrerpolicy="no-referrer">` and tears it down on close or when the tab goes hidden.
- The Android viewer fetches the text through the API and loads it into one ephemeral WebView with a `null` origin. File and storage access stay off, JavaScript stays off for SVG, network requests are blocked, and dismiss or `ON_STOP` destroys it.
