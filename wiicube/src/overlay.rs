//! What lies over the world while playing, as Java's Gui draws it: hearts, armour, food, air, levels,
//! the hotbar, effects, titles, boss bars, the sidebar, the list of players and chat.

use std::collections::{HashMap, VecDeque};
use std::time::Instant;

use horizon_core::nbt::Tag;
use horizon_protocol::entity_data::Value;
use horizon_protocol::packets::play::{self, BossAction, NumberFormat};

use crate::locator::{self, Waypoints};
use crate::screen::{HOTBAR, Names, OFF_HAND, Screens, seen};
use crate::sys::Config;
use crate::text::{Words, rich, roman};
use crate::ui::{self, Canvas, HEIGHT, WHITE, WIDTH};

/// `minecraft:mob_effect`'s numbers for those that change how things look or work.
pub mod effect {
    pub const HASTE: i32 = 2;
    pub const FATIGUE: i32 = 3;
    pub const FIRE_RESISTANCE: i32 = 11;
    pub const CONDUIT_POWER: i32 = 28;
    pub const NAUSEA: i32 = 8;
    pub const JUMP_BOOST: i32 = 7;
    pub const REGENERATION: i32 = 9;
    pub const BLINDNESS: i32 = 14;
    pub const NIGHT_VISION: i32 = 15;
    pub const HUNGER: i32 = 16;
    pub const POISON: i32 = 18;
    pub const WITHER: i32 = 19;
    pub const LEVITATION: i32 = 24;
    pub const GRACE: i32 = 29;
    pub const DARKNESS: i32 = 32;
    pub const WEAVING: i32 = 36;
    pub const SLOW_FALLING: i32 = 27;
    /// Those that are bad for you stand in the lower row.
    pub const HARMFUL: [i32; 20] = [1, 3, 6, 8, 14, 16, 17, 18, 19, 23, 24, 26, 30, 32, 33, 34, 35, 36, 37, 38];
}

#[derive(Clone, Copy)]
pub struct Effect {
    pub level: i32,
    /// Ticks left; below 0 for ever.
    pub left: i32,
    ambient: bool,
    icon: bool,
}

struct Boss {
    name: String,
    progress: f32,
    /// What the bar shows while it catches up.
    shown: f32,
    color: i32,
    overlay: i32,
    /// Whether it darkens the world, has its own music, fills the world with fog.
    does: (bool, bool, bool),
}

#[derive(Default)]
struct Objective {
    title: String,
    format: Option<NumberFormat>,
    /// Shown as hearts in the list of players (ObjectiveCriteria.RenderType.HEARTS).
    hearts: bool,
    /// By owner: the score, and what to call it.
    scores: HashMap<String, (i32, Option<String>, Option<NumberFormat>)>,
}

#[derive(Default)]
pub struct Team {
    pub display: String,
    prefix: String,
    suffix: String,
    pub color: Option<i32>,
    pub players: Vec<String>,
    /// Team.Visibility of its names: 0 always, 1 never, 2 not to other teams, 3 not to its own.
    names: i32,
    /// Its players see each other when invisible.
    sees_invisible: bool,
}

/// A player in the list.
pub struct Listed {
    pub name: String,
    pub display: Option<String>,
    pub latency: i32,
    pub spectator: bool,
    pub listed: bool,
    /// Where it goes in the list, highest first.
    pub order: i32,
    pub hat: bool,
}

/// PlayerTabOverlay.HealthState: hearts that blink when they change, and show the change a second later.
struct Health {
    shown: i32,
    last: i32,
    changed: u32,
    blink_until: u32,
}

pub struct Overlay {
    /// How the server shows each kind of message.
    pub chat_types: Vec<(String, Option<Tag>)>,
    pub health: f32,
    pub max_health: f32,
    absorption: f32,
    /// The bed it sleeps in, and for how long (Player.sleepCounter).
    pub bed: Option<[i32; 3]>,
    sleep: u32,
    slept: bool,
    pub food: i32,
    saturation: f32,
    armour: i32,
    air: i32,
    /// How far to the next level, and the level.
    experience: (f32, i32),
    /// Till when that is news (LocalPlayer.experienceDisplayStartTick).
    gained: u32,
    pub waypoints: Waypoints,
    /// Those on the locator bar this frame.
    /// Set while the world is drawn, which looks at the rest.
    pub dots: std::cell::RefCell<Vec<locator::Dot>>,
    pub effects: HashMap<i32, Effect>,
    chat: VecDeque<(String, Instant)>,
    action_bar: Option<(String, Instant)>,
    song: bool,
    pub hardcore: bool,
    /// Whether one is asked before living again.
    pub asks: bool,
    pub score: i32,
    /// Frozen through.
    frozen: bool,
    /// How hard the mount will jump, if there is one, and whether it has to rest first.
    pub jump: Option<(f32, bool)>,
    /// The health of who is ridden, out of what.
    pub mount: Option<(f32, f32)>,
    /// The eyes are under water, and the bubble that last popped.
    pub under: bool,
    popped: i32,
    pub pops: Option<(f32, f32)>,
    title: Option<(String, String, u32)>,
    subtitle: String,
    title_times: (u32, u32, u32),
    bosses: Vec<(u128, Boss)>,
    objectives: HashMap<String, Objective>,
    /// The objective in each display slot (DisplaySlot: 0 the list, 1 the sidebar, 2 below names, 3 on
    /// the sidebar of each team colour).
    slots: HashMap<i32, String>,
    /// The server checks accounts, so players' faces are shown.
    pub online: bool,
    /// The player's own name.
    pub me: String,
    /// The list of players is up.
    pub list_open: bool,
    healths: HashMap<u128, Health>,
    pub teams: HashMap<String, Team>,
    /// A spectator's hotbar.
    pub spectate: crate::spectate::Spectate,
    /// Players' skins by UUID, for their faces.
    pub skins: HashMap<u128, crate::skins::Skin>,
    pub players: HashMap<u128, Listed>,
    header: String,
    footer: String,
    /// Ticks, for what jitters and blinks.
    tick: u32,
    /// Until this tick the hearts blink; the health they blink from (Gui.displayHealth).
    blink: u32,
    before: f32,
    /// Until this tick the player can't be hurt again (Player.damageCooldownTime); when the health last
    /// changed (Gui.lastHealthTime); whether the first health has come.
    hurt_until: u32,
    shown_at: u32,
    started: bool,
    /// The held item as the name over the hotbar last saw it, and since which tick (Gui.toolHighlightTimer).
    highlight: std::cell::RefCell<(Option<(i32, String)>, u32)>,
}

