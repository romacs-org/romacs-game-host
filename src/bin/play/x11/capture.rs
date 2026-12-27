//! The whole screen as one picture.

use anyhow::{Result, ensure};
use x11rb::connection::Connection;
use x11rb::protocol::xfixes::{ConnectionExt as _, GetCursorImageReply};
use x11rb::protocol::xproto::{ConnectionExt, ImageFormat, ImageOrder};
use x11rb::rust_connection::RustConnection;

/// The root window's WIDTH by HEIGHT pixels, top row first, as opaque BGRA.
/// The pointer's image is not in it.
pub(crate) fn capture(conn: &RustConnection, width: u16, height: u16) -> Result<Vec<u8>> {
    let setup = conn.setup();
    let screen = &setup.roots[0];
    let packed = setup
        .pixmap_formats
        .iter()
        .any(|format| format.depth == screen.root_depth && format.bits_per_pixel == 32);
    ensure!(
        packed && screen.root_depth == 24 && setup.image_byte_order == ImageOrder::LSB_FIRST,
        "the display is not 24-bit BGRX"
    );
    let image = conn
        .get_image(ImageFormat::Z_PIXMAP, screen.root, 0, 0, width, height, !0)?
        .reply()?;
    let expected = usize::from(width) * usize::from(height) * 4;
    ensure!(
        image.data.len() == expected,
        "the display sent {} bytes, not {expected}",
        image.data.len()
    );
    Ok(opaque(image.data))
}

/// BGRX with every pixel's unused byte made full alpha.
fn opaque(mut pixels: Vec<u8>) -> Vec<u8> {
    pixels
        .iter_mut()
        .skip(3)
        .step_by(4)
        .for_each(|alpha| *alpha = u8::MAX);
    pixels
}

pub(crate) fn cursor_available(conn: &RustConnection) -> bool {
    conn.xfixes_query_version(2, 0)
        .ok()
        .and_then(|query| query.reply().ok())
        .is_some_and(|version| version.major_version >= 2)
}

/// GetImage omits the X cursor. Only copy it when Romacs hides its own.
pub(crate) fn paint_cursor(conn: &RustConnection, frame: &mut [u8], width: u16) -> Result<()> {
    let cursor = conn.xfixes_get_cursor_image()?.reply()?;
    composite(frame, width, &cursor);
    Ok(())
}

fn composite(frame: &mut [u8], width: u16, cursor: &GetCursorImageReply) {
    let left = i32::from(cursor.x) - i32::from(cursor.xhot);
    let top = i32::from(cursor.y) - i32::from(cursor.yhot);
    let stride = usize::from(width) * 4;
    let columns = usize::from(cursor.width);
    if columns == 0 || stride == 0 {
        return;
    }
    for (row, line) in cursor.cursor_image.chunks_exact(columns).enumerate() {
        let y = top + row as i32;
        if y < 0 || y as usize >= frame.len() / stride {
            continue;
        }
        for (column, pixel) in line.iter().enumerate() {
            let x = left + column as i32;
            if x < 0 || x >= i32::from(width) {
                continue;
            }
            let offset = y as usize * stride + x as usize * 4;
            // XFixes supplies premultiplied ARGB. The frame is opaque BGRA.
            let [b, g, r, a] = pixel.to_le_bytes();
            for (dst, src) in frame[offset..offset + 3].iter_mut().zip([b, g, r]) {
                let background = (u16::from(*dst) * u16::from(255 - a) + 127) / 255;
                *dst = src.saturating_add(background as u8);
            }
        }
    }
}

#[test]
fn cursor_uses_hotspot_alpha_and_clips_at_both_corners() {
    let mut image = [20, 40, 60, 255].repeat(4);
    let mut cursor = GetCursorImageReply {
        width: 2,
        height: 2,
        xhot: 1,
        yhot: 1,
        cursor_image: vec![0xff010203, 0, 0, 0x80402010],
        ..Default::default()
    };
    composite(&mut image, 2, &cursor);
    assert_eq!(image[..4], [26, 52, 94, 255]);
    cursor.x = 2;
    cursor.y = 2;
    composite(&mut image, 2, &cursor);
    assert_eq!(image[12..], [3, 2, 1, 255]);
    cursor.cursor_image.fill(0);
    cursor.x = 1;
    cursor.y = 1;
    let before = image.clone();
    composite(&mut image, 2, &cursor);
    assert_eq!(image, before);
}
