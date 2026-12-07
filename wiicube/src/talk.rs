//! What the player says, signed where there are keys for it (ClientPacketListener's secure chat), and
//! which of the others' messages were seen, which a server keeps count of. On a thread of its own:
//! signing takes this processor a good part of a second.

use std::sync::Arc;

use horizon_protocol::crypto::random_bytes;
use horizon_protocol::packets::play::{self, ARGUMENT_TYPES, Serverbound};
use horizon_protocol::secure_chat::{Body, Encoder, LastSeenTracker, Signature, SignatureCache, signature};

use crate::account::{self, Keys};
use crate::net::{self, Outbox};
use crate::queue::{self, Sender};
use crate::{secure, sys};

pub enum Word {
    Say(String),
    Command(String),
    /// A command a click asked for (a book, a sign, a dialog): never signed, so that no server can
    /// make the player sign a message they didn't type (ClientPacketListener.sendUnattendedCommand).
    Clicked(String),
    /// Somebody's message: what it was signed with, and those its sender had seen.
    Heard(Option<Vec<u8>>, Vec<(i32, Option<Vec<u8>>)>),
    Deleted((i32, Option<Vec<u8>>)),
    /// The server's commands.
    Commands(Arc<play::Commands>),
}

struct Talk {
    outbox: Outbox,
    /// Whether the server checks accounts, and the player is the account's: else there is nobody to sign for.
    checks: bool,
    signer: Option<(Arc<Keys>, Encoder)>,
    seen: LastSeenTracker,
    cache: SignatureCache,
    commands: Option<Arc<play::Commands>>,
    /// When something was said last.
    last: i64,
}

/// Starts talking on a connection; it ends when nobody has anything to say any more.
pub fn start(outbox: Outbox, checks: bool) -> Sender<Word> {
    let (tx, words) = queue::channel();
    let _ = crate::sys::thread("talk").spawn(move || {
        sys::place(sys::Core::Workers, 17);
        let mut t = Talk { outbox, checks, signer: None, seen: LastSeenTracker::default(), cache: SignatureCache::default(), commands: None, last: 0 };
        t.sign_up();
        for word in words {
            // Asks the services, so not while at work.
            if matches!(word, Word::Say(_) | Word::Command(_)) {
                t.sign_up();
            }
            let _work = sys::work();
            t.take(word);
        }
    });
    tx
}

fn random<const N: usize>() -> [u8; N] {
    let mut b = [0; N];
    let _ = random_bytes(&mut b);
    b
}

impl Talk {
    /// Gets keys (or new ones, when theirs is over), and tells the server.
    fn sign_up(&mut self) {
        if !self.checks || self.signer.as_ref().is_some_and(|(k, _)| k.until > secure::now()) {
            return;
        }
        let Some((uuid, keys)) = account::keys() else { return };
        let _work = sys::work();
        // UUID.randomUUID.
        let session = u128::from_be_bytes(random()) & !(0xF000 << 64) & !(3 << 62) | 0x4000 << 64 | 2 << 62;
        let p = play::ChatSessionUpdate { session, expires_at: keys.shown.expires_at, key: keys.shown.key.clone(), key_signature: keys.shown.signature.clone() };
        net::send(&self.outbox, &Serverbound::ChatSessionUpdate(p));
        self.signer = Some((keys, Encoder::new(uuid, session)));
    }

    /// Now, and never before what was said last: the clock may have been put right in between.
    fn time(&mut self) -> i64 {
        self.last = secure::now().max(self.last);
        self.last
    }

