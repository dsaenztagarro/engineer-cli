# Terminal surface

**Status:** Accepted · **Decision log:** [#210](https://github.com/dsaenztagarro/engineer-cli/issues/210)

How the client speaks: the TUI and its headless twins, the three tiers every message lands in, one spelling per outcome, where prose is written, the token pipeline every colour and glyph comes from, which form a glyph is drawn in, and the frame every screen sits in: its footer, its two prefixes and its views.

## Context

This client has two faces over one domain: an interactive TUI and a set of non-interactive verbs.
The cheap way to build the second is to let each verb invent its own output and add a one-shot only when someone asks.
That is how a CLI ends up unscriptable: a status line whose columns move between releases, ANSI escapes in a pipe, an exit code that means "it printed something", and a refusal that reads differently on `stderr` than the same refusal does on screen.
The terminal's advantage is that its output composes — into `jq`, git hooks, a zellij or tmux status bar ([scope](scope.md), criterion 5) — and that advantage only exists if the composable form is a contract, not a courtesy.

Every message the client shows has a scope and a lifetime.
A screen that sends an empty list when its read fails makes "the server is down" and "you have no books" render identically, which is the most common way a terminal UI lies.

A TUI is a character grid with a one-line input idiom.
A multi-line prose editor with the user's own keymaps, undo, syntax and muscle memory already exists — it is their `$EDITOR` — and `git commit` established the pattern for handing off to it.

A palette hand-adapted from a design token file drifts silently, and CSS to 256 colours is lossy: contrast has to be measured where the palette is authored.
A glyph has the same problem and one more: no terminal reports whether it has an icon font, so the form a mark is drawn in has to be a rule, not a guess.

## Decisions

### Every read has a headless twin, in the same slice

Every read the TUI shows also exists as a non-interactive one-shot, and every verb inherits five obligations:

1. **A machine form and a pipe form.** `--json` emits a stable object. The bare/`status` form emits a **stable, field-ordered plain line** whose column order never changes and which uses `-` placeholders for absent fields, so `awk`/`cut` scripts do not break. Where a status-bar reduction makes sense, a `--short` form carries it (`short_status`).
2. **TTY-detected output.** Colour is applied only on a terminal and never when piped, and a pipe never receives the icon-font form of a glyph.
3. **`NO_COLOR`-respecting.** `NO_COLOR` turns colour off and moves nothing else.
4. **Meaningful exit codes.** Codes answer one question about the domain, not "did it print". The timer's answer *is it counting?* — `0` counting · `1` nothing running · `3` idle, reclaim pending · `4` not counting (paused / focus break). Write verbs exit `0` on success and `1` on refusal, with the reason on `stderr`.
5. **Never a silent divergence from the screen.** The refusal a verb prints and the notify tile the screen shows for the same mistake are one spelling of one outcome.

Whether to colour and which glyph form to draw are each decided once, from their own inputs, and reach every painter as one value; no verb tests the terminal, `NO_COLOR` or the locale again.

The twin is half the feature, not a follow-up: a ticket that adds a read ships the screen, the `--json`, the plain line, the exit codes and the shared copy in one slice.
Growth is additive — a new dimension is a new *field*, never a new shape; the offline write side added one `queued` flag to existing payloads rather than a second output format.
`src/timer_cli.rs` is the reference implementation: a new verb is written by reading it, not by inventing a shape.
Review is the deliberate exception: its loop is rate-and-advance, inherently interactive, and a one-shot would have no job to do. Every *read* has a twin; a screen whose value is entirely in the interaction does not manufacture one.

### The command palette is the third face of the same grammar

`:timer start` degrades to the identical `engineer timer start`; the `:` verb and the shell verb are one muscle, not two.
A new headless verb gains its palette row, and a palette verb that has a shell twin must not drift from it.

### One outcome has one spelling, from `src/messages.rs`

The wording is identical across the TUI tile, the inline panel line, and the headless `stderr`, so a script greps exactly what the screen shows.
A twin that must match a screen calls the same function: `messages::not_authenticated()` is the single source of the auth refusal, and `messages::fail_reason` describes a failed read for both the panel and its CLI twin.
The same *outcome* shares one spelling; a different outcome does not. A verb-specific offline refusal — `offline — can't resolve "{q}"; start bare or retry online` — tells the user exactly how to proceed, which is a different and better outcome than a generic refusal, so it is not flattened into `messages::offline(verb)`. That entry remains for the plain case, where there is nothing richer to say.

### A verb that cannot complete offline refuses with the way forward

It prints the refusal on `stderr` rather than synthesizing a result.

### Every message lands in exactly one of three tiers, chosen by scope and lifetime

```
Tier 1  footer notify tile   cli_ui           transient - a keystroke's outcome
Tier 2  inline panel state   ui::panel        persistent - one region's read failed
Tier 3  blocking screen      ui::blocking     persistent - whole screen unusable
        search states        ui::search       query-in-title, highlight, n/N
        one spelling         crate::messages  fail_reason / load_failed / offline / ...
```

The notify tile is cli-ui's, which takes the time it has been up from the application; the other atoms live in `src/ui/`, and every screen and the quick-capture overlay adopts them.

### A read that failed never renders as empty

A failed read renders as itself — a loud Tier-2 panel with a retry key, never an empty list — and offline, stale and failed always render rather than being hidden to look tidy.
A new screen inherits this cheaply: it keeps a `failure: Option<PanelFailure>`, routes `Err(Unauthorized)` to `SessionExpired` and other errors to a `*LoadFailed(messages::fail_reason(...))`, and renders `render_panel_state` when the region has no rows.

### Tier 2 is a presentation enum, not a generic load-state wrapper

`PanelState` and `render_panel_state` are pure presentation.
Screens are heterogeneous: some hold `Vec<T>`, others hold an `Option<Box<Aggregate>>` mapping **one** read to **many** panels (Home's bands, Progress, Week, Review's stages, BookDetail, Audit).
So each screen keeps its own fields — the items or aggregate, `loading`, `failure: Option<PanelFailure>` — and computes a `PanelState` at render; the failed / empty / loading *body* is the only shared thing.

### Tier 3 has exactly two owners

A whole-screen blocking state is the loudest, rarest tier, reserved for when the screen is meaningless without what failed.
Only **Login** (its own read *is* the session) and the **global 401 re-auth interceptor** (`Action::SessionExpired`, handled in `App`) route there.
Every other screen's failure is a Tier-2 panel while its header timer, footer and nav stay live; at launch offline, reads fall back to cached read-only rather than blocking.

### `o open last-cached` ships hidden until a read-cache exists

The Tier-2 atom offers `r retry · o open last-cached`, but `PanelFailure.cached` is `false` everywhere, so the `o` affordance never renders — advertising a cache that is not there would hide a state.

### Search keeps each screen's `/`; `n`/`N` never touch the network

`/` stays whatever a screen already is — a server re-query (Books, Notes, Review browse) or an in-place filter (Activities).
`n`/`N` step the cursor over the *loaded* rows whose label matches, and `ui::search::highlight` paints the run.
Timer's `query` is a bind autocomplete, not list search, and is left alone.

### Long-form prose opens in `$EDITOR`; a line stays in the app's `i`/`Esc` grammar

A note's long-form body and the week's retro reflection open in the user's editor via the `git commit` pattern (`src/editor.rs`): spawn on a temp file, honour `$VISUAL` then `$EDITOR`, suspend the alt-screen around the child and restore it on exit, and read the saved buffer back.

- A one-line thought stays in the quick-capture overlay where five-second capture lives; a paragraph opens the editor. The in-TUI textarea is *replaced* for prose, not augmented.
- **Capture is sacred across the boundary.** Writing the buffer *is* the save — there is no autosave — and an aborted editor changes nothing.
- An empty buffer means what the target's contract says, distinguished from an abort: for the week note an empty body is a deliberate *clear*; a quit-without-write is not.
- Titles, queries and activity names stay in the app. The hand-off is for the *body*, not the *label*.

`src/editor.rs` is shared machinery, and any future prose surface uses it rather than inventing a panel; the fragile suspend/restore dance lives in exactly one place.
The same hand-off carries structured edits where a form would be heavier than the task: the queue's `e` edit-times on a rejected write opens the intent payload in `$EDITOR` and re-pends it with a fresh idempotency key ([client-state](client-state.md)); a parse-refused buffer changes nothing.

### The palette and the glyphs are generated from the one file that crosses from the design repository

```
engineer-cli-ds                            engineer-cli
---------------                            ------------
vendor/cli-ds + system/tokens
  | rake tokens
  v
dist/tokens.toml  -- scripts/vendor-designs.sh -->  design/tokens.toml
   (committed, pushed)     stamp: revision + sha256     | tests/tokens.rs
                                                         v
                                                       src/ui/tokens.rs -> src/ui/theme.rs
```

The vendor command is the only writer of `design/tokens.toml`.
It copies the design checkout's committed set, stamps the first line with the full revision and the SHA-256 of the bytes after it, and refuses, writing nothing, a checkout that is not engineer-cli-ds, a dirty `dist/`, or a HEAD that is not on origin, since a revision no one else can fetch pins nothing.
`tests/tokens.rs` fails while the bytes disagree with the stamp, so an edit after vendoring cannot reach a build.

It generates `src/ui/tokens.rs`: one `u8` per colour decision and one constant per glyph decision carrying its icon-font, Unicode and ASCII forms, never an option; a sequence carries its frames in each form.
It refuses a glyph decision missing a form, and a form wider than one cell unless the decision is a sequence, because a mark with no form for the terminal that needs it draws nothing there, and a wide one moves what follows it on a row.
The module fails the build when it disagrees with the set; hand-editing either generated file fails CI.
`theme.rs` maps the application's names onto those decisions, and no other source file spells a colour index; it implements cli-ui's theme over them, so a shared widget paints this client's palette and draws its marks in the chosen form.
Ink on a fill is `text-inverse` rather than ANSI black, because indices 0-15 are the user's theme's to redefine.

### A glyph is drawn in its icon-font form unless the config declares another, by cli-ui's rule

The pattern is a rich default with one declared opt-out, as Zellij draws its arrow separators unless `simplified_ui` is set ([Zellij options](https://zellij.dev/documentation/options.html)).
The rule itself is [cli-ui](https://github.com/dsaenztagarro/cli-ui)'s, shared by every terminal client of the design system, and this client keeps no copy of it, no list of its words and no form type of its own:

- `[ui] glyphs` in the config file declares `nerd`, `unicode` or `ascii`; absent, the icon-font form is drawn.
- A word that is none of the three is refused at load, naming the three, as every configuration error is.
- A locale that is not UTF-8 draws ASCII whatever is declared; the locale is the first of `LC_ALL`, `LC_CTYPE` and `LANG` that is set and not empty, and none set overrules nothing.

The client adds one test of its own, because the rule knows nothing of the output: output that is not a terminal never takes the icon-font form, and draws the Unicode form where the rule chose it.
Piped output is the Unicode form it always was, except where ASCII is declared or the locale is not UTF-8, where it is ASCII; the icon-font form never reaches a pipe.
Its reader may be a file, a log or another machine, none of which has said it has an icon font.

### A glyph is a mark that carries a meaning, and no source spells one

Status, level, work-state, key and pointer marks are glyphs: each is read from the generated module in the form the palette chose, and no other source file spells one.
A status family, such as a timer's states, the queue's, the pace, a plan item's or a notification's level, is mapped once, from the status to the glyph decision and the ink it takes, in `src/ui/marks.rs`; the screen and the headless verb both read that one table, so the two cannot drift.
A key in copy is named by its word, as the footer names it, so it needs no mark.

Structure is not a glyph and stays typed: borders, the blocks of a meter, a sparkline and a bar, a bar's track and tick, and the header's breadcrumb.
Copy keeps its dashes and ellipses as written, because the same sentence is printed to a pipe, where a script reads it as it always has, and routing every dash through the module would turn each sentence into a format call; a widget that cuts a text short and draws the ellipsis as a mark reads it from the palette.

`tests/glyph_source.rs` holds the rule.
It reads the glyph decisions from the vendored set and fails on any source file but the generated module that spells the icon-font or Unicode form of one, as itself or as an escape in any case and with any leading zeros, other than the two punctuation decisions; it fails on any private-use codepoint, in the basic plane or the supplementary one, whatever the set decides; comment lines are not scanned.
A mark the token set lacks is a brief to the design repository, never a local literal.
The shared layer's selection and cursor marks have one form each, so the set carries no decision for them: the guard holds them as it holds a decision, and each is spelled once, in the marks module, where the pointer before a list's chosen row and every input's cursor read it.
The guard names each spelling it allows: those two declarations, and the partial blocks that end a bar, which are structure.

### Every screen sits in cli-ui's frame: a ribbon footer, two pending prefixes, and a row of views

The header, the view row and the footer are [cli-ui](https://github.com/dsaenztagarro/cli-ui)'s chrome, drawn as the other terminal clients of the design system draw them, so the three read as one system; the application keeps no chrome, footer or notification widget of its own.

- **The footer is ribbons of the screen's keys.** Each names one key by its word, `enter`, `esc`, `space`, `tab`, and what it does; a motion pair stays one hint. A screen at rest leads its footer with `<?> help`, the one hint that never leaves, as the other clients of the design system do. A screen declares its keys in the order it teaches them, and a narrowing footer lets them leave whole: its actions first, from the last, then its motions, `:` and quit, from the last, then the leader, then `<g> go to`; so at the narrowest width a screen is drawn in, every footer fits its row without cutting a ribbon. An action the screen cannot perform now keeps its place, unfilled and muted, rather than vanishing.
- **`g` and `<Space>` are prefixes, offered once each.** A screen at rest offers `<g> go to` and `<space> leader`, ranked above its own keys and the leader below go to, and never spells a prefix's second keys; a screen that binds the prefix's key to an action of its own offers that action instead, and a field, a picker or a prompt offers neither, nor help. **A field, a picker or a prompt owns the keyboard:** a key it does not use does nothing, and the keymap of the screen beneath it never sees the key, so a key meant for the state cannot act on the page; quit is the one key kept, and only where the state's footer offers it. The keymap asks the footer's own list of keys whether a key begins a prefix and whether the state owns the keyboard, so the two cannot disagree. Pressing either leads the footer with the prefix as the selected ribbon and its word, then the keys that complete it, then `<esc> cancel`; a narrowing footer lets the completions leave before the word, and the way out never leaves. While a prefix waits it takes the next key before the screen or a notification does: a key that completes it acts, and any other, `esc` included, cancels it and does nothing else.
- **The views are the application's top-level places**, Home, Timer, Week, Progress, Review, Inbox, Books, Notes and Activities, in the daily loop's order, drawn between the header and the body with the one on screen selected. A screen reached from a view, a book, a new activity, the timer's settings, the segment audit, the inbox's connections and the queue inspector, selects that view; sign-in has no row. No view carries a count: a count is shown only when the application already holds it on every screen without a read of its own.
- **`g t` and `g T` move to the next and the previous view, wrapping**, as vim moves between tabs, so they are the same keys in every client of the design system; the timer's own go-to is `g c`, and `<Space> t` and Home's `t` still reach it.
- **The command line keeps the footer row while it is open**, as an input rather than as hints, and a notification takes the row while it lives.
- **The screen's palette is one decision.** The screen draws on a terminal by the time it draws at all, so its colour turns on `NO_COLOR` alone, set and not empty as [no-color.org](https://no-color.org) defines it and as the headless verbs read it too, and its glyph form on the rule above; that one value paints the application's widgets and cli-ui's alike, so under `NO_COLOR` the whole screen is plain.

## Rejected

- **A generic `LoadState<T>` wrapper.** It fits the flat lists but fights the aggregate screens and the `ListState`/`TableState` selection borrowed mutably beside the data at render.
- **Letting any screen go Tier 3.** A failed list read blanking the whole screen hides state to look tidy; Tier 2 keeps the chrome live.
- **Routing every CLI string through the catalogue.** It trades actionable, verb-specific offline guidance for a uniformity the model does not ask for.
- **Per-verb output, standardised later.** The plain form is a public interface the moment someone pipes it, and retrofitting column order is a breaking change with no deprecation channel.
- **`--json` only, no plain form.** It forces `jq` into a status-bar loop where a single `cut -f2` should do.
- **A shared output framework or trait every verb implements.** The obligations are five rules checkable by reading one `*_cli.rs` file; the one thing worth sharing is the copy, in `src/messages.rs`.
- **A headless twin for every screen, without exception.** A screen whose value is the interaction would manufacture a one-shot with no job.
- **A rich in-TUI textarea.** It competes with the user's editor and loses — no personal keymaps, no undo tree, no syntax — while adding a surface to maintain.
- **A bundled minimal modal editor of our own.** The same loss, with more code.
- **Prose only on the web.** It breaks the daily loop at exactly the moment the user has something worth writing.
- **Honouring `$EDITOR` only, not `$VISUAL`.** Git's precedence is what users already have configured.
- **`cargo xtask tokens`.** An xtask makes the crate a workspace, and cargo-dist reads the workspace to build releases; a test runs in the gate CI already has.
- **A `build.rs` generating into `OUT_DIR`.** The palette would never appear in a diff, so a colour change would reach a release unread.
- **A hand copy of the token set.** Nothing would say which revision the client holds, and nothing would catch an edit after the copy.
- **Detecting an icon font.** No terminal reports its font, so any heuristic guesses wrong on someone's terminal with no way to say so.
- **An environment variable as a second opt-out.** Two places to declare one preference, and a reader of the config file cannot see the one that won.
- **Routing every dash and ellipsis in copy through the module.** The copy is shared with piped output, whose form does not change, so every sentence would become a format call for no reader's benefit.
- **A view per screen.** A screen reached from a view is a place inside it, and sixteen tabs shorten to initials at any width.
- **`]` and `[` to move between views.** Several screens already step weeks and pages with them.
- **cli-ui's fixed-slot footer.** The other clients draw ribbons, and no design page draws slots for this one.

## Left open

- **`o open last-cached` and the read-cache behind it.** Reopens when a screen keeps a read-cache; the Tier-2 atom is already cache-ready.
- **Verb-specific offline copy on the TUI screens.** Reopens when a screen has something richer to say than `messages::offline(verb)`, as the CLIs do.
- **A status-bar "N due" reduction for Review.** Reopens if one is wanted; it reuses the dashboard read and inherits the headless contract.
- **Work-state colour decisions.** The token set carries this client's work-state marks as glyph decisions but no colour decisions for them, so `theme.rs` maps work states onto the notice decisions (`SUCCESS`, `WARN`, `DANGER`) — the right hues, named for a different purpose. Reopens when the design system adds them ([engineer-cli-ds#2](https://github.com/dsaenztagarro/engineer-cli-ds/issues/2)).

## References

`src/timer_cli.rs` · `src/messages.rs` · `src/ui/panel.rs`, `blocking.rs`, `search.rs` · `src/app/footer.rs`, `views.rs` · `src/editor.rs` · `src/ui/theme.rs`, `marks.rs` · `tests/tokens.rs`, `glyph_source.rs` · `scripts/vendor-designs.sh` · [`AGENTS.md`](../../AGENTS.md) (vendoring the token set) · [cli-ui, which form is drawn](https://github.com/dsaenztagarro/cli-ui#which-form-is-drawn)
