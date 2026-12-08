//! WiiCube's installer: finds the player's Minecraft and their SD card, makes the packs from
//! their own copy of the game, and puts the app and the packs on the card.
//!
//! ```text
//! wiicube-installer                                   the window
//! wiicube-installer --card PATH [--minecraft PATH]    the same without it
//! wiicube-installer --wiiu ADDRESS [--minecraft PATH] onto the Wii U's card over Wi-Fi (FTPiiU)
//! wiicube-installer --list                            what it finds (Wii Us too)
//! ```

#![cfg_attr(windows, windows_subsystem = "windows")]

mod cards;
mod ftp;
mod install;
mod look;
mod update;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::{self, Align, Color32, Layout, RichText, Sense, Stroke, Vec2, ViewportCommand, vec2};

use cards::Card;

const WIDTH: f32 = 540.0;
const HEIGHT: f32 = 304.0;
/// More, with the log open.
const LOG: f32 = 170.0;
/// More, with the Wii U's address showing.
const WIFI: f32 = 34.0;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if !args.is_empty() {
        std::process::exit(command(&args));
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_title("WiiCube Installer").with_app_id("wiicube-installer").with_inner_size([WIDTH, HEIGHT]).with_resizable(false),
        ..Default::default()
    };
    // eframe puts its own logo in the Dock and taskbar unless given one. Windows and Linux get
    // WiiCube's; on a Mac an empty one leaves the app's own (the bundle's) alone.
    let options = eframe::NativeOptions {
        viewport: options.viewport.with_icon(if cfg!(target_os = "macos") {
            egui::IconData::default()
        } else {
            let image = icon();
            let rgba = image.pixels.iter().flat_map(|c| c.to_srgba_unmultiplied()).collect();
            egui::IconData { rgba, width: image.size[0] as u32, height: image.size[1] as u32 }
        }),
        ..options
    };
    let started = eframe::run_native(
        "WiiCube Installer",
        options,
        Box::new(|cc| {
            look::setup(&cc.egui_ctx);
            // The system's light or dark, unless WIICUBE_THEME says (for screenshots).
            match std::env::var("WIICUBE_THEME").as_deref() {
                Ok("light") => cc.egui_ctx.set_theme(egui::Theme::Light),
                Ok("dark") => cc.egui_ctx.set_theme(egui::Theme::Dark),
                _ => {}
            }
            let mut app = App::new(&cc.egui_ctx);
            // Starts on Wi-Fi when WIICUBE_DEST says (for screenshots).
            if std::env::var("WIICUBE_DEST").as_deref() == Ok("wifi") {
                app.wifi = true;
                app.card = None;
                app.search(&cc.egui_ctx);
            }
            Ok(Box::new(app))
        }),
    );
    if let Err(e) = started {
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
        for wiiu in ftp::find() {
            println!("Wii U over Wi-Fi: {wiiu}");
        }
        return 0;
    }
    let target = match (value("--card"), value("--wiiu")) {
        (Some(card), None) => install::Target::Card(card),
        (None, Some(address)) => install::Target::WiiU(address.display().to_string()),
        _ => {
            eprintln!("usage: wiicube-installer [--card PATH | --wiiu ADDRESS] [--minecraft PATH] | --list");
            return 2;
        }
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
    match install::install(value("--minecraft").as_deref(), &target, &Print) {
        Ok(()) => {
            println!("Done.");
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
    icon: egui::TextureHandle,
    /// A newer version's number, once GitHub has answered.
    newer: Arc<Mutex<Option<String>>>,
    show_log: bool,
    /// Onto the Wii U over Wi-Fi rather than a card here.
    wifi: bool,
    /// The Wii U's address.
    address: String,
    /// The search for Wii Us on this network: None while it looks.
    found: Option<Arc<Mutex<Option<Vec<String>>>>>,
    /// The window's height, as last asked for.
    height: f32,
}

impl App {
    fn new(ctx: &egui::Context) -> App {
        let newer = Arc::new(Mutex::new(None));
        let (found, ctx2) = (newer.clone(), ctx.clone());
        std::thread::spawn(move || {
            if let Some(version) = update::newer() {
                *found.lock().unwrap() = Some(version);
                ctx2.request_repaint();
            }
        });
        let mut app = App {
            chosen: None,
            minecraft: None,
            cards: Vec::new(),
            card: None,
            looked: Instant::now(),
            run: None,
            icon: ctx.load_texture("icon", icon(), egui::TextureOptions::LINEAR),
            newer,
            show_log: false,
            wifi: false,
            address: String::new(),
            found: None,
            height: HEIGHT,
        };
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
        if !self.wifi && self.card.as_ref().is_none_or(|c| !self.cards.iter().any(|f| &f.path == c)) {
            // The one with Aroma, if just one has it.
            let aroma: Vec<&Card> = self.cards.iter().filter(|c| c.aroma).collect();
            self.card = (aroma.len() == 1).then(|| aroma[0].path.clone());
        }
    }

    fn busy(&self) -> bool {
        self.run.as_ref().is_some_and(|r| r.lock().unwrap().result.is_none())
    }

    fn selected(&self) -> Option<&Card> {
        self.cards.iter().find(|c| Some(&c.path) == self.card.as_ref())
    }

    /// Looks for Wii Us with FTPiiU on this network, in the background.
    fn search(&mut self, ctx: &egui::Context) {
        let found = Arc::new(Mutex::new(None));
        self.found = Some(found.clone());
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let wiius = ftp::find();
            *found.lock().unwrap() = Some(wiius);
            ctx.request_repaint();
        });
    }

    /// The search's answer: None while it looks.
    fn searched(&self) -> Option<Vec<String>> {
        self.found.as_ref().and_then(|f| f.lock().unwrap().clone())
    }

    fn target(&self) -> Option<install::Target> {
        if self.wifi {
            let address = self.address.trim();
            (!address.is_empty()).then(|| install::Target::WiiU(address.to_string()))
        } else {
            self.selected().filter(|c| c.aroma).map(|c| install::Target::Card(c.path.clone()))
        }
    }

    fn start(&mut self, ctx: &egui::Context) {
        let (Some(_), Some(target)) = (&self.minecraft, self.target()) else { return };
        let run = Arc::new(Mutex::new(Run { stage: "Starting".into(), ..Default::default() }));
        self.run = Some(run.clone());
        let chosen = self.chosen.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let watch = Watch { run: run.clone(), ctx: ctx.clone() };
            let result = install::install(chosen.as_deref(), &target, &watch);
            run.lock().unwrap().result = Some(result);
            ctx.request_repaint();
        });
    }
}

