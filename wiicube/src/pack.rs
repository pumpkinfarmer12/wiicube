//! The block pack: how every block state is drawn and behaves, the block textures, and one image
//! with the font, the HUD's sprites and an icon for every item. `wiicube-prepare` builds it on
//! the Mac from the player's own game files; the app reads it from the SD card, so the app carries
//! nothing of Mojang's.
//!
//! Layout (big-endian); the builder's `main.rs` writes it in the same order this reads it:
//!
//! ```text
//! "HZWB", version u32 (12), states u32, layers u32, size u32 (16), mips u32
//! textures [u16]: water still and flowing, lava still and flowing, the ten cracks
//! states × 16 bytes: kind, tint, group u16, fluid, parts u8, first part number u32, whether the
//!   parts are alternatives u8, how it stands off the middle u8, its crumbs' texture u16, its
//!   fixture u16 (from 1)
//!   fluid: 0, or 1 water / 2 lava | amount (1..8) << 2 | falling << 6
//! part numbers; parts (their number of quads); quads × 38 bytes ([`quad`])
//! biomes; dimension types; what blocks sound like; physics of every state
//! entity types; entity models; what people wear ([`Wardrobe`]); animations; banners' patterns, the
//! head, fixtures, pictures, registries; items; the creative inventory; words; effects; blocks' items; statistics
//! the atlas (sprites and letters), other images, textures that move
//! textures: for each mip level, for each layer, (size >> level)² RGBA8 pixels
//! RGBA8 pixels of the atlas, the entities' image and the others
//! ```
//! Directions are in the mesher's order: up, down, east (+x), west (-x), south (+z), north (-z).

use std::collections::HashMap;

use horizon_mobs::keyframes::{Channel, Keyframe, Target};
use horizon_mobs::{Animation, Animations, Key};

use crate::math::Place;
use crate::pictures::Recipe;

pub const PATH: &str = "/vol/external01/wiiu/wiicube/blocks.pack";
const VERSION: u32 = 12;
const STATE_BYTES: usize = 16;
const QUAD_BYTES: usize = 38;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Kind {
    #[default]
    Air,
    /// A full cube that hides the faces next to it.
    Solid,
    /// A full cube that hides only its own group's faces (glass, leaves).
    Cube,
    /// Anything else with a shape: it hides nothing.
    Model,
}

/// What liquid is in a block: water or lava, 1..8 eighths of it, and whether it is falling.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Fluid(pub u8);

impl Models {
    /// Still lava's state.
    pub fn lava(&self) -> Option<u16> {
        self.looks.iter().position(|l| l.fluid.is_some() && !l.fluid.is_water() && !l.fluid.falls() && l.fluid.0 >> 2 & 15 == 8).map(|i| i as u16)
    }
}