    fn take(&mut self, word: Word) {
        match word {
            Word::Say(message) => {
                let (timestamp, salt) = (self.time(), i64::from_be_bytes(random()));
                let seen = self.seen.update();
                let signature = self.sign(&message, timestamp, salt, &seen.last_seen);
                net::send(&self.outbox, &Serverbound::Chat(play::Chat { message, timestamp, salt, signature, last_seen: seen.update }));
            }
            Word::Command(command) => {
                let signed = self.commands.as_ref().map_or(Vec::new(), |c| arguments(c, &command));
                if signed.is_empty() {
                    net::send(&self.outbox, &Serverbound::ChatCommand(play::ChatCommand { command }));
                    return;
                }
                let (timestamp, salt) = (self.time(), i64::from_be_bytes(random()));
                let seen = self.seen.update();
                let arguments = signed.into_iter().filter_map(|(name, text)| Some((name, self.sign(&text, timestamp, salt, &seen.last_seen)?))).collect();
                net::send(&self.outbox, &Serverbound::ChatCommandSigned(play::ChatCommandSigned { command, timestamp, salt, arguments, last_seen: seen.update }));
            }
            Word::Clicked(command) => {
                if self.commands.as_ref().is_some_and(|c| !arguments(c, &command).is_empty()) {
                    crate::say!("a click asked for a command that needs signing: not sent");
                    return;
                }
                net::send(&self.outbox, &Serverbound::ChatCommand(play::ChatCommand { command }));
            }
            Word::Heard(signed, seen) => {
                let Some(s) = signed.as_deref().and_then(signature) else { return };
                let seen: Vec<Signature> = seen.iter().filter_map(|p| self.cache.unpack(p)).collect();
                self.cache.push(&seen, Some(&s));
                if self.seen.add_pending(&s, true) && self.seen.offset() > 64 {
                    net::send(&self.outbox, &Serverbound::ChatAck(play::ChatAck { offset: self.seen.take_offset() }));
                }
            }
            Word::Deleted(which) => {
                if let Some(s) = self.cache.unpack(&which) {
                    self.seen.ignore_pending(&s);
                }
            }
            // Nothing is signed where nobody checks who it is.
            Word::Commands(c) => self.commands = Some(c).filter(|_| self.checks),
        }
    }

    fn sign(&mut self, content: &str, timestamp: i64, salt: i64, last_seen: &[Signature]) -> Option<Vec<u8>> {
        let (keys, encoder) = self.signer.as_mut()?;
        encoder.sign(&keys.own, &Body { content, timestamp, salt, last_seen }).map(|s| s.to_vec())
    }
}

/// A command's words that are somebody's message (SignableCommand): the argument's name and what it
/// is. Such an argument always goes to the end; before it stand names, players and the like, a word
/// each.
fn arguments(c: &play::Commands, command: &str) -> Vec<(String, String)> {
    let node = |i: i32| usize::try_from(i).ok().and_then(|i| c.nodes.get(i));
    let (mut here, mut rest) = (node(c.root), command);
    for _ in 0..64 {
        let Some(n) = here else { break };
        // ArgumentVisitor: `execute ... run` begins a whole other command, which nobody signs.
        if n.redirect == Some(c.root) {
            break;
        }
        // An alias has the other's arguments.
        let n = n.redirect.and_then(node).unwrap_or(n);
        let word = &rest[..word(rest)];
        let children = || n.children.iter().filter_map(|i| node(*i));
        let next = match children().find(|k| k.kind == 1 && k.name == word) {
            Some(k) => k,
            None => {
                let Some(k) = children().find(|k| k.kind == 2) else { break };
                if k.parser.as_ref().and_then(|p| ARGUMENT_TYPES.get(p.0 as usize)) == Some(&"minecraft:message") {
                    return if rest.is_empty() { Vec::new() } else { vec![(k.name.clone(), rest.into())] };
                }
                k
            }
        };
        (here, rest) = (Some(next), rest[word.len()..].strip_prefix(' ').unwrap_or(""));
    }
    Vec::new()
}

/// How long the first word is: what is in quotes or brackets belongs together.
pub fn word(text: &str) -> usize {
    let (mut quote, mut deep, mut skip) = (None, 0, false);
    for (i, ch) in text.char_indices() {
        match (quote, ch) {
            _ if skip => skip = false,
            (Some(_), '\\') => skip = true,
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(ch),
            (None, '[' | '{') => deep += 1,
            (None, ']' | '}') => deep -= 1,
            (None, ' ') if deep <= 0 => return i,
            _ => {}
        }
    }
    text.len()
}
