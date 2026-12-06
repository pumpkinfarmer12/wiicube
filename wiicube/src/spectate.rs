//! A spectator's hotbar (SpectatorGui, SpectatorMenu and its categories): it teleports to players
//! and to teams' players.

use std::collections::HashMap;
use std::time::Instant;

use crate::overlay::{Listed, Team};
use crate::skins::Skin;
use crate::text::Words;
use crate::ui::{Canvas, HEIGHT, WIDTH};

/// PlayerMenuItem.
#[derive(Clone)]
struct Who {
    uuid: u128,
    name: String,
}

/// TeleportToTeamMenuCategory.TeamSelectionItem.
#[derive(Clone)]
struct Side {
    name: String,
    color: Option<i32>,
    /// Whose face it shows.
    face: u128,
    players: Vec<Who>,
}

#[derive(Clone)]
enum Item {
    Players(Vec<Who>),
    Teams(Vec<Side>),
    Player(Who),
    Team(Side),
    Left,
    Right(bool),
    Close,
}

impl Item {
    fn enabled(&self) -> bool {
        match self {
            Item::Players(v) => !v.is_empty(),
            Item::Teams(v) => !v.is_empty(),
            Item::Right(on) => *on,
            _ => true,
        }
    }

    fn name(&self, words: &Words) -> String {
        let word = |k: &str| words.get(k).cloned().unwrap_or_default();
        match self {
            Item::Players(_) => word("spectatorMenu.teleport"),
            Item::Teams(_) => word("spectatorMenu.team_teleport"),
            Item::Player(w) => w.name.clone(),
            Item::Team(s) => s.name.clone(),
            Item::Left => word("spectatorMenu.previous_page"),
            Item::Right(_) => word("spectatorMenu.next_page"),
            Item::Close => word("spectatorMenu.close"),
        }
    }
}

enum Category {
    Root(Vec<Who>, Vec<Side>),
    Players(Vec<Who>),
    Teams(Vec<Side>),
}

impl Category {
    fn items(&self) -> Vec<Item> {
        match self {
            Category::Root(p, t) => vec![Item::Players(p.clone()), Item::Teams(t.clone())],
            Category::Players(p) => p.iter().cloned().map(Item::Player).collect(),
            Category::Teams(t) => t.iter().cloned().map(Item::Team).collect(),
        }
    }

    fn prompt(&self) -> &'static str {
        match self {
            Category::Root(..) => "spectatorMenu.root.prompt",
            Category::Players(_) => "spectatorMenu.teleport.prompt",
            Category::Teams(_) => "spectatorMenu.team_teleport.prompt",
        }
    }
}

struct Menu {
    category: Category,
    page: i32,
    selected: i32,
}

impl Menu {
    /// SpectatorMenu.getItem: six to a page, with the pages' arrows and a way out at the end.
    fn item(&self, slot: i32) -> Option<Item> {
        let i = slot + self.page * 6;
        let items = self.category.items();
        match slot {
            0 if self.page > 0 => Some(Item::Left),
            7 => Some(Item::Right(i < items.len() as i32)),
            8 => Some(Item::Close),
            _ => usize::try_from(i).ok().and_then(|i| items.get(i).cloned()),
        }
    }
}

/// What choosing something does.
pub enum Chosen {
    Nothing,
    Teleport(u128),
}

#[derive(Default)]
pub struct Spectate {
    menu: Option<Menu>,
    last: Option<Instant>,
}

/// UUID.compareTo: the halves as signed numbers.
fn order(uuid: u128) -> (i64, i64) {
    ((uuid >> 64) as u64 as i64, uuid as u64 as i64)
}

impl Spectate {
    pub fn active(&self) -> bool {
        self.menu.is_some()
    }

    /// SpectatorGui.getHotbarAlpha: whole for three seconds after a choice, gone two later.
    fn alpha(&self) -> f32 {
        self.last.map_or(0.0, |t| ((5000.0 - t.elapsed().as_secs_f32() * 1000.0) / 2000.0).clamp(0.0, 1.0))
    }

    fn open(players: &HashMap<u128, Listed>, teams: &HashMap<String, Team>) -> Menu {
        // ClientPacketListener.getListedOnlinePlayers, without spectators, by UUID.
        let mut listed: Vec<Who> = players.iter().filter(|(_, l)| l.listed && !l.spectator).map(|(u, l)| Who { uuid: *u, name: l.name.clone() }).collect();
        listed.sort_by_key(|w| order(w.uuid));
        let mut names: Vec<&String> = teams.keys().collect();
        names.sort();
        let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().subsec_nanos() as usize;
        let sides = names
            .into_iter()
            .filter_map(|n| {
                let t = &teams[n];
                let mut on: Vec<Who> = t.players.iter().filter_map(|p| players.iter().find(|(_, l)| l.name == *p && !l.spectator)).map(|(u, l)| Who { uuid: *u, name: l.name.clone() }).collect();
                if on.is_empty() {
                    return None;
                }
                let face = on[seed % on.len()].uuid;
                on.sort_by_key(|w| order(w.uuid));
                Some(Side { name: if t.display.is_empty() { n.clone() } else { t.display.clone() }, color: t.color.filter(|c| (0..16).contains(c)), face, players: on })
            })
            .collect();
        Menu { category: Category::Root(listed, sides), page: 0, selected: -1 }
    }