impl Fluid {
    pub fn is_some(self) -> bool {
        self.0 != 0
    }
    pub fn is_water(self) -> bool {
        self.0 & 3 == 1
    }
    pub fn same(self, o: Fluid) -> bool {
        self.0 & 3 == o.0 & 3
    }
    pub fn falls(self) -> bool {
        self.0 & 64 != 0
    }
    /// FlowingFluid.getOwnHeight: ninths of a block.
    pub fn height(self) -> f32 {
        f32::from(self.0 >> 2 & 15) / 9.0
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Look {
    pub kind: Kind,
    pub tint: u8,
    pub group: u16,
    pub fluid: Fluid,
    pub parts: (u32, u8),
    /// The parts are alternatives: one is drawn, by where the block is.
    pub one_of: bool,
    /// Plants stand a little off the middle (see [`stray`]).
    pub offset: u8,
    /// The texture of its crumbs.
    pub particle: u16,
    /// What is drawn there from entity models, by number from 1 (see [`Fixture`]).
    pub fixture: u16,
}

#[derive(Clone, Copy, Debug)]
pub struct Quad {
    pub pos: [[u16; 3]; 4],
    pub uv: [[u8; 2]; 4],
    pub layer: u16,
    pub tinted: bool,
    /// Blended, drawn after everything opaque (ice, stained glass).
    pub translucent: bool,
    pub dir: u8,
    pub cull: u8,
    /// Without ambient occlusion (the model's "ambientocclusion": false).
    pub flat: bool,
}

/// Every state's look and the quads they are made of.
#[derive(Default)]
pub struct Models {
    pub looks: Vec<Look>,
    part_numbers: Vec<u16>,
    parts: Vec<(u32, u16)>,
    quads: Vec<Quad>,
    /// Water still, water flowing, lava still, lava flowing.
    pub liquid: [u16; 4],
    /// The cracks of a block being broken.
    pub cracks: [u16; 10],
    /// The two pictures of flames.
    pub fire: [u16; 2],
    /// By layer: which of the moving textures it is, 255 for none.
    pub moving: Vec<u8>,
    /// Entity models, for everything that is drawn from them.
    pub bodies: Vec<Body>,
    /// Banners' patterns by name: the flag of a standing one, and of one on a wall; and a shield.
    pub patterns: Names<String, [u16; 3]>,
    /// A player's head, with the first skin on.
    pub head: u16,
    pub wardrobe: Wardrobe,
    pub fixtures: Vec<Fixture>,
    /// Pictures in the entities' image: x, y, width, height.
    pub pictures: Names<String, [u16; 4]>,
    /// What a beacon stands on.
    pub bases: Vec<u16>,
    /// An item frame, and a glowing one.
    pub frames: [Vec<Quad>; 4],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum What {
    Plain,
    Sign,
    HangingSign,
    Banner,
    WallBanner,
    Head,
    Bell,
    Table,
    Shulker,
    Beacon,
    Chest,
}

/// A block (or what is on it) that the game's code draws from entity models.
#[derive(Clone, Debug)]
pub struct Fixture {
    pub what: What,
    pub tint: [u8; 3],
    pub models: Vec<u16>,
    /// In the block: where the models stand, or a sign's front and back texts.
    pub places: Vec<Place>,
}

/// How a mob's number of its own (in the server's order) is ours.
pub struct Registry {
    pub name: String,
    pub list: Vec<String>,
}

impl Models {
    /// A state the pack doesn't know (a modded server's) is a solid block with nothing to draw.
    pub fn look(&self, state: u16) -> Look {
        self.looks.get(state as usize).copied().unwrap_or(Look { kind: Kind::Solid, ..Look::default() })
    }

    /// A look's quads. `pick` chooses among alternatives (Java's random number for the block's place).
    pub fn quads(&self, look: &Look, pick: impl FnOnce(u32) -> u32) -> impl Iterator<Item = &Quad> {
        let (mut first, mut n) = look.parts;
        if look.one_of {
            first += pick(u32::from(n));
            n = 1;
        }
        self.part_numbers[first as usize..first as usize + n as usize].iter().flat_map(|p| {
            let (first, n) = self.parts[*p as usize];
            &self.quads[first as usize..first as usize + n as usize]
        })
    }
}

/// A biome's colours, by name (the server's biome registry is matched against these).
#[derive(Clone, Debug)]
pub struct Biome {
    pub name: String,
    pub grass: [u8; 3],
    pub foliage: [u8; 3],
    pub water: [u8; 3],
    pub sky: [u8; 3],
    /// Black: the dimension's.
    pub fog: [u8; 3],
    pub water_fog: [u8; 3],
    /// 1 rain, 2 snow.
    pub falls: u8,
    /// Its music, what is heard there all the time, now and then, and in the dark: names, or nothing.
    pub music: String,
    pub hum: String,
    pub addition: String,
    pub mood: String,
    /// What drifts in its air (a particle, 0xFFFF for nothing), and how much.
    pub drifts: (u16, f32),
}

/// A dimension type as vanilla defines it, for servers that leave the data out (known packs).
#[derive(Clone, Debug)]
pub struct Dimension {
    pub name: String,
    pub min_y: i32,
    pub height: u32,
    pub has_sky_light: bool,
    pub ambient_light: f32,
}

/// BlockState.getOffset: how far off the middle of its place a block of this kind stands.
pub fn stray(kind: u8, x: i32, z: i32) -> [f64; 3] {
    let (side, down) = match kind {
        0 => return [0.0; 3],
        2 => (0.25, 0.2),
        3 => (0.125, 0.0),
        4 => (0.25, 0.1),
        _ => (0.25, 0.0),
    };
    let s = crate::math::place_seed(x, 0, z);
    let part = |shift: u32| f64::from((s >> shift & 15) as f32 / 15.0);
    let across = |shift: u32| ((part(shift) - 0.5) * 0.5).clamp(-side, side);
    [across(0), (part(4) - 1.0) * f64::from(down as f32), across(8)]
}

/// What a block does to whoever is in or on it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Odd {
    #[default]
    No,
    Slime,
    Springy,
    /// Which way it faces: south, west, north, east; straw doesn't throw one back.
    Bed(u8),
    Straw(u8),
    Honey,
    Web,
    Berries,
    Snow,
    Scaffold,
    /// Scaffolding that hangs in the air, with a floor.
    ScaffoldFloor,
    BubblesUp,
    BubblesDown,
    Portal,
    /// Which way it goes (RailShape).
    Rail(u8),
    /// Potent sulfur erupting: a geyser.
    Geyser,
}

/// How a block state behaves: its light, how hard it is to break, how slippery, its shapes.
#[derive(Clone, Copy, Debug, Default)]
pub struct Physics {
    pub emission: u8,
    /// How much light it takes away passing through (15 for opaque blocks).
    pub dampening: u8,
    pub requires_tool: bool,
    /// Placing into it replaces it (grass, snow layers); the server decides, kept for prediction.
    #[allow(dead_code)]
    pub replaceable: bool,
    #[allow(dead_code)]
    pub liquid: bool,
    /// Using it does something (doors, chests), so the held item isn't used.
    pub answers: bool,
    /// Ladders, vines.
    pub climbable: bool,
    /// It has a screen (chests, furnaces, crafting tables): a spectator's crosshair shows on it.
    pub menu: bool,
    pub odd: Odd,
    /// Its shapes stand off the middle as its model does (see [`stray`]).
    pub strays: u8,
    /// Which of [`Blocks::sounds`].
    pub sound: u8,
    pub speed_factor: f32,
    pub jump_factor: f32,
    /// The block lists of tools' rules it is in, a bit each.
    pub lists: u32,
    /// Seconds-ish to break by hand, before tools (-1: unbreakable).
    pub hardness: f32,
    pub friction: f32,
    /// (first box, count) in [`Blocks::boxes`].
    pub outline: (u32, u8),
    pub collision: (u32, u8),
}

/// What a block sounds like: numbers of sound events, 0xFFFF for none.
#[derive(Clone, Copy, Debug)]
pub struct SoundType {
    pub breaking: u16,
    pub step: u16,
    pub place: u16,
    pub hit: u16,
    pub fall: u16,
    pub volume: f32,
    pub pitch: f32,
}

/// Every state's physics, and the boxes their shapes index (in half pixels).
pub struct Blocks {
    pub physics: Vec<Physics>,
    pub boxes: Vec<[u8; 6]>,
    pub sounds: Vec<SoundType>,
    /// In the order of their states.
    pub turns: Vec<Turn>,
}

impl Blocks {
    pub fn turn(&self, state: u16, with: u8) -> Option<Turn> {
        let start = self.turns.partition_point(|t| t.state < state);
        self.turns[start..].iter().take_while(|t| t.state == state).find(|t| t.with == with).copied()
    }

    pub fn get(&self, state: u16) -> Physics {
        self.physics.get(state as usize).copied().unwrap_or(Physics {
            dampening: 15,
            hardness: 1.0,
            friction: 0.6,
            speed_factor: 1.0,
            jump_factor: 1.0,
            ..Physics::default()
        })
    }

    fn shape(&self, (start, n): (u32, u8)) -> impl Iterator<Item = [f64; 6]> + '_ {
        self.boxes[start as usize..start as usize + n as usize].iter().map(|b| b.map(|v| f64::from(v) / 32.0))
    }

    /// The collision boxes of a state, in blocks from its corner. A state the pack doesn't know
    /// collides as a full block.
    pub fn collision(&self, state: u16) -> Vec<[f64; 6]> {
        match self.physics.get(state as usize) {
            Some(p) => self.shape(p.collision).collect(),
            None => vec![[0.0, 0.0, 0.0, 1.0, 1.0, 1.0]],
        }
    }

    /// The outline boxes (what the crosshair hits) of the block at a place.
    pub fn outline(&self, state: u16, at: [i32; 3]) -> Vec<[f64; 6]> {
        match self.physics.get(state as usize) {
            Some(p) => {
                let o = stray(p.strays, at[0], at[2]);
                self.shape(p.outline).map(|b| std::array::from_fn(|i| b[i] + o[i % 3])).collect()
            }
            None => vec![[0.0, 0.0, 0.0, 1.0, 1.0, 1.0]],
        }
    }
}

/// What an item does when used or held.
#[derive(Clone, Debug, Default)]
pub struct Item {
    /// Its name in the game's files.
    pub key: String,
    pub places: bool,
    /// Using it goes on while the button is held (eating, a bow), for so many ticks (0: until it
    /// is let go).
    pub held: bool,
    /// Food only the hungry can eat.
    pub food: bool,
    pub ticks: u16,
    /// A tool's rules: which block list, how fast (0: says nothing), and whether blocks in it drop
    /// something.
    rules: Vec<(u8, f32, Option<bool>)>,
    /// Turn, move (sixteenths) and stretch: in the player's own view, in others' hands, lying about,
    /// and the first two for the left hand.
    pub poses: [[f32; 9]; 5],
    pub shape: Shape,
    pub stack: u8,
    /// How much use it takes, 0 for ever.
    pub lasts: u16,
    /// Where armour is worn (0 head to 3 feet) and what it is made of.
    pub worn: Option<(u8, u8)>,
    /// Blows a second.
    pub attack_speed: f32,
    /// Its name's colour code, and what its box says it does.
    pub color: char,
    pub says: Vec<String>,
    /// What its box says right under the name.
    pub about: Vec<String>,
    /// Which of [`Blocks::sounds`] it is put down with.
    pub sound: u8,
    /// The block it always is when put down; 0 if that depends.
    pub state: u16,
    /// How its picture is put together, where that depends.
    pub recipe: Option<Box<Recipe>>,
    /// It has the enchanted sheen without being so.
    pub shines: bool,
}

/// What an item is in the world.
#[derive(Clone, Debug)]
pub enum Shape {
    /// Its picture, a pixel thick; which pixels are there, a bit each.
    Flat([u16; 16]),
    /// A block's sides and their tints.
    Block(Vec<(Quad, [u8; 3])>),
    /// Entity models with their tints, where they are in a block.
    Body(Vec<(u16, [u8; 3])>, Place),
}

impl Default for Shape {
    fn default() -> Shape {
        Shape::Flat([0; 16])
    }
}

/// A tab of the creative inventory.
pub struct Tab {
    pub title: String,
    pub icon: u16,
    pub bottom: bool,
    pub column: u8,
    pub kind: TabKind,
    pub items: Vec<(u16, Extra)>,
}

/// What makes a stack of the creative inventory more than its item.
#[derive(Clone)]
pub enum Extra {
    None,
    Potion(u8),
    Painting(String),
    Flight(u8),
    Horn(String),
    /// An effect, and for how many ticks.
    Stew(u8, u16),
    Omen(u8),
    /// An enchantment and its level.
    Book(String, u8),
    /// The patterns of an ominous banner: a dye and a pattern.
    Banner(Vec<(String, String)>),
}

#[derive(Clone, Copy, PartialEq)]
pub enum TabKind {
    Items,
    Search,
    Inventory,
}

impl Item {
    /// Tool.getMiningSpeed and isCorrectForDrops: the first rule that says something.
    pub fn mining(&self, lists: u32) -> (f32, bool) {
        let matching = || self.rules.iter().filter(|r| lists >> r.0 & 1 != 0);
        (matching().find(|r| r.1 > 0.0).map_or(1.0, |r| r.1), matching().find_map(|r| r.2).unwrap_or(false))
    }
}

pub struct EntityQuad {
    pub normal: [f32; 3],
    /// Place in pixels (sixteenths of a block), and texel × 16 in the entity image.
    pub corners: [([f32; 3], [u16; 2]); 4],
}

pub struct EntityPart {
    /// The part it hangs on, earlier in the list.
    pub parent: Option<u8>,
    pub key: Key,
    /// Place in pixels, turn in radians (z, then y, then x), scale.
    pub pose: [f32; 9],
    /// Some sides can be seen through: the far ones' insides show.
    pub open: bool,
    pub quads: Vec<EntityQuad>,
}

/// An entity's model: its parts, parents first.
#[derive(Default)]
pub struct Body {
    pub parts: Vec<EntityPart>,
    /// The same for models with the same parts at the same places: what poses one poses the other.
    pub frame: u32,
}

impl Body {
    pub fn find(&self, name: &str) -> Option<usize> {
        let key = Key::from(name);
        self.parts.iter().position(|p| p.key == key)
    }
}

/// What people wear.
#[derive(Default)]
pub struct Wardrobe {
    /// By who wears it: a helmet, a chestplate, leggings and boots (made of leather), and which of the
    /// folders of textures they are from.
    pub wearers: Vec<([u16; 4], u8)>,
    /// Where each stuff's texture is (0xFFFF for none), and leather's overlay last: on bodies, on legs and
    /// on babies.
    pub stuffs: [[[u16; 2]; 9]; 3],
    /// Where the skins are: the game's own nine slim and nine wide, then those fetched.
    pub skins: Vec<[u16; 2]>,
    /// Models with a name: wings, a cape.
    pub named: Names<String, u16>,
    /// Trims: which of eight shades each texel is, 0 for none, on a body and on legs (64 × 32).
    pub patterns: Vec<(String, [Vec<u8>; 2])>,
    pub shades: Vec<(String, [[u8; 3]; 8])>,
}

/// How an entity type stands.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Stands {
    Living,
    Boat,
    Minecart,
    Arrow,
    Dragon,
    /// An item's picture, always towards the eye.
    Thrown,
    /// As it is made.
    Still,
    WindCharge,
    Bullet,
    Skull,
    Crystal,
    Fangs,
    Cushion,
    Spit,
}

