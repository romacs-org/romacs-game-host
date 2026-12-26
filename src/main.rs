mod catalog;
mod manifests;

use serde_json::{Value, json};
use std::cmp::Reverse;
use std::env;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const USAGE: &str = "Usage: romacs-game-host library [--root STEAM_DIRECTORY]";

fn steam_root() -> Result<PathBuf, String> {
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

fn requested_root() -> Result<PathBuf, String> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    match args.as_slice() {
        [cmd] if cmd == "library" => steam_root(),
        [cmd, flag, path] if cmd == "library" && flag == "--root" => {
            let root = Path::new(path);
            if root.join("steamapps").is_dir() && !path.is_empty() {
                std::path::absolute(root).map_err(|err| err.to_string())
            } else {
                Err(format!("Missing Steam library at {}", root.display()))
            }
        }
        _ => Err(USAGE.to_owned()),
    }
}

fn cover(cache: &Path, id: u32) -> Option<String> {
    let dir = cache.join(id.to_string());
    let mut folders = vec![dir.clone()];
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let name = entry.file_name();
        if name.len() == 40
            && name.as_encoded_bytes().iter().all(u8::is_ascii_hexdigit)
            && entry.file_type().is_ok_and(|kind| kind.is_dir())
        {
            folders.push(entry.path());
        }
    }
    folders.sort();
    [
        "library_600x900.jpg",
        "library_capsule.jpg",
        "library_header.jpg",
        "header.jpg",
    ]
    .into_iter()
    .flat_map(|file| folders.iter().map(move |dir| dir.join(file)))
    .find(|file| file.is_file())
    .and_then(|path| path.into_os_string().into_string().ok())
}

fn library(root: &Path) -> Value {
    let mut warnings = Vec::new();
    let installed = manifests::read(root, &mut warnings);
    let catalog::Catalog {
        games: mut titles,
        non_games,
    } = catalog::read(root, &mut warnings);
    for (&id, game) in &installed {
        if !non_games.contains(&id) {
            titles.insert(id, game.name.clone());
        }
    }
    let mut entries: Vec<_> = titles.into_iter().collect();
    entries.sort_by_cached_key(|(id, title)| {
        let played = installed.get(id).map(|game| game.last_played);
        (Reverse(played), title.to_lowercase())
    });
    let cache = root.join("appcache/librarycache");
    let games: Vec<_> = entries
        .into_iter()
        .map(|(id, name)| {
            let game = installed.get(&id);
            json!({
                "appid": id,
                "name": name,
                "installed": game.is_some(),
                "last_played": game.map_or(0, |g| g.last_played),
                "cover": cover(&cache, id),
            })
        })
        .collect();
    json!({"games": games, "warnings": warnings})
}

fn run() -> Result<(), String> {
    let root = requested_root()?;
    let result = library(&root);
    writeln!(io::stdout().lock(), "{result}").map_err(|err| err.to_string())
}

fn main() -> ExitCode {
    if env::args_os().nth(1).is_some_and(|s| s == "--help") {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}
