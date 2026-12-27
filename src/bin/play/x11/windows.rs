//! Where the game's windows go and which one has the keyboard: pure policy.

/// A window narrower or lower than this is a toolkit's helper, not a
/// picture to show.
const SMALLEST: u16 = 64;

/// A shown top-level window, as its client describes it.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Window {
    pub id: u32,
    /// Its client places it and no window manager may.
    pub unmanaged: bool,
    /// The size its client asked for, whatever it was given.
    pub size: (u16, u16),
    pub largest: Option<(i32, i32)>,
    pub owner: Option<u32>,
    pub fullscreen: bool,
    /// It wants WM_TAKE_FOCUS beside the focus itself, as Wine does.
    pub asks_focus: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Place {
    pub x: i16,
    pub y: i16,
    pub width: u16,
    pub height: u16,
}

impl Window {
    /// Where it goes on SCREEN: a dialog in the middle, the game over it
    /// all, and `None` for one left as its client has it.
    pub(super) fn place(&self, screen: (u16, u16)) -> Option<Place> {
        if self.unmanaged || self.is_helper() {
            return None;
        }
        if self.fullscreen || !self.is_dialog(screen) {
            return Some(Place {
                x: 0,
                y: 0,
                width: screen.0,
                height: screen.1,
            });
        }
        let (width, height) = (self.size.0.min(screen.0), self.size.1.min(screen.1));
        let middle = |outer: u16, inner: u16| ((outer - inner) / 2).min(i16::MAX as u16) as i16;
        Some(Place {
            x: middle(screen.0, width),
            y: middle(screen.1, height),
            width,
            height,
        })
    }

    /// Whether it may have the keyboard. An unmanaged one is a menu or a
    /// tooltip unless it covers SCREEN.
    fn takes_keyboard(&self, screen: (u16, u16)) -> bool {
        if self.unmanaged {
            self.size.0 >= screen.0 && self.size.1 >= screen.1
        } else {
            !self.is_helper()
        }
    }

    fn is_helper(&self) -> bool {
        self.size.0 < SMALLEST || self.size.1 < SMALLEST
    }

    /// Owned by another window, or unable to fill SCREEN.
    fn is_dialog(&self, screen: (u16, u16)) -> bool {
        self.owner.is_some()
            || self.largest.is_some_and(|(width, height)| {
                width < i32::from(screen.0) || height < i32::from(screen.1)
            })
    }
}

/// The window of STACK, bottom first, that should have the keyboard.
pub(super) fn target(stack: &[Window], screen: (u16, u16)) -> Option<&Window> {
    stack
        .iter()
        .rev()
        .find(|window| window.takes_keyboard(screen))
}

/// STACK with window ID on top, but under the windows it owns.
pub(super) fn raised(stack: Vec<Window>, id: u32) -> Vec<Window> {
    let height = |window: &Window| match window {
        _ if window.id == id => 1,
        _ if window.owner == Some(id) => 2,
        _ => 0,
    };
    let mut stack = stack;
    stack.sort_by_key(height);
    stack
}

/// STACK without window ID.
pub(super) fn without(stack: Vec<Window>, id: u32) -> Vec<Window> {
    stack.into_iter().filter(|window| window.id != id).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: (u16, u16) = (1280, 720);
    const FULL: Place = Place {
        x: 0,
        y: 0,
        width: 1280,
        height: 720,
    };

    fn window(id: u32, size: (u16, u16)) -> Window {
        Window {
            id,
            unmanaged: false,
            size,
            largest: None,
            owner: None,
            fullscreen: false,
            asks_focus: false,
        }
    }

    #[test]
    fn the_game_fills_the_screen_whatever_size_it_asks_for() {
        assert_eq!(window(1, (800, 600)).place(SCREEN), Some(FULL));
        let fixed = |size: (u16, u16)| Window {
            largest: Some((size.0.into(), size.1.into())),
            ..window(1, size)
        };
        assert_eq!(fixed((1920, 1080)).place(SCREEN), Some(FULL));
        assert_eq!(
            Window {
                fullscreen: true,
                ..fixed((800, 600))
            }
            .place(SCREEN),
            Some(FULL)
        );
    }

    #[test]
    fn dialogs_are_centred_and_helpers_and_unmanaged_windows_left_alone() {
        let dialog = Window {
            owner: Some(1),
            ..window(2, (400, 2000))
        };
        assert_eq!(
            dialog.place(SCREEN),
            Some(Place {
                x: 440,
                y: 0,
                width: 400,
                height: 720
            })
        );
        assert_eq!(window(3, (1, 1)).place(SCREEN), None);
        assert_eq!(
            Window {
                unmanaged: true,
                ..window(4, SCREEN)
            }
            .place(SCREEN),
            None
        );
    }

    #[test]
    fn the_keyboard_goes_to_the_top_window_that_is_no_helper_or_menu() {
        let menu = Window {
            unmanaged: true,
            ..window(3, (200, 300))
        };
        let cover = Window {
            unmanaged: true,
            ..window(4, SCREEN)
        };
        let stack = [window(1, SCREEN), window(2, (10, 10)), menu];
        assert_eq!(target(&stack, SCREEN).map(|w| w.id), Some(1));
        assert_eq!(target(&[cover], SCREEN).map(|w| w.id), Some(4));
        assert_eq!(target(&stack[1..], SCREEN), None);
    }

    #[test]
    fn a_raised_window_stays_under_its_own_dialogs() {
        let dialog = Window {
            owner: Some(1),
            ..window(2, (400, 300))
        };
        let stack = vec![window(1, SCREEN), dialog, window(3, SCREEN)];
        let ids = |stack: Vec<Window>| stack.iter().map(|w| w.id).collect::<Vec<_>>();
        assert_eq!(ids(raised(stack.clone(), 1)), [3, 1, 2]);
        assert_eq!(ids(raised(stack, 3)), [1, 2, 3]);
    }
}
