mod children;
mod control;
mod display;
mod launch;
mod surface;
mod x11;

use anyhow::{Context, Result, bail};
use control::{Options, Target};
use display::Display;
use serde_json::{Value, json};
use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
use std::io::{self, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::process::{Child, Command, ExitCode, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};
use surface::Surface;
use x11::X11;
use x11rb::rust_connection::RustConnection;

fn announce(message: Value) -> Result<()> {
    writeln!(io::stdout().lock(), "{message}")?;
    Ok(())
}

fn connect(listener: UnixListener, stop: &AtomicBool) -> Result<Option<UnixStream>> {
    listener.set_nonblocking(true)?;
    let start = Instant::now();
    while !stop.load(Ordering::Relaxed) {
        match listener.accept() {
            Ok((socket, _)) => return Ok(Some(socket)),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(10))
            }
            Err(e) => return Err(e.into()),
        }
        if start.elapsed() > Duration::from_secs(10) {
            bail!("Romacs did not connect to game surface");
        }
    }
    Ok(None)
}

// Before the window manager subscribes to window changes, create and
// retire the temporary drawable used by the GPU export path.
fn prepare_picture(
    conn: &RustConnection,
    size: (u16, u16),
    surface: &Surface,
) -> Result<Option<x11::Picture>> {
    let gpu = std::env::var("ROMACS_GAME_DMABUF").as_deref() == Ok("1");
    let picture = x11::Picture::new(conn, size, surface.region(), gpu);
    if gpu {
        return picture
            .context("ROMACS_GAME_DMABUF=1: GPU export unavailable")
            .map(Some);
    }
    // Servers without an attachable MIT-SHM segment still support GetImage.
    Ok(picture.ok())
}

// Keep frame acknowledgements off the input path. Never queue stale pictures.
fn frames(
    mut surface: Surface,
    conn: RustConnection,
    mut picture: Option<x11::Picture>,
    (width, height): (u16, u16),
    stop: Arc<AtomicBool>,
    cursor: Arc<AtomicBool>,
) -> Result<()> {
    let mut starting = true;
    let supports_cursor = x11::cursor_available(&conn);
    let interval = Duration::from_secs_f64(1.0 / 60.0);
    while !stop.load(Ordering::Relaxed) {
        let start = Instant::now();
        let visible = supports_cursor && cursor.load(Ordering::Relaxed);
        if !starting && let Some(picture) = &mut picture {
            surface.present(|_| picture.capture(&conn, visible))?;
        } else {
            let mut pixels = x11::capture(&conn, width, height)?;
            // A cursor on the black root must not dismiss the starting notice.
            if starting && pixels.chunks_exact(4).any(|p| p[..3] != [0, 0, 0]) {
                starting = false;
                announce(json!({"type":"playing","cursor":supports_cursor}))?;
            }
            if visible {
                x11::paint_cursor(&conn, &mut pixels, width)?;
            }
            surface.paint(&pixels)?;
        }
        thread::sleep(interval.saturating_sub(start.elapsed()));
    }
    Ok(())
}

