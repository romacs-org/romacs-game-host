use crate::control::Game;
use anyhow::{Context, Result, ensure};
use romacs_game_host::{manifests, steam_root};
use std::env;
use std::ffi::{OsStr, OsString};
use std::fs::{self, File, TryLockError};
use std::io::ErrorKind;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const HOI4: u32 = 394360;
const PROTON: u32 = 1493710;

struct InstalledGame {
    appid: u32,
    install: PathBuf,
    exe: PathBuf,
    args: Vec<OsString>,
}

/// Keep the display, signal handlers and prefix lock outside the game's wrapper.
pub(super) fn program(wrapper: &[OsString], executable: &OsStr) -> Command {
    if let Some((first, rest)) = wrapper.split_first() {
        let mut cmd = Command::new(first);
        cmd.args(rest).arg(executable);
        cmd
    } else {
        Command::new(executable)
    }
}

/// Keep the returned directory lock open until the host has stopped the game.
pub(super) fn steam(
    root: Option<PathBuf>,
    game: Game,
    wrapper: &[OsString],
    stop: &AtomicBool,
) -> Result<(Command, File)> {
    let root = match root {
        Some(path) => path,
        None => steam_root().map_err(anyhow::Error::msg)?,
    };
    let data = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| {
            env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
                .map(|home| home.join(".local/share"))
        })
        .context("Set XDG_DATA_HOME or HOME to an absolute path for the game prefix")?;
    prepare(&root, &data, game, wrapper, stop)
}

fn resolve(root: &Path, game: Game) -> Result<InstalledGame> {
    let (appid, expected, exe, args) = match game {
        Game::Hoi4 => (
            HOI4,
            Some("Hearts of Iron IV"),
            PathBuf::from("hoi4.exe"),
            vec![OsString::from("-gdpr-compliant")],
        ),
        Game::Explicit { appid, exe, args } => (appid, None, exe, args),
    };
    let install =
        manifests::installed_dir(root, appid, expected, &exe, |_| true).with_context(|| {
            format!(
                "Missing installed {} ({appid}) with {}",
                expected.unwrap_or("game"),
                exe.display()
            )
        })?;
    Ok(InstalledGame {
        appid,
        exe: install.join(exe),
        install,
        args,
    })
}

fn prepare(
    root: &Path,
    data: &Path,
    game: Game,
    wrapper: &[OsString],
    stop: &AtomicBool,
) -> Result<(Command, File)> {
    ensure!(
        root.join("steamapps").is_dir() && !root.as_os_str().is_empty(),
        "Missing Steam library at {}",
        root.display()
    );
    let root = root.canonicalize()?;
    let game = resolve(&root, game)?;
    let proton =
        manifests::installed_executable(&root, PROTON, "Proton - Experimental", "proton", |path| {
            rustix::fs::access(path, rustix::fs::Access::EXEC_OK).is_ok()
        })
        .context("Missing installed Proton - Experimental (1493710) with executable proton")?;
    let (prefix, lock) = lock_prefix(data, game.appid, stop)?;
    Ok((command(&root, &game, &proton, &prefix, wrapper), lock))
}

fn command(
    root: &Path,
    game: &InstalledGame,
    proton: &Path,
    prefix: &Path,
    wrapper: &[OsString],
) -> Command {
    let mut command = program(wrapper, proton.as_os_str());
    let working_dir = game
        .exe
        .parent()
        .expect("verified game in Steam common directory");
    command
        .current_dir(working_dir)
        .arg("run")
        .arg(&game.exe)
        .args(&game.args)
        .env("STEAM_COMPAT_CLIENT_INSTALL_PATH", root)
        .env("STEAM_COMPAT_INSTALL_PATH", &game.install)
        .env("STEAM_COMPAT_DATA_PATH", prefix)
        .env("SteamAppId", game.appid.to_string())
        .env("SteamGameId", game.appid.to_string())
        .env("LANG", "en_US.UTF-8")
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("WINEPREFIX")
        .env_remove("PROTON_LOG")
        .env_remove("PROTON_LOG_DIR")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command
}

fn private_dir(parent: &Path, name: &str) -> Result<PathBuf> {
    let path = parent.join(name);
    if let Err(err) = fs::DirBuilder::new().mode(0o700).create(&path)
        && err.kind() != ErrorKind::AlreadyExists
    {
        return Err(err).with_context(|| format!("Cannot create {}", path.display()));
    }
    ensure!(
        path.symlink_metadata()?.is_dir(),
        "Expected a directory without symlinks at {}",
        path.display()
    );
    Ok(path)
}

