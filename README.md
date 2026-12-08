# liitu

A fast text editor for Linux, built with Rust, GTK4 and GtkSourceView 5. It opens
instantly, has no plugins and no built-in AI. AI tools such as Claude Code can still
drive it from outside over MCP: open files, highlight code and read what you are
looking at. The user interface is available in English and Finnish (*liitu* is Finnish
for chalk).

![liitu in action](docs/demo.gif)

## Features

### Git built in

![Editor with file tree, changes, history and blame](docs/editor.png)

- **Change markers** next to the line numbers: green for new lines, yellow for changed
  lines and red for deleted lines, compared with HEAD as you type.
- **Peek at a change**: hover a marker, or press F8 / Shift+F8, to see what the lines
  looked like before. One click reverts that hunk, and Ctrl+Z undoes the revert.

  ![Change popover](docs/changes.png)

- **Blame**: each line shows the author, age and commit title in a dim font. Click it to
  open that commit. Ctrl+Alt+B cycles between the current line, all lines and off.
- **Changed files**: a CHANGES list in the sidebar, M/U/A/D badges in the file tree and
  a yellow tab title when the file has uncommitted edits. Ctrl+Alt+D toggles between the
  file and its diff.
- **Submodules**: changed files inside submodules are listed like any other file and are
  compared with the submodule's own HEAD. If a submodule has commits that the parent
  project doesn't point to yet, it gets an `S` row; clicking it lists those commits.
  Quick open and search in project include submodule files.
- **Compare with a branch**: click the branch in the status bar (or Menu → Compare with
  branch…) and pick e.g. `main`. Change markers, the CHANGES list and diffs then show
  everything since the branch point, like a pull request. Pick HEAD to go back to
  uncommitted changes.
- **History graph**: commits from all branches with lanes, merges, branch and tag labels.
  Click a commit to see its contents.
- **Pull requests**: open PRs from GitHub (`gh`) or Azure DevOps (`az repos`), detected
  from the `origin` remote. If access is missing, the section tells you which command
  fixes it.

### Find anything

| Quick open (Ctrl+P) | Go to symbol (Ctrl+R) |
|---|---|
| ![Quick open](docs/quick-open.png) | ![Symbols](docs/symbols.png) |

- **Quick open (Ctrl+P)**: fuzzy search over the project's files. It uses
  `git ls-files`, so `.gitignore` is respected. Type `name:42` to open a file at a line,
  or `:42` to jump to a line in the current file.
- **Go to symbol (Ctrl+R, or `@` in quick open)**: functions, types and headings in the
  current file. Supported languages: Rust, Python, JS/TS, Go, C#, C/C++/Java, shell,
  Markdown, TOML/INI and YAML.
- **Search in project (Ctrl+Shift+F)**: plain-text search across all files with
  `git grep` (or `rg`/`grep` outside git). A lowercase query ignores case, and the current
  selection becomes the query.
- **Replace**: Ctrl+H in the file (match case, whole words and regex with `\1` groups);
  Ctrl+Shift+H across the project. Project-wide replace writes the files on disk and skips
  files that have unsaved changes in a tab; open tabs reload by themselves.

  ![Search in project](docs/search.png)

### Editing

- **Files changed outside liitu** (an AI agent, `git checkout`, another editor) reload
  automatically, keeping the cursor and scroll position. If you have unsaved changes too,
  a bar asks which version to keep, and saving never silently overwrites the other change.
- **Session restore**: reopening a folder brings back its tabs and cursor positions.
  Unsaved changes are backed up every few seconds to `~/.local/state/liitu/backup`, so a
  crash or power cut doesn't lose them; they come back as modified tabs.

- **Preview tabs** like VS Code: a single click in the tree, the changes list, the
  history or quick open reuses one italic preview tab, so tabs don't pile up. Editing the
  file, double-clicking it or choosing "Keep open" makes the tab permanent.
- **Keyboard navigation** in the file tree, the changes list and history: arrow keys move and preview the
  selected file or commit while focus stays in the list, Right/Left expand and collapse
  folders, Enter opens for good. Ctrl+Shift+E focuses the file tree.
- **File tree**: follows the active tab; right-click for new file, new folder, rename,
  move to trash and copy path.
- **Word wrap** (Alt+Z) is on by default for Markdown and plain text. **Zoom** with
  Ctrl+plus / Ctrl+minus / Ctrl+0.
