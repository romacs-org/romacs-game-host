# romacs-game-host

Browse a local Steam library inside Romacs. Press `RET` to see a game's
cover, installation status, App ID and last played date when available.
Selection stays in Romacs. Only `o` asks the Steam client to do anything.

## Run from this checkout

Use a recent Linux Romacs with `romacs-list` and `romacs-key-hint`, and
Rust with edition 2024 support. The host builds separately from Romacs.

```sh
cargo build --release --locked
```

In Romacs, use `M-x load-file` on `lisp/romacs-steam.el` and run
`M-x romacs-steam`. To keep the command available, add the extension's
`lisp` directory to `load-path` and require `romacs-steam` in your init.

| Key | Library |
| --- | --- |
| `n`, `p` | Move between games |
| `/` | Filter by title or App ID. Clear the filter to see all games. |
| `RET` | Inspect the selected game |
| `g` | Read the library again |
| `w` | Show scan warnings |
| `q` | Quit |

In game details, `b` returns to the list. Pressing `o` asks Steam to
**launch** an installed game or show the library page for a cached title.
Games still open in external windows. No Steam settings are changed by
the extension.

## Which games appear?

The Rust command scans local files without signing in or calling a web API.
Installed titles come first. The host checks Steam's app manifests across
the locations in `steamapps/libraryfolders.vdf`, including secondary drives.
It uses the installed bit in `StateFlags` and filters out known tools.
Last played comes from the manifest.

**Cached** means that the local package and app caches list a game but
no complete installation was found. Steam can retain stale entries,
including games from other accounts. This view cannot verify ownership.
Missing or unreadable cache files produce warnings. Usable manifests
and other readable shards still contribute results. Artwork is optional
and comes from the local Steam cache.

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
reader and a fake Steam command.

```sh
romacs -Q --batch -L lisp -l tests/romacs-steam-tests.el -f ert-run-tests-batch-and-exit
```
