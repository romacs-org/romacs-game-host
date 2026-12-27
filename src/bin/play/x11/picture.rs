//! An opaque snapshot owned by the private capture connection. All X
//! resources, including the shared segment, live until that connection closes.

use super::export;
use crate::surface::DmaBuf;
use anyhow::{Context, Result, ensure};
use std::fs::File;
use x11rb::connection::Connection;
use x11rb::protocol::render::{ConnectionExt as _, CreatePictureAux, PictOp, PictType};
use x11rb::protocol::shm::ConnectionExt as _;
use x11rb::protocol::xfixes::ConnectionExt as _;
use x11rb::protocol::xfixes::GetCursorImageReply;
use x11rb::protocol::xproto::{
    ConnectionExt as _, CreateGCAux, ImageFormat, ImageOrder, SubwindowMode,
};
use x11rb::rust_connection::RustConnection;

pub(crate) struct Picture {
    size: (u16, u16),
    source: u32,
    target: u32,
    pixmap: u32,
    argb: u32,
    transfer: Transfer,
    cursor: Option<Cursor>,
}

enum Transfer {
    Shm(u32),
    Gpu(DmaBuf),
}

struct Cursor {
    width: u16,
    pixels: Vec<u32>,
    picture: u32,
}

fn formats(conn: &RustConnection) -> Result<(u32, u32, Option<u32>)> {
    let setup = conn.setup();
    let screen = &setup.roots[0];
    ensure!(
        screen.root_depth == 24
            && setup.image_byte_order == ImageOrder::LSB_FIRST
            && setup
                .pixmap_formats
                .iter()
                .any(|f| f.depth == 32 && f.bits_per_pixel == 32),
        "need 24-bit root and packed BGRA pixmaps"
    );
    conn.render_query_version(0, 11)?.reply()?;
    let formats = conn.render_query_pict_formats()?.reply()?;
    let screen_formats = formats.screens.first().context("missing screen formats")?;
    let root = screen_formats
        .depths
        .iter()
        .flat_map(|d| &d.visuals)
        .find(|v| v.visual == screen.root_visual)
        .context("missing root visual")?
        .format;
    let direct = |depth| {
        formats
            .formats
            .iter()
            .find(|f| {
                let d = f.direct;
                f.depth == depth
                    && f.type_ == PictType::DIRECT
                    && (d.red_shift, d.green_shift, d.blue_shift) == (16, 8, 0)
                    && (d.red_mask, d.green_mask, d.blue_mask) == (255, 255, 255)
                    && if depth == 32 {
                        (d.alpha_shift, d.alpha_mask) == (24, 255)
                    } else {
                        f.id == root && d.alpha_mask == 0
                    }
            })
            .map(|f| f.id)
            .context("incompatible XRender format")
    };
    let argb = direct(32)?;
    let visual = screen_formats
        .depths
        .iter()
        .flat_map(|d| &d.visuals)
        .find(|v| v.format == argb)
        .map(|v| v.visual);
    Ok((direct(24)?, argb, visual))
}

fn attach(conn: &RustConnection, region: &File) -> Result<u32> {
    let v = conn.shm_query_version()?.reply()?;
    ensure!(
        (v.major_version, v.minor_version) >= (1, 2),
        "need MIT-SHM 1.2"
    );
    let id = conn.generate_id()?;
    conn.shm_attach_fd(id, region.try_clone()?, false)?
        .check()?;
    Ok(id)
}

impl Picture {
    pub(crate) fn new(
        conn: &RustConnection,
        size: (u16, u16),
        region: &File,
        gpu: bool,
    ) -> Result<Self> {
        let (rgb, argb, visual) = formats(conn)?;
        let root = conn.setup().roots[0].root;
        let (pixmap, transfer) = if gpu {
            let pixmap = export::backing(conn, visual.context("missing GPU visual")?, size)?;
            (pixmap, Transfer::Gpu(export::export(conn, pixmap, size)?))
        } else {
            let segment = attach(conn, region)?;
            let pixmap = conn.generate_id()?;
            conn.create_pixmap(32, pixmap, root, size.0, size.1)?
                .check()?;
            (pixmap, Transfer::Shm(segment))
        };
        let source = conn.generate_id()?;
        let target = conn.generate_id()?;
        let children = CreatePictureAux::new().subwindowmode(SubwindowMode::INCLUDE_INFERIORS);
        conn.render_create_picture(source, root, rgb, &children)?
            .check()?;
        conn.render_create_picture(target, pixmap, argb, &CreatePictureAux::default())?
            .check()?;
        Ok(Self {
            size,
            source,
            target,
            pixmap,
            argb,
            transfer,
            cursor: None,
        })
    }

