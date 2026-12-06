//! What a server shows as a screen of its own (`net.minecraft.server.dialog`): a title, words, things
//! to fill in and buttons. Laid out as Java's DialogScreen does, steered with the D-pad or by touch.

use std::sync::Arc;
use std::time::Instant;

use horizon_core::nbt::Tag;
use horizon_protocol::packets::configuration::ServerLinkKind;
use serde_json::json;

use crate::controls::Controls;
use crate::menu;
use crate::net::Dialogs;
use crate::say;
use crate::text::{Words, rich};
use crate::ui::{self, Canvas, HEIGHT, WHITE, WIDTH};

/// What something said or pressed does.
#[derive(Clone, Debug)]
pub enum Click {
    Url(String),
    Command(String),
    /// A dialog: its name, or the dialog itself.
    Dialog(Tag),
    Custom(String, Option<Tag>),
    /// Leaves the server: only our own note about custom screens asks for it.
    Leave,
    /// A book's page, from 1.
    Page(i32),
    /// Nothing a console can do.
    Other,
}

#[derive(Clone, Debug)]
enum Action {
    Click(Click),
    /// A command with `$(key)` for what was filled in.
    Template(String),
    /// Everything that was filled in, under its key, and something more.
    All(String, Option<Tag>),
}

#[derive(Clone, Debug)]
struct Button {
    label: String,
    tooltip: Option<String>,
    width: f32,
    action: Option<Action>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum After {
    Close,
    Stay,
    Wait,
}

#[derive(Clone, Debug)]
enum Body {
    /// Words, how wide, and what can be pressed in them.
    Text(String, f32, Vec<(String, Click)>),
    /// An item by its name and how many, words beside it, how big.
    Item(String, i32, Option<(String, f32)>, [f32; 2]),
}

#[derive(Clone, Debug)]
enum Control {
    Text { width: f32, label: Option<String>, most: usize, tall: f32 },
    Check { label: String, on: String, off: String },
    Choice { width: f32, label: Option<String>, options: Vec<(String, String)> },
    Range { width: f32, label: String, format: String, start: f32, end: f32, first: f32, step: Option<f32> },
}

#[derive(Clone, Debug)]
enum Value {
    Text(String),
    On(bool),
    Chosen(usize),
    /// How far along a slider is, 0 to 1.
    Along(f32),
}

struct Input {
    key: String,
    control: Control,
    value: Value,
}

struct Dialog {
    title: String,
    /// What a list of dialogs calls it.
    outside: Option<String>,
    escapes: bool,
    after: After,
    body: Vec<Body>,
    inputs: Vec<Input>,
    /// Buttons in the middle, in so many columns, and at the bottom.
    listed: Vec<Button>,
    columns: usize,
    footer: Vec<Button>,
    /// The bottom one that does what going back does.
    cancel: Option<usize>,
    /// How tall the bottom is.
    foot: f32,
}

/// What can be steered to.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Goal {
    Note,
    Word(usize, usize),
    Input(usize),
    Listed(usize),
    Footer(usize),
}

/// Something drawn, and where; what scrolls is measured from its own top.
enum Part {
    Line(String, f32, f32),
    Item(String, i32, f32, f32),
    Goal(Goal, [f32; 4]),
}

#[derive(Default)]
struct Plan {
    title: f32,
    area: [f32; 4],
    content: f32,
    parts: Vec<Part>,
    footer: Vec<(Goal, [f32; 4])>,
    note: [f32; 4],
}

struct Sheet {
    dialog: Dialog,
    plan: Option<Plan>,
    focus: Goal,
    scroll: f32,
    /// The slider under the finger.
    dragged: Option<usize>,
}

/// What is to be done outside.
pub enum Wish {
    Command(String),
    Custom(String, Option<Tag>),
    Leave,
    /// Type something: the prompt, what is there, how much fits.
    Type(String, String, usize),
    /// Only a click to hear.
    Clicked,
}

/// The open ones, the last on top.
#[derive(Default)]
pub struct Sheets {
    open: Vec<Sheet>,
    /// Since when an answer is waited for.
    waits: Option<Instant>,
    pub known: Dialogs,
    words: Arc<Words>,
}

fn string(t: Option<&Tag>) -> Option<String> {
    match t? {
        Tag::String(s) => Some(s.to_string_lossy().to_string()),
        _ => None,
    }
}

fn number(t: Option<&Tag>) -> Option<f32> {
    Some(match t? {
        Tag::Byte(v) => f32::from(*v),
        Tag::Short(v) => f32::from(*v),
        Tag::Int(v) => *v as f32,
        Tag::Long(v) => *v as f32,
        Tag::Float(v) => f32::from_bits(*v),
        Tag::Double(v) => f64::from_bits(*v) as f32,
        _ => return None,
    })
}

fn flag(t: &Tag, key: &str, default: bool) -> bool {
    number(t.get(key)).map_or(default, |v| v != 0.0)
}

fn list(t: Option<&Tag>) -> &[Tag] {
    match t {
        Some(Tag::List(items)) => items,
        _ => &[],
    }
}

fn path(id: &str) -> &str {
    id.strip_prefix("minecraft:").unwrap_or(id)
}

impl Click {
    pub fn of(event: &Tag) -> Option<Click> {
        Click::parse(event, &string(event.get("action"))?)
    }

