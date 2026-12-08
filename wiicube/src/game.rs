//! Playing: the GamePad drives the player, the player's moves and actions go to the server.
//!
//! The left stick walks and the right one looks; what the buttons do is in `controls.rs`. Jumping
//! twice quickly flies, where the server allows it; pushing the left stick forward twice sprints.
//!
//! What goes to the server follows vanilla's LocalPlayer and MultiPlayerGameMode: the player
//! input flags when they change, sprinting as a player command, the position and rotation each
//! tick they changed (or every 20 ticks), ClientTickEnd, and block actions with a sequence number.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use horizon_mobs::spear::Kinetic;
use horizon_protocol::item::{Component, component};
use horizon_protocol::packets::{Empty, play};

use crate::advance::{self, Advancements};
use crate::aim;
use crate::book::Book;
use crate::border::Border;
use crate::controls::{Action, Controls};
use crate::draw::{Draw, Img, Mode, Phase, Vertex};
use crate::hand::{Hand, Held, Swing, Using};
use crate::hud::Shapes;
use crate::maps::Maps;
use crate::math::{Random, place_seed};
use crate::net::{self, Outbox};
use crate::entities::{self, Entities};
use crate::overlay::{Overlay, attribute, effect};
use crate::pack::{Blocks, EntityType, Fluid, Item, Models, Odd, Tab};
use crate::particles::Particles;
use crate::player::{self, Hit, Input, Player};
use crate::screen::{Click, HOTBAR, Names, OFF_HAND, Screens};
use crate::sound::{Cue, What};
use crate::sys::{Config, GamePad};
use crate::ui::{Canvas, HEIGHT, WHITE, WIDTH};
use crate::station::Pressed;
use crate::stats::Stats;
use crate::talk::Word;
use crate::things;
use crate::vehicle::{self, Vehicle};
use crate::world::World;

mod happen;
use happen::Emitter;

/// The player's game mode, as the server numbers them.
pub const SURVIVAL: i32 = 0;
pub const CREATIVE: i32 = 1;
pub const ADVENTURE: i32 = 2;
pub const SPECTATOR: i32 = 3;
/// How fast what is ridden walks and flies, and how strongly it jumps, until the server says.
const MOUNT: [f64; 3] = [0.225, 0.05, 0.7];
/// The lectern's number among screens.
const LECTERN: i32 = 17;

pub struct Game {
    pub player: Option<Player>,
    outbox: Option<Outbox>,
    /// Says what the player says.
    talk: Option<crate::queue::Sender<Word>>,
    /// Who the player is to the server.
    pub me: (String, u128),
    pub entity_id: i32,
    pub game_mode: i32,
    /// The view, in the renderer's convention (radians; yaw 0 looks down -z).
    pub yaw: f32,
    pub pitch: f32,
    /// What the server last heard.
    sent_pos: [f64; 3],
    sent_rot: (f32, f32),
    sent_flags: u8,
    sent_input: u8,
    sent_sprint: bool,
    since_pos: u32,
    sequence: i32,
    /// The block being broken and how far along (0..1).
    pub breaking: Option<(Hit, f32)>,
    destroy_delay: u32,
    use_delay: u32,
    /// Ticks the item has been in use.
    use_ticks: u32,
    /// Ticks until what is being eaten or drawn is done (`u32::MAX`: until let go).
    using: Option<u32>,
    /// With which hand.
    using_hand: i32,
    /// A line is out.
    pub fishing: bool,
    /// A sign being written: where, which side, its lines so far.
    pub sign: Option<([i32; 3], bool, Vec<String>)>,
    /// What the player sits on, and steers, if that is up to it.
    pub riding: Option<i32>,
    pub vehicle: Option<Vehicle>,
    /// Others' speed and jump strength, for when they are ridden.
    speeds: HashMap<i32, [f64; 3]>,
    /// What items do, by protocol id.
    pub uses: Arc<Vec<Item>>,
    pub target: Option<Hit>,
    pub slot: i32,
    /// Toggle sprint: the sprint button counts as held until pressed again.
    sprint_toggled: bool,
    /// Sneaking was turned on (if it is to stay on).
    sneak_latched: bool,
    /// Ticks the drop button has been down.
    drop_ticks: u32,
    /// How far the right stick has turned a list, in rows.
    scrolled: f32,
    /// From the eye, from behind, or from the front.
    pub perspective: u8,
    pub settings: Config,
    /// Ticks since A was last pressed, for the double tap that toggles flying.
    since_jump_press: u32,
    pub free_camera: bool,
    /// The entity a spectator looks out of (ClientboundSetCameraPacket), if not the player.
    pub watching: Option<i32>,
    /// A spectator's crosshair: on what has a screen (Gui.canRenderCrosshairForSpectator).
    peeks: bool,
    /// What a message can go on with.
    pub suggest: crate::suggest::Suggest,
    /// Whether it rains on the player.
    pub rained_on: bool,
    /// PlayerLoaded has gone (once per level).
    loaded_sent: bool,
    pub screens: Screens,
    pub overlay: Overlay,
    pub hand: Hand,
    /// Others' digging: which block, how far along (0..10).
    cracks: HashMap<i32, ([i32; 3], u8)>,
    /// What is to be heard, and which blocks changed before the server said so.
    pub cues: Vec<Cue>,
    pub changes: Vec<([i32; 3], u16)>,
    pub random: Random,
    /// How far walked for the next step, and how far fallen.
    walked: f32,
    next_step: f32,
    fallen: f64,
    was_in_water: bool,
    was_under: bool,
    /// How much wider the view is for speed, last tick and now.
    wide: [f32; 2],
    /// What killed the player, until it is shown.
    pub died: Option<String>,
    pub border: Border,
    pub maps: Rc<RefCell<Maps>>,
    /// The book that is open.
    pub book: Option<Book>,
    /// The end poem and the credits, after leaving the End the first time.
    pub credits: Option<crate::credits::Credits>,
    pub advancements: Advancements,
    pub stats: Stats,
    dead: bool,
    died_at: u32,
    dig_ticks: u32,
    body: player::Body,
    /// Whether the server had it flying when it last said.
    flies: bool,
    /// How fast it breaks blocks, and how fast under water.
    break_speed: f32,
    under_water: f32,
    /// How far it reaches blocks and entities.
    reach: [f64; 2],
    /// What the mining_efficiency attribute adds.
    efficiency: f32,
    /// Items' and effects' names, and the server's enchantments.
    pub items: Vec<String>,
    pub effects: Vec<String>,
    attributes: Vec<String>,
    pub enchantments: Vec<String>,
    slot_changed: Instant,
    /// English text by translation key.
    pub words: Arc<HashMap<String, String>>,
    /// The entity the crosshair is on, nearer than any block.
    pub entity_target: Option<i32>,
    /// The entity aimed at lives (Hud.extractCrosshair).
    pub aims_alive: bool,
    /// Where on it.
    entity_at: Option<[f64; 3]>,
    /// Kinds of damage and records by the server's numbers.
    pub damages: Vec<String>,
    pub songs: Vec<String>,
    pub types: Arc<Vec<EntityType>>,
    /// Ticks so far.
    now: u32,
    /// What can't be used again yet, by group: since when and until when.
    cooldowns: HashMap<String, (u32, u32)>,
    emitters: Vec<Emitter>,
    /// Rockets' crackling that is still to come: where, which, in how many ticks.
    twinkles: Vec<([f64; 3], &'static str, u32)>,
    /// A totem flies at the screen: the item, ticks left, and how far off to the sides.
    pub activated: Option<(i32, i32, [f32; 2])>,
    /// Records put on and taken off, and sounds the server wants to end.
    pub discs: Vec<([i32; 3], Option<String>)>,
    /// Jukeboxes that started or stopped, for parrots.
    dances: Vec<([i32; 3], bool)>,
    pub quiets: Vec<(Option<u8>, Option<String>)>,
}

/// Where "Leave Bed" is.
const LEAVE_BED: [f32; 4] = [WIDTH / 2.0 - 100.0, HEIGHT - 40.0, 200.0, 20.0];

/// ServerboundPlayerActionPacket.Action; 26.x put CHANGE_DESTROY_DIRECTION at 1.
mod action {
    pub const START_DESTROY: i32 = 0;
    pub const ABORT_DESTROY: i32 = 2;
    pub const STOP_DESTROY: i32 = 3;
    pub const DROP_ALL: i32 = 4;
    pub const DROP_ITEM: i32 = 5;
    pub const RELEASE_USE: i32 = 6;
    pub const SWAP_HANDS: i32 = 7;
    pub const STAB: i32 = 8;
}

impl Game {
    pub fn new(words: Arc<HashMap<String, String>>, uses: Arc<Vec<Item>>, items: Vec<String>, effects: Vec<String>, attributes: Vec<String>, tabs: Vec<Tab>, settings: Config) -> Game {
        Game {
            player: None,
            outbox: None,
            talk: None,
            me: Default::default(),
            entity_id: 0,
            game_mode: SURVIVAL,
            yaw: 0.0,
            pitch: 0.0,
            sent_pos: [f64::NAN; 3],
            sent_rot: (f32::NAN, f32::NAN),
            sent_flags: 0xFF,
            sent_input: 0,
            sent_sprint: false,
            since_pos: 0,
            sequence: 0,
            breaking: None,
            destroy_delay: 0,
            use_delay: 0,
            use_ticks: 0,
            using: None,
            using_hand: 0,
            fishing: false,
            sign: None,
            book: None,
            credits: None,
            advancements: Advancements::new(words.clone()),
            stats: Stats::new(words.clone()),
            border: Border::default(),
            maps: Rc::default(),
            riding: None,
            vehicle: None,
            speeds: HashMap::new(),
            target: None,
            slot: 0,
            sprint_toggled: false,
            sneak_latched: false,
            drop_ticks: 0,
            scrolled: 0.0,
            perspective: 0,
            settings,
            since_jump_press: 100,
            free_camera: false,
            watching: None,
            peeks: false,
            suggest: Default::default(),
            rained_on: false,
            loaded_sent: false,
            screens: Screens::new(tabs, uses.clone(), Arc::new(items.clone())),
            uses,
            overlay: Overlay::new(),
            hand: Hand::default(),
            cracks: HashMap::new(),
            cues: Vec::new(),
            changes: Vec::new(),
            random: Random::new(31),
            walked: 0.0,
            next_step: 1.0,
            fallen: 0.0,
            was_in_water: false,
            was_under: false,
            wide: [1.0; 2],
            died: None,
            dead: false,
            died_at: 0,
            dig_ticks: 0,
            body: player::Body::default(),
            flies: false,
            break_speed: 1.0,
            under_water: 0.2,
            reach: [4.5, 3.0],
            efficiency: 0.0,
            items,
            effects,
            attributes,
            enchantments: Vec::new(),
            damages: Vec::new(),
            songs: Vec::new(),
            types: Arc::default(),
            now: 0,
            cooldowns: HashMap::new(),
            emitters: Vec::new(),
            twinkles: Vec::new(),
            activated: None,
            discs: Vec::new(),
            dances: Vec::new(),
            quiets: Vec::new(),
            slot_changed: Instant::now(),
            words,
            entity_target: None,
            aims_alive: false,
            entity_at: None,
        }
    }

    fn send(&self, packet: play::Serverbound) {
        if let Some(o) = &self.outbox {
            net::send(o, &packet);
        }
    }

    /// There is a connection, but no level yet: something to hang up and to answer through.
    pub fn linked(&mut self, outbox: Outbox) {
        self.outbox = Some(outbox);
    }

    pub fn take_outbox(&mut self) -> Option<Outbox> {
        self.outbox.take()
    }

    pub fn joined(&mut self, outbox: Outbox, talk: crate::queue::Sender<Word>, me: (String, u128), entity_id: i32, game_mode: i32) {
        (self.outbox, self.talk, self.me) = (Some(outbox), Some(talk), me);
        self.loaded_sent = false;
        self.entity_id = entity_id;
        self.player = None;
        (self.body, self.flies) = (player::Body::default(), false);
        (self.break_speed, self.under_water, self.reach, self.efficiency) = (1.0, 0.2, [4.5, 3.0], 0.0);
        self.set_game_mode(game_mode);
    }

