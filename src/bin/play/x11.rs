//! The game's private X display: its window placed and focused, the
//! parent's input sent in, and its picture read out.

mod capture;
mod client;
mod desktop;
mod export;
mod input;
mod keys;
mod picture;
#[cfg(test)]
mod tests;
mod windows;

use anyhow::{Context, Result};
use serde_json::Value;
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{
    BUTTON_PRESS_EVENT, BUTTON_RELEASE_EVENT, KEY_PRESS_EVENT, KEY_RELEASE_EVENT,
    MOTION_NOTIFY_EVENT,
};
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;

pub(super) use capture::{capture, cursor_available, paint_cursor};
use desktop::Desktop;
use input::{Held, Step, Switch};
pub(super) use picture::Picture;

/// The display's only window manager, and its keyboard and pointer.
pub(super) struct X11 {
    conn: RustConnection,
    size: (u16, u16),
    desktop: Desktop,
    held: Held,
}

impl X11 {
    /// Take over the WIDTH by HEIGHT display of CONN. Fails where another
    /// window manager runs, so never takes a user's desktop.
    pub(super) fn new(conn: RustConnection, width: u16, height: u16) -> Result<Self> {
        conn.xtest_get_version(2, 2)?
            .reply()
            .context("the display has no XTEST")?;
        let size = (width, height);
        let desktop = Desktop::new(&conn, size)?;
        Ok(Self {
            conn,
            size,
            desktop,
            held: Held::default(),
        })
    }

    /// Answer what the display's windows did since the last tick, and keep
    /// the game focused. Call it often: a window waits on it to be shown.
    pub(super) fn tick(&mut self) -> Result<()> {
        while let Some(event) = self.conn.poll_for_event()? {
            self.desktop.handle(&self.conn, event)?;
        }
        self.desktop.keep_focus(&self.conn)?;
        Ok(self.conn.flush()?)
    }

    /// Send the game a key, motion, relative, button, wheel or reset EVENT.
    /// One it cannot read is an error and changes nothing.
    pub(super) fn input(&mut self, event: &Value) -> Result<()> {
        let (held, steps) = self.held.clone().step(event, self.size)?;
        self.held = held;
        for step in steps {
            fake(&self.conn, self.desktop.root(), step)?;
        }
        Ok(self.conn.flush()?)
    }
}

fn fake(conn: &RustConnection, root: u32, step: Step) -> Result<()> {
    let (kind, detail, root, x, y) = request(step, root);
    conn.xtest_fake_input(kind, detail, x11rb::CURRENT_TIME, root, x, y, 0)?;
    Ok(())
}

/// STEP as the kind, detail, root and place of an XTEST request on ROOT.
fn request(step: Step, root: u32) -> (u8, u8, u32, i16, i16) {
    match step {
        Step::Press(Switch::Key(key)) => (KEY_PRESS_EVENT, key, root, 0, 0),
        Step::Release(Switch::Key(key)) => (KEY_RELEASE_EVENT, key, root, 0, 0),
        Step::Press(Switch::Button(button)) => (BUTTON_PRESS_EVENT, button, root, 0, 0),
        Step::Release(Switch::Button(button)) => (BUTTON_RELEASE_EVENT, button, root, 0, 0),
        Step::Move(x, y) => (MOTION_NOTIFY_EVENT, 0, root, x, y),
        // Detail 1 is relative.
        Step::MoveBy(dx, dy) => (MOTION_NOTIFY_EVENT, 1, x11rb::NONE, dx, dy),
    }
}
