//! WiiCube's installer: finds the player's Minecraft and their SD card, makes the packs from
//! their own copy of the game, and puts the app and the packs on the card.
//!
//! ```text
//! wiicube-installer                                   the window
//! wiicube-installer --card PATH [--minecraft PATH]    the same without it
//! wiicube-installer --list                            what it finds
//! ```

#![cfg_attr(windows, windows_subsystem = "windows")]

mod cards;
mod install;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui;

use cards::Card;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if !args.is_empty() {
        std::process::exit(command(&args));
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_title("WiiCube Installer").with_inner_size([560.0, 440.0]).with_min_inner_size([460.0, 380.0]),
        ..Default::default()
    };
    if let Err(e) = eframe::run_native("WiiCube Installer", options, Box::new(|_| Ok(Box::new(App::new())))) {
        eprintln!("couldn't open the window: {e}");
    }
}

/// Without the window, for scripts and for testing.
fn command(args: &[String]) -> i32 {
    let value = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).map(PathBuf::from);
    if args.iter().any(|a| a == "--list") {
        match install::find_minecraft(value("--minecraft").as_deref()) {
            Some(dir) => println!("Minecraft {}: {}", install::version(), dir.display()),
            None => println!("Minecraft {}: not found", install::version()),
        }
        for card in cards::find() {
            println!("card: {} ({})", card.label(), card.path.display());
        }
        return 0;
    }
    let Some(card) = value("--card") else {
        eprintln!("usage: wiicube-installer [--card PATH [--minecraft PATH] | --list]");
        return 2;
    };
    struct Print;
    impl install::Report for Print {
        fn stage(&self, text: &str) {
            println!("==> {text}");
        }
        fn log(&self, text: &str) {
            println!("{text}");
        }
        fn progress(&self, _: f32) {}
    }
    match install::install(value("--minecraft").as_deref(), &card, &Print) {
        Ok(()) => {
            println!("Done: WiiCube is on {}", card.display());
            0
        }
        Err(e) => {
            eprintln!("error: {e}");
            1
        }
    }
}

#[derive(Default)]
struct Run {
    stage: String,
    log: Vec<String>,
    progress: f32,
    /// None while it runs.
    result: Option<Result<(), String>>,
}

struct Watch {
    run: Arc<Mutex<Run>>,
    ctx: egui::Context,
}

impl install::Report for Watch {
    fn stage(&self, text: &str) {
        self.run.lock().unwrap().stage = text.to_string();
        self.ctx.request_repaint();
    }
    fn log(&self, text: &str) {
        self.run.lock().unwrap().log.push(text.to_string());
        self.ctx.request_repaint();
    }
    fn progress(&self, done: f32) {
        let mut run = self.run.lock().unwrap();
        run.progress = run.progress.max(done.clamp(0.0, 1.0));
        drop(run);
        self.ctx.request_repaint();
    }
}

struct App {
    /// The folder the player chose, if they did.
    chosen: Option<PathBuf>,
    minecraft: Option<PathBuf>,
    cards: Vec<Card>,
    card: Option<PathBuf>,
    looked: Instant,
    run: Option<Arc<Mutex<Run>>>,
}

impl App {
    fn new() -> App {
        let mut app = App { chosen: None, minecraft: None, cards: Vec::new(), card: None, looked: Instant::now(), run: None };
        app.look();
        app
    }

    /// Look for Minecraft and the cards again (a card may have been plugged in).
    fn look(&mut self) {
        self.looked = Instant::now();
        if self.minecraft.is_none() || self.chosen.is_some() {
            self.minecraft = install::find_minecraft(self.chosen.as_deref());
        }
        let mut found = cards::find();
        // A card chosen by hand stays in the list.
        if let Some(card) = &self.card
            && !found.iter().any(|c| &c.path == card)
            && card.is_dir()
            && !card.starts_with("/Volumes")
        {
            found.push(Card::at(card.clone()));
        }
        self.cards = found;
        if self.card.as_ref().is_none_or(|c| !self.cards.iter().any(|f| &f.path == c)) {
            // The one with Aroma, if just one has it.
            let aroma: Vec<&Card> = self.cards.iter().filter(|c| c.aroma).collect();
            self.card = (aroma.len() == 1).then(|| aroma[0].path.clone());
        }
    }

    fn busy(&self) -> bool {
        self.run.as_ref().is_some_and(|r| r.lock().unwrap().result.is_none())
    }

    fn start(&mut self, ctx: &egui::Context) {
        let (Some(_), Some(card)) = (&self.minecraft, self.card.clone()) else { return };
        let run = Arc::new(Mutex::new(Run { stage: "Starting".into(), ..Default::default() }));
        self.run = Some(run.clone());
        let chosen = self.chosen.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let watch = Watch { run: run.clone(), ctx: ctx.clone() };
            let result = install::install(chosen.as_deref(), &card, &watch);
            run.lock().unwrap().result = Some(result);
            ctx.request_repaint();
        });
    }
}