    fn parse(t: &Tag, kind: &str) -> Option<Click> {
        let s = |key| string(t.get(key));
        Some(match path(kind) {
            "open_url" => Click::Url(s("url").filter(|u| u.starts_with("http://") || u.starts_with("https://"))?),
            "run_command" => Click::Command(s("command")?),
            "show_dialog" => Click::Dialog(t.get("dialog")?.clone()),
            "custom" => Click::Custom(s("id")?, t.get("payload").cloned()),
            "change_page" => Click::Page(number(t.get("page"))? as i32),
            "suggest_command" | "copy_to_clipboard" => Click::Other,
            _ => return None,
        })
    }

    /// Everything that can be pressed in a message, with its words.
    pub fn all(t: &Tag, words: &Words, out: &mut Vec<(String, Click)>) {
        match t {
            Tag::List(items) => items.iter().for_each(|i| Click::all(i, words, out)),
            Tag::Compound(_) => {
                if let Some(c) = t.get("click_event") {
                    if let Some(click) = Click::of(c) {
                        out.push((rich(t, words), click));
                    }
                    return;
                }
                for key in ["extra", "with"] {
                    if let Some(more) = t.get(key) {
                        Click::all(more, words, out);
                    }
                }
            }
            _ => {}
        }
    }
}

impl Button {
    fn parse(t: &Tag, words: &Words) -> Option<Button> {
        let action = t.get("action").and_then(|a| {
            let kind = string(a.get("type"))?;
            Some(match path(&kind) {
                "dynamic/run_command" => Action::Template(string(a.get("template"))?),
                "dynamic/custom" => Action::All(string(a.get("id"))?, a.get("additions").cloned()),
                other => Action::Click(Click::parse(a, other)?),
            })
        });
        Some(Button { label: rich(t.get("label")?, words), tooltip: t.get("tooltip").map(|t| rich(t, words)), width: number(t.get("width")).unwrap_or(150.0), action })
    }

    fn plain(label: String, width: f32, click: Option<Click>) -> Button {
        Button { label, tooltip: None, width, action: click.map(Action::Click) }
    }
}

fn along(value: f32, start: f32, end: f32) -> f32 {
    if start == end { 0.5 } else { (value - start) / (end - start) }
}

/// Whole numbers without a fraction, the rest as Java writes floats.
fn figure(v: f32) -> String {
    if v == (v as i32) as f32 { (v as i32).to_string() } else { horizon_core::java_number::float_to_string(v) }
}

/// `StringTag.escapeWithoutQuotes`, for what goes into a command.
fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '"' | '\'' | '\\' => out.extend(['\\', c]),
            '\n' => out += "\\n",
            '\t' => out += "\\t",
            c => out.push(c),
        }
    }
    out
}

impl Control {
    fn parse(t: &Tag, words: &Words) -> Option<(Control, Value)> {
        let label = || t.get("label").map(|l| rich(l, words));
        let width = number(t.get("width")).unwrap_or(200.0);
        let shown = |label: String| flag(t, "label_visible", true).then_some(label);
        Some(match path(&string(t.get("type"))?) {
            "text" => {
                let tall = t.get("multiline").map_or(20.0, |m| number(m.get("height")).unwrap_or_else(|| (9.0 * number(m.get("max_lines")).unwrap_or(4.0) + 8.0).min(512.0)));
                let most = number(t.get("max_length")).unwrap_or(32.0).max(0.0) as usize;
                (Control::Text { width, label: shown(label()?), most, tall }, Value::Text(string(t.get("initial")).unwrap_or_default()))
            }
            "boolean" => (
                Control::Check {
                    label: label()?,
                    on: string(t.get("on_true")).unwrap_or_else(|| "true".into()),
                    off: string(t.get("on_false")).unwrap_or_else(|| "false".into()),
                },
                Value::On(flag(t, "initial", false)),
            ),
            "single_option" => {
                let mut first = 0;
                let options: Vec<_> = list(t.get("options"))
                    .iter()
                    .enumerate()
                    .map(|(i, o)| match o {
                        Tag::String(id) => Some((id.to_string_lossy().to_string(), id.to_string_lossy().to_string())),
                        o => {
                            if flag(o, "initial", false) {
                                first = i;
                            }
                            let id = string(o.get("id"))?;
                            Some((id.clone(), o.get("display").map_or(id, |d| rich(d, words))))
                        }
                    })
                    .collect::<Option<_>>()?;
                if options.is_empty() {
                    return None;
                }
                (Control::Choice { width, label: shown(label()?), options }, Value::Chosen(first))
            }
            "number_range" => {
                let (start, end) = (number(t.get("start"))?, number(t.get("end"))?);
                let first = number(t.get("initial")).unwrap_or((start + end) / 2.0);
                let format = string(t.get("label_format")).unwrap_or_else(|| "options.generic_value".into());
                (Control::Range { width, label: label()?, format, start, end, first, step: number(t.get("step")) }, Value::Along(along(first, start, end)))
            }
            _ => return None,
        })
    }
}

impl Input {
    /// A slider's number (`RangeInfo.computeScaledValue`).
    fn number(&self) -> f32 {
        let (Control::Range { start, end, first, step, .. }, Value::Along(v)) = (&self.control, &self.value) else { return 0.0 };
        let there = start + v * (end - start);
        let Some(step) = step else { return there };
        let steps = ((there - first) / step + 0.5).floor();
        let result = first + steps * step;
        if (0.0..=1.0).contains(&along(result, *start, *end)) { result } else { first + (steps - steps.signum()) * step }
    }

