//! The player's own hand: how it swings, sways with the view, dips when the item changes and bobs
//! with the walk (ItemInHandRenderer, ClientAvatarState and GameRenderer, through Horizon's ports).

use horizon_mobs::spear::{self, Kinetic};

use crate::math::Place;

/// How an item in use is held.
#[derive(Clone, Copy, PartialEq)]
pub enum Using {
    No,
    /// Eaten or drunk: ticks left and how long it takes.
    Eat(f32, f32),
    /// A bow: ticks drawn.
    Bow(f32),
    /// A trident, a crossbow: ticks drawn.
    Spear(f32),
    Crossbow(f32),
    /// A spear held out: ticks.
    Lance(f32),
    /// A riptide spins its bearer.
    Spin,
    /// A brush: ticks left of its two hundred.
    Brush(f32),
    /// Held up some other way.
    Other,
}

/// How the arm moves: whose, whether it is a jab, and for how many ticks (`LivingEntity.SwingDescription`).
#[derive(Clone, Copy, PartialEq)]
pub struct Swing {
    pub off: bool,
    pub stab: bool,
    pub takes: i32,
}

/// What is in a hand, as far as how it is held goes.
#[derive(Clone, Copy, Default)]
pub struct Held {
    pub spear: Option<Kinetic>,
    /// A crossbow that is loaded.
    pub loaded: bool,
}

#[derive(Default)]
pub struct Hand {
    height: [f32; 2],
    /// The item shown: it changes while the hand is down.
    pub shown: Option<i32>,
    /// A swing, and ticks into it.
    swing: Option<(Swing, i32)>,
    along: [f32; 2],
    began: bool,
    /// Ticks since the last blow, and since the last that hit nothing (the hand dips).
    rest: f32,
    still: f32,
    held: Option<i32>,
    /// Ticks since a spear held out last met somebody.
    met: f32,
    /// The other hand's item, and how far up it is.
    pub shown_off: Option<i32>,
    height_off: [f32; 2],
    /// How far walked, and how much the walk shows.
    walked: [f32; 2],
    bob: [f32; 2],
    /// The view the hand lags behind: pitch and yaw in degrees.
    lag: [[f32; 2]; 2],
    /// Ticks since being hurt, and from where.
    hurt: f32,
    hurt_from: f32,
    /// Ticks the player has been dead (LivingEntity.deathTime), if dead.
    death: Option<u32>,
}

/// Player.getCurrentItemAttackStrengthDelay: ticks to full strength, as a float from a double.
fn delay(speed: f32) -> f32 {
    ((1.0 / f64::from(speed)) * 20.0) as f32
}

/// FirstPersonHandsAndItems.evaluateWhichHandsToRender: whether the main and the off hand are drawn.
/// `bows`: a bow or a crossbow is in either hand. `using`: the hand in use (0 main, 1 off) and whether its
/// item is a bow or a crossbow. `charged`: a crossbow loaded in the main and the off hand.
pub fn hands_shown(bows: bool, using: Option<(i32, bool)>, charged: [bool; 2]) -> [bool; 2] {
    if !bows {
        return [true; 2];
    }
    match using {
        Some((hand, true)) => [hand == 0, hand != 0],
        Some((hand, false)) => [true, !(hand == 0 && charged[1])],
        None => [true, !charged[0]],
    }
}

fn between(a: [f32; 2], t: f32) -> f32 {
    a[0] + (a[1] - a[0]) * t
}

/// renderPlayerArm. `f`: 1 on the right, -1 on the left.
fn arm(low: f32, a: f32, f: f32) -> Place {
    let (root, pi) = (a.sqrt(), core::f32::consts::PI);
    Place::all(&[
        Place::moved(f * (-0.3 * (root * pi).sin() + 0.64), 0.4 * (root * pi * 2.0).sin() - 0.6 - low * 0.6, -0.4 * (a * pi).sin() - 0.72),
        Place::turned(1, f * 45.0),
        Place::turned(1, f * (root * pi).sin() * 70.0),
        Place::turned(2, f * (a * a * pi).sin() * -20.0),
        Place::moved(-f, 3.6, 3.5),
        Place::turned(2, f * 120.0),
        Place::turned(0, 200.0),
        Place::turned(1, f * -135.0),
        Place::moved(f * 5.6, 0.0, 0.0),
    ])
}