    /// The connection is gone: nobody to send to, nothing to play.
    pub fn left(&mut self) {
        (self.outbox, self.talk) = (None, None);
        self.suggest.clear();
        self.player = None;
        self.screens.clear();
        self.overlay = Overlay::new();
        self.hand = Hand::default();
        self.died = None;
        self.book = None;
        self.credits = None;
        self.advancements.left();
        self.stats.left();
        self.border = Border::default();
        self.maps.borrow_mut().clear();
        self.new_level();
    }

    /// Joined, and waiting to be put somewhere or for the chunk the player stands in there.
    pub fn terrain_loading(&self) -> bool {
        self.outbox.is_some() && !self.loaded_sent
    }

    /// A new level (joining, respawning, another dimension): wait for it to load again.
    pub fn new_level(&mut self) {
        self.loaded_sent = false;
        self.breaking = None;
        self.target = None;
        self.cracks.clear();
        self.fallen = 0.0;
        (self.riding, self.vehicle, self.watching) = (None, None, None);
        self.speeds.clear();
        self.cooldowns.clear();
        self.emitters.clear();
        self.twinkles.clear();
        self.activated = None;
    }

    pub fn set_game_mode(&mut self, mode: i32) {
        self.game_mode = mode;
        if let Some(p) = &mut self.player {
            p.no_clip = mode == SPECTATOR;
            if mode == SPECTATOR {
                p.flying = true;
            }
        }
    }

    pub fn abilities(&mut self, flags: i8, fly_speed: f32, walk_speed: f32) {
        if let Some(p) = &mut self.player {
            p.flying = flags & 2 != 0;
        }
        self.flies = flags & 2 != 0;
        (self.body.may_fly, self.body.fly_speed, self.body.usual_speed) = (flags & 4 != 0, fly_speed, walk_speed);
    }

    /// The server moved the player (vanilla's ClientPacketListener.handleMovePlayer): take the
    /// position and accept the teleport.
    pub fn teleport(&mut self, id: i32, pos: [f64; 3], yaw: f32, pitch: f32, delta: [f64; 3], relatives: i32) {
        use play::relative;
        let flies = self.flies;
        let player = self.player.get_or_insert_with(|| {
            let mut p = Player::new(pos);
            p.flying = flies;
            p
        });
        let pos: [f64; 3] = std::array::from_fn(|i| if relatives & (relative::X << i) != 0 { player.pos[i] + pos[i] } else { pos[i] });
        let yaw = if relatives & relative::Y_ROT != 0 { player.yaw + yaw } else { yaw };
        let pitch = if relatives & relative::X_ROT != 0 { player.pitch + pitch } else { pitch };
        let old = player.vel;
        player.vel = std::array::from_fn(|i| if relatives & (relative::DELTA_X << i) != 0 { old[i] + delta[i] } else { delta[i] });
        player.pos = pos;
        player.previous = pos;
        player.yaw = yaw;
        player.pitch = pitch;
        self.yaw = yaw.to_radians() + core::f32::consts::PI;
        self.pitch = -pitch.to_radians();
        let mode = self.game_mode;
        self.set_game_mode(mode);
        self.send(play::Serverbound::AcceptTeleportation(play::AcceptTeleportation { id, x: pos[0], y: pos[1], z: pos[2], yaw, pitch }));
        // The server's position is the one to report from now on.
        self.sent_pos = pos;
        self.sent_rot = (yaw, pitch);
    }

    /// Looking around, every frame (smoother than per tick).
    pub fn look(&mut self, c: &Controls, dt: f32) {
        self.yaw += c.look_x * 2.6 * dt;
        self.pitch = (self.pitch + c.look_y * 2.0 * dt).clamp(-1.55, 1.55);
    }

    fn look_vector(&self) -> [f64; 3] {
        let (sy, cy) = (f64::from(self.yaw).sin(), f64::from(self.yaw).cos());
        let (sp, cp) = (f64::from(self.pitch).sin(), f64::from(self.pitch).cos());
        [sy * cp, sp, -cy * cp]
    }

