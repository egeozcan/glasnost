//! Shared match options for skirmish, hosting and room inspection (#629).
//! Declaration order drives navigation. Values use canonical owner/key order,
//! so neither display order nor a translated label identifies a match input.

use super::{ModOption, SetupHit};
use crate::draw::{DrawList, Rgba, colour};
use crate::font;
use crate::geom::{Point, Rect, SafeArea};
use crate::widget::{self, ScrollMetrics, Targets};
use glasnost_sim::mod_options::{Domain, Entry, ModOptions, Value};

fn current<'a>(option: &ModOption, values: &'a ModOptions) -> Option<&'a Entry> {
    let c = &option.constraint;
    values
        .as_slice()
        .iter()
        .find(|e| e.mod_id == c.mod_id && e.key == c.key && c.domain.accepts(&e.value))
}

/// Propose one change without mutating the accepted values. The client checks
/// edit authority and applies locally or waits for the room's acknowledgement.
/// An unknown index, invalid value or no-op produces no edit.
pub fn edit(options: &[ModOption], values: &ModOptions, hit: SetupHit) -> Option<Entry> {
    let SetupHit::OptionEdit(index, delta) = hit else {
        return None;
    };
    let option = options.get(index)?;
    let entry = current(option, values)?;
    let domain = &option.constraint.domain;
    let value = match (delta, domain, &entry.value) {
        (0, _, _) => option.default.clone(),
        (1, Domain::Bool, Value::Bool(on)) => Value::Bool(!on),
        (-1 | 1, Domain::Enum(ids), Value::Enum(id)) => {
            let at = ids.iter().position(|choice| choice == id)? as i32;
            let next = (at + delta).rem_euclid(ids.len() as i32);
            Value::Enum(ids[next as usize].clone())
        }
        (-10 | -1 | 1 | 10, Domain::Int { min, max, step }, Value::Int(n)) => {
            let next = i64::from(*n) + i64::from(delta) * i64::from(*step);
            Value::Int(next.clamp(i64::from(*min), i64::from(*max)) as i32)
        }
        _ => return None,
    };
    if value == entry.value || !domain.accepts(&value) {
        return None;
    }
    Some(Entry {
        value,
        ..entry.clone()
    })
}

const LINE: i32 = 18;
const BUTTON: i32 = 44;

struct Row {
    lines: Vec<(String, Rgba)>,
    editable: bool,
}

impl Row {
    fn text(&mut self, text: &str, width: i32, ink: Rgba) {
        self.lines.extend(
            font::lines_med(text, width)
                .into_iter()
                .map(|line| (line.to_owned(), ink)),
        );
    }

    fn height(&self) -> i32 {
        let controls = if self.editable { BUTTON + 6 } else { 0 };
        LINE * self.lines.len() as i32 + controls + 18
    }

    fn new(option: &ModOption, values: &ModOptions, width: i32, editable: bool) -> Self {
        let c = &option.constraint;
        let mut row = Self {
            lines: Vec::new(),
            editable,
        };
        row.text(&option.label, width, colour::TEXT);
        row.text(&format!("{}  /  {}", c.mod_id, c.key), width, colour::DIM);
        if let Some(description) = &option.description {
            row.text(description, width, colour::TEXT);
        }
        match (&c.domain, current(option, values).map(|entry| &entry.value)) {
            (Domain::Bool, Some(Value::Bool(on))) => {
                row.text(if *on { "On" } else { "Off" }, width, colour::ACCENT);
            }
            (Domain::Int { min, max, step }, Some(Value::Int(n))) => {
                row.text(
                    &format!("{min} to {max}   /   Step {step}"),
                    width,
                    colour::DIM,
                );
                row.text(&n.to_string(), width, colour::ACCENT);
            }
            (Domain::Enum(ids), Some(Value::Enum(id))) => {
                // Reserve the tallest choice so cycling a wrapped label keeps
                // the stepper under the pointer, even at the end of the list.
                let mut height = 0;
                let start = row.lines.len();
                for (i, choice) in ids.iter().enumerate() {
                    let label = option.choice_labels.get(i).unwrap_or(choice);
                    let text = format!("{label}  ({choice})");
                    let lines = font::lines_med(&text, width);
                    height = height.max(lines.len());
                    if id == choice {
                        row.lines.extend(
                            lines
                                .into_iter()
                                .map(|line| (line.to_owned(), colour::ACCENT)),
                        );
                    }
                }
                row.lines
                    .resize(start + height, (String::new(), colour::ACCENT));
            }
            _ => {
                row.text("Unavailable", width, colour::BAD);
                row.editable = false;
            }
        }
        row
    }
}