/// WiiCube's icon (package/art.py draws it).
fn icon() -> egui::ColorImage {
    let decoder = png::Decoder::new(std::io::Cursor::new(install::embedded::ICON));
    let mut reader = decoder.read_info().expect("the icon");
    let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut pixels).expect("the icon");
    let size = [info.width as usize, info.height as usize];
    match info.color_type {
        png::ColorType::Rgba => egui::ColorImage::from_rgba_unmultiplied(size, &pixels[..size[0] * size[1] * 4]),
        _ => egui::ColorImage::from_rgb(size, &pixels[..size[0] * size[1] * 3]),
    }
}

/// A path with the home folder as ~, shortened in the middle to `most` letters.
fn short(path: &Path, most: usize) -> String {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from);
    let text = match home.and_then(|h| path.strip_prefix(&h).ok().map(Path::to_path_buf)) {
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    };
    let letters: Vec<char> = text.chars().collect();
    if letters.len() <= most {
        return text;
    }
    let half = (most - 1) / 2;
    format!("{}…{}", letters[..half].iter().collect::<String>(), letters[letters.len() - half..].iter().collect::<String>())
}

/// Text in a box that looks like a read-only field.
fn field(ui: &mut egui::Ui, text: &str, width: f32) {
    let stroke = ui.visuals().widgets.noninteractive.bg_stroke;
    egui::Frame::new()
        .fill(ui.visuals().extreme_bg_color)
        .stroke(stroke)
        .corner_radius(5)
        .inner_margin(egui::Margin::symmetric(7, 3))
        .show(ui, |ui| {
            ui.set_width(width - 14.0);
            ui.add(egui::Label::new(text).truncate());
        });
}

/// The line under a row: what was found, or what is wrong.
fn note(ui: &mut egui::Ui, text: &str, wrong: bool) {
    let colour = if wrong { look::problem(ui) } else { look::secondary(ui) };
    ui.label(RichText::new(text).size(11.5).color(colour));
}

/// A label in the left column, against the right edge like a form's.
fn label(ui: &mut egui::Ui, text: &str) {
    ui.allocate_ui_with_layout(vec2(78.0, 22.0), Layout::right_to_left(Align::Center), |ui| {
        ui.label(text);
    });
}

/// The button pressed by Return: in the accent colour.
fn default_button(ui: &mut egui::Ui, text: &str, enabled: bool) -> bool {
    let dark = ui.visuals().dark_mode;
    let button = if enabled {
        egui::Button::new(RichText::new(text).color(Color32::WHITE)).fill(look::accent(dark)).stroke(Stroke::NONE)
    } else {
        egui::Button::new(text)
    };
    let pressed = ui.add_enabled(enabled, button.min_size(vec2(88.0, 22.0))).clicked();
    pressed || (enabled && ui.input(|i| i.key_pressed(egui::Key::Enter)))
}

