//! Optional, transient shortcut display. This painter never owns focus or
//! handles input. The history contains only key identifiers and modifier bits.
use crate::style::palette as colors;
use crate::{App, icons, style};
use eframe::egui::*;
use std::collections::VecDeque;
use std::time::Duration;

const GROUP_GAP: f64 = 0.85;
const HOLD: f64 = 1.35;
const FADE: f64 = 0.22;
const RISE: f64 = 0.10;
const MAX_GROUPS: usize = 3;

#[derive(Default)]
pub struct State {
    history: VecDeque<Press>,
}

struct Press {
    key: Key,
    mods: Modifiers,
    count: u16,
    first: f64,
    last: f64,
}

fn navigation(key: Key) -> bool {
    matches!(
        key,
        Key::ArrowUp
            | Key::ArrowDown
            | Key::ArrowRight
            | Key::ArrowLeft
            | Key::PageUp
            | Key::PageDown
            | Key::Home
            | Key::End
            | Key::Escape
            | Key::Tab
            | Key::Enter
            | Key::BrowserBack
    ) || (Key::F1..=Key::F35).contains(&key)
}

fn shortcut(event: &Event, composing: bool) -> Option<(Key, Modifiers)> {
    let Event::Key {
        key,
        modifiers,
        pressed: true,
        ..
    } = event
    else {
        // egui represents clipboard shortcuts as semantic events. Only the
        // action is relevant. Never inspect or clone the clipboard payload.
        let key = match event {
            Event::Copy => Key::Copy,
            Event::Cut => Key::Cut,
            Event::Paste(_) => Key::Paste,
            _ => return None,
        };
        return Some((key, Modifiers::NONE));
    };
    let m = *modifiers;
    if !navigation(*key) {
        // Exclude plain/Shift typing, IME input, AltGr and Option dead keys.
        // On some layouts the logical key event precedes the text event.
        let command = m.ctrl || m.command || m.mac_cmd;
        if composing
            || (!command && (!m.alt || cfg!(target_os = "macos")))
            || (command
                && m.alt
                && !m.mac_cmd
                && !matches!(key, Key::Space | Key::Backspace | Key::Delete))
        {
            return None;
        }
    }
    Some((*key, m))
}

impl State {
    fn update(&mut self, now: f64, events: &[Event]) {
        self.history
            .retain(|p| (0.0..HOLD + FADE).contains(&(now - p.last)));
        let composing = events
            .iter()
            .any(|e| matches!(e, Event::Text(_) | Event::Ime(_)));
        for event in events {
            let Some((key, mods)) = shortcut(event, composing) else {
                continue;
            };
            if let Some(last) = self.history.back_mut() {
                if now - last.last > GROUP_GAP {
                    self.history.clear();
                } else if last.key == key && last.mods == mods {
                    last.count = last.count.saturating_add(1);
                    last.last = now;
                    continue;
                }
            }
            if self.history.len() == MAX_GROUPS {
                self.history.pop_front();
            }
            self.history.push_back(Press {
                key,
                mods,
                count: 1,
                first: now,
                last: now,
            });
        }
    }
}

