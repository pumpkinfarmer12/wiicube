//! ```text
//! wiicube-prepare [RESOURCES_DIR] [OUT_FILE]
//! ```
//!
//! RESOURCES_DIR is what `horizon-prepare` wrote (Horizon's `.local/horizon-client/26.3`); without it the
//! environment variable `HORIZON_RESOURCES` says. OUT_FILE defaults to `packs/blocks.pack` in this
//! repository; `sounds.pack` and `world/` go beside it.

use std::path::PathBuf;

fn main() {
    let here = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut args = std::env::args().skip(1);
    let told = args.next().or_else(|| std::env::var("HORIZON_RESOURCES").ok()).filter(|p| !p.is_empty());
    let Some(resources) = told.map(PathBuf::from) else {
        eprintln!("usage: wiicube-prepare RESOURCES_DIR [OUT_FILE]   (dev.sh packs does all of it)");
        std::process::exit(2);
    };
    let out = args.next().map(PathBuf::from).unwrap_or_else(|| here.join("../packs/blocks.pack"));
    wiicube_prepare::make(&resources, &out);
}
