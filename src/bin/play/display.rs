use std::env;
use std::fs::File;
use std::io::{ErrorKind, Read, Write};
use std::os::fd::OwnedFd;
use std::os::linux::net::SocketAddrExt;
use std::os::unix::fs::{FileExt, FileTypeExt, OpenOptionsExt};
use std::os::unix::net::{SocketAddr, UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, SyncSender};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use rustix::process::{Pid, Signal, getpid, kill_process};
use tempfile::NamedTempFile;
use x11rb::rust_connection::{DefaultStream, RustConnection};

const WAYLAND: &str = "wayland-game";
const MIT_COOKIE: &[u8] = b"MIT-MAGIC-COOKIE-1";

pub(super) struct Display {
    xwayland: Server,
    weston: Server,
    number: u16,
    authority: NamedTempFile,
    cookie: [u8; 16],
    heartbeat: SyncSender<()>,
}

struct Server {
    name: &'static str,
    child: Child,
}

impl Display {
    pub(super) fn start(dir: &Path, width: u16, height: u16, stop: &AtomicBool) -> Result<Self> {
        ensure!(width > 0 && height > 0, "empty display geometry");
        let weston = start_weston(dir, width, height, stop)?;
        let mut random = File::open("/dev/urandom")?;
        let (number, listener) = reserve_display(&mut random)?;
        let mut cookie = [0; 16];
        random.read_exact(&mut cookie)?;
        let authority = write_authority(dir, number, &cookie)?;
        let xwayland =
            start_xwayland(dir, number, listener, authority.path(), width, height, stop)?;
        let heartbeat = watch_xwayland(&xwayland.child)?;
        let mut display = Self {
            xwayland,
            weston,
            number,
            authority,
            cookie,
            heartbeat,
        };
        display.check()?;
        Ok(display)
    }

    pub(super) fn configure(&self, command: &mut Command) {
        command
            .env("DISPLAY", format!(":{}", self.number))
            .env("XAUTHORITY", self.authority.path())
            // An unset name makes libwayland try the desktop's wayland-0.
            .env(
                "WAYLAND_DISPLAY",
                self.authority.path().with_extension("absent"),
            )
            .env("XDG_SESSION_TYPE", "x11")
            .env_remove("WAYLAND_SOCKET");
    }

    fn stream(&self) -> Result<DefaultStream> {
        let stream = UnixStream::connect_addr(&address(self.number)?)?;
        // Linux reports the process that called listen, before the fd went to Xwayland.
        ensure!(
            rustix::net::sockopt::socket_peercred(&stream)?.pid == getpid(),
            "private X11 listener replaced"
        );
        Ok(DefaultStream::from_unix_stream(stream)?.0)
    }

    pub(super) fn connect(&self) -> Result<RustConnection> {
        RustConnection::connect_to_stream_with_auth_info(
            self.stream()?,
            0,
            MIT_COOKIE.to_vec(),
            self.cookie.to_vec(),
        )
        .context("connecting to private Xwayland")
    }

    pub(super) fn check(&mut self) -> Result<()> {
        let _ = self.heartbeat.try_send(());
        self.weston.check()?;
        self.xwayland.check()
    }
}

// x11rb waits inside synchronous replies, even during the first handshake.
// A stopped server must not hold the game prefix indefinitely. The pidfd
// continues to refer only to this private child, including during teardown.
fn watch_xwayland(child: &Child) -> Result<SyncSender<()>> {
    use rustix::process::{PidfdFlags, pidfd_open, pidfd_send_signal};
    let fd = pidfd_open(Pid::from_child(child), PidfdFlags::empty())?;
    let (tx, rx) = mpsc::sync_channel(1);
    thread::spawn(move || {
        loop {
            match rx.recv_timeout(Duration::from_secs(4)) {
                Ok(()) => (),
                Err(RecvTimeoutError::Disconnected) => return,
                Err(RecvTimeoutError::Timeout) => {
                    let _ = pidfd_send_signal(fd, Signal::KILL);
                    return;
                }
            }
        }
    });
    Ok(tx)
}

fn address(number: u16) -> std::io::Result<SocketAddr> {
    SocketAddr::from_abstract_name(format!("/tmp/.X11-unix/X{number}"))
}

fn reserve_display(random: &mut File) -> Result<(u16, UnixListener)> {
    for _ in 0..16 {
        let mut bytes = [0; 2];
        random.read_exact(&mut bytes)?;
        let number = 10000 + u16::from_ne_bytes(bytes) % 40000;
        match UnixListener::bind_addr(&address(number)?) {
            Ok(listener) => return Ok((number, listener)),
            Err(e) if e.kind() == ErrorKind::AddrInUse => continue,
            Err(e) => return Err(e.into()),
        }
    }
    bail!("could not reserve a private X display")
}