    fn words(&self) -> String {
        match (&self.control, &self.value) {
            (_, Value::Text(s)) => escape(s),
            (Control::Check { on, off, .. }, Value::On(v)) => if *v { on } else { off }.clone(),
            (Control::Choice { options, .. }, Value::Chosen(i)) => options[*i].0.clone(),
            _ => figure(self.number()),
        }
    }

    fn tag(&self) -> Tag {
        match &self.value {
            Value::Text(s) => Tag::String(s.as_str().into()),
            Value::On(v) => Tag::Byte(i8::from(*v)),
            Value::Along(_) => Tag::Float(self.number().to_bits()),
            Value::Chosen(_) => Tag::String(self.words().as_str().into()),
        }
    }

    /// What its button or slider says.
    fn says(&self, words: &Words) -> String {
        let format = |key: &str, args: &[String]| horizon_protocol::text::format_java(words.get(key).map_or(key, |w| w), args);
        match (&self.control, &self.value) {
            (Control::Choice { label, options, .. }, Value::Chosen(i)) => match label {
                Some(l) => format("options.generic_value", &[l.clone(), options[*i].1.clone()]),
                None => options[*i].1.clone(),
            },
            (Control::Range { label, format: f, .. }, _) => format(f, &[label.clone(), figure(self.number())]),
            (Control::Check { label, .. }, _) => label.clone(),
            _ => String::new(),
        }
    }

    /// Left and right on it; whether that meant anything.
    fn nudge(&mut self, by: f32) -> bool {
        match (&self.control, &mut self.value) {
            (Control::Choice { options, .. }, Value::Chosen(i)) => {
                *i = (*i as i32 + by as i32).rem_euclid(options.len() as i32) as usize;
                true
            }
            (Control::Range { start, end, step, .. }, Value::Along(v)) => {
                let wide = (end - start).abs().max(1e-6);
                let one = step.map_or(0.05, |s| (s / wide).abs());
                *v = (*v + by * one).clamp(0.0, 1.0);
                true
            }
            _ => false,
        }
    }
}

impl Dialog {
    fn parse(t: &Tag, words: &Words) -> Option<Dialog> {
        let w = |key: &str| words.get(key).cloned().unwrap_or_else(|| key.into());
        let button = |key: &str| t.get(key).and_then(|b| Button::parse(b, words));
        let mut listed = Vec::new();
        let (mut footer, mut foot, mut cancel) = (Vec::new(), 33.0, None);
        let kind = string(t.get("type"))?;
        match path(&kind) {
            "notice" => {
                footer.push(button("action").unwrap_or_else(|| Button::plain(w("gui.ok"), 150.0, None)));
                cancel = Some(0);
            }
            "confirmation" => {
                footer.extend([button("yes")?, button("no")?]);
                cancel = Some(1);
            }
            "multi_action" | "server_links" | "dialog_list" => {
                listed = list(t.get("actions")).iter().filter_map(|b| Button::parse(b, words)).collect();
                match button("exit_action") {
                    Some(b) => {
                        footer.push(b);
                        cancel = Some(0);
                    }
                    None => foot = 5.0,
                }
            }
            _ => return None,
        }
        let said = |t: &Tag| -> Option<(Tag, f32)> {
            match t {
                Tag::Compound(_) if t.get("contents").is_some() => Some((t.get("contents")?.clone(), number(t.get("width")).unwrap_or(200.0))),
                t => Some((t.clone(), 200.0)),
            }
        };
        let body = match t.get("body") {
            Some(Tag::List(items)) => items.iter().collect(),
            Some(one) => vec![one],
            None => Vec::new(),
        };
        let body = body
            .into_iter()
            .filter_map(|b| {
                Some(match path(&string(b.get("type"))?) {
                    "plain_message" => {
                        let (contents, width) = said(b)?;
                        let mut clicks = Vec::new();
                        Click::all(&contents, words, &mut clicks);
                        Body::Text(rich(&contents, words), width, clicks)
                    }
                    "item" => {
                        let item = b.get("item")?;
                        let name = string(Some(item)).or_else(|| string(item.get("id")))?;
                        let count = if flag(b, "show_decorations", true) { number(item.get("count")).unwrap_or(1.0) as i32 } else { 1 };
                        let beside = b.get("description").and_then(said).map(|(t, w)| (rich(&t, words), w));
                        let size = ["width", "height"].map(|k| number(b.get(k)).unwrap_or(16.0));
                        Body::Item(path(&name).into(), count, beside, size)
                    }
                    _ => return None,
                })
            })
            .collect();
        let inputs = list(t.get("inputs"))
            .iter()
            .filter_map(|i| {
                let (control, value) = Control::parse(i, words)?;
                Some(Input { key: string(i.get("key"))?, control, value })
            })
            .collect();
        Some(Dialog {
            title: rich(t.get("title")?, words),
            outside: t.get("external_title").map(|t| rich(t, words)),
            escapes: flag(t, "can_close_with_escape", true),
            after: match string(t.get("after_action")).as_deref() {
                Some("none") => After::Stay,
                Some("wait_for_response") => After::Wait,
                _ => After::Close,
            },
            body,
            inputs,
            listed,
            columns: number(t.get("columns")).unwrap_or(2.0).max(1.0) as usize,
            footer,
            cancel,
            foot,
        })
    }