- **Images** (PNG, JPEG, GIF, SVG, WebP…) open in a tab, scaled to fit.
- **Tab menu** (right-click): close, close others, close to the right, close saved,
  close all, copy path. A middle click closes the tab.
- **Minimap** on the right with the whole file in miniature.
- **Markdown preview** (Ctrl+Shift+V), rendered natively next to the editor, with local
  images; it scrolls along with the editor. HTML preview opens in its own window and
  reloads on save.

  ![Markdown preview](docs/markdown.png)

- **Two themes**: *Liitutaulu* (dark chalkboard, the default) and *Paperi* (light paper).
  With `theme = "auto"` liitu follows the desktop's dark/light setting, also when it
  changes.

  ![Light theme](docs/light.png)

## Install (Ubuntu 24.04)

```sh
git clone https://github.com/ramirahikkala/liitu.git ~/liitu
cd ~/liitu
./install.sh
```

`install.sh` builds liitu if `cargo` is installed and otherwise uses an existing
`target/release/liitu`. It installs:

- `liitu` and `liitu-html` into `~/.local/bin`
- the icon and an application menu entry into `~/.local/share`

Then, from any folder:

```sh
liitu .                 # open the current folder
liitu src/main.rs:42    # open a file at a line
```

If the shell can't find `liitu`, `~/.local/bin` is missing from your PATH. Ubuntu adds it
automatically at login once the folder exists, so log out and back in, or add this line
to `~/.bashrc`:

```sh
export PATH="$HOME/.local/bin:$PATH"
```

### Building from source

```sh
sudo apt install build-essential libgtk-4-dev libgtksourceview-5-dev libwebkitgtk-6.0-dev
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
./install.sh
```

A binary built on Ubuntu 24.04 runs on another Ubuntu 24.04 machine without Rust; only
the GTK runtime libraries are needed. Build on the same or an older distribution than
the one you run it on, so the glibc and GTK versions match.

## Keys

| Key | Action |
|---|---|
| Ctrl+P | quick open: find a file (`@` symbols, `:line`) |
| Ctrl+O | open a file with the system file dialog |
| Ctrl+Shift+F | search text in project files |
| Ctrl+R | go to symbol |
| Ctrl+N / Ctrl+Shift+O | new tab / open folder |
| Ctrl+S / Ctrl+Shift+S | save / save as |
| Ctrl+W | close tab |
| Ctrl+F / Ctrl+H | find / replace in file |
| Ctrl+Shift+H | replace in project files |
| Alt+Z | word wrap on / off |
| Ctrl+plus / Ctrl+minus / Ctrl+0 | zoom in / out / reset |
| Ctrl+Shift+V | markdown / HTML preview |
| Ctrl+B | show / hide the sidebar |
| Ctrl+Shift+E | focus the file tree (arrows move, Enter opens) |
| Ctrl+Shift+M | show / hide the minimap |
| F8 / Shift+F8 | next / previous change |
| Ctrl+Alt+C | show the change at the cursor |
| Ctrl+Alt+D | toggle file / diff |
| Ctrl+Alt+B | cycle blame: current line / all lines / off |
| Ctrl+, | settings (opens `config.toml` in liitu) |
| Ctrl+PgUp / Ctrl+PgDn | previous / next tab |
| Ctrl+Q | quit |

## Settings: `~/.config/liitu/config.toml`

Settings live in a file. Menu → Settings (Ctrl+,) opens it in liitu and creates it from
a template if it doesn't exist yet. Changes take effect after a restart.

```toml
language = "en"      # "en" | "fi"; default: the system language (or LIITU_LANG)
theme = "dark"       # "dark" | "light" | "auto"
font_size = 11
# font_family = "JetBrains Mono"
blame = "line"       # "line" | "all" | "off"
minimap = true
```

See [`config.example.toml`](config.example.toml) for all options.

## MCP (Claude Code)

```sh
claude mcp add --scope user liitu -- ~/.local/bin/liitu mcp
```

Tools:

- `open_file`: open a file, optionally at a line.
- `highlight`: highlight a line range and show a note in the editor's bottom bar.
- `clear_highlights`: remove highlights.
- `get_editor_state`: open files, cursor and selection.

`open_file` and `highlight` start the editor if it isn't running.

## Containers

