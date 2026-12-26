use std::fs;
use std::path::Path;
use std::process::Command;

fn host(home: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_romacs-game-host"));
    command.env_clear().env("HOME", home).arg("library");
    command
}

#[test]
fn finds_secondary_games_and_covers_without_the_binary_cache() {
    let home = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("home with spaces {}", std::process::id()));
    fs::create_dir(&home).unwrap();
    let root = home.join(".local/share/Steam");
    let extra = home.join("Games");
    let images = root.join("appcache/librarycache/123");
    for path in [
        root.join("steamapps"),
        extra.join("steamapps"),
        images.clone(),
    ] {
        fs::create_dir_all(path).unwrap();
    }
    fs::write(
        root.join("steamapps/libraryfolders.vdf"),
        format!(
            r#""libraryfolders" {{ "1" {{ "path" "{}" }} }}"#,
            extra.display()
        ),
    )
    .unwrap();
    let folder = images.join("ab".repeat(20));
    fs::create_dir_all(&folder).unwrap();
    let cover = folder.join("library_capsule.jpg");
    fs::write(&cover, []).unwrap();
    fs::write(
        extra.join("steamapps/appmanifest_123.acf"),
        r#""AppState" { "appid" "123" "name" "Αθήνα" "StateFlags" "4" "installdir" "Athens" "LastPlayed" "12345" }"#,
    ).unwrap();
    let result = host(&home).output().unwrap();
    fs::remove_dir_all(&home).unwrap();
    assert!(result.status.success(), "{:?}", result.stderr);
    let response: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(
        response["games"],
        serde_json::json!([{"appid":123,"name":"Αθήνα","installed":true,
                            "last_played":12345,"cover":cover}])
    );
}

#[test]
fn explicit_missing_root_never_falls_back_to_real_steam() {
    let result = host(Path::new(env!("CARGO_TARGET_TMPDIR")))
        .args(["--root", "missing-steam-root"])
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(result.stdout.is_empty());
    assert!(String::from_utf8_lossy(&result.stderr).contains("missing-steam-root"));
}
