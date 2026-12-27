use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

#[derive(Debug)]
pub struct Installed {
    pub name: String,
    pub last_played: u64,
}

/// Scan local manifest evidence, keeping the most recent copy of each game.
/// An inaccessible library or malformed file does not prevent other results.
pub fn read(root: &Path, warnings: &mut Vec<String>) -> BTreeMap<u32, Installed> {
    let mut games = BTreeMap::<u32, Installed>::new();
    for dir in library_dirs(root, warnings) {
        let Some(entries) = checked(fs::read_dir(&dir), &dir, warnings) else {
            continue;
        };
        for entry in entries {
            let Some(entry) = checked(entry, &dir, warnings) else {
                continue;
            };
            let path = entry.path();
            let Some(id) = manifest_id(&path) else {
                continue;
            };
            let result = load(&path, "appstate").and_then(|fields| installed(id, &fields));
            if let Some(game) = checked(result, &path, warnings).flatten()
                && games
                    .get(&id)
                    .is_none_or(|old| game.last_played > old.last_played)
            {
                games.insert(id, game);
            }
        }
    }
    games
}

fn checked<T>(result: io::Result<T>, path: &Path, warnings: &mut Vec<String>) -> Option<T> {
    result
        .inspect_err(|e| warnings.push(format!("{}: {e}", path.display())))
        .ok()
}

fn library_dirs(root: &Path, warnings: &mut Vec<String>) -> BTreeSet<PathBuf> {
    let primary = root.join("steamapps");
    let folders = primary.join("libraryfolders.vdf");
    let mut dirs = BTreeSet::from([primary.canonicalize().unwrap_or(primary)]);
    let entries = match load(&folders, "libraryfolders") {
        Ok(entries) => entries,
        Err(e) => {
            if e.kind() != io::ErrorKind::NotFound {
                warnings.push(format!("{}: {e}", folders.display()));
            }
            return dirs;
        }
    };
    for (key, entry) in entries {
        if decimal(&key).is_none() {
            continue;
        }
        let path = match &entry {
            Value::Text(path) => Path::new(path),
            Value::Object(fields) => Path::new(text(fields, "path").unwrap_or_default()),
        };
        if path.is_absolute() {
            let apps = path.join("steamapps");
            dirs.insert(apps.canonicalize().unwrap_or(apps));
        } else {
            warnings.push(format!(
                "{}: invalid library path at {key}",
                folders.display()
            ));
        }
    }
    dirs
}

fn manifest_id(path: &Path) -> Option<u32> {
    let id = path
        .file_name()?
        .to_str()?
        .strip_prefix("appmanifest_")?
        .strip_suffix(".acf")?;
    decimal(id)
}

fn decimal(s: &str) -> Option<u32> {
    if s.bytes().all(|c| c.is_ascii_digit()) {
        s.parse().ok()
    } else {
        None
    }
}

fn fully_installed(id: u32, fields: &Fields) -> io::Result<bool> {
    let number = |key| text(fields, key).and_then(decimal);
    if id == 0 || number("appid") != Some(id) {
        return Err(io::Error::other("missing or mismatched appid"));
    }
    let flags = number("stateflags").ok_or_else(|| io::Error::other("invalid StateFlags"))?;
    Ok(flags & 4 != 0)
}

/// Find a game or tool only when its manifest and canonical file agree.
/// Both names must be single path components supplied by the caller.
pub fn installed_executable(
    root: &Path,
    id: u32,
    dir: &str,
    file: &str,
    usable: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    if Path::new(file).file_name()? != file {
        return None;
    }
    installed_dir(root, id, Some(dir), Path::new(file), usable).map(|path| path.join(file))
}

fn valid_component(name: &[u8]) -> bool {
    !matches!(name, b"" | b"." | b"..")
        && !name.iter().any(|c| matches!(c, b'/' | b'\\' | b':' | 0))
}

/// Find the manifest's install directory containing a regular, unredirected
/// relative file. An optional directory constraint pins a known installation.
pub fn installed_dir(
    root: &Path,
    id: u32,
    expected: Option<&str>,
    file: &Path,
    usable: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    let relative = file.as_os_str().as_encoded_bytes();
    if !relative.split(|c| *c == b'/').all(valid_component) {
        return None;
    }
    let root = root.canonicalize().ok()?;
    let primary = root.join("steamapps");
    if primary.join("libraryfolders.vdf").is_symlink() {
        return None;
    }
    library_dirs(&root, &mut Vec::new())
        .into_iter()
        .find_map(|apps| {
            let manifest = apps.join(format!("appmanifest_{id}.acf"));
            if manifest.canonicalize().ok()? != manifest {
                return None;
            }
            let fields = load(&manifest, "appstate").ok()?;
            let dir = text(&fields, "installdir")?;
            if !fully_installed(id, &fields).ok()?
                || !valid_component(dir.as_bytes())
                || expected.is_some_and(|name| name != dir)
            {
                return None;
            }
            let install = apps.join("common").join(dir);
            let path = install.join(file);
            (path.canonicalize().ok()? == path && path.is_file() && usable(&path))
                .then_some(install)
        })
}