impl Hand {
    /// LivingEntity.SwingState.startIfAble.
    pub fn swing(&mut self, s: Swing) {
        if self.swing.is_some_and(|(old, t)| t > 0 && t <= old.takes / 2) {
            return;
        }
        if self.swing.map(|o| o.0) != Some(s) {
            self.along = [0.0; 2];
        }
        self.swing = Some((s, 0));
        self.began = true;
    }

    /// The swing that has just begun, once.
    pub fn struck_now(&mut self) -> Option<Swing> {
        self.swing.filter(|_| std::mem::take(&mut self.began)).map(|s| s.0)
    }

    /// A spear held out has met somebody.
    pub fn meets(&mut self) -> bool {
        let new = self.met > 10.0;
        if new {
            self.met = 0.0;
        }
        new
    }

    /// A blow: the next is weaker until the hand has rested.
    pub fn struck(&mut self, nothing: bool) {
        self.rest = 0.0;
        if nothing {
            self.still = 0.0;
        }
    }

    /// The item was used up or placed: the hand dips.
    /// ItemInHandRenderer.itemUsed: the hand dips and comes back.
    pub fn used(&mut self, hand: i32) {
        if hand == 0 { self.height[1] = 0.0 } else { self.height_off[1] = 0.0 }
    }

    pub fn hurt(&mut self, from: f32) {
        (self.hurt, self.hurt_from) = (10.0, from);
    }

    /// LivingEntity.tickDeath: a tick of being dead. The view bob has no pace then (AbstractClientPlayer.updateBob).
    pub fn dies(&mut self) {
        self.death = Some(self.death.map_or(1, |d| d.saturating_add(1)));
        self.bob = [self.bob[1], self.bob[1] * 0.6];
    }

    /// The player is alive: deathTime starts over.
    pub fn lives(&mut self) {
        self.death = None;
    }

    /// CameraEntityRenderState.deathTime, with the partial tick, while dead.
    pub fn death_time(&self, t: f32) -> Option<f32> {
        self.death.map(|d| d as f32 + t)
    }

    /// Player.getAttackStrengthScale.
    pub fn ready(&self, speed: f32, t: f32) -> f32 {
        ((self.rest + t) / delay(speed)).clamp(0.0, 1.0)
    }

    /// LivingEntity.handleDamageEvent: hurt again at once, from where it last was (Player.hurtDir is only
    /// set by animateHurt).
    pub fn hurt_now(&mut self) {
        self.hurt = 10.0;
    }

    #[allow(clippy::too_many_arguments)]
    pub fn tick(&mut self, held: Option<i32>, off: Option<i32>, speed: f32, velocity: [f64; 3], moved: f64, on_ground: bool, view: [f32; 2], busy: bool) {
        self.rest += 1.0;
        self.still += 1.0;
        if held != self.held {
            self.held = held;
            (self.rest, self.still) = (0.0, 0.0);
        }
        self.met += 1.0;
        self.along[0] = self.along[1];
        self.along[1] = self.swing.map_or(0.0, |(s, t)| if t > s.takes { 0.0 } else { (t as f32 / s.takes.max(1) as f32).min(1.0) });
        self.swing = self.swing.map(|(s, t)| (s, t + 1)).filter(|(s, t)| *t <= s.takes + 1);
        // Up to where the blow's strength says, down while the item changes.
        self.height[0] = self.height[1];
        let strength = ((self.still + 1.0) / delay(speed)).clamp(0.0, 1.0);
        let goal = if self.shown == held && !busy { strength * strength * strength } else { 0.0 };
        self.height[1] += (goal - self.height[1]).clamp(-0.4, 0.4);
        // Whether or not the hands are busy, an item that has dipped is swapped.
        if self.height[1] < 0.1 {
            self.shown = held;
        }
        self.height_off[0] = self.height_off[1];
        let goal = if self.shown_off == off && !busy { 1.0 } else { 0.0 };
        self.height_off[1] += f32::clamp(goal - self.height_off[1], -0.4, 0.4);
        if self.height_off[1] < 0.1 {
            self.shown_off = off;
        }
        self.walked = [self.walked[1], self.walked[1] + moved as f32 * 0.6];
        let pace = if on_ground { ((velocity[0] * velocity[0] + velocity[2] * velocity[2]).sqrt() as f32).min(0.1) } else { 0.0 };
        self.bob = [self.bob[1], self.bob[1] + (pace - self.bob[1]) * 0.4];
        self.lag[0] = self.lag[1];
        for i in 0..2 {
            let off = (view[i] - self.lag[1][i] + 180.0).rem_euclid(360.0) - 180.0;
            self.lag[1][i] += off * 0.5;
        }
        self.hurt = (self.hurt - 1.0).max(0.0);
    }

