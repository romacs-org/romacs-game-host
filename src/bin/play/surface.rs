use anyhow::{Context, Result, ensure};
use rustix::fs::{MemfdFlags, SealFlags, fcntl_add_seals, memfd_create};
use rustix::net::{SendAncillaryBuffer, SendAncillaryMessage, SendFlags, sendmsg};
use std::fs::File;
use std::io::{self, IoSlice, Read, Write};
use std::mem::MaybeUninit;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::fs::FileExt;
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

const TIMEOUT: Duration = Duration::from_secs(3);
const MAGIC: &[u8; 8] = b"ROMACSR\n";
const FRAMING: u64 = 0xf708_9680_e3aa_ab94;
const CLASS: u16 = 5;
const NAME: &[u8] = b"surface-frames";
const REGION_MAP: u16 = 1;
const SHM_PAINT: u16 = 3;
const DMABUF_PAINT: u16 = 4;
const ACK: u16 = 5;
const PRODUCER: u64 = 1;
const REGION: u64 = 1;
const BGRA8_SRGB: u32 = 2;

pub(super) struct Surface {
    stream: UnixStream,
    region: File,
    width: u32,
    height: u32,
    next_paint: Option<u64>,
}

pub(crate) struct Plane {
    pub fd: OwnedFd,
    pub stride: u32,
    pub offset: u64,
}

pub(crate) struct DmaBuf {
    pub modifier: u64,
    pub planes: Vec<Plane>,
}

struct Record {
    seq: u64,
    class: u16,
    kind: u16,
    payload: Vec<u8>,
}

impl Surface {
    pub(super) fn new(mut stream: UnixStream, width: u16, height: u16) -> Result<Self> {
        let size = u64::from(width) * u64::from(height) * 4;
        ensure!(
            (1..=64 * 1024 * 1024).contains(&size),
            "invalid surface size {width}x{height}"
        );
        let deadline = Instant::now() + TIMEOUT;
        stream.set_nonblocking(false)?;
        stream.set_write_timeout(Some(TIMEOUT))?;
        stream
            .write_all(&hello(std::process::id()))
            .context("send surface hello")?;
        let peer = read_record(&stream, deadline).context("read surface hello")?;
        check_hello(peer)?;
        stream.set_write_timeout(Some(remaining(deadline)?))?;
        let region = map_region(&stream, size, deadline).context("map surface region")?;
        Ok(Self {
            stream,
            region,
            width: width.into(),
            height: height.into(),
            next_paint: Some(1),
        })
    }

    /// Send tightly packed, opaque BGRA and block until the display releases it.
    /// An exchange failure retires this region, even if the socket stays open.
    pub(super) fn paint(&mut self, bgra: &[u8]) -> Result<()> {
        ensure!(
            bgra.len() == (self.width * self.height * 4) as usize,
            "wrong surface frame length"
        );
        self.present(|region| {
            region
                .write_all_at(bgra, 0)
                .context("write surface pixels")?;
            Ok(None)
        })
    }

    pub(super) fn region(&self) -> &File {
        &self.region
    }

    pub(super) fn present<'a>(
        &mut self,
        capture: impl FnOnce(&File) -> Result<Option<&'a DmaBuf>>,
    ) -> Result<()> {
        let seq = self
            .next_paint
            .take()
            .context("surface frame still in use")?;
        let next = seq.checked_add(1).context("surface sequence exhausted")?;
        let gpu = capture(&self.region)?;
        let deadline = Instant::now() + TIMEOUT;
        if let Some(buffer) = gpu {
            let frame = dma_record(seq, self.width, self.height, buffer)?;
            let descriptors: Vec<_> = buffer.planes.iter().map(|p| p.fd.as_fd()).collect();
            send_fds(&self.stream, &frame, &descriptors, deadline)?;
        } else {
            write_until(
                &self.stream,
                &paint_record(seq, self.width, self.height),
                deadline,
            )
            .context("send surface paint")?;
        }
        wait_for_ack(&self.stream, seq, deadline).context("wait for surface ACK")?;
        self.next_paint = Some(next);
        Ok(())
    }
}