// Frames can end before the previous host finishes reaping Proton's helpers.
fn wait_for_prefix(lock: &File, stop: &AtomicBool, deadline: Instant) -> Result<()> {
    loop {
        ensure!(!stop.load(Ordering::Relaxed), "Launch cancelled");
        match lock.try_lock() {
            Ok(()) => return Ok(()),
            Err(TryLockError::WouldBlock) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(e) => return Err(e.into()),
        }
    }
}

fn lock_prefix(data: &Path, appid: u32, stop: &AtomicBool) -> Result<(PathBuf, File)> {
    fs::create_dir_all(data)?;
    let base = private_dir(&data.canonicalize()?, "romacs-game")?;
    let prefix = private_dir(&base, &appid.to_string())?;
    let lock = File::open(&prefix)?;
    wait_for_prefix(&lock, stop, Instant::now() + Duration::from_secs(5)).with_context(|| {
        format!(
            "Cannot lock game prefix {} (already running?)",
            prefix.display()
        )
    })?;

    prepare_user_folders(&prefix)?;
    Ok((prefix, lock))
}

// Keep Wine's known folders local while leaving HOME available to the Steam SDK.
fn prepare_user_folders(prefix: &Path) -> Result<()> {
    let user = ["pfx", "drive_c", "users", "steamuser"]
        .into_iter()
        .try_fold(prefix.to_owned(), |parent, name| private_dir(&parent, name))?;
    for name in [
        "Documents",
        "Desktop",
        "Downloads",
        "Music",
        "Pictures",
        "Videos",
        "Saved Games",
        "AppData",
    ] {
        private_dir(&user, name)?;
    }
    let legacy = user.join("My Documents");
    if legacy.is_symlink() {
        ensure!(
            legacy.canonicalize()? == user.join("Documents"),
            "My Documents links outside the game prefix's Documents directory"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::{Target, parse};
    use std::collections::BTreeMap;
    use std::ffi::OsStr;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use tempfile::{TempDir, tempdir};

    fn prepare(root: &Path, data: &Path) -> Result<(Command, File)> {
        arguments(root, data, &["--appid", "394360"])
    }

    fn arguments(root: &Path, data: &Path, args: &[&str]) -> Result<(Command, File)> {
        let mut argv = vec![OsString::from("--root"), root.into()];
        argv.extend(args.iter().map(OsString::from));
        let Target::Steam(Some(dir), game) = parse(argv)?.target else {
            panic!("expected a Steam target with an explicit root")
        };
        assert_eq!(dir, root);
        super::prepare(&dir, data, game, &[], &AtomicBool::new(false))
    }

    fn install(root: &Path, id: u32, dir: &str, file: &str) -> Result<()> {
        let apps = root.join("steamapps");
        let game = apps.join("common").join(dir);
        fs::create_dir_all(&game)?;
        fs::write(
            apps.join(format!("appmanifest_{id}.acf")),
            format!(r#"AppState {{ appid {id} StateFlags 4 name "{dir}" installdir "{dir}" }}"#),
        )?;
        fs::write(game.join(file), [])?;
        fs::set_permissions(game.join(file), fs::Permissions::from_mode(0o700))?;
        Ok(())
    }

    fn fixture() -> Result<TempDir> {
        let dir = tempdir()?;
        let root = dir.path();
        let other = root.join("games $drive");
        install(root, 1493710, "Proton - Experimental", "proton")?;
        install(&other, 394360, "Hearts of Iron IV", "hoi4.exe")?;
        fs::write(
            root.join("steamapps/libraryfolders.vdf"),
            format!(r#"LibraryFolders {{ 1 {{ path "{}" }} }}"#, other.display()),
        )?;
        Ok(dir)
    }

    fn third_title(root: &Path) -> Result<PathBuf> {
        let apps = root.join("games $drive/steamapps");
        let install = apps.join("common/Another Game");
        fs::create_dir_all(install.join("bin"))?;
        fs::write(install.join("bin/play me.exe"), [])?;
        fs::write(
            apps.join("appmanifest_42.acf"),
            r#"AppState { appid 42 StateFlags 6 installdir "Another Game" }"#,
        )?;
        Ok(install)
    }

    #[test]
    fn nested_executable_from_nameless_manifest_gets_literal_argv_and_steam_paths() -> Result<()> {
        let dir = fixture()?;
        let root = dir.path().canonicalize()?;
        let install = third_title(&root)?;
        let args = ["a b", ";", "$HOME", "$(echo x)", "", "--width", "--"];
        let mut argv = vec!["--appid", "42", "--exe", "bin/play me.exe", "--"];
        argv.extend(args);
        let (cmd, _lock) = arguments(&root, &root.join("data"), &argv)?;
        assert_eq!(
            cmd.get_program(),
            root.join("steamapps/common/Proton - Experimental/proton")
        );
        assert_eq!(cmd.get_current_dir(), Some(install.join("bin").as_path()));
        let mut actual = cmd.get_args();
        assert_eq!(actual.next(), Some(OsStr::new("run")));
        assert_eq!(
            actual.next(),
            Some(install.join("bin/play me.exe").as_os_str())
        );
        assert!(actual.eq(args));
        let env: BTreeMap<_, _> = cmd.get_envs().collect();
        for (key, value) in [
            ("STEAM_COMPAT_DATA_PATH", root.join("data/romacs-game/42")),
            ("STEAM_COMPAT_CLIENT_INSTALL_PATH", root),
            ("STEAM_COMPAT_INSTALL_PATH", install),
            ("SteamAppId", "42".into()),
            ("SteamGameId", "42".into()),
        ] {
            assert_eq!(env[OsStr::new(key)], Some(value.as_os_str()), "{key}");
        }
        Ok(())
    }

    #[test]
    fn different_apps_hold_independent_prefix_locks() -> Result<()> {
        let dir = fixture()?;
        let root = dir.path();
        let data = root.join("data");
        third_title(root)?;
        let (_, _legacy) = prepare(root, &data)?;
        let (cmd, _other) = arguments(root, &data, &["--appid", "42", "--exe", "bin/play me.exe"])?;
        assert_eq!(cmd.get_args().len(), 2);
        for id in ["394360", "42"] {
            let prefix = data.join("romacs-game").join(id);
            assert!(
                prefix
                    .join("pfx/drive_c/users/steamuser/Documents")
                    .is_dir()
            );
            assert!(matches!(
                File::open(prefix)?.try_lock(),
                Err(TryLockError::WouldBlock)
            ));
        }
        Ok(())
    }

    #[test]
    fn library_launches_pass_only_the_selected_games_arguments() -> Result<()> {
        let dir = fixture()?;
        let root = dir.path();
        let data = root.join("data");
        install(root, 814380, "Sekiro", "sekiro.exe")?;
        let (wolf, _wolf_lock) =
            arguments(root, &data, &["--appid", "814380", "--exe", "sekiro.exe"])?;
        assert_eq!(wolf.get_args().len(), 2);
        assert!(Path::new(wolf.get_args().nth(1).unwrap()).ends_with("Sekiro/sekiro.exe"));
        let (map, _map_lock) = arguments(
            root,
            &data,
            &[
                "--appid",
                "394360",
                "--exe",
                "hoi4.exe",
                "--",
                "-gdpr-compliant",
            ],
        )?;
        assert_eq!(map.get_args().len(), 3);
        assert_eq!(map.get_args().last(), Some(OsStr::new("-gdpr-compliant")));
        Ok(())
    }

    #[test]
    fn explicit_hoi4_does_not_inherit_the_legacy_defaults() -> Result<()> {
        let dir = fixture()?;
        let root = dir.path();
        let data = root.join("data");
        fs::remove_dir_all(root.join("games $drive/steamapps/common/Hearts of Iron IV"))?;
        install(root, HOI4, "Alternate", "hoi4.exe")?;
        assert!(prepare(root, &data).is_err());
        assert!(!data.exists());
        let (cmd, _lock) = arguments(root, &data, &["--appid", "394360", "--exe", "hoi4.exe"])?;
        assert_eq!(cmd.get_args().len(), 2);
        Ok(())
    }

    #[test]
    fn rejects_bad_relative_paths_and_links_before_creating_data() -> Result<()> {
        let dir = fixture()?;
        let root = dir.path();
        let data = root.join("data");
        let install = third_title(root)?;
        let exe = install.join("bin/play me.exe");
        symlink(&exe, install.join("link.exe"))?;
        symlink("bin", install.join("alias"))?;
        for file in [
            exe.to_str().unwrap(),
            "../Hearts of Iron IV/hoi4.exe",
            "bin/../bin/play me.exe",
            "bin/./play me.exe",
            "./bin/play me.exe",
            "bin//play me.exe",
            "bin/play me.exe/",
            "bin",
            "missing.exe",
            "link.exe",
            "alias/play me.exe",
        ] {
            assert!(
                arguments(root, &data, &["--appid", "42", "--exe", file]).is_err(),
                "{file}"
            );
        }
        assert!(!data.exists());
        Ok(())
    }

    #[test]
    fn resolve_library_aliases_before_validating_manifest_paths() -> Result<()> {
        for component in ["games $drive", "games $drive/steamapps", "steamapps"] {
            let dir = fixture()?;
            let root = dir.path();
            let path = root.join(component);
            fs::rename(&path, root.join("real"))?;
            symlink(root.join("real"), &path)?;
            assert!(manifests::read(root, &mut Vec::new()).contains_key(&HOI4));
            let (cmd, _lock) = prepare(root, &root.join("data"))?;
            assert!(Path::new(cmd.get_program()).is_file());
            assert!(Path::new(cmd.get_args().nth(1).unwrap()).is_file());
        }
        Ok(())
    }

    #[test]
    fn redirected_library_index_cannot_select_an_installation() -> Result<()> {
        let dir = fixture()?;
        let root = dir.path();
        let data = root.join("data");
        let path = root.join("steamapps/libraryfolders.vdf");
        fs::rename(&path, root.join("redirect"))?;
        symlink(root.join("redirect"), &path)?;
        assert!(prepare(root, &data).is_err());
        assert!(!data.exists());
        Ok(())
    }

    #[test]
    fn invalid_or_redirected_manifest_cannot_select_an_installation() -> Result<()> {
        let dir = fixture()?;
        let root = dir.path();
        let data = root.join("data");
        let install = third_title(root)?;
        let manifest = root.join("games $drive/steamapps/appmanifest_42.acf");
        let launch = || arguments(root, &data, &["--appid", "42", "--exe", "bin/play me.exe"]);
        fs::rename(&manifest, root.join("copy"))?;
        symlink(root.join("copy"), &manifest)?;
        assert!(launch().is_err());
        fs::remove_file(&manifest)?;
        symlink(&install, install.with_file_name("alias"))?;
        for (id, flags, name) in [
            (43, 4, "Another Game"),
            (42, 2, "Another Game"),
            (42, 4, "alias"),
            (42, 4, "../common/Another Game"),
            (42, 4, install.to_str().unwrap()),
        ] {
            fs::write(
                &manifest,
                format!(r#"AppState {{ appid {id} StateFlags {flags} installdir "{name}" }}"#),
            )?;
            assert!(launch().is_err(), "{name}");
        }
        assert!(!data.exists());
        Ok(())
    }

    #[test]
    fn skips_non_executable_proton_in_an_earlier_library() -> Result<()> {
        let dir = fixture()?;
        let root = dir.path();
        let other = root.join("games $drive");
        install(&other, PROTON, "Proton - Experimental", "proton")?;
        let binary = "steamapps/common/Proton - Experimental/proton";
        fs::set_permissions(other.join(binary), fs::Permissions::from_mode(0o600))?;
        let (cmd, _lock) = prepare(root, &root.join("data"))?;
        assert_eq!(cmd.get_program(), root.canonicalize()?.join(binary));
        Ok(())
    }

    #[test]
    fn direct_proton_argv_and_environment_across_libraries() -> Result<()> {
        let dir = fixture()?;
        let root = dir.path().canonicalize()?;
        let game = root.join("games $drive/steamapps/common/Hearts of Iron IV");
        let proton = root.join("steamapps/common/Proton - Experimental/proton");
        let (cmd, _lock) = prepare(&root, &root.join("data"))?;
        assert_eq!(cmd.get_program(), proton);
        assert_eq!(cmd.get_current_dir(), Some(game.as_path()));
        assert_eq!(
            cmd.get_args().collect::<Vec<_>>(),
            [
                OsStr::new("run"),
                game.join("hoi4.exe").as_os_str(),
                OsStr::new("-gdpr-compliant")
            ]
        );
        let env: BTreeMap<_, _> = cmd.get_envs().collect();
        for (key, value) in [
            (
                "STEAM_COMPAT_DATA_PATH",
                root.join("data/romacs-game/394360"),
            ),
            ("STEAM_COMPAT_CLIENT_INSTALL_PATH", root),
            ("STEAM_COMPAT_INSTALL_PATH", game),
            ("SteamAppId", "394360".into()),
            ("SteamGameId", "394360".into()),
            ("LANG", "en_US.UTF-8".into()),
        ] {
            assert_eq!(env[OsStr::new(key)], Some(value.as_os_str()), "{key}");
        }
        assert!(!env.contains_key(OsStr::new("HOME")));
        for key in ["PROTON_LOG", "WAYLAND_DISPLAY", "WINEPREFIX"] {
            assert_eq!(env[OsStr::new(key)], None);
        }
        Ok(())
    }

    #[test]
    fn missing_or_inconsistent_evidence_never_creates_a_prefix() -> Result<()> {
        let dir = fixture()?;
        let root = dir.path();
        let data = root.join("data");
        let manifest = root.join("steamapps/appmanifest_1493710.acf");
        fs::remove_file(&manifest)?;
        assert!(prepare(root, &data).is_err());
        for (id, flags, name) in [
            (394360, 4, "Proton - Experimental"),
            (1493710, 2, "Proton - Experimental"),
            (1493710, 4, "../common/Proton - Experimental"),
            (1493710, 4, "Proton"),
        ] {
            fs::write(
                &manifest,
                format!(
                    r#"AppState {{ appid {id} StateFlags {flags} name Proton installdir "{name}" }}"#
                ),
            )?;
            assert!(prepare(root, &data).is_err());
        }
        assert!(!data.exists());
        Ok(())
    }

    #[test]
    fn rejects_missing_or_redirected_game_and_non_executable_proton() -> Result<()> {
        let dir = fixture()?;
        let root = dir.path();
        let data = root.join("data");
        let game = root.join("games $drive/steamapps/common/Hearts of Iron IV/hoi4.exe");
        let proton = root.join("steamapps/common/Proton - Experimental/proton");
        fs::set_permissions(&proton, fs::Permissions::from_mode(0o600))?;
        assert!(prepare(root, &data).is_err());
        fs::set_permissions(&proton, fs::Permissions::from_mode(0o700))?;
        fs::remove_file(&game)?;
        assert!(prepare(root, &data).is_err());
        symlink(proton, game)?;
        assert!(prepare(root, &data).is_err());
        assert!(!data.exists());
        Ok(())
    }

    #[test]
    fn prefix_is_private_persistent_and_exclusive_until_drop() -> Result<()> {
        let dir = fixture()?;
        let root = dir.path();
        let data = root.join("data");
        let user = data.join("romacs-game/394360/pfx/drive_c/users/steamuser");
        let (_, lock) = prepare(root, &data)?;
        let docs = user.join("Documents");
        assert!(docs.symlink_metadata()?.is_dir());
        fs::write(docs.join("save"), b"keep")?;
        symlink("./Documents", user.join("My Documents"))?;
        let next = File::open(data.join("romacs-game/394360"))?;
        assert!(wait_for_prefix(&next, &AtomicBool::new(false), Instant::now()).is_err());
        let deadline = Instant::now() + Duration::from_secs(2);
        assert!(wait_for_prefix(&next, &AtomicBool::new(true), deadline).is_err());
        assert!(Instant::now() < deadline);
        let cleanup = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(150));
            drop(lock);
        });
        let _second = prepare(root, &data)?;
        cleanup.join().unwrap();
        assert!(matches!(next.try_lock(), Err(TryLockError::WouldBlock)));
        assert_eq!(fs::read(docs.join("save"))?, b"keep");
        Ok(())
    }

    #[test]
    fn rejects_aliases_to_another_prefix_or_documents() -> Result<()> {
        for component in [
            "romacs-game",
            "romacs-game/394360",
            "romacs-game/394360/pfx",
            "romacs-game/394360/pfx/drive_c/users/steamuser/Documents",
            "romacs-game/394360/pfx/drive_c/users/steamuser/My Documents",
        ] {
            let dir = fixture()?;
            let root = dir.path();
            let data = root.join("data");
            let link = data.join(component);
            let other = root.join("other");
            fs::create_dir(&other)?;
            fs::create_dir_all(link.parent().unwrap())?;
            symlink(&other, link)?;
            assert!(prepare(root, &data).is_err());
            assert!(fs::read_dir(other)?.next().is_none());
        }
        Ok(())
    }
}