fn write_authority(dir: &Path, number: u16, cookie: &[u8; 16]) -> Result<NamedTempFile> {
    let mut file = NamedTempFile::new_in(dir)?;
    // FamilyWild allows local clients with different hostnames to use this display number.
    file.write_all(&u16::MAX.to_be_bytes())?;
    for field in [
        b"".as_slice(),
        number.to_string().as_bytes(),
        MIT_COOKIE,
        cookie,
    ] {
        file.write_all(&u16::try_from(field.len())?.to_be_bytes())?;
        file.write_all(field)?;
    }
    Ok(file)
}

fn mesa_env(command: &mut Command) {
    if let Some(mesa) = env::var_os("ROMACS_GAME_MESA")
        .or_else(|| option_env!("ROMACS_GAME_MESA").map(Into::into))
        .map(PathBuf::from)
    {
        command
            .env("GBM_BACKENDS_PATH", mesa.join("lib/gbm"))
            .env("LIBGL_DRIVERS_PATH", mesa.join("lib/dri"))
            .env(
                "__EGL_VENDOR_LIBRARY_FILENAMES",
                mesa.join("share/glvnd/egl_vendor.d/50_mesa.json"),
            );
    }
}

fn start_weston(dir: &Path, width: u16, height: u16, stop: &AtomicBool) -> Result<Server> {
    let weston = env::var_os("ROMACS_GAME_WESTON")
        .unwrap_or_else(|| option_env!("ROMACS_GAME_WESTON").unwrap_or("weston").into());
    let mut command = Command::new(weston);
    server_env(&mut command, dir, "weston.log")?;
    mesa_env(&mut command);
    command
        .args([
            "--no-config",
            "-B",
            "headless",
            "--renderer=gl",
            "--shell=kiosk-shell.so",
            "--fake-seat",
            "--idle-time=0",
            "-S",
            WAYLAND,
        ])
        .arg(format!("--width={width}"))
        .arg(format!("--height={height}"));
    let socket = dir.join(WAYLAND);
    Server::start("Weston", command, stop, || {
        Ok(socket.metadata().is_ok_and(|m| m.file_type().is_socket()))
    })
    .map_err(|err| with_log(err, &dir.join("weston.log")))
}

fn start_xwayland(
    dir: &Path,
    number: u16,
    listener: UnixListener,
    auth: &Path,
    width: u16,
    height: u16,
    stop: &AtomicBool,
) -> Result<Server> {
    let ready = tempfile::tempfile_in(dir)?;
    let binary = env::var_os("ROMACS_GAME_XWAYLAND").unwrap_or_else(|| {
        option_env!("ROMACS_GAME_XWAYLAND")
            .unwrap_or("Xwayland")
            .into()
    });
    let mut command = Command::new(binary);
    server_env(&mut command, dir, "xwayland.log")?;
    mesa_env(&mut command);
    // Pass only our abstract listener. Xwayland must not allocate a shared filesystem socket.
    command
        .stdin(OwnedFd::from(listener))
        .stdout(ready.try_clone()?)
        .arg(format!(":{number}"))
        .args(["-listenfd", "0", "-displayfd", "1"])
        .args(["-nolisten", "tcp", "-noreset", "-glamor", "gl"])
        .arg("-auth")
        .arg(auth)
        .arg("-geometry")
        .arg(format!("{width}x{height}"));
    let expected = format!("{number}\n");
    Server::start("Xwayland", command, stop, || {
        let mut buf = [0; 16];
        let count = ready.read_at(&mut buf, 0)?;
        ensure!(
            expected.as_bytes().starts_with(&buf[..count]),
            "unexpected Xwayland display number"
        );
        Ok(count == expected.len())
    })
    .map_err(|err| with_log(err, &dir.join("xwayland.log")))
}

fn with_log(error: anyhow::Error, path: &Path) -> anyhow::Error {
    let mut tail = [0; 1536];
    let mut read = || {
        let file = File::open(path)?;
        let offset = file.metadata()?.len().saturating_sub(tail.len() as u64);
        file.read_at(&mut tail, offset)
    };
    match read() {
        Ok(n) if n > 0 => error.context(String::from_utf8_lossy(&tail[..n]).trim().to_owned()),
        _ => error,
    }
}

fn server_env(command: &mut Command, dir: &Path, log: &str) -> Result<()> {
    let stderr = File::options()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(dir.join(log))?;
    command
        .env_clear()
        .env(
            "PATH",
            env::var_os("PATH").unwrap_or_else(|| "/usr/bin:/bin".into()),
        )
        .env("HOME", dir)
        .env("XDG_RUNTIME_DIR", dir)
        .env("WAYLAND_DISPLAY", WAYLAND)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(stderr);
    Ok(())
}