/// What a layer's model is chosen by.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pick {
    First,
    Variant,
    Second,
    Third,
    /// Slim or wide.
    Skin,
    BodyItem,
    /// What it is up to (see `mobs::state`).
    State,
    Cracks,
}

/// What colours a layer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tint {
    None,
    Color,
    Wool,
    SecondDye,
    ThirdDye,
    /// What is on its body.
    Leather,
    /// A warden's, which come and go.
    Spots,
    OtherSpots,
    Tendrils,
    Heart,
}

/// When a layer shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum When {
    Always,
    Tame,
    Unsheared,
    Saddled,
    HasJob,
    Dyed,
    Powered,
    Ropes,
    Eyes,
    Empty,
    /// Always, but without the hat under another.
    Hatted,
    /// With nothing on its body.
    Bare,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shine {
    Lit,
    Glows,
    SeeThrough,
    /// Light that runs over it.
    Swirl,
    WitherSwirl,
    Wind,
    /// Light as strong as its tint says.
    Faint,
}

/// One of the models an entity is drawn with.
#[derive(Clone, Debug)]
pub struct Layer {
    pub pick: Pick,
    pub tint: Tint,
    pub when: When,
    pub shine: Shine,
    /// Model numbers (0xFFFF for none), with the item they go with.
    pub models: Vec<(u16, u16)>,
}