Inside a dev container, `liitu file` and `liitu mcp` use two editors. If the file is
already visible in your editor on the host (open in a tab, or inside a project folder open
in a window's file tree), the request goes to the host editor. Otherwise the container
starts and uses its own editor.

```
 CONTAINER                                HOST
 liitu /workspace/x.rs ──► /run/liitu/liitu.sock  ═══ bind mount ═══
                                          ~/.local/state/liitu/remote/<name>/liitu.sock
                                          editor: /workspace/x.rs → ~/proj/x.rs
```

- **One socket directory per container.** The editor decides where a request came from
  by which socket it arrived on, never from what the client claims.
- **Path checks:** each path is normalized (`..` removed), mapped through the container's
  mounts, resolved with **realpath on the host**, and checked to be inside that
  container's mounts. Symlinks pointing outside a mount and dangling symlinks are
  rejected.
- **Host editor access is limited, and the host enforces it:** a container can highlight,
  scroll, clear highlights and read the state/selection only for files you have already
  opened, or files inside a project folder you have open. It can never open a new window,
  a folder, or a file outside those trees.
- **Isolation:** a container sees only files inside its own mounts in
  `get_editor_state`, shown with container paths. Inside a container, `get_editor_state`
  returns `host_editor` and `container_editor` side by side.
- **Save re-check:** a file opened from a container is checked again before it is saved.
- **Protocol:** one JSON line per request, at most 64 KB; unknown fields and commands are
  rejected.

### For dev environment maintainers

1. On the host, **before the container starts**:
   `mkdir -p ~/.local/state/liitu/remote/<name>`. Otherwise Docker creates the directory
   owned by root and the editor can't create its socket there.
2. Mount the **directory** (not the socket file) into the container at `/run/liitu`. The
   editor recreates the socket on every start, so a file-level mount would break.
3. Copy the static client into the container's PATH, for example
   `/usr/local/bin/liitu`. Build it with:
   `cargo build --release -p liitu --no-default-features --target x86_64-unknown-linux-musl`
   (about 640 KB, no GTK dependencies).
4. Add a `[[remote]]` entry to the host's `config.toml` with the same name and mounts as
   the compose file, then restart the editor.
5. The container user's uid must be allowed to connect to the socket: use the same uid as
   the host user, or set the directory permissions to match.

The client asks the host editor (`is_open`) whether the path is visible there. If the
host editor isn't running or the path isn't visible, the client uses the container's own
editor and starts it if needed. The static client-only build can't start an editor, so it
reports an error in that case; install the full build in the container for the hybrid
mode.

## Project structure

```
crates/liitu/src/
  main.rs       command line
  client.rs     client: connects to the editor or starts it (no GTK)
  protocol.rs   socket protocol and validation
  paths.rs      path mapping and containment checks
  config.rs     settings
  i18n.rs       English / Finnish (tr! macro)
  server.rs     socket listeners (threads → GTK main thread)
  mcp.rs        MCP bridge
  fuzzy.rs      fuzzy matching for quick open
  search.rs     search in project (git grep / rg / grep)
  symbols.rs    symbol extraction for go to symbol
  graph.rs      commit graph lanes
  prs.rs        pull requests (gh / az)
  git.rs        git status, blame, diff, log
  markdown.rs   native markdown preview (pulldown-cmark → GtkTextView)
  ui/           GTK: app, window, tabs, sidebar, history, quick open, theme,
                session restore and backups
crates/liitu-html/  HTML preview as its own process (WebKitGTK),
                    so liitu itself doesn't link WebKit
```

## Development

```sh
cargo build --release
cargo test
```

- `LIITU_TIMING=1` logs how many milliseconds it took to draw the first frame.
- `LIITU_LANG=en|fi` overrides the language.
- `LIITU_DEMO=script.txt LIITU_DEMO_OUT=dir` runs a demo script (actions, typing,
  screenshots); the README images and animation are made this way. See
  `crates/liitu/src/ui/demo.rs` for the commands.
- In a container without a GPU, `GSK_RENDERER=cairo` is much faster (about 100 ms to the
  first frame).

## Known limitations

- The changes list and file tree badges refresh on open, on save, when the window gets
  focus and every 5 seconds, not on file system events (open files reload immediately).
- Project-wide replace can't be undone with Ctrl+Z (it writes files on disk); use git.
- Remote images in Markdown (`https://…`) aren't downloaded.
- `theme = "auto"` needs the desktop portal (`xdg-desktop-portal`), which Ubuntu has.
- Between the containment check and reading a file there is a small time window (TOCTOU)
  in which a container could swap the path for a symlink. Saving re-checks the path; a
  complete fix needs `openat2(RESOLVE_BENEATH)`-based file access.
