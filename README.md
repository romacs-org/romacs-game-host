# romacs-game-host

Browse and launch Steam games from the Romacs Library. Configure
per-game controls in Lisp for Hearts of Iron IV and Doom. The standalone
Rust reader uses local metadata. An optional Linux host runs HOI4 in a
Romacs buffer. Library owns search, previews, tags,
history and links. Opening a game card never starts Steam.

## Run from this checkout

Use Linux, a recent Romacs with Library, and Rust with edition 2024 support.
Build the reader separately from Romacs.

```sh
cargo build --release --locked
```

Use `M-x load-file` on `lisp/romacs-steam.el` and run `M-x romacs-steam`.
The command registers the Games type and Steam source, opens Library and
asks it to refresh its configured sources in the background. Library
stores discovered titles and App IDs in its usual database.

For regular use, add this checkout's `lisp` directory to `load-path`
and put these forms after your Library settings. This makes the source
and the game bookmark handler available when you reopen Library.

```elisp
(require 'romacs-steam)
(romacs-steam-register)
```

| In Library | Action |
| --- | --- |
| `/` | Search by title, `type:game`, `in:Steam` or `in:Steam tag:installed` |
| `n`, `p` | Select the next or previous item |
| `v` | Toggle the Library preview |
| `RET` | Open the game card with local artwork and installation details |
| `g` | Refresh Library sources |
| `DEL` | Go to Library Home |

| On a game card | Action |
| --- | --- |
| `i` | Play installed Hearts of Iron IV in Romacs on Linux |
| `p` | Recheck installation and ask Steam to play the game |
| `o` | Show a cached title in Steam, or play an installed game |
| `g` | Read current game details again |
| `?` | Show available actions |
| `b`, `q` | Return to Library |

The `p` and `o` actions use external Steam windows. The extension leaves Steam settings
alone. A launch message confirms only that a request was sent.
On systems with a user systemd manager, Steam starts in a separate user
unit. Otherwise the command runs detached.

## Play in Romacs

Build both binaries in this checkout. Only the optional `play` feature
pulls in the display and input dependencies. Romacs itself needs no rebuild.

```sh
cargo build --release --locked --features play
```

Use graphical Romacs with external surfaces, Linux with pidfds, Weston
with its headless GL backend and kiosk shell, and rootful Xwayland with
XTEST. The tested combination was Weston 16, Xwayland 24.1.14 and Mesa
26.3.3. On this machine Xwayland 26.1.0 dropped synthetic Shift and
Control state. Set `ROMACS_GAME_WESTON` and `ROMACS_GAME_XWAYLAND` to
executable paths if they are outside PATH. Set `ROMACS_GAME_MESA` to a
matching Mesa prefix if needed. These variables can be supplied at build
time and overridden at runtime.

Install the Windows build of HOI4 and Proton Experimental through Steam.
Run `M-x romacs-steam`, select Hearts of Iron IV, press `RET`, then `i`.
The card rechecks the installation. The host starts the installed
`hoi4.exe` directly under Proton, skips the Paradox launcher and shows the
game on a private display in `*Hearts of Iron IV*`. Initial setup
and loading can take several minutes. No camera mod is needed.

| In the game buffer | Action |
| --- | --- |
| `C-f`, `C-b`, `C-n`, `C-p` | Hold to pan right, left, down or up |
| `C-c k` | Type a chord such as `C-f`, then choose an arrow or `unbind` for this buffer |
| `M-x romacs-game-input-apply-profile` | Reapply a named profile, or clear remaps |
| `C-c C-f` | Toggle fullscreen |
| `C-c C-q` | Stop the game and close the buffer immediately |

After a game ends or fails, press `q` to close its status card.
On failure, the card includes up to five recent lines from the game's
standard error stream when available.

**Save in the game before quitting.** Killing the buffer or changing its
major mode also stops the game without prompting. The Proton prefix,
including its Documents folder, lives under
`$XDG_DATA_HOME/romacs-game/394360` (normally
`~/.local/share/romacs-game/394360`). It is separate from Steam's saves
and settings. Programs still have your user permissions. Only run trusted
programs. Steam Cloud, DLC, overlay, multiplayer and audio are unverified.

The picture scales to fit the window. Set `romacs-game-resolution` before
launch to change the default 1280×720. Local X11 programs must keep the
private display at its launch resolution. Use the normal pointer, clicks
and wheel. Romacs keeps Control, Alt and Meta for commands and remapping,
so game shortcuts such as Ctrl-click are unavailable. `C-c`, `C-x` and
`C-g` stay reserved. Numeric keypad keys and relative mouse capture are
unsupported.