impl Press {
    fn caps(&self) -> impl Iterator<Item = &'static str> {
        let m = self.mods;
        let key = match self.key {
            Key::ArrowUp => icons::ARROW_UP,
            Key::ArrowDown => icons::ARROW_DOWN,
            Key::ArrowLeft => icons::ARROW_LEFT,
            Key::ArrowRight => icons::ARROW_RIGHT,
            Key::PageUp => "PgUp",
            Key::PageDown => "PgDn",
            Key::Escape => "Esc",
            Key::BrowserBack => "Back",
            Key::Quote => "'",
            k => k.symbol_or_name(),
        };
        [
            (m.ctrl || (m.command && !m.mac_cmd)).then_some("Ctrl"),
            m.alt.then_some(if cfg!(target_os = "macos") {
                "Opt"
            } else {
                "Alt"
            }),
            m.shift.then_some("Shift"),
            m.mac_cmd.then_some("Cmd"),
            Some(key),
        ]
        .into_iter()
        .flatten()
    }

    // Only animate the first few and final frames. During the hold interval
    // the workbench can sleep until the next boundary instead of running hot.
    fn timing(&self, now: f64, motion: bool) -> (f32, f32, Duration) {
        let age = (now - self.last).max(0.0);
        if !motion {
            return (
                1.,
                0.,
                Duration::from_secs_f64((HOLD + FADE - age).max(0.0)),
            );
        }
        let enter = ((now - self.first) / RISE).clamp(0., 1.) as f32;
        let exit = ((age - HOLD) / FADE).clamp(0., 1.) as f32;
        let lift = (1. - enter).powi(3);
        let opacity = (1. - 0.55 * lift) * (1. - exit * exit * (3. - 2. * exit));
        let next = if enter < 1. || age >= HOLD {
            Duration::ZERO
        } else {
            Duration::from_secs_f64(HOLD - age)
        };
        (opacity, lift * 6., next)
    }

    fn paint(&self, painter: &Painter, right: Pos2, left: f32, latest: bool) -> Option<f32> {
        let caps = self.caps().map(|text| {
            let font = if matches!(
                text,
                icons::ARROW_UP | icons::ARROW_DOWN | icons::ARROW_LEFT | icons::ARROW_RIGHT
            ) {
                FontId::proportional(17.)
            } else {
                style::semibold(14.)
            };
            let galley = painter.layout_no_wrap(text.into(), font, Color32::PLACEHOLDER);
            let width = (galley.size().x + 18.).ceil().max(31.);
            (galley, width)
        });
        let badge = (self.count > 1).then(|| {
            let label = if self.count > 99 {
                "×99+".into()
            } else {
                format!("×{}", self.count)
            };
            painter.layout_no_wrap(label, style::semibold(13.), colors().link)
        });
        // Measure once, then draw the entire combination or omit it on narrow
        // displays. A partial chord can imply a different shortcut.
        let labels: Vec<_> = caps.collect();
        let width = 11.
            + labels.iter().map(|(_, w)| w + 5.).sum::<f32>()
            + badge.as_ref().map_or(0., |b| b.size().x + 8.);
        let start = right.x - width;
        if start < left {
            return None;
        }
        let rect = Rect::from_min_max(pos2(start, right.y - 46.), right);
        painter.rect_filled(
            rect.translate(vec2(0., 3.)).expand(1.),
            10,
            Color32::from_black_alpha(80),
        );
        painter.rect(
            rect,
            9,
            colors().menu,
            Stroke::new(1f32, colors().rule),
            StrokeKind::Inside,
        );
        let mut x = start + 8.;
        let mut labels = labels.into_iter().peekable();
        while let Some((galley, width)) = labels.next() {
            let primary = latest && labels.peek().is_none();
            let cap = Rect::from_min_size(pos2(x, rect.top() + 8.), vec2(width, 29.));
            let (fill, edge, fg) = if primary {
                (Color32::from_rgb(27, 74, 96), colors().focus, Color32::WHITE)
            } else {
                (
                    colors().active,
                    colors().input_edge,
                    colors().strong,
                )
            };
            painter.rect_filled(cap.translate(vec2(0., 2.)), 5, colors().surface_edge);
            painter.rect(cap, 5, fill, Stroke::new(1f32, edge), StrokeKind::Inside);
            painter.galley(cap.center() - galley.size() * 0.5, galley, fg);
            x += width + 5.;
        }
        if let Some(g) = badge {
            painter.galley(
                pos2(x + 3., rect.center().y - g.size().y * 0.5),
                g,
                colors().link,
            );
        }
        Some(start)
    }
}

