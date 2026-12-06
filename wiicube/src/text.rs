//! Messages as the server sends them (text components) into lines with Java's formatting codes,
//! which the canvas draws: colours, bold, italics and the rest.

use std::collections::HashMap;
use std::sync::RwLock;

use horizon_core::nbt::Tag;
use horizon_protocol::text::format_java;

use crate::controls::{self, Action, Binds};
use crate::dialog::Click;

pub type Words = HashMap<String, String>;

/// Words that do something when pressed, or say something when pointed at.
#[derive(Clone, Debug)]
pub struct Pressed {
    pub click: Option<Click>,
    pub hover: Option<String>,
}

/// Marks of [`marked`] are codes from here on: nobody else has a use for them.
const MARKS: u32 = 0xE000;

/// Which mark a code is, if one.
pub fn mark(code: char) -> Option<usize> {
    (MARKS..0xF8FF).contains(&(code as u32)).then(|| (code as u32 - MARKS) as usize)
}

/// The player's buttons, for messages that name them.
pub static BINDS: RwLock<Option<Binds>> = RwLock::new(None);

/// The button for what Java calls a key mapping.
fn bound(key: &str) -> Option<&'static str> {
    let a = match key.strip_prefix("key.")? {
        "jump" => Action::Jump,
        "sneak" => Action::Sneak,
        "sprint" => Action::Sprint,
        "attack" => Action::Attack,
        "use" => Action::Use,
        "pickItem" => Action::Pick,
        "drop" => Action::Drop,
        "swapOffhand" => Action::Swap,
        "inventory" => Action::Inventory,
        "chat" | "command" => Action::Chat,
        "playerlist" => Action::Players,
        "togglePerspective" => Action::Perspective,
        "quickActions" => Action::Quick,
        "forward" | "back" | "left" | "right" => return Some("Left Stick"),
        "advancements" => return Some("+"),
        _ => return None,
    };
    Some(controls::name(BINDS.read().ok()?.as_ref()?.of(a)))
}

/// The styles in force, as codes.
#[derive(Clone, Default)]
struct Style {
    color: String,
    on: [bool; 5],
    mark: Option<char>,
    marks: bool,
}

impl Style {
    fn codes(&self) -> String {
        let mut s = String::from("§r");
        s += &self.color;
        for (on, c) in self.on.iter().zip(["§l", "§o", "§n", "§m", "§k"]) {
            if *on {
                s += c;
            }
        }
        if let Some(m) = self.mark {
            s.push('§');
            s.push(m);
        }
        s
    }
}

const COLORS: [&str; 16] = [
    "black", "dark_blue", "dark_green", "dark_aqua", "dark_red", "dark_purple", "gold", "gray", "dark_gray", "blue", "green", "aqua", "red", "light_purple", "yellow", "white",
];

fn string(t: &Tag) -> Option<String> {
    match t {
        Tag::String(s) => Some(s.to_string_lossy().to_string()),
        _ => None,
    }
}

/// A component as one line (or several, where it has line ends).
pub fn rich(tag: &Tag, words: &Words) -> String {
    let mut out = String::new();
    append(tag, words, &Style::default(), &mut out, 0, &mut Vec::new());
    // Nothing but plain text needs no codes.
    if out.matches('§').count() == out.matches("§r").count() { out.replace("§r", "") } else { out }
}

/// As [`rich`], in a colour and perhaps italics where it says nothing else.
pub fn rich_in(tag: &Tag, words: &Words, color: char, italic: bool) -> String {
    let style = Style { color: format!("§{color}"), on: [false, italic, false, false, false], ..Style::default() };
    let mut out = style.codes();
    append(tag, words, &style, &mut out, 0, &mut Vec::new());
    out
}

/// As [`rich`], with a code before everything that can be pressed or pointed at ([`mark`]).
pub fn marked(tag: &Tag, words: &Words, marks: &mut Vec<Pressed>) -> String {
    let mut out = String::new();
    append(tag, words, &Style { marks: true, ..Style::default() }, &mut out, 0, marks);
    out
}

fn append(tag: &Tag, words: &Words, outer: &Style, out: &mut String, depth: usize, marks: &mut Vec<Pressed>) {
    if depth > 32 || out.len() > 8192 {
        return;
    }
    match tag {
        Tag::List(items) => {
            for i in items {
                append(i, words, outer, out, depth + 1, marks);
            }
        }
        Tag::Compound(_) => {
            let mut style = outer.clone();
            if let Some(c) = tag.get("color").and_then(string) {
                style.color = match COLORS.iter().position(|n| *n == c) {
                    Some(i) => format!("§{i:x}"),
                    None if c.len() == 7 => format!("§{c}"),
                    None => String::new(),
                };
            }
            for (on, k) in style.on.iter_mut().zip(["bold", "italic", "underlined", "strikethrough", "obfuscated"]) {
                if let Some(Tag::Byte(b)) = tag.get(k) {
                    *on = *b != 0;
                }
            }
            if style.marks && (tag.get("click_event").is_some() || tag.get("hover_event").is_some()) {
                let hover = tag.get("hover_event").filter(|h| h.get("action").and_then(string).is_some_and(|a| a.ends_with("show_text"))).and_then(|h| h.get("value"));
                style.mark = char::from_u32(MARKS + marks.len() as u32);
                marks.push(Pressed { click: tag.get("click_event").and_then(Click::of), hover: hover.map(|h| rich(h, words)) });
            }
            *out += &style.codes();
            if let Some(text) = tag.get("text").and_then(string) {
                *out += &text;
            } else if let Some(value) = tag.get("") {
                append(value, words, &style, out, depth + 1, marks);
            } else if let Some(key) = tag.get("translate").and_then(string) {
                let args: Vec<String> = match tag.get("with") {
                    Some(Tag::List(args)) => args
                        .iter()
                        .map(|a| {
                            let mut s = String::new();
                            append(a, words, &style, &mut s, depth + 1, marks);
                            s + &style.codes()
                        })
                        .collect(),
                    _ => Vec::new(),
                };
                let pattern = words.get(&key).cloned().or_else(|| tag.get("fallback").and_then(string)).unwrap_or(key);
                *out += &format_java(&pattern, &args);
            } else if let Some(key) = tag.get("keybind").and_then(string) {
                *out += &bound(&key).map(str::to_string).or_else(|| words.get(&key).cloned()).unwrap_or(key);
            } else if let Some(key) = tag.get("selector").and_then(string) {
                *out += &key;
            }
            if let Some(Tag::List(extra)) = tag.get("extra") {
                for e in extra {
                    append(e, words, &style, out, depth + 1, marks);
                }
            }
            *out += &outer.codes();
        }
        other => *out += &horizon_protocol::text::plain(other, &HashMap::new()),
    }
}

/// A number as Java writes levels: I, II, ... and figures above ten.
pub fn roman(n: i32) -> String {
    match n {
        1..=10 => ["I", "II", "III", "IV", "V", "VI", "VII", "VIII", "IX", "X"][n as usize - 1].into(),
        _ => n.to_string(),
    }
}
