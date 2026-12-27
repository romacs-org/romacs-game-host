//! What a window's client says of it, read from the server.

use anyhow::Result;
use x11rb::errors::ReplyError;
use x11rb::properties::WmSizeHints;
use x11rb::protocol::ErrorKind;
use x11rb::protocol::xproto::{Atom, AtomEnum, ConnectionExt as _, WindowClass};
use x11rb::rust_connection::RustConnection;

use super::windows::Window;

x11rb::atom_manager! {
    pub(super) Atoms: AtomsCookie {
        UTF8_STRING,
        WM_PROTOCOLS,
        WM_STATE,
        WM_TAKE_FOCUS,
        _NET_ACTIVE_WINDOW,
        _NET_SUPPORTED,
        _NET_SUPPORTING_WM_CHECK,
        _NET_WM_NAME,
        _NET_WM_STATE,
        _NET_WM_STATE_FULLSCREEN,
    }
}

/// Window ID as its client describes it now; `None` once it is gone or if
/// it shows nothing.
pub(super) fn read(conn: &RustConnection, names: &Atoms, id: u32) -> Result<Option<Window>> {
    let attributes = conn.get_window_attributes(id)?;
    let geometry = conn.get_geometry(id)?;
    let hints = WmSizeHints::get_normal_hints(conn, id)?;
    let owner = conn.get_property(
        false,
        id,
        AtomEnum::WM_TRANSIENT_FOR,
        AtomEnum::WINDOW,
        0,
        1,
    )?;
    let (Some(attributes), Some(geometry), Some(hints), Some(owner)) = (
        live(attributes.reply())?,
        live(geometry.reply())?,
        live(hints.reply())?,
        live(owner.reply())?,
    ) else {
        return Ok(None);
    };
    if attributes.class == WindowClass::INPUT_ONLY {
        return Ok(None);
    }
    Ok(Some(Window {
        id,
        unmanaged: attributes.override_redirect,
        size: (geometry.width, geometry.height),
        largest: hints.and_then(|hints| hints.max_size),
        owner: owner
            .value32()
            .and_then(|mut owners| owners.next())
            .filter(|id| *id != x11rb::NONE),
        fullscreen: atoms(conn, id, names._NET_WM_STATE)?.contains(&names._NET_WM_STATE_FULLSCREEN),
        asks_focus: atoms(conn, id, names.WM_PROTOCOLS)?.contains(&names.WM_TAKE_FOCUS),
    }))
}

/// The atoms in window ID's property NAME.
pub(super) fn atoms(conn: &RustConnection, id: u32, name: Atom) -> Result<Vec<Atom>> {
    let reply = live(
        conn.get_property(false, id, name, AtomEnum::ATOM, 0, 64)?
            .reply(),
    )?;
    Ok(reply
        .and_then(|reply| Some(reply.value32()?.collect()))
        .unwrap_or_default())
}

/// REPLY's value, or `None` when the window asked about is gone.
pub(super) fn live<T>(reply: Result<T, ReplyError>) -> Result<Option<T>> {
    match reply {
        Ok(value) => Ok(Some(value)),
        Err(ReplyError::X11Error(error)) if is_gone(error.error_kind) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// Whether ERROR is what a request about a closed or hidden window gets.
pub(super) fn is_gone(error: ErrorKind) -> bool {
    matches!(
        error,
        ErrorKind::Window | ErrorKind::Drawable | ErrorKind::Match
    )
}