fn controls(
    body: &mut DrawList,
    targets: &mut Targets<SetupHit>,
    rect: Rect,
    viewport: Rect,
    hover: Option<Point>,
    index: usize,
    domain: &Domain,
) {
    let hit = |delta| SetupHit::OptionEdit(index, delta);
    let hot = |r: Rect| hover.is_some_and(|p| viewport.contains(p) && r.contains(p));
    let fast = matches!(domain, Domain::Int { min, max, step }
        if i64::from(*max) - i64::from(*min) >= 10 * i64::from(*step));
    let count = if fast {
        5
    } else if matches!(domain, Domain::Bool) {
        2
    } else {
        3
    };
    let button = |col| {
        let x = rect.x + col * (rect.w + 4) / count;
        let right = rect.x + (col + 1) * (rect.w + 4) / count - 4;
        Rect::new(x, rect.y, right - x, rect.h)
    };
    if matches!(domain, Domain::Bool) {
        let toggle = button(0);
        widget::button(body, toggle, "Toggle", hot(toggle), true);
        targets.push_scrolled(toggle, viewport, hit(1));
    } else {
        let mut pair = |col, step: i32, prev, next| {
            let (a, b) = (button(col), button(col + 1));
            widget::button(body, a, prev, hot(a), true);
            widget::button(body, b, next, hot(b), true);
            targets.push_choice_scrolled(a, hit(-step), b, hit(step), viewport);
        };
        if matches!(domain, Domain::Enum(_)) {
            pair(0, 1, "Previous", "Next");
        } else {
            pair(0, 1, "-", "+");
            if fast {
                pair(2, 10, "-10x", "+10x");
            }
        }
    }
    let reset = button(count - 1);
    widget::button_quiet(body, reset, "Reset", hot(reset), true);
    targets.push_scrolled(reset, viewport, hit(0));
}

