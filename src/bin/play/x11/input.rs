//! The parent's input events as XTEST steps: pure state transitions.

use std::collections::BTreeSet;

use anyhow::{Context, Result, bail};
use serde_json::Value;

use super::keys::keycode;

/// The most clicks one wheel event may turn on an axis.
const MAX_WHEEL_CLICKS: f64 = 20.0;

/// A key or button, by its X code.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Switch {
    Key(u8),
    Button(u8),
}

/// One XTEST request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Step {
    Press(Switch),
    Release(Switch),
    Move(i16, i16),
}

/// What the game holds: switches down, and wheel turns short of a click.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Held {
    switches: BTreeSet<Switch>,
    wheel: [f64; 2],
}

impl Held {
    /// HELD after EVENT over a picture of SIZE, and the steps that take the
    /// game there. A key X has no code for does nothing.
    pub(super) fn step(self, event: &Value, size: (u16, u16)) -> Result<(Self, Vec<Step>)> {
        match event["type"]
            .as_str()
            .context("input event without a type")?
        {
            "key" => {
                let key = keycode(event["code"].as_str().context("key without a code")?);
                let pressed = pressed(event)?;
                Ok(match key {
                    Some(key) => self.switch(Switch::Key(key), pressed),
                    None => (self, Vec::new()),
                })
            }
            "button" => {
                let button = button(&event["button"])?;
                Ok(self.switch(Switch::Button(button), pressed(event)?))
            }
            "motion" => {
                let x = pixel(number(event, "u")?, size.0);
                let y = pixel(number(event, "v")?, size.1);
                Ok((self, vec![Step::Move(x, y)]))
            }
            "wheel" => Ok(self.turn([number(event, "dx")?, number(event, "dy")?])),
            "reset" => Ok(self.reset()),
            other => bail!("unknown input event {other:?}"),
        }
    }

    fn switch(mut self, switch: Switch, pressed: bool) -> (Self, Vec<Step>) {
        let (changed, step) = if pressed {
            (self.switches.insert(switch), Step::Press(switch))
        } else {
            (self.switches.remove(&switch), Step::Release(switch))
        };
        (self, if changed { vec![step] } else { Vec::new() })
    }

    /// Lines turned, positive left and up, as whole clicks; the rest waits.
    fn turn(self, lines: [f64; 2]) -> (Self, Vec<Step>) {
        let [(dx, across), (dy, along)] = [0, 1].map(|axis| clicks(self.wheel[axis] + lines[axis]));
        let steps = [(across, 6, 7), (along, 4, 5)]
            .into_iter()
            .flat_map(|(count, positive, negative)| {
                let wheel = Switch::Button(if count > 0 { positive } else { negative });
                [Step::Press(wheel), Step::Release(wheel)].repeat(count.unsigned_abs().into())
            })
            .collect();
        (
            Self {
                wheel: [dx, dy],
                ..self
            },
            steps,
        )
    }

    fn reset(self) -> (Self, Vec<Step>) {
        (
            Self::default(),
            self.switches.into_iter().map(Step::Release).collect(),
        )
    }
}

/// TURNED as whole clicks, and the fraction left.
fn clicks(turned: f64) -> (f64, i8) {
    let whole = turned.trunc().clamp(-MAX_WHEEL_CLICKS, MAX_WHEEL_CLICKS);
    (turned.fract(), whole as i8)
}

/// The pixel at FRACTION of LENGTH, inside the picture.
fn pixel(fraction: f64, length: u16) -> i16 {
    let last = f64::from(length.saturating_sub(1).min(i16::MAX as u16));
    (fraction * f64::from(length)).floor().clamp(0.0, last) as i16
}

/// The X button of a Romacs one; X numbers the wheel 4 to 7, so back and
/// forward come after it.
fn button(value: &Value) -> Result<u8> {
    Ok(match value.as_u64() {
        Some(1) => 1,
        Some(2) => 2,
        Some(3) => 3,
        Some(4) => 8,
        Some(5) => 9,
        _ => bail!("button must be 1 to 5, not {value}"),
    })
}

fn pressed(event: &Value) -> Result<bool> {
    event["pressed"]
        .as_bool()
        .context("input event without pressed")
}

fn number(event: &Value, name: &str) -> Result<f64> {
    event[name]
        .as_f64()
        .filter(|number| number.is_finite())
        .with_context(|| format!("input event without a number {name}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Every step EVENTS make, and what is held after them.
    fn run(events: &[Value]) -> (Held, Vec<Step>) {
        events
            .iter()
            .fold((Held::default(), Vec::new()), |(held, mut all), event| {
                let (held, steps) = held.step(event, (1280, 720)).unwrap();
                all.extend(steps);
                (held, all)
            })
    }

    #[test]
    fn edges_repeat_nothing_and_reset_releases_everything_held() {
        let key = |code, pressed| json!({"type":"key","code":code,"pressed":pressed});
        let button = |button, pressed| json!({"type":"button","button":button,"pressed":pressed});
        let (a, back) = (Switch::Key(38), Switch::Button(8));
        let (held, steps) = run(&[
            key("KeyA", true),
            key("KeyA", true),
            key("KeyB", false),
            key("ArrowUp", true),
            key("ArrowUp", false),
            key("Unidentified", true),
            button(4, true),
            json!({"type":"wheel","dx":0,"dy":0.5}),
            json!({"type":"reset"}),
            key("KeyA", false),
        ]);
        let up = Switch::Key(111);
        assert_eq!(
            steps,
            [
                Step::Press(a),
                Step::Press(up),
                Step::Release(up),
                Step::Press(back),
                Step::Release(a),
                Step::Release(back)
            ]
        );
        assert_eq!(held, Held::default());
    }

    #[test]
    fn motion_stays_inside_the_picture() {
        let at = |u: f64, v: f64| run(&[json!({"type":"motion","u":u,"v":v})]).1;
        assert_eq!(at(0.0, 0.5), [Step::Move(0, 360)]);
        assert_eq!(at(1.0, 1.0), [Step::Move(1279, 719)]);
        assert_eq!(at(-3.0, 1e300), [Step::Move(0, 719)]);
    }

    #[test]
    fn wheel_fractions_add_up_to_clicks_and_huge_turns_are_capped() {
        let wheel = |dx: f64, dy: f64| json!({"type":"wheel","dx":dx,"dy":dy});
        let click = |button| {
            [
                Step::Press(Switch::Button(button)),
                Step::Release(Switch::Button(button)),
            ]
        };
        assert_eq!(run(&[wheel(0.0, 0.5), wheel(0.0, 0.5)]).1, click(4));
        assert_eq!(run(&[wheel(0.0, -1.0)]).1, click(5));
        assert_eq!(
            run(&[wheel(1.0, 0.0), wheel(-1.0, 0.0)]).1,
            [click(6), click(7)].concat()
        );
        assert_eq!(run(&[wheel(0.0, 1e300)]).1.len(), 40);
    }

    #[test]
    fn malformed_events_are_errors() {
        for event in [
            json!({}),
            json!({"type":"key","pressed":true}),
            json!({"type":"key","code":"KeyA"}),
            json!({"type":"button","button":6,"pressed":true}),
            json!({"type":"motion","u":0.5}),
            json!({"type":"quit"}),
        ] {
            assert!(
                Held::default().step(&event, (1280, 720)).is_err(),
                "{event}"
            );
        }
    }
}