    /// What an action comes to, with what was filled in.
    fn click(&self, action: &Action) -> Click {
        match action {
            Action::Click(c) => c.clone(),
            Action::Template(template) => {
                let (mut out, mut rest) = (String::new(), template.as_str());
                while let Some((before, after)) = rest.split_once("$(")
                    && let Some((key, then)) = after.split_once(')')
                {
                    out += before;
                    out += &self.inputs.iter().find(|i| i.key == key).map(Input::words).unwrap_or_default();
                    rest = then;
                }
                Click::Command(out + rest)
            }
            Action::All(id, more) => {
                let mut all = match more {
                    Some(t @ Tag::Compound(_)) => t.clone(),
                    _ => Tag::Compound(Default::default()),
                };
                if let Tag::Compound(map) = &mut all {
                    for i in &self.inputs {
                        map.insert(i.key.as_str().into(), i.tag());
                    }
                }
                Click::Custom(id.clone(), Some(all))
            }
        }
    }
}

/// `FrameLayout.alignInDimension` at a half: where the inner goes.
fn middle(outer: f32, inner: f32) -> f32 {
    ((outer - inner) * 0.5).trunc()
}

impl Plan {
    /// `DialogScreen.init`: the title at the top, the rest in a column that scrolls, buttons below.
    fn new(d: &Dialog, c: &Canvas) -> Plan {
        // Each piece of the column: its size, and what is in it from its corner.
        let mut pieces: Vec<([f32; 2], Vec<Part>)> = Vec::new();
        let said = |text: &str, width: f32| -> (Vec<Part>, f32) {
            let lines = c.wrap(text, width - 8.0);
            let h = 9.0 * lines.len() as f32 + 8.0;
            let parts = lines.into_iter().enumerate().map(|(i, l)| {
                let x = (width / 2.0).trunc() - (c.width(&l) / 2.0).trunc();
                Part::Line(l, x, 4.0 + 9.0 * i as f32)
            });
            (parts.collect(), h)
        };
        for (n, b) in d.body.iter().enumerate() {
            match b {
                Body::Text(text, width, clicks) => {
                    let (mut parts, h) = said(text, *width);
                    let each = h / clicks.len().max(1) as f32;
                    parts.extend((0..clicks.len()).map(|i| Part::Goal(Goal::Word(n, i), [0.0, each * i as f32, *width, each])));
                    pieces.push(([*width, h], parts));
                }
                Body::Item(name, count, beside, [w, h]) => {
                    let (words, tall) = beside.as_ref().map_or((Vec::new(), 0.0), |(t, w)| said(t, *w));
                    let all = h.max(tall);
                    let mut parts = vec![Part::Item(name.clone(), *count, 0.0, middle(all, *h))];
                    parts.extend(words.into_iter().map(|p| moved(p, w + 2.0, middle(all, tall))));
                    pieces.push(([w + beside.as_ref().map_or(0.0, |b| b.1 + 2.0), all], parts));
                }
            }
        }
        for (n, i) in d.inputs.iter().enumerate() {
            let goal = |rect| Part::Goal(Goal::Input(n), rect);
            pieces.push(match &i.control {
                Control::Text { width, label: Some(l), tall, .. } => {
                    ([width.max(c.width(l)), 13.0 + tall], vec![Part::Line(l.clone(), 0.0, 0.0), goal([0.0, 13.0, *width, *tall])])
                }
                Control::Text { width, tall, .. } => ([*width, *tall], vec![goal([0.0, 0.0, *width, *tall])]),
                Control::Check { label, .. } => {
                    let w = 21.0 + c.width(label);
                    ([w, 17.0], vec![goal([0.0, 0.0, w, 17.0])])
                }
                Control::Choice { width, .. } | Control::Range { width, .. } => ([*width, 20.0], vec![goal([0.0, 0.0, *width, 20.0])]),
            });
        }
        if !d.listed.is_empty() {
            pieces.push(grid(&d.listed, d.columns));
        }
        let wide = pieces.iter().map(|p| p.0[0]).fold(0.0, f32::max);
        let content = pieces.iter().map(|p| p.0[1]).sum::<f32>() + 10.0 * pieces.len().saturating_sub(1) as f32;
        let tall = content.min(HEIGHT - 33.0 - d.foot).max(0.0);
        let area = [middle(WIDTH, wide + 20.0), 63f32.min(HEIGHT - d.foot - tall), wide + 20.0, tall];
        let mut parts = Vec::new();
        let mut y = 0.0;
        for ([w, h], inside) in pieces {
            let x = area[0] + 10.0 + middle(wide, w);
            parts.extend(inside.into_iter().map(|p| moved(p, x, y)));
            y += h + 10.0;
        }
        let row = d.footer.iter().map(|b| b.width + 8.0).sum::<f32>() - 8.0;
        let mut x = middle(WIDTH, row);
        let footer = d.footer.iter().enumerate().map(|(i, b)| {
            let rect = [x, HEIGHT - d.foot + middle(d.foot, 20.0), b.width, 20.0];
            x += b.width + 8.0;
            (Goal::Footer(i), rect)
        });
        let footer = footer.collect();
        let title = c.width(&d.title);
        let from = middle(WIDTH, title + 30.0);
        let note = if from < 0.0 { [WIDTH - 40.0, 5.0, 20.0, 20.0] } else { [from + title + 10.0, 6.0, 20.0, 20.0] };
        Plan { title: from, area, content, parts, footer, note }
    }

    /// How far it can scroll.
    fn over(&self) -> f32 {
        (self.content - self.area[3]).max(0.0)
    }