// Keep verbose game logs off the editor's event loop and out of the frame stream.
fn diagnostic_tail(mut input: impl Read) -> String {
    let mut tail = Vec::new();
    let mut chunk = [0; 4096];
    loop {
        match input.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                tail.extend_from_slice(&chunk[..n]);
                tail.drain(..tail.len().saturating_sub(2048));
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    let text = String::from_utf8_lossy(&tail);
    let mut lines: Vec<_> = text.trim().lines().rev().take(5).collect();
    lines.reverse();
    lines.join("\n")
}

fn supervise(
    mut game: Child,
    display: &mut Display,
    mut screen: X11,
    events: mpsc::Receiver<Result<Value>>,
    painter: thread::JoinHandle<Result<()>>,
    stop: &AtomicBool,
    cursor: &AtomicBool,
) -> Result<()> {
    let stderr = game
        .stderr
        .take()
        .context("Missing game diagnostics pipe")?;
    let (tx, diagnostics) = mpsc::channel();
    thread::spawn(move || {
        let _ = tx.send(diagnostic_tail(stderr));
    });
    while !stop.load(Ordering::Relaxed) {
        if let Some(status) = game.try_wait()? {
            if !status.success() {
                // A descendant can keep the write end open after the game exits.
                if let Ok(tail) = diagnostics.recv_timeout(Duration::from_millis(100))
                    && !tail.is_empty()
                {
                    let _ = writeln!(io::stderr(), "{tail}");
                }
                match status.code() {
                    Some(code) => bail!("Exited with status {code}"),
                    None => bail!("Game stopped by {status}"),
                }
            }
            break;
        }
        display.check()?;
        if painter.is_finished() {
            return painter
                .join()
                .map_err(|_| anyhow::anyhow!("Game frame thread stopped"))?;
        }
        screen.tick()?;
        match events.recv_timeout(Duration::from_millis(4)) {
            Ok(Ok(event)) if event["type"] == "cursor" => {
                let visible = event["visible"]
                    .as_bool()
                    .context("missing cursor visibility")?;
                cursor.store(visible, Ordering::Relaxed);
            }
            Ok(event) => screen.input(&event?)?,
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => (),
        }
    }
    stop.store(true, Ordering::Relaxed);
    let _ = screen.input(&json!({"type":"reset"}));
    Ok(())
}

fn handshake(
    stream: UnixStream,
    width: u16,
    height: u16,
    stop: &AtomicBool,
) -> Result<Option<Surface>> {
    let hello = thread::spawn(move || Surface::new(stream, width, height));
    while !hello.is_finished() {
        if stop.load(Ordering::Relaxed) {
            return Ok(None);
        }
        thread::sleep(Duration::from_millis(10));
    }
    let surface = hello
        .join()
        .map_err(|_| anyhow::anyhow!("Surface handshake failed"))??;
    Ok(Some(surface))
}

fn controls(stop: &Arc<AtomicBool>) -> Result<mpsc::Receiver<Result<Value>>> {
    for signal in [SIGHUP, SIGINT, SIGTERM] {
        signal_hook::flag::register(signal, stop.clone())?;
    }
    let (tx, rx) = mpsc::sync_channel(256);
    let done = stop.clone();
    thread::spawn(
        move || match control::read(io::stdin().lock(), tx.clone()) {
            Ok(()) => done.store(true, Ordering::Relaxed),
            Err(err) => {
                let _ = tx.send(Err(err));
            }
        },
    );
    Ok(rx)
}

fn session(
    mut command: Command,
    width: u16,
    height: u16,
    stop: Arc<AtomicBool>,
    rx: mpsc::Receiver<Result<Value>>,
) -> Result<()> {
    let dir = tempfile::Builder::new()
        .prefix("romacs-game-")
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in("/tmp")?;
    let socket = dir.path().join("frames");
    let listener = UnixListener::bind(&socket)?;
    announce(json!({"type":"ready","socket":socket,"width":width,"height":height}))?;
    let Some(stream) = connect(listener, &stop)? else {
        return Ok(());
    };
    let Some(surface) = handshake(stream, width, height, &stop)? else {
        return Ok(());
    };
    let mut display = match Display::start(dir.path(), width, height, &stop) {
        Err(_) if stop.load(Ordering::Relaxed) => return Ok(()),
        result => result?,
    };
    let capture = display.connect()?;
    let picture = prepare_picture(&capture, (width, height), &surface)?;
    let screen = X11::new(display.connect()?, width, height)?;
    display.configure(&mut command);
    if stop.load(Ordering::Relaxed) {
        return Ok(());
    }
    let game = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .context("Starting game")?;
    let shutdown = stop.clone();
    let cursor = Arc::new(AtomicBool::new(false));
    let visible = cursor.clone();
    let size = (width, height);
    let painter = thread::spawn(move || frames(surface, capture, picture, size, shutdown, visible));
    supervise(game, &mut display, screen, rx, painter, &stop, &cursor)
}

#[test]
fn game_diagnostics_keep_only_the_final_bytes_and_lines() {
    assert_eq!(diagnostic_tail(&b"0\n1\n2\n3\n4\n5\n"[..]), "1\n2\n3\n4\n5");
    let mut bytes = vec![b'x'; 200_000];
    bytes.extend_from_slice(b"\xffend");
    let tail = diagnostic_tail(bytes.as_slice());
    assert_eq!(tail.chars().count(), 2048);
    assert!(tail.ends_with("\u{fffd}end"));
}

fn run() -> Result<()> {
    let Options {
        width,
        height,
        target,
        wrapper,
    } = control::parse(std::env::args_os().skip(1).collect())?;
    let stop = Arc::new(AtomicBool::new(false));
    let rx = controls(&stop)?;
    let (command, _prefix_lock) = match target {
        Target::Steam(root, game) => {
            let (command, lock) = match launch::steam(root, game, &wrapper, &stop) {
                Err(_) if stop.load(Ordering::Relaxed) => return Ok(()),
                result => result?,
            };
            (command, Some(lock))
        }
        Target::Local(argv) => {
            let mut cmd = launch::program(&wrapper, &argv[0]);
            cmd.args(&argv[1..]);
            (cmd, None)
        }
    };
    children::adopt()?;
    let result = session(command, width, height, stop, rx);
    children::finish().context("Cleaning up game processes")?;
    result
}

fn main() -> ExitCode {
    if std::env::args_os().nth(1).is_some_and(|s| s == "--help") {
        println!("Usage: romacs-game-play {}", control::USAGE);
        return ExitCode::SUCCESS;
    }
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            let _ = announce(json!({"type":"error","message":format!("{err:#}")}));
            ExitCode::FAILURE
        }
    }
}
