//! What a place sounds and feels like by itself: its biome's loop and odd noises, the cave sounds that
//! come after a while in the dark (BiomeAmbientSoundsHandler), what drifts in its air, and its music.

use crate::math::Random;
use crate::pack::Biome;
use crate::particles::Particles;
use crate::sound::{Cue, What};
use crate::world::World;

#[derive(Default)]
pub struct Ambience {
    /// How long it has been dark: at 1 something is heard.
    mood: f32,
}

impl Ambience {
    pub fn tick(&mut self, eye: [f32; 3], world: &World, biome: Option<&Biome>, particles: &mut Particles, cues: &mut Vec<Cue>) {
        let c = eye.map(|v| v.floor() as i32);
        let near = |r: &mut Random, reach: i32| -> [i32; 3] { std::array::from_fn(|i| c[i] + r.below(reach * 2 + 1) - reach) };
        let nether = biome.filter(|b| !b.mood.is_empty());
        if let Some(b) = biome {
            if !b.addition.is_empty() && particles.random.float() < 0.0111 {
                cues.push(Cue { what: What::Named(b.addition.clone()), at: None, volume: 1.0, pitch: 1.0, source: 8 });
            }
            // Level.animateTick samples 667 places within 16 blocks and as many within 32; this, those
            // near enough to be seen well.
            let many = 260.0 * b.drifts.1;
            let many = many as usize + usize::from(particles.random.float() < many.fract());
            for _ in 0..many {
                let at = near(&mut particles.random, 15);
                if world.state(at[0], at[1], at[2]) == Some(0) {
                    let p = at.map(|v| f64::from(v) + f64::from(particles.random.float()));
                    particles.spawn(b.drifts.0, p, [0.0; 3], None);
                }
            }
        }
        let at = near(&mut particles.random, 8);
        let (sky, block) = world.light_at(at[0], at[1], at[2]).unwrap_or((15, 0));
        self.mood -= if sky > 0 { f32::from(sky) / 15.0 * 0.001 } else { (f32::from(block) - 1.0) / 6000.0 };
        if self.mood < 1.0 {
            self.mood = self.mood.max(0.0);
            return;
        }
        // From the dark place's way, two blocks nearer than it is.
        let d: [f64; 3] = std::array::from_fn(|i| f64::from(at[i]) + 0.5 - f64::from(eye[i]));
        let far = d.iter().map(|v| v * v).sum::<f64>().sqrt().max(0.1);
        let from = std::array::from_fn(|i| f64::from(eye[i]) + d[i] / far * (far + 2.0));
        cues.push(Cue { what: What::Named(nether.map_or("ambient.cave".into(), |b| b.mood.clone())), at: Some(from), volume: 1.0, pitch: 1.0, source: 8 });
        self.mood = 0.0;
    }
}
