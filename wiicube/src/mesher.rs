//! Which sections to mesh and draw, and the threads that do the meshing.
//!
//! One thread, the keeper, owns changes to the world: it applies what the network thread sends and
//! works out which sections the player can see, walking from the one the eye is in through
//! sections that can be seen through (Minecraft's cave culling). Only those are meshed and drawn,
//! so the caves under the player cost nothing until they go there. Two workers, one for each of
//! the console's cores that don't draw, mesh what is asked for, nearest first. They copy a section
//! out of the world before working on it, so nobody waits for a mesh to be done.
//!
//! A chunk waits a moment for its neighbours before it is meshed: they usually arrive soon after,
//! and then its border faces are right the first time.

use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::time::{Duration, Instant};

use horizon_protocol::chunk::SectionLight;

use crate::mesh::SectionMesher;
use crate::pack::Models;
use crate::queue::{Receiver, RecvTimeoutError, Sender};
use crate::sys::{Core, place};
use crate::terrain::Mesh;
use crate::world::{BiomeColors, Column, Grid, OPEN, Sight, World};

pub enum ToMesher {
    Chunk(i32, i32, Column),
    Forget(i32, i32),
    Blocks(Vec<([i32; 3], u16)>),
    /// A light update for a chunk's sections.
    Light(i32, i32, Vec<SectionLight>),
    /// The colours of the server's biomes, in registry order.
    Biomes(Arc<Vec<BiomeColors>>),
    /// A new level: drop every chunk.
    Reset,
}

/// A section: chunk x, section from the bottom, chunk z.
pub type Key = [i32; 3];

pub enum FromMesher {
    /// A section's new mesh, or that it has none, and where it has blocks drawn from entity models.
    Section(Key, Option<Mesh>, Vec<([i32; 3], u16)>),
    Forget(i32, i32),
    /// Drop every mesh.
    Clear,
    /// The sections with something in them that can be seen from where the player is, nearest first;
    /// and by chunk, a bit for each section that can be seen, empty or not.
    Visible(Vec<Key>, Vec<((i32, i32), u64)>),
}

/// How long a chunk waits for its four neighbours before it is meshed without them (the outermost
/// ring never gets all four).
const NEIGHBOUR_WAIT: Duration = Duration::from_millis(400);
/// What can be seen is worked out again at most this often while chunks arrive.
const LOOK_EVERY: Duration = Duration::from_millis(100);
const WORKERS: usize = 2;

#[derive(Clone, Copy)]
struct Section {
    sight: Sight,
    has_blocks: bool,
    /// Its mesh is missing or out of date.
    dirty: bool,
    /// A worker is on it.
    busy: bool,
}

struct Chunk {
    arrived: Instant,
    /// Tells a chunk from the one it replaced, for workers still on the old one.
    serial: u32,
    min_y: i32,
    sections: Vec<Section>,
}

/// What the keeper and the workers share.
#[derive(Default)]
struct Work {
    chunks: Option<Grid<Chunk>>,
    /// Sections to mesh, the next one last.
    todo: Vec<Key>,
    meshed: u32,
    time: Duration,
}

impl Work {
    fn chunks(&mut self) -> &mut Grid<Chunk> {
        self.chunks.get_or_insert_with(Grid::new)
    }

    fn section(&mut self, [x, y, z]: Key) -> Option<&mut Section> {
        self.chunks().get_mut(x, z)?.sections.get_mut(usize::try_from(y).ok()?)
    }
}

/// Starts the threads. They end when the network side of `rx` is gone.
pub fn start(rx: Receiver<ToMesher>, tx: Sender<FromMesher>, eye: Arc<Mutex<[f32; 3]>>, world: Arc<RwLock<World>>, models: Arc<Models>, view_distance: Arc<AtomicI32>) {
    let shared = Arc::new((Mutex::new(Work::default()), Condvar::new()));
    for n in 0..WORKERS {
        let (shared, world, tx, models) = (shared.clone(), world.clone(), tx.clone(), models.clone());
        crate::sys::thread(&format!("mesher {n}")).spawn(move || work(&shared, &world, &tx, models)).unwrap();
    }
    crate::sys::thread("keeper")
        .spawn(move || Keeper { work: shared, world, tx, eye, view_distance, serial: 0, seen: Vec::new() }.run(&rx))
        .unwrap();
}

