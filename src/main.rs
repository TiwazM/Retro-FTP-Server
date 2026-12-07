// No console window next to the program on Windows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod platform;
mod server;
mod settings;

use eframe::egui::{self, Align, Align2, Color32, CornerRadius, FontId, Layout, RichText, Sense, Stroke, Theme, Ui, Vec2};
use server::{human_bytes, Config, Entry, Kind, Monitor, Running, Transfer};
use settings::Settings;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

#[derive(Clone, Copy)]
struct Palette {
    back: Color32,
    card: Color32,
    line: Color32,
    field: Color32,
    text: Color32,
    dim: Color32,
    accent: Color32,
    good: Color32,
    warn: Color32,
    bad: Color32,
}

const DARK: Palette = Palette {
    back: Color32::from_rgb(24, 25, 28),
    card: Color32::from_rgb(35, 36, 41),
    line: Color32::from_rgb(52, 54, 61),
    field: Color32::from_rgb(25, 26, 30),
    text: Color32::from_rgb(236, 237, 240),
    dim: Color32::from_rgb(154, 158, 168),
    accent: Color32::from_rgb(10, 122, 240),
    good: Color32::from_rgb(62, 201, 110),
    warn: Color32::from_rgb(240, 178, 72),
    bad: Color32::from_rgb(255, 112, 102),
};

const LIGHT: Palette = Palette {
    back: Color32::from_rgb(243, 243, 246),
    card: Color32::from_rgb(255, 255, 255),
    line: Color32::from_rgb(222, 223, 228),
    field: Color32::from_rgb(244, 245, 248),
    text: Color32::from_rgb(28, 29, 33),
    dim: Color32::from_rgb(104, 108, 118),
    accent: Color32::from_rgb(0, 106, 224),
    good: Color32::from_rgb(24, 138, 66),
    warn: Color32::from_rgb(158, 98, 0),
    bad: Color32::from_rgb(200, 42, 34),
};

fn palette(ui: &Ui) -> Palette {
    if ui.visuals().dark_mode { DARK } else { LIGHT }
}

fn style(ctx: &egui::Context) {
    // The system fonts make the window look at home; egui's own stay behind
    // them for any symbol they lack.
    let mut fonts = egui::FontDefinitions::default();
    let [text, mono] = platform::fonts();
    for (name, path, family) in [
        ("system", text, egui::FontFamily::Proportional),
        ("system-mono", mono, egui::FontFamily::Monospace),
    ] {
        if let Ok(bytes) = std::fs::read(path) {
            fonts.font_data.insert(name.into(), Arc::new(egui::FontData::from_owned(bytes)));
            fonts.families.entry(family).or_default().insert(0, name.into());
        }
    }
    ctx.set_fonts(fonts);

    for (theme, p) in [(Theme::Dark, DARK), (Theme::Light, LIGHT)] {
        ctx.style_mut_of(theme, |s| {
            let v = &mut s.visuals;
            v.panel_fill = p.back;
            v.window_fill = p.card;
            v.extreme_bg_color = p.field;
            v.override_text_color = Some(p.text);
            v.selection.bg_fill = p.accent.gamma_multiply(0.45);
            v.selection.stroke = Stroke::new(1.5_f32, p.accent);
            for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.noninteractive] {
                w.corner_radius = CornerRadius::same(7);
                w.bg_stroke = Stroke::new(1.0_f32, p.line);
                w.expansion = 0.0;
            }
            v.widgets.inactive.weak_bg_fill = p.field;
            v.widgets.hovered.weak_bg_fill = p.line;
            v.widgets.active.weak_bg_fill = p.line;
            v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, p.dim);
            s.spacing.item_spacing = Vec2::new(8.0, 8.0);
            s.spacing.button_padding = Vec2::new(12.0, 5.0);
            s.spacing.interact_size.y = 28.0;
            s.text_styles.insert(egui::TextStyle::Body, FontId::proportional(14.0));
            s.text_styles.insert(egui::TextStyle::Button, FontId::proportional(14.0));
            s.text_styles.insert(egui::TextStyle::Monospace, FontId::monospace(13.5));
        });
    }
}

fn card(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    let p = palette(ui);
    egui::Frame::new()
        .fill(p.card)
        .stroke(Stroke::new(1.0_f32, p.line))
        .corner_radius(12)
        .inner_margin(16)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
}