    pub(crate) fn capture(
        &mut self,
        conn: &RustConnection,
        cursor: bool,
    ) -> Result<Option<&DmaBuf>> {
        let (w, h) = self.size;
        // SRC from a picture without alpha supplies 255 for every pixel.
        let copy = conn.render_composite(
            PictOp::SRC,
            self.source,
            0u32,
            self.target,
            0,
            0,
            0,
            0,
            0,
            0,
            w,
            h,
        )?;
        if cursor {
            self.cursor(conn)?;
        }
        let buffer = self.transfer(conn)?;
        copy.check()?;
        Ok(buffer)
    }

    fn transfer(&self, conn: &RustConnection) -> Result<Option<&DmaBuf>> {
        let (w, h) = self.size;
        let buffer = match &self.transfer {
            Transfer::Shm(segment) => {
                let image = conn
                    .shm_get_image(
                        self.pixmap,
                        0,
                        0,
                        w,
                        h,
                        !0,
                        ImageFormat::Z_PIXMAP.into(),
                        *segment,
                        0,
                    )?
                    .reply()?;
                ensure!(
                    image.depth == 32 && image.size == u32::from(w) * u32::from(h) * 4,
                    "incomplete shared screen image"
                );
                None
            }
            Transfer::Gpu(buffer) => {
                // Read from the completed destination, after the cursor blit.
                // A server round trip alone does not wait for GPU drawing.
                let pixel = conn
                    .get_image(ImageFormat::Z_PIXMAP, self.pixmap, 0, 0, 1, 1, !0)?
                    .reply()?;
                ensure!(pixel.data.len() == 4, "incomplete GPU readback");
                Some(buffer)
            }
        };
        Ok(buffer)
    }

    fn cursor(&mut self, conn: &RustConnection) -> Result<()> {
        let c = conn.xfixes_get_cursor_image()?.reply()?;
        if c.cursor_image.iter().all(|p| p >> 24 == 0) {
            return Ok(());
        }
        let x = i16::try_from(i32::from(c.x) - i32::from(c.xhot))?;
        let y = i16::try_from(i32::from(c.y) - i32::from(c.yhot))?;
        let (w, h) = (c.width, c.height);
        // XRecolorCursor can change the pixels without changing the serial.
        let picture = match &self.cursor {
            Some(last) if last.width == w && last.pixels == c.cursor_image => last.picture,
            _ => self.upload(conn, c)?,
        };
        conn.render_composite(
            PictOp::OVER,
            picture,
            0u32,
            self.target,
            0,
            0,
            0,
            0,
            x,
            y,
            w,
            h,
        )?
        .check()?;
        Ok(())
    }

