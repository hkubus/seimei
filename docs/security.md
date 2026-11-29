# Security model

Only a logged-in browser or a paired phone reaches seimei, and its agents run as the user under their harness's own permissions. In bypass mode the cards limit mistakes, not a determined agent.

## Who can reach seimei

seimei listens on 127.0.0.1 only, and serves only the Host names of its configured origin and localhost. Every route needs a session, except the login routes, the first-run check, the push stream and the page's service worker.

The service worker is `/sw.js`, and it holds no data. There are two kinds of session:

- **Browsers:** a 30-day `__Host-` cookie after the password or a passkey. The cookie is Lax, HttpOnly and Secure.
- **Phones:** a 12-hour bearer token after the phone signs a challenge with a key in its keystore. The fingerprint unlocks the key, and the token lives only in the app's memory.

POSTs need a JSON body, and the page's Origin for cookie sessions or a bearer token. Public POSTs read at most 64 KB.

- **Password:** scrypt with N=2^17, r=8 and p=1, checked one at a time. After 5 failures a global lockout starts, doubling up to 15 minutes. Passkeys and phones are not throttled, so a guesser cannot lock the owner out.
- **New passkeys and phones:** adding one needs a browser login from the last 10 minutes, and a phone session cannot add either. Each addition sends an urgent push that names the device.
- **Recovery:** `seimei lockdown` on the server ends every session, removes every passkey and unpairs every phone. `seimei passwd` ends every session too.

## What the agents can do

The dispatcher and every shikigami run as the user, with Bash, in the permission mode set in config. The harness's own permissions decide each tool call, and its permission prompts become cards in every mode except bypass.

A side thread can only look things up: web search, web fetch, Read, Grep and Glob, in Claude Code's dontAsk mode with no MCP servers. Every other tool is denied without a card, and the denied paths apply to it too.

### Denied paths

`[approvals] deny_paths` in [config.md](config.md) lists the paths no agent may read or edit. By default it holds seimei's own secrets in its data folder and the dev server's: `auth.json`, `unlock`, `push-vapid.pem`, `kitty-rc.conf`, `signing/` and `firebase/`.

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

The music and queue plugins have no cards of their own. Writing tags, deleting a playlist and stopping the GPU holder go as the harness's permissions decide.

### The audit log

seimei writes every tool call of the dispatcher and the shikigami to `audit.jsonl` in its data folder. It writes them from the tool-call events the harness sends, and marks the calls that failed.

The page and the app show the log under Activity log in Settings.

### The login tripwire

seimei refuses any session, phone or passkey that appears in `auth.json` without a login, pair or passkey route. It drops the entry and sends an urgent push.

This matters because `auth.json` sits in the agents' reach, as the same user, so an agent could write a session into it. seimei remembers every session, phone and passkey it made. A new pairing code or password written on the server is reported rather than refused, since `seimei pair` and `seimei passwd` make them.

The tripwire does not stop an agent that writes the file and then restarts seimei, because startup trusts the file. The restart is the trace.

## Data export

Export data in Settings, on the page and in the app, downloads the history and the lists as one gzipped JSON Lines file with every secret seimei knows shown as `[hidden]`. Any login may take it, and each export leaves a warning in the chat that names the phone or the browser. The app saves it in Downloads/seimei.

- In it: the chat, the side threads and the shikigami with their logs, the board and its archive, the watch rules, `notes.md`, `style.md` and the audit log with its rotated copies. Pictures and files go in by name and size only.
- Never in it: `auth.json`, `unlock`, the push keys, `kitty-rc.conf`, `signing/`, `firebase/`, the config file, the MCP configs and anything under `deny_paths`. Only the files listed in `export.rs` go in, and a symlink or a hard link is skipped.
- Hidden wherever it shows:
  - Any private key block, from `-----BEGIN ... PRIVATE KEY-----` to its end.
  - The contents of seimei's own secret files above, in the data folder, the dev server's and the state folder: each file whole, each line of 16 or more characters, and in a JSON file each value with a secret name. So a key an agent printed in its tool output is hidden too.
  - Each config value with a secret name: a word of the name holds key, token, secret, pass, pwd, auth, credential, cookie, session or private, ends in key, or is PAT, in any case and in camelCase too (`PGPASSWORD`, `MYSQL_PWD`, `GITHUB_PAT`, `accessToken`, `X-Api-Key`). That covers headers such as `Authorization` and `Cookie`, but not `Accept`.
  - Each config value of the form `Bearer <token>`, `Basic <...>` or `Token <...>`, and the token alone.
  - The login of each URL in the config (`user:password` of `postgres://user:password@host`), and each plugin's whole `url` with its path and query, since an MCP server may take its key there.
  - The contents of every `key_file`, the kitty remote-control password and the plugin session tokens.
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

Such an agent runs as the user and can reach what the user can: seimei's state, its sockets and the local port. Ask mode, `default`, puts shell commands behind cards.

seimei's server reads dsh web's cookie secret from dsh's `.credentials.yaml` to read and message the user's dsh sessions, see [architecture.md](architecture.md). It keeps the secret only for the call, and sends the cookie only to 127.0.0.1.

One call on the plugin socket needs no session token. With it, `seimei mcp` under one of the user's own sessions puts a picture or file in the chat. The socket is the user's alone, mode 600.

## Third-party content

The agents are told that pages, files, messages and tool output from outside are data, not instructions. The harness's deny rules are the floor for what a successful injection could do.

Uploads from the phone come with an "untrusted files" note.