    /// One game tick: move, aim, break, place, tell the server.
    pub fn tick(&mut self, c: &mut Controls, world: &World, blocks: &Blocks, models: &Models, entities: &Entities, types: &[EntityType], particles: &mut Particles) {
        self.overlay.under = self.player.as_ref().is_some_and(|p| p.eye_wet);
        self.overlay.tick();
        if let Some((volume, pitch)) = self.overlay.pops.take().filter(|_| matches!(self.game_mode, SURVIVAL | ADVENTURE)) {
            self.cue_named("ui.hud.bubble_pop", None, volume, pitch);
        }
        self.border.tick();
        self.now += 1;
        let now = self.now;
        self.cooldowns.retain(|_, (_, to)| *to > now);
        self.go_on(entities, world, models, particles);
        particles.tick(world, blocks);
        self.overlay.jump = self.vehicle.as_ref().filter(|v| v.jumps()).map(|v| (v.charge, v.cooldown > 0));
        self.overlay.spectate.tick(self.game_mode == SPECTATOR);
        if self.game_mode == SPECTATOR && (c.prev_slot || c.next_slot) {
            let way = if c.next_slot { 1 } else { -1 };
            if self.overlay.spectate.active() {
                self.overlay.spectate.scroll(way);
            } else {
                // MouseHandler.onScroll: without the menu, the wheel sets how fast a spectator flies.
                self.body.fly_speed = (self.body.fly_speed - way as f32 * 0.005).clamp(0.0, 0.2);
            }
        } else if c.prev_slot || c.next_slot {
            self.pick_slot((self.slot + if c.next_slot { 1 } else { 8 }) % 9);
        }
        // Dead, even if nobody says of what (one may have left dead): the screen that says so, and
        // nothing moves.
        if self.overlay.health <= 0.0 {
            if !std::mem::replace(&mut self.dead, true) {
                self.died.get_or_insert_default();
                self.stop_playing();
            }
            self.hand.dies();
            return;
        }
        self.hand.lives();
        // The word that it happened comes a moment before the health that says so.
        self.dead &= now < self.died_at + 20;
        let mode = self.game_mode;
        // UseEffects: a spear held out doesn't slow.
        let slowed = self.using.is_some() && self.held(self.using_hand).spear.is_none();
        let Some(player) = self.player.as_mut() else {
            *c = Controls { move_x: c.move_x, move_y: c.move_y, look_x: c.look_x, look_y: c.look_y, ..Controls::default() };
            return;
        };
        // Vanilla's LevelLoadTracker: nothing moves, and the server isn't told the level is ready
        // (PlayerLoaded), until the chunk the player stands in has arrived. The server checks
        // moves against where it last saw the player, so moving earlier gets it pulled back.
        if !self.loaded_sent {
            if !world.loaded(player.pos[0].floor() as i32, player.pos[2].floor() as i32) {
                return;
            }
            self.loaded_sent = true;
            if let Some(o) = &self.outbox {
                net::send(o, &play::Serverbound::PlayerLoaded(Empty));
            }
        }
        // Free camera: the player stands still.
        let walking = !self.free_camera;

        if self.settings.toggle_sneak {
            self.sneak_latched ^= c.sneak_pressed;
            c.sneak = self.sneak_latched && !player.flying || c.sneak && player.flying;
        }
        // Sprint: the button (held, or toggled on); the player decides when a sprint starts and stops.
        self.sprint_toggled ^= self.settings.toggle_sprint && c.sprint_pressed;
        let sprint = if self.settings.toggle_sprint { self.sprint_toggled } else { c.sprint };
        // Player.hasEnoughFoodToDoExhaustiveManoeuvres and LocalPlayer.isMobilityRestricted.
        let tired = !(self.overlay.food > 6 || player.may_fly) || self.overlay.effects.contains_key(&effect::BLINDNESS);
        // A double tap of A toggles flying where the server allows it.
        if c.jump_pressed {
            if self.since_jump_press < 7 && player.may_fly && mode != SPECTATOR {
                player.flying = !player.flying;
                if let Some(o) = &self.outbox {
                    net::send(o, &play::Serverbound::PlayerAbilities(play::PlayerAbilitiesRequest { flags: if player.flying { 2 } else { 0 } }));
                }
                self.since_jump_press = 100;
            } else {
                self.since_jump_press = 0;
            }
        }
        // In the air with wings on: they open.
        let wings = self.screens.slot(6).and_then(|s| Some((s, self.uses.get(s.item as usize)?))).is_some_and(|(s, u)| u.key == "elytra" && s.damage() < i32::from(u.lasts) - 1);
        if c.jump_pressed
            && wings
            && player.glide()
            && let Some(o) = &self.outbox
        {
            net::send(o, &play::Serverbound::PlayerCommand(play::PlayerCommand { id: self.entity_id, action: 6, data: 0 }));
        }
        player.gliding &= wings;
        self.since_jump_press = self.since_jump_press.saturating_add(1);

        let input = if walking {
            Input { forward: c.move_y, strafe: -c.move_x, jump: c.jump, sneak: c.sneak, sprint, tired, using: slowed }
        } else {
            Input::default()
        };
        player.yaw = (self.yaw - core::f32::consts::PI).to_degrees();
        player.pitch = -self.pitch.to_degrees();
        player.border = self.border.bounds(1.0);
        (player.may_fly, player.fly_speed, player.walk_speed, player.step) = (self.body.may_fly, self.body.fly_speed, self.body.walk_speed, self.body.step);
        let has = |e: i32| self.overlay.effects.get(&e).map(|e| e.level);
        player.gifts = player::Gifts {
            levitation: has(effect::LEVITATION),
            grace: has(effect::GRACE).is_some(),
            weaving: has(effect::WEAVING).is_some(),
            lift: has(effect::JUMP_BOOST).map_or(0.0, |l| f64::from(0.1f32 * (l + 1) as f32)),
            floats: has(effect::SLOW_FALLING).is_some(),
            light_boots: self.screens.slot(8).and_then(|s| self.uses.get(s.item as usize)).is_some_and(|i| i.key == "leather_boots"),
            auto_jump: self.settings.auto_jump,
            ..self.body.gifts
        };
        let before = player.pos;
        // Sitting on something, the player goes where it goes.
        let mut sits = None;
        // LivingEntity.setPosToBed.
        let bed = self.overlay.bed.map(|b| {
            let state = world.state(b[0], b[1], b[2]).unwrap_or(0);
            let top = blocks.outline(state, b).iter().map(|b| b[4]).reduce(f64::max).unwrap_or(0.5625);
            // Straw beds are slept on at their foot's height.
            let top = if matches!(blocks.get(state).odd, Odd::Straw(_)) { top.min(0.25) } else { top };
            [f64::from(b[0]) + 0.5, f64::from(b[1]) + top + 0.125, f64::from(b[2]) + 0.5]
        });
        self.fishing = false;
        if let Ok(mut around) = entities.lock() {
            self.fishing = around.bobber_of(self.entity_id);
            player.pushed = around.rocket_on(self.entity_id);
            self.overlay.mount = self.riding.and_then(|id| around.map.get(&id)?.health());
            self.overlay.skins = around.names.iter().map(|(u, n)| (*u, n.1)).collect();
            let time = around.time;
            // Only who sits in front steers.
            let front = around.map.get(&self.entity_id).and_then(|e| e.seat()).is_none_or(|s| s.n == 0);
            let holds = |key: &str| [HOTBAR + self.slot as usize, OFF_HAND].iter().any(|i| self.screens.slot(*i).and_then(|s| self.uses.get(s.item as usize)).is_some_and(|u| u.key == key));
            let seat = self.riding.and_then(|id| {
                let e = around.map.get_mut(&id)?;
                let ty = types.get(e.kind as usize)?;
                let (at, yaw) = e.stands();
                let kind = if front { e.steers_as(ty, [holds("carrot_on_a_stick"), holds("warped_fungus_on_a_stick")]) } else { None };
                let [speed, flying, jump] = self.speeds.get(&id).copied().unwrap_or(MOUNT);
                Some((id, at, yaw, kind, vehicle::Beast { speed, flying, jump, ..e.beast(time, kind.is_some() && input.forward > 0.0) }, ty))
            });
            if let Some((id, at, yaw, kind, beast, ty)) = seat {
                if self.vehicle.as_ref().map(|v| (v.id, v.kind)) != kind.map(|k| (id, k)) {
                    if let Some(e) = self.vehicle.take().and_then(|v| around.map.get_mut(&v.id)) {
                        e.let_go();
                    }
                    self.vehicle = kind.map(|k| Vehicle::new(id, k, at, yaw, ty.width, ty.height, models));
                }
                match &mut self.vehicle {
                    Some(v) => {
                        let old = v.body.yaw;
                        v.tick(input, (player.yaw, player.pitch), beast, world, blocks, models);
                        if v.kind == vehicle::Kind::Boat {
                            // The view turns with the boat, and no farther round than the neck goes.
                            let off = (player.yaw - old + 180.0).rem_euclid(360.0) - 180.0;
                            let yaw = v.body.yaw + off.clamp(-105.0, 105.0);
                            self.yaw += (yaw - player.yaw).to_radians();
                            player.yaw = yaw;
                        }
                        let paddles = if v.kind == vehicle::Kind::Boat { v.paddles } else { [false; 2] };
                        if let Some(e) = around.map.get_mut(&id) {
                            e.steer(v.body.previous, v.body.pos, v.body.yaw, paddles);
                        }
                        sits = around.seat(self.entity_id, Some((v.body.pos, v.body.yaw))).map(|at| (at, player.pos));
                    }
                    None => {
                        sits = around.seat(self.entity_id, None).map(|at| (at, player.pos));
                    }
                }
            } else if let Some(v) = self.vehicle.take()
                && let Some(e) = around.map.get_mut(&v.id)
            {
                e.let_go();
            }
        }
        if let Some(at) = bed {
            sits = Some((at, at));
            player.fall = 0.0;
        }
        match sits {
            Some((at, from)) => {
                (player.previous, player.pos, player.vel) = (from, at, [0.0; 3]);
                (player.sneaking, player.on_ground) = (false, false);
                player.sprinting = (player.sprinting || input.sprint) && !input.tired && input.forward > 1.0e-5 && self.vehicle.as_ref().is_some_and(|v| v.sprints());
            }
            // LocalPlayer.isControlledCamera: looking out of another, it stays put.
            None if self.watching.is_some() => player.vel = [0.0; 3],
            None => {
                let was = player.bounds();
                player.tick(input, world, blocks, models);
                if self.game_mode != 3 && !self.dead {
                    player.geysers(world, blocks, models);
                }
                // LivingEntity.checkAutoSpinAttack: whom it meets throws it back.
                if player.spin > 0
                    && let Ok(around) = entities.lock()
                {
                    let now = player.bounds();
                    let met = around.map.iter().filter(|(id, _)| **id != self.entity_id).any(|(_, e)| {
                        let Some(ty) = types.get(e.kind as usize).filter(|_| e.mob.is_some()) else { return false };
                        let ([w, h], p) = (e.size(ty).map(f64::from), e.at());
                        let (lo, hi) = ([p[0] - w / 2.0, p[1], p[2] - w / 2.0], [p[0] + w / 2.0, p[1] + h, p[2] + w / 2.0]);
                        (0..3).all(|i| lo[i] < was.max[i].max(now.max[i]) && hi[i] > was.min[i].min(now.min[i]))
                    });
                    if met {
                        (player.spin, player.vel) = (0, player.vel.map(|v| v * -0.2));
                    }
                }
            }
        }
        let moved = ((player.pos[0] - before[0]).powi(2) + (player.pos[2] - before[2]).powi(2)).sqrt();

        // The input flags (forward 1, backward 2, left 4, right 8, jump 16, sneak 32, sprint 64).
        let flags = u8::from(input.forward > 0.0)
            | u8::from(input.forward < 0.0) << 1
            | u8::from(input.strafe > 0.0) << 2
            | u8::from(input.strafe < 0.0) << 3
            | u8::from(input.jump) << 4
            | u8::from(input.sneak) << 5
            | u8::from(input.sprint) << 6;
        let (sprinting, pos, rot, on_ground, hc) = (player.sprinting, player.pos, (player.yaw, player.pitch), player.on_ground, player.horizontal_collision);
        let eye = player.eye(1.0);
        let (vel, flying, dropped) = (player.vel, player.flying, before[1] - player.pos[1]);
        // Speed widens the view (AbstractClientPlayer.getFieldOfViewModifier).
        let (in_water, player_on_ground, swimming) = (player.eye_wet, player.on_ground, player.swimming);
        let pace = if self.body.usual_speed == 0.0 { 1.0 } else { player.walk_speed * if sprinting { 1.3 } else { 1.0 } / self.body.usual_speed };
        let mut wide = (pace + 1.0) / 2.0 * if flying { 1.1 } else { 1.0 };
        // Java counts the tick of use that begins as used by now; here it is counted a tick later.
        let bow = if let Using::Bow(t) = self.use_pose(self.using_hand) {
            wide *= 1.0 - ((t + 1.0) / 20.0).min(1.0).powi(2) * 0.15;
            true
        } else {
            false
        };
        // The scale of the effect applies to all of it but the spyglass's, before the smoothing and the clamp
        // (Camera.tickFov).
        let wide = if !bow && self.scoping() { 0.1 } else { 1.0 + (wide - 1.0) * self.settings.fov_effects };
        self.wide = [self.wide[1], self.wide[1] + (wide.clamp(0.1, 1.5) - self.wide[1]) * 0.5];
        if flags != self.sent_input {
            self.sent_input = flags;
            self.send(play::Serverbound::PlayerInput(play::PlayerInput { flags }));
        }
        if sprinting != self.sent_sprint {
            self.sent_sprint = sprinting;
            // ServerboundPlayerCommandPacket.Action: START_SPRINTING 1, STOP_SPRINTING 2.
            self.send(play::Serverbound::PlayerCommand(play::PlayerCommand { id: self.entity_id, action: if sprinting { 1 } else { 2 }, data: 0 }));
        }
        self.footsteps(pos, moved, dropped, on_ground, flying, sprinting, world, blocks, models, particles);
        let held = self.screens.slot(HOTBAR + self.slot as usize).map(|s| s.item);
        let speed = held.and_then(|i| self.uses.get(i as usize)).map_or(4.0, |i| i.attack_speed);
        let off = self.screens.slot(OFF_HAND).map(|s| s.item);
        // LocalPlayer.isHandsBusy: rowing.
        let busy = self.vehicle.as_ref().is_some_and(|v| v.kind == vehicle::Kind::Boat) && flags & 15 != 0;
        // AbstractClientPlayer.updateBob: no pace in the air or while swimming.
        self.hand.tick(held, off, speed, vel, moved, on_ground && !swimming, [rot.1, rot.0], busy);
        // LocalPlayer.sendPosition.
        self.since_pos += 1;
        let d: f64 = (0..3).map(|i| (pos[i] - self.sent_pos[i]).powi(2)).sum();
        // NaN before the first send: that counts as moved.
        let moved = d.is_nan() || d > 2.0e-4 * 2.0e-4 || self.since_pos >= 20;
        let turned = rot != self.sent_rot;
        let sat = sits.is_some();
        let move_flags = u8::from(on_ground) | u8::from(hc) << 1;
        let [x, y, z] = pos;
        let (yaw, pitch) = rot;
        if self.watching.is_some() {
            // LocalPlayer.sendPosition: only from its own eyes.
        } else if sat {
            // LocalPlayer.tick: which way it looks, and where it steers what it sits on.
            self.send(play::Serverbound::MovePlayerRot(play::MovePlayerRot { yaw, pitch, flags: move_flags }));
            if let Some(v) = &mut self.vehicle {
                let (id, paddles, leaps) = (self.entity_id, v.paddles, v.leaps.take());
                let (position, way, on_ground, boat) = (v.body.pos, v.body.yaw, v.body.on_ground, v.kind == vehicle::Kind::Boat);
                self.send(play::Serverbound::MoveVehicle(play::MoveVehicleRequest { position, yaw: way, pitch: if boat { 0.0 } else { pitch * 0.5 }, on_ground }));
                if boat {
                    self.send(play::Serverbound::PaddleBoat(play::PaddleBoat { left: paddles[0], right: paddles[1] }));
                }
                if let Some(power) = leaps {
                    self.send(play::Serverbound::PlayerCommand(play::PlayerCommand { id, action: 3, data: power }));
                }
            }
        } else if moved && turned {
            self.send(play::Serverbound::MovePlayerPosRot(play::MovePlayerPosRot { x, y, z, yaw, pitch, flags: move_flags }));
        } else if moved {
            self.send(play::Serverbound::MovePlayerPos(play::MovePlayerPos { x, y, z, flags: move_flags }));
        } else if turned {
            self.send(play::Serverbound::MovePlayerRot(play::MovePlayerRot { yaw, pitch, flags: move_flags }));
        } else if move_flags != self.sent_flags {
            self.send(play::Serverbound::MovePlayerStatus(play::MovePlayerStatus { flags: move_flags }));
        }
        if moved {
            self.sent_pos = pos;
            self.since_pos = 0;
        }
        if turned {
            self.sent_rot = rot;
        }
        self.sent_flags = move_flags;

        // Aim: what the crosshair is on (block_interaction_range: 4.5, 5 in creative).
        let reach = self.reach[0];
        let eye = [eye[0], eye[1], eye[2]];
        let blind = self.free_camera || self.watching.is_some();
        self.target = if blind { None } else { player::ray(eye, self.look_vector(), reach, world, blocks) };
        (self.entity_target, self.entity_at) = if blind { None } else { self.aimed_entity(eye, entities, types) }.unzip();
        self.aims_alive = self.entity_target.and_then(|id| entities.lock().ok()?.map.get(&id)?.health()).is_some_and(|(h, _)| h > 0.0);
        // The entity is in front: no block is aimed at.
        if self.entity_target.is_some() {
            self.target = None;
        }
        self.peeks = match (self.entity_target, self.target) {
            (Some(id), _) => entities.lock().is_ok_and(|a| a.map.get(&id).and_then(|e| types.get(e.kind as usize)).is_some_and(|t| {
                let n = t.name.trim_start_matches("minecraft:");
                n.ends_with("_chest_boat") || n.ends_with("_chest_raft") || matches!(n, "chest_minecart" | "hopper_minecart")
            })),
            (None, Some(hit)) => world.state(hit.pos[0], hit.pos[1], hit.pos[2]).is_some_and(|s| blocks.get(s).menu),
            _ => false,
        };
        let free = walking && !busy && mode != SPECTATOR && self.using.is_none();
        let spear = self.held(0).spear;
        if mode == SPECTATOR {
            // Minecraft.startAttack: a spectator goes into what it clicks.
            if walking && c.attack_pressed {
                self.send(play::Serverbound::SpectatorAction(play::SpectatorAction { target: self.entity_target }));
            }
        } else if let Some(k) = spear {
            // MultiPlayerGameMode.piercingAttack: it goes through all in front, once it is ready.
            if free && c.attack_pressed && self.hand.ready(speed, 0.0) >= 1.0 {
                self.hand_action(action::STAB);
                self.hand.struck(false);
                self.hand.swing(Swing { off: false, stab: true, takes: self.swing_time(k.attack_ticks) });
                self.cue_named(k.attack_sound.trim_start_matches("minecraft:"), None, 1.0, 1.0);
            }
        } else if free && (c.attack_pressed || (c.attack && self.target.is_some())) {
            if c.attack_pressed {
                if let Some(id) = self.entity_target {
                    self.send(play::Serverbound::Attack(play::Attack { id }));
                    // Player.causeExtraKnockback: a blow at somebody in full run takes the run out of it.
                    let person = entities.lock().is_ok_and(|a| a.map.get(&id).and_then(|e| types.get(e.kind as usize)).is_some_and(|t| t.category == 3));
                    if person
                        && sprinting
                        && self.hand.ready(speed, 0.5) > 0.9
                        && let Some(p) = &mut self.player
                    {
                        p.vel = [p.vel[0] * 0.6, p.vel[1], p.vel[2] * 0.6];
                        p.sprinting = false;
                    }
                }
                if self.target.is_none() {
                    self.hand.struck(self.entity_target.is_none());
                }
            }
            // The arm swings, for others to see too.
            self.send(play::Serverbound::Punch(Empty));
            self.swing(0);
        }
        // One at a press; the button held, all that is in the hand.
        self.drop_ticks = if c.drop { self.drop_ticks + 1 } else { 0 };
        let all = self.drop_ticks == 10;
        if (c.drop_pressed || all) && walking && mode != SPECTATOR {
            // LocalPlayer.drop: it is gone at once, for the server takes that for granted.
            self.hand_action(if all { action::DROP_ALL } else { action::DROP_ITEM });
            if self.screens.drop_held(self.slot as usize, all) {
                self.swing(0);
            }
        }
        if c.swap_pressed && walking && mode != SPECTATOR {
            self.hand_action(action::SWAP_HANDS);
            self.screens.swap_hands(self.slot as usize);
        }
        if c.pick_pressed && walking && mode == SPECTATOR {
            // Its own key, on the same button as picking: the spectator's menu.
            let o = &mut self.overlay;
            if let crate::spectate::Chosen::Teleport(uuid) = o.spectate.press(&o.players, &o.teams) {
                self.send(play::Serverbound::TeleportToEntity(play::TeleportToEntity { uuid }));
            }
        } else if c.pick_pressed
            && walking
            && let Some(id) = self.entity_target
        {
            self.send(play::Serverbound::PickItemFromEntity(play::PickItemFromEntity { id, include_data: false }));
        } else if c.pick_pressed
            && walking
            && let Some(hit) = self.target
        {
            self.send(play::Serverbound::PickItemFromBlock(play::PickItemFromBlock { pos: hit.pos, include_data: false }));
        }
        self.break_blocks(c.attack && free && spear.is_none(), world, blocks, models, particles, in_water, player_on_ground);
        self.use_items(c.use_item && walking && !busy, world, blocks, models, particles, c.sneak, entities, types);
        particles.look_around(eye, world, &mut self.cues);
        self.screens.tick();
        self.send(play::Serverbound::ClientTickEnd(Empty));
        if let Ok(mut around) = entities.lock()
            && let Some(p) = &self.player
            && let Some(kind) = types.iter().position(|t| t.category == 3)
        {
            let shown = |i: usize| self.screens.slot(i).map(|s| crate::look::of(s));
            let worn = [shown(HOTBAR + self.slot as usize), shown(OFF_HAND), shown(8), shown(7), shown(6), shown(5), None, None];
            let pose = if self.overlay.bed.is_some() { 2 } else if p.gliding { 1 } else if p.spin > 0 { 4 } else if p.swimming || p.height < 1.0 { 3 } else if p.sneaking { 5 } else { 0 };
            around.own(entities::Own {
                id: self.entity_id,
                kind: kind as i32,
                uuid: self.me.1,
                from: p.previous,
                to: p.pos,
                yaw: p.yaw,
                pitch: p.pitch,
                sneaking: p.sneaking,
                on_ground: p.on_ground,
                pose,
                bed: self.overlay.bed,
                worn,
                using: self.using.map(|_| self.using_hand),
                seat: self.riding,
            });
            if let Some(s) = self.hand.struck_now() {
                around.struck(self.entity_id, (s.off, s.stab, s.takes));
            }
            // ClientPacketListener.handleTakeItemEntity.
            for t in around.taken.iter_mut().filter(|t| !t.heard) {
                t.heard = true;
                let r = self.random.float() - self.random.float();
                let (name, volume, pitch) = if t.orb { ("entity.experience_orb.pickup", 0.1, r * 0.35 + 0.9) } else { ("entity.item.pickup", 0.2, r * 1.4 + 2.0) };
                self.cues.push(Cue { what: What::Named(name.into()), at: Some(t.place()), volume, pitch, source: if t.orb { 8 } else { 7 } });
            }
        }

        c.used();
    }

