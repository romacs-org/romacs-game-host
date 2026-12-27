//! The window manager of the game's display. Nothing else runs there, and
//! Wine and SDL wait on one to show, size and focus their windows.

use anyhow::{Context, Result, bail};
use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{
    Atom, AtomEnum, CONFIGURE_NOTIFY_EVENT, ChangeWindowAttributesAux, ClientMessageEvent,
    ConfigWindow, ConfigureNotifyEvent, ConfigureRequestEvent, ConfigureWindowAux,
    ConnectionExt as _, CreateWindowAux, EventMask, InputFocus, MapState, PropMode, StackMode,
    WindowClass,
};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

use super::client::{Atoms, atoms, is_gone, live, read};
use super::windows::{Place, Window, raised, target, without};

/// WM_STATE's values.
const WITHDRAWN: u32 = 0;
const NORMAL: u32 = 1;

pub(super) struct Desktop {
    root: u32,
    screen: (u16, u16),
    atoms: Atoms,
    /// The manager's own window: names it, and its property changes tell
    /// the server's time.
    own: u32,
    /// The windows shown, bottom first.
    stack: Vec<Window>,
    /// The window last given the keyboard.
    focused: Option<u32>,
}

impl Desktop {
    /// Manage CONN's screen, with the windows it already shows.
    pub(super) fn new(conn: &RustConnection, screen: (u16, u16)) -> Result<Self> {
        let root = conn.setup().roots[0].root;
        let mask = EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY;
        conn.change_window_attributes(root, &ChangeWindowAttributesAux::new().event_mask(mask))?
            .check()
            .context("the display already has a window manager")?;
        let atoms = Atoms::new(conn)?.reply()?;
        let own = announce(conn, root, &atoms)?;
        let mut desktop = Self {
            root,
            screen,
            atoms,
            own,
            stack: Vec::new(),
            focused: None,
        };
        for id in conn.query_tree(root)?.reply()?.children {
            let shown = live(conn.get_window_attributes(id)?.reply())?
                .is_some_and(|window| window.map_state == MapState::VIEWABLE);
            if shown {
                desktop.show(conn, id)?;
            }
        }
        conn.flush()?;
        Ok(desktop)
    }

    pub(super) fn root(&self) -> u32 {
        self.root
    }

    pub(super) fn handle(&mut self, conn: &RustConnection, event: Event) -> Result<()> {
        match event {
            Event::MapRequest(event) => {
                self.show(conn, event.window)?;
                conn.map_window(event.window)?;
            }
            Event::MapNotify(event) if event.override_redirect => self.show(conn, event.window)?,
            Event::UnmapNotify(event) => self.hide(conn, event.window)?,
            Event::DestroyNotify(event) => self.forget(event.window),
            Event::ReparentNotify(event) if event.parent != self.root => self.forget(event.window),
            Event::ConfigureRequest(event) => self.resize(conn, &event)?,
            Event::ConfigureNotify(event) => self.resized(&event),
            Event::ClientMessage(event) => self.message(conn, &event)?,
            Event::PropertyNotify(event) if event.window == self.own => {
                self.give_focus(conn, event.time)?;
            }
            // A window can go away before what it asked for is done.
            Event::Error(error) if is_gone(error.error_kind) => {}
            Event::Error(error) => bail!("the display refused a request: {error:?}"),
            _ => {}
        }
        Ok(())
    }

    /// Ask for the focus where it belongs, if it is elsewhere: on a new
    /// target, or on nothing once its window is gone. A window the game
    /// itself focused keeps it.
    pub(super) fn keep_focus(&mut self, conn: &RustConnection) -> Result<()> {
        let wanted = target(&self.stack, self.screen).map(|window| window.id);
        let current = conn.get_input_focus()?.reply()?.focus;
        let nowhere = [
            InputFocus::NONE.into(),
            InputFocus::POINTER_ROOT.into(),
            self.root,
        ];
        let lost = wanted.is_some() && nowhere.contains(&current);
        if wanted == self.focused && !lost {
            return Ok(());
        }
        self.focused = wanted;
        let active = [wanted.unwrap_or(x11rb::NONE)];
        conn.change_property32(
            PropMode::REPLACE,
            self.root,
            self.atoms._NET_ACTIVE_WINDOW,
            AtomEnum::WINDOW,
            &active,
        )?;
        // WM_TAKE_FOCUS needs the server's time: `give_focus` hears it.
        conn.change_property32(
            PropMode::REPLACE,
            self.own,
            self.atoms._NET_ACTIVE_WINDOW,
            AtomEnum::WINDOW,
            &active,
        )?;
        Ok(())
    }

