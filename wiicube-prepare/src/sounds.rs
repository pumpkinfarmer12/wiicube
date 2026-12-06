//! `sounds.pack`: every sound event with the files it picks from, and the files as they are (Ogg
//! Vorbis). The app reads a file when it is first heard.
//!
//! ```text
//! "HZWS", version u32 (1)
//! events u32, by protocol id, then those only `sounds.json` knows; each: name, choices u8, each:
//!   file u16, weight u8, volume f32, pitch f32, how far it carries u8
//! files u32, each: offset u32 from the end of this table, length u32
//! ```

use std::collections::HashMap;
use std::fs;
use std::io::{BufWriter, Write};
use std::path::Path;

use serde_json::Value;

use crate::{put_name, read_json, strip};

struct Choice {
    file: u16,
    weight: u8,
    volume: f32,
    pitch: f32,
    far: u8,
}

/// An event's files, with the events it refers to opened up.
fn choices(all: &Value, name: &str, files: &mut Vec<String>, index: &mut HashMap<String, u16>, depth: usize) -> Vec<Choice> {
    let mut out = Vec::new();
    for s in all[name]["sounds"].as_array().into_iter().flatten() {
        let num = |k: &str, or: f64| s.get(k).and_then(Value::as_f64).unwrap_or(or);
        let Some(file) = s.as_str().or_else(|| s.get("name")?.as_str()) else { continue };
        let (volume, pitch, weight) = (num("volume", 1.0) as f32, num("pitch", 1.0) as f32, num("weight", 1.0) as u8);
        if s.get("type").and_then(Value::as_str) == Some("event") {
            if depth < 4 {
                for mut c in choices(all, strip(file), files, index, depth + 1) {
                    c.volume *= volume;
                    c.pitch *= pitch;
                    out.push(c);
                }
            }
            continue;
        }
        let n = *index.entry(strip(file).to_string()).or_insert_with(|| {
            files.push(strip(file).to_string());
            (files.len() - 1) as u16
        });
        out.push(Choice { file: n, weight, volume, pitch, far: num("attenuation_distance", 16.0).min(255.0) as u8 });
    }
    out
}

pub fn write(assets: &Path, events: &[String], out: &Path) {
    let all = read_json(&assets.join("sounds.json")).expect("sounds.json");
    let mut names: Vec<String> = events.iter().map(|e| strip(e).to_string()).collect();
    names.extend(all.as_object().unwrap().keys().filter(|k| !events.iter().any(|e| strip(e) == k.as_str())).cloned());
    let (mut files, mut index) = (Vec::new(), HashMap::new());
    let mut head = b"HZWS".to_vec();
    head.extend_from_slice(&1u32.to_be_bytes());
    head.extend_from_slice(&(names.len() as u32).to_be_bytes());
    for name in &names {
        put_name(&mut head, name);
        let list = choices(&all, name, &mut files, &mut index, 0);
        let list = &list[..list.len().min(255)];
        head.push(list.len() as u8);
        for c in list {
            head.extend_from_slice(&c.file.to_be_bytes());
            head.push(c.weight);
            head.extend_from_slice(&c.volume.to_be_bytes());
            head.extend_from_slice(&c.pitch.to_be_bytes());
            head.push(c.far);
        }
    }
    head.extend_from_slice(&(files.len() as u32).to_be_bytes());
    let path = |f: &String| assets.join(format!("sounds/{f}.ogg"));
    let mut at = 0u32;
    for f in &files {
        let len = fs::metadata(path(f)).map_or(0, |m| m.len() as u32);
        head.extend_from_slice(&at.to_be_bytes());
        head.extend_from_slice(&len.to_be_bytes());
        at += len;
    }
    let mut w = BufWriter::new(fs::File::create(out).expect("create sounds.pack"));
    w.write_all(&head).expect("write sounds.pack");
    for f in &files {
        if let Ok(b) = fs::read(path(f)) {
            w.write_all(&b).expect("write sounds.pack");
        }
    }
    println!("{}: {} sounds in {} files, {} MiB", out.display(), names.len(), files.len(), at >> 20);
}