fn record(seq: u64, class: u16, kind: u16, fields: &[&[u8]]) -> Vec<u8> {
    let len = fields.iter().map(|f| f.len()).sum::<usize>();
    let mut bytes = Vec::with_capacity(16 + len);
    bytes.extend(seq.to_le_bytes());
    bytes.extend(class.to_le_bytes());
    bytes.extend(kind.to_le_bytes());
    bytes.extend((len as u32).to_le_bytes());
    for field in fields {
        bytes.extend_from_slice(field);
    }
    bytes
}

fn hello(pid: u32) -> Vec<u8> {
    record(
        0,
        0,
        0,
        &[
            MAGIC,
            &FRAMING.to_le_bytes(),
            &0_u64.to_le_bytes(),
            &pid.to_le_bytes(),
            &1_u16.to_le_bytes(),
            &CLASS.to_le_bytes(),
            &1_u16.to_le_bytes(),
            &1_u16.to_le_bytes(),
            &(NAME.len() as u32).to_le_bytes(),
            NAME,
        ],
    )
}

fn paint_record(seq: u64, width: u32, height: u32) -> Vec<u8> {
    record(
        seq + 1,
        CLASS,
        SHM_PAINT,
        &[
            &PRODUCER.to_le_bytes(),
            &seq.to_le_bytes(),
            &REGION.to_le_bytes(),
            &0_u64.to_le_bytes(),
            &width.to_le_bytes(),
            &height.to_le_bytes(),
            &(width * 4).to_le_bytes(),
            &BGRA8_SRGB.to_le_bytes(),
        ],
    )
}

fn dma_record(seq: u64, width: u32, height: u32, buffer: &DmaBuf) -> Result<Vec<u8>> {
    ensure!(
        (1..=4).contains(&buffer.planes.len()),
        "invalid plane count"
    );
    let mut fields = Vec::with_capacity(37 + 20 * buffer.planes.len());
    fields.extend(PRODUCER.to_le_bytes());
    fields.extend(seq.to_le_bytes());
    fields.extend(width.to_le_bytes());
    fields.extend(height.to_le_bytes());
    fields.extend(*b"AR24");
    fields.extend(buffer.modifier.to_le_bytes());
    fields.push(buffer.planes.len() as u8);
    for plane in &buffer.planes {
        fields.extend(plane.stride.to_le_bytes());
        fields.extend(plane.offset.to_le_bytes());
        // DRI3 supplies no plane lengths. Use Romacs's unknown-size convention,
        // including for auxiliary planes whose height differs from the image.
        fields.extend(0_u64.to_le_bytes());
    }
    Ok(record(seq + 1, CLASS, DMABUF_PAINT, &[&fields]))
}

fn map_region(stream: &UnixStream, size: u64, deadline: Instant) -> Result<File> {
    let flags = MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING;
    let file = File::from(memfd_create("romacs-game", flags)?);
    file.set_len(size)?;
    fcntl_add_seals(&file, SealFlags::SHRINK | SealFlags::GROW)?;
    let map = record(
        1,
        CLASS,
        REGION_MAP,
        &[&REGION.to_le_bytes(), &size.to_le_bytes()],
    );
    send_fds(stream, &map, &[file.as_fd()], deadline)?;
    Ok(file)
}

fn send_fds(
    stream: &UnixStream,
    bytes: &[u8],
    fds: &[BorrowedFd<'_>],
    deadline: Instant,
) -> Result<()> {
    let sent = loop {
        let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(4))];
        let mut control = SendAncillaryBuffer::new(&mut space);
        ensure!(
            control.push(SendAncillaryMessage::ScmRights(fds)),
            "missing descriptor space"
        );
        stream.set_write_timeout(Some(remaining(deadline)?))?;
        match sendmsg(
            stream,
            &[IoSlice::new(bytes)],
            &mut control,
            SendFlags::NOSIGNAL,
        ) {
            Err(rustix::io::Errno::INTR) => continue,
            result => break result?,
        }
    };
    ensure!(sent > 0, "surface descriptors not sent");
    write_until(stream, &bytes[sent..], deadline)
}

