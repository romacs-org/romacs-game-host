use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::ffi::OsString;
use std::io::{BufRead, Read};
use std::path::PathBuf;
use std::sync::mpsc::SyncSender;

pub(super) enum Target {
    Hoi4(Option<PathBuf>),
    Local(Vec<OsString>),
}

pub(super) struct Options {
    pub width: u16,
    pub height: u16,
    pub target: Target,
}

pub(super) fn parse(args: Vec<OsString>) -> Result<Options> {
    let (mut width, mut height, mut root) = (1280, 720, None);
    let mut args = args.into_iter();
    let target = loop {
        let flag = args
            .next()
            .context("Specify --appid 394360 or -- PROGRAM [ARGS...]")?;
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
            Some("--root") => root = Some(PathBuf::from(value)),
            Some("--appid") if value == "394360" && args.len() == 0 => break Target::Hoi4(root),
            Some("--") if root.is_none() => {
                break Target::Local(std::iter::once(value).chain(args).collect());
            }
            _ => bail!("Expected [--root DIR] --appid 394360 or -- PROGRAM [ARGS...]"),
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