struct Keeper {
    work: Arc<(Mutex<Work>, Condvar)>,
    world: Arc<RwLock<World>>,
    tx: Sender<FromMesher>,
    eye: Arc<Mutex<[f32; 3]>>,
    /// How many chunks around the player's are seen.
    view_distance: Arc<AtomicI32>,
    serial: u32,
    /// Scratch for the walk: per section of the window, how it was reached.
    seen: Vec<Reached>,
}

/// How the walk reached a section: the faces it was entered by (zero: not reached), and the
/// directions taken on the way (it never turns back).
#[derive(Clone, Copy, Default)]
struct Reached {
    entered: u8,
    taken: u8,
}

impl Keeper {
    fn run(mut self, rx: &Receiver<ToMesher>) {
        place(Core::Workers, 18);
        let (mut last_at, mut last_look) = (None, Instant::now());
        let mut stale = false;
        loop {
            match rx.recv_timeout(Duration::from_millis(20)) {
                Ok(msg) => {
                    let _work = crate::sys::work();
                    stale |= self.apply(msg);
                    // Everything else that is waiting, but the player's view comes first.
                    let from = Instant::now();
                    while from.elapsed() < Duration::from_millis(20) {
                        let Ok(msg) = rx.try_recv() else { break };
                        stale |= self.apply(msg);
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            let eye = *self.eye.lock().unwrap();
            let at = eye.map(|v| (v / 16.0).floor() as i32);
            if Some(at) != last_at || (stale && last_look.elapsed() >= LOOK_EVERY) {
                let _work = crate::sys::work();
                stale = self.look(at);
                (last_at, last_look) = (Some(at), Instant::now());
            }
        }
    }

    /// Applies one message; true if what can be seen may have changed.
    fn apply(&mut self, msg: ToMesher) -> bool {
        match msg {
            ToMesher::Chunk(x, z, mut column) => {
                let kinds = self.world.read().unwrap().kinds.clone();
                column.look_through_all(&kinds);
                self.serial += 1;
                let sections = (0..column.sections())
                    .map(|s| {
                        let has_blocks = column.has_blocks(s);
                        Section { sight: column.sight(s), has_blocks, dirty: has_blocks, busy: false }
                    })
                    .collect();
                let chunk = Chunk { arrived: Instant::now(), serial: self.serial, min_y: column.min_y, sections };
                self.world.write().unwrap().columns.insert(x, z, column);
                let mut work = self.work.0.lock().unwrap();
                if work.chunks().insert(x, z, chunk).is_some() {
                    let _ = self.tx.send(FromMesher::Forget(x, z));
                }
                for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                    Self::touch_chunk(&mut work, x + dx, z + dz, u64::MAX);
                }
                true
            }
            ToMesher::Forget(x, z) => {
                self.world.write().unwrap().columns.remove(x, z);
                let mut work = self.work.0.lock().unwrap();
                work.chunks().remove(x, z);
                let _ = self.tx.send(FromMesher::Forget(x, z));
                true
            }
            ToMesher::Reset => {
                self.world.write().unwrap().columns = Grid::new();
                let mut work = self.work.0.lock().unwrap();
                work.chunks = None;
                work.todo.clear();
                let _ = self.tx.send(FromMesher::Clear);
                true
            }
            ToMesher::Blocks(list) => {
                let mut look = false;
                // A few hundred at a time: the game waits for the world meanwhile.
                for (n, part) in list.chunks(400).enumerate() {
                    if n > 0 {
                        std::thread::sleep(Duration::from_millis(2));
                    }
                    let mut world = self.world.write().unwrap();
                    let changed = world.set_blocks(part);
                    let now: Vec<(Key, Sight, bool)> = changed.iter().filter_map(|&[x, s, z]| world.columns.get(x, z).filter(|_| s >= 0).map(|c| ([x, s, z], c.sight(s as usize), c.has_blocks(s as usize)))).collect();
                    drop(world);
                    let mut work = self.work.0.lock().unwrap();
                    for (key, sight, has_blocks) in now {
                        let Some(s) = work.section(key) else { continue };
                        look |= s.sight != sight || s.has_blocks != has_blocks;
                        // One that has just been emptied is meshed once more, to nothing.
                        let was = s.has_blocks;
                        (s.sight, s.has_blocks) = (sight, has_blocks);
                        // What the player does shows at once: ahead of everything else.
                        if (has_blocks || was) && !s.dirty {
                            s.dirty = true;
                            work.todo.push(key);
                        }
                    }
                    self.work.1.notify_all();
                }
                look
            }
            ToMesher::Light(x, z, layers) => {
                // A light layer shows in its own section and the ones above and below (the first
                // layer is below the world).
                let mut sections = 0u64;
                for (i, (sky, block)) in layers.iter().enumerate().take(62) {
                    if sky.is_some() || block.is_some() {
                        sections |= (0b111u64 << i) >> 2;
                    }
                }
                let mut world = self.world.write().unwrap();
                let Some(c) = world.columns.get_mut(x, z) else { return false };
                c.apply_light(layers);
                drop(world);
                let mut work = self.work.0.lock().unwrap();
                for (dx, dz) in [(0, 0), (1, 0), (-1, 0), (0, 1), (0, -1)] {
                    Self::touch_chunk(&mut work, x + dx, z + dz, sections);
                }
                true
            }
            ToMesher::Biomes(colors) => {
                self.world.write().unwrap().biomes = colors;
                let mut work = self.work.0.lock().unwrap();
                for (_, chunk) in work.chunks().iter_mut() {
                    for s in &mut chunk.sections {
                        s.dirty = s.has_blocks;
                    }
                }
                true
            }
        }
    }

    /// Sections of a chunk (a bit each) that have to be meshed again when they are next seen.
    fn touch_chunk(work: &mut Work, x: i32, z: i32, sections: u64) {
        let Some(chunk) = work.chunks().get_mut(x, z) else { return };
        for (i, s) in chunk.sections.iter_mut().enumerate() {
            s.dirty |= s.has_blocks && sections >> i.min(63) & 1 != 0;
        }
    }

    /// Works out what can be seen from the section at `at`, tells the render loop, and gives the
    /// workers the ones without a mesh. True if some of them had to wait for neighbours.
    ///
    /// The walk is SectionOcclusionGraph's: outward from the eye's section, never back the way it
    /// came, through a section only between faces that see each other in it.
    fn look(&mut self, [ex, ey, ez]: [i32; 3]) -> bool {
        // Opposites differ in the lowest bit: up, down, east, west, south, north.
        const DIRS: [[i32; 3]; 6] = [[0, 1, 0], [0, -1, 0], [1, 0, 0], [-1, 0, 0], [0, 0, 1], [0, 0, -1]];
        let mut work = self.work.0.lock().unwrap();
        let work = &mut *work;
        let r = self.view_distance.load(Ordering::Relaxed) + 1;
        let side = 2 * r + 1;
        let chunks = work.chunks.get_or_insert_with(Grid::new);
        let Some(home) = chunks.get(ex, ez) else {
            let _ = self.tx.send(FromMesher::Visible(Vec::new(), Vec::new()));
            return true;
        };
        let (height, min_y) = (home.sections.len() as i32, home.min_y >> 4);
        self.seen.clear();
        self.seen.resize((side * side * height) as usize, Reached::default());
        let place = |x: i32, y: i32, z: i32| ((y * side + z - ez + r) * side + x - ex + r) as usize;
        // From above or below the world, look in through its end.
        let start = [ex, (ey - min_y).clamp(0, height - 1), ez];
        self.seen[place(start[0], start[1], start[2])] = Reached { entered: 0x80, taken: 0 };
        let mut queue = vec![start];
        let mut next = 0;
        while let Some(&[x, y, z]) = queue.get(next) {
            next += 1;
            let here = self.seen[place(x, y, z)];
            let sight = chunks.get(x, z).and_then(|c| c.sections.get(y as usize)).map_or(OPEN, |s| s.sight);
            // The faces seen from any of those it was entered by.
            let out = if here.entered & 0x80 != 0 {
                0x3F
            } else {
                (0..6).filter(|f| here.entered & 1 << f != 0).fold(0, |m, f| m | sight[f])
            };
            for (d, [dx, dy, dz]) in DIRS.into_iter().enumerate() {
                if out & 1 << d == 0 || here.taken & 1 << (d ^ 1) != 0 {
                    continue;
                }
                let (nx, ny, nz) = (x + dx, y + dy, z + dz);
                if ny < 0 || ny >= height || (nx - ex).abs() > r || (nz - ez).abs() > r || !chunks.contains(nx, nz) {
                    continue;
                }
                let n = &mut self.seen[place(nx, ny, nz)];
                if n.entered == 0 {
                    n.taken = here.taken | 1 << d;
                    queue.push([nx, ny, nz]);
                }
                // Going up enters by the bottom face.
                if n.entered & 0x80 == 0 {
                    n.entered |= 1 << (d ^ 1);
                }
            }
        }
        let mut open: std::collections::HashMap<(i32, i32), u64> = std::collections::HashMap::new();
        for [x, y, z] in &queue {
            *open.entry((*x, *z)).or_default() |= 1 << (*y).min(63);
        }
        // Ahead of the walk's order: edits the workers haven't taken yet.
        let mut waiting = false;
        work.todo.clear();
        queue.retain(|&[x, y, z]| {
            let Some(chunk) = chunks.get(x, z) else { return false };
            let s = &chunk.sections[y as usize];
            if s.has_blocks && s.dirty {
                let ready = chunk.arrived.elapsed() >= NEIGHBOUR_WAIT
                    || [(1, 0), (-1, 0), (0, 1), (0, -1)].iter().all(|(dx, dz)| chunks.contains(x + dx, z + dz));
                if ready {
                    work.todo.push([x, y, z]);
                }
                waiting |= !ready;
            }
            s.has_blocks
        });
        work.todo.reverse();
        let _ = self.tx.send(FromMesher::Visible(queue, open.into_iter().collect()));
        self.work.1.notify_all();
        waiting
    }
}

/// A worker: takes sections and meshes them.
fn work((shared, more): &(Mutex<Work>, Condvar), world: &RwLock<World>, tx: &Sender<FromMesher>, models: Arc<Models>) {
    place(Core::Workers, 20);
    let mut mesher = SectionMesher::new(models);
    let mut work = shared.lock().unwrap();
    loop {
        let Some(key) = work.todo.pop() else {
            work = more.wait(work).unwrap();
            continue;
        };
        let [x, y, z] = key;
        let Some((serial, min_y)) = work.chunks().get(x, z).map(|c| (c.serial, c.min_y)) else { continue };
        match work.section(key) {
            Some(s) if s.dirty && !s.busy => (s.dirty, s.busy) = (false, true),
            // Done already, or the other worker is on it and will see that it changed.
            _ => continue,
        }
        drop(work);

        let at_work = crate::sys::work();
        let started = Instant::now();
        let any = {
            let world = world.read().unwrap();
            mesher.set_biomes(world.biomes.clone());
            world.copy_section(x, z, y, &mut mesher.cells)
        };
        mesher.fixtures.clear();
        let mesh = if any { mesher.mesh([(x * 16) as f32, (min_y + y * 16) as f32, (z * 16) as f32]) } else { None };
        let took = started.elapsed();
        drop(at_work);

        work = shared.lock().unwrap();
        work.meshed += 1;
        work.time += took;
        if work.meshed == 500 {
            crate::say!("meshing {:.2} ms a section", work.time.as_secs_f64() * 1000.0 / 500.0);
            (work.meshed, work.time) = (0, Duration::ZERO);
        }
        // The chunk may be gone, or another in its place.
        if work.chunks().get(x, z).is_none_or(|c| c.serial != serial) {
            continue;
        }
        if tx.send(FromMesher::Section(key, mesh, mesher.fixtures.clone())).is_err() {
            return;
        }
        if let Some(s) = work.section(key) {
            s.busy = false;
            if s.dirty {
                work.todo.push(key);
            }
        }
    }
}
