//! Puts what the installer writes into it: the Wii U app (made by `dev.sh package bare`, or
//! WIICUBE_WUHB), its default config.txt, and what Horizon's prepare step reads from its folder
//! (research-lock.json and the exporters' Java sources). None of it is Mojang's.

use std::path::{Path, PathBuf};
use std::{env, fs};

fn main() {
    let here = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let repo = here.parent().unwrap().to_path_buf();
    println!("cargo:rerun-if-env-changed=WIICUBE_WUHB");
    let wuhb = env::var_os("WIICUBE_WUHB").map(PathBuf::from).unwrap_or_else(|| repo.join("release/wiiu/apps/wiicube/wiicube.wuhb"));
    if !wuhb.is_file() {
        panic!("no {}: run `./dev.sh package bare` first (or set WIICUBE_WUHB)", wuhb.display());
    }
    if !repo.join("package/icon.png").is_file() {
        panic!("no package/icon.png: run `python3 package/art.py package` (dev.sh package does)");
    }
    let horizon = repo.join("vendor/horizon");
    let mut files = vec![("research-lock.json".to_string(), horizon.join("research-lock.json"))];
    walk(&horizon, &horizon.join("mods"), &mut files);
    files.sort();

    let mut out = String::new();
    out.push_str(&format!("pub static WUHB: &[u8] = include_bytes!({:?});\n", wuhb));
    out.push_str(&format!("pub static CONFIG: &[u8] = include_bytes!({:?});\n", repo.join("wiicube/src/config.txt")));
    out.push_str(&format!("pub static ICON: &[u8] = include_bytes!({:?});\n", repo.join("package/icon.png")));
    out.push_str("pub static HORIZON: &[(&str, &[u8])] = &[\n");
    for (name, path) in &files {
        out.push_str(&format!("    ({name:?}, include_bytes!({path:?})),\n"));
    }
    out.push_str("];\n");
    fs::write(PathBuf::from(env::var("OUT_DIR").unwrap()).join("embedded.rs"), out).unwrap();
    println!("cargo:rerun-if-changed={}", wuhb.display());
    println!("cargo:rerun-if-changed={}", horizon.join("mods").display());
    println!("cargo:rerun-if-changed={}", horizon.join("research-lock.json").display());

    // On Windows the .exe carries its icon (package/art.py draws icon.ico), for Explorer and the taskbar.
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let ico = repo.join("package/icon.ico");
        if !ico.is_file() {
            panic!("no package/icon.ico: run `python3 package/art.py package`");
        }
        let rc = PathBuf::from(env::var("OUT_DIR").unwrap()).join("icon.rc");
        fs::write(&rc, format!("1 ICON \"{}\"\n", ico.display().to_string().replace('\\', "/"))).unwrap();
        embed_resource::compile(&rc, embed_resource::NONE).manifest_optional().unwrap();
        println!("cargo:rerun-if-changed={}", ico.display());
    }
}

fn walk(base: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) {
    for entry in fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            walk(base, &path, out);
        } else {
            let name = path.strip_prefix(base).unwrap().to_string_lossy().replace('\\', "/");
            out.push((name, path));
        }
    }
}