/// A path with the home folder as ~.
fn short(path: &Path) -> String {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from);
    match home.and_then(|h| path.strip_prefix(&h).ok().map(Path::to_path_buf)) {
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

fn step(ui: &mut egui::Ui, number: &str, title: &str, body: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal_top(|ui| {
        ui.add_sized([22.0, 20.0], egui::Label::new(egui::RichText::new(number).strong().size(16.0).weak()));
        ui.vertical(|ui| {
            ui.label(egui::RichText::new(title).strong().size(15.0));
            ui.add_space(2.0);
            body(ui);
        });
    });
}

/// A line saying whether a step is ready: a dot in the accent colour, or an empty grey ring.
/// (Drawn, not a ✔: the system's colour-emoji font would draw that, in its own grey.)
fn fine(ui: &mut egui::Ui, ok: bool, text: &str) {
    ui.horizontal_wrapped(|ui| {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(14.0, 14.0), egui::Sense::hover());
        let centre = rect.center() + egui::vec2(0.0, 1.0);
        if ok {
            ui.painter().circle_filled(centre, 4.5, ui.visuals().hyperlink_color);
        } else {
            ui.painter().circle_stroke(centre, 4.0, egui::Stroke::new(1.2, ui.visuals().weak_text_color()));
        }
        ui.label(egui::RichText::new(text).weak());
    });
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let busy = self.busy();
        if !busy && self.looked.elapsed() > Duration::from_secs(2) {
            self.look();
        }
        ctx.request_repaint_after(Duration::from_secs(2));
        let version = install::version();

        egui::CentralPanel::default().frame(egui::Frame::central_panel(ui.style()).inner_margin(20.0)).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            ui.label(egui::RichText::new("WiiCube").size(22.0).strong());
            ui.label(egui::RichText::new(format!("Puts WiiCube on your Wii U's SD card, made from your own Minecraft Java {version}.")).weak());
            ui.add_space(10.0);
            ui.separator();
            ui.add_space(8.0);

            step(ui, "1", "Minecraft", |ui| {
                ui.add_enabled_ui(!busy, |ui| {
                    ui.horizontal(|ui| {
                        let shown = self.minecraft.as_deref().or(self.chosen.as_deref()).map(short).unwrap_or_else(|| "Not found".into());
                        ui.label(egui::RichText::new(shown).monospace());
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button("Choose…").clicked()
                                && let Some(dir) = rfd::FileDialog::new().set_title("Your Minecraft folder or instance").pick_folder()
                            {
                                self.chosen = Some(dir);
                                self.minecraft = None;
                                self.look();
                            }
                        });
                    });
                });
                if self.minecraft.is_some() {
                    fine(ui, true, &format!("Minecraft {version} is there."));
                } else {
                    fine(ui, false, &format!("No Minecraft {version} yet. Play {version} once in the Minecraft Launcher, or choose the folder of your launcher or instance."));
                }
            });
            ui.add_space(12.0);

            step(ui, "2", "SD card", |ui| {
                ui.add_enabled_ui(!busy, |ui| {
                    ui.horizontal(|ui| {
                        let selected = self.cards.iter().find(|c| Some(&c.path) == self.card.as_ref()).map(Card::label).unwrap_or_else(|| "Pick your SD card".into());
                        egui::ComboBox::from_id_salt("card").width(260.0).selected_text(selected).show_ui(ui, |ui| {
                            for card in &self.cards {
                                ui.selectable_value(&mut self.card, Some(card.path.clone()), card.label());
                            }
                            if self.cards.is_empty() {
                                ui.label(egui::RichText::new("No drives found").weak());
                            }
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button("Choose…").clicked()
                                && let Some(dir) = rfd::FileDialog::new().set_title("Your SD card").pick_folder()
                            {
                                self.card = Some(dir);
                                self.look();
                            }
                        });
                    });
                });
                match self.cards.iter().find(|c| Some(&c.path) == self.card.as_ref()) {
                    Some(card) if card.aroma => fine(ui, true, "Aroma is on this card. Your saves and settings on it are kept."),
                    Some(_) => fine(ui, false, "Aroma isn't on this card. WiiCube runs from Aroma's menu, so set up Aroma on it first."),
                    None => fine(ui, false, "Plug in the SD card from your Wii U."),
                }
            });
            ui.add_space(12.0);

            step(ui, "3", "Install", |ui| {
                let ready = self.minecraft.is_some() && self.card.is_some();
                let label = if busy { "Installing…" } else { "Install" };
                let mut button = egui::Button::new(egui::RichText::new(label).size(15.0)).min_size(egui::vec2(120.0, 30.0));
                if ready && !busy {
                    // The one thing to press: in the accent colour.
                    let accent = ui.visuals().selection.bg_fill;
                    button = egui::Button::new(egui::RichText::new(label).size(15.0).color(egui::Color32::WHITE)).fill(accent).min_size(egui::vec2(120.0, 30.0));
                }
                if ui.add_enabled(ready && !busy, button).clicked() {
                    self.start(&ctx);
                }
                let Some(run) = &self.run else {
                    ui.label(egui::RichText::new("Takes a few minutes. Needs about 2 GB free on this computer while it works.").weak());
                    return;
                };
                let run = run.lock().unwrap();
                match &run.result {
                    None => {
                        ui.add(egui::ProgressBar::new(run.progress).desired_width(ui.available_width()).show_percentage());
                        ui.label(egui::RichText::new(&run.stage).weak());
                    }
                    Some(Ok(())) => fine(ui, true, "Done. Eject the SD card and put it back in your Wii U: WiiCube is on the Wii U Menu."),
                    Some(Err(e)) => {
                        ui.label(egui::RichText::new(format!("It didn't work: {e}")).color(ui.visuals().error_fg_color));
                    }
                }
                if !run.log.is_empty() {
                    egui::CollapsingHeader::new(egui::RichText::new("Details").weak()).show(ui, |ui| {
                        egui::ScrollArea::vertical().max_height(140.0).stick_to_bottom(true).show(ui, |ui| {
                            for line in &run.log {
                                ui.label(egui::RichText::new(line).monospace().small());
                            }
                        });
                    });
                }
            });
        });
    }
}