    fn give_focus(&self, conn: &RustConnection, time: u32) -> Result<()> {
        let Some(window) = self
            .stack
            .iter()
            .find(|window| Some(window.id) == self.focused)
        else {
            return Ok(());
        };
        conn.set_input_focus(InputFocus::PARENT, window.id, time)?;
        if window.asks_focus {
            let data = [self.atoms.WM_TAKE_FOCUS, time, 0, 0, 0];
            let message = ClientMessageEvent::new(32, window.id, self.atoms.WM_PROTOCOLS, data);
            conn.send_event(false, window.id, EventMask::NO_EVENT, message)?;
        }
        Ok(())
    }

    /// Put window ID in its place, on top.
    fn show(&mut self, conn: &RustConnection, id: u32) -> Result<()> {
        let Some(window) = read(conn, &self.atoms, id)? else {
            return Ok(());
        };
        if !window.unmanaged {
            set_state(conn, &self.atoms, id, NORMAL)?;
            arrange(conn, &window, self.screen)?;
        }
        self.stack = without(std::mem::take(&mut self.stack), id);
        self.stack.push(window);
        self.raise(conn, id)
    }

    fn raise(&mut self, conn: &RustConnection, id: u32) -> Result<()> {
        self.stack = raised(std::mem::take(&mut self.stack), id);
        let above = ConfigureWindowAux::new().stack_mode(StackMode::ABOVE);
        let moved = |window: &&Window| window.id == id || window.owner == Some(id);
        for window in self
            .stack
            .iter()
            .filter(moved)
            .filter(|window| !window.unmanaged)
        {
            conn.configure_window(window.id, &above)?;
        }
        Ok(())
    }

    /// Window ID was unmapped, so by the ICCCM it is withdrawn.
    fn hide(&mut self, conn: &RustConnection, id: u32) -> Result<()> {
        if self
            .stack
            .iter()
            .any(|window| window.id == id && !window.unmanaged)
        {
            set_state(conn, &self.atoms, id, WITHDRAWN)?;
            conn.delete_property(id, self.atoms._NET_WM_STATE)?;
        }
        self.forget(id);
        Ok(())
    }

    fn forget(&mut self, id: u32) {
        self.stack = without(std::mem::take(&mut self.stack), id);
    }

    /// A window asked for another size or place. One not shown yet gets
    /// it; a shown one is placed again by what it now asks.
    fn resize(&mut self, conn: &RustConnection, event: &ConfigureRequestEvent) -> Result<()> {
        let shown = self
            .stack
            .iter_mut()
            .find(|window| window.id == event.window);
        let place = match (shown, read(conn, &self.atoms, event.window)?) {
            (Some(shown), Some(now)) => {
                let asked = |field, new, old| {
                    if event.value_mask.contains(field) {
                        new
                    } else {
                        old
                    }
                };
                let size = (
                    asked(ConfigWindow::WIDTH, event.width, shown.size.0),
                    asked(ConfigWindow::HEIGHT, event.height, shown.size.1),
                );
                *shown = Window { size, ..now };
                arrange(conn, shown, self.screen)?
            }
            _ => None,
        };
        if place.is_none() {
            conn.configure_window(
                event.window,
                &ConfigureWindowAux::from_configure_request(event),
            )?;
        }
        Ok(())
    }

    /// An unmanaged window took another size by itself.
    fn resized(&mut self, event: &ConfigureNotifyEvent) {
        let unmanaged = self
            .stack
            .iter_mut()
            .find(|w| w.id == event.window && w.unmanaged);
        if let Some(window) = unmanaged {
            window.size = (event.width, event.height);
        }
    }