/// A thin bar, not egui's thick one.
fn progress(ui: &mut egui::Ui, done: f32, width: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(width, 4.0), Sense::hover());
    let track = if ui.visuals().dark_mode { Color32::from_gray(64) } else { Color32::from_gray(212) };
    ui.painter().rect_filled(rect, 2.0, track);
    let mut fill = rect;
    fill.set_width((width * done).max(4.0));
    ui.painter().rect_filled(fill, 2.0, look::accent(ui.visuals().dark_mode));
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
        // The window grows for the address and the log.
        let height = HEIGHT + if self.wifi { WIFI } else { 0.0 } + if self.show_log { LOG } else { 0.0 };
        if height != self.height {
            self.height = height;
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(vec2(WIDTH, height)));
        }
        let margin = egui::Margin { left: 22, right: 22, top: 18, bottom: 16 };

        egui::CentralPanel::default().frame(egui::Frame::central_panel(ui.style()).inner_margin(margin)).show(ui, |ui| {
            // Who it is.
            ui.horizontal(|ui| {
                ui.add(egui::Image::from_texture((self.icon.id(), Vec2::splat(56.0))).corner_radius(12));
                ui.add_space(8.0);
                ui.vertical(|ui| {
                    ui.add_space(5.0);
                    ui.label(RichText::new("WiiCube").size(20.0).variation("wght", 640.0));
                    ui.label(RichText::new(format!("Version {} for Minecraft: Java Edition {version}", env!("CARGO_PKG_VERSION"))).color(look::secondary(ui)));
                    if let Some(newer) = self.newer.lock().unwrap().clone() {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            ui.label(format!("WiiCube {newer} is out."));
                            ui.hyperlink_to("Get the new installer", update::PAGE);
                        });
                    }
                });
            });
            ui.add_space(14.0);
            ui.separator();
            ui.add_space(10.0);

            // What it uses.
            let field_width = 300.0;
            ui.add_enabled_ui(!busy, |ui| {
                ui.horizontal(|ui| {
                    label(ui, "Minecraft:");
                    let shown = self.minecraft.as_deref().or(self.chosen.as_deref()).map(|p| short(p, 44)).unwrap_or_default();
                    field(ui, &shown, field_width);
                    if ui.button("Change…").clicked()
                        && let Some(dir) = rfd::FileDialog::new().set_title("Your Minecraft folder or instance").pick_folder()
                    {
                        self.chosen = Some(dir);
                        self.minecraft = None;
                        self.look();
                    }
                });
            });
            ui.horizontal(|ui| {
                ui.add_space(86.0);
                match (&self.minecraft, &self.chosen) {
                    (Some(_), None) => note(ui, &format!("Found {version} in the Minecraft Launcher's folder."), false),
                    (Some(_), Some(_)) => note(ui, &format!("Found {version} in this folder."), false),
                    (None, _) => note(ui, &format!("No {version} here. Play {version} once in the launcher, or choose its folder."), true),
                }
            });
            ui.add_space(8.0);
            ui.add_enabled_ui(!busy, |ui| {
                ui.horizontal(|ui| {
                    label(ui, "SD card:");
                    let shown = if self.wifi {
                        "In the Wii U, over Wi-Fi".to_string()
                    } else {
                        self.selected().map(Card::label).unwrap_or_else(|| if self.cards.is_empty() { "None plugged in".into() } else { "Choose a card".into() })
                    };
                    let mut search = false;
                    egui::ComboBox::from_id_salt("card").width(field_width).selected_text(shown).show_ui(ui, |ui| {
                        for card in &self.cards {
                            if ui.selectable_label(!self.wifi && self.card.as_ref() == Some(&card.path), card.label()).clicked() {
                                self.card = Some(card.path.clone());
                                self.wifi = false;
                            }
                        }
                        if self.cards.is_empty() {
                            ui.label(RichText::new("No cards plugged in").color(look::secondary(ui)));
                        }
                        ui.separator();
                        if ui.selectable_label(self.wifi, "In the Wii U, over Wi-Fi").clicked() {
                            self.wifi = true;
                            self.card = None;
                            search = self.found.is_none();
                        }
                    });
                    if search {
                        self.search(&ctx);
                    }
                    if ui.button("Other…").clicked()
                        && let Some(dir) = rfd::FileDialog::new().set_title("Your SD card").pick_folder()
                    {
                        self.card = Some(dir);
                        self.look();
                    }
                });
            });
            if self.wifi {
                // The Wii U's address: found, or typed.
                if self.address.is_empty()
                    && let Some(found) = self.searched()
                    && let Some(first) = found.first()
                {
                    self.address = first.clone();
                }
                ui.add_space(4.0);
                ui.add_enabled_ui(!busy, |ui| {
                    ui.horizontal(|ui| {
                        label(ui, "Address:");
                        ui.add(egui::TextEdit::singleline(&mut self.address).hint_text("192.168.1.23").desired_width(150.0).margin(egui::Margin::symmetric(7, 3)));
                        let looking = self.found.is_some() && self.searched().is_none();
                        if ui.add_enabled(!looking, egui::Button::new("Find")).clicked() {
                            self.address.clear();
                            self.search(&ctx);
                        }
                    });
                });
            }
            ui.horizontal(|ui| {
                ui.add_space(86.0);
                if self.wifi {
                    let looking = self.found.is_some() && self.searched().is_none();
                    let found = self.searched().unwrap_or_default();
                    if looking && self.address.trim().is_empty() {
                        note(ui, "Looking for your Wii U on this network…", false);
                    } else if self.address.trim().is_empty() {
                        note(ui, "No Wii U found. FTPiiU shows its address in Aroma's plugin menu (L, Down, Minus).", true);
                    } else if found.len() > 1 {
                        note(ui, &format!("Found {} Wii Us: {}. Sends about 500 MB; keep it on.", found.len(), found.join(", ")), false);
                    } else {
                        note(ui, "Sends about 500 MB over Wi-Fi, a few minutes. Keep the Wii U on.", false);
                    }
                    return;
                }
                match self.selected() {
                    None if self.cards.is_empty() => note(ui, "Plug in the SD card from your Wii U.", false),
                    None => note(ui, "Choose the card from your Wii U.", false),
                    Some(c) if c.free.is_some_and(|f| f < install::ON_CARD) && !c.wiicube => {
                        note(ui, &format!("Too full: WiiCube needs about {} free.", cards::bytes(install::ON_CARD)), true)
                    }
                    Some(c) if !c.aroma => note(ui, "Aroma isn't on this card. Set it up on your Wii U first.", true),
                    Some(c) if c.wiicube => note(ui, "Updates WiiCube on it. Your worlds and settings stay.", false),
                    Some(_) => note(ui, "Uses about 500 MB. Nothing else on the card is changed.", false),
                }
            });

            // The log, when asked for.
            let run = self.run.clone();
            if self.show_log
                && let Some(run) = &run
            {
                ui.add_space(10.0);
                egui::Frame::new().fill(ui.visuals().extreme_bg_color).stroke(ui.visuals().widgets.noninteractive.bg_stroke).corner_radius(5).inner_margin(6).show(ui, |ui| {
                    egui::ScrollArea::vertical().max_height(LOG - 36.0).stick_to_bottom(true).auto_shrink([false, true]).show(ui, |ui| {
                        for line in &run.lock().unwrap().log {
                            ui.label(RichText::new(line).monospace().size(11.0).color(look::secondary(ui)));
                        }
                    });
                });
            }

            // What is happening, and the buttons.
            let rest = ui.available_rect_before_wrap();
            let bar = egui::Rect::from_min_max(egui::pos2(rest.left(), rest.bottom() - 26.0), rest.right_bottom());
            ui.scope_builder(egui::UiBuilder::new().max_rect(bar).layout(Layout::left_to_right(Align::Center)), |ui| {
                let ready = self.minecraft.is_some() && self.target().is_some();
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let text = if busy { "Installing…" } else { "Install" };
                    if default_button(ui, text, ready && !busy) {
                        self.show_log = false;
                        self.start(&ctx);
                    }
                    if ui.add(egui::Button::new("Quit").min_size(vec2(72.0, 22.0))).clicked() {
                        ctx.send_viewport_cmd(ViewportCommand::Close);
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        let Some(run) = &run else { return };
                        let run = run.lock().unwrap();
                        match &run.result {
                            None => {
                                ui.vertical(|ui| {
                                    ui.label(RichText::new(&run.stage).size(11.5).color(look::secondary(ui)));
                                    progress(ui, run.progress, 200.0);
                                });
                            }
                            Some(Ok(())) if self.wifi => {
                                ui.label("Done. WiiCube is on your Wii U's menu.");
                            }
                            Some(Ok(())) => {
                                let card = self.selected().map(|c| c.name.clone()).unwrap_or_else(|| "the card".into());
                                ui.label(format!("Done. Eject {card} and put it in your Wii U."));
                            }
                            Some(Err(e)) => {
                                ui.add(egui::Label::new(RichText::new(e).size(11.5).color(look::problem(ui))).truncate()).on_hover_text(e);
                            }
                        }
                        if run.result.as_ref().is_some_and(Result::is_err) || (self.show_log && run.result.is_some()) {
                            let text = if self.show_log { "Hide log" } else { "Show log" };
                            if ui.link(RichText::new(text).size(11.5)).clicked() {
                                self.show_log = !self.show_log;
                            }
                        }
                    });
                });
            });
        });
    }
}
