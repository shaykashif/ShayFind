mod pipe;
#[path = "../../src/profile.rs"]
mod profile;
use base64::{Engine, engine::general_purpose::STANDARD};
use eframe::egui::{self, Color32, Key, RichText, TextureHandle, Ui};
use pipe::Pipe;
use serde_json::{Value, json};
use std::{
    path::Path,
    sync::mpsc::TryRecvError,
    time::{Duration, Instant},
};
use zeroize::{Zeroize, Zeroizing};

const LOGO: &[u8] = include_bytes!("../../../desktop/Brand.png");
const ICE: Color32 = Color32::from_rgb(117, 228, 216);
const DIM: Color32 = Color32::from_rgb(177, 196, 221);
const PANEL: Color32 = Color32::from_rgb(31, 47, 71);
const INK: Color32 = Color32::from_rgb(13, 23, 42);
const TICK: Duration = Duration::from_millis(500);
fn string(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}
fn texture(ctx: &egui::Context, data: &[u8]) -> Option<TextureHandle> {
    let image = image::load_from_memory(data).ok()?.into_rgba8();
    let dims = [image.width() as usize, image.height() as usize];
    Some(ctx.load_texture(
        "preview",
        egui::ColorImage::from_rgba_unmultiplied(dims, image.as_raw()),
        Default::default(),
    ))
}
fn panel() -> egui::Frame {
    egui::Frame::new()
        .fill(PANEL)
        .inner_margin(14)
        .corner_radius(16)
        .stroke(egui::Stroke::new(1.0_f32, Color32::from_white_alpha(24)))
}
fn action(ui: &mut Ui, label: &str) -> bool {
    ui.add(egui::Button::new(RichText::new(label).strong().color(INK)).fill(ICE))
        .clicked()
}
#[derive(PartialEq, Clone, Copy)]
enum Page {
    Find,
    Ask,
    Folders,
    Models,
    Photo,
}

