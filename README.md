# rex-session-manager

Project sessions for the [Rex](https://superlogical.com/rex) terminal
multiplexer: open a project from a JSON preset, switch between running
sessions, close one, save a running session as a preset, delete a preset you no
longer need, or keep a short ordered list of marks reached with `q`, `w`, `e`,
`r`.

The binary owns the logic. A thin Lua bridge in the Rex config calls it, because
two things only work from Lua: the native `rex.ui.pick` prompt and the
client-side `session.select`.

```text
key → Lua action → rex-session-manager menu <mode>  → JSON menu
                 → rex.ui.pick                       → chosen id
                 → rex-session-manager jump|kill     → rex api call …
                 → rex.client.queue("session.select") (jump / switch)
```

## Install

macOS only: the Rex client, which runs the Lua actions, is macOS-only.

With [Homebrew](https://brew.sh):

```sh
brew install camiloaromero23/tap/rex-session-manager
```

Homebrew 7 may refuse to read a third-party tap's formula later on (for
example in `brew info` or `brew upgrade`) until you trust it:
`brew trust camiloaromero23/tap`.

With [mise](https://mise.jdx.dev):

```sh
mise use -g github:camiloaromero23/rex-session-manager
```

From source, with cargo:

```sh
cargo install --git https://github.com/camiloaromero23/rex-session-manager
```

Then run `rex-session-manager init` (see [Set up Rex](#set-up-rex)). mise
installs each version in its own directory, so run `init` again after `mise
upgrade`; Homebrew and cargo keep the same path across upgrades.

## Set up Rex

Rex runs Lua actions with a bare environment
(`PATH=/usr/bin:/bin:/usr/sbin:/sbin`), so the Lua bridge calls the binary by
absolute path. `init` writes that bridge into the Rex config and makes
`init.lua` load it:

```sh
rex-session-manager init
```

It writes `rex_session_manager.lua` to `$XDG_CONFIG_HOME/rex`, else
`~/.config/rex` (or to `--config-dir DIR`), creating the directory when it is
missing. The bridge calls the path the binary runs from, or `--bin PATH`.

Then it appends `require("rex_session_manager").setup("ctrl+a")` to `init.lua`
when no line of that file requires the module, creating the file when it is
missing; an `init.lua` that already loads the bridge is left byte for byte
alone. `--prefix KEY` sets the prefix instead of `ctrl+a`.

Pass the shell every new tab should start when your login shell is not the one
you use in Rex — `--shell` writes it into that require line, and the bridge
passes it on:

```sh
rex-session-manager --shell /opt/homebrew/bin/fish init
```

which appends:

```lua
require("rex_session_manager").setup("ctrl+a", { shell = "/opt/homebrew/bin/fish" })
```

An existing `rex_session_manager.lua` is replaced only when `init` wrote it (the
first line says so); any other file is refused with its name, and `--force`
replaces it. To print the bridge instead of writing anything, use `--stdout`.

`shell` is a path or a name such as `fish`, sent as the `shell` option of every
tab in `session.create`. Left out, Rex starts its own default shell — your
macOS login shell — as a login shell. That is not the Rex app's
`Workspace.terminalStartupCommand` preference, which the server ignores. Calling
`run`, `jump`, or `jump_mark` without `setup` means setting the module's own
`M.SHELL` instead.

Pass the Rex server sessions should live on when it is not the local server —
`--server HOST` writes it into the require line, alongside `--shell` when both
are given, and the bridge passes `--server HOST` to every binary call:

```sh
rex-session-manager --server "THD MacBook Pro" init
```

which appends:

```lua
require("rex_session_manager").setup("ctrl+a", { server = "THD MacBook Pro" })
```

With both options it writes
`setup("ctrl+a", { shell = "/opt/homebrew/bin/fish", server = "THD MacBook Pro" })`.
`server` is a non-empty Rex server host label (it may contain spaces); left out,
the local Rex server is used. The bridge exposes `M.SERVER` like `M.SHELL` for
calls made without `setup`. Sessions live on the selected Rex server, while
presets and marks stay in the local files on this machine.

Selecting a session on a remote server uses the target server's connection for
the same Rex app client, matched by the invoking app's kind, platform, name, and
label. When that connection is already available, the bridge performs
`session.select` directly through Rex's Lua API, without spawning extra `rex`
processes. A missing or slow connection falls back to the binary, which waits
up to 10 seconds for the app connection and retries within that deadline; if the
app connection is unavailable, a timeout error names the server and session
(and the last error when there was one). Local sessions keep using the local
`session.select` queue.

Active, Close, Save, and Mark pickers aggregate sessions from the base Rex server
(`local`, or the manager-wide `--server`) plus every host listed by that base
server's `hosts.list` (the hosts `rex hosts` shows). Every row's subtitle names
its host, and a repeated session label adds the session ID so rows stay
distinguishable. A host whose `hosts.list` or `session.list` call fails is
skipped instead of failing the menu; a failing base session list is still an
error. Local-only setups show the same sessions as before, with a `local`
subtitle.

Picker rows from another host carry an encoded
`remote:<hex-host-label>:<session_id>` id; base rows keep the raw session id.
Selecting, killing, saving, or marking a row routes to that row's server with
the raw session id. Harpoon marks record the server they were marked on, so a
later mark jump checks and recreates the session on that server and the bridge
selects it through the target server's matching app client. In the bridge, a
local active selection is still queued on `rex.client.queue`; when `M.SERVER`
is set or the chosen id is an encoded `remote:` reference, the binary's
`select` command handles it on the target server.

`setup` registers the `session_manager`, `jump_project`, `mark_session`,
`marks_menu`, and `jump_mark` actions and binds, after the prefix:

| Keys | Does |
| --- | --- |
| `s` | Browse the presets and jump to one. |
| `ctrl+s` | Switch to a running session. |
| `ctrl+k` | Close a running session. |
| `ctrl+w` | Save a running session as a preset. |
| `ctrl+d` | Delete a preset, after a confirmation. |
| `ctrl+h` `a` | Mark the current session. |
| `ctrl+h` `m` / `ctrl+h` `ctrl+m` | The marks menu: jump, move, or unmark. |
| `q` `w` `e` `r` | Jump to marks 1-4. |

Bind your own project keys to `jump_project`:

```lua
rex.bind("ctrl+a>n", "jump_project", { project = "nvim" })
```

The presets are read from `sessions/` beside the bridge, the marks from
`~/.local/state/rex-session-manager`. Run `init` again whenever the binary
moves; the bridge also exposes `run`, `jump`, and `jump_mark` for your own
actions.

The binary finds the `rex` client itself, in this order: `$REX_BIN`,
`$REX_BIN_DIR/rex` (set in Rex terminals), `rex` on `PATH`, then the Rex
server's macOS install location.

## Commands

| Command | Does | Prints |
| --- | --- | --- |
| `menu projects` / `menu delete` | Lists every preset, sorted by name; `menu delete` asks which preset to delete. | `{title, confirm, items}` for `rex.ui.pick` |
| `menu active` / `menu close` / `menu save` | Lists running sessions on the base Rex server and every configured Rex host, base first then hosts in host-list order; each row's subtitle names its host, and a repeated label adds the session ID. Unreachable hosts are skipped. Remote rows use an encoded `remote:<hex-host>:<session_id>` id. | same |
| `menu marks` / `menu unmark` / `menu move` | Lists the marks in position order, each row showing the key reaching it when it has one (see [Marks](#marks)); `menu marks` ends with a `Move…` row once there are 2+ marks and an `Unmark…` row, `menu unmark` removes the chosen mark, and `menu move` chooses the mark to move. | `{title, confirm, items, unmark_id, move_id}` for `menu marks` (`unmark_id` and `move_id` are those rows' ids, never a mark's name); `{title, confirm, items}` for the others |
| `jump PROJECT` | Reuses the session labelled exactly `PROJECT`, or creates it from the preset on the selected Rex server (the preset's own `server` overrides `--server`) in one all-or-nothing `session.create`. Two sessions with that label is an error. | `{session_id, window_id?, server?}` (`window_id` only for a new session; `server` only for a remote server) |
| `kill SESSION_ID` | Destroys that session and every block in it, and removes every mark holding it. A raw id targets the base server; an encoded `remote:` id targets its own server, always sending the raw session id. The marks file is read first, so a broken one destroys nothing. | nothing |
| `save SESSION_ID` | Saves the session as a preset named after its label on the session's server (raw id on the base server, encoded `remote:` id on its own host; see [Saving a session](#saving-a-session)). Writes nothing when that preset exists. | `{status, name, path}`; `status` is `created`, or `exists` plus an overwrite `menu` |
| `save --overwrite NAME SESSION_ID` | Replaces the existing preset `NAME` in its own file. Refused if the session is no longer labelled `NAME`. | `{status, name, path}`; `status` is `overwritten`, or `created` when no preset exists |
| `delete NAME` | Removes nothing: reports the file holding preset `NAME`, whatever its file is called, with a menu asking whether to delete it. Running sessions are never touched. | `{status, name, path, menu}`; `status` is `confirm` |
| `delete --confirmed NAME` | Removes the file holding preset `NAME`, and the mark `NAME` if there is one. | `{status, name, path}`; `status` is `deleted` |
| `mark SESSION_ID` | Marks the session, saving it as a preset first when it has none, under the same rules as `save` (see [Marks](#marks)). Records the effective server in the mark (omitted for local). A raw session id missing from the base server falls back to the configured hosts. A marked preset keeps its position. | `{status, name, position, key, saved}`; `status` is `added` or `updated`, `key` (`q`, `w`, `e`, `r`) only for the first four positions, `saved` says whether a preset was written |
| `unmark NAME` | Removes the mark `NAME`; the marks after it move up one position. | `{status, name, position}`; `status` is `removed` |
| `move NAME` | Moves nothing: reports the mark's position and a menu of the positions it can move to (see [Marks](#marks)). | `{status, name, from, menu}`; `status` is `choose` |
| `move --to N NAME` | Moves the mark `NAME` to position `N`; the marks between shift by one. A mark already at `N` leaves the file untouched. | `{status, name, from, to, key}`; `status` is `moved`, `key` (`q`, `w`, `e`, `r`) only when `N` is one of the first four positions |
| `jump-mark --position N` / `jump-mark NAME` | Goes to the mark by its 1-based position (the `q`, `w`, `e`, `r` keys) or by name (the menu), checking and recreating its session on the preset's own `server`, else the mark's recorded `server`, else `--server` (local when unset). Records the effective server on the mark. | `{session_id, window_id?, server?}` like `jump` |
| `init [--config-dir DIR] [--bin PATH] [--prefix KEY] [--force] [--stdout]` | Writes the Lua bridge into the Rex config, calling the binary at `PATH` or, by default, the path it runs from, then appends the require line to `init.lua` when it is missing (see [Set up Rex](#set-up-rex)). An existing bridge is replaced only when this command wrote it, unless `--force`; `--stdout` prints the bridge and writes nothing. A relative `PATH` is refused. | `{status, path, init_lua: {status, path}}`; `status` is `created`, `updated`, or `unchanged`, `init_lua.status` is `created`, `appended`, or `present`; with `--stdout`, the Lua source |

`--sessions-dir DIR` (or `REX_SESSIONS_DIR`) picks the preset directory;
the default is `$XDG_CONFIG_HOME/rex/sessions`, else `~/.config/rex/sessions`.
`--marks-dir DIR` (or `REX_MARKS_DIR`) picks the directory holding
`marks.json`; the default is `$XDG_STATE_HOME/rex-session-manager`, else
`~/.local/state/rex-session-manager`.
`--shell SHELL` (or `REX_SHELL`) is the shell each new tab starts, by path or by
name: `jump` and `jump-mark` send it as the `shell` option of every tab in
`session.create`, and `init` writes it into the `init.lua` require line. Unset,
no `shell` is sent and Rex starts its own default shell, your login shell.
`--server HOST` is the base Rex server every API call talks to: `menu active`,
`menu save`, `menu close`, `jump`, `jump-mark`, `kill`, `save`, and `mark` pass
it to `rex` as `-S HOST` (with the exact host label, spaces included). Unset,
the base is the local Rex server with the same argv as before. `menu active`,
`menu close`, and `menu save` then also list every host from the base server's
`hosts.list`, in host-list order, skipping empty labels and case-insensitive
duplicates of the base label; each host's sessions are fetched with `-S HOST`.
A failing host-list or host session-list call skips that host, while a failing
base session list is still an error. Menu rows are labeled with their host
(`local` for a local base), and remote rows use encoded `remote:` ids so `kill`,
`save`, `mark`, and `select` route them to their own server with the raw session
id. Sessions live on the selected Rex server; presets and marks remain local
files on this machine. Local-file commands (`menu projects`, `menu delete`,
`menu marks`, `menu unmark`, `menu move`, `unmark`, `move`) ignore `--server`.
A preset's own top-level `server` overrides `--server` for that preset in
`jump` and `jump-mark`; a mark's recorded `server` overrides `--server` in
`jump-mark` when the preset has none. `init --server HOST` writes the server
into the `init.lua` require line.
Errors go to stderr as `rex-session-manager: <message>` with exit status 1;
an invalid command line is reported by clap with exit status 2.

## Presets

One JSON file per project, read on every call:

```json
{
  "name": "dotfiles",
  "server": "THD MacBook Pro",
  "tabs": [
    { "cwd": "~/dotfiles", "run": "nvim" },
    { "cwd": "/srv/app", "run": "nvim", "host": "host:…" }
  ]
}
```

- `name` is required and unique across files; the file name is only for humans.
- `server` is optional: the Rex server host for this preset. When set, `jump`
  and `jump-mark` use it for both `session.list` and `session.create`, even when
  `--server` names a different server. Left out, the manager-wide `--server` (or
  the local server) is used. An empty, null, or non-string `server` is refused,
  naming the file. Local presets without `server` stay unchanged and are saved
  without it.
- `tabs` is non-empty. `cwd` is required; a leading `~/` expands to `HOME` for a
  local tab, while a tab with `host` keeps its `cwd` literal. `run` is optional
  and is typed into the tab's shell. `host` is optional: the exact Rex host
  record ID from `rex hosts --json` (for example `host:<uuid>`) for a tab on
  another host; `jump` sends it
  as the layout block's `host`, and leaves it out for local tabs. An empty or
  non-string `host` is refused, naming the tab. Each tab starts the shell set by
  `--shell` / `REX_SHELL` (see [Set up Rex](#set-up-rex)); unset, Rex starts its
  own default shell, your login shell, as a login shell.
- Unknown keys, a non-object file, and duplicate names are errors that name the
  file. Only `*.json` (any case) is read; hidden files are skipped.

## Saving a session

`save` turns a running session into a preset that `jump` can recreate:

- `name` is the session label; an unlabelled session is refused.
- `server` is written as the exact effective server when `save` (or `mark`
  saving a new preset) runs with `--server` or with a remote picker row's
  encoded id, so `jump` recreates the session on that Rex server. Without either
  it is left out, keeping local presets byte-identical to before; an overwrite
  writes the server the same way.
- One tab per window that has a terminal pane, in tab order. A split tab keeps
  only its focused terminal pane; the other panes are not saved.
- `cwd` is the directory the shell last reported (OSC 7), else the foreground
  program's directory. For a pane on the local server it is written as `~/…`
  inside `HOME`; a pane on another host, or any pane saved from a remote
  `--server`, keeps its absolute path, never contracted against the local
  `HOME`.
- `host` is preserved exactly for a pane on another Rex host and left out for a
  local pane, so `jump` recreates the tab on that host.
- `run` is the foreground program, omitted when that is the shell itself.
  Rex reports only the program name, so a pane on the local server takes its
  arguments from `/bin/ps`; a pane on another host, or any pane saved from a
  remote `--server`, keeps the bare name without a local command-line lookup.
- A new preset goes to `<name>.json` (characters other than letters, digits,
  `-`, `_`, `.` become `-`) and never replaces an existing file. An overwrite
  replaces the preset's current file in one rename, whatever its file name.
  When another preset already holds the new file name (`web app` and
  `web-app`), the error names it so either label can be renamed.

The Lua bridge asks before overwriting: `save` prints `status: "exists"` with
a ready `rex.ui.pick` menu (`overwrite` / `cancel`), and choosing `overwrite`
runs `save --overwrite NAME`.

## Marks

A short ordered list of presets, each one chord away. One file holds them all,
`marks.json`, in the directory `--marks-dir` picks:

```json
{
  "marks": [
    { "name": "dotfiles", "session_id": "session:…", "server": "THD MacBook Pro" },
    { "name": "notes" }
  ]
}
```

- A mark's identity is its preset `name`, which is unique; `session_id` is only
  the last session seen for it, left out when there is none. `server` is the
  Rex server that session lives on, left out for local marks, so a remote
  session marked from a picker row or under `--server` jumps back on the right
  host. An empty, null, or non-string `server` is refused naming the file.
- A mark's position is its 1-based index in the list, so removing one moves the
  rest up; no stored number can drift. New marks append, with no maximum.
- `q`, `w`, `e`, `r` reach positions 1-4. The later marks are reached from the
  marks menu, which shows each row's key.
- `mark` saves the session as a preset first when it has none, under the same
  rules and with the same errors as `save` (the label is the name), then appends
  the mark. A remote picker row's encoded id marks on its own server; a raw id
  that the base server does not have falls back to searching the configured
  hosts for that session. The mark records the effective server (`server`, left
  out for local), both when added and when updated. Marking a preset that is
  already marked updates its session id and server in place and keeps its
  position; it never duplicates. Failed attempts leave marks and presets
  untouched.
- `jump-mark` uses the server from the preset's own `server` when set, else the
  mark's recorded `server`, else `--server` (local when unset), for checking and
  creating. It looks for the mark's recorded session while it still runs and
  still carries the mark's name, else the one session labelled with the name,
  else a new session from the preset — recording the id it found and the
  effective server on the mark. A mark with neither is an error:
  `mark NAME has no running session and no preset; unmark it`. The printed
  `server` tells the bridge to select through that server's matching app client.
- `menu marks` ends with an `Unmark…` row whose id is `unmark_id`, never a mark's
  name, so the bridge can tell it from a chosen mark and open `menu unmark`; a
  mark called `unmark` only pushes that id to `unmark+`. With 2+ marks a `Move…`
  row comes just before it, under the same rule for its id `move_id`, and opens
  `menu move`. No marks means no rows.
- `move --to N NAME` removes the mark and reinserts it at position `N`, so the
  marks between shift by one; a mark already at `N` leaves the file untouched.
  `move NAME` writes nothing: it prints the target positions as rows, each
  titled with the position and the key that reaches it. A position past the
  last mark is an error (`no position N (L marked)`), and `N = 0` is a command
  line error.
- The file is strict like a preset: an unknown key, an empty name, an empty
  server, a repeated name, and a non-object are errors naming the file. A
  missing file is an empty list, never an error, and the list is written in one
  rename.
- Commands that change the marks hold an exclusive lock on `.marks.lock` beside
  `marks.json` from the read to the write, so concurrent marks are never lost;
  read-only menus take no lock and create no file.
- Known limit: a session closed by Rex itself (`session.close`, `Prefix+Shift+D`)
  never reaches the binary, so its mark stays; `jump-mark` then recreates the
  session from the preset.

## Layout

| Module | Holds |
| --- | --- |
| `main.rs` | CLI (clap) and dispatch. |
| `bridge.rs` | `init`: the Lua bridge (`bridge.lua`) with the binary path written in, and the require line it appends to `init.lua`. |
| `preset.rs` | Preset parsing, validation, directory loading, and writing. |
| `menu.rs` | The menus and label sanitization. |
| `servers.rs` | Base/configured host discovery, aggregated session listings, and encoded remote session references. |
| `session.rs` | `jump` and the `session.create` request. |
| `save.rs` | `save`: reading a session's tabs into a preset. |
| `delete.rs` | `delete`: finding a preset's file and removing it on confirmation. |
| `marks.rs` | Marks: the `marks.json` store, `mark`/`unmark`, `move`, and `jump-mark`. |
| `select.rs` | `select`: selecting a session through the target server's matching app client, with a 10-second timeout and retry. |
| `rex.rs` | `RexApi`, `ClientApi`, and `SessionReader` traits and their `rex [-S HOST] api call` implementation. |

`session.rs` depends on the `RexApi` trait, so its tests use an in-memory fake.
`tests/cli.rs` runs the real binary against a fake `rex` (selected with
`REX_BIN`) and checks exit codes, stdout, and the exact `rex api call` lines.

```sh
cargo test
cargo clippy --all-targets -- -D warnings
```

### Releasing

Releases are built by [dist](https://github.com/axodotdev/cargo-dist)
(`dist-workspace.toml`, `.github/workflows/release.yml`). Bump `version` in
`Cargo.toml`, merge to `main`, then push the matching tag:

```sh
git tag v0.2.0
git push origin v0.2.0
```

The workflow builds the macOS binaries, attaches them to a GitHub Release
(which mise installs from), and pushes the formula to
[camiloaromero23/homebrew-tap](https://github.com/camiloaromero23/homebrew-tap).
That push needs the repository secret `HOMEBREW_TAP_TOKEN`: a token with
contents write access to the tap. After changing the dist config, run
`dist generate` to regenerate the workflow.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT), at your option.