    /// How the view shakes: hurt, and walking (GameRenderer.bobHurt and bobView).
    /// `tilt`: how much of a blow's shaking is wanted.
    pub fn shake(&self, t: f32, bobbing: bool, tilt: f32) -> Place {
        let mut m = Place::HERE;
        // GameRenderer.bobHurt: the view falls over as the player dies, before the hurt shake.
        if let Some(time) = self.death_time(t) {
            m = Place::turned(2, 40.0 - 8000.0 / (time.min(20.0) + 200.0));
        }
        if self.hurt > 0.0 {
            let h = ((self.hurt - t) / 10.0).max(0.0);
            let h = (h * h * h * h * core::f32::consts::PI).sin();
            m = Place::all(&[m, Place::turned(1, -self.hurt_from), Place::turned(2, -h * 14.0 * tilt), Place::turned(1, self.hurt_from)]);
        }
        if bobbing {
            let walk = -(self.walked[1] + (self.walked[1] - self.walked[0]) * t) * core::f32::consts::PI;
            let bob = between(self.bob, t);
            m = Place::all(&[
                m,
                Place::moved(walk.sin() * bob * 0.5, -(walk.cos() * bob).abs(), 0.0),
                Place::turned(2, walk.sin() * bob * 3.0),
                Place::turned(0, ((walk - 0.2).cos() * bob).abs() * 5.0),
            ]);
        }
        m
    }

    /// The hand's own space: shaken with the view, and a little behind it.
    pub fn space(&self, t: f32, view: [f32; 2], bobbing: bool, tilt: f32) -> Place {
        let behind = |i: usize| (view[i] - between([self.lag[0][i], self.lag[1][i]], t) + 180.0).rem_euclid(360.0) - 180.0;
        Place::all(&[self.shake(t, bobbing, tilt), Place::turned(0, behind(0) * 0.1), Place::turned(1, behind(1) * 0.1)])
    }

    /// Where the empty arm is (renderPlayerArm).
    pub fn arm(&self, t: f32) -> Place {
        arm(1.0 - between(self.height, t), self.blow(false, t), 1.0)
    }

    /// Where a map held in both hands is, and both arms, right and left (renderTwoHandedMap).
    /// `pitch`: how far down the player looks, in degrees.
    pub fn map(&self, t: f32, pitch: f32) -> (Place, [Place; 2]) {
        let (low, a) = (1.0 - between(self.height, t), self.blow(false, t));
        let pi = core::f32::consts::PI;
        let tilt = (1.0 - pitch / 45.0 + 0.1).clamp(0.0, 1.0);
        let tilt = 0.5 - (tilt * pi).cos() * 0.5;
        let base = Place::all(&[
            Place::moved(0.0, (a * pi).sin() * 0.1, -0.4 * (a.sqrt() * pi).sin()),
            Place::moved(0.0, 0.04 - low * 1.2 - tilt * 0.5, -0.72),
            Place::turned(0, tilt * -85.0),
        ]);
        let arm = |f: f32| Place::all(&[base, Place::turned(1, 90.0), Place::turned(1, 92.0), Place::turned(0, 45.0), Place::turned(2, f * -41.0), Place::moved(f * 0.3, -1.1, 0.45)]);
        (Place::all(&[base, Place::turned(0, (a.sqrt() * pi).sin() * 20.0), Place::scaled(2.0, 2.0, 2.0)]), [arm(1.0), arm(-1.0)])
    }