struct Desktop {
    logo: TextureHandle,
    service: Option<Pipe>,
    setup: Option<Pipe>,
    packs: Vec<Value>,
    loading: String,
    progress: f32,
    password: String,
    confirmation: String,
    new: bool,
    state: Value,
    error: String,
    page: Page,
    path: String,
    query: String,
    selected: usize,
    hits: Vec<Value>,
    images: Vec<Option<TextureHandle>>,
    message: String,
    generation: u64,
    pending: Option<Instant>,
    searching: bool,
    focus: bool,
    refresh: Instant,
    last: Instant,
    idle: bool,
    smoke: bool,
    started: Instant,
}
impl Drop for Desktop {
    fn drop(&mut self) {
        self.password.zeroize();
        self.confirmation.zeroize();
    }
}
impl Desktop {
    fn new(ctx: &egui::Context, smoke: bool) -> Self {
        let mut theme = egui::Visuals::dark();
        theme.panel_fill = INK;
        theme.widgets.inactive.weak_bg_fill = Color32::from_rgb(46, 65, 93);
        theme.widgets.hovered.weak_bg_fill = Color32::from_rgb(59, 87, 118);
        theme.selection.bg_fill = Color32::from_rgb(36, 102, 118);
        theme.override_text_color = Some(Color32::from_rgb(240, 247, 255));
        theme.extreme_bg_color = Color32::from_rgb(15, 28, 47);
        ctx.set_visuals(theme);
        ctx.style_mut(|s| {
            s.spacing.item_spacing = egui::vec2(9., 9.);
            s.spacing.button_padding = egui::vec2(13., 8.);
            s.animation_time = 0.1;
            for w in [
                &mut s.visuals.widgets.inactive,
                &mut s.visuals.widgets.hovered,
                &mut s.visuals.widgets.active,
            ] {
                w.corner_radius = 10.into();
            }
        });
        let new = profile::location().is_some_and(|p| !p.join("catalog.db").exists());
        Self {
            logo: texture(ctx, LOGO).unwrap(),
            service: None,
            setup: None,
            packs: vec![],
            loading: String::new(),
            progress: 0.,
            password: String::new(),
            confirmation: String::new(),
            new,
            state: Value::Null,
            error: String::new(),
            page: Page::Find,
            path: String::new(),
            query: String::new(),
            selected: 0,
            hits: vec![],
            images: vec![],
            message: String::new(),
            generation: 0,
            pending: None,
            searching: false,
            focus: true,
            refresh: Instant::now(),
            last: Instant::now(),
            idle: false,
            smoke,
            started: Instant::now(),
        }
    }
    fn send(&mut self, mut req: Value) {
        let op = string(&req["op"]).to_owned();
        req["id"] = json!([op, self.generation]);
        if let Some(pipe) = &mut self.service {
            if pipe.send(req).is_err() {
                self.error = "The local service stopped.".into();
            }
        }
    }
    fn reset(&mut self) {
        self.generation += 1;
        self.hits.clear();
        self.images.clear();
        self.message.clear();
        self.error.clear();
        self.pending = None;
        self.searching = false;
        self.selected = 0;
    }
    fn navigate(&mut self, page: Page) {
        self.reset();
        self.focus = true;
        self.path.clear();
        self.page = page;
        if page == Page::Models && self.setup.is_none() {
            self.loading = "list".into();
        }
    }
    fn start_setup(&mut self, ctx: &egui::Context) {
        self.progress = 0.;
        match Pipe::installer(ctx, &self.loading) {
            Ok(pipe) => self.setup = Some(pipe),
            Err(_) => {
                self.error = "Cannot start the model installer.".into();
                self.loading.clear();
            }
        }
    }
    fn poll(&mut self, ctx: &egui::Context) {
        if !self.loading.is_empty() && self.setup.is_none() {
            self.start_setup(ctx);
        }
        while let Some(pipe) = &self.setup {
            let r = match pipe.replies.try_recv() {
                Ok(r) => r,
                Err(TryRecvError::Empty) => break,
                Err(_) => json!({"error":"The installer stopped."}),
            };
            if r["progress"].is_object() {
                let p = &r["progress"];
                self.progress = (p["received"].as_f64().unwrap_or_default()
                    / p["total"].as_f64().unwrap_or(1.).max(1.))
                    as f32;
                continue;
            }
            self.setup = None;
            self.loading.clear();
            if let Some(items) = r["packs"].as_array() {
                self.packs = items.clone();
            } else if r["complete"] == true {
                self.send(json!({"op":"reload_packs"}));
                self.loading = "list".into();
                ctx.request_repaint();
            } else {
                self.error = string(&r["error"]).to_owned();
            }
        }
        while let Some(pipe) = &self.service {
            let r = match pipe.replies.try_recv() {
                Ok(r) => r,
                Err(TryRecvError::Empty) => break,
                Err(_) => {
                    self.error = if self.state.is_null() {
                        "Cannot unlock this library. Check your passphrase and local permissions."
                    } else {
                        "The service closed. Unlock to try again."
                    }
                    .into();
                    self.service = None;
                    self.state = Value::Null;
                    self.hits.clear();
                    self.images.clear();
                    self.query.clear();
                    break;
                }
            };
            let op = string(&r["id"][0]);
            let query = matches!(
                op,
                "names" | "answer" | "search" | "related" | "example" | "quote" | "suggest"
            );
            if query && r["id"][1] != self.generation {
                continue;
            }
            if query && op != "names" {
                self.searching = false;
            }
            if r["ok"] != true {
                self.error = string(&r["error"]).into();
                continue;
            }
            if r["folders"].is_array() {
                if self.state.is_null() {
                    self.focus = true;
                    self.new = false;
                }
                if op == "add" {
                    self.error.clear();
                    self.path.clear();
                }
                self.state = r;
                continue;
            }
            if op == "suggest" {
                self.message = format!("Suggested filename   {}", string(&r["suggestion"]));
            } else if let Some(rows) = r["results"].as_array() {
                if op == "names" && (!self.searching || rows.is_empty()) {
                    continue;
                }
                self.hits = rows.clone();
                self.selected = 0;
                self.images = rows
                    .iter()
                    .map(|row| texture(ctx, &STANDARD.decode(row["thumbnail"].as_str()?).ok()?))
                    .collect();
                self.message = if r["fallback"] == true {
                    "Showing source passages".into()
                } else if self.hits.is_empty() {
                    "No matches. Try fewer words or check Folders.".into()
                } else {
                    format!(
                        "{} matches   ·   {:.1} ms",
                        rows.len(),
                        r["ms"].as_f64().unwrap_or_default()
                    )
                };
            }
        }
    }
    fn access(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        ui.add_space(44.);
        ui.vertical_centered(|ui|{
            ui.image((self.logo.id(),egui::vec2(92.,92.)));
            ui.heading("ShayFind");
            ui.label(RichText::new(if self.new {"Create your private search library"} else {"Unlock your library"}).size(19.));
            ui.add_space(10.);
            if self.service.is_some(){ui.spinner();return;}
            if self.new {ui.label(RichText::new("Use at least 10 characters. Keep your passphrase safe. It cannot be recovered.").color(DIM));}
            let edit=ui.add(egui::TextEdit::singleline(&mut self.password).password(true).hint_text("Passphrase").desired_width(330.).margin(11));
            if self.focus {edit.request_focus();self.focus=false;}
            if self.new {ui.add(egui::TextEdit::singleline(&mut self.confirmation).password(true).hint_text("Confirm passphrase").desired_width(330.).margin(11));}
            if self.smoke && self.error.is_empty(){self.password="isolated desktop test".into(); self.confirmation=self.password.clone();}
            if action(ui,if self.new {"Create library"} else {"Unlock"}) || ctx.input(|i| i.key_pressed(Key::Enter)) || (self.smoke && self.error.is_empty()) {
                if self.password.is_empty() || self.password.len()>65536 || (self.new && self.password.chars().count()<10){
                    self.error="Enter a valid passphrase.".into();
                } else if self.new && self.password!=self.confirmation {self.error="The passphrases differ.".into();}
                else {
                    self.error.clear();self.confirmation.zeroize();
                    match Pipe::unlock(&ctx,Zeroizing::new(std::mem::take(&mut self.password))) {
                        Ok(child)=>{self.service=Some(child);self.send(json!({"op":"status"}));}
                        Err(_)=> self.error="ShayFindService could not start.".into()
                    }
                }
            }
        });
    }
    fn top(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            let img = egui::Image::new((self.logo.id(), egui::vec2(39., 39.)));
            if ui
                .add(egui::Button::image(img).frame(false))
                .on_hover_text("Home")
                .clicked()
            {
                self.query.clear();
                self.navigate(Page::Find);
            }
            ui.heading("ShayFind");
            ui.add_space(12.);
            for (p, title) in [
                (Page::Find, "Search"),
                (Page::Ask, "Questions"),
                (Page::Folders, "Folders"),
                (Page::Models, "Models"),
            ] {
                if ui
                    .selectable_label(self.page == p, RichText::new(title).size(15.))
                    .clicked()
                {
                    self.navigate(p);
                    if matches!(p, Page::Find | Page::Ask) && !self.query.is_empty() {
                        self.pending = Some(Instant::now());
                    }
                }
            }
        });
        ui.add_space(10.);
    }
    fn entry(&mut self, ui: &mut Ui, folder: bool) {
        let mut submit = false;
        panel().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                if ui.button("Browse…").clicked() {
                    if let Some(path) = pipe::choose(folder) {
                        self.path = path;
                    }
                }
                ui.add(
                    egui::TextEdit::singleline(&mut self.path)
                        .hint_text("Paste a local path or drop it here")
                        .desired_width((ui.available_width() - 110.).max(80.))
                        .margin(8),
                );
                submit = action(ui, if folder { "Add folder" } else { "Find similar" });
            });
        });
        if submit || ui.input(|i| i.key_pressed(Key::Enter)) {
            self.error.clear();
            if folder {
                self.send(json!({"op":"add","path":self.path}));
            } else {
                self.reset();
                self.searching = true;
                self.send(json!({"op":"example","path":self.path}));
            }
        }
    }
    fn folders(&mut self, ui: &mut Ui) {
        ui.heading("Your folders");
        ui.label(
            RichText::new(
                "Only folders you select are indexed. Removing a folder leaves its files in place.",
            )
            .color(DIM),
        );
        self.entry(ui, true);
        egui::ScrollArea::vertical().show(ui, |ui| {
            for path in self.state["folders"]
                .as_array()
                .cloned()
                .unwrap_or_default()
            {
                ui.horizontal_wrapped(|ui| {
                    if ui.button("Remove").clicked() {
                        self.send(json!({"op":"remove","path":path}));
                    }
                    ui.label(string(&path));
                });
            }
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                if ui.button("Rescan").clicked() {
                    self.send(json!({"op":"rescan"}));
                }
                if ui.button("Clear learned preferences").clicked() {
                    self.send(json!({"op":"clear_learning"}));
                }
            });
            ui.label("Text search language");
            ui.horizontal(|ui| {
                for (model, title) in [("mini", "English"), ("multi", "Multilingual")] {
                    if ui
                        .selectable_label(self.state["model"] == model, title)
                        .clicked()
                    {
                        self.send(json!({"op":"language","query":model}));
                    }
                }
            });
        });
    }
    fn models(&mut self, ui: &mut Ui) {
        ui.heading("Optional models");
        ui.label(RichText::new("Downloads contact the model providers. Your files and searches stay on this device.").color(DIM));
        egui::ScrollArea::vertical().show(ui, |ui| {
            for item in &self.packs {
                let id = string(&item["id"]);
                let (title, detail) = match id {
                    "photos" => ("Photos", "Search pictures by description or example"),
                    "languages" => ("Languages", "Enable multilingual text search in Folders"),
                    "recordings" => ("Recordings", "Transcribe audio and video locally"),
                    "assistant" => ("Assistant", "Select quotes and suggest filenames with Qwen"),
                    _ => continue,
                };
                panel().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        ui.vertical(|ui| {
                            ui.strong(title);
                            ui.label(RichText::new(detail).color(DIM));
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if item["installed"] == true {
                                ui.colored_label(ICE, "Installed");
                            } else if id == self.loading {
                                if ui.button("Cancel").clicked() {
                                    if let Some(p) = &mut self.setup {
                                        p.input.take();
                                    }
                                }
                                ui.add(
                                    egui::ProgressBar::new(self.progress)
                                        .desired_width(94.)
                                        .show_percentage(),
                                );
                            } else if self.loading.is_empty()
                                && action(
                                    ui,
                                    &format!(
                                        "Download   {:.0} MB",
                                        item["bytes"].as_f64().unwrap_or(0.) / 1e6
                                    ),
                                )
                            {
                                self.error.clear();
                                self.loading = id.into();
                                ui.ctx().request_repaint();
                            }
                        });
                    });
                });
            }
            ui.collapsing("Model licenses and terms", |ui| {
                ui.label(include_str!(
                    "../../../../search/release/OPTIONAL-MODELS.txt"
                ));
            });
        });
    }
    fn perform(&mut self, op: &str) {
        let Some(hit) = self.hits.get(self.selected) else {
            return;
        };
        let request =
            json!({"op":op,"file":hit["file"],"start":hit["start"],"query":self.query.trim()});
        if op == "related" {
            self.reset();
            self.searching = true;
        }
        self.send(request);
    }
    fn search(&mut self, ui: &mut Ui) {
        let ask = self.page == Page::Ask;
        if self.page == Page::Photo {
            self.entry(ui, false);
        } else {
            panel().show(ui, |ui| {
                ui.horizontal(|ui| {
                    let edit = ui.add(
                        egui::TextEdit::singleline(&mut self.query)
                            .font(egui::TextStyle::Heading)
                            .desired_width((ui.available_width() - 116.).max(110.))
                            .frame(false)
                            .hint_text(if ask {
                                "Ask a question about your files"
                            } else {
                                "Find files by name or meaning"
                            }),
                    );
                    if self.focus {
                        edit.request_focus();
                        self.focus = false;
                    }
                    if edit.changed() {
                        self.reset();
                        self.pending = Some(Instant::now() + Duration::from_millis(140));
                    }
                    if ask {
                        if ui.button("Find quote").clicked() && !self.query.trim().is_empty() {
                            self.reset();
                            self.searching = true;
                            self.send(json!({"op":"quote","query":self.query.trim()}));
                        }
                    } else if ui.button("By photo").clicked() {
                        self.navigate(if self.state["photos"] == true {
                            Page::Photo
                        } else {
                            Page::Models
                        });
                    }
                });
            });
        }
        if self.pending.is_some_and(|due| Instant::now() >= due) {
            self.pending = None;
            if !self.query.trim().is_empty() {
                self.searching = true;
                if !ask {
                    self.send(json!({"op":"names","query":self.query.trim()}));
                }
                self.send(json!({"op":if ask{"answer"}else{"search"},"query":self.query.trim()}));
            }
        }
        if self.searching {
            ui.spinner();
        }
        if !self.message.is_empty() {
            ui.label(RichText::new(&self.message).color(ICE));
        }
        if self.hits.is_empty() {
            if !self.searching && self.message.is_empty() {
                ui.add_space(24.);
                ui.vertical_centered(|ui| {
                    if self.state["folders"].as_array().is_none_or(Vec::is_empty) {
                        ui.heading("Where should ShayFind look?");
                        ui.label("Choose a local folder to start searching.");
                        if action(ui, "Choose folders") {
                            self.navigate(Page::Folders);
                        }
                    } else {
                        ui.label(
                            RichText::new(if ask {
                                "Answers come from matching passages in your files."
                            } else {
                                "Try a phrase, a filename, or a filter like type:pdf"
                            })
                            .color(DIM),
                        );
                    }
                });
            }
            return;
        }
        let mut scroll = false;
        if ui.input(|i| i.key_pressed(Key::ArrowDown)) {
            self.selected = (self.selected + 1).min(self.hits.len() - 1);
            scroll = true;
        }
        if ui.input(|i| i.key_pressed(Key::ArrowUp)) {
            self.selected = self.selected.saturating_sub(1);
            scroll = true;
        }
        let mut op = None;
        if ui.input(|i| i.key_pressed(Key::Enter)) {
            op = Some("open");
        }
        ui.horizontal_wrapped(|ui| {
            for (cmd, title) in [
                ("open", "Open"),
                ("reveal", "Show in folder"),
                ("related", "Related"),
                ("suggest", "Suggest filename"),
            ] {
                if ui.button(title).clicked() {
                    op = Some(cmd);
                }
            }
        });
        egui::ScrollArea::vertical()
            .id_salt(self.generation)
            .show(ui, |ui| {
                for (idx, row) in self.hits.iter().enumerate() {
                    let path = Path::new(string(&row["path"]));
                    let active = idx == self.selected;
                    let fill = if active {
                        Color32::from_rgb(32, 69, 89)
                    } else {
                        PANEL
                    };
                    let response = panel()
                        .fill(fill)
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                if let Some(im) = &self.images[idx] {
                                    ui.add(egui::Image::new(im).max_size(egui::vec2(80., 70.)));
                                }
                                ui.vertical(|ui| {
                                    let name =
                                        path.file_name().unwrap_or_default().to_string_lossy();
                                    ui.add(
                                        egui::Label::new(RichText::new(name).size(16.).strong())
                                            .truncate(),
                                    );
                                    let brief = string(&row["snippet"])
                                        .split_whitespace()
                                        .collect::<Vec<_>>()
                                        .join(" ");
                                    if !brief.is_empty() {
                                        ui.add(if ask || active {
                                            egui::Label::new(brief).wrap()
                                        } else {
                                            egui::Label::new(brief).truncate()
                                        });
                                    }
                                    let mut kind = string(&row["kind"]).to_uppercase();
                                    if let Some(p) = row["page"].as_i64() {
                                        kind += &format!("   ·   p. {p}");
                                    }
                                    if let Some(t) = row["start"].as_f64() {
                                        kind += &format!(
                                            "   ·   {}:{:02}",
                                            t as u64 / 60,
                                            t as u64 % 60
                                        );
                                    }
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(format!(
                                                "{kind}     {}",
                                                path.parent().unwrap_or(Path::new("")).display()
                                            ))
                                            .color(DIM)
                                            .size(12.),
                                        )
                                        .truncate(),
                                    );
                                });
                            });
                        })
                        .response
                        .interact(egui::Sense::click());
                    if response.clicked() {
                        self.selected = idx;
                    }
                    if response.double_clicked() {
                        op = Some("open");
                    }
                    if scroll && active {
                        response.scroll_to_me(None);
                    }
                    response.on_hover_text(string(&row["path"]));
                }
            });
        if let Some(op) = op {
            self.perform(op);
        }
    }
}