With the checkout's Lisp directory on `load-path`, agents and Lisp callers
can also start a local X11 program with explicit arguments, then edit its
buffer's controls. The host reads input events as JSON lines and sends
frames separately through Romacs surface-frames v1.

```elisp
(require 'romacs-game-session)
(with-current-buffer (romacs-game-start "Vulkan" nil '("--" "vkcube" "--wsi" "xcb"))
  (romacs-game-input-set-key "C-f" 'right))
```

## Personal controls

Add this checkout's `lisp` directory to `load-path` and load
`(require 'romacs-game)`. Controls work independently of the Steam reader.
The default profiles for `hoi4` and `doom` map **C-f / C-b / C-n / C-p**
to **Right / Left / Down / Up**. Set a different profile in your init
with one Control-letter chord per direction.

```elisp
(romacs-game-set-keys 'doom
  '(("C-h" . left) ("C-j" . down) ("C-k" . up) ("C-l" . right)))
```

Editing a profile takes effect the next time you start a buffer, export or
apply it. Held keys keep their original targets until release.
The extension does not intercept desktop input.

### Optional native Hearts of Iron IV controls for external play

For HOI4 1.20, `M-x romacs-game-export-hoi4` reads the game installation
and writes a private mod to a new directory. It keeps the original arrows
as secondary keys. With the default profile, search, day/night, redeployment
and an air mission shortcut move to Ctrl+Shift with the same letter.

To try it, copy `romacs.mod` and `romacs/` into the game's user `mod/`
directory without overwriting existing files. Enable **Romacs Camera** in
the launcher. With the game closed, back up your user `settings.txt` and
try `keybind_profile="romacs.txt"`. The game references this setting for
custom profiles. The filename syntax, mod discovery and camera movement
still need an in-game check. To undo, restore the previous setting and
disable the mod.

Keep the generated interface copies private. Regenerate after game updates.
Other mods and personal bindings can conflict.

### Doom buffers

Run `M-x romacs-game-apply-doom-keys` in a Romacs Doom buffer or use
`(add-hook 'romacs-doom-mode-hook #'romacs-game-apply-doom-keys)`.
This replaces Control-to-arrow rules in that buffer and reserves both
Control keys for chords. Use F or the mouse to fire. Remove the hook
and start a new Doom buffer to restore your usual mappings.

## Which games appear?

The Rust command scans local files without signing in or calling a web API.
The CLI puts installed titles first. Library uses its own ordering.
The host checks Steam's app manifests across
the locations in `steamapps/libraryfolders.vdf`, including secondary drives.
It uses the installed bit in `StateFlags` and filters out known tools.
Last played comes from the manifest.

**Cached** means that the local package and app caches list a game but
no complete installation was found. Steam can retain stale entries,
including games from other accounts. This view cannot verify ownership.

Use `tag:installed` as a search hint. Library can ignore an unknown tag
when no games are installed. It can also keep an old installation tag on
an item retained for your history or personal tags. The card checks Steam's
files when opened, and Play checks again before sending a request.

A partial scan reports warnings and protects missing rows. Older Library
versions without partial scan support keep the previous results on a
warning. Artwork is optional and comes from the local Steam cache.

For an unusual installation set `romacs-steam-root` to the directory
containing `steamapps`. Set `romacs-steam-host-program` to use another
host build or `romacs-steam-program` to choose a Steam executable.

```sh
target/release/romacs-game-host library
target/release/romacs-game-host library --root /path/to/Steam
```

The single JSON response has `games` and `warnings` arrays. Games have
`appid`, `name`, `installed`, `last_played` (Unix seconds, 0 if unknown)
and `cover` (path or null). A missing Steam root is an error.

## Checks

```sh
cargo fmt --all -- --check
cargo test --locked
cargo test --locked --features play
cargo clippy --locked --all-targets --all-features -- -D warnings
```

Run the extension tests in a fresh Romacs process. They use temporary
fixtures and a fake Steam command.

```sh
romacs -Q --batch -L lisp -l tests/romacs-steam-tests.el \
  -l tests/romacs-game-tests.el -l tests/romacs-game-hoi4-tests.el \
  -l tests/romacs-game-input-tests.el -l tests/romacs-game-session-tests.el \
  -f ert-run-tests-batch-and-exit
```

Use synthetic fixtures in contributions. Keep account data, Steam caches
and game files out of issues and patches. Report sensitive problems
privately to a maintainer.