/// An entity type's size, what kind of thing it is, and the models it is drawn with.
#[derive(Clone, Debug)]
pub struct EntityType {
    pub name: String,
    pub width: f32,
    pub height: f32,
    /// 0 other, 1 monster, 2 animal, 3 player.
    pub category: u8,
    pub stands: Stands,
    /// Its variant, second and third numbers and colour until the server says others.
    pub start: [u8; 4],
    /// Which data say how it looks: the slot, and what it is (see `Entity::say`).
    pub slots: Vec<(u8, u8)>,
    /// Who it is among the wardrobe's wearers, 255 for nobody: grown and as a baby, or wide and slim.
    pub wears: [u8; 2],
    /// What it eats, by items' numbers, in order.
    pub food: Vec<u16>,
    pub grown: Vec<Layer>,
    pub baby: Vec<Layer>,
}

/// A picture in the atlas.
#[derive(Clone, Copy, Debug)]
pub struct Sprite {
    /// x, y, width, height.
    pub at: [u16; 4],
    /// Nine slices: the borders' widths, left, top, right, bottom (all 0: one piece).
    pub border: [u8; 4],
    /// The middle is stretched, not repeated.
    pub stretch: bool,
}

/// A letter in the atlas.
#[derive(Clone, Copy, Debug)]
pub struct Glyph {
    pub at: [u16; 2],
    pub cell: [u8; 2],
    /// How tall it is drawn, how far up from the line it starts, how far the next one is.
    pub tall: u8,
    pub ascent: i8,
    pub advance: u8,
}

/// A fast hash for short names and letters: FNV.
#[derive(Clone, Copy)]
pub struct Fnv(u32);

impl Default for Fnv {
    fn default() -> Fnv {
        Fnv(0x811C_9DC5)
    }
}

impl std::hash::Hasher for Fnv {
    fn write(&mut self, bytes: &[u8]) {
        for b in bytes {
            self.0 = (self.0 ^ u32::from(*b)).wrapping_mul(0x0100_0193);
        }
    }
    fn finish(&self) -> u64 {
        // The map takes its bucket from the low bits and its tag from the top ones.
        let h = u64::from(self.0);
        h | h.wrapping_mul(0x9E37_79B9) << 32
    }
}

pub type Names<K, V> = HashMap<K, V, std::hash::BuildHasherDefault<Fnv>>;

/// The image with everything flat: sprites, letters, and a 32 × 32 icon per item.
pub struct Interface {
    pub width: u32,
    pub height: u32,
    /// Where the items' icons start.
    pub icons_y: u32,
    pub sprites: Names<String, Sprite>,
    pub glyphs: Names<char, Glyph>,
    pub pixels: Vec<u8>,
}

/// An image of its own: it repeats, or fills the screen.
pub struct Image {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// A kind of particle: the pictures it goes through, or shows one of.
pub struct Particle {
    pub name: String,
    pub pictures: Vec<String>,
}

/// A block that smokes or glows: what it gives off, where in the block, how far round there, and how
/// likely.
pub struct Source {
    pub what: [u16; 2],
    pub at: [f32; 3],
    pub spread: f32,
    pub chance: f32,
    /// Two sounds (0xFFFF: none) and their chances, how loud and how high, and whether only with air
    /// above.
    pub heard: [(u16, f32); 2],
    pub volume: [f32; 2],
    pub pitch: [f32; 2],
    pub open: bool,
}

/// What a state becomes when it is used, so it is there at once.
#[derive(Clone, Copy, Debug)]
pub struct Turn {
    pub state: u16,
    pub to: u16,
    pub sound: u16,
    /// With what: 0 the hand, 1 an axe, 2 a hoe, 3 a shovel.
    pub with: u8,
    /// Its other half goes along: so many blocks up.
    pub half: i32,
    /// A gate: which way it faces (south, west, north, east), and what it becomes when opened from
    /// that side.
    pub gate: Option<(u8, u16)>,
    pub volume: f32,
    pub pitch: f32,
}

/// A texture that moves: its layer, and the layers it shows with how many ticks each stays.
pub struct Moving {
    pub base: u16,
    pub steps: Vec<(u16, u16)>,
}

pub struct Pack {
    pub models: Models,
    pub blocks: Blocks,
    /// By protocol id.
    pub entities: Vec<EntityType>,
    pub registries: Vec<Registry>,
    /// Width, height and RGBA pixels of the image with the entities' textures.
    pub entity_image: (u32, u32, Vec<u8>),
    /// By protocol id: the names people see, and what items do.
    pub items: Vec<String>,
    pub uses: Vec<Item>,
    pub tabs: Vec<Tab>,
    pub animations: Animations,
    /// Effects' names by protocol id.
    pub effects: Vec<String>,
    pub attributes: Vec<String>,
    /// Which item each block is, by protocol ids (0 for none), and the statistics' names.
    pub block_items: Vec<u16>,
    pub stats: Vec<String>,
    pub particles: Vec<Particle>,
    /// What gives off particles by itself, and which each state is (255 for none).
    pub sources: Vec<Source>,
    pub source_of: Vec<u8>,
    pub images: Vec<Image>,
    pub moving: Vec<Moving>,
    pub biomes: Vec<Biome>,
    pub dimensions: Vec<Dimension>,
    /// English text by translation key, for messages the server sends as keys.
    pub words: HashMap<String, String>,
    pub interface: Interface,
    pub layers: u32,
    pub size: u32,
    pub mips: u32,
    /// Every mip level of every layer, as laid out in the file.
    pub pixels: Vec<u8>,
}

fn be32(b: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(b[at..at + 4].try_into().unwrap())
}

fn be16(b: &[u8], at: usize) -> u16 {
    u16::from_be_bytes([b[at], b[at + 1]])
}

/// Reads the pack's tables in order.
struct Cursor<'a> {
    b: &'a [u8],
    at: usize,
}

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let b = self.b.get(self.at..self.at + n).ok_or("block pack is cut short")?;
        self.at += n;
        Ok(b)
    }
    fn u32(&mut self) -> Result<u32, String> {
        Ok(be32(self.take(4)?, 0))
    }
    /// A name: a length byte, then UTF-8.
    fn name(&mut self) -> Result<String, String> {
        let n = self.take(1)?[0] as usize;
        Ok(String::from_utf8_lossy(self.take(n)?).into_owned())
    }
}

