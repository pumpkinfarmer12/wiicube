//! What a message or command being typed can go on with (CommandSuggestions), and what was said before.

use std::sync::Arc;

use horizon_protocol::buf::{Reader, Writer};
use horizon_protocol::ids::play::serverbound;
use horizon_protocol::packets::play::{ARGUMENT_TYPES, CommandNode, Commands, Serverbound};

use crate::talk;
use crate::ui::Color;

const RED: Color = [255, 85, 85, 255];
const GREY: Color = [170, 170, 170, 255];
/// Arguments, one after another.
const COLORS: [Color; 5] = [[85, 255, 255, 255], [255, 255, 85, 255], [85, 255, 85, 255], [255, 85, 255, 255], [255, 170, 0, 255]];

#[derive(Default)]
pub struct Suggest {
    pub tree: Option<Arc<Commands>>,
    /// What else the server wants offered in messages.
    extra: Vec<String>,
    /// What was said, the last at the end.
    pub said: Vec<String>,
    /// The text it was last asked about, and what came of it.
    text: String,
    asked: i32,
    pub aid: Aid,
}

/// Help with a text.
#[derive(Clone, Default)]
pub struct Aid {
    /// Another whenever any of it changes.
    pub version: u32,
    /// Where the word begins that one of these takes the place of, and where it ends.
    pub from: usize,
    pub to: usize,
    pub list: Vec<String>,
    /// What belongs there, when there is nothing to choose from.
    pub usage: String,
    /// The colours of its parts: from where on each goes.
    pub colors: Vec<(usize, Color)>,
}

/// Where a command's end is in the tree.
struct Place<'a> {
    from: usize,
    next: Vec<&'a CommandNode>,
    colors: Vec<(usize, Color)>,
}

fn parser(n: &CommandNode) -> &'static str {
    n.parser.as_ref().and_then(|p| ARGUMENT_TYPES.get(usize::try_from(p.0).ok()?)).copied().unwrap_or("")
}

/// How long an argument is at the start of `text`; none if it goes to the end.
fn length(n: &CommandNode, text: &str) -> Option<usize> {
    let words = match parser(n) {
        "minecraft:message" => return None,
        // StringArgumentType.StringType: the last is everything.
        "brigadier:string" if n.parser.as_ref().is_some_and(|p| p.1 == [2]) => return None,
        "minecraft:block_pos" | "minecraft:vec3" => 3,
        "minecraft:column_pos" | "minecraft:vec2" | "minecraft:rotation" => 2,
        _ => 1,
    };
    let mut at = 0;
    for i in 0..words {
        at += talk::word(&text[at..]);
        if i + 1 < words {
            if at == text.len() {
                return None;
            }
            at += 1;
        }
    }
    Some(at)
}

fn find<'a>(tree: &'a Commands, command: &str) -> Place<'a> {
    let node = |i: i32| usize::try_from(i).ok().and_then(|i| tree.nodes.get(i));
    let children = |n: &'a CommandNode| -> Vec<&'a CommandNode> { n.redirect.and_then(node).unwrap_or(n).children.iter().filter_map(|i| node(*i)).collect() };
    let mut here = Place { from: 0, next: node(tree.root).map(children).unwrap_or_default(), colors: Vec::new() };
    let mut argument = 0;
    while here.from < command.len() {
        let rest = &command[here.from..];
        let word = talk::word(rest);
        let literal = here.next.iter().find(|n| n.kind == 1 && n.name == rest[..word]).map(|n| (*n, Some(word)));
        let Some((n, long)) = literal.or_else(|| here.next.iter().find(|n| n.kind == 2).map(|n| (*n, length(n, rest)))) else {
            // Nothing starts like this: wrong, and what could stand there is still offered.
            let begun = word == rest.len() && here.next.iter().any(|n| n.name.starts_with(rest));
            here.colors.push((here.from, if begun { GREY } else { RED }));
            if word < rest.len() {
                here.next.clear();
            }
            return here;
        };
        here.colors.push((here.from, if n.kind == 1 { GREY } else { COLORS[argument % COLORS.len()] }));
        argument += usize::from(n.kind == 2);
        let Some(end) = long.filter(|l| *l < rest.len()) else { return here };
        here.from += end + 1;
        here.next = children(n);
    }
    here
}

/// CommandDispatcher.getSmartUsage, as far as it goes on in one way.
fn usage(tree: &Commands, n: &CommandNode) -> String {
    let mut out = format!("<{}>", n.name);
    let (mut n, mut open) = (n, 0);
    for _ in 0..6 {
        let next: Vec<&CommandNode> = n.children.iter().filter_map(|i| tree.nodes.get(usize::try_from(*i).ok()?)).collect();
        let shown = |k: &CommandNode| if k.kind == 2 { format!("<{}>", k.name) } else { k.name.clone() };
        if next.is_empty() {
            break;
        }
        out.push(' ');
        if n.executable {
            out.push('[');
            open += 1;
        }
        if let [one] = next[..] {
            out += &shown(one);
            n = one;
            continue;
        }
        out += &format!("({})", next.iter().take(6).map(|k| shown(k)).collect::<Vec<_>>().join("|"));
        break;
    }
    out + &"]".repeat(open)
}

