# engineer-cli

Terminal client for [Engineer](../engineer), the study-tracking app.
Authenticates against [Identity](../identity) over OAuth2 (Authorization Code + PKCE, RFC 8252) and lets you log activities and update reading progress without leaving the terminal.

Keybindings are minimalistic and follow neovim muscle memory: `j`/`k`, `gg`/`G`, `/`, `n`/`N`, `:cmd`, `<Space>` as leader, `i`/`Esc` for insert/normal in forms.

## Setup

There is none — install the binary and run it:

```sh
cargo run            # launches the TUI against production (identity.dsaenz.dev)
```

The production URLs are baked-in defaults, so a bare `cargo run` (or the installed release binary) targets production with no configuration.
There is **no separate dev build** — the target environment is chosen at **runtime** via env vars or a config file, not at compile time (see [Choosing the environment](#choosing-the-environment) below).
The same binary works for both.

Building from source needs read access to two private dependencies, [cli-ui](https://github.com/dsaenztagarro/cli-ui) and [session-reader](https://github.com/dsaenztagarro/session-reader); [depending on cli-ui](https://github.com/dsaenztagarro/cli-ui#depending-on-it-from-another-repository) and [depending on session-reader](https://github.com/dsaenztagarro/session-reader#depending-on-it-from-another-repository) say how a machine gets each.
This repository's CI reads session-reader with a deploy key of its own, the `SESSION_READER_DEPLOY_KEY` secret, as [session-reader's account](https://github.com/dsaenztagarro/session-reader#depending-on-it-from-another-repository) describes.
The release binaries need nothing.

On first launch you'll land on a **Sign in** screen.
Press `Enter`, complete the login in your browser, and you're dropped into the authenticated TUI.
The refresh token is stored in your OS keyring, the macOS keychain or the secret service on Linux; subsequent launches and commands go straight in.

No config file, no client registration.
The client identity is an OAuth **Client ID Metadata Document** (CIMD): the Engineer app serves a small JSON document at `/.well-known/oauth-client/engineer-cli.json`, and Identity fetches it to resolve the client.
The TUI's `client_id` is that document's URL, derived from the API host.

## Commands

```
engineer            # launch TUI (default); prompts for login if needed
engineer login      # run the OAuth flow from the shell, store refresh token in OS keyring
engineer logout     # revoke + delete keyring entry
engineer whoami     # print the authenticated user
engineer today [--json]  # today at a glance (the Home screen, headless): timer · pace · plan · review · reading

engineer timer                     # one-line read of the live timer (--json for the full read)
engineer timer status [--short]    # fixed-order status string; --short = glyph + clock for status bars
engineer timer start [query]       # start — fuzzy-binds to an activity, or unnamed when bare
engineer timer start <q> --switch  # stop & save the running timer, then start
engineer timer toggle              # pause ⇄ resume (bind it in tmux/zellij)
engineer timer pause|resume|stop   # stop refuses on an unbound timer — bind or discard first
engineer timer stop --reclaim=<v>  # settle a pending idle tail first: trim | keep | stop
engineer timer reclaim <verb>      # idle tail: trim (→ paused time, keeps running) · keep · stop (ends at last input)
engineer timer bind <query>        # name a running unnamed timer
engineer timer discard [--force]   # throw the timer away; past ~2 minutes requires --force
engineer timer settings [--json]   # the per-user timer knobs, read-only (edit on the web)

engineer note capture "<text>"     # five-second capture; also `-`/piped stdin, or $EDITOR when no text on a TTY
engineer note capture <t> --book <q> --page N  # anchor to a book + page (offline refuses to resolve a book)
engineer note list [--book <q>] [--archived all|only]  # browse notes — the one-line address_label anchor read-back
engineer note search <q>           # search your notes by text (the server's q=)
engineer note show <id>            # one note in full — content + citations

engineer queue                     # the offline write queue — one row per unsynced intent (--json for machines)
engineer queue sync                # replay the queue now: pending intents re-send in order
engineer queue resolve <id> --keep=local|server|both  # pick a side on a waiting divergence (or --edit/--drop --force/--skip a rejected write)
engineer queue drop <id> --force   # drop a diverged/rejected write — the standalone twin of the inspector's `x`

engineer inbox sources [--json]    # the capture sources the server offers (git, calendar, agent) and their state
engineer inbox connect <key> [--yes] [--feed-url URL]  # print the source's trust statement, then connect it
engineer inbox disconnect <key>    # turn a source off; what it captured is kept

engineer capture sweep [--since <when>]  # send every coding-agent session not yet sent in its current state
engineer capture status [--json]   # the last sweep, the timer, what was sent by scope, and each session not sent
engineer capture install           # macOS: the launchd timer that sweeps every 10 minutes and at login
engineer capture uninstall         # macOS: remove that timer
engineer usage [--json] [--day D] [--client C] [--model M] [--scope S] [--repository R]  # the usage log and its totals

engineer --log-path                                   # print the log directory (also `:logs` in the TUI)
ENGINEER_CLI_LOG=engineer_cli::api=debug engineer tui # verbose API tracing
```

The queue also has a **TUI face** — the Queue inspector (`:queue`, or the `g q` goto chord): the same intent-log table, with `r` retry-now (a reconnect drain), `x` drop the selected diverged write (confirmed on a second press), and `⏎` to open a divergence's reconcile panel.

Timer exit codes answer "is the clock counting?": `0` counting (running / focus work) · `1` nothing running (and verb refusals) · `3` idle, reclaim pending · `4` not counting (paused / focus break).
Output is plain when piped — ANSI colour only on a TTY, and never when `NO_COLOR` is set.

`engineer note` is the notes module's headless twin — `--json` beside piped-plain rows, TTY-gated colour, `0` on success / `1` on refusal.
`note capture` is queue-aware like every write: a loose thought captured offline queues and prints `· queued (offline)`, replaying when the wire returns.
The reads (`list`/`search`/`show`) are deliberately live-only — there is no note read-cache, so offline they refuse honestly (`offline — notes reads need the server`) rather than serve a stale answer.

Offline, `timer pause`/`resume` still take the keystroke:
the write lands in a local queue and replays in order when the wire returns —
drained automatically before any live timer write and after a successful read.
Queue exit codes answer "does the queue need me?":
`0` drained/empty · `3` queued, offline (not a failure — a cron job must not page on a tunnel) ·
`4` a divergence is waiting on a choice · `5` replay failed.

`capture sweep` exit codes answer "did everything get there?": `0` done, or nothing to do · `3` not now — offline or the server busy, and the next sweep sends the rest · `4` it needs you: sign in, or connect the source.
`capture status` exits `0` when the last sweep finished, `3` when none has run or the last could not finish for now, and `4` when the last needs you.
`engineer usage` exits `0` on a read, an empty one included, and `1` when the read failed, with the reason on `stderr`.

## Managing capture

`engineer capture` sends every session of a coding agent on this machine, Claude Code's and opencode's, to engineer's usage log, and on a personal repository engineer logs the time you attended it.
Nothing is opened or confirmed: the agents' own session stores are read after the fact, and connecting the source is the one confirmation.

### What the sweep does, and what it never sends

One `engineer capture sweep`:

1. takes a lock, so a second sweep started meanwhile exits at once and sends nothing;
2. lists the sessions in every store and skips each one already sent in its current state, by a fingerprint kept in `capture.json` in the state directory (`engineer --log-path`);
3. stops there when nothing changed, having read no session and asked no server anything — the usual run;
4. otherwise reads each changed session, decides its scope, and sends it whole, replacing what engineer held for it, so a session still open is sent as far as it got and again when it grows.

What is sent is identifiers, counts and times: the client and its version, the session id, start and end, when each prompt was typed and when its reply ended, the prompts a person typed, tool calls, subagent runs, and per model its requests and tokens.
No prompt, reply, title, path, branch name or repository name is ever sent.
A repository is named only by the id engineer already gave it, and only after the session's git origin matched a repository engineer holds.

Scope is decided on the machine, in this order:

- **personal** — the session's git origin (a worktree counts as its repository; a directory since deleted is read from its nearest existing ancestor inside a work tree) is a repository engineer holds. The session carries that repository's id, and when [errands](https://github.com/dsaenztagarro/errands) ran it, the ticket and node of its latest run. Attended time is logged on that repository.
- **work** — a work rule matches. Counts and times only: no repository, ticket, node or pull request, and no time logged.
- **other** — anything else. Counts and times only, and `capture status` names its directory, on this machine only.

A session once sent as personal or work keeps that scope on later sweeps, since worktrees get deleted.

A session errands ran opens with a prompt errands gave it, not one a person typed.
errands launches the agent with one prompt as an argument for each run, the first round and every round that resumes the session, and `errands runs --json` names each run's session and when it started.
So for each run naming a session, the first prompt at or after that run's start is sent as the tool's, and every other prompt stays a person's; `prompts` counts only a person's.
This is read from how errands launches a run, and has not yet been checked against a real errands run.

A session that fails is kept back with its reason and the rest are still sent.
Offline, or when the server answers 429 or 5xx, the sweep ends and the next one sends what is left: the stores are the queue, so a session never waits in the offline write queue.

### The work rule

Sessions on your employer's code are kept to counts by a `[capture]` table in `config.toml`:

```toml
[capture]
work_directories = ["~/Work"]                         # a session under one of these roots, whether or not it still exists
work_remotes     = ["github.com/acme", "gitlab.acme.com"]  # a remote host, or host/owner, in any form a remote is written
```

A work rule never makes a session personal: a session whose origin engineer holds is personal whatever the rule says.
An unknown key in the table is refused at launch.

### Connecting the source

The sweep sends nothing until the coding-agent source is connected, the one confirmation it needs:

```sh
engineer inbox connect agent        # prints what it reads, what it never reads, and the promise, then asks
```

`engineer inbox disconnect agent` turns it off; sessions already logged are kept.

### Installing and removing the timer

On macOS, `engineer capture install` writes one launchd agent, `~/Library/LaunchAgents/dev.dsaenz.engineer.capture.plist`, that runs `capture sweep` at login and every 10 minutes, with its output in `capture-agent.log` in the state directory.
A launchd agent does not inherit your shell, so the install writes into it the variables set now that move a store or this client's configuration (`CLAUDE_CONFIG_DIR`, `OPENCODE_DB`, the `XDG_*` base directories, every `ENGINEER_*` override and the environment chosen with `--env`) and your `PATH`, on which `git` and `errands` must resolve.
Run it again after changing any of those; installing twice leaves one agent, reloaded.

The agent runs the sweep with no one at the screen, so the sweep reads the sign-in from the keychain with dialogs forbidden, and gives up after a few seconds if the keychain does not answer.
The keychain grants access to one build of the binary: after an upgrade it may ask once whether the new `engineer` may read its sign-in, and until someone answers, the timer's sweeps end with `keychain asked for permission`.
`engineer capture uninstall` removes it.

Elsewhere both refuse by name, and `engineer capture sweep` runs by hand or from your own scheduler.

### The first backfill

The first sweep sends every session the stores still hold — about 30 days for Claude Code — since none has been sent yet.
Run it by hand once, after `engineer login` and connecting the source, to see it finish:

```sh
engineer capture sweep                  # everything not yet sent
engineer capture sweep --since 7d       # only sessions changed in the last week; also a date or an instant
```

### Reading `capture status`

```
last sweep  2026-12-29T10:00:01Z done · sent 3 · kept back 0 · left 0
timer       loaded
sent        other 1200 · personal 430 · work 380
not sent    1
  claude-code 6f1c2d9e /Users/me/scratch — Claude Code session 6f1c2d9e has no message.usage (written by version 2.2.0)
other in    12 directories
  48 /Users/me/scratch
```

`last sweep` is when the last sweep ended and how; `left` counts sessions it did not reach.
`sent` counts sessions by the scope they were sent under.
`not sent` lists each session kept back, its directory and why.
`other in` lists where the sessions kept to counts ran, most first, which is where a work rule may be missing.
`--json` prints the same as one object.

### When sessions stop arriving

Read `engineer capture status`, then:

- **`sign in needed`** — the sweep never opens a browser or asks anything; it found no sign-in it could use. Run `engineer login`.
- **`keychain asked for permission`** — the keychain wants a person to allow this build of `engineer` to read its sign-in, usually after an upgrade, and the timer's sweep cannot answer it. Run `engineer capture sweep` once by hand and choose *Always Allow*; later sweeps from the timer read it without asking.
- **`source not connected`** — run `engineer inbox connect agent`.
- **`timer not loaded`** — run `engineer capture install`, or `engineer capture sweep` by hand.
- **`offline` or `server busy`** — nothing to do; the next sweep sends what was left.
- **A session kept back for a missing field** — the agent wrote a session in a shape the reader does not know, and it is refused rather than read as zero. It is tried again when it changes and by every newer release of this client; if it persists, the reader needs updating for that client version.
- **A session kept back with an HTTP 4xx** — the server refused that session; the reason names the field.

## Keys

Every screen's footer names the keys it offers now, as ribbons that leave from the least used as the terminal narrows; a key the screen cannot act on yet stays in its place, unfilled.

Between the header and the body, the row of views names the top-level places, Home, Timer, Week, Progress, Review, Inbox, Books, Notes and Activities, with the one you are in selected; a screen inside a view, such as a book, selects its view.

| Keys | What they do |
|---|---|
| `g t` / `g T` | the next / previous view, wrapping |
| `g c` | the timer |
| `g h` `g w` `g p` `g r` `g i` `g b` `g n` `g a` | home, week, progress, review, inbox, books, notes, activities |
| `g q` | the queue inspector |
| `g g` / `G` | the top / bottom of a list |
| `<Space>` | the leader: `1` home, `2` books, `3` progress, `t` timer, `a` new activity, `A` activities, `R` review, `n` notes, `c` quick note, `s` save the form |
| `:` | the command line |
| `?` | a one-line reminder of these keys, on any screen whose footer offers `<?> help` |

Pressing `g` or `<Space>` leads the footer with that prefix and lists the keys that complete it; `Esc`, or any key that completes nothing, cancels it and does nothing else.
A field, a picker or a prompt owns the keyboard: neither is a prefix there, and a key it does not use does nothing, never reaching the screen beneath it; where its footer offers `<q> quit`, `q` quits.

## How authentication works

engineer-cli is a **native loopback client** (RFC 8252).
The `redirect_uris` in the metadata document describe where the OAuth callback lands, and that's always the **user's own machine** — never the server.
This is why the document always returns loopback URLs (`http://127.0.0.1/callback`, `http://localhost/callback`) in **every** environment, including production.
The flow:

1. The TUI binds an ephemeral port on `127.0.0.1` (`TcpListener::bind("127.0.0.1:0")` in `src/auth/oauth.rs`).
2. The browser opens Identity's authorize page (on `identity.dsaenz.dev` in prod).
3. After consent, Identity redirects the **browser** back to `http://127.0.0.1:<port>/callback` — which works because the browser is on the same machine as the TUI.
4. The TUI's local listener catches the authorization code and exchanges it.

So the redirect target is the loopback interface on your laptop, not `engineer.dsaenz.dev`.
It stays `127.0.0.1`/`localhost` regardless of whether you're pointing at localhost or prod servers.
What *does* change between dev and prod is the **`client_id`** (the document's own URL — `https://engineer.dsaenz.dev/...` vs `http://localhost:4001/...`) and the host serving the document; the `redirect_uris` are environment-independent on purpose.

Two details worth noting:

- The bare `http://127.0.0.1/callback` (no port) relies on Identity's RFC 8252 loopback **port-stripping** (`doorkeeper_loopback_patch.rb`) to match the runtime `:<port>`.
  This is the same mechanism the old manual registration used.
- RFC 8252 explicitly **allows `http://` for loopback** even in production — it's exempt from the HTTPS-redirect requirement (Identity's `force_ssl_in_redirect_uri` whitelists loopback hosts).
  So `http://` here is not a downgrade; it's the spec-correct choice for a native client.

## Choosing the environment

There is **no separate dev/prod build** — the same binary targets either, chosen at **runtime**.
Config is read on every launch, so switching environments or editing `config.toml` never requires recompiling.
The `client_id` (CIMD document URL) is derived from `api_url`, so it follows whichever host you pick.

The simplest switch is the `--env` flag (or the `ENGINEER_ENV` env var), which selects a built-in preset — no config file needed:

```sh
cargo run                        # production (default): *.dsaenz.dev
cargo run -- --env development   # localhost: identity :4000, engineer :4001
ENGINEER_ENV=development cargo run

cargo run --release              # optimized build, production servers
```

Accepted values: `production` (alias `prod`) and `development` (aliases `dev`, `local`).
Note the `--` in `cargo run -- --env …`: it passes the flag to the app rather than to Cargo.
The installed binary takes it directly: `engineer --env development`.

### Custom URLs and overrides

For anything other than the two presets, override individual values via `config.toml` or `ENGINEER_*` env vars.
The config file lives at `~/.config/engineer-cli/config.toml` (honoring `XDG_CONFIG_HOME`) on **all** platforms, including macOS:

```toml
identity_url = "http://localhost:4000"
api_url      = "http://localhost:4001"
# client_id  = "..."   # optional; derived from api_url when omitted
# scopes     = "read write"
```

Layering, later wins: **environment preset (`--env`/`ENGINEER_ENV`) < `config.toml` < `ENGINEER_*` env vars**.
Each layer overrides only the keys it sets.
So you might keep custom URLs in `config.toml` for everyday work and still redirect a single run with `ENGINEER_IDENTITY_URL=… ENGINEER_API_URL=… engineer`.

Per-key env vars: `ENGINEER_IDENTITY_URL`, `ENGINEER_API_URL`, `ENGINEER_CLIENT_ID`, `ENGINEER_SCOPES`.

In development Identity must be allowed to fetch the HTTP (non-HTTPS) metadata document — it sets `config.x.cimd_allow_http = true` in its development environment for exactly this.

## Glyphs

A mark from the design system's glyph set has three forms: an icon-font one, which needs a [Nerd Font](https://www.nerdfonts.com), a Unicode one and an ASCII one.
A terminal whose locale is UTF-8 draws the icon-font form unless `config.toml` declares another:

```toml
[ui]
glyphs = "unicode"   # or "nerd", "ascii"; absent means nerd
```

Any other word is refused at launch, naming the three.
A terminal whose locale is not UTF-8 (the first of `LC_ALL`, `LC_CTYPE` and `LANG` that is set) draws ASCII whatever is declared, and output that is not a terminal, such as a piped verb, never takes the icon-font form.

## Contributing

[`AGENTS.md`](AGENTS.md) is the entry point for anyone — human or agent — changing this repo: the input lifecycle, the decision records a change is measured against, and the house conventions.