/// A quad as the builder's `put_quad` writes it: corners in 1/128 block from a block below the
/// block's corner, UVs in 1/8 texel, layer, flags, the side it is shaded as, the one that hides it.
fn quad(q: &[u8]) -> Quad {
    Quad {
        pos: std::array::from_fn(|k| std::array::from_fn(|i| be16(q, (k * 3 + i) * 2))),
        uv: std::array::from_fn(|k| [q[24 + k * 2], q[25 + k * 2]]),
        layer: be16(q, 32),
        tinted: q[34] & 1 != 0,
        translucent: q[34] & 2 != 0,
        dir: q[35],
        cull: q[36],
        flat: q[34] & 4 != 0,
    }
}

fn recipe(r: &mut Cursor) -> Result<Option<Box<Recipe>>, String> {
    let mut out = Recipe::default();
    for _ in 0..r.take(1)?[0] {
        let picture = r.name()?;
        let b = r.take(4)?;
        out.layers.push(crate::pictures::Layer { picture, by: b[0] & 127, optional: b[0] & 128 != 0, color: [b[1], b[2], b[3]] });
    }
    for _ in 0..r.take(1)?[0] {
        out.trims.push((r.name()?, r.name()?));
    }
    out.dial = r.take(1)?[0];
    if out.dial != 0 {
        out.dials = (0..r.take(1)?[0]).map(|_| r.name()).collect::<Result<_, _>>()?;
    }
    if r.take(1)?[0] != 0 {
        out.broken = Some(r.name()?);
    }
    for _ in 0..r.take(1)?[0] {
        let b = r.take(17 * 4)?;
        let f = |i: usize| f32::from_bits(be32(b, i * 4));
        let two = |at: usize| std::array::from_fn(|i| std::array::from_fn(|k| f(at + i * 2 + k)));
        out.sides.push(crate::pictures::Side { pos: two(0), uv: two(8), shade: f(16) });
    }
    let empty = out.layers.is_empty() && out.trims.is_empty() && out.dial == 0 && out.broken.is_none() && out.sides.is_empty();
    Ok((!empty).then(|| Box::new(out)))
}

fn wardrobe(r: &mut Cursor) -> Result<Wardrobe, String> {
    let two = |b: &[u8]| [be16(b, 0), be16(b, 2)];
    let mut w = Wardrobe::default();
    for _ in 0..r.take(1)?[0] {
        let b = r.take(9)?;
        w.wearers.push((std::array::from_fn(|i| be16(b, i * 2)), b[8].min(2)));
    }
    for folder in &mut w.stuffs {
        for at in folder {
            *at = two(r.take(4)?);
        }
    }
    let n = r.take(1)?[0] as usize;
    w.skins = r.take(n * 4)?.chunks_exact(4).map(two).collect();
    for _ in 0..r.take(1)?[0] {
        let name = r.name()?;
        w.named.insert(name, be16(r.take(2)?, 0));
    }
    for _ in 0..r.take(1)?[0] {
        w.patterns.push((r.name()?, [r.take(64 * 32)?.to_vec(), r.take(64 * 32)?.to_vec()]));
    }
    for _ in 0..r.take(1)?[0] {
        let name = r.name()?;
        let b = r.take(24)?;
        w.shades.push((name, std::array::from_fn(|i| [b[i * 3], b[i * 3 + 1], b[i * 3 + 2]])));
    }
    Ok(w)
}

/// The mobs' keyframe animations.
fn animations(r: &mut Cursor) -> Result<Animations, String> {
    let f = |b: &[u8], i: usize| f32::from_bits(be32(b, i * 4));
    let mut all = Vec::new();
    for _ in 0..be16(r.take(2)?, 0) {
        let h = r.take(10)?;
        let mut channels = Vec::with_capacity(h[9] as usize);
        for _ in 0..h[9] {
            let c = r.take(6)?;
            let keyframes = r
                .take(c[5] as usize * 29)?
                .chunks_exact(29)
                .map(|k| Keyframe { time: f(k, 0), pre: std::array::from_fn(|i| f(k, 1 + i)), post: std::array::from_fn(|i| f(k, 4 + i)), smooth: k[28] != 0 })
                .collect();
            channels.push(Channel { bone: Key(be32(c, 0)), target: [Target::Position, Target::Rotation, Target::Scale][c[4].min(2) as usize], keyframes });
        }
        all.push(Animation { name: Key(be32(h, 0)), length: f(h, 1), looping: h[8] != 0, channels });
    }
    Ok(Animations::new(all))
}

impl Pack {
    pub fn load() -> Result<Pack, String> {
        let file = std::fs::read(PATH).map_err(|e| format!("{PATH}: {e}"))?;
        Pack::parse(file)
    }

