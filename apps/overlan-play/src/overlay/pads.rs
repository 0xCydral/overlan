//! The menu's pages for controllers: the list ("Configurar mando") and the
//! wizard that asks for one button after another.

use super::text::Weight;
use super::{Facts, Menu, Rect, color, elide};
use crate::gamepad::mapping::Role;
use crate::gamepad::wizard::{Action, STEPS, View};
use crate::i18n::{Key, t, tf, tn};

/// Idle parts of the pad drawing (flat, between the panel and the text).
const IDLE: u32 = 0x3A_404A;

/// Rows of the list that fit before it scrolls.
const VISIBLE_ROWS: usize = 6;

/// What to press, in words: the title and a hint of where it is.
pub(super) fn prompt(role: Role) -> (&'static str, &'static str) {
    let (title, hint) = match role {
        Role::East => (Key::PressA, Key::HintEast),
        Role::South => (Key::PressB, Key::HintSouth),
        Role::North => (Key::PressX, Key::HintNorth),
        Role::West => (Key::PressY, Key::HintWest),
        Role::LeftShoulder => (Key::PressL, Key::HintLeftShoulder),
        Role::RightShoulder => (Key::PressR, Key::HintRightShoulder),
        Role::LeftTrigger => (Key::PressZl, Key::HintLeftTrigger),
        Role::RightTrigger => (Key::PressZr, Key::HintRightTrigger),
        Role::Back => (Key::PressSelect, Key::HintBack),
        Role::Start => (Key::PressStart, Key::HintStart),
        Role::DpadUp => (Key::DpadUp, Key::HintDpadUp),
        Role::DpadRight => (Key::DpadRight, Key::HintDpadRight),
        Role::DpadDown => (Key::DpadDown, Key::HintDpadDown),
        Role::DpadLeft => (Key::DpadLeft, Key::HintDpadLeft),
        Role::LeftX => (Key::StickLeftX, Key::HintPushRight),
        Role::LeftY => (Key::StickLeftY, Key::HintPushDown),
        Role::RightX => (Key::StickRightX, Key::HintPushRight),
        Role::RightY => (Key::StickRightY, Key::HintPushDown),
        Role::LeftStick => (Key::PressLeftStick, Key::HintClickL3),
        Role::RightStick => (Key::PressRightStick, Key::HintClickR3),
    };
    (t(title), t(hint))
}

/// The labels of the wizard's buttons.
fn action_label(action: Action) -> &'static str {
    t(match action {
        Action::Skip => Key::ActionSkip,
        Action::Finish => Key::ActionFinish,
        Action::Cancel => Key::ActionCancel,
    })
}