fn write_until(mut stream: &UnixStream, mut bytes: &[u8], deadline: Instant) -> Result<()> {
    while !bytes.is_empty() {
        stream.set_write_timeout(Some(remaining(deadline)?))?;
        match stream.write(bytes) {
            Ok(0) => anyhow::bail!("surface stream closed"),
            Ok(n) => bytes = &bytes[n..],
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

fn remaining(deadline: Instant) -> Result<Duration> {
    let left = deadline.saturating_duration_since(Instant::now());
    ensure!(!left.is_zero(), "surface exchange timed out");
    Ok(left)
}

fn read_until(mut stream: &UnixStream, mut buf: &mut [u8], deadline: Instant) -> Result<()> {
    while !buf.is_empty() {
        stream.set_read_timeout(Some(remaining(deadline)?))?;
        match stream.read(buf) {
            Ok(0) => anyhow::bail!("surface stream closed"),
            Ok(n) => buf = &mut buf[n..],
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                anyhow::bail!("surface exchange timed out")
            }
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

fn take<const N: usize>(input: &mut &[u8]) -> Result<[u8; N]> {
    let mut bytes = [0; N];
    input
        .read_exact(&mut bytes)
        .context("truncated surface record")?;
    Ok(bytes)
}

fn read_record(stream: &UnixStream, deadline: Instant) -> Result<Record> {
    let mut header = [0; 16];
    read_until(stream, &mut header, deadline)?;
    let mut bytes = header.as_slice();
    let seq = u64::from_le_bytes(take(&mut bytes)?);
    let class = u16::from_le_bytes(take(&mut bytes)?);
    let kind = u16::from_le_bytes(take(&mut bytes)?);
    let len = u32::from_le_bytes(take(&mut bytes)?);
    ensure!(len <= 16 * 1024 * 1024, "oversized surface record");
    let mut payload = vec![0; len as usize];
    read_until(stream, &mut payload, deadline)?;
    Ok(Record {
        seq,
        class,
        kind,
        payload,
    })
}

fn check_hello(peer: Record) -> Result<()> {
    ensure!(
        (peer.seq, peer.class, peer.kind) == (0, 0, 0),
        "expected surface hello"
    );
    let mut bytes = peer.payload.as_slice();
    ensure!(&take::<8>(&mut bytes)? == MAGIC, "bad surface magic");
    ensure!(
        u64::from_le_bytes(take(&mut bytes)?) == FRAMING,
        "incompatible surface framing"
    );
    let _epoch_and_pid = take::<12>(&mut bytes)?;
    let count = u16::from_le_bytes(take(&mut bytes)?);
    let mut found = false;
    for _ in 0..count {
        let class = u16::from_le_bytes(take(&mut bytes)?);
        let min = u16::from_le_bytes(take(&mut bytes)?);
        let max = u16::from_le_bytes(take(&mut bytes)?);
        let len = u32::from_le_bytes(take(&mut bytes)?) as usize;
        let name = bytes
            .split_off(..len)
            .context("truncated surface class name")?;
        if class == CLASS {
            ensure!(
                name == NAME && (min..=max).contains(&1),
                "incompatible surface-frames class"
            );
            found = true;
        }
    }
    ensure!(
        found && bytes.is_empty(),
        "expected surface-frames v1 hello"
    );
    Ok(())
}

fn wait_for_ack(stream: &UnixStream, seq: u64, deadline: Instant) -> Result<()> {
    loop {
        let reply = read_record(stream, deadline)?;
        if (reply.class, reply.kind) != (CLASS, ACK) {
            continue;
        }
        let mut bytes = reply.payload.as_slice();
        ensure!(bytes.len() == 16, "invalid surface ACK length");
        let producer = u64::from_le_bytes(take(&mut bytes)?);
        let painted = u64::from_le_bytes(take(&mut bytes)?);
        if (producer, painted) == (PRODUCER, seq) {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustix::fs::fcntl_get_seals;
    use rustix::net::{RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, recvmsg};
    use std::io::IoSliceMut;
    use std::net::Shutdown;
    use std::thread;

    const DISPLAY_HELLO: &[u8] = b"\0\0\0\0\0\0\0\0\0\0\0\0\x4e\0\0\0\
        ROMACSR\n\x94\xab\xaa\xe3\x80\x96\x08\xf7\
        \0\0\0\0\0\0\0\0\x2a\0\0\0\x02\0\
        \x04\0\x05\0\x05\0\x0e\0\0\0browser-frames\
        \x05\0\x01\0\x01\0\x0e\0\0\0surface-frames";

    fn receive_map(peer: &mut UnixStream) -> Result<File> {
        let mut map = [0; 32];
        let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
        let mut control = RecvAncillaryBuffer::new(&mut space);
        let received = recvmsg(
            &*peer,
            &mut [IoSliceMut::new(&mut map[..1])],
            &mut control,
            RecvFlags::CMSG_CLOEXEC,
        )?;
        assert_eq!(received.bytes, 1);
        let Some(RecvAncillaryMessage::ScmRights(mut rights)) = control.drain().next() else {
            panic!("missing region descriptor");
        };
        let file = File::from(rights.next().unwrap());
        assert!(rights.next().is_none());
        assert!(fcntl_get_seals(&file)?.contains(SealFlags::SHRINK | SealFlags::GROW));
        assert_eq!(file.metadata()?.len(), 8);
        peer.read_exact(&mut map[1..])?;
        assert_eq!(&map[..8], &1_u64.to_le_bytes());
        assert_eq!(&map[8..16], &[5, 0, 1, 0, 16, 0, 0, 0]);
        assert_eq!(&map[16..24], &1_u64.to_le_bytes());
        assert_eq!(&map[24..], &8_u64.to_le_bytes());
        Ok(file)
    }

    fn connected() -> Result<(Surface, UnixStream, File)> {
        let (host, mut peer) = UnixStream::pair()?;
        peer.set_read_timeout(Some(Duration::from_secs(3)))?;
        peer.write_all(DISPLAY_HELLO)?;
        let surface = Surface::new(host, 2, 1)?;
        let mut hello = [0; 70];
        peer.read_exact(&mut hello)?;
        assert_eq!(&hello[..12], &[0; 12]);
        assert_eq!(&hello[12..16], &54_u32.to_le_bytes());
        assert_eq!(&hello[16..40], &DISPLAY_HELLO[16..40]);
        assert_eq!(&hello[40..44], &std::process::id().to_le_bytes());
        assert_eq!(&hello[44..46], &[1, 0]);
        assert_eq!(&hello[46..], &DISPLAY_HELLO[70..]);
        let file = receive_map(&mut peer)?;
        Ok((surface, peer, file))
    }

    fn ack(producer: u64, seq: u64) -> [u8; 32] {
        let mut bytes = [0; 32];
        bytes[..8].copy_from_slice(&seq.to_le_bytes());
        bytes[8..16].copy_from_slice(&[5, 0, 5, 0, 16, 0, 0, 0]);
        bytes[16..24].copy_from_slice(&producer.to_le_bytes());
        bytes[24..].copy_from_slice(&seq.to_le_bytes());
        bytes
    }

    #[test]
    fn sends_opaque_bgra_and_reuses_the_region_after_each_ack() -> Result<()> {
        let (mut surface, mut peer, file) = connected()?;
        let frames = [[3, 2, 1, 255, 6, 5, 4, 255], [9, 8, 7, 255, 0, 1, 2, 255]];
        let host = thread::spawn(move || {
            assert!(surface.paint(&[0; 7]).is_err());
            assert!(surface.paint(&[0; 9]).is_err());
            frames.iter().try_for_each(|frame| surface.paint(frame))
        });
        for (seq, pixels) in [1_u64, 2].into_iter().zip(frames) {
            let mut paint = [0; 64];
            peer.read_exact(&mut paint)?;
            assert_eq!(&paint[..8], &(seq + 1).to_le_bytes());
            assert_eq!(&paint[8..16], &[5, 0, 3, 0, 48, 0, 0, 0]);
            assert_eq!(&paint[16..24], &1_u64.to_le_bytes());
            assert_eq!(&paint[24..32], &seq.to_le_bytes());
            assert_eq!(&paint[32..40], &1_u64.to_le_bytes());
            assert_eq!(&paint[40..48], &[0; 8]);
            assert_eq!(&paint[48..56], &[2, 0, 0, 0, 1, 0, 0, 0]);
            assert_eq!(&paint[56..], &[8, 0, 0, 0, 2, 0, 0, 0]);
            let mut actual = [0; 8];
            file.read_exact_at(&mut actual, 0)?;
            assert_eq!(actual, pixels);
            for byte in ack(1, seq) {
                peer.write_all(&[byte])?;
            }
        }
        host.join().unwrap()
    }

    fn demo_buffer(count: usize) -> Result<DmaBuf> {
        let planes = (0..count)
            .map(|i| {
                let file = tempfile::tempfile()?;
                file.write_all_at(&[i as u8], 0)?;
                Ok(Plane {
                    fd: file.into(),
                    stride: 8 + i as u32,
                    offset: i as u64,
                })
            })
            .collect::<Result<_>>()?;
        Ok(DmaBuf {
            modifier: 99,
            planes,
        })
    }

    fn receive_gpu(peer: &mut UnixStream, n: usize) -> Result<Vec<u8>> {
        let mut bytes = vec![0; 53 + 20 * n];
        let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(4))];
        let mut control = RecvAncillaryBuffer::new(&mut space);
        let received = recvmsg(
            &*peer,
            &mut [IoSliceMut::new(&mut bytes[..1])],
            &mut control,
            RecvFlags::CMSG_CLOEXEC,
        )?;
        assert_eq!(received.bytes, 1);
        let Some(RecvAncillaryMessage::ScmRights(fds)) = control.drain().next() else {
            panic!("missing DMA-BUF descriptors")
        };
        let mut ids = Vec::new();
        for fd in fds {
            let mut id = [0];
            File::from(fd).read_exact_at(&mut id, 0)?;
            ids.push(id[0]);
        }
        assert_eq!(ids, (0..n as u8).collect::<Vec<_>>());
        peer.read_exact(&mut bytes[1..])?;
        Ok(bytes)
    }

    #[test]
    fn gpu_planes_follow_the_first_frame_and_keep_the_same_ack_sequence() -> Result<()> {
        for n in [0, 5] {
            assert!(dma_record(1, 2, 1, &demo_buffer(n)?).is_err());
        }
        for n in [1, 2, 4] {
            let (mut surface, mut peer, _) = connected()?;
            let buffer = demo_buffer(n)?;
            let host = thread::spawn(move || {
                surface.paint(&[0; 8])?;
                surface.present(|_| Ok(Some(&buffer)))
            });
            peer.read_exact(&mut [0; 64])?;
            peer.write_all(&ack(1, 1))?;
            let bytes = receive_gpu(&mut peer, n)?;
            assert_eq!(bytes[..8], 3u64.to_le_bytes());
            assert_eq!(bytes[8..12], [5, 0, 4, 0]);
            assert_eq!(bytes[12..16], (37 + 20 * n as u32).to_le_bytes());
            assert_eq!(bytes[16..24], 1u64.to_le_bytes());
            assert_eq!(bytes[24..32], 2u64.to_le_bytes());
            assert_eq!(bytes[32..40], [2, 0, 0, 0, 1, 0, 0, 0]);
            assert_eq!(&bytes[40..44], b"AR24");
            assert_eq!(bytes[44..52], 99u64.to_le_bytes());
            assert_eq!(bytes[52], n as u8);
            for (i, p) in bytes[53..].chunks_exact(20).enumerate() {
                assert_eq!(p[..4], (8 + i as u32).to_le_bytes());
                assert_eq!(p[4..12], (i as u64).to_le_bytes());
                assert_eq!(p[12..], [0; 8]);
            }
            peer.write_all(&ack(1, 2))?;
            host.join().unwrap()?;
        }
        Ok(())
    }

    #[test]
    fn a_lost_gpu_ack_prevents_even_beginning_another_capture() -> Result<()> {
        let (mut surface, mut peer, _) = connected()?;
        let buffer = demo_buffer(2)?;
        peer.write_all(&ack(2, 1))?;
        peer.shutdown(Shutdown::Write)?;
        assert!(surface.present(|_| Ok(Some(&buffer))).is_err());
        assert!(
            surface
                .present(|_| panic!("reused an outstanding frame"))
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn wrong_or_partial_acks_never_release_the_frame() -> Result<()> {
        for reply in [&ack(2, 1)[..], &ack(1, 2)[..], &ack(1, 1)[..31], &[]] {
            let (mut surface, mut peer, file) = connected()?;
            peer.write_all(reply)?;
            peer.shutdown(Shutdown::Write)?;
            let err = surface.paint(&[255; 8]).unwrap_err();
            assert_eq!(err.root_cause().to_string(), "surface stream closed");
            assert!(surface.paint(&[0; 8]).is_err());
            let mut pixels = [0; 8];
            file.read_exact_at(&mut pixels, 0)?;
            assert_eq!(pixels, [255; 8]);
        }
        Ok(())
    }

    #[test]
    fn ignores_unrelated_records_but_rejects_malformed_acks() -> Result<()> {
        let (mut surface, mut peer, _) = connected()?;
        peer.write_all(&ack(1, 0))?;
        peer.write_all(&ack(1, 1))?;
        surface.paint(&[255; 8])?;
        let mut other = ack(1, 2);
        other[8] = 4;
        peer.write_all(&other)?;
        let mut invalid = ack(1, 2);
        invalid[12] = 15;
        peer.write_all(&invalid)?;
        let err = surface.paint(&[255; 8]).unwrap_err();
        assert_eq!(err.root_cause().to_string(), "invalid surface ACK length");
        Ok(())
    }

    #[test]
    fn stalled_fragment_expires_on_the_original_deadline() -> Result<()> {
        let (host, mut peer) = UnixStream::pair()?;
        // Each byte by itself is on time. Resetting the timeout after
        // every byte would let the whole valid ACK through.
        let writer = thread::spawn(move || {
            for byte in ack(1, 1) {
                if peer.write_all(&[byte]).is_err() {
                    break;
                }
                thread::sleep(Duration::from_millis(20));
            }
        });
        let deadline = Instant::now() + Duration::from_millis(150);
        let mut header = [0; 16];
        let err = read_until(&host, &mut header, deadline).unwrap_err();
        drop(host);
        writer.join().unwrap();
        assert!(err.to_string().contains("timed out"));
        Ok(())
    }

    #[test]
    fn refuses_invalid_hellos_and_out_of_bounds_dimensions() -> Result<()> {
        for (offset, value) in [
            (0, 1),
            (8, 1),
            (10, 1),
            (15, 1),
            (16, 0),
            (24, 0),
            (44, 3),
            (70, 4),
            (72, 2),
            (74, 0),
            (76, 15),
            (80, 0),
        ] {
            let (host, mut peer) = UnixStream::pair()?;
            let mut hello = DISPLAY_HELLO.to_vec();
            hello[offset] = value;
            peer.write_all(&hello)?;
            peer.shutdown(Shutdown::Write)?;
            assert!(Surface::new(host, 2, 1).is_err(), "offset {offset}");
        }
        for (width, height) in [(0, 1), (1, 0), (4097, 4096), (u16::MAX, u16::MAX)] {
            let (host, mut peer) = UnixStream::pair()?;
            peer.write_all(DISPLAY_HELLO)?;
            assert!(Surface::new(host, width, height).is_err());
        }
        Ok(())
    }
}