impl Server {
    fn start(
        name: &'static str,
        mut command: Command,
        stop: &AtomicBool,
        ready: impl Fn() -> Result<bool>,
    ) -> Result<Self> {
        ensure!(!stop.load(Ordering::Relaxed), "Cancelled {name} startup");
        let child = command
            .spawn()
            .with_context(|| format!("starting {name}"))?;
        drop(command);
        let mut server = Self { name, child };
        let deadline = Instant::now() + Duration::from_secs(10);
        while !ready()? {
            ensure!(!stop.load(Ordering::Relaxed), "Cancelled {name} startup");
            server.check()?;
            ensure!(Instant::now() < deadline, "{name} startup timed out");
            thread::sleep(Duration::from_millis(10));
        }
        Ok(server)
    }

    fn check(&mut self) -> Result<()> {
        if let Some(status) = self.child.try_wait()? {
            bail!("{} exited with {status}", self.name);
        }
        Ok(())
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if !matches!(self.child.try_wait(), Ok(None)) {
            return;
        }
        let _ = kill_process(Pid::from_child(&self.child), Signal::TERM);
        let deadline = Instant::now() + Duration::from_millis(500);
        while Instant::now() < deadline {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::Permissions;
    use std::os::unix::fs::PermissionsExt;
    use x11rb::connection::Connection;
    use x11rb::errors::ConnectError;

    #[test]
    fn failed_start_reports_only_the_tail_of_the_log() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("weston.log");
        std::fs::write(&path, format!("old line{}GL unavailable", " ".repeat(2000)))?;
        let err = with_log(anyhow::anyhow!("Weston exited"), &path);
        let text = format!("{err:#}");
        assert!(text.contains("GL unavailable") && text.contains("Weston exited"));
        assert!(!text.contains("old line"));
        Ok(())
    }

    #[test]
    fn cancellation_during_start_skips_readiness_timeout() {
        let stop = AtomicBool::new(false);
        let mut command = Command::new("sleep");
        command.arg("30");
        let start = Instant::now();
        let result = Server::start("fixture", command, &stop, || {
            stop.store(true, Ordering::Relaxed);
            Ok(false)
        });
        assert!(matches!(result, Err(e) if e.to_string().contains("Cancelled")));
        assert!(start.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn failed_start_closes_child_socket() -> Result<()> {
        let (mut peer, socket) = UnixStream::pair()?;
        peer.set_nonblocking(true)?;
        let mut command = Command::new("cat");
        command
            .env_clear()
            .stdin(OwnedFd::from(socket))
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let result = Server::start("fixture", command, &AtomicBool::new(false), || {
            bail!("invalid readiness")
        });
        assert!(matches!(result, Err(e) if e.to_string() == "invalid readiness"));
        assert_eq!(peer.read(&mut [0])?, 0);
        Ok(())
    }

    #[test]
    #[ignore = "requires headless GL Weston and Xwayland"]
    fn stalled_handshake_expires() -> Result<()> {
        let dir = tempfile::Builder::new()
            .permissions(Permissions::from_mode(0o700))
            .tempdir()?;
        let display = Display::start(dir.path(), 1280, 720, &AtomicBool::new(false))?;
        kill_process(Pid::from_child(&display.xwayland.child), Signal::STOP)?;
        let start = Instant::now();
        assert!(display.connect().is_err());
        assert!(start.elapsed() < Duration::from_secs(10));
        Ok(())
    }

    #[test]
    #[ignore = "requires headless GL Weston, Xwayland and xrandr"]
    fn private_display() -> Result<()> {
        let dir = tempfile::Builder::new()
            .permissions(Permissions::from_mode(0o700))
            .tempdir()?;
        let mut display = Display::start(dir.path(), 1280, 720, &AtomicBool::new(false))?;
        assert!(matches!(
            RustConnection::connect_to_stream(display.stream()?, 0),
            Err(ConnectError::SetupFailed(_))
        ));
        let conn = display.connect()?;
        let screen = &conn.setup().roots[0];
        assert_eq!(
            (screen.width_in_pixels, screen.height_in_pixels),
            (1280, 720)
        );

        let mut client = Command::new("xrandr");
        display.configure(&mut client);
        let wayland = client
            .get_envs()
            .find(|(k, _)| *k == "WAYLAND_DISPLAY")
            .unwrap()
            .1
            .unwrap();
        assert!(Path::new(wayland).is_absolute() && !Path::new(wayland).exists());
        assert!(client.output()?.status.success());
        assert!(
            !client
                .env("XAUTHORITY", "/dev/null")
                .output()?
                .status
                .success()
        );
        display.check()?;

        let addr = address(display.number)?;
        let auth = display.authority.path().to_owned();
        assert_eq!(auth.metadata()?.permissions().mode() & 0o777, 0o600);
        drop(conn);
        drop(display);
        assert!(!auth.exists());
        UnixListener::bind_addr(&addr)?;
        Ok(())
    }
}
