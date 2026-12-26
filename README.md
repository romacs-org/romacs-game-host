# romacs-game-host

Browse and launch Steam games from the Romacs Library. The standalone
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
alone. A launch message confirms the request, not the game's startup.
On systems with a user systemd manager, Steam starts in a separate user
unit. Otherwise the command runs detached.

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

Run the UI tests in a fresh Romacs process. They use a temporary library
database, a fixture reader and a fake Steam command.

```sh
romacs -Q --batch -L lisp -l tests/romacs-steam-tests.el -f ert-run-tests-batch-and-exit
```