impl eframe::App for Desktop {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll(ctx);
        let now = Instant::now();
        if !self.state.is_null() {
            if ctx.input(|i| !i.events.is_empty()) {
                self.last = now;
                self.idle = false;
            }
            if !self.idle && self.last.elapsed() > Duration::from_secs(90) && !self.searching {
                self.idle = true;
                self.send(json!({"op":"idle"}));
            }
            if now >= self.refresh {
                self.send(json!({"op":"status"}));
                self.refresh = now
                    + if self.state["busy"] == true {
                        TICK
                    } else {
                        Duration::from_secs(3)
                    };
            }
            if ctx.input(|i| i.key_pressed(Key::Escape)) {
                self.navigate(Page::Find);
                self.query.clear();
            }
            if let Some(p) = ctx.input(|i| i.raw.dropped_files.first()?.path.clone()) {
                self.navigate(if p.is_dir() {
                    Page::Folders
                } else {
                    Page::Photo
                });
                self.path = p.display().to_string();
            }
            egui::TopBottomPanel::bottom("status")
                .frame(egui::Frame::new().fill(INK).inner_margin(14))
                .show(ctx, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.colored_label(
                            ICE,
                            if self.state["busy"] == true {
                                "Indexing…"
                            } else {
                                "Local library"
                            },
                        );
                        ui.colored_label(
                            DIM,
                            format!(
                                "{} files   ·   {} passages",
                                self.state["files"], self.state["passages"]
                            ),
                        );
                        if !string(&self.state["warning"]).is_empty() {
                            ui.label(string(&self.state["warning"]));
                        }
                    });
                });
        }
        if !self.error.is_empty() {
            egui::TopBottomPanel::bottom("error").show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    if ui.button("Dismiss").clicked() {
                        self.error.clear();
                    }
                    ui.colored_label(Color32::LIGHT_RED, &self.error);
                });
            });
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(INK).inner_margin(23))
            .show(ctx, |ui| {
                if self.state.is_null() {
                    self.access(ui);
                } else {
                    self.top(ui);
                    match self.page {
                        Page::Folders => self.folders(ui),
                        Page::Models => self.models(ui),
                        _ => self.search(ui),
                    }
                }
            });
        if self.smoke {
            if !self.error.is_empty() || self.started.elapsed() > Duration::from_secs(40) {
                eprintln!("Desktop self-test failed. {}", self.error);
                std::process::exit(1);
            }
            if !self.state.is_null() {
                if self.page != Page::Models {
                    self.navigate(Page::Models);
                }
                if self.packs.len() == 4 {
                    self.smoke = false;
                    println!("ShayFind desktop ready");
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
        if !self.loading.is_empty() && self.setup.is_none() {
            ctx.request_repaint();
        }
        ctx.request_repaint_after(
            self.pending
                .map(|d| d.saturating_duration_since(now))
                .unwrap_or(TICK),
        );
    }
}
fn main() -> eframe::Result {
    let smoke = std::env::args().nth(1).as_deref() == Some("--self-test");
    if smoke {
        let home = profile::location().unwrap();
        assert!(
            std::env::var_os("SHAYFIND_TEST_HOME").is_some()
                && home.is_absolute()
                && !home.exists(),
            "Use a fresh isolated test profile"
        );
    }
    let viewport = egui::ViewportBuilder::default()
        .with_inner_size([840., 590.])
        .with_min_inner_size([620., 440.])
        .with_icon(eframe::icon_data::from_png_bytes(LOGO).unwrap());
    eframe::run_native(
        "ShayFind",
        eframe::NativeOptions {
            viewport,
            ..Default::default()
        },
        Box::new(move |cc| Ok(Box::new(Desktop::new(&cc.egui_ctx, smoke)))),
    )
}
