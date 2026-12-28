# Using romacs-game-host

Browse Steam games in the Romacs Library and change their controls with Lisp.
The standalone Rust reader uses local metadata. An optional Linux host
runs compatible Windows games in a Romacs buffer through Proton. Library
owns search, previews, tags, history and links. Opening a game card never
starts Steam.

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
| `i` | Play a registered, installed game in Romacs on Linux |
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

Install Proton Experimental and the Windows game through Steam. Rebuild the
play host when upgrading from the HOI4-only version. Run `M-x romacs-steam`,
select a game, press `RET`, then `i`. The card rechecks the installation.
The game runs on a private display. Selecting it again returns to the
same buffer. First launch can take several minutes.

- **Hearts of Iron IV** runs directly, skipping the Paradox launcher.
  The in-buffer controls work without a mod.
- **Sekiro** needs Steam running and signed in before launch. Without it
  the game may hand off to Steam outside Romacs. In a Romacs buffer we tested
  movement, jumping, attacking, guarding and mouse camera control.

| In the game buffer | Action |
| --- | --- |
| `C-f`, `C-b`, `C-n`, `C-p` | Pan in HOI4 or turn the Sekiro camera right, left, down, up |
| `C-c C-k` | Edit a key for this buffer, or choose `unbind` |
| `C-c C-m` (shown as `C-c RET`) | Toggle relative mouse capture. `C-g` releases it |
| `M-x romacs-game-input-apply-profile` | Reapply a named profile, or clear remaps |
| `C-c C-f` | Toggle fullscreen |
| `C-c C-q` | Stop the game and close the buffer immediately |

After a game ends or fails, press `q` to close its status card.
On failure, the card includes up to five recent lines from the game's
standard error stream when available.

### Sekiro controls

Move with WASD. Tap a camera chord to nudge the view or hold it to turn.
You can keep moving while turning. The visible pointer stays in Romacs.
Click once inside the game or press `C-c C-m` to capture it. The first
click only grabs the mouse. While captured, move the mouse in a menu to
see the game's own cursor. Press `C-g` to release it.

| Action | Key | With Control held |
| --- | --- | --- |
| Attack | `j` | `C-j` |
| Deflect or hold to guard | `k` | `C-k` |
| Lock on or reset view | `l` | `C-l` |
| Dodge or hold to sprint | `;` or Shift | `C-o` |

Use `h` for the prosthetic tool, `f` for the grapple and Space to jump.
These bindings assume Sekiro's default
keyboard and mouse settings. To use the previous movement chords and
absolute pointer, run `M-x romacs-game-input-apply-profile` and choose
`sekiro-menu`. Choose `sekiro` to switch back.

### Saves and display

**Save in the game before quitting.** Killing the buffer or changing its
major mode also stops the game without prompting. The Proton prefix,
including its Documents folder, lives under
`$XDG_DATA_HOME/romacs-game/<appid>` (normally
`~/.local/share/romacs-game/<appid>`). It is separate from Steam's saves
and settings. Programs still have your user permissions. Only run trusted
programs. Steam Cloud, DLC, overlay, multiplayer and audio are unverified.

With a systemd user manager, a Steam game runs in a scope of its own named
`app-steam-app<appid>-<number>.scope`, as Steam does. Desktop tools that
watch or limit games then see it apart from Romacs. Local programs run
inside Romacs's own unit.

Games start at the launch monitor's resolution, even in a split. Romacs
fits that resolution within 3840×2160 and uses 1280×720 if it cannot
identify the monitor. Resizing a window only scales the picture. For a
fixed size, evaluate `(setq romacs-game-resolution '(1920 . 1080))` before
launch. Local X11 programs must keep the private display at its launch
resolution.

Use the normal pointer, clicks and wheel. Romacs keeps Control, Alt and
Meta for commands and remapping,
so game shortcuts such as Ctrl-click are unavailable. `C-c`, `C-x` and
`C-g` stay reserved. Numeric keypad keys are unsupported. Capture is opt-in.
After losing focus, use `C-c C-m` to capture again.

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

Add this checkout's `lisp` directory to `load-path`. You or an agent can
evaluate this example from any buffer to change how quickly the keyboard
turns the camera. The default is 720 relative mouse units per second.

```elisp
(require 'romacs-game)
(setq romacs-game-camera-speed 480)
```

The setter validates and replaces the whole profile. To change just
one binding, copy the existing profile and edit that copy.

```elisp
(let ((keys (copy-tree (romacs-game-bindings 'sekiro))))
  (setf (alist-get "i" keys nil nil #'equal) 'look-up)
  (romacs-game-set-keys 'sekiro keys))
```

- Changes apply immediately to buffers using that profile. Held keys keep
  their original targets until release. Buffer edits made with `C-c C-k`
  or `romacs-game-input-set-key` take priority, including local unbinds.
  Reapply the profile to discard local edits. No desktop input is intercepted.
- Put the setter call in your init for persistence. A saved custom value of
  `romacs-game-key-profiles` replaces the defaults. Add any missing profile
  with the setter before launching that game.
- Sources are plain keyboard keys or Control with a letter, digit or one of
  `;',./-=`, except the reserved chords above. These run no Romacs command. While Control is held, unmapped chords do not
  reach the game. Targets include letters, digits, `"SPC"`, `"RET"`, `"ESC"`,
  physical codes such as `"KeyW"`, arrow symbols and `mouse-1` through `mouse-5`.
  Use `look-left`, `look-right`, `look-up` and `look-down` to move the camera.
  A list presses its targets together, as in `("C-j" . (mouse-3 mouse-1))`
  for a Sekiro combat art.
  Profiles with camera bindings allow Control chords while holding Shift.
  Add a profile to `romacs-game-mouse-look-profiles` for click-to-capture.
  The separate Doom adapter and native HOI4 exporter require Control-to-arrow
  rules. Run those commands again after changing their profiles.

### Register another game

Each `romacs-steam-game-profiles` entry contains a numeric Steam App ID,
a key profile symbol (or `nil` for no remaps), an executable relative to
the installation and optional literal arguments. Use the actual ID and
filename for your game in place of these example values.

```elisp
(require 'romacs-steam)
(require 'romacs-game)
(romacs-game-set-keys 'example '(("C-f" . right) ("j" . mouse-1)))
(add-to-list 'romacs-steam-game-profiles
             '(123456 example "bin/Example Game.exe" "--windowed"))
```

Refresh the game card with `g`. Each command runs directly through Proton
with the executable's directory as its working directory. Arguments are
passed without shell expansion. Games that need a separate launcher,
runtime or Steam services may require `p` for external play.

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

## Frame transfer on Linux

The host aims for 60 frames per second. It uses XRender and MIT-SHM 1.2
when available and falls back to XGetImage on older servers.

For faster high-resolution play when Xwayland and Romacs use the same
Vulkan-capable GPU, evaluate this before starting a game.

```elisp
(setenv "ROMACS_GAME_DMABUF" "1")
```

This keeps the picture on the GPU. It requires DRI3 1.2, Composite and
a compatible Vulkan importer. If export fails, the host stops before
launch. Romacs can acknowledge a frame even if the driver rejected it.
If the picture freezes or stays black, quit the game, evaluate
`(setenv "ROMACS_GAME_DMABUF" nil)` and launch again.

Neither path changes the game's frame limit.