    fn parse(mut file: Vec<u8>) -> Result<Pack, String> {
        if file.len() < 24 || &file[..4] != b"HZWB" {
            return Err("not a block pack".into());
        }
        if be32(&file, 4) != VERSION {
            return Err(format!("block pack version {}; this app reads {VERSION} (build it again)", be32(&file, 4)));
        }
        let (count, layers, size, mips) = (be32(&file, 8) as usize, be32(&file, 12), be32(&file, 16), be32(&file, 20));
        let mut r = Cursor { b: &file, at: 24 };
        let l = r.take(32)?;
        let liquid = std::array::from_fn(|i| be16(l, i * 2));
        let cracks = std::array::from_fn(|i| be16(l, 8 + i * 2));
        let fire = std::array::from_fn(|i| be16(l, 28 + i * 2));
        let looks = r
            .take(count * STATE_BYTES)?
            .chunks_exact(STATE_BYTES)
            .map(|s| Look {
                kind: match s[0] {
                    1 => Kind::Solid,
                    2 => Kind::Cube,
                    3 => Kind::Model,
                    _ => Kind::Air,
                },
                tint: s[1],
                group: be16(s, 2),
                fluid: Fluid(s[4]),
                parts: (be32(s, 6), s[5]),
                one_of: s[10] != 0,
                offset: s[11],
                particle: be16(s, 12),
                fixture: be16(s, 14),
            })
            .collect();
        let n = r.u32()? as usize;
        let part_numbers = r.take(n * 2)?.chunks_exact(2).map(|b| be16(b, 0)).collect();
        let n = r.u32()? as usize;
        let mut quads_so_far = 0u32;
        let parts = r
            .take(n * 2)?
            .chunks_exact(2)
            .map(|b| {
                let part = (quads_so_far, be16(b, 0));
                quads_so_far += u32::from(part.1);
                part
            })
            .collect();
        let quads = r
            .take(quads_so_far as usize * QUAD_BYTES)?
            .chunks_exact(QUAD_BYTES)
            .map(quad)
            .collect();
        let mut models = Models { looks, part_numbers, parts, quads, liquid, cracks, fire, moving: vec![255; layers as usize], ..Models::default() };
        let mut biomes = Vec::new();
        for _ in 0..r.u32()? {
            let name = r.name()?;
            let c = r.take(19)?;
            let rgb = |i: usize| [c[i], c[i + 1], c[i + 2]];
            let [music, hum, addition, mood] = [r.name()?, r.name()?, r.name()?, r.name()?];
            let d = r.take(6)?;
            let drifts = (be16(d, 0), f32::from_bits(be32(d, 2)));
            biomes.push(Biome { music, hum, addition, mood, drifts, name, grass: rgb(0), foliage: rgb(3), water: rgb(6), sky: rgb(9), fog: rgb(12), water_fog: rgb(15), falls: c[18] });
        }
        let mut dimensions = Vec::new();
        for _ in 0..r.u32()? {
            let name = r.name()?;
            let d = r.take(13)?;
            dimensions.push(Dimension {
                name,
                min_y: be32(d, 0) as i32,
                height: be32(d, 4),
                has_sky_light: d[8] != 0,
                ambient_light: f32::from_bits(be32(d, 9)),
            });
        }
        let n = r.u32()? as usize;
        let sounds = r
            .take(n * 18)?
            .chunks_exact(18)
            .map(|b| SoundType {
                breaking: be16(b, 0),
                step: be16(b, 2),
                place: be16(b, 4),
                hit: be16(b, 6),
                fall: be16(b, 8),
                volume: f32::from_bits(be32(b, 10)),
                pitch: f32::from_bits(be32(b, 14)),
            })
            .collect();
        let mut physics = Vec::with_capacity(count);
        let mut boxes = Vec::new();
        for _ in 0..count {
            let head = r.take(20)?;
            let mut list = |r: &mut Cursor| -> Result<(u32, u8), String> {
                let n = r.take(1)?[0];
                let start = boxes.len() as u32;
                for b in r.take(n as usize * 6)?.chunks_exact(6) {
                    boxes.push([b[0], b[1], b[2], b[3], b[4], b[5]]);
                }
                Ok((start, n))
            };
            let outline = list(&mut r)?;
            let collision = list(&mut r)?;
            physics.push(Physics {
                emission: head[0],
                dampening: head[1],
                requires_tool: head[2] & 1 != 0,
                replaceable: head[2] & 2 != 0,
                liquid: head[2] & 4 != 0,
                answers: head[2] & 8 != 0,
                climbable: head[2] & 16 != 0,
                menu: head[2] & 32 != 0,
                odd: match head[18] {
                    n @ 12..16 => Odd::Bed(n - 12),
                    n @ 16..20 => Odd::Straw(n - 16),
                    20 => Odd::Portal,
                    21 => Odd::Geyser,
                    n @ 24..34 => Odd::Rail(n - 24),
                    n => [Odd::No, Odd::Slime, Odd::Springy, Odd::No, Odd::Honey, Odd::Web, Odd::Berries, Odd::Snow, Odd::Scaffold, Odd::ScaffoldFloor, Odd::BubblesUp, Odd::BubblesDown][n as usize % 12],
                },
                strays: head[19],
                lists: be32(head, 11),
                sound: head[15],
                speed_factor: f32::from(head[16]) / 100.0,
                jump_factor: f32::from(head[17]) / 100.0,
                hardness: f32::from_bits(be32(head, 3)),
                friction: f32::from_bits(be32(head, 7)),
                outline,
                collision,
            });
        }
        let mut entities = Vec::new();
        for _ in 0..r.u32()? {
            let e = r.take(9)?;
            let name = r.name()?;
            let n = r.take(1)?[0] as usize;
            let food = r.take(n * 2)?.chunks_exact(2).map(|b| be16(b, 0)).collect();
            let stands = r.take(1)?[0];
            let start = r.take(4)?.try_into().unwrap();
            let n = r.take(1)?[0] as usize;
            let slots = r.take(n * 2)?.chunks_exact(2).map(|b| (b[0], b[1])).collect();
            let wears = r.take(2)?.try_into().unwrap();
            let layers = |r: &mut Cursor| -> Result<Vec<Layer>, String> {
                let n = r.take(1)?[0];
                (0..n)
                    .map(|_| {
                        let h = r.take(5)?;
                        let models = r.take(h[4] as usize * 4)?.chunks_exact(4).map(|b| (be16(b, 0), be16(b, 2))).collect();
                        Ok(Layer {
                            pick: [Pick::First, Pick::Variant, Pick::Second, Pick::Third, Pick::Skin, Pick::BodyItem, Pick::State, Pick::Cracks][h[0] as usize & 7],
                            tint: [Tint::None, Tint::Color, Tint::Wool, Tint::SecondDye, Tint::ThirdDye, Tint::Leather, Tint::Spots, Tint::OtherSpots, Tint::Tendrils, Tint::Heart][h[1].min(9) as usize],
                            when: [When::Always, When::Tame, When::Unsheared, When::Saddled, When::HasJob, When::Dyed, When::Powered, When::Ropes, When::Eyes, When::Empty, When::Hatted, When::Bare][h[2].min(11) as usize],
                            shine: [Shine::Lit, Shine::Glows, Shine::SeeThrough, Shine::Swirl, Shine::WitherSwirl, Shine::Wind, Shine::Faint][h[3].min(6) as usize],
                            models,
                        })
                    })
                    .collect()
            };
            entities.push(EntityType {
                food,
                name,
                width: f32::from_bits(be32(e, 0)),
                height: f32::from_bits(be32(e, 4)),
                category: e[8],
                stands: match stands {
                    1 => Stands::Boat,
                    2 => Stands::Minecart,
                    3 => Stands::Arrow,
                    4 => Stands::Dragon,
                    5 => Stands::Thrown,
                    6 => Stands::Still,
                    7 => Stands::WindCharge,
                    8 => Stands::Bullet,
                    9 => Stands::Skull,
                    10 => Stands::Crystal,
                    11 => Stands::Fangs,
                    12 => Stands::Cushion,
                    13 => Stands::Spit,
                    _ => Stands::Living,
                },
                start,
                slots,
                wears,
                grown: layers(&mut r)?,
                baby: layers(&mut r)?,
            });
        }
        let f = |b: &[u8], i: usize| f32::from_bits(be32(b, i * 4));
        for _ in 0..r.u32()? {
            let mut parts = Vec::new();
            for _ in 0..be16(r.take(2)?, 0) {
                let h = r.take(4 + 1 + 36 + 2)?;
                let quads = r
                    .take((be16(h, 41) & 0x7FFF) as usize * (12 + 4 * 16))?
                    .chunks_exact(12 + 4 * 16)
                    .map(|q| EntityQuad {
                        normal: std::array::from_fn(|i| f(q, i)),
                        corners: std::array::from_fn(|k| {
                            let c = &q[12 + k * 16..];
                            (std::array::from_fn(|i| f(c, i)), [be16(c, 12), be16(c, 14)])
                        }),
                    })
                    .collect();
                parts.push(EntityPart {
                    key: Key(be32(h, 0)),
                    parent: (h[4] != 255).then_some(h[4]),
                    open: h[41] & 0x80 != 0,
                    pose: std::array::from_fn(|i| f(&h[5..], i)),
                    quads,
                });
            }
            let frame = parts.iter().fold(0x811C_9DC5u32, |h, p: &EntityPart| {
                let h = (h ^ p.key.0 ^ u32::from(p.parent.unwrap_or(255))).wrapping_mul(0x0100_0193);
                p.pose.iter().fold(h, |h, v| (h ^ v.to_bits()).wrapping_mul(0x0100_0193).rotate_left(5))
            });
            models.bodies.push(Body { parts, frame });
        }
        let (entity_width, entity_height) = (r.u32()?, r.u32()?);
        models.wardrobe = wardrobe(&mut r)?;
        let animations = animations(&mut r)?;
        for _ in 0..be16(r.take(2)?, 0) {
            let name = r.name()?;
            let b = r.take(6)?;
            models.patterns.insert(name, std::array::from_fn(|i| be16(b, i * 2)));
        }
        models.head = be16(r.take(2)?, 0);
        let place = |b: &[u8]| Place(std::array::from_fn(|row| std::array::from_fn(|c| f(b, row * 4 + c))));
        for _ in 0..be16(r.take(2)?, 0) {
            let h = r.take(5)?;
            let list = r.take(h[4] as usize * 2)?.chunks_exact(2).map(|b| be16(b, 0)).collect();
            let n = r.take(1)?[0] as usize;
            let what = [What::Plain, What::Sign, What::HangingSign, What::Banner, What::WallBanner, What::Head, What::Bell, What::Table, What::Shulker, What::Beacon, What::Chest][h[0].min(10) as usize];
            models.fixtures.push(Fixture { what, tint: [h[1], h[2], h[3]], models: list, places: r.take(n * 48)?.chunks_exact(48).map(place).collect() });
        }
        for _ in 0..be16(r.take(2)?, 0) {
            let name = r.name()?;
            let b = r.take(8)?;
            models.pictures.insert(name, std::array::from_fn(|i| be16(b, i * 2)));
        }
        let mut registries = Vec::new();
        for _ in 0..r.take(1)?[0] {
            let name = r.name()?;
            let n = r.take(1)?[0];
            registries.push(Registry { name, list: (0..n).map(|_| r.name()).collect::<Result<_, _>>()? });
        }
        let n = r.take(1)?[0] as usize;
        models.bases = r.take(n * 2)?.chunks_exact(2).map(|b| be16(b, 0)).collect();
        for frame in &mut models.frames {
            let n = r.take(1)?[0] as usize;
            *frame = r.take(n * QUAD_BYTES)?.chunks_exact(QUAD_BYTES).map(quad).collect();
        }
        let (mut items, mut uses) = (Vec::new(), Vec::new());
        for _ in 0..r.u32()? {
            items.push(r.name()?);
            let key = r.name()?;
            let h = r.take(4)?;
            let rules = r
                .take(h[3] as usize * 6)?
                .chunks_exact(6)
                .map(|b| {
                    let drops = match b[5] {
                        1 => Some(true),
                        2 => Some(false),
                        _ => None,
                    };
                    (b[0], f32::from_bits(be32(b, 1)), drops)
                })
                .collect();
            let p = r.take(45 * 4)?;
            let poses = std::array::from_fn(|i| std::array::from_fn(|k| f(p, i * 9 + k)));
            let shape = match r.take(1)?[0] {
                0 => {
                    let m = r.take(32)?;
                    Shape::Flat(std::array::from_fn(|i| be16(m, i * 2)))
                }
                255 => {
                    let n = r.take(1)?[0] as usize;
                    let list = r.take(n * 5)?.chunks_exact(5).map(|b| (be16(b, 0), [b[2], b[3], b[4]])).collect();
                    Shape::Body(list, place(r.take(48)?))
                }
                n => Shape::Block(r.take(n as usize * (QUAD_BYTES + 3))?.chunks_exact(QUAD_BYTES + 3).map(|b| (quad(b), [b[38], b[39], b[40]])).collect()),
            };
            let t = r.take(12)?;
            let color = char::from(r.take(1)?[0]);
            let n = r.take(1)?[0];
            let about = (0..n).map(|_| r.name()).collect::<Result<_, _>>()?;
            let n = r.take(1)?[0];
            let says = (0..n).map(|_| r.name()).collect::<Result<_, _>>()?;
            let recipe = recipe(&mut r)?;
            let shines = r.take(1)?[0] != 0;
            uses.push(Item {
                recipe,
                shines,
                key,
                color,
                says,
                about,
                places: h[0] & 1 != 0,
                held: h[0] & 2 != 0,
                food: h[0] & 4 != 0,
                ticks: be16(h, 1),
                rules,
                poses,
                shape,
                stack: t[0],
                lasts: be16(t, 1),
                worn: (t[3] != 0).then(|| (t[3] - 1, t[4])),
                attack_speed: 4.0 + f32::from_bits(be32(t, 5)),
                sound: t[9],
                state: be16(t, 10),
            });
        }
        let mut tabs = Vec::new();
        for _ in 0..r.u32()? {
            let title = r.name()?;
            let h = r.take(7)?;
            let kind = match h[4] {
                1 => TabKind::Search,
                2 => TabKind::Inventory,
                _ => TabKind::Items,
            };
            let mut list = Vec::new();
            for _ in 0..be16(h, 5) {
                let b = r.take(3)?;
                let more = match b[2] {
                    1 => Extra::Potion(r.take(1)?[0]),
                    2 => Extra::Painting(r.name()?),
                    3 => Extra::Flight(r.take(1)?[0]),
                    4 => Extra::Horn(r.name()?),
                    5 => {
                        let b = r.take(3)?;
                        Extra::Stew(b[0], be16(b, 1))
                    }
                    6 => Extra::Omen(r.take(1)?[0]),
                    7 => Extra::Book(r.name()?, r.take(1)?[0]),
                    8 => Extra::Banner((0..r.take(1)?[0]).map(|_| Ok::<_, String>((r.name()?, r.name()?))).collect::<Result<_, _>>()?),
                    _ => Extra::None,
                };
                list.push((be16(b, 0), more));
            }
            tabs.push(Tab { title, icon: be16(h, 0), bottom: h[2] != 0, column: h[3], kind, items: list });
        }
        let mut words = HashMap::new();
        for _ in 0..r.u32()? {
            let key = r.name()?;
            let n = be16(r.take(2)?, 0) as usize;
            words.insert(key, String::from_utf8_lossy(r.take(n)?).into_owned());
        }
        let mut effects = Vec::new();
        for _ in 0..r.u32()? {
            effects.push(r.name()?);
        }
        let mut attributes = Vec::new();
        for _ in 0..r.u32()? {
            attributes.push(r.name()?);
        }
        let mut block_items = Vec::new();
        for _ in 0..r.u32()? {
            block_items.push(be16(r.take(2)?, 0));
        }
        let mut stats = Vec::new();
        for _ in 0..r.u32()? {
            stats.push(r.name()?);
        }
        let mut particles = Vec::new();
        for _ in 0..r.u32()? {
            let name = r.name()?;
            let n = r.take(1)?[0];
            let pictures = (0..n).map(|_| r.name()).collect::<Result<_, _>>()?;
            particles.push(Particle { name, pictures });
        }
        let n = r.u32()? as usize;
        let sources = r
            .take(n * 53)?
            .chunks_exact(53)
            .map(|b| {
                let float = |at: usize| f32::from_bits(be32(b, at));
                Source {
                    what: [be16(b, 0), be16(b, 2)],
                    at: [float(4), float(8), float(12)],
                    spread: float(16),
                    chance: float(20),
                    heard: [(be16(b, 24), float(26)), (be16(b, 30), float(32))],
                    volume: [float(36), float(40)],
                    pitch: [float(44), float(48)],
                    open: b[52] != 0,
                }
            })
            .collect();
        let source_of = r.take(count)?.to_vec();
        let n = r.u32()? as usize;
        let turns = r
            .take(n * 12)?
            .chunks_exact(12)
            .map(|b| {
                let how = be16(b, 6);
                Turn {
                    state: be16(b, 0),
                    to: be16(b, 2),
                    sound: be16(b, 4),
                    with: (how & 15) as u8,
                    half: i32::from(how & 16 != 0) - i32::from(how & 32 != 0),
                    gate: (how & 64 != 0).then_some(((how >> 7) as u8, be16(b, 8))),
                    volume: f32::from(b[10]) / 16.0,
                    pitch: f32::from(b[11]) / 16.0,
                }
            })
            .collect();
        let (width, height, icons_y) = (r.u32()?, r.u32()?, r.u32()?);
        let mut sprites = Names::default();
        for _ in 0..r.u32()? {
            let name = r.name()?;
            let b = r.take(13)?;
            sprites.insert(name, Sprite { at: std::array::from_fn(|i| be16(b, i * 2)), border: std::array::from_fn(|i| b[8 + i]), stretch: b[12] != 0 });
        }
        let n = r.u32()? as usize;
        let glyphs = r
            .take(n * 13)?
            .chunks_exact(13)
            .filter_map(|b| {
                let g = Glyph { at: [be16(b, 4), be16(b, 6)], cell: [b[8], b[9]], tall: b[10], ascent: b[11] as i8, advance: b[12] };
                Some((char::from_u32(be32(b, 0))?, g))
            })
            .collect();
        let mut images = Vec::new();
        for _ in 0..r.u32()? {
            let name = r.name()?;
            images.push(Image { name, width: r.u32()?, height: r.u32()?, pixels: Vec::new() });
        }
        let mut moving = Vec::new();
        for i in 0..r.u32()? {
            let h = r.take(4)?;
            let steps = r.take(be16(h, 2) as usize * 4)?.chunks_exact(4).map(|b| (be16(b, 0), be16(b, 2))).collect();
            let base = be16(h, 0);
            models.moving[base as usize] = i as u8;
            moving.push(Moving { base, steps });
        }
        let start = r.at;
        let texture_bytes: usize = (0..mips).map(|l| ((size >> l).max(1) as usize).pow(2) * 4 * layers as usize).sum();
        let image_bytes = (width * height * 4) as usize;
        let entity_bytes = (entity_width * entity_height * 4) as usize;
        let others: usize = images.iter().map(|i| (i.width * i.height * 4) as usize).sum();
        let expected = start + texture_bytes + image_bytes + entity_bytes + others;
        if file.len() != expected {
            return Err(format!("block pack is {} bytes, expected {expected}", file.len()));
        }
        // From the end, so nothing is copied twice.
        for i in images.iter_mut().rev() {
            i.pixels = file.split_off(file.len() - (i.width * i.height * 4) as usize);
        }
        let entity_image = (entity_width, entity_height, file.split_off(file.len() - entity_bytes));
        let image = file.split_off(start + texture_bytes);
        let pixels = file.split_off(start);
        let interface = Interface { width, height, icons_y, sprites, glyphs, pixels: image };
        Ok(Pack {
            models,
            blocks: Blocks { physics, boxes, sounds, turns },
            entities,
            registries,
            entity_image,
            items,
            uses,
            tabs,
            animations,
            effects,
            attributes,
            block_items,
            stats,
            particles,
            sources,
            source_of,
            images,
            moving,
            biomes,
            dimensions,
            words,
            interface,
            layers,
            size,
            mips,
            pixels,
        })
    }