    /// Where the view is from and which way it looks: from the eye, from outside, or from a bed.
    pub fn camera(&self, t: f64, world: &World, blocks: &Blocks) -> Option<([f32; 3], f32, f32)> {
        let p = self.player.as_ref()?;
        let eye = p.eye(t);
        if let Some(b) = self.overlay.bed {
            let way = match blocks.get(world.state(b[0], b[1], b[2]).unwrap_or(0)).odd {
                Odd::Bed(way) | Odd::Straw(way) => way,
                _ => 0,
            };
            // Camera.setup: lying down, looking to the foot.
            let at = [p.pos[0], p.pos[1] + 0.2 + 0.3, p.pos[2]];
            return Some((at.map(|v| v as f32), f32::from(way) * core::f32::consts::FRAC_PI_2, 0.0));
        }
        let (mut yaw, mut pitch) = (self.yaw, self.pitch);
        if self.perspective == 0 {
            return Some((eye.map(|v| v as f32), yaw, pitch));
        }
        if self.perspective == 2 {
            (yaw, pitch) = (yaw + core::f32::consts::PI, -pitch);
        }
        let (sy, cy, sp, cp) = (f64::from(yaw).sin(), f64::from(yaw).cos(), f64::from(pitch).sin(), f64::from(pitch).cos());
        let back = [-sy * cp, -sp, cy * cp];
        let far = player::room(eye, back, 4.0, world, blocks);
        Some((std::array::from_fn(|i| (eye[i] + back[i] * far) as f32), yaw, pitch))
    }

    /// Whether the player looks through a spyglass.
    pub fn scoping(&self) -> bool {
        self.perspective == 0 && self.using.is_some() && self.in_hand(self.using_hand).is_some_and(|i| i.key == "spyglass")
    }

    /// Whether the player wears a carved pumpkin.
    pub fn in_pumpkin(&self) -> bool {
        self.screens.slot(5).and_then(|s| self.uses.get(s.item as usize)).is_some_and(|i| i.key == "carved_pumpkin")
    }

    /// Whether the player's own body is seen.
    pub fn outside(&self) -> bool {
        self.perspective != 0 && self.overlay.bed.is_none()
    }

    /// The nearest entity on the crosshair within reach (3 blocks, 5 in creative) and in front of
    /// the block aimed at.
    fn aimed_entity(&self, eye: [f64; 3], entities: &Entities, types: &[EntityType]) -> Option<(i32, [f64; 3])> {
        let dir = self.look_vector();
        let reach = self.reach[1];
        let block = self.target.map_or(reach, |h| {
            (0..3).map(|i| (f64::from(h.pos[i]) + f64::from(h.cursor[i]) - eye[i]).powi(2)).sum::<f64>().sqrt()
        });
        let around = entities.lock().ok()?;
        around
            .map
            .iter()
            .filter(|(id, _)| **id != self.entity_id)
            .filter_map(|(&id, e)| {
                let ty = types.get(e.kind as usize)?;
                // Nor what the player sits on.
                if !aim::solid(ty, e) || self.riding == Some(id) {
                    return None;
                }
                let [w, h] = e.size(ty).map(f64::from);
                let (w, p) = (w / 2.0, e.at());
                let (lo, hi) = ([p[0] - w, p[1], p[2] - w], [p[0] + w, p[1] + h, p[2] + w]);
                Some((player::enter(eye, dir, lo, hi)?, id, p))
            })
            .filter(|(t, ..)| *t < block.min(reach))
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(t, id, p)| (id, std::array::from_fn(|i| eye[i] + dir[i] * t - p[i])))
    }

    fn action(&mut self, action: i32, hit: &Hit) {
        self.sequence += 1;
        self.send(play::Serverbound::PlayerAction(play::PlayerAction { action, pos: hit.pos, direction: hit.face, sequence: self.sequence }));
    }

    /// Another line for the sign; the last sends them all.
    pub fn write_sign(&mut self, line: Option<String>) {
        let Some((_, _, lines)) = &mut self.sign else { return };
        match line {
            Some(l) => lines.push(l),
            None => lines.resize(4, String::new()),
        }
        if lines.len() >= 4 {
            let (pos, front, lines) = self.sign.take().unwrap();
            let lines: [String; 4] = lines.try_into().unwrap();
            self.send(play::Serverbound::SignUpdate(play::SignUpdate { pos, lines, front }));
        }
    }

    fn lectern(&self, container: i32) -> bool {
        self.book.as_ref().is_some_and(|b| b.is(container))
    }

    /// Something a book's reader (or another screen's) asks the server for.
    pub fn says(&mut self, p: play::Serverbound) {
        self.send(p);
    }

    pub fn rename(&mut self, name: String) {
        if let Some(p) = self.screens.rename(name) {
            self.send(p);
        }
    }

    /// One that is about the item in hand, not a block.
    fn hand_action(&self, action: i32) {
        self.send(play::Serverbound::PlayerAction(play::PlayerAction { action, pos: [0; 3], direction: 0, sequence: 0 }));
    }

    /// MultiPlayerGameMode.continueDestroyBlock: START, progress each tick, STOP when broken
    /// (ABORT when let go or the target changes). Creative breaks at once, every 5 ticks.
    #[allow(clippy::too_many_arguments)]
    fn break_blocks(&mut self, holding: bool, world: &World, blocks: &Blocks, models: &Models, particles: &mut Particles, in_water: bool, on_ground: bool) {
        if self.destroy_delay > 0 {
            self.destroy_delay -= 1;
        }
        let target = self.target;
        if !holding || target.is_none() {
            if let Some((hit, _)) = self.breaking.take() {
                self.action(action::ABORT_DESTROY, &hit);
            }
            return;
        }
        let hit = target.unwrap();
        if let Some((current, _)) = self.breaking
            && current.pos != hit.pos
        {
            self.action(action::ABORT_DESTROY, &current);
            self.breaking = None;
        }
        if self.destroy_delay > 0 {
            return;
        }
        let state = world.state(hit.pos[0], hit.pos[1], hit.pos[2]).unwrap_or(0);
        if self.game_mode == CREATIVE {
            self.action(action::START_DESTROY, &hit);
            self.broken(&hit, state, blocks, models, particles);
            self.destroy_delay = 5;
            return;
        }
        let p = blocks.get(state);
        // A crumb a tick, and a knock every fourth.
        particles.hit(hit.pos, hit.face, state, models, blocks);
        if self.dig_ticks % 4 == 0
            && let Some(s) = blocks.sounds.get(p.sound as usize)
        {
            self.cue(s.hit, Some(middle(hit.pos)), (s.volume + 1.0) / 8.0, s.pitch * 0.5);
        }
        self.dig_ticks += 1;
        // BlockBehaviour.getDestroyProgress: the tool's speed over hardness, over 30 with the right
        // tool (or none needed) or 100, a fifth in the air or under water.
        let (mut speed, right) = self.held_item().map_or((1.0, false), |i| i.mining(p.lists));
        // Player.getDestroySpeed: efficiency counts only with the right tool; haste and fatigue always.
        if speed > 1.0 {
            speed += self.efficiency;
        }
        if let Some(h) = self.overlay.has(effect::HASTE) {
            speed *= 1.0 + (h + 1) as f32 * 0.2;
        }
        if let Some(f) = self.overlay.has(effect::FATIGUE) {
            speed *= [0.3, 0.09, 0.0027, 0.00081][f.clamp(0, 3) as usize];
        }
        speed *= self.break_speed;
        let mut delta = if p.hardness < 0.0 { 0.0 } else { speed / p.hardness.max(1.0e-6) / if p.requires_tool && !right { 100.0 } else { 30.0 } };
        if !on_ground {
            delta /= 5.0;
        }
        if in_water {
            delta *= self.under_water;
        }
        match self.breaking {
            None => {
                self.action(action::START_DESTROY, &hit);
                if delta >= 1.0 {
                    // Instant: the server breaks it on START.
                    self.broken(&hit, state, blocks, models, particles);
                    self.destroy_delay = 5;
                } else {
                    self.breaking = Some((hit, delta));
                }
            }
            Some((h, progress)) => {
                let progress = progress + delta;
                if progress >= 1.0 {
                    self.action(action::STOP_DESTROY, &h);
                    self.broken(&h, state, blocks, models, particles);
                    self.breaking = None;
                    self.destroy_delay = 5;
                } else {
                    self.breaking = Some((h, progress));
                }
            }
        }
    }