/// A switch with a title and a line saying what it does.
fn switch(ui: &mut Ui, on: &mut bool, title: &str, note: &str) {
    let p = palette(ui);
    ui.horizontal(|ui| {
        let (rect, mut response) = ui.allocate_exact_size(Vec2::new(38.0, 22.0), Sense::click());
        if response.clicked() {
            *on = !*on;
            response.mark_changed();
        }
        response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, ui.is_enabled(), *on, title));
        let t = ui.ctx().animate_bool_responsive(response.id, *on);
        let fill = p.line.lerp_to_gamma(p.accent, t);
        ui.painter().rect_filled(rect, 11.0, fill);
        if response.has_focus() {
            ui.painter().rect_stroke(rect.expand(2.0), 13.0, Stroke::new(1.5_f32, p.accent), egui::StrokeKind::Outside);
        }
        let x = egui::lerp(rect.left() + 11.0..=rect.right() - 11.0, t);
        ui.painter().circle_filled(egui::pos2(x, rect.center().y), 8.5, Color32::WHITE);
        ui.add_space(4.0);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.label(title);
            ui.add(egui::Label::new(RichText::new(note).size(12.0).color(p.dim)).wrap());
        });
    });
}

fn heading(ui: &mut Ui, text: &str) {
    let dim = palette(ui).dim;
    ui.label(RichText::new(text).size(12.5).color(dim));
}

fn url(ip: &str, port: u16) -> String {
    if port == 21 { format!("ftp://{ip}") } else { format!("ftp://{ip}:{port}") }
}

fn ago(when: SystemTime) -> String {
    match when.elapsed().unwrap_or_default().as_secs() {
        0..=4 => "now".into(),
        s @ 5..=59 => format!("{s} s"),
        s @ 60..=3599 => format!("{} min", s / 60),
        s => format!("{} h", s / 3600),
    }
}

const OPEN_WARNING: &str = "Anyone on this network can delete or replace the files in this folder.";

