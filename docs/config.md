# Configuration

seimei reads `~/.config/seimei/config.toml`, and every key is optional. `config.example.toml` is a commented template of the common keys.

You can also edit non-secret settings from Settings -> Server config in the web UI or the Android phone app. The server validates edits before saving atomically (mode 600, with a `.bak` copy) and leaves secret fields and files untouched on disk. Theme changes apply live, and other sections take effect after a server restart.

## Keys

The table lists each section's keys, their defaults and what they set. Notes on some keys follow the table.

| section | key | default | what |
|---|---|---|---|
| `[server]` | `port` | 8417 | the port on 127.0.0.1; `--dev` uses port + 1 |
| | `origin` | `http://localhost:8417` | the HTTPS address phones and browsers use |
| | `name` | `meimei` | user-facing name shown in the web UI, apps and notifications |
| | `web` | `true` | `false` runs only the plugins, without the phone server |
| | `adb` | 5590 | the watch's adb relay ([watch-adb.md](watch-adb.md)); 0 is off |
| `[theme]` | `preset` | `catppuccin` | `catppuccin`, `rose-pine`, `gruvbox`, `nord`, `material-you`, or `oled` |
| | `mode` | `system` | default color mode: `system`, `light` or `dark` |
| | `accent` | `mauve` | Catppuccin accent name, or `#RGB`/`#RRGGBB` hex accent |
| | `primary` | none | `#RGB`/`#RRGGBB` hex accent for both sides |
| | `seed` | `#6750a4` | default Material You seed (`#RGB`/`#RRGGBB`) |
| | `name` | `Custom` | picker label when custom colors are set |
| `[theme.dark]`, `[theme.light]` | palette tokens | base preset | per-side hex overrides, `label`, and `tints` |
| `[dispatcher]` | `model` | `[models] work` | the dispatcher's model |
| | `effort` | the CLI's settings | its reasoning effort: low, medium, high, xhigh or max |
| | `name` | `seimei` | its session's name in Claude Code's registry |
| | `cwd` | `~` | its working folder |
| | `compact_window` | 400000 | tokens at which its context compacts |
| | `harness` | `claude` | Claude Code, or `acp:<name>` for an `[agents]` entry |
| `[models]` | `work` | `opus` | real work, and the default shikigami model |
| | `routine` | `sonnet` | routine jobs |
| | `quick` | `haiku` | lookups, and every shikigami's own subagents |
| | `context` | `1m` | the most context a shikigami gets |
| | `fable` | `claude-fable-5-2` | the model behind the `fable` choice |
| `[host]` | `about` | `computer` | how prompts name the machine |
| `[sessions]` | `terminal` | see below | the terminal a session opens in for the user |
| `[memory]` | `dir` | `~/memory` | markdown memory folder searched by `memory_search` alongside `notes.md` |
| `[approvals]` | `dispatcher` | `default` | the dispatcher's permission mode |
| | `shikigami` | `default` | the permission mode and ceiling for shikigami |
| | `deny_paths` | `[]` | extra paths no agent may read or edit |
| `[plugins]` | `enabled` | `[]` | the plugins to load |
| `[plugins.homeassistant]` | `url` | none | Home Assistant's address |
| | `token_file` | `~/.config/seimei/homeassistant-token` | its long-lived access token |
| | `ca_file` | none | a PEM file of certificates to trust for it |
| | `access` | `[]` | more entities that let someone in, such as `switch.gate` |
| `[plugins.proxmox]` | `url` | none | Proxmox VE's `https://` address |
| | `node` | none | the node's name, such as `pve` |
| | `token_id` | none | the API token's id, such as `seimei@pve!seimei` |
| | `token_file` | `~/.config/seimei/proxmox-token` | the API token's secret |
| | `fingerprint` | none | the SHA-256 fingerprint of its certificate |
| | `ca_file` | none | a PEM file of certificates to trust for it |
| | `own` | `[]` | the ids of the guests seimei runs on, never powered |
| | `confirm` | `true` | wait for a card before power actions and snapshots |
| `[plugins.pbs]` | `url` | none | Proxmox Backup Server's `https://` address |
| | `token_id` | none | the API token's id, such as `seimei@pbs!seimei` |
| | `token_file` | `~/.config/seimei/pbs-token` | the API token's secret |
| | `fingerprint` | none | the SHA-256 fingerprint of its certificate |
| | `ca_file` | none | a PEM file of certificates to trust for it |
| `[plugins.uptimekuma]` | `url` | none | Uptime Kuma's address |
| | `token_file` | `~/.config/seimei/uptimekuma-token` | an API key, which reads the metrics |
| | `username` | none | Kuma's login, without 2FA, to change monitors |
| | `password_file` | `~/.config/seimei/uptimekuma-password` | that login's password |
| | `ca_file` | none | a PEM file of certificates to trust for it |
| `[plugins.t3code]` | `url` | none | T3 Code's external MCP URL |
| | `token_file` | `~/.config/seimei/t3code-token` | bearer token for the T3 Code MCP server |
| | `ca_file` | none | a PEM file of certificates to trust for it |
| | `settled` | `false` | include settled threads in the Sessions list |
| `[workers]` | `harness` | `claude` | default shikigami harness when summon names none |
| `[agents.<name>]` | `command`, `args`, `env` | none | an ACP or Codex agent for sessions |
| | `protocol` | `acp` | `codex` for `codex app-server` |
| | `model` | none | default ACP model id set on session open |
| | `models` | `[]` | ACP model ids summon and tune may pick |
| | `account_command` | none | a helper that picks the login account per session |
| `[ntfy]` | `url` | none | ntfy server base URL |
| | `topic` | none | ntfy topic name to publish to |
| | `token_file` | none | file with a Bearer token for protected topics |
| | `click_url` | `[server] origin` | URL opened when tapping a notification |
| | `enabled` | `true` | turn ntfy off while keeping its keys |
| `[asr]` | `mode` | `transcribe` | `transcribe` for text, or `voice_note` for native WAV |
| | `google_key_file` | none | direct Gemini API key for live streaming (`gemini-transcribe-live-1`) |
| | `google_model` | `gemini-transcribe-live-1` | direct Google live transcription model |
| | `google_url` | Gemini Live WebSocket | direct Google `BidiGenerateContent` WebSocket endpoint |
| | `key_file` | `~/.config/seimei/openrouter-key` | the OpenRouter key for dictation |
| | `url` | `https://openrouter.ai/api/v1` | OpenRouter's API, for dictation and direct voice calls |
| | `model` | `microsoft/mai-transcribe-2` | the OpenRouter transcription model |
| | `fallback` | `mistralai/voxtral-mini-transcribe-3-0` | the model that gets the call when the first fails |
| | `language` | `en` | the spoken language |
| | `vocab_max` | 100 | the most terms sent with a clip (up to 1000) |
| | `zdr` | `false` | use only providers that keep no data |
| | `deny` | `[]` | words and globs never sent |
| `[asr.sources]` | `chat`, `names`, `board`, `window`, `draft`, `auto` | all `true` | one switch per source of the word list |
| `[voice]` | `on` | `false` | voice mode, see [voice.md](voice.md) |
| | `engine` | `phonic` | `direct`: the dispatcher answers, see [voice-direct.md](voice-direct.md) |
| | `native_audio` | `false` | send turn WAV straight to the dispatcher (zero ASR) |
| | `end_native_ms` | `1400` | silence in ms that ends a turn in native-audio mode |
| | `google_tts_model` | `gemini-3.8-flash-lite-tts` | direct Gemini TTS model |
| | `google_tts_voice` | `Zephyr` | direct Gemini prebuilt or designed voice id |
| | `google_tts_instructions` | empty | optional style instructions for direct Gemini TTS |
| | `google_tts_url` | `https://generativelanguage.googleapis.com` | direct Gemini TTS API base |
| | `google_key_file` | none | optional Google key override for TTS (defaults to `[asr] google_key_file`) |
| | `tts_model` | `heygen/heygen-voice-1-turbo` | direct mode's speech model on OpenRouter |
| | `tts_voice` | `bram` | its voice |
| | `tts_instructions` | empty | optional style instructions for OpenRouter TTS |
| | `heygen_voice` | empty | a HeyGen account's voice; empty to skip HeyGen |
| | `heygen_model` | `heygen-voice-1-turbo` | HeyGen's speech model |
| | `heygen_key_file` | `~/.config/heygen/api_key` | the HeyGen API key |
| | `heygen_url` | `https://api.heygen.com` | HeyGen's API |
| | `tts_fallback` | `true` | fall back to HeyGen or OpenRouter when primary TTS fails |
| | `end_finished_ms` | 1200 | the silence that ends a turn whose words sound finished |
| | `end_trailing_ms` | 2500 | the silence that ends a turn whose words trail off |
| | `near_db` | 15 | how far under the user's level speech is someone else's |
| | `floor_db` | -60 | the least level of the user's voice, in dBFS |
| | `key_file` | `~/.config/phonic/api_key` | the Phonic API key |
| | `url` | `wss://api.phonic.ai/v1/sts/ws` | Phonic's conversation socket |
| | `model` | `phonic-1` | the speech-to-speech model |
| | `voice` | Phonic's default | the voice id |
| | `turn_taking` | `eager` | how soon the partner takes its turn |
| | `intelligence_level` | `standard` | `high`: more capable, `standard`: faster |
| | `audio_speed` | 1.0 | how fast the partner talks, 0.5 to 1.5; see [voice.md](voice.md) |
| | `default_language` | `en` | the language a call starts in |
| | `additional_languages` | `[]` | more languages the partner hears and speaks, such as `["ru", "uk"]` |
| | `multilingual_mode` | `auto` | when the partner switches language, see below |
| | `idle` | 300 | seconds of silence before a call ends |
| | `sections` | all six | the pack's sections: `style`, `chat`, `board`, `work`, `notes`, `memory` |
| | `memory` | none | a folder with `MEMORY.md` and one `.md` file per memory |
| | `roots` | `[]` | folders `read_file` and `search_files` may read |
| | `keywords` | `[]` | more words for speech recognition |
| | `pronounce` | `{}` | words and how to say them |
| | `search_key_file` | `~/.config/seimei/openrouter-key` | the OpenRouter key for `search_web` |
| | `search_model` | `openai/gpt-4.1-mini` | the model that runs the search |
| | `search_url` | OpenRouter's chat completions | where searches go |