    /// Where a map held in one hand is, and its arm (renderOneHandedMap).
    pub fn small_map(&self, t: f32, left: bool) -> (Place, Place) {
        let height = if left { self.height_off } else { self.height };
        let (low, a) = (1.0 - between(height, t), self.blow(left, t));
        let (f, pi) = (if left { -1.0 } else { 1.0 }, core::f32::consts::PI);
        let (root, over) = (a.sqrt(), Place::moved(f * 0.125, -0.125, 0.0));
        let x = (root * pi).sin();
        let map = Place::all(&[
            over,
            Place::moved(f * 0.51, -0.08 - low * 1.2, -0.75),
            Place::moved(f * -0.5 * x, 0.4 * (root * pi * 2.0).sin() - 0.3 * x, -0.3 * (a * pi).sin()),
            Place::turned(0, x * -45.0),
            Place::turned(1, f * x * -30.0),
        ]);
        (map, Place::all(&[over, Place::turned(2, f * 10.0), arm(low, a, f)]))
    }

    /// How far a hand is into a swing: one begun anew goes on from there.
    fn blow(&self, off: bool, t: f32) -> f32 {
        if self.swing.is_some_and(|s| s.0.off != off) || self.swing.is_none() && self.along == [0.0; 2] {
            return 0.0;
        }
        let [a, b] = self.along;
        let v = between([a, if b < a { b + 1.0 } else { b }], t);
        if v >= 1.0 { v - 1.0 } else { v }
    }

    /// Where the item in a hand is, before its own pose (submitArmWithItem).
    pub fn item(&self, t: f32, using: Using, held: Held, left: bool) -> Place {
        let height = if left { self.height_off } else { self.height };
        // Only the main hand holds a loaded crossbow to the middle.
        let held = if left { Held { loaded: false, ..held } } else { held };
        let place = self.place((1.0 - between(height, t)) * if held.spear.is_some() { 1.95 } else { 1.0 }, self.blow(left, t), t, using, held, left);
        let mirror = Place::scaled(-1.0, 1.0, 1.0);
        if left { Place::all(&[mirror, place, mirror]) } else { place }
    }