    /// Everything that can be steered to, where it is without scrolling; whether it scrolls.
    fn goals(&self) -> impl Iterator<Item = (Goal, [f32; 4], bool)> + '_ {
        let inside = self.parts.iter().filter_map(|p| match p {
            Part::Goal(g, [x, y, w, h]) => Some((*g, [*x, y + self.area[1], *w, *h], true)),
            _ => None,
        });
        std::iter::once((Goal::Note, self.note, false)).chain(inside).chain(self.footer.iter().map(|(g, r)| (*g, *r, false)))
    }
}

fn moved(p: Part, dx: f32, dy: f32) -> Part {
    match p {
        Part::Line(l, x, y) => Part::Line(l, x + dx, y + dy),
        Part::Item(n, c, x, y) => Part::Item(n, c, x + dx, y + dy),
        Part::Goal(g, [x, y, w, h]) => Part::Goal(g, [x + dx, y + dy, w, h]),
    }
}

/// `packControlsIntoColumns`: full rows in a grid 2 apart, what is left centred below.
fn grid(buttons: &[Button], columns: usize) -> ([f32; 2], Vec<Part>) {
    let full = buttons.len() / columns * columns;
    let (rows, last) = buttons.split_at(full);
    let mut wide = vec![0f32; columns];
    for (i, b) in rows.iter().enumerate() {
        wide[i % columns] = wide[i % columns].max(b.width);
    }
    let rest = last.iter().map(|b| b.width + 2.0).sum::<f32>() - 2.0;
    if !last.is_empty() {
        let each = (rest - 2.0 * (columns - 1) as f32) / columns as f32;
        wide.iter_mut().for_each(|w| *w = w.max(each.floor()));
    }
    let at = |c: usize| wide[..c].iter().sum::<f32>() + 2.0 * c as f32;
    let width = at(columns - 1) + wide[columns - 1];
    let mut parts: Vec<Part> = rows
        .iter()
        .enumerate()
        .map(|(i, b)| {
            let (r, c) = (i / columns, i % columns);
            Part::Goal(Goal::Listed(i), [at(c) + middle(wide[c], b.width), 22.0 * r as f32, b.width, 20.0])
        })
        .collect();
    let mut x = middle(width, rest);
    for (i, b) in last.iter().enumerate() {
        parts.push(Part::Goal(Goal::Listed(full + i), [x, 22.0 * (full / columns) as f32, b.width, 20.0]));
        x += b.width + 2.0;
    }
    ([width, 22.0 * (full / columns + usize::from(!last.is_empty())) as f32 - 2.0], parts)
}

impl Sheet {
    fn new(dialog: Dialog) -> Sheet {
        let focus = if !dialog.inputs.is_empty() {
            Goal::Input(0)
        } else if !dialog.listed.is_empty() {
            Goal::Listed(0)
        } else if !dialog.footer.is_empty() {
            Goal::Footer(0)
        } else {
            Goal::Note
        };
        Sheet { dialog, plan: None, focus, scroll: 0.0, dragged: None }
    }

    /// Goes to whatever is nearest that way, or scrolls where there is something to read between.
    fn steer(&mut self, dx: f32, dy: f32) {
        let Some(plan) = &self.plan else { return };
        let goals: Vec<_> = plan.goals().collect();
        let Some((_, here, inside)) = goals.iter().find(|g| g.0 == self.focus) else { return };
        // The bottom is below all that scrolls, wherever that is now.
        let real = |r: &[f32; 4], inside: bool| if !inside && r[1] > 40.0 { r[1] + plan.over() } else { r[1] };
        let (x, y) = (here[0] + here[2] / 2.0, real(here, *inside) + here[3] / 2.0);
        let next = goals.iter().filter_map(|(g, r, inside)| {
            let top = real(r, *inside);
            let (gx, gy) = (r[0] + r[2] / 2.0, top + r[3] / 2.0);
            let far = (gx - x) * dx + (gy - y) * dy;
            let apart = if dx != 0.0 { (top - y - here[3] / 2.0).max(y - here[3] / 2.0 - top - r[3]) } else { (r[0] - here[0] - here[2]).max(here[0] - r[0] - r[2]) };
            let across = ((gx - x) * dy + (gy - y) * dx).abs();
            (far > 2.0 && (dx == 0.0 || apart < 0.0)).then_some((far + apart.max(0.0) * 2.0 + across * 0.05, *g, *inside, top - plan.area[1], r[3]))
        });
        let next = next.min_by(|a, b| a.0.total_cmp(&b.0));
        let (over, tall) = (plan.over(), plan.area[3]);
        if dy != 0.0 {
            // Words out of sight come first.
            let seen = match next {
                Some((_, _, true, top, h)) => top >= self.scroll - 60.0 && top + h <= self.scroll + tall + 60.0,
                Some(_) | None => if dy > 0.0 { self.scroll >= over } else { self.scroll <= 0.0 },
            };
            if !seen {
                self.scroll = (self.scroll + dy * 27.0).clamp(0.0, over);
                return;
            }
        }
        if let Some((_, g, inside, top, h)) = next {
            self.focus = g;
            if inside {
                self.scroll = self.scroll.min(top).max(top + h - tall).clamp(0.0, over);
            }
        }
    }

    fn slide(&mut self, n: usize, x: f32) {
        let Some(at) = self.plan.as_ref().and_then(|p| p.goals().find(|g| g.0 == Goal::Input(n))).map(|g| g.1) else { return };
        if let Value::Along(v) = &mut self.dialog.inputs[n].value {
            *v = ((x - at[0] - 4.0) / (at[2] - 8.0)).clamp(0.0, 1.0);
        }
    }
}

impl Sheets {
    pub fn new(words: Arc<Words>) -> Sheets {
        Sheets { words, ..Default::default() }
    }