fn installed(id: u32, fields: &Fields) -> io::Result<Option<Installed>> {
    if !fully_installed(id, fields)? {
        return Ok(None);
    }
    let name = text(fields, "name").unwrap_or_default().trim();
    if name.is_empty() {
        return Err(io::Error::other("missing name"));
    }
    if is_tool(id, name) {
        return Ok(None);
    }
    let last_played = u64::from(
        text(fields, "lastplayed")
            .and_then(decimal)
            .unwrap_or_default(),
    );
    Ok(Some(Installed {
        name: name.into(),
        last_played,
    }))
}

fn is_tool(id: u32, name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    matches!(id, 228980 | 1070560 | 1391110 | 1493710 | 4183110)
        || lower.starts_with("steam linux runtime")
        || matches!(
            lower.as_str(),
            "steamworks shared" | "steamworks common redistributables" | "proton"
        )
        || lower.strip_prefix("proton ").is_some_and(|version| {
            let version = version.trim_start_matches("- ");
            version.starts_with(|c: char| c.is_ascii_digit())
                || matches!(
                    version,
                    "experimental"
                        | "hotfix"
                        | "next"
                        | "easyanticheat runtime"
                        | "battleye runtime"
                )
        })
}

type Fields = BTreeMap<String, Value>;

enum Value {
    Text(String),
    Object(Fields),
}

fn text<'a>(fields: &'a Fields, key: &str) -> Option<&'a str> {
    match fields.get(key)? {
        Value::Text(s) => Some(s),
        Value::Object(_) => None,
    }
}

const MAX_BYTES: u64 = 4 * 1024 * 1024;

fn load(path: &Path, section: &str) -> io::Result<Fields> {
    if !path.metadata()?.is_file() {
        return Err(io::Error::other("expected regular file"));
    }
    let mut input = String::new();
    fs::File::open(path)?
        .take(MAX_BYTES + 1)
        .read_to_string(&mut input)?;
    if input.len() as u64 > MAX_BYTES {
        return Err(io::Error::other("file exceeds 4 MiB"));
    }
    parse(&input, section)
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "invalid or excessive KeyValues data",
    )
}

fn parse(input: &str, section: &str) -> io::Result<Fields> {
    let mut parser = Parser {
        rest: input.trim_start_matches('\u{feff}'),
        remaining: 65536,
    };
    if !parser.word()?.eq_ignore_ascii_case(section) {
        return Err(invalid());
    }
    let fields = parser.object(0)?;
    parser.skip();
    if !parser.rest.is_empty() {
        return Err(invalid());
    }
    Ok(fields)
}

struct Parser<'a> {
    rest: &'a str,
    remaining: usize,
}

