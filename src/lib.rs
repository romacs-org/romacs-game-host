pub mod manifests;

use std::env;
use std::path::PathBuf;

/// Locate Steam in the current user's data or home directories.
pub fn steam_root() -> Result<PathBuf, String> {
    let home = env::var_os("HOME")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from);
    let data = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute());
    let candidates = [
        data.map(|dir| dir.join("Steam")),
        home.as_ref().map(|dir| dir.join(".local/share/Steam")),
        home.as_ref().map(|dir| dir.join(".steam/steam")),
        home.map(|dir| dir.join(".var/app/com.valvesoftware.Steam/.local/share/Steam")),
    ];
    candidates
        .into_iter()
        .flatten()
        .find(|p| p.join("steamapps").is_dir())
        .ok_or_else(|| "No Steam library found. Specify the Steam directory with --root.".into())
}