struct App {
    settings: Settings,
    saved: Settings,
    port_text: String,
    reveal: bool,
    monitor: Monitor,
    running: Option<Running>,
    awake: Option<platform::Awake>,
    error: Option<String>,
    ips: Vec<String>,
    ips_read: Instant,
    copied: Option<Instant>,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        style(&cc.egui_ctx);
        let ctx = cc.egui_ctx.clone();
        let settings = Settings::load();
        let mut app = Self {
            port_text: settings.port.to_string(),
            saved: settings.clone(),
            settings,
            reveal: false,
            monitor: Monitor::new(move || ctx.request_repaint()),
            running: None,
            awake: None,
            error: None,
            ips: platform::addresses(),
            ips_read: Instant::now(),
            copied: None,
        };
        // Keeps a freshly generated password from changing at the next launch.
        app.save();
        if std::env::args().any(|a| a == "--start") {
            app.start();
        }
        app
    }

    fn save(&mut self) {
        match self.settings.save() {
            Ok(()) => self.saved = self.settings.clone(),
            Err(e) => self.error = Some(format!("Could not save the settings: {e}")),
        }
    }

    fn start(&mut self) {
        self.error = None;
        let s = &mut self.settings;
        match self.port_text.trim().parse::<u16>() {
            Ok(port) if port > 0 => s.port = port,
            _ => {
                self.error = Some("The port must be a number from 1 to 65535.".into());
                return;
            }
        }
        if s.folder.as_os_str().is_empty() {
            self.error = Some("Choose a folder to share first.".into());
            return;
        }
        if !s.anonymous && (s.user.trim().is_empty() || s.password.is_empty()) {
            self.error = Some("Enter a user name and a password, or turn on access without a password.".into());
            return;
        }
        s.user = s.user.trim().to_string();
        let config = Config {
            folder: s.folder.clone(),
            port: s.port,
            login: (!s.anonymous).then(|| (s.user.clone(), s.password.clone())),
            writable: s.writable,
            active_mode: s.active_mode,
        };
        match server::start(config, self.monitor.clone()) {
            Ok(running) => {
                self.running = Some(running);
                self.awake = self.settings.keep_awake.then(platform::Awake::new).flatten();
                self.ips = platform::addresses();
                self.save();
            }
            Err(e) => self.error = Some(e),
        }
    }

    fn stop(&mut self) {
        self.running = None;
        self.awake = None;
    }

    fn set_folder(&mut self, folder: PathBuf) {
        self.settings.folder = folder;
        self.error = None;
    }

    fn status(&mut self, ui: &mut Ui) {
        let p = palette(ui);
        let on = self.running.is_some();
        card(ui, |ui| {
            let row = Vec2::new(ui.available_width(), 34.0);
            ui.allocate_ui_with_layout(row, Layout::left_to_right(Align::Center), |ui| {
                let (dot, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
                ui.painter().circle_filled(dot.center(), 5.5, if on { p.good } else { p.dim });
                let sessions = self.monitor.lock().sessions;
                ui.label(RichText::new(if on { "Sharing" } else { "Not sharing" }).size(18.0));
                if on {
                    let who = match sessions {
                        0 => "nobody connected".into(),
                        1 => "1 connection".into(),
                        n => format!("{n} connections"),
                    };
                    ui.label(RichText::new(who).color(p.dim));
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let (text, fill) = if on { ("Stop", p.bad) } else { ("Start sharing", p.accent) };
                    let ink = if on && ui.visuals().dark_mode { Color32::from_rgb(40, 10, 8) } else { Color32::WHITE };
                    let button = egui::Button::new(RichText::new(text).size(15.0).color(ink))
                        .fill(fill)
                        .stroke(Stroke::NONE)
                        .corner_radius(8)
                        .min_size(Vec2::new(124.0, 34.0));
                    if ui.add(button).clicked() {
                        if on { self.stop() } else { self.start() }
                    }
                });
            });
            if on {
                ui.add_space(2.0);
                let port = self.settings.port;
                let main = url(self.ips.first().map_or("127.0.0.1", |s| s), port);
                ui.horizontal(|ui| {
                    ui.add(egui::Label::new(RichText::new(&main).monospace().size(23.0)).selectable(true));
                    ui.add_space(4.0);
                    let fresh = self.copied.is_some_and(|t| t.elapsed() < Duration::from_secs(2));
                    if ui.button(if fresh { "Copied" } else { "Copy" }).clicked() {
                        ui.ctx().copy_text(main.clone());
                        self.copied = Some(Instant::now());
                        ui.ctx().request_repaint_after(Duration::from_secs(2));
                    }
                });
                let note = match self.ips.len() {
                    0 => "No network found, so only this computer can connect.".into(),
                    1 => "Open this address in an FTP program on the same network.".into(),
                    _ => format!("Also at {}", self.ips[1..].iter().map(|ip| url(ip, port)).collect::<Vec<_>>().join(", ")),
                };
                ui.add(egui::Label::new(RichText::new(note).size(12.5).color(p.dim)).wrap());
            }
            if let Some(e) = &self.error {
                ui.add(egui::Label::new(RichText::new(e).color(p.bad)).wrap());
            }
        });
    }

    fn folder(&mut self, ui: &mut Ui) {
        let locked = self.running.is_some();
        card(ui, |ui| {
            heading(ui, "Shared folder");
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add_enabled(!locked, egui::Button::new("Choose…")).clicked() {
                        if let Some(f) = rfd::FileDialog::new().set_directory(&self.settings.folder).pick_folder() {
                            self.set_folder(f);
                        }
                    }
                    if ui.button("Open").on_hover_text("Look at the folder on this computer").clicked() {
                        if let Err(e) = platform::open_folder(&self.settings.folder) {
                            self.error = Some(format!("Could not open the folder: {e}"));
                        }
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        let folder = &self.settings.folder;
                        let path = match folder.strip_prefix(platform::home()) {
                            _ if folder.as_os_str().is_empty() => "None chosen yet".into(),
                            Ok(rest) if cfg!(unix) => std::path::Path::new("~").join(rest).display().to_string(),
                            _ => folder.display().to_string(),
                        };
                        ui.add(egui::Label::new(RichText::new(path).size(16.0)).truncate());
                    });
                });
            });
        });
    }

    /// While sharing the settings are fixed, so only what a visitor needs is shown.
    fn sign_in(&mut self, ui: &mut Ui) {
        let p = palette(ui);
        card(ui, |ui| {
            let s = &self.settings;
            ui.horizontal(|ui| {
                if s.anonymous {
                    ui.label("No password needed");
                } else {
                    heading(ui, "User name");
                    ui.label(RichText::new(&s.user).monospace().size(15.0));
                    ui.add_space(12.0);
                    heading(ui, "Password");
                    let shown = if self.reveal { s.password.clone() } else { "•".repeat(10) };
                    ui.label(RichText::new(shown).monospace().size(15.0));
                    if ui.button(if self.reveal { "Hide" } else { "Show" }).clicked() {
                        self.reveal = !self.reveal;
                    }
                }
            });
            let (text, ink) = match (s.writable, s.anonymous) {
                (false, _) => ("Read-only. Stop sharing to change the settings.", p.dim),
                (true, false) => ("Visitors can upload, rename and delete. Stop sharing to change the settings.", p.dim),
                (true, true) => (OPEN_WARNING, p.warn),
            };
            ui.add(egui::Label::new(RichText::new(text).size(12.5).color(ink)).wrap());
        });
    }

    fn access(&mut self, ui: &mut Ui) {
        let p = palette(ui);
        card(ui, |ui| {
            let s = &mut self.settings;
            ui.horizontal(|ui| {
                ui.add_enabled_ui(!s.anonymous, |ui| {
                    ui.vertical(|ui| {
                        heading(ui, "User name");
                        ui.add(egui::TextEdit::singleline(&mut s.user).desired_width(120.0).margin(Vec2::new(8.0, 6.0)));
                    });
                });
                ui.vertical(|ui| {
                    heading(ui, "Password");
                    ui.horizontal(|ui| {
                        ui.add_enabled(
                            !s.anonymous,
                            egui::TextEdit::singleline(&mut s.password)
                                .password(!self.reveal)
                                .font(egui::TextStyle::Monospace)
                                .desired_width(140.0)
                                .margin(Vec2::new(8.0, 6.0)),
                        );
                        if ui.add_enabled(!s.anonymous, egui::Button::new(if self.reveal { "Hide" } else { "Show" })).clicked() {
                            self.reveal = !self.reveal;
                        }
                        if ui.add_enabled(!s.anonymous, egui::Button::new("New")).on_hover_text("Make a new random password").clicked() {
                            s.password = settings::new_password();
                            self.reveal = true;
                        }
                    });
                });
                ui.vertical(|ui| {
                    heading(ui, "Port");
                    ui.add(egui::TextEdit::singleline(&mut self.port_text).desired_width(64.0).margin(Vec2::new(8.0, 6.0)));
                });
            });
            ui.add_space(4.0);
            ui.columns(2, |c| {
                switch(&mut c[0], &mut s.writable, "Allow changes", "Upload, rename and delete files");
                switch(&mut c[0], &mut s.anonymous, "No password", "Anyone on the network gets in");
                switch(&mut c[1], &mut s.active_mode, "Active mode", "For older FTP programs that need it");
                switch(&mut c[1], &mut s.keep_awake, "Keep awake", "No idle sleep while sharing");
            });
            if s.anonymous && s.writable {
                ui.add(egui::Label::new(RichText::new(OPEN_WARNING).size(12.5).color(p.warn)).wrap());
            }
        });
    }

    fn activity(&mut self, ui: &mut Ui) {
        let p = palette(ui);
        let (transfers, log, sent, received) = {
            let a = self.monitor.lock();
            let t: Vec<Transfer> = a.transfers.values().cloned().collect();
            let l: Vec<Entry> = a.log.iter().rev().cloned().collect();
            (t, l, a.sent, a.received)
        };
        if !transfers.is_empty() {
            ui.ctx().request_repaint_after(Duration::from_millis(150));
        }
        card(ui, |ui| {
            ui.horizontal(|ui| {
                heading(ui, "Activity");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if !log.is_empty() && ui.add(egui::Button::new(RichText::new("Clear").size(12.5)).min_size(Vec2::new(0.0, 24.0))).on_hover_text("Clear the list").clicked() {
                        self.monitor.lock().log.clear();
                    }
                    if sent + received > 0 {
                        heading(ui, &format!("{} sent, {} received", human_bytes(sent), human_bytes(received)));
                    }
                });
            });
            let height = ui.available_height().max(60.0);
            egui::ScrollArea::vertical().max_height(height).auto_shrink([false, false]).show(ui, |ui| {
                for t in &transfers {
                    let done = t.done.load(Ordering::Relaxed);
                    let at = t.offset + done;
                    let speed = done as f64 / t.started.elapsed().as_secs_f64().max(0.05);
                    ui.horizontal(|ui| {
                        let verb = if t.upload { "Receiving" } else { "Sending" };
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let of = if t.total > 0 { format!(" of {}", human_bytes(t.total)) } else { String::new() };
                            heading(ui, &format!("{}{of}, {}/s", human_bytes(at), human_bytes(speed as u64)));
                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                ui.add(egui::Label::new(format!("{verb} {}", t.name)).truncate());
                            });
                        });
                    });
                    let (bar, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 5.0), Sense::hover());
                    ui.painter().rect_filled(bar, 2.5, p.line);
                    let mut fill = bar;
                    if t.total > 0 {
                        fill.set_width(bar.width() * (at as f32 / t.total as f32).min(1.0));
                    } else {
                        // Size unknown: a block that travels along the track.
                        let phase = (t.started.elapsed().as_secs_f32() / 1.6).fract();
                        fill.set_width(bar.width() * 0.25);
                        fill = fill.translate(Vec2::new(bar.width() * 0.75 * (1.0 - (phase * 2.0 - 1.0).abs()), 0.0));
                    }
                    ui.painter().rect_filled(fill, 2.5, p.accent);
                    ui.add_space(4.0);
                }
                if log.is_empty() && transfers.is_empty() {
                    ui.label(RichText::new("Connections and transfers will show up here.").color(p.dim));
                }
                ui.spacing_mut().item_spacing.y = 3.0;
                for e in &log {
                    ui.horizontal(|ui| {
                        let (slot, _) = ui.allocate_exact_size(Vec2::new(46.0, 20.0), Sense::hover());
                        ui.painter().text(slot.left_center(), Align2::LEFT_CENTER, ago(e.when), FontId::proportional(12.0), p.dim);
                        let ink = match e.kind {
                            Kind::Info => p.dim,
                            Kind::Download | Kind::Upload => p.good,
                            Kind::Change => p.text,
                            Kind::Problem => p.bad,
                        };
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            heading(ui, &e.client);
                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                ui.add(egui::Label::new(RichText::new(&e.text).color(ink)).truncate());
                            });
                        });
                    });
                }
            });
        });
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        // Wi-Fi changes and "5 min" labels both go stale without input.
        if self.ips_read.elapsed() > Duration::from_secs(5) {
            self.ips = platform::addresses();
            self.ips_read = Instant::now();
        }
        ctx.request_repaint_after(Duration::from_secs(5));

        let dropped = ctx.input(|i| i.raw.dropped_files.iter().find_map(|f| f.path.clone()));
        if let Some(path) = dropped {
            if self.running.is_some() {
                self.error = Some("Stop sharing before changing the folder.".into());
            } else if path.is_dir() {
                self.set_folder(path);
            } else {
                self.error = Some("Drop a folder here, not a file.".into());
            }
        }

        egui::CentralPanel::default().show(ctx, |ui| {
            ui.style_mut().spacing.item_spacing.y = 10.0;
            egui::Frame::new().inner_margin(8).show(ui, |ui| {
                self.status(ui);
                self.folder(ui);
                if self.running.is_some() {
                    self.sign_in(ui);
                } else {
                    self.access(ui);
                }
                self.activity(ui);
            });
        });

        // Not while typing: one write when a field is left, not one per key.
        if self.settings != self.saved && !ctx.wants_keyboard_input() {
            self.save();
        }
    }

    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        self.stop();
        let _ = self.settings.save();
    }
}

fn main() -> eframe::Result {
    // A Mac takes the icon from the app bundle; an empty one leaves that alone.
    let icon = if cfg!(target_os = "macos") {
        egui::IconData::default()
    } else {
        eframe::icon_data::from_png_bytes(include_bytes!("../packaging/icon.png")).unwrap_or_default()
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Retro FTP Server")
            .with_icon(icon)
            .with_inner_size([620.0, 720.0])
            .with_min_inner_size([560.0, 600.0]),
        ..Default::default()
    };
    eframe::run_native("Retro FTP Server", options, Box::new(|cc| Ok(Box::new(App::new(cc)))))
}
