//! Local Steam package and app caches supply candidates, never proof of ownership.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

#[derive(Default)]
pub struct Catalog {
    /// Named games also listed in the local package cache.
    pub games: BTreeMap<u32, String>,
    /// Explicit non-game types from any app record, including unpackaged apps.
    pub non_games: BTreeSet<u32>,
}

enum App<'a> {
    Game(&'a str),
    NonGame,
    ManifestOnly,
}

enum Value<'a> {
    Text(&'a [u8]),
    Integer(u32),
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn take<'a>(input: &mut &'a [u8], size: usize) -> io::Result<&'a [u8]> {
    input
        .split_off(..size)
        .ok_or_else(|| invalid("truncated cache"))
}

fn number(input: &mut &[u8]) -> io::Result<u32> {
    let mut bytes = [0; 4];
    input.read_exact(&mut bytes)?;
    Ok(u32::from_le_bytes(bytes))
}

fn string<'a>(input: &mut &'a [u8]) -> io::Result<&'a [u8]> {
    let end = input
        .iter()
        .position(|&b| b == 0)
        .ok_or_else(|| invalid("unterminated string"))?;
    let value = take(input, end)?;
    take(input, 1)?;
    Ok(value)
}

// Both caches use binary KeyValues. Only appinfo interns the keys.
fn walk<'a>(
    input: &mut &'a [u8],
    keys: Option<&[&'a [u8]]>,
    mut visit: impl FnMut(&[&[u8]], Value<'a>),
) -> io::Result<()> {
    let mut path = Vec::new();
    loop {
        let tag = input
            .split_off_first()
            .copied()
            .ok_or_else(|| invalid("missing KV terminator"))?;
        if tag == 8 {
            if path.pop().is_none() {
                return Ok(());
            }
            continue;
        }
        if path.len() >= 64 {
            return Err(invalid("excessive KV nesting"));
        }
        path.push(match keys {
            Some(table) => *table
                .get(number(input)? as usize)
                .ok_or_else(|| invalid("invalid key index"))?,
            None => string(input)?,
        });
        match tag {
            0 => continue,
            1 => visit(&path, Value::Text(string(input)?)),
            2 => visit(&path, Value::Integer(number(input)?)),
            3 | 4 | 6 => {
                take(input, 4)?;
            }
            7 | 10 => {
                take(input, 8)?;
            }
            _ => return Err(invalid("unsupported KV type")),
        }
        path.pop();
    }
}

fn package_ids(mut input: &[u8]) -> io::Result<BTreeSet<u32>> {
    if number(&mut input)? != 0x06565528 {
        return Err(invalid("unknown packageinfo version"));
    }
    take(&mut input, 4)?;
    let mut ids = BTreeSet::new();
    loop {
        let package = number(&mut input)?;
        if package == u32::MAX {
            if !input.is_empty() {
                return Err(invalid("trailing packageinfo data"));
            }
            return Ok(ids);
        }
        take(&mut input, 32)?;
        let key = package.to_string();
        walk(&mut input, None, |path, value| {
            if let ([root, b"appids", _], Value::Integer(id)) = (path, value)
                && *root == key.as_bytes()
                && id != 0
            {
                ids.insert(id);
            }
        })?;
    }
}

fn app<'a>(mut data: &'a [u8], keys: &[&'a [u8]], id: u32) -> io::Result<App<'a>> {
    take(&mut data, 20)?;
    let mut appid = None;
    let mut kind = None;
    let mut name = None;
    walk(&mut data, Some(keys), |path, value| match (path, value) {
        ([b"appinfo", b"appid"], Value::Integer(n)) => appid = Some(n),
        ([b"appinfo", b"common", b"type"], Value::Text(t)) => kind = Some(t),
        ([b"appinfo", b"common", b"name"], Value::Text(n)) => name = Some(n),
        _ => {}
    })?;
    if appid != Some(id) || !data.is_empty() {
        return Err(invalid("invalid app record"));
    }
    let kind = std::str::from_utf8(kind.unwrap_or_default())
        .map_err(|_| invalid("invalid app type"))?
        .trim();
    if ["", "unknown", "invalid", "demo", "beta"]
        .iter()
        .any(|value| kind.eq_ignore_ascii_case(value))
    {
        return Ok(App::ManifestOnly);
    }
    if !kind.eq_ignore_ascii_case("game") {
        return Ok(App::NonGame);
    }
    let title =
        std::str::from_utf8(name.unwrap_or_default()).map_err(|_| invalid("invalid game name"))?;
    Ok(App::Game(title))
}

fn key_table(mut strings: &[u8], count: u32) -> io::Result<Vec<&[u8]>> {
    if count > 262_144 {
        return Err(invalid("too many appinfo keys"));
    }
    let keys = (0..count)
        .map(|_| string(&mut strings))
        .collect::<io::Result<Vec<_>>>()?;
    if !strings.is_empty() {
        return Err(invalid("inconsistent appinfo key count"));
    }
    Ok(keys)
}

fn parse_shard(mut input: &[u8], ids: &BTreeSet<u32>) -> io::Result<Catalog> {
    let mut header = take(&mut input, 44)?;
    if number(&mut header)? != 0x0756442a {
        return Err(invalid("unknown appinfo version"));
    }
    take(&mut header, 12)?;
    let count = number(&mut header)?;
    let index = take(&mut input, number(&mut header)? as usize)?;
    let key_count = number(&mut header)?;
    let strings = take(&mut input, number(&mut header)? as usize)?;
    if input.len() != number(&mut header)? as usize
        || count.checked_mul(80) != Some(index.len() as u32)
    {
        return Err(invalid("inconsistent appinfo block sizes"));
    }
    let keys = key_table(strings, key_count)?;
    let mut catalog = Catalog::default();
    let data_len = input.len();
    for mut entry in index.chunks_exact(80) {
        let id = number(&mut entry)?;
        if number(&mut entry)? as usize != data_len - input.len() {
            return Err(invalid("invalid appinfo offset"));
        }
        let record = take(&mut input, number(&mut entry)? as usize)?;
        match app(record, &keys, id)? {
            App::Game(name) if ids.contains(&id) && !name.trim().is_empty() => {
                catalog.games.insert(id, name.to_owned());
            }
            App::NonGame => {
                catalog.non_games.insert(id);
            }
            _ => {}
        }
    }
    if !input.is_empty() {
        return Err(invalid("unindexed appinfo records"));
    }
    Ok(catalog)
}

fn load(path: &Path, budget: &mut u64) -> io::Result<Vec<u8>> {
    const LIMIT: u64 = 32 * 1024 * 1024;
    let metadata = fs::metadata(path)?;
    if !metadata.is_file() {
        return Err(invalid("expected a regular cache file"));
    }
    let limit = LIMIT.min(*budget);
    if metadata.len() > limit {
        return Err(invalid("cache size limit exceeded"));
    }
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(limit + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(invalid("cache size limit exceeded"));
    }
    *budget -= bytes.len() as u64;
    Ok(bytes)
}

fn shards(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let mut files = vec![];
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with("appinfo_") && name.ends_with(".vdf") {
            if files.len() == 256 {
                return Err(invalid("too many appinfo shards"));
            }
            files.push(entry.path());
        }
    }
    if files.is_empty() {
        return Err(invalid("no appinfo shards"));
    }
    files.sort();
    Ok(files)
}

/// Read game candidates from a Steam installation, skipping unreadable shards.
pub fn read(root: &Path, warnings: &mut Vec<String>) -> Catalog {
    let cache = root.join("appcache");
    let mut budget = 256 * 1024 * 1024;
    let mut catalog = Catalog::default();
    let ids = match load(&cache.join("packageinfo.vdf"), &mut budget)
        .and_then(|bytes| package_ids(&bytes))
    {
        Ok(ids) => ids,
        Err(err) => {
            warnings.push(format!("packageinfo.vdf: {err}"));
            BTreeSet::new()
        }
    };
    let files = match shards(&cache.join("appinfo")) {
        Ok(files) => files,
        Err(err) => {
            warnings.push(format!("appinfo: {err}"));
            return catalog;
        }
    };
    for file in files {
        match load(&file, &mut budget).and_then(|bytes| parse_shard(&bytes, &ids)) {
            Ok(shard) => {
                catalog.games.extend(shard.games);
                catalog.non_games.extend(shard.non_games);
            }
            Err(err) => warnings.push(format!("{}: {err}", file.display())),
        }
    }
    catalog
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packages() -> Vec<u8> {
        let mut bytes = vec![0x28, 0x55, 0x56, 6, 1, 0, 0, 0];
        for id in [42u32, 43] {
            bytes.extend(7u32.to_le_bytes());
            bytes.extend([0; 32]);
            bytes.extend(b"\x007\0\0appids\0\x020\0");
            bytes.extend(id.to_le_bytes());
            bytes.extend(b"\x08\0depotids\0\x020\0\x2c\0\0\0\x08\x08\x08");
        }
        bytes.extend(u32::MAX.to_le_bytes());
        bytes
    }

    fn shard(entries: &[(u32, &str)]) -> Vec<u8> {
        let keys = b"appinfo\0appid\0common\0type\0name\0";
        let mut index = vec![];
        let mut data = vec![];
        for &(id, kind) in entries {
            let start = data.len();
            data.extend([0; 20]);
            data.extend(b"\0\0\0\0\0\x02\x01\0\0\0");
            data.extend(id.to_le_bytes());
            data.extend(b"\0\x02\0\0\0");
            if !kind.is_empty() {
                data.extend(b"\x01\x03\0\0\0");
                data.extend(kind.as_bytes());
                data.push(0);
            }
            data.extend(b"\x01\x04\0\0\0Title\0\x08\x01\x04\0\0\0Decoy\0\x08\x08");
            index.extend(id.to_le_bytes());
            index.extend((start as u32).to_le_bytes());
            index.extend(((data.len() - start) as u32).to_le_bytes());
            index.extend([0; 68]);
        }
        let header = [
            0x0756442a,
            1,
            0,
            256,
            entries.len() as u32,
            index.len() as u32,
            5,
            keys.len() as u32,
            data.len() as u32,
            0,
            0,
        ];
        let mut bytes: Vec<_> = header.into_iter().flat_map(u32::to_le_bytes).collect();
        bytes.extend(index);
        bytes.extend(keys);
        bytes.extend(data);
        bytes
    }

    #[test]
    fn only_packaged_games_with_common_names() {
        let ids = package_ids(&packages()).unwrap();
        assert_eq!(ids, BTreeSet::from([42, 43]));
        for kind in ["game", "Game"] {
            let bytes = shard(&[
                (42, kind),
                (43, "DLC"),
                (44, "Game"),
                (45, "Tool"),
                (46, ""),
                (47, "Demo"),
                (48, "beta"),
            ]);
            let catalog = parse_shard(&bytes, &ids).unwrap();
            assert_eq!(catalog.games, BTreeMap::from([(42, "Title".into())]));
            assert_eq!(catalog.non_games, BTreeSet::from([43, 45]));
        }
    }

    #[test]
    fn unreadable_caches_warn_without_losing_other_shards() {
        let root = std::env::temp_dir().join(format!("romacs-catalog-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let cache = root.join("appcache");
        let dir = cache.join("appinfo");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("appinfo_00.vdf"), b"broken").unwrap();
        fs::write(
            dir.join("appinfo_01.vdf"),
            shard(&[(42, "Game"), (45, "Tool")]),
        )
        .unwrap();
        fs::write(dir.join("unrelated.vdf"), b"ignored").unwrap();
        let mut warnings = vec![];
        let partial = read(&root, &mut warnings);
        assert!(partial.games.is_empty());
        assert_eq!(partial.non_games, BTreeSet::from([45]));
        assert_eq!(warnings.len(), 2);
        assert!(warnings[0].contains("packageinfo.vdf"));
        assert!(warnings[1].contains("appinfo_00.vdf"));

        fs::write(cache.join("packageinfo.vdf"), packages()).unwrap();
        warnings.clear();
        let catalog = read(&root, &mut warnings);
        fs::remove_dir_all(root).unwrap();
        assert_eq!(catalog.games, BTreeMap::from([(42, "Title".into())]));
        assert_eq!(warnings.len(), 1);
    }

    #[test]
    fn truncated_and_unknown_caches_are_rejected() {
        let mut packages = packages();
        for end in 0..packages.len() {
            assert!(package_ids(&packages[..end]).is_err());
        }
        packages[0] = 0;
        assert!(package_ids(&packages).is_err());
        let ids = BTreeSet::from([42]);
        let mut bytes = shard(&[(42, "Game")]);
        for end in 0..bytes.len() {
            assert!(parse_shard(&bytes[..end], &ids).is_err());
        }
        for offset in [0, 16, 20, 24, 28, 32, 44, 48, 52, 44 + 80 + 31 + 21] {
            let saved = bytes.clone();
            bytes[offset..offset + 4].fill(0xff);
            assert!(parse_shard(&bytes, &ids).is_err(), "offset {offset}");
            bytes = saved;
        }
    }
}