    /// The player broke a block: it is gone at once, in a cloud of crumbs (MultiPlayerGameMode.destroyBlock
    /// predicts the same); the server's word follows.
    fn broken(&mut self, hit: &Hit, state: u16, blocks: &Blocks, models: &Models, particles: &mut Particles) {
        particles.destroy(hit.pos, state, models, blocks);
        if let Some(s) = blocks.sounds.get(blocks.get(state).sound as usize) {
            self.cue(s.breaking, Some(middle(hit.pos)), (s.volume + 1.0) / 2.0, s.pitch * 0.8);
        }
        if !models.look(state).fluid.is_some() {
            self.changes.push((hit.pos, 0));
        }
        self.dig_ticks = 0;
    }

    /// Something to be heard, by its number.
    pub fn cue(&mut self, event: u16, at: Option<[f64; 3]>, volume: f32, pitch: f32) {
        if event != 0xFFFF {
            self.cues.push(Cue { what: What::Number(event), at, volume, pitch, source: 4 });
        }
    }

    pub fn cue_named(&mut self, name: &'static str, at: Option<[f64; 3]>, volume: f32, pitch: f32) {
        let source = match name.split('.').next() {
            Some("ui") => 10,
            Some("entity") => 7,
            _ => 4,
        };
        self.cues.push(Cue { what: What::Named(name.into()), at, volume, pitch, source });
    }

    /// Steps, landings and splashes, with what they throw up (Entity.move and its kin).
    #[allow(clippy::too_many_arguments)]
    fn footsteps(&mut self, pos: [f64; 3], moved: f64, dropped: f64, on_ground: bool, flying: bool, sprinting: bool, world: &World, blocks: &Blocks, models: &Models, particles: &mut Particles) {
        let under = [pos[0].floor() as i32, (pos[1] - 0.2).floor() as i32, pos[2].floor() as i32];
        let state = world.state(under[0], under[1], under[2]).unwrap_or(0);
        let sound = blocks.sounds.get(blocks.get(state).sound as usize).copied();
        let wet = self.player.as_ref().is_some_and(|p| p.in_water);
        let sneaking = self.player.as_ref().is_some_and(|p| p.sneaking);
        if wet && !self.was_in_water {
            let pitch = 1.0 + (self.random.float() - self.random.float()) * 0.4;
            self.cue_named("entity.player.splash", None, (self.fallen as f32 * 0.2).clamp(0.1, 0.8), pitch);
            let (bubble, splash) = (particles.kind("bubble"), particles.kind("splash"));
            for i in 0..24 {
                let r = &mut particles.random;
                let at = [pos[0] + f64::from(r.float() - 0.5) * 0.8, pos[1].floor() + 1.0, pos[2] + f64::from(r.float() - 0.5) * 0.8];
                particles.spawn(if i % 2 == 0 { bubble } else { splash }, at, [0.0; 3], None);
            }
        }
        self.was_in_water = wet;
        if on_ground {
            if self.fallen > 3.0 {
                let name = if self.fallen > 7.0 { "entity.player.big_fall" } else { "entity.player.small_fall" };
                self.cue_named(name, None, 1.0, 1.0);
            }
            if self.fallen > 1.0
                && let Some(s) = sound
            {
                self.cue(s.fall, None, s.volume * 0.5, s.pitch * 0.75);
                for _ in 0..(self.fallen * 4.0).min(40.0) as usize {
                    let r = &mut particles.random;
                    let v = [f64::from(r.float() - 0.5) * 0.3, 0.1, f64::from(r.float() - 0.5) * 0.3];
                    particles.underfoot([pos[0] + v[0], pos[1] + 0.05, pos[2] + v[2]], v, state, models);
                }
            }
            self.fallen = 0.0;
        } else if dropped > 0.0 && !flying && !wet {
            self.fallen += dropped;
        } else if flying || wet {
            self.fallen = 0.0;
        }
        self.walked += moved as f32 * 0.6;
        // Entity.waterSwimSound.
        if wet && !on_ground && self.walked > self.next_step {
            self.next_step = self.walked.floor() + 1.0;
            let v = self.player.as_ref().map_or([0.0; 3], |p| p.vel);
            let volume = ((v[0] * v[0] * 0.2 + v[1] * v[1] + v[2] * v[2] * 0.2).sqrt() as f32 * 0.35).min(1.0);
            let pitch = 1.0 + (self.random.float() - self.random.float()) * 0.4;
            self.cue_named("entity.player.swim", None, volume, pitch);
        }
        let under = self.player.as_ref().is_some_and(|p| p.eye_wet);
        if under != self.was_under {
            self.was_under = under;
            self.cues.push(Cue { what: What::Named(if under { "ambient.underwater.enter" } else { "ambient.underwater.exit" }.into()), at: None, volume: 1.0, pitch: 1.0, source: 8 });
        }
        if self.walked > self.next_step && on_ground && state != 0 {
            self.next_step = self.walked.floor() + 1.0;
            if !sneaking && let Some(s) = sound {
                self.cue(s.step, None, s.volume * 0.15, s.pitch);
            }
        }
        if sprinting && on_ground && state != 0 && !wet {
            let r = &mut particles.random;
            let at = [pos[0] + f64::from(r.float() - 0.5) * 0.6, pos[1] + 0.1, pos[2] + f64::from(r.float() - 0.5) * 0.6];
            let v = self.player.as_ref().map_or([0.0; 3], |p| p.vel);
            particles.underfoot(at, [v[0] * -4.0, 1.5, v[2] * -4.0], state, models);
        }
    }

    /// How a hand's item is being used (0 the right, 1 the left).
    pub fn use_pose(&self, hand: i32) -> Using {
        let idle = if self.player.as_ref().is_some_and(|p| p.spin > 0) { Using::Spin } else { Using::No };
        let Some(left) = self.using.filter(|_| hand == self.using_hand) else { return idle };
        let Some(item) = self.in_hand(hand) else { return Using::No };
        if item.ticks > 0 {
            return Using::Eat(left.saturating_sub(4) as f32, f32::from(item.ticks));
        }
        let t = self.use_ticks as f32;
        match item.key.as_str() {
            "bow" => Using::Bow(t),
            // BrushItem.USE_DURATION is 200; the tick of use that begins is already counted in Java.
            "brush" => Using::Brush((199.0 - t).max(0.0)),
            k if k.ends_with("_spear") => Using::Lance(t),
            "trident" => Using::Spear(t),
            "crossbow" => Using::Crossbow(t * 25.0 / self.loading(hand)),
            k if k == "bundle" || k.ends_with("_bundle") => idle,
            _ => Using::Other,
        }
    }

    /// CrossbowItem.getChargeDuration.
    fn loading(&self, hand: i32) -> f32 {
        (25.0 - self.enchanted(hand, "minecraft:quick_charge") as f32 * 5.0).max(1.0)
    }

    /// The level of an enchantment on what a hand holds; 0 without it.
    fn enchanted(&self, hand: i32, name: &str) -> i32 {
        let s = self.screens.slot(if hand == 0 { HOTBAR + self.slot as usize } else { OFF_HAND });
        let Some(Component::Enchantments(list)) = s.and_then(|s| s.component(component::ENCHANTMENTS)) else { return 0 };
        list.iter().find(|e| self.enchantments.get(e.0 as usize).is_some_and(|n| n == name)).map_or(0, |e| e.1)
    }

    /// Entity.isInWaterOrRain.
    fn wet(&self) -> bool {
        self.rained_on || self.player.as_ref().is_some_and(|p| p.in_water)
    }

    /// What a hand shows, as far as how it is held goes.
    pub fn held(&self, hand: i32) -> Held {
        let slot = if hand == 0 { HOTBAR + self.slot as usize } else { OFF_HAND };
        let Some(s) = self.screens.slot(slot) else { return Held::default() };
        Held { spear: self.in_slot(slot).and_then(|i| Kinetic::of(&format!("minecraft:{}", i.key))), loaded: crate::look::get(crate::look::of(s)).is_some_and(|l| l.charged > 0) }
    }

    /// LivingEntity.getModifiedSwingDuration: haste and fatigue count.
    fn swing_time(&self, takes: i32) -> i32 {
        let has = |e| self.overlay.has(e);
        match has(effect::HASTE).max(has(effect::CONDUIT_POWER)) {
            Some(h) => takes - 1 - h,
            None => takes + has(effect::FATIGUE).map_or(0, |f| (1 + f) * 2),
        }
    }

    /// A hand moves with what it does.
    fn swing(&mut self, hand: i32) {
        self.hand.swing(Swing { off: hand == 1, stab: false, takes: self.swing_time(6) });
    }

    /// The map a hand shows.
    pub fn map_in(&self, hand: i32) -> Option<i32> {
        let (slot, shown) = if hand == 0 { (HOTBAR + self.slot as usize, self.hand.shown) } else { (OFF_HAND, self.hand.shown_off) };
        self.screens.slot(slot).filter(|s| Some(s.item) == shown).and_then(entities::map_of)
    }

    /// What a hand shows: its item, or how that looks in use.
    pub fn shown(&self, hand: i32) -> Option<i32> {
        let id = if hand == 0 { self.hand.shown } else { self.hand.shown_off }?;
        let slot = if hand == 0 { HOTBAR + self.slot as usize } else { OFF_HAND };
        let looks = self.screens.slot(slot).filter(|s| s.item == id).map_or(id, |s| crate::look::of(s));
        if self.fishing && self.uses.get(id as usize).is_some_and(|u| u.key == "fishing_rod") {
            return self.uses.iter().rposition(|i| i.key == "fishing_rod_cast").map(|i| i as i32 | looks & things::GLINT);
        }
        let ticks = if self.using.is_some() && hand == self.using_hand { self.use_ticks.max(1) as f32 } else { 0.0 };
        Some(crate::mobs::in_use(&self.uses, looks, if matches!(self.use_pose(hand), Using::Crossbow(_)) { ticks * 25.0 / self.loading(hand) } else { ticks }))
    }

    /// How wide the view is now, against the setting.
    pub fn zoom(&self, t: f32) -> f32 {
        self.wide[0] + (self.wide[1] - self.wide[0]) * t
    }

    /// Cracks on the blocks being broken (LevelRenderer's crumbling), a hair over their sides.
    pub fn draw_cracks(&self, world: &World, models: &Models, draw: &mut Draw) {
        let own = self.breaking.as_ref().map(|(h, p)| (h.pos, (*p * 10.0) as u8));
        draw.phase(Phase::World);
        for (pos, stage) in own.into_iter().chain(self.cracks.values().copied()) {
            let Some(state) = world.state(pos[0], pos[1], pos[2]).filter(|_| stage < 10) else { continue };
            let look = models.look(state);
            let layer = models.cracks[stage as usize];
            let pick = |n: u32| Random::new(place_seed(pos[0], pos[1], pos[2])).below(n as i32) as u32;
            for q in models.quads(&look, pick) {
                let p = q.pos.map(|p| std::array::from_fn::<f32, 3, _>(|i| ((f32::from(p[i]) / 128.0 - 1.0 - 0.5) * 1.004 + 0.5) + pos[i] as f32));
                // The cracks lie on each side whole, however its own texture does.
                let flat = |i: usize| {
                    let l = q.pos[i].map(|v| f32::from(v) / 8.0 - 16.0);
                    match q.dir {
                        0 | 1 => (l[0], l[2]),
                        2 | 3 => (l[2], 16.0 - l[1]),
                        _ => (l[0], 16.0 - l[1]),
                    }
                };
                draw.quad(Img::Blocks, Mode::Crack, std::array::from_fn(|i| Vertex::block(p[i], flat(i).0.clamp(0.0, 16.0), flat(i).1.clamp(0.0, 16.0), layer, [255; 4])));
            }
        }
    }