impl App {
    pub(super) fn keystroke_overlay(&mut self, ctx: &Context) {
        if !self.prefs.keystrokes || !ctx.input(|i| i.focused) {
            self.keystrokes.history.clear();
            return;
        }
        let first = ctx.current_pass_index() == 0;
        let now = ctx.input(|i| {
            // Read raw events after widgets have consumed shortcuts. Do not
            // remove them from the input stream or duplicate them on a retry.
            if first {
                self.keystrokes.update(i.time, &i.raw.events);
            }
            i.time
        });
        if self.keystrokes.history.is_empty() {
            return;
        }
        let viewport = ctx.content_rect();
        let mut right = viewport.right_bottom() - vec2(20., if self.zen { 24. } else { 52. });
        let left = viewport.left() + 20.;
        let cursor = self.doc().view.screen_cursor;
        if !self.welcome && cursor.y > right.y - 72. && cursor.x > right.x - 620. {
            right.y -= 86.;
        }
        let mut painter =
            ctx.layer_painter(LayerId::new(Order::Tooltip, Id::new("shortcut-display")));
        let mut next = Duration::MAX;
        for (index, press) in self.keystrokes.history.iter().rev().enumerate() {
            let (opacity, shift, repaint) = press.timing(now, self.prefs.motion);
            next = next.min(repaint);
            painter.set_opacity(opacity * if index == 0 { 1. } else { 0.76 });
            let Some(start) = press.paint(&painter, right + vec2(0., shift), left, index == 0)
            else {
                break;
            };
            right.x = start - 8.;
        }
        ctx.request_repaint_after(next);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn press(key: Key, modifiers: Modifiers) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    #[test]
    fn typed_text_ime_and_altgr_never_become_labels() {
        let mut s = State::default();
        for key in [Key::A, Key::Num7, Key::Backtick, Key::Slash, Key::Space] {
            s.update(
                0.,
                &[press(key, Modifiers::NONE), press(key, Modifiers::SHIFT)],
            );
        }
        s.update(0., &[press(Key::Q, Modifiers::CTRL | Modifiers::ALT)]);
        s.update(
            0.,
            &[
                press(Key::Q, Modifiers::ALT),
                Event::Text("private text".into()),
            ],
        );
        s.update(
            0.,
            &[
                press(Key::Q, Modifiers::CTRL),
                Event::Ime(ImeEvent::Commit("private".into())),
            ],
        );
        assert!(s.history.is_empty());
        s.update(0., &[Event::Paste("never displayed".into())]);
        assert_eq!(s.history[0].caps().collect::<Vec<_>>(), ["Paste"]);
    }

    #[test]
    fn repeated_navigation_collapses_and_old_shortcuts_expire() {
        let mut s = State::default();
        let event = press(Key::ArrowDown, Modifiers::SHIFT);
        s.update(1., std::slice::from_ref(&event));
        s.update(1.1, &[event]);
        assert_eq!(s.history.len(), 1);
        assert_eq!(s.history[0].count, 2);
        let ctrl = Modifiers::CTRL | Modifiers::COMMAND;
        s.update(1.2, &[press(Key::K, ctrl), press(Key::S, ctrl)]);
        assert_eq!(s.history.len(), 3);
        assert_eq!(s.history[1].caps().collect::<Vec<_>>(), ["Ctrl", "K"]);
        s.update(1.3, &[press(Key::P, ctrl | Modifiers::SHIFT)]);
        assert_eq!(s.history.len(), MAX_GROUPS);
        assert_eq!(s.history[0].key, Key::K);
        assert_eq!(
            s.history[2].caps().collect::<Vec<_>>(),
            ["Ctrl", "Shift", "P"]
        );
        s.update(2.4, &[press(Key::F12, Modifiers::NONE)]);
        assert_eq!(s.history.len(), 1);
        s.update(4.1, &[]);
        assert!(s.history.is_empty());
    }

    #[test]
    fn motion_sleeps_during_hold_and_respects_the_motion_preference() {
        let mut s = State::default();
        s.update(0., &[press(Key::Escape, Modifiers::NONE)]);
        let p = &s.history[0];
        let (alpha, lift, repaint) = p.timing(0., true);
        assert!(alpha < 1. && lift > 0. && repaint.is_zero());
        let (alpha, lift, repaint) = p.timing(0.25, true);
        assert_eq!((alpha, lift), (1., 0.));
        assert!(repaint > Duration::from_secs(1));
        let (alpha, _, repaint) = p.timing(HOLD + FADE / 2., true);
        assert!((alpha - 0.5).abs() < 0.001 && repaint.is_zero());
        let (alpha, lift, repaint) = p.timing(0., false);
        assert_eq!((alpha, lift), (1., 0.));
        assert_eq!(repaint, Duration::from_secs_f64(HOLD + FADE));
    }

    #[test]
    fn narrow_displays_never_show_half_a_combination() {
        let ctx = Context::default();
        let mut fonts = FontDefinitions::default();
        fonts.families.insert(
            FontFamily::Name("semibold".into()),
            fonts.families[&FontFamily::Proportional].clone(),
        );
        ctx.set_fonts(fonts);
        let mut s = State::default();
        s.update(0., &[press(Key::P, Modifiers::CTRL | Modifiers::SHIFT)]);
        let output = ctx.run(RawInput::default(), |ctx| {
            let painter = ctx.layer_painter(LayerId::new(Order::Tooltip, Id::new("test")));
            let right = pos2(320., 60.);
            let p = &s.history[0];
            assert!(p.paint(&painter, right, 310., true).is_none());
            assert!(p.paint(&painter, right, 0., true).is_some());
        });
        assert!(output.shapes.len() >= 10);
    }
}