    fn place(&self, low: f32, a: f32, t: f32, using: Using, held: Held, left: bool) -> Place {
        let pi = core::f32::consts::PI;
        let at = |low: f32| Place::moved(0.56, -0.52 - low * 0.6, -0.72);
        match using {
            // applyEatTransform, then applyItemArmTransform with the equip height. The tick of use that
            // begins is already counted in Java by the time it is drawn, so one fewer is left here.
            Using::Eat(left, whole) => {
                let time = left - t;
                let part = time / whole;
                let jog = if part < 0.8 { ((time / 4.0 * pi).cos() * 0.1).abs() } else { 0.0 };
                let near = 1.0 - f64::from(part).powf(27.0) as f32;
                Place::all(&[Place::moved(near * 0.6, near * -0.5 + jog, 0.0), Place::turned(1, near * 90.0), Place::turned(0, near * 10.0), Place::turned(2, near * 30.0), at(low)])
            }
            // The draw is `useDuration - (remaining - partial + 1)`: ticks used, less one, and the partial tick.
            Using::Bow(drawn) => {
                let drawn = drawn + t;
                let p = drawn / 20.0;
                let power = ((p * p + p * 2.0) / 3.0).min(1.0);
                let shake = if power > 0.1 { ((drawn - 0.1) * 1.3).sin() * (power - 0.1) * 0.004 } else { 0.0 };
                Place::all(&[
                    at(low),
                    Place::moved(-0.278_568_2, 0.183_443_87, 0.157_315_31),
                    Place::turned(0, -13.935),
                    Place::turned(1, 35.3),
                    Place::turned(2, -9.785),
                    Place::moved(0.0, shake, power * 0.04),
                    Place::scaled(1.0, 1.0, 1.0 + power * 0.2),
                    Place::turned(1, -45.0),
                ])
            }
            Using::Spear(drawn) => {
                let drawn = drawn + t;
                let p = (drawn / 10.0).min(1.0);
                let shake = if p > 0.1 { ((drawn - 0.1) * 1.3).sin() * (p - 0.1) * 0.004 } else { 0.0 };
                Place::all(&[
                    at(low),
                    Place::moved(-0.5, 0.7, 0.1),
                    Place::turned(0, -55.0),
                    Place::turned(1, 35.3),
                    Place::turned(2, -9.785),
                    Place::moved(0.0, shake, p * 0.2),
                    Place::scaled(1.0, 1.0, 1.0 + p * 0.2),
                    Place::turned(1, -45.0),
                ])
            }
            // `drawn` is in 25ths of the charge; the partial tick is added as for the full-length charge.
            Using::Crossbow(drawn) => {
                let drawn = drawn + t;
                let p = (drawn / 25.0).min(1.0);
                let shake = if p > 0.1 { ((drawn - 0.1) * 1.3).sin() * (p - 0.1) * 0.004 } else { 0.0 };
                Place::all(&[
                    at(low),
                    Place::moved(-0.478_568_2, -0.094_387, 0.057_315_31),
                    Place::turned(0, -11.935),
                    Place::turned(1, 65.3),
                    Place::turned(2, -9.785),
                    Place::moved(0.0, shake, p * 0.04),
                    Place::scaled(1.0, 1.0, 1.0 + p * 0.2),
                    Place::turned(1, -45.0),
                ])
            }
            Using::Lance(ticks) => match &held.spear {
                Some(k) => Place::all(&[at(0.0), spear::first_person_use(k, self.met + t, ticks, true).into()]),
                None => at(0.0),
            },
            Using::Spin => Place::all(&[at(low), Place::moved(-0.4, 0.8, 0.3), Place::turned(1, 65.0), Place::turned(2, -85.0)]),
            // applyItemArmTransform, then applyBrushTransform. The left arm is written out in Java, so it is
            // given here as it comes out of the mirror `item` puts around it.
            Using::Brush(remaining) => {
                let cycle = remaining % 10.0 - t + 1.0;
                let swing = -15.0 + 75.0 * ((1.0 - cycle / 10.0) * 2.0 * pi).cos();
                if left {
                    Place::all(&[at(low), Place::moved(-0.1, 0.83, 0.35), Place::turned(0, -80.0), Place::turned(1, 90.0), Place::turned(0, swing), Place::moved(0.3, 0.22, 0.35)])
                } else {
                    Place::all(&[at(low), Place::moved(-0.25, 0.22, 0.35), Place::turned(0, -80.0), Place::turned(1, 90.0), Place::turned(0, swing)])
                }
            }
            Using::Other => at(low),
            Using::No if held.spear.is_some() && self.swing.is_some_and(|s| s.0.stab) => Place::all(&[at(low), spear::first_person_attack(a, true).into()]),
            Using::No => {
                let root = a.sqrt();
                // A loaded crossbow is held to the middle.
                let aside = if held.loaded && a < 0.001 { Place::all(&[Place::moved(-0.641_864, 0.0, 0.0), Place::turned(1, 10.0)]) } else { Place::HERE };
                Place::all(&[
                    at(low),
                    Place::moved(-0.4 * (root * pi).sin(), 0.2 * (root * pi * 2.0).sin(), -0.2 * (a * pi).sin()),
                    Place::turned(1, 45.0 - (a * a * pi).sin() * 20.0),
                    Place::turned(2, (root * pi).sin() * -20.0),
                    Place::turned(0, (root * pi).sin() * -80.0),
                    Place::turned(1, -45.0),
                    aside,
                ])
            }
        }
    }
}

/// Where an item that has saved its bearer is: ten blocks out, near and back, turning.
pub fn activated(age: f32, off: [f32; 2]) -> Place {
    let t = age / 40.0;
    let curve = ((((10.25 * t - 24.95) * t + 25.5) * t - 13.8) * t + 4.0) * t;
    let way = curve * core::f32::consts::PI;
    let swing = (way * 2.0).sin().abs();
    let rock = 6.0 * (t * 8.0).cos();
    Place::all(&[
        Place::moved(off[0] * 0.3 * 16.0 / 9.0 * swing, off[1] * 0.3 * swing, -10.0 + 9.0 * way.sin()),
        Place::scaled(0.8, 0.8, 0.8),
        Place::turned(1, 900.0 * way.sin().abs()),
        Place::turned(0, rock),
        Place::turned(2, rock),
    ])
}