impl Overlay {
    pub fn new() -> Overlay {
        Overlay {
            chat_types: Vec::new(),
            health: 20.0,
            max_health: 20.0,
            absorption: 0.0,
            bed: None,
            sleep: 0,
            slept: false,
            food: 20,
            saturation: 5.0,
            armour: 0,
            air: 300,
            experience: (0.0, 0),
            gained: 0,
            waypoints: Waypoints::default(),
            dots: Default::default(),
            effects: HashMap::new(),
            chat: VecDeque::new(),
            action_bar: None,
            song: false,
            hardcore: false,
            asks: true,
            score: 0,
            frozen: false,
            jump: None,
            mount: None,
            under: false,
            popped: 0,
            pops: None,
            title: None,
            subtitle: String::new(),
            title_times: (10, 70, 20),
            bosses: Vec::new(),
            objectives: HashMap::new(),
            slots: HashMap::new(),
            online: false,
            me: String::new(),
            list_open: false,
            healths: HashMap::new(),
            teams: HashMap::new(),
            spectate: Default::default(),
            skins: HashMap::new(),
            players: HashMap::new(),
            header: String::new(),
            footer: String::new(),
            tick: 0,
            blink: 0,
            before: 20.0,
            hurt_until: 0,
            shown_at: 0,
            started: false,
            highlight: Default::default(),
        }
    }

    /// A dragon's bar is up.
    pub fn fights_dragon(&self) -> bool {
        self.bosses.iter().any(|b| b.1.does.1)
    }

    /// Whether a boss darkens the world, and whether one fills it with fog.
    pub fn boss_weather(&self) -> (bool, bool) {
        (self.bosses.iter().any(|b| b.1.does.0), self.bosses.iter().any(|b| b.1.does.2))
    }

    pub fn level(&self) -> i32 {
        self.experience.1
    }

    /// Over the hotbar, for a while.
    pub fn say_action(&mut self, text: String) {
        self.action_bar = Some((text, Instant::now()));
        self.song = false;
    }

    /// Gui.setNowPlaying.
    pub fn say_song(&mut self, text: String) {
        self.action_bar = Some((text, Instant::now()));
        self.song = true;
    }

    /// A message as its kind is shown (ChatTypeDecoration): the kind's words, with who says it and to
    /// whom. Vanilla's are known here, for a server doesn't send those.
    fn decorated(&self, bound: play::ChatTypeBound, content: Tag, words: &Words) -> String {
        let (name, data) = usize::try_from(bound.chat_type).ok().and_then(|i| self.chat_types.get(i)).map_or(("", None), |(n, d)| (n.as_str(), d.as_ref()));
        let chat = data.and_then(|d| d.get("chat"));
        let text = |t: Option<&Tag>| match t {
            Some(Tag::String(s)) => Some(s.to_string_lossy().to_string()),
            _ => None,
        };
        let vanilla = match name.trim_start_matches("minecraft:") {
            "emote_command" => "chat.type.emote",
            "msg_command_incoming" => "commands.message.display.incoming",
            "msg_command_outgoing" => "commands.message.display.outgoing",
            "say_command" => "chat.type.announcement",
            "team_msg_command_incoming" => "chat.type.team.text",
            "team_msg_command_outgoing" => "chat.type.team.sent",
            _ => "chat.type.text",
        };
        let key = text(chat.and_then(|c| c.get("translation_key"))).unwrap_or_else(|| vanilla.into());
        let order: Vec<String> = match chat.and_then(|c| c.get("parameters")) {
            Some(Tag::List(l)) => l.iter().filter_map(|t| text(Some(t))).collect(),
            _ => match vanilla {
                "commands.message.display.outgoing" => vec!["target", "content"],
                "chat.type.team.text" | "chat.type.team.sent" => vec!["target", "sender", "content"],
                _ => vec!["sender", "content"],
            }
            .into_iter()
            .map(String::from)
            .collect(),
        };
        let with = order.iter().map(|p| match p.as_str() {
            "sender" => bound.name.clone(),
            "target" => bound.target.clone().unwrap_or_else(|| Tag::String("".into())),
            _ => content.clone(),
        });
        let mut whole = match chat.and_then(|c| c.get("style")) {
            Some(Tag::Compound(style)) => style.clone(),
            None if vanilla.starts_with("commands.message") => [("color".into(), Tag::String("gray".into())), ("italic".into(), Tag::Byte(1))].into_iter().collect(),
            _ => Default::default(),
        };
        whole.extend([("translate".into(), Tag::String(key.as_str().into())), ("with".into(), Tag::List(with.collect()))]);
        rich(&Tag::Compound(whole), words)
    }

    pub fn say(&mut self, text: String) {
        if crate::DEMO {
            crate::say!("chat: {}", text.replace('§', "&"));
        }
        self.chat.push_back((text, Instant::now()));
        if self.chat.len() > 100 {
            self.chat.pop_front();
        }
    }

    pub fn has(&self, effect: i32) -> Option<i32> {
        self.effects.get(&effect).map(|e| e.level)
    }

    pub fn tick(&mut self) {
        self.tick += 1;
        // Gui.extractPlayerHealth: what the hearts blink from is the health a second after it last changed.
        if self.tick > self.shown_at + 20 {
            self.before = self.health.ceil();
        }
        self.tick_healths();
        // Player.tick's sleepCounter: it darkens for a hundred ticks, and goes in ten.
        let asleep = self.bed.is_some();
        self.sleep = match self.sleep {
            n if asleep => (n + 1).min(100),
            0 => 0,
            n if self.slept => n.max(100) + 1,
            n => (n + 1) % 110,
        };
        self.slept = asleep;
        // Hud.playAirBubblePoppedSound.
        let (full, popping, empty) = self.bubbles();
        if !self.under {
            self.popped = 0;
        } else if full != popping && self.popped != popping {
            self.popped = popping;
            self.pops = Some((0.5 + 0.1 * (empty - 2).max(0) as f32, 1.0 + 0.1 * (empty - 4).max(0) as f32));
        }
        self.effects.retain(|_, e| {
            e.left -= i32::from(e.left > 0);
            e.left != 0
        });
        if let Some((_, _, t)) = &mut self.title {
            *t += 1;
            if *t > self.title_times.0 + self.title_times.1 + self.title_times.2 {
                self.title = None;
            }
        }
        for (_, b) in &mut self.bosses {
            b.shown += (b.progress - b.shown) * 0.4;
        }
    }

