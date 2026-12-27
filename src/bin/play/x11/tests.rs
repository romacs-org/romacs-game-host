//! A made-up game against a real, private X server. It must be one of its
//! own, never a desktop's: name it in ROMACS_PLAY_TEST_DISPLAY and run
//! `cargo test --bin romacs-game-play -- --ignored --test-threads=1`.

use std::time::{Duration, Instant};

use serde_json::{Value, json};
use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{
    AtomEnum, ChangeGCAux, ClientMessageEvent, ConfigureWindowAux, ConnectionExt as _, CreateGCAux,
    CreateWindowAux, EventMask, InputFocus, PropMode, Rectangle, WindowClass,
};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

use super::input::Step;
use super::{X11, capture, request};

const SIZE: (u16, u16) = (1280, 720);

fn connect() -> RustConnection {
    let display = std::env::var("ROMACS_PLAY_TEST_DISPLAY").expect("a private test display");
    RustConnection::connect(Some(&display)).unwrap().0
}

/// The first value READY gives; the server answers in its own time.
fn until<T>(what: &str, mut ready: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(value) = ready() {
            return value;
        }
        assert!(Instant::now() < deadline, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// The manager, once the server has dropped the last test's.
fn manager() -> X11 {
    until("the display to be free", || {
        X11::new(connect(), SIZE.0, SIZE.1).ok()
    })
}

/// The game's side of the display.
struct Game(RustConnection);

impl Game {
    fn root(&self) -> u32 {
        self.0.setup().roots[0].root
    }

    fn atom(&self, name: &str) -> u32 {
        self.0
            .intern_atom(false, name.as_bytes())
            .unwrap()
            .reply()
            .unwrap()
            .atom
    }

    /// A window of SIZE, not shown yet.
    fn window(&self, (width, height): (u16, u16), aux: CreateWindowAux) -> u32 {
        let id = self.0.generate_id().unwrap();
        let events = EventMask::KEY_PRESS
            | EventMask::KEY_RELEASE
            | EventMask::BUTTON_PRESS
            | EventMask::BUTTON_RELEASE
            | EventMask::POINTER_MOTION
            | EventMask::FOCUS_CHANGE;
        let aux = aux.event_mask(events).background_pixel(0x0011_2233);
        self.0
            .create_window(
                0,
                id,
                self.root(),
                30,
                40,
                width,
                height,
                0,
                WindowClass::INPUT_OUTPUT,
                0,
                &aux,
            )
            .unwrap();
        id
    }

    fn show(&self, id: u32) {
        self.0.map_window(id).unwrap().check().unwrap();
    }

    fn focus(&self) -> u32 {
        self.0.get_input_focus().unwrap().reply().unwrap().focus
    }

    /// Leave the focus with whatever the pointer is over, as a new server does.
    fn unfocus(&self) {
        let anywhere: u32 = InputFocus::POINTER_ROOT.into();
        self.0
            .set_input_focus(InputFocus::NONE, anywhere, x11rb::CURRENT_TIME)
            .unwrap()
            .check()
            .unwrap();
    }

    fn place(&self, id: u32) -> (i16, i16, u16, u16) {
        let place = self.0.get_geometry(id).unwrap().reply().unwrap();
        (place.x, place.y, place.width, place.height)
    }

    fn property(&self, id: u32, name: &str) -> Vec<u32> {
        let name = self.atom(name);
        let reply = self
            .0
            .get_property(false, id, name, AtomEnum::ANY, 0, 64)
            .unwrap()
            .reply()
            .unwrap();
        reply.value32().map(Iterator::collect).unwrap_or_default()
    }

    fn set(&self, id: u32, name: &str, kind: AtomEnum, value: u32) {
        let name = self.atom(name);
        self.0
            .change_property32(PropMode::REPLACE, id, name, kind, &[value])
            .unwrap()
            .check()
            .unwrap();
    }

    /// Ask the window manager, as a client does.
    fn ask(&self, id: u32, kind: &str, data: [u32; 5]) {
        let message = ClientMessageEvent::new(32, id, self.atom(kind), data);
        let mask = EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY;
        self.0
            .send_event(false, self.root(), mask, message)
            .unwrap()
            .check()
            .unwrap();
    }

    fn until_focused(&self, x11: &mut X11, id: u32) {
        until("the focus", || {
            x11.tick().unwrap();
            (self.focus() == id).then_some(())
        });
    }

    /// The input window ID heard so far, by name and code, all real.
    fn heard(&self, id: u32) -> Vec<(&'static str, u8, i16, i16)> {
        self.0.get_input_focus().unwrap().reply().unwrap();
        std::iter::from_fn(|| self.0.poll_for_event().unwrap())
            .filter_map(|event| {
                assert!(!event.sent_event() || matches!(event, Event::ClientMessage(_)));
                Some(match event {
                    Event::KeyPress(e) if e.event == id => ("key down", e.detail, 0, 0),
                    Event::KeyRelease(e) if e.event == id => ("key up", e.detail, 0, 0),
                    Event::ButtonPress(e) if e.event == id => {
                        ("down", e.detail, e.event_x, e.event_y)
                    }
                    Event::ButtonRelease(e) if e.event == id => {
                        ("up", e.detail, e.event_x, e.event_y)
                    }
                    Event::MotionNotify(e) if e.event == id => ("move", 0, e.event_x, e.event_y),
                    _ => return None,
                })
            })
            .collect()
    }
}

fn send(x11: &mut X11, events: &[Value]) {
    for event in events {
        x11.input(event).unwrap();
    }
    x11.tick().unwrap();
}

#[test]
#[ignore = "needs a private display"]
fn a_window_shown_before_the_manager_is_placed_focused_and_played() {
    let game = Game(connect());
    let id = game.window((800, 600), CreateWindowAux::new());
    // As Proton's was found: visible, no _NET_WM_STATE, focus on the pointer.
    until("the window to show unmanaged", || {
        game.show(id);
        let shown = game
            .0
            .get_window_attributes(id)
            .unwrap()
            .reply()
            .unwrap()
            .map_state;
        (shown == x11rb::protocol::xproto::MapState::VIEWABLE).then_some(())
    });
    game.unfocus();

    let mut x11 = manager();
    game.until_focused(&mut x11, id);
    assert_eq!(game.place(id), (0, 0, 1280, 720));
    assert!(game.property(id, "_NET_WM_STATE").is_empty());
    game.unfocus();
    game.until_focused(&mut x11, id);

    send(&mut x11, &[json!({"type":"motion","u":0.1,"v":0.1})]);
    game.heard(id);
    send(
        &mut x11,
        &[
            json!({"type":"motion","u":0.25,"v":0.5}),
            json!({"type":"key","code":"KeyA","pressed":true}),
            json!({"type":"key","code":"KeyA","pressed":true}),
            json!({"type":"button","button":5,"pressed":true}),
            json!({"type":"wheel","dx":0.0,"dy":1.0}),
            json!({"type":"reset"}),
            json!({"type":"reset"}),
        ],
    );
    assert_eq!(
        game.heard(id),
        [
            ("move", 0, 320, 360),
            ("key down", 38, 0, 0),
            ("down", 9, 320, 360),
            ("down", 4, 320, 360),
            ("up", 4, 320, 360),
            ("key up", 38, 0, 0),
            ("up", 9, 320, 360),
        ]
    );
}

#[test]
fn only_relative_motion_leaves_out_the_root() {
    use x11rb::protocol::xproto::MOTION_NOTIFY_EVENT;
    assert_eq!(
        request(Step::Move(320, 360), 77),
        (MOTION_NOTIFY_EVENT, 0, 77, 320, 360)
    );
    assert_eq!(
        request(Step::MoveBy(-3, 2), 77),
        (MOTION_NOTIFY_EVENT, 1, 0, -3, 2)
    );
}

#[test]
#[ignore = "needs a private display"]
fn relative_motion_starts_at_the_pointer_and_stops_at_the_edge() {
    let (game, mut x11) = (Game(connect()), manager());
    let id = game.window(SIZE, CreateWindowAux::new());
    game.show(id);
    game.until_focused(&mut x11, id);
    send(&mut x11, &[json!({"type":"motion","u":0.1,"v":0.1})]);
    game.heard(id);

    let by = |dx: f64, dy: f64| json!({"type":"relative","dx":dx,"dy":dy});
    let mut moved = |event: Value| {
        send(&mut x11, &[event]);
        game.heard(id)
    };
    let at = |x, y| [("move", 0, x, y)];
    assert_eq!(
        moved(json!({"type":"motion","u":0.25,"v":0.5})),
        at(320, 360)
    );
    assert_eq!(moved(by(-3.5, 2.25)), at(317, 362));
    assert_eq!(moved(by(-3.5, 2.25)), at(313, 364));
    assert_eq!(moved(by(0.0, 0.25)), []);
    assert_eq!(moved(json!({"type":"reset"})), []);
    assert_eq!(moved(by(0.0, 0.25)), []);
    assert_eq!(moved(by(100.0, -50.25)), at(413, 314));
    assert_eq!(moved(by(1e300, -1e300)), at(1279, 0));
    assert_eq!(
        moved(json!({"type":"motion","u":0.25,"v":0.5})),
        at(320, 360)
    );
}

#[test]
#[ignore = "needs a private display"]
fn helpers_never_take_the_focus_and_a_closed_dialog_gives_it_back() {
    let (game, mut x11) = (Game(connect()), manager());
    let main = game.window((1920, 1080), CreateWindowAux::new());
    let take_focus = game.atom("WM_TAKE_FOCUS");
    game.set(main, "WM_PROTOCOLS", AtomEnum::ATOM, take_focus);
    game.show(main);
    game.until_focused(&mut x11, main);
    assert_eq!(game.place(main), (0, 0, 1280, 720));
    assert_eq!(game.property(main, "WM_STATE"), [1, 0]);
    assert_eq!(game.property(game.root(), "_NET_ACTIVE_WINDOW"), [main]);
    let time = until("WM_TAKE_FOCUS", || {
        match game.0.poll_for_event().unwrap()? {
            Event::ClientMessage(event) if event.data.as_data32()[0] == take_focus => {
                Some(event.data.as_data32()[1])
            }
            _ => None,
        }
    });
    assert_ne!(time, x11rb::CURRENT_TIME);

    let helper = game.window((1, 1), CreateWindowAux::new());
    let menu = game.window((200, 300), CreateWindowAux::new().override_redirect(1));
    let dialog = game.window((400, 200), CreateWindowAux::new());
    game.set(dialog, "WM_TRANSIENT_FOR", AtomEnum::WINDOW, main);
    game.show(helper);
    game.show(menu);
    game.show(dialog);
    game.until_focused(&mut x11, dialog);
    assert_eq!(game.place(helper), (30, 40, 1, 1));
    assert_eq!(game.place(menu), (30, 40, 200, 300));
    assert_eq!(game.place(dialog), (440, 260, 400, 200));
    game.0.destroy_window(dialog).unwrap().check().unwrap();
    game.until_focused(&mut x11, main);
}

#[test]
#[ignore = "needs a private display"]
fn requests_for_size_and_fullscreen_are_answered() {
    let (game, mut x11) = (Game(connect()), manager());
    let id = game.window((1, 1), CreateWindowAux::new());
    game.show(id);
    x11.tick().unwrap();
    assert_ne!(game.focus(), id);
    let larger = ConfigureWindowAux::new().width(1024).height(768);
    game.0
        .configure_window(id, &larger)
        .unwrap()
        .check()
        .unwrap();
    game.until_focused(&mut x11, id);
    assert_eq!(game.place(id), (0, 0, 1280, 720));

    let fullscreen = game.atom("_NET_WM_STATE_FULLSCREEN");
    for (action, expected) in [
        (1, vec![fullscreen]),
        (2, vec![]),
        (2, vec![fullscreen]),
        (0, vec![]),
    ] {
        game.ask(id, "_NET_WM_STATE", [action, fullscreen, 0, 1, 0]);
        until("the state", || {
            x11.tick().unwrap();
            (game.property(id, "_NET_WM_STATE") == expected).then_some(())
        });
    }
    let cover = game.window(SIZE, CreateWindowAux::new().override_redirect(1));
    game.show(cover);
    game.until_focused(&mut x11, cover);
}

#[test]
#[ignore = "needs a private display"]
fn the_picture_is_opaque_bgra_and_a_second_manager_is_refused() {
    let (game, mut x11) = (Game(connect()), manager());
    assert!(X11::new(connect(), SIZE.0, SIZE.1).is_err());
    let id = game.window(SIZE, CreateWindowAux::new());
    game.show(id);
    game.until_focused(&mut x11, id);
    let gc = game.0.generate_id().unwrap();
    game.0.create_gc(gc, id, &CreateGCAux::new()).unwrap();
    game.0
        .change_gc(gc, &ChangeGCAux::new().foreground(0x00aa_bbcc))
        .unwrap();
    let corner = Rectangle {
        x: 1279,
        y: 719,
        width: 1,
        height: 1,
    };
    game.0
        .poly_fill_rectangle(id, gc, &[corner])
        .unwrap()
        .check()
        .unwrap();

    let picture = capture(&connect(), SIZE.0, SIZE.1).unwrap();
    let (last, rest) = picture.as_chunks::<4>().0.split_last().unwrap();
    assert_eq!(rest.len() + 1, 1280 * 720);
    assert_eq!(*last, [0xcc, 0xbb, 0xaa, 0xff]);
    assert!(rest.iter().all(|pixel| *pixel == [0x33, 0x22, 0x11, 0xff]));
    assert!(capture(&connect(), SIZE.0 + 1, SIZE.1).is_err());
}