    /// SpectatorMenu.selectSlot: the first press picks it, the second does it.
    fn select(&mut self, slot: i32) -> Chosen {
        let Some(m) = &mut self.menu else { return Chosen::Nothing };
        let Some(item) = m.item(slot) else { return Chosen::Nothing };
        if m.selected != slot || !item.enabled() {
            m.selected = slot;
            return Chosen::Nothing;
        }
        let to = match item {
            Item::Players(p) => Category::Players(p),
            Item::Teams(t) => Category::Teams(t),
            Item::Team(s) => Category::Players(s.players),
            Item::Player(w) => return Chosen::Teleport(w.uuid),
            Item::Left | Item::Right(_) => {
                m.page += if matches!(item, Item::Left) { -1 } else { 1 };
                return Chosen::Nothing;
            }
            Item::Close => {
                (self.menu, self.last) = (None, None);
                return Chosen::Nothing;
            }
        };
        (m.category, m.selected, m.page) = (to, -1, 0);
        Chosen::Nothing
    }

    /// SpectatorGui.onHotbarSelected: a slot's button.
    pub fn hotbar(&mut self, slot: i32, players: &HashMap<u128, Listed>, teams: &HashMap<String, Team>) -> Chosen {
        self.last = Some(Instant::now());
        if self.menu.is_some() {
            return self.select(slot);
        }
        self.menu = Some(Spectate::open(players, teams));
        Chosen::Nothing
    }

    /// SpectatorGui.onHotbarActionKeyPressed: it opens, or does what is picked.
    pub fn press(&mut self, players: &HashMap<u128, Listed>, teams: &HashMap<String, Team>) -> Chosen {
        self.last = Some(Instant::now());
        match &self.menu {
            Some(m) if m.selected != -1 => self.select(m.selected),
            Some(_) => Chosen::Nothing,
            None => {
                self.menu = Some(Spectate::open(players, teams));
                Chosen::Nothing
            }
        }
    }

    /// SpectatorGui.onMouseScrolled: to the next slot with something that can be chosen.
    pub fn scroll(&mut self, way: i32) {
        let Some(m) = &mut self.menu else { return };
        let mut i = m.selected + way;
        while (0..=8).contains(&i) && !m.item(i).is_some_and(|t| t.enabled()) {
            i += way;
        }
        if (0..=8).contains(&i) {
            let _ = self.select(i);
            self.last = Some(Instant::now());
        }
    }

    /// Gone once faded (SpectatorGui.extractHotbar), and when no longer a spectator.
    pub fn tick(&mut self, spectator: bool) {
        if self.menu.is_some() && (!spectator || self.alpha() <= 0.0) {
            (self.menu, self.last) = (None, None);
        }
    }

    /// SpectatorGui.extractPage and extractAction.
    pub fn draw(&self, c: &mut Canvas, words: &Words, skins: &HashMap<u128, Skin>) {
        let Some(m) = &self.menu else { return };
        let a = self.alpha();
        if a <= 0.0 {
            return;
        }
        let white = |b: f32| [(255.0 * b) as u8, (255.0 * b) as u8, (255.0 * b) as u8, (255.0 * a) as u8];
        let mid = (WIDTH / 2.0).floor();
        let y = (HEIGHT - 22.0 * a).floor();
        c.sprite_color("hud/hotbar", mid - 91.0, y, white(1.0));
        if m.selected >= 0 {
            c.sprite_color("hud/hotbar_selection", mid - 92.0 + m.selected as f32 * 20.0, y - 1.0, white(1.0));
        }
        let face = |c: &mut Canvas, uuid: u128, x: f32, y: f32, color| {
            let skin = skins.get(&uuid).map_or_else(|| crate::skins::default(uuid), |s| s.number());
            c.face(skin, x + 2.0, y + 2.0, 12.0, color);
        };
        for slot in 0..9 {
            let Some(item) = m.item(slot) else { continue };
            let (x, y) = (mid - 90.0 + slot as f32 * 20.0 + 2.0, y + 3.0);
            let b = if item.enabled() { 1.0 } else { 0.25 };
            match &item {
                Item::Players(_) => c.sprite_color("spectator/teleport_to_player", x, y, white(b)),
                Item::Teams(_) => c.sprite_color("spectator/teleport_to_team", x, y, white(b)),
                Item::Left => c.sprite_color("spectator/scroll_left", x, y, white(b)),
                Item::Right(_) => c.sprite_color("spectator/scroll_right", x, y, white(b)),
                Item::Close => c.sprite_color("spectator/close", x, y, white(b)),
                Item::Player(w) => face(c, w.uuid, x, y, white(1.0)),
                Item::Team(s) => {
                    if let Some(n) = s.color {
                        let rgb = crate::ui::color_code(n as usize).map(|v| (f32::from(v) * b) as u8);
                        c.rect(x + 1.0, y + 1.0, 14.0, 14.0, [rgb[0], rgb[1], rgb[2], 255]);
                    }
                    face(c, s.face, x, y, white(b));
                }
            }
        }
        let text = match m.item(m.selected) {
            Some(i) => i.name(words),
            None => words.get(m.category.prompt()).cloned().unwrap_or_default(),
        };
        let x = ((WIDTH - c.width(&text)) / 2.0).floor();
        c.text(&text, x, HEIGHT - 35.0, [255, 255, 255, (255.0 * a) as u8]);
    }
}