    /// Takes a packet that is about any of this; gives back those that aren't. `me` is the player's
    /// own entity.
    pub fn packet(&mut self, p: play::Clientbound, me: i32, words: &Words) -> Option<play::Clientbound> {
        use play::Clientbound as P;
        match p {
            P::SetHealth(p) => {
                // Gui.extractPlayerHealth: only a hurt blinks, and a heal while still hurt.
                let (old, new) = (self.health.ceil(), p.health.ceil());
                if !std::mem::replace(&mut self.started, true) {
                    self.before = new;
                } else if new < old {
                    (self.blink, self.shown_at, self.hurt_until) = (self.tick + 20, self.tick, self.tick + 20);
                } else if new > old && self.hurt_until > self.tick {
                    (self.blink, self.shown_at) = (self.tick + 10, self.tick);
                }
                (self.health, self.food, self.saturation) = (p.health, p.food, p.saturation);
            }
            P::SetExperience(p) => {
                if self.experience.0 != p.progress {
                    self.gained = self.tick + 100;
                }
                self.experience = (p.progress, p.level);
            }
            P::TrackedWaypoint(p) => self.waypoints.hear(p),
            P::UpdateAttributes(p) if p.id == me => {
                for a in &p.values {
                    match a.attribute {
                        1 => self.armour = attribute(a, &[]) as i32,
                        23 => self.max_health = attribute(a, &[]) as f32,
                        _ => {}
                    }
                }
                return Some(P::UpdateAttributes(p));
            }
            P::SetEntityData(p) if p.id == me => {
                for (slot, _, value) in p.values {
                    match (slot, value) {
                        (1, Value::Int(air) | Value::Id(air)) => self.air = air,
                        (17, Value::Float(a)) => self.absorption = a,
                        (18, Value::Int(score) | Value::Id(score)) => self.score = score,
                        (7, Value::Int(ticks) | Value::Id(ticks)) => self.frozen = ticks >= 140,
                        (14, Value::OptPos(bed)) => self.bed = bed,
                        _ => {}
                    }
                }
            }
            // ClientPacketListener.handleAnimate: awake.
            P::Animate(p) if p.id == me && p.action == 2 => self.bed = None,
            P::UpdateMobEffect(p) if p.id == me => {
                self.effects.insert(p.effect, Effect { level: p.amplifier, left: p.duration, ambient: p.flags & 1 != 0, icon: p.flags & 4 != 0 });
            }
            P::RemoveMobEffect(p) if p.id == me => {
                self.effects.remove(&p.effect);
            }
            P::SystemChat(p) => {
                let text = rich(&p.content, words);
                if p.overlay { self.say_action(text) } else { self.say(text) }
            }
            P::PlayerChat(p) => {
                let content = p.unsigned_content.unwrap_or_else(|| Tag::String(p.content.as_str().into()));
                self.say(self.decorated(p.chat_type, content, words));
            }
            P::DisguisedChat(p) => self.say(self.decorated(p.chat_type, p.message, words)),
            P::SetActionBarText(p) => self.say_action(rich(&p.text, words)),
            P::SetTitlesAnimation(p) => self.title_times = (p.fade_in.max(0) as u32, p.stay.max(0) as u32, p.fade_out.max(0) as u32),
            P::SetSubtitleText(p) => self.subtitle = rich(&p.text, words),
            P::SetTitleText(p) => self.title = Some((rich(&p.text, words), self.subtitle.clone(), 0)),
            P::ClearTitles(_) => {
                self.title = None;
                self.subtitle.clear();
            }
            P::BossEvent(p) => self.boss(p, words),
            P::SetObjective(p) => match p.display {
                Some((title, kind, format)) => {
                    let o = self.objectives.entry(p.name).or_default();
                    (o.title, o.format, o.hearts) = (rich(&title, words), format, kind == 1);
                }
                None => {
                    self.objectives.remove(&p.name);
                }
            },
            P::SetDisplayObjective(p) if p.objective.is_empty() => {
                self.slots.remove(&p.slot);
            }
            P::SetDisplayObjective(p) => {
                self.slots.insert(p.slot, p.objective);
            }
            P::SetScore(p) => {
                let display = p.display.map(|d| rich(&d, words));
                self.objectives.entry(p.objective).or_default().scores.insert(p.owner, (p.score, display, p.number_format));
            }
            P::ResetScore(p) => {
                for (name, o) in &mut self.objectives {
                    if p.objective.as_ref().is_none_or(|n| n == name) {
                        o.scores.remove(&p.owner);
                    }
                }
            }
            P::SetPlayerTeam(p) => {
                if p.method == 1 {
                    self.teams.remove(&p.name);
                    return None;
                }
                let t = self.teams.entry(p.name.clone()).or_default();
                if let Some(q) = p.parameters {
                    (t.display, t.prefix, t.suffix, t.color) = (rich(&q.display_name, words), rich(&q.prefix, words), rich(&q.suffix, words), q.color);
                    (t.names, t.sees_invisible) = (q.name_tag_visibility, q.options & 2 != 0);
                }
                if p.method == 4 {
                    t.players.retain(|n| !p.players.contains(n));
                } else {
                    // Scoreboard.addPlayerToTeam: one team at a time.
                    for (_, o) in self.teams.iter_mut().filter(|(n, _)| **n != p.name) {
                        o.players.retain(|n| !p.players.contains(n));
                    }
                    if let Some(t) = self.teams.get_mut(&p.name) {
                        t.players.extend(p.players);
                    }
                }
            }
            P::TabList(p) => (self.header, self.footer) = (rich(&p.header, words), rich(&p.footer, words)),
            P::PlayerInfoUpdate(p) => {
                for e in p.entries {
                    let l = self.players.entry(e.uuid).or_insert_with(|| Listed { name: String::new(), display: None, latency: 0, spectator: false, listed: false, order: 0, hat: true });
                    if let Some(n) = e.name {
                        l.name = n;
                    }
                    if let Some(n) = e.latency {
                        l.latency = n;
                    }
                    if let Some(m) = e.game_mode {
                        l.spectator = m == 3;
                    }
                    if let Some(on) = e.listed {
                        l.listed = on;
                    }
                    if let Some(n) = e.list_order {
                        l.order = n;
                    }
                    if let Some(h) = e.show_hat {
                        l.hat = h;
                    }
                    if let Some(d) = e.display_name {
                        l.display = d.map(|t| rich(&t, words));
                    }
                }
            }
            P::PlayerInfoRemove(p) => {
                for id in p.uuids {
                    self.players.remove(&id);
                }
            }
            other => return Some(other),
        }
        None
    }

    fn boss(&mut self, p: play::BossEvent, words: &Words) {
        if let BossAction::Add { name, progress, color, overlay, darken, music, fog } = p.action {
            self.bosses.push((p.id, Boss { name: rich(&name, words), progress, shown: progress, color, overlay, does: (darken, music, fog) }));
            return;
        }
        if matches!(p.action, BossAction::Remove) {
            self.bosses.retain(|(id, _)| *id != p.id);
            return;
        }
        let Some((_, b)) = self.bosses.iter_mut().find(|(id, _)| *id == p.id) else { return };
        match p.action {
            BossAction::UpdateProgress { progress } => b.progress = progress,
            BossAction::UpdateName { name } => b.name = rich(&name, words),
            BossAction::UpdateStyle { color, overlay } => (b.color, b.overlay) = (color, overlay),
            BossAction::UpdateProperties { darken, music, fog } => b.does = (darken, music, fog),
            _ => {}
        }
    }

