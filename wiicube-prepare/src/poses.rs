//! Every mob's animation with the game's own models: nothing it does may panic or end up nowhere.

use std::path::PathBuf;

use horizon_mobs::data::Value as Says;
use horizon_mobs::keyframes::{Channel, Keyframe, Target};
use horizon_mobs::mob::Around;
use horizon_mobs::{Animation, Animations, Key, Mob, MobEvent, Poses, species, stance, sync};
use serde_json::Value;

type Parts = Vec<(Key, [f32; 9], Option<usize>)>;

fn parts(p: &Value, name: &str, parent: Option<usize>, out: &mut Parts) {
    let me = out.len();
    out.push((name.into(), std::array::from_fn(|i| p["pose"][i].as_f64().unwrap() as f32), parent));
    for (n, c) in p["children"].as_object().into_iter().flatten() {
        parts(c, n, Some(me), out);
    }
}

fn animations(data: &Value) -> Animations {
    let three = |v: &Value| std::array::from_fn(|i| v[i].as_f64().unwrap() as f32);
    let channel = |bone: &str, c: &Value| Channel {
        bone: bone.into(),
        target: [Target::Position, Target::Rotation, Target::Scale][["position", "rotation", "scale"].iter().position(|t| c["target"] == *t).unwrap()],
        keyframes: c["keyframes"].as_array().unwrap().iter().map(|k| Keyframe { time: k[0].as_f64().unwrap() as f32, pre: three(&k[1]), post: three(&k[2]), smooth: k[3] == "catmullrom" }).collect(),
    };
    let one = |(name, a): (&String, &Value)| Animation {
        name: name.as_str().into(),
        length: a["length"].as_f64().unwrap() as f32,
        looping: a["looping"] == true,
        channels: a["bones"].as_object().unwrap().iter().flat_map(|(b, l)| l.as_array().unwrap().iter().map(|c| channel(b, c)).collect::<Vec<_>>()).collect(),
    };
    Animations::new(data["animations"].as_object().unwrap().iter().map(one).collect())
}

#[test]
fn every_mob_can_be_posed() {
    let at = std::env::var("HORIZON_RESOURCES").map(PathBuf::from).unwrap_or_default();
    let Some(models) = crate::read_json(&at.join("entity-models.json")) else {
        println!("no HORIZON_RESOURCES: nothing to pose");
        return;
    };
    let all = animations(&crate::read_json(&at.join("mob-data.json")).unwrap());
    let mut poses = Poses::default();
    for (name, _, _) in species::ALL {
        let (_, model, _) = crate::species::SPECIES.iter().find(|s| s.0 == name).unwrap();
        // Everything it is ever drawn with, its layers too.
        let keys: Vec<&String> = models.as_object().unwrap().keys().filter(|k| k.trim_start_matches("minecraft:").split(['#', '_']).next() == model.split('_').next()).collect();
        for baby in [false, true] {
            for seed in 0..12 {
                let mut m = Mob::new(seed + 5, name, [0.6, 1.8], [10.0, 64.0, -3.0], 30.0, 40.0, 10.0).unwrap();
                m.health = 10.0;
                if let (true, Some(slot)) = (baby, horizon_mobs::data::baby_slot(m.species())) {
                    horizon_mobs::data::apply(&mut m, slot, Says::Bool(true));
                }
                m.extra.hands = [[None, Some("minecraft:bow"), Some("minecraft:crossbow"), Some("minecraft:trident")][seed as usize % 4], None];
                let mut events: Vec<MobEvent> = Vec::new();
                for t in 0..160 {
                    let x = 10.0 + if seed % 3 == 0 { 0.0 } else { f64::from(t) * 0.15 };
                    let around = Around { position: [x, 64.0 + f64::from(t % 9) * 0.02, -3.0].into(), in_water: seed % 2 == 0, rain: seed == 3, game_time: 1000 + i64::from(t), vehicle: (seed == 7).then_some((10.0, 20.0)), own: None, nether: seed == 4, thunder: seed == 5 };
                    m.tick(&around, &mut events);
                    match t {
                        20 => m.swing(seed % 2 == 1),
                        30 => m.look(200.0, -40.0),
                        31 => m.look_head(-100.0),
                        _ => {}
                    }
                    if t % 10 == 5 {
                        // Anything the server may say, in any slot.
                        let (slot, n) = (8 + (t / 10 + seed) as u8 % 16, t / 10 + seed);
                        for v in [Says::Byte(1 << (n % 7)), Says::Int(n % 8), Says::Bool(n % 2 == 0), Says::Long(i64::from(n) * 100)] {
                            if slot != 9 {
                                horizon_mobs::data::apply(&mut m, slot, v);
                            }
                        }
                        horizon_mobs::data::apply(&mut m, 6, Says::Int(n % 18));
                        sync::entity_event(&mut m, (t + seed) as u8);
                    }
                    if t == 140 {
                        horizon_mobs::data::apply(&mut m, 9, Says::Float(0.0));
                    }
                    if t % 7 != 0 {
                        continue;
                    }
                    let base = stance::base_transform_at(&m, 0.3, glam::Mat4::IDENTITY);
                    assert!(base.is_finite(), "{name} stands nowhere at {t}: {base:?}");
                    for key in &keys {
                        let mut list = Parts::new();
                        parts(&models[key.as_str()], "root", None, &mut list);
                        poses.reset(list.iter().map(|p| (p.0, p.1)));
                        horizon_mobs::pose(&m, 0.3, &all, &mut poses);
                        for i in 0..list.len() {
                            assert!(poses.at(i).iter().all(|v| v.is_finite()), "{name} as {key}, part {i} at {t}: {:?}", poses.at(i));
                        }
                    }
                }
            }
        }
    }
}