Notes on the keys:

- `origin` is behind HTTPS, see [reach.md](reach.md). It is also the passkey domain, and the only Host served besides localhost.
- A webhook watch rule's sender calls `<origin>/hooks/<id>`, so the origin must reach the internet, as a Cloudflare tunnel does. Tailscale serve reaches only the tailnet.
- `web = false` still runs the plugins, the GPU queue among them.
- `[server] name` and `[theme]` are returned unauthenticated on `/api/hello` so the login page can render them; avoid sensitive hostnames in `[server] name`.
- `[theme]` sets defaults for clients that have not picked their own theme or light/dark mode. A hex `accent`/`primary` or any override under `[theme.dark]` or `[theme.light]` builds a custom theme on top of `preset` and derives readable container and foreground tokens. Overrides accept any palette token from `web/themes/` (`surface`, `surface-low`, `container`, `primary`, `text`, `text-2`, `text-3`, `outline`, `ok`, `warn`, `error`, and their `on-*` and `*-container` pairs). Underscores work in place of hyphens, alongside shorthand aliases (`bg`, `fg`, `muted`, `border`, `accent`). Invalid colors or presets log a warning and are ignored.
- `[dispatcher] name` is `seimei-dev` with `--dev`.
- `compact_window` is 80% of `[models] context` when that is less than 400000.
- An ACP agent is one `[agents.<name>]` entry, picked as `harness = "acp:<name>"`. Examples are `command = "vibe-acp"` for Mistral Vibe or `command = "agy"` with `args = ["acp"]` for Antigravity CLI. It keeps its own login, and its permission requests become cards. The first entry that runs `agy` is also where the user's own `agy` sessions go on when adopted.
- Setting `model` on `[agents.<name>]` (or `[dispatcher] model`) calls ACP `session/set_model` on open. Setting `models` lets summon and tune pick among those model ids for shikigami on that agent.
- `account_command` on `[agents.<name>]` runs a helper each time a session opens, as `<cmd> env --account <auto|name> --json`. The helper answers the environment to inject and the variables to drop, so one agent config can draw on several logins. Summon's `account` option picks `auto` or an account name. The pick is saved on the worker's record, so a reconnect resumes on the same login. A helper that fails fails the session rather than silently using the default login; with no accounts enrolled, the default login applies.
- `[workers] harness` sets the default shikigami harness when summon leaves `harness` unset.
- `harness` takes the same values as summon's harness option. A Codex dispatcher is an `[agents.<name>]` entry with `protocol = "codex"`.
- On an ACP agent or Codex, `[approvals] dispatcher` works as for an ACP shikigami: seimei applies the mode, and what is left becomes a card. `compact_window` triggers an automatic fresh-session rollover after a turn on any harness that reports per-turn context usage (and also sets Claude Code's mid-turn compaction safety window). Idle rollover runs after 45 minutes idle at 40k tokens or when the system prompt changes, while `/new` triggers a rollover manually and `/compact` remains available for manual in-place compaction on Claude Code and Antigravity CLI. `model` sets `--model` on Claude Code, the thread model on Codex, or `session/set_model` on ACP.
- A changed `harness` starts a fresh session on the next start, seeded with the last handoff and the After compaction block.
- `model` takes opus, sonnet, haiku, fable or a full model id. seimei runs `fable` as `[models] fable`, since Claude Code's own alias may still name an older Fable.
- Without `effort`, the dispatcher gets the effort from Claude Code's settings (`effortLevel` and `modelSettings`). `effort` applies to Claude Code only.
- `context` takes 200k, 256k, 400k or 1m. For a Pro plan, `seimei setup` writes sonnet and 200k.
- `[sessions] terminal` opens a session the user takes over, as with "Open on server". It is a command line such as `foot -D {cwd} --title {title}`, and the session's command follows it. The default is `$TERMINAL`'s, else the first one installed of kitty, foot, alacritty, ghostty, wezterm, gnome-terminal, konsole and xfce4-terminal.
- `[approvals]` takes Claude Code's mode names, see [Permission modes](#permission-modes). Project threads inherit the dispatcher's default harness, model, effort, and permission mode when created and can override each setting per thread.
- `deny_paths` takes absolute paths or paths under `~`, with a trailing `/` for a folder. seimei's own secrets, which [security.md](security.md) lists, are always denied, and the list adds to them. Claude Code sessions get them all as Read and Edit deny rules.
- `[plugins] enabled` takes the built-in plugins `desktop`, `browser`, `computer`, `music`, `queue`, `watch`, `homeassistant`, `proxmox`, `pbs`, `uptimekuma` and `t3code`, and the names of external servers. `computer` drives other computers through the seimei desktop app, see [plugins.md](plugins.md#other-computers).
- `[plugins.<name>]` tables configure each plugin, see [plugins.md](plugins.md).
- `[plugins.homeassistant] access` takes entity ids. A service on one of them, or on a group that holds one, waits for the user's card.
- `fingerprint` in `[plugins.proxmox]` and `[plugins.pbs]` takes the fingerprint as Proxmox shows it, `AB:CD:...:EF`, in either case and with or without the colons. Without it, only a certificate a trusted CA signed for the url's host passes.
- Without a key in `[asr] google_key_file` or `[asr] key_file` the mic is not shown, see [asr.md](asr.md). `vocab_max` defaults to 100 and accepts up to 1,000 for Google and `keyterms` models.
- `zdr` sets OpenRouter's `provider.zdr`. Both default models have such a provider.
- With every `[asr.sources]` switch off, only the pins in `asr/words.txt` are sent.
- `[voice] roots` takes absolute paths or paths under `~`. The memory folder and seimei's `notes.md` are readable besides them. Without roots or memory there are no file tools.
- `[voice] voice` takes one of Phonic's voice ids, such as `grant`.
- `[voice] multilingual_mode` is `auto` to follow the language of each turn, `request` to switch when the user asks, or `initial` to keep the first turn's language. `auto` takes at most two additional languages: with more, calls use `request` and the log says so.
- `[voice] pronounce` is a table such as `{ HRX = "H R X" }`. Phonic takes plain respellings, no IPA.
- Without a key in `search_key_file`, the partner gets no web tools.
- `[ntfy]` sends approval cards, pings, watch pings and test notifications to an ntfy topic over HTTP. Set `chmod 600` on `token_file`; leave `click_url` empty (`""`) to omit the tap URL.

## Permission modes

The modes take Claude Code's names, and whatever an agent would ask in a terminal becomes a card. The shikigami mode is a ceiling: summon may pick only a stricter one, and only the user raises it, on a shikigami's page.

| mode | shown as |
|---|---|
| `default` | Ask |
| `acceptEdits` | Allow edits |
| `plan` | Plan first |
| `auto` | auto |
| `dontAsk` | Only what's allowed |
| `bypassPermissions` | Bypass |

In bypass nothing asks, except Claude Code's own safety checks. seimei blocks those without a card, for example "This shell -c script runs rm and could not be checked". Read [security.md](security.md) before you pick bypass.

## Command line

`seimei` with no command runs the server. Run every command on the server, as the user seimei runs as.

```
seimei, seimei serve         run the server (the default)
seimei --model NAME          serve with this dispatcher model for this run only
seimei setup                 the first run: config, password, service (safe to run again)
seimei update [--check]      install the latest signed release over this binary
seimei version
seimei --dev [--no-login]    local testing on port + 1 with its own state in ~/.local/share/seimei/dev
seimei passwd [--keep-sessions]   set the password; ends every session unless --keep-sessions
seimei passkeys [--clear]    list or remove passkeys
seimei pair                  a pairing code for the phone or desktop app
seimei devices [--revoke ID] list or unpair phones and computers
seimei logout-all            end every session
seimei lockdown              end every session, remove every passkey, unpair every phone and computer
seimei screen-password [--clear]  the screen lock password the desktop plugin types
seimei mcp                   an MCP server for your own sessions: show_image, send_file and show_artifact to the chat
```

## Pictures from your own sessions

Your own terminal sessions (Claude Code or Antigravity CLI) can show you an image, file or artifact in seimei's chat, marked with the session's name. It is opt-in: add `seimei mcp` as a user-scope MCP server once.

```
claude mcp add --scope user seimei-share -- seimei mcp
```

Use the full path of the binary if `seimei` is not on the PATH Claude Code sees. New sessions then have `show_image`, `send_file` and `show_artifact`; the dispatcher hears about each picture, file or artifact.

The server reaches seimei through `plugins.sock` in seimei's data folder, or `SEIMEI_SOCKET`. seimei names the session by the server's process tree, so it needs no token. A caller that is not under one of your sessions is refused. seimei's own sessions load your user-scope servers too, but there it lists no tools, since they have their own. `claude mcp remove --scope user seimei-share` undoes it.

## The kitty bridge

The kitty bridge lets the page type into your own terminal sessions (Claude Code, Mistral Vibe and Antigravity CLI) in kitty. It also answers Claude Code questions there, and `seimei setup` offers it when kitty is installed.

Setup writes `kitty-rc.conf` in seimei's data folder. It holds a password that allows only `ls`, `send-text`, `send-key` and `get-text`. Then kitty.conf gets three lines:

```
allow_remote_control password
listen_on unix:${XDG_RUNTIME_DIR}/kitty-{kitty_pid}
include ~/.local/share/seimei/kitty-rc.conf
```

Without the bridge, seimei's server writes a message from the page to the session's Claude Code inbox, as SendMessage would. A session in another permission mode than the dispatcher's holds it until you allow it in its terminal. The session's questions are then answered on the server.

## Notification keys

seimei pushes to the iPhone app, and to an Android build with Firebase, only with the push service's key in its data folder, `~/.local/share/seimei`. No config key names these files.

| file | what |
|---|---|
| `apns/key.p8` | the APNs auth key, as Apple gives it |
| `apns/apns.json` | the team, the key and the iPhone app it sends to |
| `firebase/service-account.json` | the Firebase service account, see [install.md](install.md#your-own-build-with-firebase-fcm) |

- `apns.json` is `{"team_id": "...", "key_id": "...", "topic": "..."}`, where `topic` is the app's bundle id.
- The APNs key is made in the Apple Developer account under Certificates, Identifiers & Profiles, then Keys, with Apple Push Notifications service (APNs) on. The Key ID is shown with the key and the Team ID under Membership.
- `chmod 600` the key files. The default `deny_paths` holds `apns/` and `firebase/`.
- A development build of the iPhone app registers with Apple's sandbox, and seimei sends to it there.
- Without both `apns/` files, iPhones get no pushes.
- Apple and Google see the title and body of each push they carry. Web Push encrypts them for the phone.

## Environment

The sessions get seimei's environment as is, so seimei uses each harness's login however you set it up. For Claude Code that can be `claude login`, an API key or `apiKeyHelper`.

- `CLAUDE_CONFIG_DIR` sets Claude Code's config dir, with the sessions registry and transcripts.
- `SEIMEI_CLAUDE` is the Claude Code executable to run. The default is `claude` on PATH, and the tests point it at a fake.
- `SEIMEI_WEB` serves the web page from a folder instead of the copy in the binary. Edit `web/` and reload, with no rebuild.
- `SEIMEI_INIT` is `systemd` or `openrc` and overrides the init check, which looks at `/run/systemd/system`.

The init check picks the service `seimei setup` writes. It also picks how the queue plugin tells agents to start desktop apps. With systemd that is `systemd-run`. Without it, the compositor's spawn is used on niri, Hyprland or sway, else `setsid -f`.