    fn message(&mut self, conn: &RustConnection, event: &ClientMessageEvent) -> Result<()> {
        let id = event.window;
        let Some(window) = self.stack.iter_mut().find(|w| w.id == id && !w.unmanaged) else {
            return Ok(());
        };
        if event.type_ == self.atoms._NET_ACTIVE_WINDOW {
            return self.raise(conn, id);
        }
        if event.type_ != self.atoms._NET_WM_STATE || event.format != 32 {
            return Ok(());
        }
        let [action, first, second, ..] = event.data.as_data32();
        let held = atoms(conn, id, self.atoms._NET_WM_STATE)?;
        let states = changed(held, action, [first, second]);
        window.fullscreen = states.contains(&self.atoms._NET_WM_STATE_FULLSCREEN);
        conn.change_property32(
            PropMode::REPLACE,
            id,
            self.atoms._NET_WM_STATE,
            AtomEnum::ATOM,
            &states,
        )?;
        arrange(conn, window, self.screen)?;
        Ok(())
    }
}

/// STATES after a _NET_WM_STATE request: ACTION 0 removes NAMED, 1 adds
/// and 2 toggles them.
fn changed(states: Vec<Atom>, action: u32, named: [Atom; 2]) -> Vec<Atom> {
    named
        .into_iter()
        .filter(|name| *name != x11rb::NONE)
        .fold(states, |mut states, name| {
            let had = states.contains(&name);
            states.retain(|state| *state != name);
            if action == 1 || action == 2 && !had {
                states.push(name);
            }
            states
        })
}

/// Say on ROOT that a window manager runs, and what it can do. Its window.
fn announce(conn: &RustConnection, root: u32, atoms: &Atoms) -> Result<u32> {
    let own = conn.generate_id()?;
    let aux = CreateWindowAux::new()
        .override_redirect(1)
        .event_mask(EventMask::PROPERTY_CHANGE);
    conn.create_window(
        0,
        own,
        root,
        -1,
        -1,
        1,
        1,
        0,
        WindowClass::INPUT_ONLY,
        0,
        &aux,
    )?;
    conn.change_property8(
        PropMode::REPLACE,
        own,
        atoms._NET_WM_NAME,
        atoms.UTF8_STRING,
        b"romacs-game-play",
    )?;
    for window in [own, root] {
        conn.change_property32(
            PropMode::REPLACE,
            window,
            atoms._NET_SUPPORTING_WM_CHECK,
            AtomEnum::WINDOW,
            &[own],
        )?;
    }
    let supported = [
        atoms._NET_ACTIVE_WINDOW,
        atoms._NET_SUPPORTING_WM_CHECK,
        atoms._NET_WM_NAME,
        atoms._NET_WM_STATE,
        atoms._NET_WM_STATE_FULLSCREEN,
    ];
    conn.change_property32(
        PropMode::REPLACE,
        root,
        atoms._NET_SUPPORTED,
        AtomEnum::ATOM,
        &supported,
    )?;
    Ok(own)
}

/// Give WINDOW its place on SCREEN and tell it so, even where nothing
/// changed, as the ICCCM wants.
fn arrange(conn: &RustConnection, window: &Window, screen: (u16, u16)) -> Result<Option<Place>> {
    let Some(place) = window.place(screen) else {
        return Ok(None);
    };
    let Place {
        x,
        y,
        width,
        height,
    } = place;
    let aux = ConfigureWindowAux::new()
        .x(i32::from(x))
        .y(i32::from(y))
        .width(u32::from(width))
        .height(u32::from(height))
        .border_width(0);
    conn.configure_window(window.id, &aux)?;
    let told = ConfigureNotifyEvent {
        response_type: CONFIGURE_NOTIFY_EVENT,
        sequence: 0,
        event: window.id,
        window: window.id,
        above_sibling: x11rb::NONE,
        x,
        y,
        width,
        height,
        border_width: 0,
        override_redirect: false,
    };
    conn.send_event(false, window.id, EventMask::STRUCTURE_NOTIFY, told)?;
    Ok(Some(place))
}

fn set_state(conn: &RustConnection, atoms: &Atoms, id: u32, state: u32) -> Result<()> {
    let value = [state, x11rb::NONE];
    conn.change_property32(
        PropMode::REPLACE,
        id,
        atoms.WM_STATE,
        atoms.WM_STATE,
        &value,
    )?;
    Ok(())
}