/// Only editable panels offer change targets. Local warnings leave controls active.
pub enum Access<'a> {
    /// Host or local setup, with an optional status message.
    Edit(Option<&'a str>),
    /// The reason this room cannot be edited.
    Locked(&'a str),
}

/// A dedicated panel with a fixed Done button.
pub fn view(
    size: (i32, i32),
    safe: SafeArea,
    hover: Option<Point>,
    scroll: i32,
    options: &[ModOption],
    values: &ModOptions,
    access: Access<'_>,
) -> (DrawList, Targets<SetupHit>, ScrollMetrics) {
    let mut draw = DrawList::new();
    let mut targets = Targets::new();
    let screen = Rect::new(0, 0, size.0, size.1);
    draw.fill(screen, colour::BACKDROP);
    let area = safe.clamp_to(size).inset_rect(screen);
    let width = area.w.min(620);
    let inner = width - 22;
    let (message, editable) = match access {
        Access::Locked(reason) => (reason, false),
        Access::Edit(note) => (note.unwrap_or_default(), true),
    };
    let reason = font::lines_med(message, inner);
    let rows: Vec<_> = options
        .iter()
        .map(|option| Row::new(option, values, inner, editable))
        .collect();
    let content_h = 8 + LINE * reason.len() as i32 + rows.iter().map(Row::height).sum::<i32>();
    let short = area.h < 160;
    // At the safe area's 96 px floor leave one complete button in the body.
    let (scale, header_h, footer_h) = if short { (1, 20, 32) } else { (2, 32, 56) };
    let height = area.h.min(content_h + header_h + footer_h);
    let panel = Rect::new(
        area.x + (area.w - width) / 2,
        area.y + (area.h - height) / 2,
        width,
        height,
    );
    let top = widget::panel_scaled(&mut draw, panel, Some("MOD OPTIONS"), scale);
    let footer = panel.bottom() - footer_h;
    let viewport = Rect::new(panel.x + 8, top, inner, footer - top);
    let metrics = ScrollMetrics {
        viewport,
        content_h,
    };
    let scroll = metrics.clamp(scroll);
    let mut body = DrawList::new();
    let mut y = top + 8 - scroll;
    let line_rect = |y| Rect::new(viewport.x, y, inner, LINE);
    for line in reason {
        body.text_left_med(line_rect(y), line, colour::ACCENT);
        y += LINE;
    }
    for (index, row) in rows.iter().enumerate() {
        for (text, ink) in &row.lines {
            body.text_left_med(line_rect(y), text, *ink);
            y += LINE;
        }
        if row.editable {
            let rect = Rect::new(viewport.x, y + 6, inner, BUTTON);
            controls(
                &mut body,
                &mut targets,
                rect,
                viewport,
                hover,
                index,
                &options[index].constraint.domain,
            );
            y = rect.bottom();
        }
        body.fill(Rect::new(viewport.x, y + 8, inner, 1), colour::EDGE);
        y += 18;
    }
    draw.clipped(viewport, body);
    widget::scroll_fades(&mut draw, metrics, scroll);
    widget::scrollbar_metrics(
        &mut draw,
        Rect::new(viewport.right() + 4, top, 5, viewport.h),
        metrics,
        scroll,
    );
    let pad = if short { 4 } else { 6 };
    let done = Rect::new(viewport.x, footer + pad, inner, footer_h - 2 * pad);
    widget::button_primary(
        &mut draw,
        done,
        "Done",
        hover.is_some_and(|p| done.contains(p)),
        true,
        1,
    );
    targets.push(done, SetupHit::OptionsDone);
    (draw, targets, metrics)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::widget::{Focus, Nav};
    use SetupHit::{OptionEdit, OptionsDone};
    use glasnost_sim::mod_options::{Constraint, MAX_OPTIONS, MAX_PER_MOD};

    fn option(owner: &str, key: &str, domain: Domain, default: Value) -> ModOption {
        ModOption {
            constraint: Constraint {
                mod_id: owner.into(),
                key: key.into(),
                domain,
            },
            label: format!("Choose {key}"),
            description: None,
            default,
            choice_labels: Vec::new(),
        }
    }

    fn defaults(options: &[ModOption]) -> ModOptions {
        let mut entries: Vec<_> = options
            .iter()
            .map(|o| Entry {
                mod_id: o.constraint.mod_id.clone(),
                key: o.constraint.key.clone(),
                value: o.default.clone(),
            })
            .collect();
        entries.sort_by(|a, b| (&a.mod_id, &a.key).cmp(&(&b.mod_id, &b.key)));
        ModOptions::new(entries).unwrap()
    }

    fn sample() -> Vec<ModOption> {
        let mut mode = option(
            "clouds",
            "sky",
            Domain::Enum(vec!["dry".into(), "wet".into(), "mist".into()]),
            Value::Enum("dry".into()),
        );
        mode.choice_labels = vec!["Sunny".into(), "Rain".into(), "W".repeat(40)];
        vec![
            option("waves", "enabled", Domain::Bool, Value::Bool(true)),
            option(
                "waves",
                "count",
                Domain::Int {
                    min: -2_000_000_000,
                    max: 2_000_000_000,
                    step: 250_000_000,
                },
                Value::Int(0),
            ),
            mode,
        ]
    }

    #[test]
    fn proposals_use_declared_order_and_never_mutate_the_accepted_inputs() {
        let options = sample();
        let values = defaults(&options);
        let propose = |i, delta| edit(&options, &values, OptionEdit(i, delta)).unwrap();
        let toggle = propose(0, 1);
        assert_eq!(toggle.mod_id, "waves");
        assert_eq!(toggle.key, "enabled");
        assert_eq!(toggle.value, Value::Bool(false));
        assert_eq!(propose(1, -1).value, Value::Int(-250_000_000));
        assert_eq!(propose(1, 10).value, Value::Int(2_000_000_000));
        assert_eq!(propose(1, -10).value, Value::Int(-2_000_000_000));
        assert_eq!(propose(2, 1).value, Value::Enum("wet".into()));
        assert_eq!(propose(2, -1).value, Value::Enum("mist".into()));
        assert_eq!(values, defaults(&options));
        let mut changed = values.clone();
        for (i, delta) in [(0, 1), (1, 10), (2, -1)] {
            let e = propose(i, delta);
            changed.set(&e.mod_id, &e.key, e.value).unwrap();
            let reset = edit(&options, &changed, OptionEdit(i, 0)).unwrap();
            assert_eq!(reset.value, options[i].default);
        }
        assert_eq!(edit(&options, &changed, OptionEdit(1, 1)), None);
        for hit in [
            OptionsDone,
            OptionEdit(3, 1),
            OptionEdit(2, 0),
            OptionEdit(1, i32::MIN),
        ] {
            assert_eq!(edit(&options, &values, hit), None);
        }
        let mut stale = options;
        stale[0].constraint.mod_id = "different".into();
        assert_eq!(edit(&stale, &values, OptionEdit(0, 1)), None);
    }

    #[test]
    fn keyboard_and_pointer_agree_on_steps_and_reset_even_after_scrolling() {
        let options = sample();
        let values = defaults(&options);
        for size in [(1024, 720), (320, 280), (640, 280)] {
            let safe = SafeArea {
                left: 12,
                right: 12,
                top: 16,
                bottom: 20,
            };
            let render = |scroll, values: &ModOptions| {
                view(
                    size,
                    safe,
                    None,
                    scroll,
                    &options,
                    values,
                    Access::Edit(None),
                )
            };
            let (draw, targets, metrics) = render(0, &values);
            let text = draw.texts().concat();
            assert!(text.contains("Sunny  (dry)"));
            assert!(text.find("waves  /  enabled").unwrap() < text.find("clouds  /  sky").unwrap());
            let mut focus = Focus::new();
            for (i, step) in [(0, 1), (0, 0), (1, 1), (1, 10), (1, 0), (2, 1), (2, 0)] {
                assert_eq!(focus.nav(&targets, Nav::Next), None);
                assert_eq!(
                    focus.nav(&targets, Nav::Activate),
                    Some(OptionEdit(i, step))
                );
                let y = focus.rect(&targets).unwrap().y - metrics.viewport.y;
                let (_, visible, _) = render(y, &values);
                let check = |delta| {
                    let hit = OptionEdit(i, delta);
                    let r = visible.rect_of(&hit).unwrap();
                    assert_eq!(r.h, BUTTON);
                    assert_eq!(visible.hit(r.centre()), Some(hit));
                };
                check(step);
                if step != 0 && i != 0 {
                    assert_eq!(focus.nav(&targets, Nav::Left), Some(OptionEdit(i, -step)));
                    assert_eq!(focus.nav(&targets, Nav::Right), Some(OptionEdit(i, step)));
                    check(-step);
                }
            }
            assert_eq!(focus.nav(&targets, Nav::Next), None);
            assert_eq!(focus.nav(&targets, Nav::Activate), Some(OptionsDone));
            let mut changed = values.clone();
            changed
                .set("clouds", "sky", Value::Enum("mist".into()))
                .unwrap();
            let (draw, after, end) = render(i32::MAX, &changed);
            assert!(
                draw.texts()
                    .concat()
                    .contains(&format!("{}  (mist)", "W".repeat(40)))
            );
            assert_eq!(end, metrics);
            assert_eq!(after.rect_of(&OptionsDone), targets.rect_of(&OptionsDone));
        }
    }

    #[test]
    fn maximum_list_preserves_unbroken_text_and_read_only_has_only_done() {
        let options: Vec<_> = (0..MAX_OPTIONS)
            .map(|i| {
                let owner = format!("{}{}", "w".repeat(47), i / MAX_PER_MOD);
                let key = format!("{}{i:02}", "k".repeat(30));
                ModOption {
                    label: "W".repeat(40),
                    description: Some("M".repeat(160)),
                    ..option(&owner, &key, Domain::Bool, Value::Bool(true))
                }
            })
            .collect();
        let values = defaults(&options);
        let safe = SafeArea {
            top: 20,
            bottom: 30,
            left: 40,
            right: 40,
        };
        let render = |scroll, reason: Option<&'static str>| {
            view(
                (320, 280),
                safe,
                None,
                scroll,
                &options,
                &values,
                reason.map_or(Access::Edit(None), Access::Locked),
            )
        };
        let (draw, targets, metrics) = render(0, None);
        assert!(metrics.overflows());
        let text = draw.texts().concat();
        for field in [
            &options[0].label,
            &options[0].constraint.mod_id,
            &options[MAX_OPTIONS - 1].constraint.key,
            options[0].description.as_ref().unwrap(),
        ] {
            assert!(text.contains(field));
        }
        let last = OptionEdit(MAX_OPTIONS - 1, 1);
        assert!(targets.rect_of(&last).is_none());
        assert!(targets.stops.iter().any(|stop| stop.main == last));
        let (_, end, _) = render(i32::MAX, None);
        assert!(end.rect_of(&last).is_some());
        for (r, hit) in &end.list {
            assert!(r.x >= safe.left && r.right() <= 320 - safe.right);
            if *hit == OptionsDone {
                assert!(r.y >= metrics.viewport.bottom() && r.bottom() <= 280 - safe.bottom);
            } else {
                assert_eq!(r.intersect(&metrics.viewport), *r);
            }
            assert_eq!(end.hit(r.centre()), Some(*hit));
        }
        for reason in [
            "Only the host can edit.",
            "Saved match.",
            "Switch maps to edit.",
        ] {
            let (draw, t, m) = render(i32::MAX, Some(reason));
            assert!(draw.texts().concat().contains(reason));
            assert!(m.overflows());
            assert_eq!(t.stops.len(), 1);
            assert_eq!(t.list.len(), 1);
            assert_eq!(t.stops[0].main, OptionsDone);
            assert_eq!(t.list[0].1, OptionsDone);
        }
    }
}