impl Suggest {
    /// Another server, other commands.
    pub fn clear(&mut self) {
        (self.tree, self.extra) = (None, Vec::new());
        self.forget();
    }

    /// Nothing is being typed.
    pub fn forget(&mut self) {
        (self.text, self.aid) = (String::new(), Aid { version: self.aid.version + 1, ..Aid::default() });
        self.asked += 1;
    }

    /// CustomChatCompletions: more, fewer or others.
    pub fn complete(&mut self, action: i32, entries: Vec<String>) {
        match action {
            0 => self.extra.extend(entries),
            1 => self.extra.retain(|e| !entries.contains(e)),
            _ => self.extra = entries,
        }
    }

    pub fn say(&mut self, text: &str) {
        if self.said.last().is_none_or(|l| l != text) {
            self.said.push(text.into());
        }
        if self.said.len() > 100 {
            self.said.remove(0);
        }
    }

    /// Looks at a text anew; gives a question for the server, if only it knows more.
    pub fn look(&mut self, text: &str, people: impl Iterator<Item = String>) -> Option<Serverbound> {
        if self.text == text {
            return None;
        }
        self.text = text.into();
        self.asked += 1;
        let version = self.aid.version + 1;
        let old = std::mem::replace(&mut self.aid, Aid { version, ..Aid::default() });
        let Some(command) = text.strip_prefix('/') else {
            // A name that is begun.
            let from = text.rfind(char::is_whitespace).map_or(0, |i| i + text[i..].chars().next().map_or(1, char::len_utf8));
            let begun = text[from..].to_lowercase();
            if !begun.is_empty() {
                let mut list: Vec<String> = people.chain(self.extra.iter().cloned()).filter(|n| n.to_lowercase().starts_with(&begun) && n[..] != text[from..]).collect();
                list.sort_by_key(|n| n.to_lowercase());
                list.dedup();
                self.aid = Aid { from, to: text.len(), list, version, ..Aid::default() };
            }
            return None;
        };
        let tree = self.tree.clone()?;
        let here = find(&tree, command);
        let begun = &command[here.from..];
        let low = begun.to_lowercase();
        let mut list: Vec<String> = here.next.iter().filter(|n| n.kind == 1 && n.name != begun && n.name.to_lowercase().starts_with(&low)).map(|n| n.name.clone()).collect();
        list.sort_by_key(|n| n.to_lowercase());
        let arguments = here.next.iter().filter(|n| n.kind == 2);
        self.aid = Aid {
            version,
            from: here.from + 1,
            to: text.len(),
            usage: arguments.clone().map(|n| usage(&tree, n)).collect::<Vec<_>>().join("   "),
            colors: here.colors.iter().map(|c| (c.0 + 1, c.1)).collect(),
            list,
        };
        arguments.clone().next()?;
        // Until it answers, what still fits stays.
        if self.aid.list.is_empty() && old.from == self.aid.from {
            self.aid.list = old.list.into_iter().filter(|n| *n != begun && n.to_lowercase().contains(&low)).collect();
        }
        let mut w = Writer::new();
        w.varint(self.asked);
        w.string(text);
        Some(Serverbound::Unknown(serverbound::COMMAND_SUGGESTION, w.data))
    }

    /// CommandSuggestions: the server's answer.
    pub fn answer(&mut self, body: &[u8]) {
        let mut r = Reader::new(body);
        let mut read = || -> horizon_protocol::Result<_> {
            let (id, from, long) = (r.varint()?, r.varint()?, r.varint()?);
            let n = r.count(r.remaining())?;
            let mut list = Vec::new();
            for _ in 0..n {
                list.push(r.string(32767)?);
                if r.bool()? {
                    r.nbt()?;
                }
            }
            Ok((id, from as usize, long as usize, list))
        };
        let Ok((id, from, long, mut list)) = read() else { return };
        // Places are counted in Java's letters.
        let at = |n: usize| self.text.char_indices().scan(0, |k, (i, c)| Some((i, std::mem::replace(k, *k + c.len_utf16())))).find(|p| p.1 >= n).map_or(self.text.len(), |p| p.0);
        let (from, to) = (at(from), at(from + long));
        if id != self.asked || from > to {
            return;
        }
        list.retain(|n| *n != self.text[from..to]);
        (self.aid.from, self.aid.to, self.aid.list) = (from, to, list);
        self.aid.version += 1;
    }
}