    /// Effects' icons, boss bars, the sidebar, titles: there in every game mode.
    fn draw_around(&self, c: &mut Canvas, effects: &[String]) {
        let (mut good, mut bad) = (0.0, 0.0);
        let mut list: Vec<(&i32, &Effect)> = self.effects.iter().filter(|e| e.1.icon).collect();
        list.sort();
        for (id, e) in list {
            let harmful = effect::HARMFUL.contains(id);
            let n = if harmful { &mut bad } else { &mut good };
            *n += 1.0;
            let (x, y) = (WIDTH - 25.0 * *n, if harmful { 27.0 } else { 1.0 });
            c.sprite(if e.ambient { "hud/effect_background_ambient" } else { "hud/effect_background" }, x, y);
            // The last ten seconds blink, faster and faster.
            let mut alpha = 1.0f32;
            if (0..=200).contains(&e.left) && !e.ambient {
                let left = 10 - e.left / 20;
                alpha = (e.left as f32 / 100.0).clamp(0.0, 0.5) + (e.left as f32 * core::f32::consts::PI / 5.0).cos() * (left as f32 / 40.0).clamp(0.0, 0.25);
            }
            if let Some(name) = effects.get(*id as usize) {
                c.sprite_color(&format!("effect/{name}"), x + 3.0, y + 3.0, [255, 255, 255, (alpha.clamp(0.0, 1.0) * 255.0) as u8]);
            }
        }
        // BossHealthOverlay.
        let mut y = 12.0;
        for (_, b) in &self.bosses {
            let x = (WIDTH / 2.0 - 91.0).floor();
            let color = ["pink", "blue", "red", "green", "yellow", "purple", "white"][b.color.clamp(0, 6) as usize];
            let notches = [None, Some(6), Some(10), Some(12), Some(20)][b.overlay.clamp(0, 4) as usize];
            let w = (b.shown * 183.0).floor().clamp(0.0, 182.0);
            c.sprite(&format!("boss_bar/{color}_background"), x, y);
            if let Some(n) = notches {
                c.sprite(&format!("boss_bar/notched_{n}_background"), x, y);
            }
            c.part(&format!("boss_bar/{color}_progress"), 0.0, 0.0, w, 5.0, x, y);
            if let Some(n) = notches {
                c.part(&format!("boss_bar/notched_{n}_progress"), 0.0, 0.0, w, 5.0, x, y);
            }
            c.text(&b.name, (WIDTH / 2.0).floor() - (c.width(&b.name) / 2.0).trunc(), y - 9.0, WHITE);
            y += 19.0;
            if y >= HEIGHT / 3.0 {
                break;
            }
        }
        self.draw_sidebar(c);
        if let Some((title, sub, t)) = &self.title {
            let (a, b, d) = self.title_times;
            let t = *t as f32;
            let alpha = if t < a as f32 { t / a as f32 } else if t > (a + b) as f32 { ((a + b + d) as f32 - t) / d.max(1) as f32 } else { 1.0 };
            let color = [255, 255, 255, (alpha.clamp(0.0, 1.0) * 255.0) as u8];
            if color[3] > 8 {
                for (text, size, down) in [(title, 4.0, -10.0), (sub, 2.0, 5.0)] {
                    let w = c.width(text);
                    c.scaled(WIDTH / 2.0, HEIGHT / 2.0, size, 0.0, |c| c.text(text, (-w / 2.0).trunc(), down, color));
                }
            }
        }
        if let Some((text, at)) = &self.action_bar {
            let left = 3.0 - at.elapsed().as_secs_f32();
            let alpha = (left.clamp(0.0, 1.0) * 255.0) as u8;
            if alpha > 8 {
                // Gui.setNowPlaying: a song's name runs through the colours.
                let mut color = [255, 255, 255];
                if self.song && left > 0.0 {
                    let h = (left * 20.0 / 50.0).fract() * 6.0;
                    let part = |o: f32| ((h + o).rem_euclid(6.0) - 3.0).abs() - 1.0;
                    for (i, o) in [0.0, 4.0, 2.0].into_iter().enumerate() {
                        let v = part(o).clamp(0.0, 1.0);
                        color[i] = (0.6 * (1.0 - 0.7 * (1.0 - v)) * 255.0) as u8;
                    }
                }
                c.text(text, (WIDTH / 2.0).floor() - (c.width(text) / 2.0).trunc(), HEIGHT - 72.0, [color[0], color[1], color[2], alpha]);
            }
        }
    }

    /// The players' hearts in the list (PlayerTabOverlay.HealthState.update), while it is up.
    fn tick_healths(&mut self) {
        if !self.list_open {
            self.healths.clear();
            return;
        }
        let Some(o) = self.slots.get(&0).and_then(|n| self.objectives.get(n)).filter(|o| o.hearts) else { return };
        let now = self.tick;
        self.healths.retain(|u, _| self.players.get(u).is_some_and(|l| l.listed));
        for (u, l) in self.players.iter().filter(|(_, l)| l.listed) {
            let Some(&(score, ..)) = o.scores.get(&l.name) else { continue };
            let h = self.healths.entry(*u).or_insert(Health { shown: score, last: score, changed: now, blink_until: 0 });
            if score != h.last {
                h.blink_until = now + if score < h.last { 20 } else { 10 };
                (h.last, h.changed) = (score, now);
            }
            if now - h.changed > 20 {
                h.shown = score;
            }
        }
    }

    /// A player's name over its head, with its team's colours, if its team lets it be seen
    /// (LivingEntityRenderer.shouldShowName); and `near` (within ten blocks), the score below it
    /// (AvatarRenderer).
    pub fn tag(&self, name: &str, invisible: bool, near: bool) -> Option<(String, Option<String>)> {
        let team = |n: &str| self.teams.values().find(|t| t.players.iter().any(|p| p == n));
        let (theirs, mine) = (team(name), team(&self.me));
        let same = matches!((theirs, mine), (Some(a), Some(b)) if std::ptr::eq(a, b));
        // Entity.isInvisibleTo: spectators see everyone, and teammates may.
        let watching = self.players.values().any(|l| l.name == self.me && l.spectator);
        let seen = !invisible || watching || same && theirs.is_some_and(|t| t.sees_invisible);
        let shows = match (theirs.map(|t| t.names), mine) {
            (Some(1), _) => false,
            (Some(2), Some(_)) => same && (theirs.is_some_and(|t| t.sees_invisible) || seen),
            (Some(3), Some(_)) => !same && seen,
            _ => seen,
        };
        if !shows {
            return None;
        }
        let score = self.slots.get(&2).and_then(|n| self.objectives.get(n)).filter(|_| near).map(|o| {
            // ReadOnlyScoreInfo.safeFormatValue: no score is a nought.
            let (n, format) = o.scores.get(name).map_or((0, None), |s| (s.0, s.2.as_ref()));
            format!("{}§r {}", score_text(n, format.or(o.format.as_ref()), ""), o.title)
        });
        Some((self.with_team(name), score))
    }

