//! Xwayland gives a redirected window GPU backing even on servers where
//! ordinary pixmaps cannot be exported. Only the named pixmap survives setup.

use crate::surface::{DmaBuf, Plane};
use anyhow::{Context, Result, ensure};
use x11rb::connection::Connection;
use x11rb::protocol::composite::{ConnectionExt as _, Redirect};
use x11rb::protocol::dri3::{BuffersFromPixmapReply, ConnectionExt as _};
use x11rb::protocol::xproto::{
    ColormapAlloc, ConnectionExt as _, CreateWindowAux, VisualClass, WindowClass,
};
use x11rb::rust_connection::RustConnection;

fn check_extensions(conn: &RustConnection) -> Result<()> {
    let v = conn.composite_query_version(0, 4)?.reply()?;
    ensure!(
        (v.major_version, v.minor_version) >= (0, 2),
        "need Composite 0.2"
    );
    let v = conn.dri3_query_version(1, 2)?.reply()?;
    ensure!(
        (v.major_version, v.minor_version) >= (1, 2),
        "need DRI3 1.2"
    );
    Ok(())
}

pub(super) fn backing(conn: &RustConnection, visual: u32, size: (u16, u16)) -> Result<u32> {
    check_extensions(conn)?;
    let root = &conn.setup().roots[0];
    ensure!(
        root.allowed_depths
            .iter()
            .filter(|d| d.depth == 32)
            .flat_map(|d| &d.visuals)
            .any(|v| v.visual_id == visual && v.class == VisualClass::TRUE_COLOR),
        "missing ARGB visual"
    );
    let window = conn.generate_id()?;
    let colors = conn.generate_id()?;
    let pixmap = conn.generate_id()?;
    conn.create_colormap(ColormapAlloc::NONE, colors, root.root, visual)?
        .check()?;
    let attributes = CreateWindowAux::new()
        .border_pixel(0)
        .override_redirect(1)
        .colormap(colors);
    conn.create_window(
        32,
        window,
        root.root,
        -i16::try_from(size.0)?,
        0,
        size.0,
        size.1,
        0,
        WindowClass::INPUT_OUTPUT,
        visual,
        &attributes,
    )?
    .check()?;
    conn.free_colormap(colors)?.check()?;
    // Setup errors abort launch and drop this private connection.
    conn.composite_redirect_window(window, Redirect::MANUAL)?
        .check()?;
    conn.map_window(window)?.check()?;
    conn.composite_name_window_pixmap(window, pixmap)?.check()?;
    conn.destroy_window(window)?.check()?;
    Ok(pixmap)
}

pub(super) fn export(conn: &RustConnection, pixmap: u32, size: (u16, u16)) -> Result<DmaBuf> {
    let reply = conn.dri3_buffers_from_pixmap(pixmap)?.reply()?;
    validate(&reply, size)?;
    let planes = reply
        .buffers
        .into_iter()
        .zip(reply.strides)
        .zip(reply.offsets)
        .map(|((fd, stride), offset)| Plane {
            fd,
            stride,
            offset: offset.into(),
        })
        .collect();
    Ok(DmaBuf {
        modifier: reply.modifier,
        planes,
    })
}

fn validate(reply: &BuffersFromPixmapReply, size: (u16, u16)) -> Result<()> {
    ensure!(
        (reply.width, reply.height) == size && reply.depth == 32 && reply.bpp == 32,
        "unexpected DRI3 pixmap layout"
    );
    ensure!(
        reply.modifier != 0x00ff_ffff_ffff_ffff,
        "missing DRM modifier"
    );
    let n = reply.buffers.len();
    ensure!(
        (1..=4).contains(&n) && reply.strides.len() == n && reply.offsets.len() == n,
        "invalid DRI3 plane count"
    );
    ensure!(
        reply.strides[0] >= u32::from(size.0) * 4 && !reply.strides.contains(&0),
        "invalid DRI3 stride"
    );
    for (fd, offset) in reply.buffers.iter().zip(&reply.offsets) {
        let stat = rustix::fs::fstat(fd).context("checking DRI3 backing")?;
        ensure!(i64::from(*offset) < stat.st_size, "invalid DRI3 offset");
    }
    Ok(())
}

#[test]
fn rejects_broken_plane_descriptions() -> Result<()> {
    let file = tempfile::tempfile()?;
    file.set_len(128)?;
    let mut reply = BuffersFromPixmapReply {
        sequence: 0,
        length: 0,
        width: 4,
        height: 4,
        depth: 32,
        bpp: 32,
        modifier: 0,
        strides: vec![16],
        offsets: vec![0],
        buffers: vec![file.into()],
    };
    let size = (4, 4);
    validate(&reply, size)?;
    assert!(validate(&reply, (4, 3)).is_err());
    reply.modifier = 0x00ff_ffff_ffff_ffff;
    assert!(validate(&reply, size).is_err());
    reply.modifier = 0;
    reply.strides[0] = 15;
    assert!(validate(&reply, size).is_err());
    reply.strides[0] = 16;
    reply.offsets[0] = 128;
    assert!(validate(&reply, size).is_err());
    reply.offsets.clear();
    assert!(validate(&reply, size).is_err());
    Ok(())
}