    /// The width of the server's global block-state palette: ceil(log2(states)), 16 for 26.3.
    pub fn state_bits(&self) -> u8 {
        (usize::BITS - (self.models.looks.len().max(2) - 1).leading_zeros()) as u8
    }
}

/// Tint indexes that take the biome's colour; the others use [`TINTS`].
pub const TINT_GRASS: u8 = 1;
pub const TINT_FOLIAGE: u8 = 2;
pub const TINT_WATER: u8 = 3;

/// The tints a pack's `tint` indexes; grass, foliage and water as plains has them, for chunks
/// without biome data.
pub const TINTS: [[f32; 3]; 10] = [
    [1.0, 1.0, 1.0],         // none
    [0.569, 0.741, 0.349],   // grass #91BD59
    [0.467, 0.671, 0.184],   // foliage #77AB2F
    [0.247, 0.463, 0.894],   // water #3F76E4
    [0.380, 0.600, 0.380],   // spruce #619961
    [0.502, 0.655, 0.333],   // birch #80A755
    [0.125, 0.502, 0.188],   // lily pad #208030
    [0.588, 0.0, 0.0],       // redstone, unpowered-ish
    [0.545, 0.749, 0.239],   // stems
    [0.482, 0.325, 0.204],   // leaf litter #7B5334
];