    pub fn is_open(&self) -> bool {
        !self.open.is_empty() || self.waits.is_some()
    }

    /// The level is gone, or something else took the screen.
    pub fn close(&mut self) {
        self.open.clear();
        self.waits = None;
    }

    /// The server takes its dialog back.
    pub fn taken_back(&mut self) {
        if self.waits.take().is_none() {
            self.open.pop();
        }
    }

    /// A dialog by its name.
    fn named(&self, name: &str) -> Option<Tag> {
        let name = if name.contains(':') { name.to_string() } else { format!("minecraft:{name}") };
        let known = self.known.list.iter().find(|d| d.0 == name);
        if let Some((_, Some(tag))) = known {
            return Some(tag.clone());
        }
        // The three the game itself has; servers only name them.
        let (kind, of, key) = match path(&name) {
            "custom_options" => ("dialog_list", "#minecraft:pause_screen_additions", "menu.custom_options"),
            "quick_actions" => ("dialog_list", "#minecraft:quick_actions", "menu.quick_actions"),
            "server_links" => ("server_links", "", "menu.server_links"),
            _ => return None,
        };
        Some(menu::tag(&json!({
            "type": kind, "dialogs": of, "columns": 1, "button_width": 310,
            "title": {"translate": format!("{key}.title")}, "external_title": {"translate": key},
            "exit_action": {"label": {"translate": "gui.back"}, "width": 200},
        })))
    }

    /// The dialogs a tag holds.
    fn tagged(&self, tag: &str) -> Vec<Tag> {
        let name = if tag.contains(':') { tag.to_string() } else { format!("minecraft:{tag}") };
        let ids = self.known.tags.get(&name).map_or(&[][..], |v| v);
        ids.iter().filter_map(|i| self.known.list.get(*i as usize)).filter_map(|d| self.named(&d.0)).collect()
    }

    fn read(&self, what: &Tag) -> Option<Dialog> {
        let tag = match what {
            Tag::String(name) => self.named(&name.to_string_lossy())?,
            t => t.clone(),
        };
        let mut d = Dialog::parse(&tag, &self.words)?;
        let width = number(tag.get("button_width")).unwrap_or(150.0);
        match path(&string(tag.get("type"))?) {
            "dialog_list" => {
                let of = match tag.get("dialogs")? {
                    Tag::String(s) if s.to_string_lossy().starts_with('#') => self.tagged(&s.to_string_lossy()[1..]),
                    Tag::List(all) => all.iter().filter_map(|t| if let Tag::String(s) = t { self.named(&s.to_string_lossy()) } else { Some(t.clone()) }).collect(),
                    one => vec![one.clone()],
                };
                d.listed = of.into_iter().filter_map(|t| Some(Button::plain(self.outside(&t)?, width, Some(Click::Dialog(t))))).collect();
            }
            "server_links" => {
                const KNOWN: [&str; 10] = ["report_bug", "community_guidelines", "support", "status", "feedback", "community", "website", "forums", "news", "announcements"];
                let links = self.known.links.iter().map(|l| {
                    let label = match &l.kind {
                        ServerLinkKind::Known(i) => self.word(&format!("known_server_link.{}", KNOWN.get(*i as usize).unwrap_or(&"website"))),
                        ServerLinkKind::Custom(t) => rich(t, &self.words),
                    };
                    Button::plain(label, width, Some(Click::Url(l.link.clone())))
                });
                d.listed = links.collect();
            }
            _ => {}
        }
        Some(d)
    }

    fn word(&self, key: &str) -> String {
        self.words.get(key).cloned().unwrap_or_else(|| key.into())
    }

    /// What a button that opens it says.
    fn outside(&self, dialog: &Tag) -> Option<String> {
        let d = self.read(dialog)?;
        Some(d.outside.unwrap_or(d.title))
    }

    /// The game menu's button, as PauseScreen chooses it: the one dialog the server adds, the list of
    /// several, or its links.
    fn addition(&self) -> Option<Tag> {
        let mut added = self.tagged("pause_screen_additions");
        match added.len() {
            0 => (!self.known.links.is_empty()).then(|| Tag::String("server_links".into())),
            1 => added.pop(),
            _ => Some(Tag::String("custom_options".into())),
        }
    }

    pub fn pause_button(&self) -> Option<String> {
        self.outside(&self.addition()?)
    }

    pub fn open_addition(&mut self) {
        if let Some(d) = self.addition() {
            self.show(&d);
        }
    }

    /// The quick actions, if the server has any; whether it has.
    pub fn open_quick(&mut self) -> bool {
        let mut quick = self.tagged("quick_actions");
        match quick.len() {
            0 => return false,
            1 => self.show(&quick.remove(0)),
            _ => self.show(&Tag::String("quick_actions".into())),
        }
        true
    }

    pub fn show(&mut self, what: &Tag) {
        match self.read(what) {
            Some(d) => {
                self.waits = None;
                self.open.push(Sheet::new(d));
            }
            None => say!("a dialog that can't be read: {what:?}"),
        }
    }

    /// A dialog of our own.
    /// Where a link goes, for opening elsewhere (ConfirmLinkScreen).
    pub fn link(&mut self, url: &str) {
        let done = Button::plain(self.word("gui.done"), 150.0, None);
        self.own("Open this on another device".into(), format!("\n§n{url}§r\n\n§7The Wii U can't open web pages from inside the game."), vec![done]);
    }