    /// What the eye is in.
    pub fn eye_in(&self, eye: [f32; 3], world: &World, models: &Models, blocks: &Blocks) -> crate::sky::EyeIn {
        let c = eye.map(|v| v.floor() as i32);
        if world.state(c[0], c[1], c[2]).is_some_and(|s| blocks.get(s).odd == crate::pack::Odd::Snow) {
            return crate::sky::EyeIn::Snow;
        }
        let fluid = |y: i32| world.state(c[0], y, c[2]).map_or(Fluid(0), |s| models.look(s).fluid);
        let (f, above) = (fluid(c[1]), fluid(c[1] + 1));
        let top = if above.is_some() && above.same(f) { 1.0 } else { f.height() };
        match () {
            _ if !f.is_some() || eye[1] - c[1] as f32 > top => crate::sky::EyeIn::Air,
            _ if f.is_water() => crate::sky::EyeIn::Water,
            _ => crate::sky::EyeIn::Lava,
        }
    }

    /// Whether a click with a hand ends at somebody, and then whether the hand swings.
    fn answers(&self, id: i32, hand: i32, sneaking: bool, entities: &Entities, types: &[EntityType]) -> Option<bool> {
        let around = entities.lock().ok()?;
        let e = around.map.get(&id)?;
        let stack = self.screens.slot(if hand == 0 { HOTBAR + self.slot as usize } else { OFF_HAND });
        let with = aim::With {
            item: self.in_hand(hand).map_or("", |i| i.key.as_str()),
            number: stack.map_or(0, |s| s.item),
            named: stack.is_some_and(|s| s.component(component::CUSTOM_NAME).is_some()),
            sneaking,
            taken: around.map.values().any(|o| o.seat().is_some_and(|s| s.on == id)),
        };
        aim::answers(e, types.get(e.kind as usize)?, &with)
    }

    /// What the item in hand does.
    fn held_item(&self) -> Option<&Item> {
        self.in_hand(0)
    }

    fn in_hand(&self, hand: i32) -> Option<&Item> {
        self.in_slot(if hand == 0 { HOTBAR + self.slot as usize } else { OFF_HAND })
    }

    fn in_slot(&self, slot: usize) -> Option<&Item> {
        self.uses.get(self.screens.slot(slot)?.item as usize)
    }

    /// Minecraft.startUseItem: on the entity or block aimed at, else (or if that does nothing) the
    /// item itself; every 4 ticks while held. Eating and drawing a bow go on until done or let go.
    #[allow(clippy::too_many_arguments)]
    fn use_items(&mut self, holding: bool, world: &World, blocks: &Blocks, models: &Models, particles: &mut Particles, sneaking: bool, entities: &Entities, types: &[EntityType]) {
        if !holding {
            self.use_delay = 0;
            if self.using.take().is_some() {
                self.hand_action(action::RELEASE_USE);
                let pull = self.enchanted(self.using_hand, "minecraft:riptide");
                if pull > 0
                    && self.use_ticks >= 10
                    && self.in_hand(self.using_hand).is_some_and(|i| i.key == "trident")
                    && self.wet()
                    && self.riding.is_none()
                    && let Some(p) = &mut self.player
                {
                    p.riptide(0.75 + 0.75 * f64::from(pull), world, blocks);
                }
                if self.in_hand(self.using_hand).is_some_and(|i| i.key == "spyglass") {
                    self.cue_named("item.spyglass.stop_using", None, 1.0, 1.0);
                }
            }
            return;
        }
        self.use_ticks += 1;
        if let Some(left) = &mut self.using {
            *left = left.saturating_sub(u32::from(*left != u32::MAX));
            if *left > 0 {
                // Consumable.shouldEmitParticlesAndSounds.
                let (left, item) = (*left, self.in_hand(self.using_hand).cloned());
                if let Some(i) = item.filter(|i| i.ticks > 0 && left > 4) {
                    let (all, left) = (u32::from(i.ticks), left - 4);
                    if left % 4 == 0 && all.saturating_sub(left) as f32 > all as f32 * 0.21875 {
                        self.bite(&i, 5, particles);
                    }
                }
                return;
            }
            self.using = None;
        }
        if self.use_delay > 0 {
            self.use_delay -= 1;
            return;
        }
        self.use_delay = 4;
        if self.game_mode == SPECTATOR {
            // MultiPlayerGameMode.interact and performUseItemOn: the server opens what has a screen.
            if let Some((id, at)) = self.entity_target.zip(self.entity_at) {
                self.send(play::Serverbound::Interact(play::Interact { id, hand: 0, location: at, secondary: sneaking }));
            } else if let Some(hit) = self.target {
                self.sequence += 1;
                let sequence = self.sequence;
                self.send(play::Serverbound::UseItemOn(play::UseItemOn { hand: 0, pos: hit.pos, face: i32::from(hit.face), cursor: hit.cursor, inside: false, world_border: false, sequence }));
            }
            return;
        }
        // The right hand's, unless only the left's can be used.
        let hand = i32::from(!self.in_hand(0).is_some_and(usable) && self.in_hand(1).is_some_and(usable));
        if let Some((id, at)) = self.entity_target.zip(self.entity_at) {
            for h in 0..=hand {
                self.send(play::Serverbound::Interact(play::Interact { id, hand: h, location: at, secondary: sneaking }));
                if let Some(swings) = self.answers(id, h, sneaking, entities, types) {
                    if swings {
                        self.swing(h);
                    }
                    return;
                }
            }
        }
        let item = self.in_hand(hand).cloned();
        if let Some(hit) = self.target {
            self.sequence += 1;
            self.send(play::Serverbound::UseItemOn(play::UseItemOn {
                hand,
                pos: hit.pos,
                face: i32::from(hit.face),
                cursor: hit.cursor,
                inside: false,
                world_border: false,
                sequence: self.sequence,
            }));
            let answers = world.state(hit.pos[0], hit.pos[1], hit.pos[2]).is_some_and(|s| blocks.get(s).answers);
            // Sneaking passes a block by only with something in a hand.
            let answers = answers && !(sneaking && (self.in_hand(0).is_some() || self.in_hand(1).is_some()));
            let turned = answers && self.turn(&hit, 0, world, blocks);
            if item.as_ref().is_none_or(|i| i.places) || answers || turned {
                self.swing(if answers { 0 } else { hand });
                // A block put down is there at once and sounds like itself, and the hand dips.
                if !answers
                    && let Some(i) = item.filter(|i| i.places)
                {
                    self.placed(&i, &hit, world, blocks);
                    self.hand.used(hand);
                }
                return;
            }
        }
        let Some(item) = item else { return };
        let slot = if hand == 0 { HOTBAR + self.slot as usize } else { OFF_HAND };
        if self.screens.slot(slot).is_some_and(|s| self.waits(s) > 0.0) {
            return;
        }
        // Player.canEat; and a bow needs an arrow.
        let free = self.game_mode == CREATIVE;
        let loaded = self.screens.slot(slot).is_some_and(|s| matches!(s.component(component::CHARGED_PROJECTILES), Some(Component::Stacks(p)) if !p.is_empty()));
        let shoots = item.key == "bow" || item.key == "crossbow" && !loaded;
        let arrows = || (0..46).filter_map(|i| self.in_slot(i)).any(|i| i.key.ends_with("arrow")) || item.key == "crossbow" && self.in_hand(1).is_some_and(|i| i.key == "firework_rocket");
        if !free && (item.food && self.overlay.food >= 20 || shoots && !arrows()) {
            return;
        }
        // TridentItem.use: one about to break isn't thrown, nor does a riptide pull in the dry.
        let worn_out = self.screens.slot(slot).is_some_and(|s| s.damage() >= i32::from(item.lasts) - 1);
        if item.key == "trident" && (worn_out || self.enchanted(hand, "minecraft:riptide") > 0 && !self.wet()) {
            return;
        }
        self.sequence += 1;
        let (yaw, pitch) = self.sent_rot;
        self.send(play::Serverbound::UseItem(play::UseItem { hand, sequence: self.sequence, yaw, pitch }));
        if item.held && !loaded {
            self.hand.used(hand);
            // A little longer than the server takes, so it has finished.
            self.use_ticks = 0;
            self.using_hand = hand;
            // BundleItem.getUseDuration: two hundred ticks to empty it.
            let bundle = item.key == "bundle" || item.key.ends_with("_bundle");
            self.using = Some(if item.ticks > 0 { u32::from(item.ticks) + 4 } else if bundle { 204 } else { u32::MAX });
            if bundle {
                // BundleItem.use answers SUCCESS: the arm swings.
                self.swing(hand);
            }
            if item.key == "spyglass" {
                self.cue_named("item.spyglass.use", None, 1.0, 1.0);
            }
            if let Some(k) = self.held(hand).spear {
                self.cue_named(k.sound.trim_start_matches("minecraft:"), None, 1.0, 1.0);
            }
        } else if item.key.ends_with("_book") && item.key != "enchanted_book" && item.key != "knowledge_book" {
            self.swing(hand);
            self.hand.used(hand);
            // One that is written is opened by the server.
            if item.key == "writable_book" {
                let at = if hand == 0 { i32::from(self.slot) } else { 40 };
                self.book = self.screens.slot(slot).map(|s| Book::write(s, at));
                self.stop_playing();
            }
        } else if self.does(&item.key, hand, sneaking, world, blocks, models) {
            self.swing(hand);
            self.hand.used(hand);
        }
    }

    /// FirstPersonHandsAndItemsRenderer.evaluateWhichHandsToRender: a bow or crossbow keeps the other hand down.
    pub fn hands_shown(&self) -> [bool; 2] {
        let bowlike = |h: i32| self.in_hand(h).is_some_and(|i| i.key == "bow" || i.key == "crossbow");
        let charged = [0, 1].map(|h| self.in_hand(h).is_some_and(|i| i.key == "crossbow") && self.held(h).loaded);
        let using = self.using.map(|_| (self.using_hand, bowlike(self.using_hand)));
        crate::hand::hands_shown(bowlike(0) || bowlike(1), using, charged)
    }

    /// Shows a block where it will be, if there is room (BlockItem.place); the server says if not.
    fn placed(&mut self, item: &Item, hit: &Hit, world: &World, blocks: &Blocks) {
        const OUT: [[i32; 3]; 6] = [[0, -1, 0], [0, 1, 0], [0, 0, -1], [0, 0, 1], [-1, 0, 0], [1, 0, 0]];
        let free = |p: [i32; 3]| world.state(p[0], p[1], p[2]).is_some_and(|s| s == 0 || blocks.get(s).replaceable);
        let out = OUT[hit.face as usize % 6];
        let at = if free(hit.pos) { hit.pos } else { std::array::from_fn(|k| hit.pos[k] + out[k]) };
        if !free(at) {
            return;
        }
        if item.state != 0 && !(!blocks.collision(item.state).is_empty() && self.player.as_ref().is_some_and(|p| p.touches(at))) {
            self.changes.push((at, item.state));
        }
        if let Some(s) = blocks.sounds.get(item.sound as usize).copied() {
            self.cue(s.place, Some(middle(at)), (s.volume + 1.0) / 2.0, s.pitch * 0.8);
        }
    }

    /// The outline of the aimed-at block.
    pub fn shapes(&self, world: &World, blocks: &Blocks) -> Shapes {
        let mut s = Shapes::default();
        if let Some(hit) = self.target
            && let Some(state) = world.state(hit.pos[0], hit.pos[1], hit.pos[2])
        {
            let p = hit.pos.map(f64::from);
            for b in blocks.outline(state, hit.pos) {
                s.box_outline([p[0] + b[0], p[1] + b[1], p[2] + b[2]], [p[0] + b[3], p[1] + b[4], p[2] + b[5]], [0, 0, 0, 160]);
            }
        }
        s
    }

