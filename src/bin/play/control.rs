use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::ffi::OsString;
use std::io::{BufRead, Read};
use std::path::PathBuf;
use std::sync::mpsc::SyncSender;

pub(super) enum Target {
    Steam(Option<PathBuf>, Game),
    Local(Vec<OsString>),
}

pub(super) enum Game {
    Hoi4,
    Explicit {
        appid: u32,
        exe: PathBuf,
        args: Vec<OsString>,
    },
}

pub(super) const USAGE: &str = "[--width W --height H] [--wrapper-arg ARG]... ([--root DIR] --appid ID --exe RELATIVE [-- ARGS...] | [--root DIR] --appid 394360 | -- PROGRAM [ARGS...])";

pub(super) struct Options {
    pub width: u16,
    pub height: u16,
    pub target: Target,
    pub wrapper: Vec<OsString>,
}

fn game(id: OsString, mut args: std::vec::IntoIter<OsString>) -> Result<Game> {
    if id == "394360" && args.len() == 0 {
        return Ok(Game::Hoi4);
    }
    let appid = id
        .to_str()
        .filter(|s| s.bytes().all(|c| c.is_ascii_digit()))
        .and_then(|s| s.parse::<u32>().ok())
        .filter(|id| *id != 0)
        .context("Expected a positive Steam appid")?;
    ensure!(
        args.next().is_some_and(|s| s == "--exe"),
        "Expected --exe RELATIVE"
    );
    let exe = args
        .next()
        .filter(|s| !s.is_empty() && s != "--")
        .context("Missing executable after --exe")?;
    ensure!(
        args.next().is_none_or(|s| s == "--"),
        "Expected -- before game arguments"
    );
    Ok(Game::Explicit {
        appid,
        exe: exe.into(),
        args: args.collect(),
    })
}

pub(super) fn parse(args: Vec<OsString>) -> Result<Options> {
    let (mut width, mut height, mut root) = (1280, 720, None);
    let mut args = args.into_iter();
    let mut wrapper = Vec::new();
    let target = loop {
        let flag = args.next().context(USAGE)?;
        let value = args
            .next()
            .filter(|v| !v.is_empty())
            .context("Missing argument")?;
        let size = || {
            value
                .to_string_lossy()
                .parse::<u16>()
                .context("Expected a size in pixels")
        };
        match flag.to_str() {
            Some("--width") => width = size()?,
            Some("--height") => height = size()?,
            Some("--wrapper-arg") => wrapper.push(value),
            Some("--root") => root = Some(PathBuf::from(value)),
            Some("--appid") => break Target::Steam(root, game(value, args)?),
            Some("--") if root.is_none() => {
                break Target::Local(std::iter::once(value).chain(args).collect());
            }
            _ => bail!("Expected {USAGE}"),
        }
    };
    ensure!(
        (320..=3840).contains(&width) && (200..=2160).contains(&height),
        "Game size must be between 320x200 and 3840x2160"
    );
    Ok(Options {
        width,
        height,
        target,
        wrapper,
    })
}

pub(super) fn read(mut source: impl BufRead, tx: SyncSender<Result<Value>>) -> Result<()> {
    loop {
        let mut line = Vec::new();
        let size = source.by_ref().take(4097).read_until(b'\n', &mut line)?;
        if size == 0 {
            return Ok(());
        }
        ensure!(
            size <= 4096 && line.ends_with(b"\n"),
            "Invalid game control line"
        );
        let event: Value = serde_json::from_slice(&line)?;
        if event["type"] == "quit" || tx.send(Ok(event)).is_err() {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::sync_channel;
    fn options(argv: &[&str]) -> Result<Options> {
        parse(argv.iter().map(OsString::from).collect())
    }

    #[test]
    fn bounded_geometry_and_explicit_targets() {
        for args in [
            &["--width", "0", "--", "x"][..],
            &["--height", "2161", "--", "x"],
            &["--appid", "12"],
            &["--appid", "394360", "x"],
            &["--root", "dir", "--", "cmd"],
            &["--"],
        ] {
            assert!(options(args).is_err());
        }
        let Target::Local(argv) = options(&["--", "a b", ";", "--width", "$HOME"])
            .unwrap()
            .target
        else {
            panic!()
        };
        assert_eq!(argv, ["a b", ";", "--width", "$HOME"]);
    }

    #[test]
    fn installed_game_requires_an_id_executable_and_explicit_argument_boundary() {
        assert!(options(&["--appid", "42", "--exe", "bin/game.exe"]).is_ok());
        assert!(options(&["--appid", "394360"]).is_ok());
        for id in ["0", "-1", "+1", " 42", "1.0", "4294967296", ""] {
            assert!(options(&["--appid", id, "--exe", "game.exe"]).is_err());
        }
        for args in [
            &["--appid", "42", "--exe"][..],
            &["--appid", "42", "--exe", ""],
            &["--appid", "42", "--exe", "game.exe", "extra"],
            &["--appid", "42", "--exe", "game.exe", "--width", "900"],
            &["--appid", "394360", "--", "extra"],
        ] {
            assert!(options(args).is_err(), "{args:?}");
        }
    }

    #[test]
    fn wrappers_are_literal_and_stop_at_the_target() {
        let options = options(&[
            "--wrapper-arg",
            "my wrapper",
            "--wrapper-arg",
            "--",
            "--",
            "game",
            "--wrapper-arg",
            "nested",
        ])
        .unwrap();
        assert_eq!(options.wrapper, ["my wrapper", "--"]);
        let Target::Local(args) = options.target else {
            panic!()
        };
        assert_eq!(args, ["game", "--wrapper-arg", "nested"]);
    }

    #[test]
    fn bounded_lines_and_quit() {
        let (tx, rx) = sync_channel(2);
        read(&b"{\"type\":\"reset\"}\n{\"type\":\"quit\"}\nbad"[..], tx).unwrap();
        assert_eq!(rx.recv().unwrap().unwrap()["type"], "reset");
        assert!(rx.recv().is_err());
        for line in [&b"{}"[..], &[b' '; 4097], b"bad\n"] {
            assert!(read(line, sync_channel(1).0).is_err());
        }
    }
}