    fn own(&mut self, title: String, text: String, footer: Vec<Button>) {
        let dialog = Dialog {
            title,
            outside: None,
            escapes: true,
            after: After::Close,
            body: vec![Body::Text(text, 360.0, Vec::new())],
            inputs: Vec::new(),
            listed: Vec::new(),
            columns: 1,
            cancel: Some(footer.len() - 1),
            footer,
            foot: 33.0,
        };
        let mut sheet = Sheet::new(dialog);
        sheet.focus = Goal::Footer(sheet.dialog.footer.len() - 1);
        self.open.push(sheet);
    }

    /// Something was pressed on the top one, and may close it.
    fn run(&mut self, click: Option<Click>, after: After) -> Option<Wish> {
        if after != After::Stay {
            self.open.pop();
        }
        if after == After::Wait {
            self.waits = Some(Instant::now());
        }
        match click {
            Some(Click::Command(c)) => Some(Wish::Command(c.strip_prefix('/').unwrap_or(&c).into())),
            Some(Click::Custom(id, payload)) => Some(Wish::Custom(id, payload)),
            Some(Click::Leave) => Some(Wish::Leave),
            Some(Click::Dialog(d)) => {
                self.show(&d);
                Some(Wish::Clicked)
            }
            Some(Click::Url(url)) => {
                self.link(&url);
                Some(Wish::Clicked)
            }
            Some(Click::Other | Click::Page(_)) | None => Some(Wish::Clicked),
        }
    }

    /// Something was pressed in a book.
    pub fn press(&mut self, click: Click) -> Option<Wish> {
        self.run(Some(click), After::Stay)
    }

    /// What was typed for the field the player is on.
    pub fn typed(&mut self, text: String) {
        if let Some(s) = self.open.last_mut()
            && let Goal::Input(i) = s.focus
        {
            s.dialog.inputs[i].value = Value::Text(text);
        }
    }

    pub fn input(&mut self, c: &Controls, dt: f32) -> Option<Wish> {
        if let Some(since) = self.waits {
            let ready = since.elapsed().as_secs() >= 5;
            let touched = c.touch.is_some_and(|(x, y)| (WIDTH / 2.0 - 100.0..WIDTH / 2.0 + 100.0).contains(&x) && (HEIGHT / 2.0..HEIGHT / 2.0 + 20.0).contains(&y));
            if ready && (c.a || c.b || touched) {
                self.waits = None;
                return Some(Wish::Clicked);
            }
            return None;
        }
        let s = self.open.last_mut()?;
        let plan = s.plan.as_ref()?;
        if c.right_stick.1.abs() > 0.2 {
            s.scroll = (s.scroll - c.right_stick.1 * dt * 240.0).clamp(0.0, plan.over());
        }
        let mut press = c.a;
        if let Some((x, y)) = c.touch {
            let inside_area = (plan.area[1]..plan.area[1] + plan.area[3]).contains(&y);
            let hit = plan.goals().find(|(_, r, inside)| {
                let top = if *inside { r[1] - s.scroll } else { r[1] };
                (!*inside || inside_area) && (r[0]..r[0] + r[2]).contains(&x) && (top..top + r[3]).contains(&y)
            });
            if let Some((goal, ..)) = hit {
                s.focus = goal;
                press = true;
            }
        }
        match (c.finger, s.focus) {
            (None, _) => s.dragged = None,
            (Some((x, _)), Goal::Input(n)) if s.dragged == Some(n) || (c.touch.is_some() && press && matches!(s.dialog.inputs[n].value, Value::Along(_))) => {
                s.dragged = Some(n);
                s.slide(n, x);
                return None;
            }
            _ => {}
        }
        for (go, dx, dy) in [(c.left, -1.0, 0.0), (c.right, 1.0, 0.0), (c.up, 0.0, -1.0), (c.down, 0.0, 1.0)] {
            if go {
                if let Goal::Input(n) = s.focus
                    && dx != 0.0
                    && s.dialog.inputs[n].nudge(dx)
                {
                    continue;
                }
                s.steer(dx, dy);
            }
        }
        if c.b {
            if !s.dialog.escapes {
                return None;
            }
            let click = s.dialog.cancel.and_then(|i| s.dialog.footer[i].action.as_ref()).map(|a| s.dialog.click(a));
            return self.run(click, After::Close);
        }
        if !press {
            return None;
        }
        let after = s.dialog.after;
        let pressed = |d: &Dialog, b: &Button| b.action.as_ref().map(|a| d.click(a));
        match s.focus {
            Goal::Note => {
                let (title, text) = (self.word("menu.custom_screen_info.title"), self.word("menu.custom_screen_info.contents"));
                let leave = Button::plain(self.word("menu.custom_screen_info.disconnect"), 150.0, Some(Click::Leave));
                let back = Button::plain(self.word("gui.back"), 150.0, None);
                self.own(title, text, vec![leave, back]);
                Some(Wish::Clicked)
            }
            Goal::Word(n, i) => {
                let Body::Text(_, _, clicks) = &s.dialog.body[n] else { return None };
                let click = clicks[i].1.clone();
                self.run(Some(click), after)
            }
            Goal::Listed(i) => {
                let click = pressed(&s.dialog, &s.dialog.listed[i]);
                self.run(click, after)
            }
            Goal::Footer(i) => {
                let click = pressed(&s.dialog, &s.dialog.footer[i]);
                self.run(click, after)
            }
            Goal::Input(i) => {
                let input = &mut s.dialog.inputs[i];
                match (&input.control, &mut input.value) {
                    (Control::Text { label, most, .. }, Value::Text(t)) => Some(Wish::Type(label.clone().unwrap_or_default(), t.clone(), *most)),
                    (_, Value::On(v)) => {
                        *v ^= true;
                        Some(Wish::Clicked)
                    }
                    (_, Value::Chosen(_)) => {
                        input.nudge(1.0);
                        Some(Wish::Clicked)
                    }
                    _ => None,
                }
            }
        }
    }

