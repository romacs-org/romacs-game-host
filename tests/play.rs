#![cfg(feature = "play")]

use serde_json::Value;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn launch(command: &[&str]) -> (Child, PathBuf) {
    launch_wrapped(&[], command)
}

fn launch_wrapped(wrapper: &[&str], command: &[&str]) -> (Child, PathBuf) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_romacs-game-play"))
        .args(wrapper.iter().flat_map(|arg| ["--wrapper-arg", *arg]))
        .arg("--")
        .args(command)
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("DISPLAY")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(child.stdout.as_mut().unwrap())
        .read_line(&mut line)
        .unwrap();
    let message: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(message["type"], "ready");
    let path = PathBuf::from(message["socket"].as_str().unwrap());
    assert_eq!(
        path.parent()
            .unwrap()
            .metadata()
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
    (child, path)
}

fn stopped(mut child: Child, socket: &Path) {
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            assert!(status.success(), "{status}");
            assert!(!socket.parent().unwrap().exists());
            return;
        }
        assert!(start.elapsed() < Duration::from_secs(3), "Shutdown blocked");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn parent_eof_before_connect_cancels_launch() {
    let (mut child, path) = launch(&["/nonexistent"]);
    drop(child.stdin.take());
    stopped(child, &path);
}

#[test]
fn parent_eof_during_silent_handshake_cancels_launch() {
    let (mut child, path) = launch(&["/nonexistent"]);
    let mut socket = UnixStream::connect(&path).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    socket.read_exact(&mut [0; 70]).unwrap();
    drop(child.stdin.take());
    stopped(child, &path);
}

#[test]
#[ignore = "requires Weston, Xwayland and setsid"]
fn quit_during_pending_ack_reaps_detached_children() {
    cleanup_probe(&[]);
}

#[test]
#[ignore = "requires Weston, Xwayland, bubblewrap and setsid"]
fn sigterm_reaps_wrapped_children() {
    cleanup_probe(&["bwrap", "--bind", "/", "/", "--dev", "/dev", "--"]);
}

fn cleanup_probe(wrapper: &[&str]) {
    let dir = tempfile::tempdir().unwrap();
    let pid_path = dir.path().join("pid");
    let (mut child, path) = launch_wrapped(
        wrapper,
        &[
            "sh",
            "-c",
            r#"setsid sh -c 'echo $$ > "$1"; exec sleep 45' sh "$1" & wait"#,
            "sh",
            pid_path.to_str().unwrap(),
        ],
    );
    let mut socket = UnixStream::connect(&path).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(15)))
        .unwrap();
    let mut hello = [0; 70];
    socket.read_exact(&mut hello).unwrap();
    socket.write_all(&hello).unwrap();
    // Discard the region map, wait for the first paint, deliberately withhold ACK.
    let mut header = [0; 16];
    socket.read_exact(&mut header).unwrap();
    let size = u32::from_le_bytes(header[12..].try_into().unwrap());
    socket.read_exact(&mut vec![0; size as usize]).unwrap();
    socket.read_exact(&mut header).unwrap();
    assert_eq!(&header[8..12], &[5, 0, 3, 0]);
    let start = Instant::now();
    while !pid_path.exists() && start.elapsed() < Duration::from_secs(1) {
        std::thread::sleep(Duration::from_millis(10));
    }
    let pid = std::fs::read_to_string(pid_path).unwrap();
    let process = Path::new("/proc").join(pid.trim());
    assert!(process.is_dir());
    if !wrapper.is_empty() {
        assert!(
            Command::new("kill")
                .args(["-TERM", &child.id().to_string()])
                .status()
                .unwrap()
                .success()
        );
    } else {
        child
            .stdin
            .as_mut()
            .unwrap()
            .write_all(b"{\"type\":\"quit\"}\n")
            .unwrap();
    }
    stopped(child, &path);
    assert!(!process.exists());
}