impl super::Painter<'_> {
    /// The list of controllers, each to set up or to reset.
    #[allow(clippy::too_many_lines)] // one panel, drawn top to bottom
    pub(super) fn pads_page(&mut self, facts: &Facts, menu: Menu) {
        let (w, h) = self.window();
        let row = self.px(40.0);
        let width = self.px(460.0).min(w - self.px(24.0));
        let rows = facts.pads.len() + 1;
        let shown = rows.min(VISIBLE_ROWS + 1);
        let first = menu
            .selected
            .saturating_sub(VISIBLE_ROWS - 1)
            .min(rows.saturating_sub(shown));
        let empty = facts.pads.is_empty();
        let extra = if empty { self.px(52.0) } else { 0 };
        let height = self.px(84.0) + extra + row * i32::try_from(shown).unwrap_or(0) + self.px(36.0);
        let rect = Rect {
            x: (w - width) / 2,
            y: ((h - height) / 2).max(0),
            w: width,
            h: height,
        };
        self.panel(rect);
        let left = rect.x + self.px(24.0);
        self.text(
            left,
            rect.y + self.px(38.0),
            t(Key::MenuPadSetup),
            18.0,
            Weight::Bold,
            color::TEXT,
        );
        let mut top = rect.y + self.px(60.0);
        if empty {
            self.text(
                left,
                top + self.px(20.0),
                t(Key::PadsPageNone),
                14.0,
                Weight::Bold,
                color::TEXT,
            );
            self.text(
                left,
                top + self.px(42.0),
                t(Key::PadsPagePlugIn),
                13.0,
                Weight::Regular,
                color::TEXT_2,
            );
            top += extra;
        }
        for index in first..first + shown {
            let line = Rect {
                x: rect.x + self.px(12.0),
                y: top,
                w: rect.w - self.px(24.0),
                h: row - self.px(4.0),
            };
            let selected = index == menu.selected;
            if selected {
                self.fill(line, color::SELECT);
                self.fill(
                    Rect {
                        x: line.x,
                        y: line.y,
                        w: self.px(3.0),
                        h: line.h,
                    },
                    color::ACCENT,
                );
            }
            let baseline = line.y + self.px(23.0);
            match facts.pads.get(index) {
                Some(pad) => {
                    self.text(
                        line.x + self.px(14.0),
                        baseline,
                        &elide(&pad.label, 26),
                        14.0,
                        Weight::Regular,
                        color::TEXT,
                    );
                    let value = if selected {
                        if pad.custom && menu.action == 1 {
                            t(Key::PadActionReset)
                        } else if pad.custom {
                            t(Key::PadActionSetup)
                        } else {
                            t(Key::PadSetupPlain)
                        }
                    } else if pad.custom {
                        t(Key::PadCustom)
                    } else {
                        ""
                    };
                    let value_w = self.width(value, 14.0, Weight::Regular);
                    self.text(
                        line.x + line.w - self.px(14.0) - value_w,
                        baseline,
                        value,
                        14.0,
                        Weight::Regular,
                        color::TEXT_2,
                    );
                }
                None => self.text(
                    line.x + self.px(14.0),
                    baseline,
                    t(Key::Back),
                    14.0,
                    Weight::Regular,
                    color::TEXT,
                ),
            }
            top += row;
        }
        let hint = if facts.pads.iter().any(|p| p.custom) {
            t(Key::PadsHintCustom)
        } else {
            t(Key::PadsHint)
        };
        self.text(
            left,
            rect.y + rect.h - self.px(16.0),
            hint,
            12.0,
            Weight::Regular,
            color::MUTED,
        );
    }

    /// The wizard: a drawing of a pad with the asked control lit, what to
    /// press, a bar of the steps and the buttons to skip or leave.
    #[allow(clippy::too_many_lines)] // one panel, drawn top to bottom
    pub(super) fn learn_page(&mut self, view: &View) {
        let (w, h) = self.window();
        let width = self.px(480.0).min(w - self.px(24.0));
        let height = self.px(376.0);
        let rect = Rect {
            x: (w - width) / 2,
            y: ((h - height) / 2).max(0),
            w: width,
            h: height,
        };
        self.panel(rect);
        let left = rect.x + self.px(24.0);
        let inner = rect.w - self.px(48.0);
        self.text(
            left,
            rect.y + self.px(38.0),
            t(Key::MenuPadSetup),
            18.0,
            Weight::Bold,
            color::TEXT,
        );
        let step = tf(
            Key::WizardStep,
            &[
                ("n", &(view.step + 1).to_string()),
                ("total", &view.total.to_string()),
            ],
        );
        let step_w = self.width(&step, 13.0, Weight::Regular);
        self.text(
            rect.x + rect.w - self.px(24.0) - step_w,
            rect.y + self.px(37.0),
            &step,
            13.0,
            Weight::Regular,
            color::MUTED,
        );
        self.text(
            left,
            rect.y + self.px(60.0),
            &elide(&view.pad, 50),
            13.0,
            Weight::Regular,
            color::TEXT_2,
        );

        // The drawing, centred.
        let origin = (rect.x + (rect.w - self.px(280.0)) / 2, rect.y + self.px(76.0));
        self.pad_drawing(origin, view);

        let (title, hint) = prompt(view.role);
        let base = rect.y + self.px(236.0);
        self.text(left, base, title, 18.0, Weight::Bold, color::TEXT);
        self.text(
            left,
            base + self.px(22.0),
            hint,
            13.0,
            Weight::Regular,
            color::TEXT_2,
        );
        let countdown = tn(Key::WizardCountdown, view.seconds_left);
        let countdown_w = self.width(&countdown, 12.0, Weight::Regular);
        self.text(
            rect.x + rect.w - self.px(24.0) - countdown_w,
            base,
            &countdown,
            12.0,
            Weight::Regular,
            color::MUTED,
        );

        // One segment per step: learned, skipped, now, to come.
        let count = i32::try_from(STEPS.len()).unwrap_or(1);
        let gap = self.px(2.0);
        let segment = (inner - gap * (count - 1)) / count;
        let bar = base + self.px(38.0);
        for (index, role) in STEPS.iter().enumerate() {
            let colour = if index == view.step {
                color::ACCENT
            } else if view.learned.contains(role) {
                color::SUCCESS
            } else if index < view.step {
                IDLE
            } else {
                color::BORDER
            };
            let at = left + (segment + gap) * i32::try_from(index).unwrap_or(0);
            self.fill(
                Rect {
                    x: at,
                    y: bar - self.px(4.0),
                    w: segment,
                    h: self.px(4.0),
                },
                colour,
            );
        }

        // The buttons.
        let buttons = i32::try_from(Action::ALL.len()).unwrap_or(1);
        let spacing = self.px(8.0);
        let button_w = (inner - spacing * (buttons - 1)) / buttons;
        for (index, action) in Action::ALL.into_iter().enumerate() {
            let chip = Rect {
                x: left + (button_w + spacing) * i32::try_from(index).unwrap_or(0),
                y: bar + self.px(14.0),
                w: button_w,
                h: self.px(34.0),
            };
            let selected = action == view.selected;
            self.fill(chip, if selected { color::SELECT } else { color::RAISED });
            if selected {
                self.fill(
                    Rect {
                        x: chip.x,
                        y: chip.y + chip.h - self.px(2.0),
                        w: chip.w,
                        h: self.px(2.0),
                    },
                    color::ACCENT,
                );
            }
            let label = action_label(action);
            let label_w = self.width(label, 13.0, Weight::Regular);
            self.text(
                chip.x + (chip.w - label_w) / 2,
                chip.y + self.px(22.0),
                label,
                13.0,
                Weight::Regular,
                if action == Action::Cancel {
                    color::DANGER
                } else {
                    color::TEXT
                },
            );
        }
        self.text(
            left,
            rect.y + rect.h - self.px(14.0),
            t(Key::WizardHint),
            12.0,
            Weight::Regular,
            color::MUTED,
        );
    }

    /// A flat drawing of a pad (280 × 136 logical pixels from `origin`) with
    /// the control being asked for lit and the learned ones marked.
    #[allow(clippy::too_many_lines)] // a list of the pad's parts
    fn pad_drawing(&mut self, origin: (i32, i32), view: &View) {
        let (ox, oy) = origin;
        let tone = |roles: &[Role]| {
            if roles.contains(&view.role) {
                color::ACCENT
            } else if roles.iter().any(|role| view.learned.contains(role)) {
                color::SUCCESS
            } else {
                IDLE
            }
        };
        let block = |painter: &mut Self, x: f64, y: f64, w: f64, h: f64, colour: u32| {
            let rect = Rect {
                x: ox + painter.px(x),
                y: oy + painter.px(y),
                w: painter.px(w),
                h: painter.px(h),
            };
            painter.fill(rect, colour);
        };
        // Triggers and shoulders, then the body.
        block(self, 28.0, 0.0, 52.0, 8.0, tone(&[Role::LeftTrigger]));
        block(self, 200.0, 0.0, 52.0, 8.0, tone(&[Role::RightTrigger]));
        block(self, 24.0, 12.0, 60.0, 12.0, tone(&[Role::LeftShoulder]));
        block(self, 196.0, 12.0, 60.0, 12.0, tone(&[Role::RightShoulder]));
        block(self, 8.0, 28.0, 264.0, 100.0, color::RAISED);
        // Select and Start.
        block(self, 112.0, 50.0, 22.0, 8.0, tone(&[Role::Back]));
        block(self, 146.0, 50.0, 22.0, 8.0, tone(&[Role::Start]));
        // The d-pad: four arms around a centre.
        block(self, 56.0, 74.0, 12.0, 12.0, IDLE);
        block(self, 56.0, 60.0, 12.0, 14.0, tone(&[Role::DpadUp]));
        block(self, 56.0, 86.0, 12.0, 14.0, tone(&[Role::DpadDown]));
        block(self, 42.0, 74.0, 14.0, 12.0, tone(&[Role::DpadLeft]));
        block(self, 68.0, 74.0, 14.0, 12.0, tone(&[Role::DpadRight]));
        // The sticks: rings, filled with an arrow or L3/R3 when asked for.
        let sticks = [
            (104.0, [Role::LeftX, Role::LeftY, Role::LeftStick], "L3"),
            (176.0, [Role::RightX, Role::RightY, Role::RightStick], "R3"),
        ];
        for (cx, roles, click) in sticks {
            let (x, y, radius) = (ox + self.px(cx), oy + self.px(104.0), self.px(15.0));
            let colour = tone(&roles);
            self.dot(x, y, radius, colour);
            let asked = roles.contains(&view.role);
            self.dot(
                x,
                y,
                radius - self.px(3.0),
                if asked { colour } else { color::RAISED },
            );
            if asked {
                let glyph = match view.role {
                    Role::LeftX | Role::RightX => "→",
                    Role::LeftY | Role::RightY => "↓",
                    _ => click,
                };
                let glyph_w = self.width(glyph, 14.0, Weight::Bold);
                self.text(
                    x - glyph_w / 2,
                    y + self.px(5.0),
                    glyph,
                    14.0,
                    Weight::Bold,
                    color::PANEL,
                );
            }
        }
        // The face buttons, lettered like a Nintendo pad (A at the right).
        let faces = [
            (216.0, 56.0, "X", Role::North),
            (216.0, 92.0, "B", Role::South),
            (198.0, 74.0, "Y", Role::West),
            (234.0, 74.0, "A", Role::East),
        ];
        for (cx, cy, letter, role) in faces {
            let (x, y) = (ox + self.px(cx), oy + self.px(cy));
            let colour = tone(&[role]);
            self.dot(x, y, self.px(10.0), colour);
            let letter_w = self.width(letter, 12.0, Weight::Bold);
            let ink = if role == view.role {
                color::PANEL
            } else {
                color::TEXT
            };
            self.text(
                x - letter_w / 2,
                y + self.px(4.5),
                letter,
                12.0,
                Weight::Bold,
                ink,
            );
        }
    }
}