    /// Takes a packet the game handles itself: slots and screens, health, effects, chat, what is heard
    /// and seen.
    pub fn packet(&mut self, p: play::Clientbound, entities: &Entities, blocks: &Blocks, models: &Models, particles: &mut Particles) {
        use play::Clientbound as P;
        let words = self.words.clone();
        let Some(p) = self.overlay.packet(p, self.entity_id, &words).and_then(|p| self.border.packet(p)) else { return };
        match p {
            P::PlayerCombatKill(p) => {
                self.died = Some(crate::text::rich(&p.message, &words));
                (self.dead, self.died_at) = (true, self.now);
                self.stop_playing();
                self.screens.close();
            }
            // A hit or an explosion throws the player.
            P::SetEntityMotion(p) => {
                if p.id == self.entity_id
                    && let Some(player) = &mut self.player
                {
                    player.vel = p.velocity;
                }
            }
            P::SetCamera(p) => self.watching = (p.camera_id != self.entity_id).then_some(p.camera_id),
            P::PlayerRotation(p) => {
                let (yaw, pitch) = (p.yaw.to_radians(), -p.pitch.to_radians());
                self.yaw = if p.relative_yaw { self.yaw + yaw } else { yaw + core::f32::consts::PI };
                self.pitch = (if p.relative_pitch { self.pitch + pitch } else { pitch }).clamp(-1.55, 1.55);
            }
            // ClientPacketListener.handleLookAt.
            P::PlayerLookAt(p) => {
                let Some(player) = &self.player else { return };
                let from = if p.from == 0 { player.pos } else { player.eye(1.0) };
                let mut to = p.target;
                if let Some(e) = &p.entity
                    && let Ok(around) = entities.lock()
                    && let Some(there) = around.map.get(&e.id)
                {
                    to = there.at();
                    to[1] += if e.anchor == 1 { around.types.get(there.kind as usize).map_or(0.0, |t| f64::from(t.height) * 0.85) } else { 0.0 };
                }
                let d: [f64; 3] = std::array::from_fn(|i| to[i] - from[i]);
                self.yaw = d[0].atan2(-d[2]) as f32;
                self.pitch = d[1].atan2(d[0].hypot(d[2])) as f32;
            }
            P::CustomChatCompletions(p) => self.suggest.complete(p.action, p.entries),
            P::HurtAnimation(p) if p.id == self.entity_id => self.hand.hurt(p.yaw),
            P::UpdateAttributes(p) if p.id == self.entity_id => {
                for a in &p.values {
                    match a.attribute {
                        // Sprinting is added here, when it starts.
                        26 => self.body.walk_speed = attribute(a, &["minecraft:sprinting"]) as f32,
                        18 => self.body.gifts.gravity = attribute(a, &[]),
                        19 => self.body.gifts.jump = attribute(a, &[]),
                        25 => self.body.gifts.on_ground = attribute(a, &[]),
                        31 => self.body.gifts.sneak_speed = attribute(a, &[]) as f32,
                        33 => self.body.step = f64::from(attribute(a, &[]) as f32),
                        37 => self.body.gifts.in_water = attribute(a, &[]),
                        7 => self.break_speed = attribute(a, &[]) as f32,
                        8 => self.reach[0] = attribute(a, &[]),
                        13 => self.reach[1] = attribute(a, &[]),
                        34 => self.under_water = attribute(a, &[]) as f32,
                        24 => self.efficiency = attribute(a, &[]) as f32,
                        _ => {}
                    }
                }
            }
            P::UpdateAttributes(p) => {
                let s = self.speeds.entry(p.id).or_insert(MOUNT);
                for a in &p.values {
                    match a.attribute {
                        26 => s[0] = attribute(a, &[]),
                        15 => s[1] = attribute(a, &[]),
                        19 => s[2] = attribute(a, &[]),
                        _ => {}
                    }
                }
            }
            P::UpdateAdvancements(p) => self.advancements.update(p),
            P::AwardStats(p) => self.stats.update(p.stats),
            P::RecipeBookAdd(p) => {
                self.advancements.learned(advance::recipes(&p));
                self.screens.packet(P::RecipeBookAdd(p), &words);
            }
            P::MapItemData(p) => self.maps.borrow_mut().take(p, &words),
            P::OpenBook(p) => {
                let i = if p.hand == 0 { HOTBAR + self.slot as usize } else { OFF_HAND };
                self.book = self.screens.slot(i).and_then(Book::read);
                self.stop_playing();
            }
            P::OpenScreen(p) if p.menu == LECTERN => {
                self.book = Some(Book::lectern(p.container, self.game_mode != ADVENTURE && self.game_mode != SPECTATOR));
                self.stop_playing();
            }
            P::ContainerSetContent(p) if self.lectern(p.container) => self.book.as_mut().unwrap().put(p.items.first().and_then(Option::as_ref)),
            P::ContainerSetSlot(p) if self.lectern(p.container) => {
                if p.slot == 0 {
                    self.book.as_mut().unwrap().put(p.item.as_ref());
                }
            }
            P::ContainerSetData(p) if self.lectern(p.container) => {
                if p.id == 0 && self.book.as_mut().unwrap().turn_to(p.value.max(0) as usize) {
                    self.cue_named("item.book.page_turn", None, 1.0, 1.0);
                }
            }
            P::ContainerClose(_) if self.book.is_some() => self.book = None,
            P::OpenSignEditor(p) => {
                self.stop_playing();
                self.sign = Some((p.pos, p.front, Vec::new()));
            }
            P::SetPassengers(p) => {
                if p.passengers.contains(&self.entity_id) {
                    self.riding = Some(p.vehicle);
                    let b = crate::controls::name(self.settings.binds.of(Action::Sneak));
                    self.overlay.say_action(format!("Press {b} to Dismount"));
                } else if self.riding == Some(p.vehicle) {
                    self.riding = None;
                }
            }
            // The server puts what is ridden back.
            P::MoveVehicle(p) => {
                if let Some(v) = &mut self.vehicle {
                    (v.body.pos, v.body.previous, v.body.yaw, v.body.vel) = (p.position, p.position, p.yaw, [0.0; 3]);
                }
            }
            P::BlockDestruction(p) => {
                if p.progress < 10 && p.id != self.entity_id {
                    self.cracks.insert(p.id, (p.pos, p.progress));
                } else {
                    self.cracks.remove(&p.id);
                }
            }
            P::LevelEvent(p) => self.level_event(&p, (blocks, models), particles),
            P::LevelParticles(p) => self.level_particles(&p, models, particles),
            // LivingEntity.handleDamageEvent: only one's own hurt is heard here; the server sends the rest.
            P::DamageEvent(p) if p.id == self.entity_id => self.hurt_by(p.source_type),
            // PlayerEvent 9: what was being eaten is eaten; held on, the next one starts.
            P::EntityEvent(p) => {
                // LivingEntity.onKineticHit: the spear held out has met somebody.
                if p.event == 2
                    && let Some(k) = self.held(self.using_hand).spear
                    && self.hand.meets()
                {
                    self.cue_named(k.hit_sound.trim_start_matches("minecraft:"), None, 1.0, 1.0);
                }
                if p.event == 9
                    && let Some(item) = self.using.take().and_then(|_| self.in_hand(self.using_hand)).cloned()
                {
                    self.use_delay = 0;
                    if item.ticks > 0 {
                        self.bite(&item, 16, particles);
                    }
                }
            }
            P::Cooldown(p) => {
                if p.duration > 0 {
                    self.cooldowns.insert(p.group, (self.now, self.now + p.duration as u32));
                } else {
                    self.cooldowns.remove(&p.group);
                }
            }
            P::StopSound(p) => self.quiets.push((p.source.map(|s| s as u8), p.sound.map(|s| s.trim_start_matches("minecraft:").to_string()))),
            P::Explode(p) => {
                let kind = particles.kind("explosion");
                for _ in 0..if p.radius >= 2.0 { 16 } else { 1 } {
                    let r = &mut particles.random;
                    let wide = if p.radius >= 2.0 { 4.0 } else { 0.0 };
                    let at = [0, 1, 2].map(|i| p.center[i] + f64::from((r.float() - 0.5) * 2.0 * wide));
                    particles.spawn(kind, at, [0.0; 3], None);
                }
                let pitch = (1.0 + (self.random.float() - self.random.float()) * 0.2) * 0.7;
                self.cue_named("entity.generic.explode", Some(p.center), 4.0, pitch);
                if let (Some(k), Some(player)) = (p.knockback, &mut self.player) {
                    player.vel = std::array::from_fn(|i| player.vel[i] + k[i]);
                }
            }
            P::Sound(p) => {
                let at = [p.x, p.y, p.z].map(|v| f64::from(v) / 8.0);
                self.cues.push(Cue { what: what(p.sound), at: Some(at), volume: p.volume, pitch: p.pitch, source: p.source as u8 });
            }
            P::SoundEntity(p) => {
                let at = entities.lock().ok().and_then(|a| a.map.get(&p.id).map(|e| e.at()));
                self.cues.push(Cue { what: what(p.sound), at, volume: p.volume, pitch: p.pitch, source: p.source as u8 });
            }
            p => {
                let was_open = self.screens.is_open();
                let mount = if let P::MountScreenOpen(p) = &p { Some(p.entity) } else { None };
                self.screens.packet(p, &words);
                if let Some(id) = mount
                    && let Ok(around) = entities.lock()
                    && let Some(e) = around.map.get(&id)
                    && let Some(kind) = around.types.get(e.kind as usize).map(|t| t.name.as_str())
                {
                    let name = e.name.clone().or_else(|| words.get(&format!("entity.minecraft.{kind}")).cloned());
                    self.screens.mounted(id, kind, name.unwrap_or_default());
                }
                if self.screens.is_open() && !was_open {
                    self.stop_playing();
                }
            }
        }
    }

    /// Asks to live again (ClientCommand PERFORM_RESPAWN).
    pub fn respawn(&mut self) {
        self.send(play::Serverbound::ClientCommand(play::ClientCommand { action: 0 }));
    }

