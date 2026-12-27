//! The whole screen as one picture.

use anyhow::{Result, ensure};
use x11rb::connection::Connection;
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
