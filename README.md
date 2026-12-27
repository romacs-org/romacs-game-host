# romacs-game-host

Browse and launch Steam games from the Romacs Library. Configure
per-game controls in Lisp for Hearts of Iron IV and Doom. The standalone
Rust program reads local metadata. Library owns search, previews, tags,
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
| `p` | Recheck installation and ask Steam to play the game |
| `o` | Show a cached title in Steam, or play an installed game |
| `g` | Read current game details again |
| `?` | Show available actions |
| `b`, `q` | Return to Library |

Games run in external Steam windows. The extension leaves Steam settings
alone. A launch message confirms only that a request was sent.
On systems with a user systemd manager, Steam starts in a separate user
unit. Otherwise the command runs detached.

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

Editing a profile takes effect the next time you export or apply it.
Launching from Library never changes bindings. Each game needs an adapter.
The extension does not intercept desktop input.

### Native Hearts of Iron IV controls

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
cargo clippy --locked --all-targets -- -D warnings
```

Run the extension tests in a fresh Romacs process. They use temporary
fixtures and a fake Steam command.

```sh
romacs -Q --batch -L lisp -l tests/romacs-steam-tests.el \
  -l tests/romacs-game-tests.el -l tests/romacs-game-hoi4-tests.el \
  -f ert-run-tests-batch-and-exit
```

Use synthetic fixtures in contributions. Keep account data, Steam caches
and game files out of issues and patches. Report sensitive problems
privately to a maintainer.
