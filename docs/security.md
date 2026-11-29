# Security model

Only a logged-in browser, a paired phone or a paired desktop app reaches seimei, and its agents run as the user under their harness's own permissions. In bypass mode the cards limit mistakes, not a determined agent.

## Who can reach seimei

seimei listens on 127.0.0.1 only, and serves only the Host names of its configured origin and localhost. Every route needs a session, except the login routes, the first-run check, the push stream and the page's service worker.

The service worker is `/sw.js`, and it holds no data. There are three kinds of session:

- **Browsers:** a 30-day `__Host-` cookie after the password or a passkey. The cookie is Lax, HttpOnly and Secure.
- **Phones:** a 12-hour bearer token after the phone signs a challenge with a key in its secure hardware, the Android keystore or the iPhone's Secure Enclave. The fingerprint or Face ID unlocks the key, and the token lives only in the app's memory. On the iPhone, Face ID is a choice at pairing: without it, the key signs whenever the iPhone is unlocked. The iPhone app shows the page in a web view that keeps nothing on disk, and its lock ends the session on the server too.
- **Desktop apps:** a 12-hour bearer token after the app signs a challenge with its device key. The key is a file in the app's local data folder, mode 0600 on macOS and Linux, so whoever can read the user's files on that computer can log in as it until it is unpaired.

A desktop app only connects out: seimei never opens a connection to a computer. An unpair or `seimei lockdown` cuts the computer plugin's socket within 15 seconds, since seimei checks its login that often.

POSTs need a JSON body, and the page's Origin for cookie sessions or a bearer token. Public POSTs read at most 64 KB.

- **Password:** scrypt with N=2^17, r=8 and p=1, checked one at a time. After 5 failures a global lockout starts, doubling up to 15 minutes. Passkeys and phones are not throttled, so a guesser cannot lock the owner out.
- **New passkeys and phones:** adding one needs a browser login from the last 10 minutes, and a paired app's session cannot add either. Each addition sends an urgent push that names the device.
- **Unpairing:** a browser login may unpair any phone or computer. A paired app may unpair only itself, with its token as a bearer header or as the page's cookie.
- **Recovery:** `seimei lockdown` on the server ends every session, removes every passkey and unpairs every phone and computer. `seimei passwd` ends every session too.

## What the agents can do

The dispatcher and every shikigami run as the user, with Bash, in the permission mode set in config. The harness's own permissions decide each tool call, and its permission prompts become cards in every mode except bypass.

A side thread can only look things up: web search, web fetch, Read, Grep and Glob, in Claude Code's dontAsk mode with no MCP servers. Every other tool is denied without a card, and the denied paths apply to it too.

### Denied paths

`[approvals] deny_paths` in [config.md](config.md) lists the paths no agent may read or edit. By default it holds seimei's own secrets in its data folder and the dev server's: `auth.json`, `unlock`, `push-vapid.pem`, `kitty-rc.conf`, `signing/`, `firebase/` and `apns/`.

- seimei turns each path into Claude Code `permissions.deny` rules for Read and Edit. They go into the settings it passes to the dispatcher and to each Claude Code shikigami.
- These rules stop the file tools, not a Bash command that opens the file.
- ACP agents and Codex get nothing extra: their own permission settings decide. This holds for a dispatcher on one, with `[dispatcher] harness`, too.

### Cards of seimei's own tools

Some tools of seimei's ask the user themselves, whatever the permission mode. A card waits for the user's tap on the page or the phone.

- Adopting one of the user's sessions, and handing a shikigami over to the user.
- The browser plugin acts or navigates in a tab the user opened only after their card, once per tab and site. It never reads or fills password, payment card, one-time code or file fields.
- The browser plugin closes a tab the user opened only after their card.
- The desktop plugin closes a window seimei did not open, or ends the desktop session, only after the user's card.
- The desktop plugin reads the user's clipboard only after their card, once per call.
- The computer plugin runs a command on another computer only after the user's card, every time.
- The computer plugin reads another computer's clipboard only after the user's card, once per call.

The music and queue plugins have no cards of their own. Writing tags, deleting a playlist and stopping the GPU holder go as the harness's permissions decide.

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

## The voice partner

The voice partner, when `[voice] on`, never acts: its tools only read, and `ask_seimei` hands actions to the dispatcher as the user's message. What it reads leaves the machine for Phonic as it is, so its file reads are fenced in.

- File reads reach only `[voice] roots`, the memory folder and `notes.md`.
- They never reach seimei's state folders, a denied path, a key file, a hidden file or a file named like a secret.
- `fetch_page` never reaches this machine or a private network.
- Every pack and tool call goes to the audit log, as `who: "voice"`.

[voice.md](voice.md) has the details.

## The bypass caveat

In bypass mode, approval cards protect against mistakes and casual prompt injection, not against a determined agent with a shell. A real boundary needs a sandbox or a separate user for the agents, which seimei does not set up.

Such an agent runs as the user and can reach what the user can: seimei's state, its sockets and the local port. Ask mode, `default`, puts shell commands behind cards.

seimei's server reads dsh web's cookie secret from dsh's `.credentials.yaml` to read and message the user's dsh sessions, see [architecture.md](architecture.md). It keeps the secret only for the call, and sends the cookie only to 127.0.0.1.

One call on the plugin socket needs no session token. With it, `seimei mcp` under one of the user's own sessions puts a picture or file in the chat. The socket is the user's alone, mode 600.

## Third-party content

The agents are told that pages, files, messages and tool output from outside are data, not instructions. The harness's deny rules are the floor for what a successful injection could do.

Uploads from the phone come with an "untrusted files" note.
