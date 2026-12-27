use anyhow::{Context, Result, ensure};
use romacs_game_host::{manifests, steam_root};
use std::env;
use std::fs::{self, File, TryLockError};
use std::io::ErrorKind;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const HOI4: u32 = 394360;
const PROTON: u32 = 1493710;

/// Keep the returned directory lock open until the host has stopped the game.
pub(super) fn hoi4(root: Option<PathBuf>, stop: &AtomicBool) -> Result<(Command, File)> {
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
        .context("Set XDG_DATA_HOME or HOME to an absolute path for the HOI4 prefix")?;
    prepare(&root, &data, stop)
}

fn prepare(root: &Path, data: &Path, stop: &AtomicBool) -> Result<(Command, File)> {
    ensure!(
        root.join("steamapps").is_dir() && !root.as_os_str().is_empty(),
        "Missing Steam library at {}",
        root.display()
    );
    let root = root.canonicalize()?;
    let game =
        manifests::installed_executable(&root, HOI4, "Hearts of Iron IV", "hoi4.exe", |_| true)
            .context("Missing installed Hearts of Iron IV (394360) with hoi4.exe")?;
    let proton =
        manifests::installed_executable(&root, PROTON, "Proton - Experimental", "proton", |path| {
            rustix::fs::access(path, rustix::fs::Access::EXEC_OK).is_ok()
        })
        .context("Missing installed Proton - Experimental (1493710) with executable proton")?;
    let (prefix, lock) = lock_prefix(data, stop)?;
    Ok((command(&root, &game, &proton, &prefix), lock))
}

fn command(root: &Path, game: &Path, proton: &Path, prefix: &Path) -> Command {
    let mut command = Command::new(proton);
    let install = game
        .parent()
        .expect("verified game in Steam common directory");
    command
        .current_dir(install)
        .arg("run")
        .arg(game)
        .arg("-gdpr-compliant")
        .env("STEAM_COMPAT_CLIENT_INSTALL_PATH", root)
        .env("STEAM_COMPAT_INSTALL_PATH", install)
        .env("STEAM_COMPAT_DATA_PATH", prefix)
        .env("SteamAppId", HOI4.to_string())
        .env("SteamGameId", HOI4.to_string())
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

fn lock_prefix(data: &Path, stop: &AtomicBool) -> Result<(PathBuf, File)> {
    fs::create_dir_all(data)?;
    let base = private_dir(&data.canonicalize()?, "romacs-game")?;
    let prefix = private_dir(&base, &HOI4.to_string())?;
    let lock = File::open(&prefix)?;
    wait_for_prefix(&lock, stop, Instant::now() + Duration::from_secs(5)).with_context(|| {
        format!(
            "Cannot lock HOI4 prefix {} (already running?)",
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
            "My Documents links outside the HOI4 prefix's Documents directory"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::ffi::OsStr;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use tempfile::{TempDir, tempdir};

    fn prepare(root: &Path, data: &Path) -> Result<(Command, File)> {
        super::prepare(root, data, &AtomicBool::new(false))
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