    /// The name of a score's owner with its team's colours.
    fn with_team(&self, name: &str) -> String {
        match self.teams.values().find(|t| t.players.iter().any(|p| p == name)) {
            Some(t) => {
                let color = t.color.map_or(String::new(), |c| format!("§{c:x}"));
                format!("{}{color}{name}§r{}", t.prefix, t.suffix)
            }
            None => name.into(),
        }
    }

    /// Gui.displayScoreboardSidebar.
    fn draw_sidebar(&self, c: &mut Canvas) {
        // Gui.displayScoreboardSidebar: the player's team colour's own, else everyone's.
        let color = self.teams.values().find(|t| t.players.contains(&self.me)).and_then(|t| t.color).filter(|c| (0..16).contains(c));
        let slot = color.map(|c| 3 + c).filter(|s| self.slots.contains_key(s)).unwrap_or(1);
        let Some(o) = self.slots.get(&slot).and_then(|n| self.objectives.get(n)) else { return };
        let mut rows: Vec<(&String, &(i32, Option<String>, Option<NumberFormat>))> = o.scores.iter().filter(|(n, _)| !n.starts_with('#')).collect();
        rows.sort_by(|a, b| b.1.0.cmp(&a.1.0).then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase())));
        rows.truncate(15);
        let lines: Vec<(String, String)> = rows
            .into_iter()
            .map(|(owner, (score, display, format))| {
                let name = display.clone().unwrap_or_else(|| self.with_team(owner));
                let number = score_text(*score, format.as_ref().or(o.format.as_ref()), "§c");
                (name, number)
            })
            .collect();
        let space = c.width(": ");
        let wide = lines.iter().map(|(n, s)| c.width(n) + if s.is_empty() { 0.0 } else { space + c.width(s) }).fold(c.width(&o.title), f32::max);
        let n = lines.len() as f32;
        let bottom = (HEIGHT / 2.0 + n * 9.0 / 3.0).floor();
        let (x, top) = (WIDTH - wide - 3.0, bottom - n * 9.0);
        c.rect(x - 2.0, top - 10.0, wide + 4.0, 9.0, [0, 0, 0, 102]);
        c.rect(x - 2.0, top - 1.0, wide + 4.0, n * 9.0 + 1.0, [0, 0, 0, 76]);
        let w = c.width(&o.title);
        c.plain(&o.title, x + (wide / 2.0).trunc() - (w / 2.0).trunc(), top - 9.0, WHITE);
        for (i, (name, number)) in lines.iter().enumerate() {
            let y = top + i as f32 * 9.0;
            c.plain(name, x, y, WHITE);
            c.plain(number, WIDTH - 1.0 - c.width(number), y, WHITE);
        }
    }

    /// PlayerTabOverlay: everyone on the server.
    pub fn draw_players(&self, c: &mut Canvas) {
        let team = |name: &str| self.teams.iter().find(|(_, t)| t.players.iter().any(|p| p == name));
        // PLAYER_COMPARATOR: by list order, highest first, spectators last, then by team and name.
        let mut list: Vec<(&u128, &Listed)> = self.players.iter().filter(|(_, l)| l.listed).collect();
        list.sort_by(|(_, a), (_, b)| {
            let side = |l: &Listed| team(&l.name).map_or("", |t| t.0.as_str());
            b.order.cmp(&a.order).then(a.spectator.cmp(&b.spectator)).then_with(|| side(a).cmp(side(b))).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        list.truncate(80);
        // getNameForDisplay: in italics for a spectator.
        let names: Vec<String> = list
            .iter()
            .map(|(_, l)| {
                let name = l.display.clone().unwrap_or_else(|| self.with_team(&l.name));
                if l.spectator { format!("§o{}", name.replace("§r", "§r§o")) } else { name }
            })
            .collect();
        let objective = self.slots.get(&0).and_then(|n| self.objectives.get(n));
        let scores: Vec<Option<(i32, String)>> = list
            .iter()
            .map(|(_, l)| {
                let o = objective?;
                let (score, _, format) = o.scores.get(&l.name)?;
                Some((*score, if o.hearts { String::new() } else { score_text(*score, format.as_ref().or(o.format.as_ref()), "§e") }))
            })
            .collect();
        let space = c.width(" ");
        let name_w = names.iter().map(|n| c.width(n)).fold(0.0, f32::max);
        let score_w = scores.iter().flatten().map(|(_, t)| c.width(t)).filter(|w| *w > 0.0).map(|w| w + space).fold(0.0, f32::max);
        let n = list.len();
        let mut columns = 1;
        let mut rows = n;
        while rows > 20 {
            columns += 1;
            rows = n.div_ceil(columns);
        }
        let face = if self.online { 9.0 } else { 0.0 };
        let room = match objective {
            Some(o) if o.hearts => 90.0,
            Some(_) => score_w,
            None => 0.0,
        };
        let cols = columns as f32;
        let wide = ((cols * (face + name_w + room + 13.0)).min(WIDTH - 50.0) / cols).floor();
        let mut all = wide * cols + (cols - 1.0) * 5.0;
        let x0 = (WIDTH / 2.0).floor() - ((wide * cols + (cols - 1.0) * 5.0) / 2.0).floor();
        let (head, foot) = (c.wrap(&self.header, WIDTH - 50.0), c.wrap(&self.footer, WIDTH - 50.0));
        let shown = |lines: &[String]| lines.iter().any(|l| !l.is_empty());
        for l in head.iter().filter(|_| shown(&head)).chain(foot.iter().filter(|_| shown(&foot))) {
            all = all.max(c.width(l));
        }
        let half = (all / 2.0).floor();
        let mid = (WIDTH / 2.0).floor();
        let mut y = 10.0;
        let block = |c: &mut Canvas, lines: &[String], y: &mut f32| {
            c.rect(mid - half - 1.0, *y - 1.0, half * 2.0 + 2.0, lines.len() as f32 * 9.0 + 1.0, [0, 0, 0, 128]);
            for l in lines {
                c.text(l, mid - (c.width(l) / 2.0).floor(), *y, WHITE);
                *y += 9.0;
            }
        };
        if shown(&head) {
            block(c, &head, &mut y);
            y += 1.0;
        }
        c.rect(mid - half - 1.0, y - 1.0, half * 2.0 + 2.0, rows as f32 * 9.0 + 1.0, [0, 0, 0, 128]);
        for (i, ((uuid, l), name)) in list.iter().zip(&names).enumerate() {
            let (col, row) = ((i / rows.max(1)) as f32, (i % rows.max(1)) as f32);
            let (mut x, y) = (x0 + col * wide + col * 5.0, y + row * 9.0);
            c.rect(x, y, wide, 8.0, [255, 255, 255, 32]);
            if self.online {
                let skin = self.skins.get(uuid).map_or_else(|| crate::skins::default(**uuid), |s| s.number());
                c.face(skin, x, y, 8.0, WHITE);
                x += 9.0;
            }
            c.text(name, x, y, if l.spectator { [255, 255, 255, 144] } else { WHITE });
            if let Some(o) = objective.filter(|_| !l.spectator) {
                let (left, right) = (x + name_w + 1.0, x + name_w + 1.0 + room);
                if right - left > 5.0 {
                    match &scores[i] {
                        Some((score, _)) if o.hearts => self.list_hearts(c, **uuid, *score, left, right, y),
                        Some((_, text)) if !text.is_empty() => c.text(text, right - c.width(text), y, WHITE),
                        _ => {}
                    }
                }
            }
            let ping = match l.latency {
                i32::MIN..0 => "unknown".to_string(),
                n => (5 - [150, 300, 600, 1000].iter().filter(|v| n >= **v).count()).to_string(),
            };
            c.sprite(&format!("icon/ping_{ping}"), x - face + wide - 11.0, y);
        }
        if shown(&foot) {
            y += rows as f32 * 9.0 + 1.0;
            block(c, &foot, &mut y);
        }
    }

    /// PlayerTabOverlay.extractTablistHearts: hearts, or a number where they don't fit.
    fn list_hearts(&self, c: &mut Canvas, uuid: u128, score: i32, left: f32, right: f32, y: f32) {
        let (shown, blinking) = self.healths.get(&uuid).map_or((score, false), |h| (h.shown, h.blink_until > self.tick && (h.blink_until - self.tick) % 6 >= 3));
        let full = -(-score.max(shown)).div_euclid(2);
        let most = score.max(shown).max(20) / 2;
        if full <= 0 {
            return;
        }
        let step = ((right - left - 4.0) / most as f32).min(9.0).floor();
        if step <= 3.0 {
            let k = (score as f32 / 20.0).clamp(0.0, 1.0);
            let color = [((1.0 - k) * 255.0) as u8, (k * 255.0) as u8, 0, 255];
            // Float.toString, as "multiplayer.player.list.hp" has it.
            let half = format!("{:?}", score as f32 / 2.0);
            let long = format!("{half}hp");
            let text = if right - c.width(&long) >= left { long } else { half };
            c.text(&text, ((right + left - c.width(&text)) / 2.0).floor(), y, color);
            return;
        }
        let container = if blinking { "hud/heart/container_blinking" } else { "hud/heart/container" };
        for i in full..most {
            c.sprite(container, left + i as f32 * step, y);
        }
        for i in 0..full {
            let x = left + i as f32 * step;
            c.sprite(container, x, y);
            if blinking {
                if i * 2 + 1 < shown {
                    c.sprite("hud/heart/full_blinking", x, y);
                }
                if i * 2 + 1 == shown {
                    c.sprite("hud/heart/half_blinking", x, y);
                }
            }
            if i * 2 + 1 < score {
                c.sprite(if i >= 10 { "hud/heart/absorbing_full_blinking" } else { "hud/heart/full" }, x, y);
            }
            if i * 2 + 1 == score {
                c.sprite(if i >= 10 { "hud/heart/absorbing_half_blinking" } else { "hud/heart/half" }, x, y);
            }
        }
    }

    /// The bars over the hotbar (Gui.renderPlayerHealth), in survival and adventure.
    fn draw_bars(&self, c: &mut Canvas) {
        let (left, right, y) = (WIDTH / 2.0 - 91.0, WIDTH / 2.0 + 91.0, HEIGHT - 39.0);
        let jitter = |i: u32, n: u32| (self.tick.wrapping_mul(312_871).wrapping_add(i.wrapping_mul(7919)).wrapping_mul(2_654_435_761) >> 16) % n;
        let health = self.health.ceil() as i32;
        let most = self.max_health.max(self.before.max(self.health.ceil())) as i32;
        let extra = self.absorption.ceil() as i32;
        let hearts = (most + 1) / 2 + (extra + 1) / 2;
        let rows = (hearts + 9) / 10;
        let step = (10 - (rows - 2)).clamp(3, 10) as f32;
        let blink = self.blink > self.tick && (self.blink - self.tick) / 3 % 2 == 1;
        let kind = match () {
            _ if self.effects.contains_key(&effect::POISON) => "poisoned_",
            _ if self.effects.contains_key(&effect::WITHER) => "withered_",
            _ if self.frozen => "frozen_",
            _ => "",
        };
        let hard = if self.hardcore { "hardcore_" } else { "" };
        let wave = self.effects.contains_key(&effect::REGENERATION).then(|| self.tick % (most as u32 + 5));
        for i in (0..hearts).rev() {
            let (row, col) = (i / 10, i % 10);
            let (x, mut hy) = (left + col as f32 * 8.0, y - row as f32 * step);
            if health + extra <= 4 {
                hy += jitter(i as u32, 2) as f32;
            }
            if wave == Some(i as u32) && i < (most + 1) / 2 {
                hy -= 2.0;
            }
            c.sprite(&format!("hud/heart/container{}{}", if self.hardcore { "_hardcore" } else { "" }, if blink { "_blinking" } else { "" }), x, hy);
            let half = i * 2 + 1;
            let first = (most + 1) / 2;
            if i >= first {
                let a = extra - (i - first) * 2;
                let own = if kind == "withered_" { "withered_" } else { "absorbing_" };
                if a >= 2 {
                    c.sprite(&format!("hud/heart/{own}{hard}full"), x, hy);
                } else if a == 1 {
                    c.sprite(&format!("hud/heart/{own}{hard}half"), x, hy);
                }
                continue;
            }
            if blink && half <= self.before as i32 {
                c.sprite(&format!("hud/heart/{kind}{hard}{}_blinking", if half < self.before as i32 { "full" } else { "half" }), x, hy);
            }
            if half < health {
                c.sprite(&format!("hud/heart/{kind}{hard}full"), x, hy);
            } else if half == health {
                c.sprite(&format!("hud/heart/{kind}{hard}half"), x, hy);
            }
        }
        if self.armour > 0 {
            let ay = y - (rows - 1) as f32 * step - 10.0;
            for i in 0..10 {
                let half = i * 2 + 1;
                let name = if half < self.armour { "hud/armor_full" } else if half == self.armour { "hud/armor_half" } else { "hud/armor_empty" };
                c.sprite(name, left + i as f32 * 8.0, ay);
            }
        }
        let mount = self.mount.map_or(0, |(_, of)| ((of + 0.5) as i32 / 2).min(30));
        if mount == 0 {
            let hungry = if self.effects.contains_key(&effect::HUNGER) { "_hunger" } else { "" };
            for i in 0..10 {
                let x = right - i as f32 * 8.0 - 9.0;
                let shake = self.saturation <= 0.0 && self.tick % (self.food as u32 * 3 + 1) == 0;
                let fy = y + if shake { jitter(i as u32, 3) as f32 - 1.0 } else { 0.0 };
                c.sprite(&format!("hud/food_empty{hungry}"), x, fy);
                let half = i * 2 + 1;
                if half < self.food {
                    c.sprite(&format!("hud/food_full{hungry}"), x, fy);
                } else if half == self.food {
                    c.sprite(&format!("hud/food_half{hungry}"), x, fy);
                }
            }
        }
        // Hud.extractAirBubbles.
        let (air, y) = (self.air.clamp(0, 300), y - 10.0 * ((mount + 9) / 10).max(1) as f32);
        if self.under || air < 300 {
            let (full, popping, empty) = self.bubbles();
            for i in 1..=10 {
                let x = right - (i - 1) as f32 * 8.0 - 9.0;
                if i <= full {
                    c.sprite("hud/air", x, y);
                } else if full != popping && i == popping && self.under {
                    c.sprite("hud/air_bursting", x, y);
                } else if i > 10 - empty {
                    c.sprite("hud/air_empty", x, y + if empty == 10 && self.tick % 2 == 0 { jitter(i as u32, 2) as f32 } else { 0.0 });
                }
            }
        }
    }

    /// How many bubbles are whole, which one bursts, and how many are gone.
    fn bubbles(&self) -> (i32, i32, i32) {
        let air = self.air.clamp(0, 300);
        let at = |off: i32| ((air + off) as f32 / 30.0).ceil() as i32;
        (at(-2), at(0), 10 - at(i32::from(air != 0 && self.under)))
    }

    /// Hud.extractVehicleHealth: in place of the hunger.
    fn draw_mount(&self, c: &mut Canvas) {
        let Some((health, of)) = self.mount else { return };
        let (mut left, health) = (((of + 0.5) as i32 / 2).min(30), health.ceil() as i32);
        let (right, mut y, mut base) = (WIDTH / 2.0 + 91.0, HEIGHT - 39.0, 0);
        while left > 0 {
            let n = left.min(10);
            left -= n;
            for i in 0..n {
                let x = right - i as f32 * 8.0 - 9.0;
                c.sprite("hud/heart/vehicle_container", x, y);
                let half = i * 2 + 1 + base;
                if half < health {
                    c.sprite("hud/heart/vehicle_full", x, y);
                } else if half == health {
                    c.sprite("hud/heart/vehicle_half", x, y);
                }
            }
            (y, base) = (y - 10.0, base + 20);
        }
    }

    /// What is right above the hotbar (Hud.nextContextualInfoState). `gains`: experience counts.
    fn draw_bar(&self, c: &mut Canvas, gains: bool) {
        let (x, by) = ((WIDTH / 2.0).floor() - 91.0, HEIGHT - 29.0);
        let seeks = self.waypoints.any();
        // ContextualBar.extractExperienceLevel: over whichever bar it is.
        if gains && self.experience.1 > 0 {
            let text = self.experience.1.to_string();
            let (tx, ty) = (((WIDTH - c.width(&text)) / 2.0).floor(), HEIGHT - 35.0);
            for (dx, dy) in [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)] {
                c.plain(&text, tx + dx, ty + dy, [0, 0, 0, 255]);
            }
            c.plain(&text, tx, ty, [128, 255, 32, 255]);
        }
        if let Some((jump, rests)) = self.jump.filter(|(j, rests)| !seeks || *j > 0.0 || *rests) {
            // A mount's jump, in the same place.
            c.sprite("hud/jump_bar_background", x, by);
            if rests {
                c.sprite("hud/jump_bar_cooldown", x, by);
            } else {
                c.part("hud/jump_bar_progress", 0.0, 0.0, (jump * 183.0).floor().min(182.0), 5.0, x, by);
            }
            return;
        }
        if seeks && !(gains && self.tick < self.gained) {
            locator::draw(c, &self.dots.borrow());
        } else if gains {
            c.sprite("hud/experience_bar_background", x, by);
            c.part("hud/experience_bar_progress", 0.0, 0.0, (self.experience.0 * 183.0).floor().min(182.0), 5.0, x, by);
        }
    }

    /// The whole of it. `attack`: how ready the next blow is.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(&self, c: &mut Canvas, names: &Names, screens: &Screens, effects: &[String], slot: usize, busy: [Option<i32>; 2], mode: i32, (attack, full): (f32, bool), (pops, t): ([u8; 10], f32), _switched: &Instant, crosshair: bool, settings: &Config) {
        self.draw_around(c, effects);
        if crosshair && self.bed.is_none() {
            // RenderPipelines.CROSSHAIR blends with INVERT.
            c.inverting(|c| {
                c.sprite("hud/crosshair", (WIDTH - 15.0) / 2.0, (HEIGHT - 15.0) / 2.0);
                let (x, y) = ((WIDTH / 2.0 - 8.0).floor(), (HEIGHT / 2.0 - 7.0 + 16.0).floor());
                if full {
                    c.sprite("hud/crosshair_attack_indicator_full", x, y);
                } else if attack < 1.0 {
                    c.sprite("hud/crosshair_attack_indicator_background", x, y);
                    c.part("hud/crosshair_attack_indicator_progress", 0.0, 0.0, (attack * 17.0).floor().min(16.0), 4.0, x, y);
                }
            });
        }
        // Hud.extractSlot: a stack that just arrived squashes and springs back, the item only.
        let pop = |c: &mut Canvas, s: ui::Stack, x: f32, y: f32, ticks: u8| {
            let f = f32::from(ticks) - t;
            if f > 0.0 && ticks > 0 {
                let g = 1.0 + f / 5.0;
                c.squashed(x + 8.0, y + 12.0, 1.0 / g, (g + 1.0) / 2.0, |c| c.item_face(s, -8.0, -12.0));
            } else {
                c.item_face(s, x, y);
            }
            c.item_decorations(s, x, y, None);
        };
        if mode != 3 {
            let (x, y) = ((WIDTH / 2.0 - 91.0).floor(), HEIGHT - 22.0);
            c.sprite("hud/hotbar", x, y);
            c.sprite("hud/hotbar_selection", x - 1.0 + slot as f32 * 20.0, y - 1.0);
            for i in 0..9 {
                if let Some(s) = screens.slot(HOTBAR + i) {
                    let s = seen(s);
                    pop(c, ui::Stack { look: busy[0].filter(|_| i == slot).unwrap_or(s.look), ..s }, x + 3.0 + i as f32 * 20.0, y + 3.0, pops[i]);
                }
            }
            if let Some(s) = screens.slot(OFF_HAND) {
                c.sprite("hud/hotbar_offhand_left", x - 29.0, y - 1.0);
                let s = seen(s);
                pop(c, ui::Stack { look: busy[1].unwrap_or(s.look), ..s }, x - 26.0, y + 3.0, pops[9]);
            }
        }
        if mode == 3 {
            self.spectate.draw(c, names.words, &self.skins);
        }
        if matches!(mode, 0 | 2) {
            self.draw_bars(c);
        }
        if mode != 3 {
            self.draw_mount(c);
        }
        self.draw_bar(c, matches!(mode, 0 | 2));
        // Hud.extractSleepOverlay.
        if self.sleep > 0 {
            let t = self.sleep as f32;
            let dark = if t > 100.0 { 1.0 - (t - 100.0) / 10.0 } else { t / 100.0 };
            c.rect(0.0, 0.0, WIDTH, HEIGHT, [16, 16, 32, (220.0 * dark) as u8]);
        }
        // Hud.extractSelectedItemName: forty ticks from when the held item or its name changes, the
        // last ten fading.
        let held = screens.slot(HOTBAR + slot).filter(|_| mode != 3).map(|s| (s.item, names.name(s)));
        let mut seen = self.highlight.borrow_mut();
        if seen.0 != held {
            *seen = (held, self.tick);
        }
        if let Some((_, name)) = &seen.0 {
            let timer = 40 - self.tick.saturating_sub(seen.1).min(40) as i32;
            let alpha = (timer * 256 / 10).min(255);
            if alpha > 0 {
                let y = HEIGHT - 59.0 + if mode == 1 { 14.0 } else { 0.0 };
                c.centred(name, y, [255, 255, 255, alpha as u8]);
            }
        }
        // Java's sits ten pixels lower, where on a screen this narrow it would cover the armour.
        self.draw_chat(c, HEIGHT - if matches!(mode, 0 | 2) { 52.0 } else { 40.0 }, false, settings);
    }

    /// The last lines of chat upwards from `bottom`: each for ten seconds, or all of them.
    pub fn draw_chat(&self, c: &mut Canvas, bottom: f32, all: bool, settings: &Config) {
        let k = settings.chat_scale;
        c.scaled(0.0, bottom, k, 0.0, |c| self.chat_lines(c, bottom / k, all, settings.chat_background));
    }

    /// Upwards from 0; `room`: how much there is.
    fn chat_lines(&self, c: &mut Canvas, room: f32, all: bool, dark: f32) {
        let mut y = 0.0;
        for (text, at) in self.chat.iter().rev() {
            let age = at.elapsed().as_secs_f32() / 10.0;
            let alpha = if all { 1.0 } else { ((1.0 - age) * 10.0).clamp(0.0, 1.0).powi(2) };
            if alpha < 0.03 {
                return;
            }
            for line in c.wrap(text, 320.0).iter().rev() {
                y -= 9.0;
                if -y > room.min(if all { 180.0 } else { 90.0 }) {
                    return;
                }
                c.rect(0.0, y, 328.0, 9.0, [0, 0, 0, (alpha * dark * 255.0) as u8]);
                c.text(line, 4.0, y + 1.0, [255, 255, 255, (alpha * 255.0) as u8]);
            }
        }
    }

    /// Effects with their names and times, beside an open inventory (EffectsInInventory).
    pub fn draw_effect_list(&self, c: &mut Canvas, effects: &[String], words: &Words, x: f32, y: f32, wide: bool) {
        let mut list: Vec<(&i32, &Effect)> = self.effects.iter().collect();
        list.sort();
        for (i, (id, e)) in list.into_iter().enumerate() {
            let Some(name) = effects.get(*id as usize) else { continue };
            // Closer together when there are many.
            let y = y + i as f32 * if self.effects.len() > 5 { 132.0 / (self.effects.len() - 1) as f32 } else { 33.0 };
            c.stretched("container/inventory/effect_background", x, y, if wide { 120.0 } else { 32.0 }, 32.0, WHITE);
            c.sprite(&format!("effect/{name}"), x + 7.0, y + 7.0);
            if !wide {
                continue;
            }
            let shown = words.get(&format!("effect.minecraft.{name}")).cloned().unwrap_or_else(|| name.clone());
            let level = if (1..10).contains(&e.level) { format!(" {}", roman(e.level + 1)) } else { String::new() };
            c.text(&format!("{shown}{level}"), x + 28.0, y + 6.0, WHITE);
            let left = if e.left < 0 { "∞".to_string() } else { format!("{:02}:{:02}", e.left / 1200, e.left / 20 % 60) };
            c.text(&left, x + 28.0, y + 16.0, [127, 127, 127, 255]);
        }
    }
}