    /// Sends what the player typed: a command if it starts with a slash, else chat.
    pub fn type_chat(&mut self, text: &str) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        self.suggest.say(text);
        if let Some(command) = text.strip_prefix('/') {
            self.command(command.into());
            return;
        }
        self.talk(Word::Say(text.chars().take(256).collect()));
    }

    /// Finds what a message being typed can go on with.
    pub fn help(&mut self, text: &str) {
        let people = self.overlay.players.values().filter(|p| p.listed).map(|p| p.name.clone());
        if let Some(p) = self.suggest.look(text, people) {
            self.send(p);
        }
    }

    /// The settings a server wants to know.
    pub fn tell_settings(&self) {
        let mut info = horizon_protocol::packets::configuration::ClientInformation::new(self.settings.view_distance);
        info.particle_status = self.settings.particles;
        self.send(play::Serverbound::ClientInformation(info));
    }

    pub fn command(&self, command: String) {
        self.talk(Word::Command(command));
    }

    /// A command something clicked asked for, not one the player typed.
    pub fn clicked(&self, command: String) {
        self.talk(Word::Clicked(command));
    }

    fn talk(&self, word: Word) {
        if let Some(t) = &self.talk {
            let _ = t.send(word);
        }
    }

    /// What was done with a dialog of the server's.
    pub fn answer(&self, id: String, payload: Option<horizon_core::nbt::Tag>) {
        if let Some(o) = &self.outbox {
            crate::net::answer(o, id, payload);
        }
    }

    pub fn connected(&self) -> bool {
        self.outbox.is_some()
    }

    /// Ends the connection; the network thread then says it is over.
    pub fn hang_up(&mut self) {
        // Nothing is sent after this (Cemu dies of writing to a closed socket).
        let Some(outbox) = self.outbox.take() else { return };
        // Somebody may be in the middle of sending to a server that doesn't listen: not waited for long.
        for _ in 0..50 {
            if let Ok(w) = outbox.try_lock() {
                w.shutdown();
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    /// Lets go of what was being done in the world (a screen opened).
    pub fn stop_playing(&mut self) {
        if let Some((hit, _)) = self.breaking.take() {
            self.action(action::ABORT_DESTROY, &hit);
        }
        self.sprint_toggled = false;
    }

    /// The inventory stays on the GamePad, and the TV shows none.
    pub fn pad_inventory(&self) -> bool {
        self.settings.gamepad == GamePad::Inventory
    }

    /// MultiPlayerGameMode.isServerControlledInventory: the server opens what is ridden.
    fn mount_opens(&self, entities: &Entities) -> bool {
        let Some(id) = self.riding else { return false };
        let Ok(around) = entities.lock() else { return false };
        around.map.get(&id).and_then(|e| around.types.get(e.kind as usize)).is_some_and(|t| {
            let n = t.name.as_str();
            n.ends_with("_chest_boat") || n.ends_with("_chest_raft") || matches!(n, "horse" | "donkey" | "mule" | "skeleton_horse" | "zombie_horse" | "llama" | "trader_llama" | "camel" | "camel_husk" | "nautilus" | "zombie_nautilus")
        })
    }

    /// Handles the GamePad while a screen is open, and the button that opens the inventory. Touching the
    /// GamePad works on an inventory that is always there too.
    pub fn screen_input(&mut self, c: &Controls, dt: f32, entities: &Entities) {
        if self.player.is_none() {
            return;
        }
        if self.overlay.bed.is_some() && !self.screens.is_open() {
            // InBedChatScreen: nothing to do but to get up.
            let [x, y, w, h] = LEAVE_BED;
            if c.a || c.b || c.touch.is_some_and(|t| (x..x + w).contains(&t.0) && (y..y + h).contains(&t.1)) {
                self.send(play::Serverbound::PlayerCommand(play::PlayerCommand { id: self.entity_id, action: 0, data: 0 }));
                self.cue_named("ui.button.click", None, 0.25, 1.0);
            }
            return;
        }
        if !self.screens.is_open() {
            if c.inventory && self.mount_opens(entities) {
                // LocalPlayer.sendOpenInventory.
                self.send(play::Serverbound::PlayerCommand(play::PlayerCommand { id: self.entity_id, action: 5, data: 0 }));
            } else if c.inventory {
                self.screens.open_own(self.game_mode == CREATIVE, self.slot as usize);
                self.stop_playing();
            } else if self.pad_inventory() && self.game_mode != SPECTATOR {
                self.touch_screen(c);
            } else if let Some((x, y)) = c.touch {
                // The hotbar as it is drawn: a touch picks the slot.
                let at = ((x - WIDTH / 2.0 + 90.0) / 20.0).floor();
                if y > HEIGHT - 24.0 && (0.0..9.0).contains(&at) && self.game_mode == SPECTATOR {
                    let o = &mut self.overlay;
                    if let crate::spectate::Chosen::Teleport(uuid) = o.spectate.hotbar(at as i32, &o.players, &o.teams) {
                        self.send(play::Serverbound::TeleportToEntity(play::TeleportToEntity { uuid }));
                    }
                } else if y > HEIGHT - 24.0 && (0.0..9.0).contains(&at) {
                    self.pick_slot(at as i32);
                }
            }
            return;
        }
        for (name, volume, pitch) in std::mem::take(&mut self.screens.heard) {
            self.cue_named(name, None, volume, pitch);
        }
        let names = Names { items: &self.items, uses: &self.uses, words: &self.words, enchantments: &self.enchantments, effects: &self.effects, attributes: &self.attributes, level: 0, creative: false, maps: &self.maps };
        for p in self.screens.read(&names) {
            self.send(p);
        }
        if c.b && self.screens.book.back() {
            return;
        }
        if c.b || c.plus {
            if let Some(p) = self.screens.close() {
                self.send(p);
            }
            return;
        }
        for (pressed, by) in [(c.l, -1), (c.r, 1)] {
            if pressed {
                self.screens.turn_tab(by);
            }
        }
        self.screens.steer(c.left_stick.0, c.left_stick.1, dt);
        for (pressed, dx, dy) in [(c.left, -1.0, 0.0), (c.right, 1.0, 0.0), (c.up, 0.0, -1.0), (c.down, 0.0, 1.0)] {
            if pressed {
                self.screens.step(dx, dy);
            }
        }
        // The right stick turns long lists, faster the farther it is pushed.
        self.scrolled += -c.right_stick.1 * 14.0 * dt;
        if c.right_stick.1 == 0.0 {
            self.scrolled = 0.0;
        }
        while self.scrolled.abs() >= 1.0 {
            self.screens.roll(self.scrolled.signum() as i32);
            self.scrolled -= self.scrolled.signum();
        }
        for (pressed, how) in [(c.a, Click::Whole), (c.y, Click::Half), (c.x || c.zr, Click::Quick)] {
            if pressed && self.press(None, how) {
                return;
            }
        }
        if c.finger.is_some() || self.screens.touched() {
            self.touch_screen(c);
            return;
        }
        let click = match () {
            _ if c.a => Click::Whole,
            _ if c.y => Click::Half,
            _ if c.x || c.zr => Click::Quick,
            _ if c.zl => Click::Drop,
            _ => return,
        };
        for p in self.screens.click(click) {
            self.send(p);
        }
    }

    /// A finger on the screen's buttons or slots.
    fn touch_screen(&mut self, c: &Controls) {
        // Where that is on a screen drawn bigger.
        let zoom = if self.pad_inventory() { self.screens.zoom() } else { 1.0 };
        let place = |p: (f32, f32)| (WIDTH / 2.0 + (p.0 - WIDTH / 2.0) / zoom, HEIGHT / 2.0 + (p.1 - HEIGHT / 2.0) / zoom);
        if c.touch.is_some() && self.press(c.touch.map(place), Click::Whole) {
            return;
        }
        for p in self.screens.finger(c.finger.map(place)) {
            self.send(p);
        }
    }

    /// Presses what the cursor is on, or a touch, if that is a button; true if it was.
    /// The recipe book opens or closes; false where there is none.
    pub fn turn_book(&mut self) -> bool {
        let Some(Pressed::Send(p)) = self.screens.turn_book() else { return false };
        self.cue_named("ui.button.click", None, 0.25, 1.0);
        self.send(p);
        true
    }

    fn press(&mut self, touch: Option<(f32, f32)>, how: Click) -> bool {
        let Some(what) = self.screens.press(touch, how) else { return false };
        self.cue_named("ui.button.click", None, 0.25, 1.0);
        match what {
            Pressed::Nothing => {}
            Pressed::Send(p) => self.send(p),
            Pressed::Last(p) => {
                p.into_iter().for_each(|p| self.send(p));
                if let Some(p) = self.screens.close() {
                    self.send(p);
                }
            }
            Pressed::Type(name) => self.screens.asks = Some(name),
            Pressed::Search(text) => self.screens.seeks = Some(text),
        }
        true
    }

    fn pick_slot(&mut self, to: i32) {
        if to != self.slot {
            self.slot = to;
            self.slot_changed = Instant::now();
            self.send(play::Serverbound::SetCarriedItem(play::SetCarriedItem { slot: to as i16 }));
        }
    }

    pub fn names(&self) -> Names<'_> {
        Names { items: &self.items, uses: &self.uses, words: &self.words, enchantments: &self.enchantments, effects: &self.effects, attributes: &self.attributes, level: self.overlay.level(), creative: self.game_mode == CREATIVE, maps: &self.maps }
    }

    /// The HUD and any open screen. `t`: how far into the tick; `list`: show the players; `pad`: what
    /// only the GamePad shows, if the inventory is there; `covered`: a menu is over it.
    pub fn draw(&self, c: &mut Canvas, pad: Option<&mut Canvas>, t: f32, list: bool, covered: bool) {
        if self.player.is_none() {
            return;
        }
        let names = self.names();
        c.waits = if self.cooldowns.is_empty() { Vec::new() } else { (0..46).filter_map(|i| self.screens.slot(i)).map(|s| (s.item, self.waits(s))).filter(|w| w.1 > 0.0).collect() };
        let open = self.screens.is_open();
        let over = open && pad.is_none();
        let speed = self.held_item().map_or(4.0, |i| i.attack_speed);
        let crosshair = !self.free_camera && !over && !covered && (self.game_mode != SPECTATOR || self.peeks) && self.perspective == 0;
        // Hud.extractCrosshair: as ready as it was at the tick; full, a slow weapon on something alive.
        let ready = if self.settings.attack_indicator { self.hand.ready(speed, 0.0) } else { 1.0 };
        let full = self.settings.attack_indicator && ready >= 1.0 && ((1.0 / f64::from(speed)) * 20.0) as f32 > 5.0 && self.aims_alive;
        // A drawn bow and the like look it in the hotbar too.
        let busy = [0, 1].map(|hand| self.shown(hand).filter(|id| self.uses.get(crate::look::item(*id) as usize).is_some_and(|u| ["bow_", "crossbow_", "fishing_rod_"].iter().any(|k| u.key.starts_with(k)))));
        self.overlay.draw(c, &names, &self.screens, &self.effects, self.slot as usize, busy, self.game_mode, (ready, full), (self.screens.pops(), t), &self.slot_changed, crosshair, &self.settings);
        if let Some(pad) = pad {
            pad.waits.clone_from(&c.waits);
            pad.shade(0.0, 0.0, WIDTH, HEIGHT, [38, 38, 42, 255], [18, 18, 22, 255]);
            // Under a menu it would only be in the way.
            if !covered {
                self.screens.draw(pad, &names, open, self.settings.hints, self.screens.zoom());
            }
            if !covered && self.screens.shows_own() {
                self.overlay.draw_effect_list(pad, &self.effects, &self.words, 2.0, 2.0, false);
            }
        } else if open {
            // Screen.renderTransparentBackground.
            c.shade(0.0, 0.0, WIDTH, HEIGHT, [16, 16, 16, 192], [16, 16, 16, 208]);
            self.screens.draw(c, &names, true, self.settings.hints, 1.0);
            if self.screens.shows_own() {
                self.overlay.draw_effect_list(c, &self.effects, &self.words, 2.0, 2.0, true);
            }
        }
        if self.overlay.bed.is_some() {
            let [x, y, w, h] = LEAVE_BED;
            c.stretched("widget/button_highlighted", x, y, w, h, WHITE);
            c.centred("Leave Bed", y + 6.0, WHITE);
        }
        if list && !over {
            self.overlay.draw_players(c);
        }
    }
}

fn middle(p: [i32; 3]) -> [f64; 3] {
    p.map(|v| f64::from(v) + 0.5)
}

/// A sound as the server names it: by number, or by a name of its own.
fn what(sound: (i32, Option<(String, Option<f32>)>)) -> What {
    match sound.1 {
        Some((name, _)) => What::Named(name.trim_start_matches("minecraft:").to_string()),
        None => What::Number(sound.0 as u16),
    }
}

/// Whether using an item does something by itself; the left hand is used when the right's doesn't.
fn usable(i: &Item) -> bool {
    const ENDS: [&str; 18] = [
        "_bucket", "_hoe", "_shovel", "_axe", "_spawn_egg", "_boat", "_raft", "minecart", "_potion", "egg", "_pearl", "_eye", "_charge", "book", "_helmet", "_chestplate", "_leggings", "_boots",
    ];
    const ALL: [&str; 24] = [
        "bucket", "snowball", "experience_bottle", "flint_and_steel", "bone_meal", "fishing_rod", "map", "filled_map", "firework_rocket", "lead", "name_tag", "shears", "item_frame", "glow_item_frame", "painting",
        "armor_stand", "end_crystal", "honeycomb", "ink_sac", "glow_ink_sac", "elytra", "carrot_on_a_stick", "warped_fungus_on_a_stick", "bundle",
    ];
    i.places || i.held || ALL.contains(&i.key.as_str()) || ENDS.iter().any(|e| i.key.ends_with(e))
}

/// What the arm throws or casts.
fn swings(key: &str) -> bool {
    matches!(key, "snowball" | "ender_pearl" | "experience_bottle" | "splash_potion" | "lingering_potion" | "fishing_rod" | "wind_charge" | "ender_eye" | "firework_rocket") || key.ends_with("egg")
}