    fn upload(&mut self, conn: &RustConnection, c: GetCursorImageReply) -> Result<u32> {
        let data: Vec<_> = c
            .cursor_image
            .iter()
            .flat_map(|p| p.to_le_bytes())
            .collect();
        let pixmap = conn.generate_id()?;
        let gc = conn.generate_id()?;
        let picture = conn.generate_id()?;
        let alloc = conn.create_pixmap(32, pixmap, self.pixmap, c.width, c.height)?;
        let context = conn.create_gc(gc, pixmap, &CreateGCAux::default())?;
        let upload = conn.put_image(
            ImageFormat::Z_PIXMAP,
            pixmap,
            gc,
            c.width,
            c.height,
            0,
            0,
            0,
            32,
            &data,
        )?;
        let image =
            conn.render_create_picture(picture, pixmap, self.argb, &CreatePictureAux::default())?;
        // A Picture retains its drawable until the last reference is freed.
        conn.free_gc(gc)?;
        conn.free_pixmap(pixmap)?;
        image.check()?;
        alloc.check()?;
        context.check()?;
        upload.check()?;
        if let Some(old) = self.cursor.replace(Cursor {
            width: c.width,
            pixels: c.cursor_image,
            picture,
        }) {
            conn.render_free_picture(old.picture)?;
        }
        Ok(picture)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::x11::capture::{capture, cursor_available, paint_cursor};
    use std::os::unix::fs::FileExt;

    fn pixels(
        picture: &mut Picture,
        conn: &RustConnection,
        region: &File,
        cursor: bool,
    ) -> Result<Vec<u8>> {
        let (w, h) = picture.size;
        if picture.capture(conn, cursor)?.is_some() {
            Ok(conn
                .get_image(ImageFormat::Z_PIXMAP, picture.pixmap, 0, 0, w, h, !0)?
                .reply()?
                .data)
        } else {
            let mut data = vec![0; usize::from(w) * usize::from(h) * 4];
            region.read_exact_at(&mut data, 0)?;
            Ok(data)
        }
    }

    fn setup_cursor(conn: &RustConnection, root: u32, w: u16, h: u16) -> Result<u32> {
        let font = conn.generate_id()?;
        let cursor = conn.generate_id()?;
        conn.open_font(font, b"cursor")?.check()?;
        conn.create_glyph_cursor(cursor, font, font, 68, 69, 0, 0, 0, 65535, 65535, 65535)?
            .check()?;
        let window = conn.generate_id()?;
        conn.create_window(
            0,
            window,
            root,
            0,
            0,
            w,
            h,
            0,
            x11rb::protocol::xproto::WindowClass::INPUT_OUTPUT,
            0,
            &x11rb::protocol::xproto::CreateWindowAux::new()
                .background_pixel(0x4173a1)
                .cursor(cursor),
        )?
        .check()?;
        conn.map_window(window)?.check()?;
        Ok(cursor)
    }

    fn recolor(
        picture: &mut Picture,
        conn: &RustConnection,
        file: &File,
        cursor: u32,
    ) -> Result<()> {
        let w = picture.size.0;
        conn.warp_pointer(0u32, conn.setup().roots[0].root, 0, 0, 0, 0, 64, 64)?
            .check()?;
        let before = pixels(picture, conn, file, true)?;
        conn.recolor_cursor(cursor, 65535, 0, 0, 0, 65535, 0)?
            .check()?;
        let mut expected = capture(conn, w, picture.size.1)?;
        paint_cursor(conn, &mut expected, w)?;
        assert!(expected != before, "fixture did not recolor the cursor");
        assert!(
            expected == pixels(picture, conn, file, true)?,
            "stale cursor colors"
        );
        Ok(())
    }

    fn check(gpu: bool) -> Result<()> {
        let name = std::env::var("ROMACS_PLAY_TEST_DISPLAY")?;
        let (conn, _) = RustConnection::connect(Some(&name))?;
        let screen = &conn.setup().roots[0];
        let root = screen.root;
        let (w, h) = (screen.width_in_pixels, screen.height_in_pixels);
        let file = tempfile::tempfile()?;
        file.set_len(u64::from(w) * u64::from(h) * 4)?;
        let before = conn.query_tree(root)?.reply()?.children;
        let mut picture = Picture::new(&conn, (w, h), &file, gpu)?;
        assert_eq!(before, conn.query_tree(root)?.reply()?.children);
        assert!(cursor_available(&conn));
        let cursor = setup_cursor(&conn, root, w, h)?;
        let background = capture(&conn, w, h)?;
        assert!(
            background
                .chunks_exact(4)
                .all(|p| p == [0xa1, 0x73, 0x41, 0xff])
        );
        let mut seen = false;
        for (x, y) in [
            (0, 0),
            (w / 2, h / 2),
            (w - 1, 0),
            (0, h - 1),
            (w - 1, h - 1),
        ] {
            conn.warp_pointer(0u32, root, 0, 0, 0, 0, x as i16, y as i16)?
                .check()?;
            let mut expected = background.clone();
            paint_cursor(&conn, &mut expected, w)?;
            seen |= expected != background;
            let actual = pixels(&mut picture, &conn, &file, true)?;
            assert!(
                actual
                    .iter()
                    .zip(&expected)
                    .all(|(a, b)| a.abs_diff(*b) <= 1),
                "cursor mismatch at {x},{y}"
            );
            assert!(
                pixels(&mut picture, &conn, &file, false)? == background,
                "cursor trail"
            );
        }
        assert!(seen, "a visible X cursor is required");
        recolor(&mut picture, &conn, &file, cursor)
    }

    #[test]
    #[ignore = "needs a private X display with MIT-SHM"]
    fn shared_picture_and_cursor() -> Result<()> {
        check(false)
    }

    #[test]
    #[ignore = "needs private Xwayland with DRI3 export"]
    fn gpu_picture_and_cursor() -> Result<()> {
        check(true)
    }
}