impl PartialEq for Effect {
    fn eq(&self, o: &Effect) -> bool {
        self.left == o.left
    }
}
impl Eq for Effect {}
impl PartialOrd for Effect {
    fn partial_cmp(&self, o: &Effect) -> Option<std::cmp::Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Effect {
    fn cmp(&self, o: &Effect) -> std::cmp::Ordering {
        self.left.cmp(&o.left)
    }
}

/// An attribute's value (AttributeInstance.calculateValue), without the modifiers named.
pub fn attribute(a: &play::AttributeSnapshot, without: &[&str]) -> f64 {
    let of = |op: i32| a.modifiers.iter().filter(move |m| m.operation == op && !without.contains(&m.id.as_str())).map(|m| m.amount);
    let base = a.base + of(0).sum::<f64>();
    let more = base + of(1).map(|m| base * m).sum::<f64>();
    of(2).fold(more, |v, m| v * (1.0 + m))
}

/// A score as its number format shows it (ReadOnlyScoreInfo.formatValue), else in `default`'s colour.
fn score_text(score: i32, format: Option<&NumberFormat>, default: &str) -> String {
    match format {
        Some(NumberFormat::Blank) => String::new(),
        Some(NumberFormat::Fixed(t)) => rich(t, &Words::new()),
        Some(NumberFormat::Styled(Tag::Compound(style))) => {
            let mut c = style.clone();
            c.insert("text".into(), Tag::String(score.to_string().as_str().into()));
            rich(&Tag::Compound(c), &Words::new())
        }
        _ => format!("{default}{score}"),
    }
}