impl Parser<'_> {
    fn skip(&mut self) {
        self.rest = self.rest.trim_start();
        while self.rest.starts_with("//") {
            self.rest = self
                .rest
                .split_once('\n')
                .map_or("", |(_, tail)| tail.trim_start());
        }
    }

    fn word(&mut self) -> io::Result<String> {
        self.skip();
        if let Some(quoted) = self.rest.strip_prefix('"') {
            let mut chars = quoted.chars();
            let mut word = String::new();
            while let Some(c) = chars.next() {
                match c {
                    '"' => {
                        self.rest = chars.as_str();
                        return Ok(word);
                    }
                    '\\' => match chars.next().ok_or_else(invalid)? {
                        c @ ('"' | '\\') => word.push(c),
                        c => {
                            word.push('\\');
                            word.push(c);
                        }
                    },
                    c => word.push(c),
                }
            }
            return Err(invalid());
        }
        let end = self
            .rest
            .find(|c: char| c.is_whitespace() || matches!(c, '{' | '}' | '"'))
            .unwrap_or(self.rest.len());
        if end == 0 {
            return Err(invalid());
        }
        let (word, rest) = self.rest.split_at(end);
        self.rest = rest;
        Ok(word.to_owned())
    }

    fn object(&mut self, depth: usize) -> io::Result<Fields> {
        self.skip();
        self.rest = self.rest.strip_prefix('{').ok_or_else(invalid)?;
        let mut fields = Fields::new();
        loop {
            self.skip();
            if let Some(tail) = self.rest.strip_prefix('}') {
                self.rest = tail;
                return Ok(fields);
            }
            if depth >= 32 || self.remaining == 0 {
                return Err(invalid());
            }
            self.remaining -= 1;
            let key = self.word()?.to_ascii_lowercase();
            self.skip();
            let value = if self.rest.starts_with('{') {
                Value::Object(self.object(depth + 1)?)
            } else {
                Value::Text(self.word()?)
            };
            if fields.insert(key, value).is_some() {
                return Err(invalid());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_direct_app_state_fields_and_keeps_other_state_bits() {
        let fields = parse(
            r#"// header
            "APPSTATE" {
                appid 15 StateFlags 6 name "Café \"III\" \\ test"
                nested { appid 99 LastPlayed 555 }
                LastPlayed -1
            }"#,
            "appstate",
        )
        .unwrap();
        let game = installed(15, &fields).unwrap().unwrap();
        assert_eq!(game.name, r#"Café "III" \ test"#);
        assert_eq!(game.last_played, 0);
        assert!(installed(16, &fields).is_err());
    }

    #[test]
    fn last_played_must_fit_a_steam_timestamp() {
        for (timestamp, expected) in [(4294967295u64, 4294967295), (4294967296, 0)] {
            let input =
                format!("AppState {{ appid 1 name Game StateFlags 4 LastPlayed {timestamp} }}");
            let fields = parse(&input, "appstate").unwrap();
            assert_eq!(
                installed(1, &fields).unwrap().unwrap().last_played,
                expected
            );
        }
    }

    #[test]
    fn rejects_invalid_ids_incomplete_installs_and_tools() {
        for (id, flags, name) in [
            (0, 4, "Zero"),
            (1, 2, "Pending"),
            (2, 4, " "),
            (3, 4, "Steam Linux Runtime 4.0"),
            (4, 4, "Steamworks Shared"),
            (5, 4, "Steamworks Common Redistributables"),
            (6, 4, "Proton Experimental"),
            (7, 4, "Proton 9.0"),
        ] {
            let input = format!(r#"AppState {{ appid {id} StateFlags {flags} name "{name}" }}"#);
            let fields = parse(&input, "appstate").unwrap();
            assert!(installed(id, &fields).ok().flatten().is_none(), "{input}");
        }
    }

    #[test]
    fn rejects_truncated_ambiguous_and_deep_input() {
        for input in [
            "AppState { name \"unfinished",
            "AppState { appid 42",
            "AppState { appid }",
            "AppState {} extra",
            "AppState { appid 42 AppID 7 }",
            "Other { AppState {} }",
        ] {
            assert!(parse(input, "appstate").is_err(), "{input}");
        }
        let deep = format!("AppState {} x {}", "{ child ".repeat(100), "}".repeat(100));
        assert!(parse(&deep, "appstate").is_err());
    }

    fn fixture() -> PathBuf {
        let root = std::env::temp_dir().join(format!("steam-fixture-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let modern = root.join("new drive");
        let legacy = root.join("old");
        for (id, dir) in [(1, &root), (2, &modern), (3, &legacy)] {
            let apps = dir.join("steamapps");
            fs::create_dir_all(&apps).unwrap();
            fs::write(
                apps.join(format!("appmanifest_{id}.acf")),
                format!("AppState {{ appid {id} name Game StateFlags 4 LastPlayed {id} }}"),
            )
            .unwrap();
        }
        fs::write(
            modern.join("steamapps/appmanifest_1.acf"),
            "AppState { appid 1 name Newer StateFlags 4 LastPlayed 10 }",
        )
        .unwrap();
        fs::write(
            root.join("steamapps/libraryfolders.vdf"),
            format!(
                r#"LibraryFolders {{
            1 {{ path "{}" apps {{ 9 "123" }} }}
            2 "{}"
            3 "{}//./"
            4 "{}/offline"
            TimeNextStatsReport "123"
        }}"#,
                modern.display(),
                legacy.display(),
                modern.display(),
                root.display()
            ),
        )
        .unwrap();
        fs::write(modern.join("steamapps/appmanifest_9.acf"), "AppState {").unwrap();
        fs::write(
            legacy.join("steamapps/appmanifest_10.acf"),
            vec![b' '; MAX_BYTES as usize + 1],
        )
        .unwrap();
        root
    }

    #[test]
    fn scans_primary_modern_and_legacy_libraries_once_despite_failures() {
        let root = fixture();
        let mut warnings = Vec::new();
        let games = read(&root, &mut warnings);
        fs::write(root.join("steamapps/libraryfolders.vdf"), "bad").unwrap();
        let mut fallback_warnings = Vec::new();
        let primary = read(&root, &mut fallback_warnings);
        fs::remove_dir_all(&root).unwrap();
        assert_eq!(primary.len(), 1);
        assert_eq!(primary[&1].name, "Game");
        assert_eq!(fallback_warnings.len(), 1);
        assert_eq!(games.keys().copied().collect::<Vec<_>>(), [1, 2, 3]);
        assert_eq!(games[&1].name, "Newer");
        assert_eq!(games[&3].last_played, 3);
        assert_eq!(warnings.len(), 3, "{warnings:?}");
        assert!(warnings.iter().any(|w| w.contains("exceeds")));
        for path in ["offline", "appmanifest_9.acf", "appmanifest_10.acf"] {
            assert!(warnings.iter().any(|w| w.contains(path)), "{warnings:?}");
        }
    }
}