    /// Draws the top one; `items` knows items by their names.
    pub fn draw(&mut self, c: &mut Canvas, items: &[crate::pack::Item]) {
        c.rect(0.0, 0.0, WIDTH, HEIGHT, [0, 0, 0, 120]);
        if let Some(since) = self.waits {
            c.centred(&self.word("gui.waitingForResponse.title"), HEIGHT / 2.0 - 30.0, WHITE);
            let s = since.elapsed().as_secs();
            if s >= 1 {
                let label = if s >= 5 { self.word("gui.back") } else { horizon_protocol::text::format_java(&self.word("gui.waitingForResponse.button.inactive"), &[(5 - s).to_string()]) };
                c.push_button(&label, [WIDTH / 2.0 - 100.0, HEIGHT / 2.0, 200.0, 20.0], s >= 5, s >= 5);
            }
            return;
        }
        let Some(s) = self.open.last_mut() else { return };
        let plan = s.plan.get_or_insert_with(|| Plan::new(&s.dialog, c));
        s.scroll = s.scroll.min(plan.over());
        c.text(&s.dialog.title, plan.title, 12.0, WHITE);
        let [x, y, ..] = plan.note;
        c.sprite(if s.focus == Goal::Note { "dialog/warning_button_highlighted" } else { "dialog/warning_button" }, x, y);
        let [ax, ay, aw, ah] = plan.area;
        let up = ay - s.scroll;
        let mut tip = None;
        let mut button = |c: &mut Canvas, b: &Button, at: [f32; 4], here: bool| {
            c.push_button(&b.label, at, here, true);
            if here && let Some(t) = &b.tooltip {
                tip = Some((t.clone(), at));
            }
        };
        c.clip(Some([0.0, ay, WIDTH, ay + ah]));
        for p in &plan.parts {
            match p {
                Part::Line(l, x, y) => c.text(l, *x, y + up, WHITE),
                Part::Item(name, count, x, y) => {
                    let item = items.iter().position(|i| i.key == *name).unwrap_or(0) as i32;
                    c.item(ui::Stack::plain(item, *count), *x, y + up);
                }
                Part::Goal(g, [x, y, w, h]) => {
                    let (at, here) = ([*x, y + up, *w, *h], *g == s.focus);
                    match g {
                        Goal::Listed(i) => button(c, &s.dialog.listed[*i], at, here),
                        Goal::Word(..) if here => c.outline(at, WHITE),
                        Goal::Input(i) => draw_input(c, &s.dialog.inputs[*i], at, here, &self.words),
                        _ => {}
                    }
                }
            }
        }
        c.clip(None);
        if plan.over() > 0.0 {
            let h = (ah * ah / plan.content).clamp(32f32.min(ah), ah).floor();
            c.stretched("widget/scroller_background", ax + aw - 2.0, ay, 6.0, ah, WHITE);
            c.stretched("widget/scroller", ax + aw - 2.0, (ay + (ah - h) * s.scroll / plan.over()).floor(), 6.0, h, WHITE);
        }
        for (g, at) in &plan.footer {
            if let Goal::Footer(i) = g {
                button(c, &s.dialog.footer[*i], *at, *g == s.focus);
            }
        }
        if s.focus == Goal::Note {
            tip = self.words.get("menu.custom_screen_info.tooltip").map(|t| (t.clone(), plan.note));
        }
        if let Some((text, [x, y, w, h])) = tip {
            let lines = c.wrap(&text, 170.0);
            c.tooltip(&lines, x + w / 2.0 - 12.0, y + h + 18.0);
        }
    }
}

fn draw_input(c: &mut Canvas, i: &Input, at: [f32; 4], here: bool, words: &Words) {
    let [x, y, w, h] = at;
    match (&i.control, &i.value) {
        (Control::Text { .. }, Value::Text(t)) => {
            c.stretched(if here { "widget/text_field_highlighted" } else { "widget/text_field" }, x, y, w, h, WHITE);
            if h > 20.0 {
                for (n, l) in c.wrap(t, w - 8.0).iter().take(((h - 8.0) / 9.0) as usize).enumerate() {
                    c.text(l, x + 4.0, y + 4.0 + n as f32 * 9.0, [224, 224, 224, 255]);
                }
            } else {
                let mut shown = t.as_str();
                while c.width(shown) > w - 8.0 {
                    shown = &shown[shown.chars().next().map_or(0, char::len_utf8)..];
                }
                c.text(shown, x + 4.0, y + 6.0, [224, 224, 224, 255]);
            }
        }
        (Control::Check { label, .. }, Value::On(v)) => {
            let name = ["widget/checkbox", "widget/checkbox_highlighted", "widget/checkbox_selected", "widget/checkbox_selected_highlighted"][usize::from(*v) * 2 + usize::from(here)];
            c.stretched(name, x, y, 17.0, 17.0, WHITE);
            c.text(label, x + 21.0, y + 4.0, WHITE);
        }
        (_, Value::Along(v)) => c.push_slider(&i.says(words), at, *v, here),
        _ => c.push_button(&i.says(words), at, here, true),
    }
}
