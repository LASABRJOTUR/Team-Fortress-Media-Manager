//! The window. It draws the worker's latest `State` and sends `Command`s back.

use crate::archive;
use crate::decal::{self, Item, Match, PALETTES, Overlay, Order};
use crate::library::{Hud, OnConflict};
use crate::model::{self, Class, View};
use crate::picture::{self, Fit};
use crate::spray::Spray;
use crate::steam;
use crate::worker::{Command, ItemFiles, Message, Shared, SharedState, State, Target, Tutorial};
use eframe::egui::{
    self, Align, Role, Align2, Button, Color32, CornerRadius, FontData, FontDefinitions, FontFamily,
    FontId, Frame, Key, Layout, Margin, Modal, Panel, Popup, Pos2, Rect, Response, RichText,
    ScrollArea, Sense, Stroke, StrokeKind, TextEdit, Ui, UiBuilder, Vec2, WidgetInfo,
    pos2, vec2,
};
use image::RgbaImage;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::Sender;

// Warm browns and cream from TF2's own menus, with the icon's rust brown for
// whatever is switched on. Red is only for removing things and for errors.
const WALL: Color32 = Color32::from_rgb(0x2F, 0x2B, 0x28);
const PLATE: Color32 = Color32::from_rgb(0x40, 0x3A, 0x35);
const PLATE_HOVER: Color32 = Color32::from_rgb(0x4E, 0x47, 0x40);
const EDGE: Color32 = Color32::from_rgb(0x6B, 0x61, 0x57);
const CREAM: Color32 = Color32::from_rgb(0xF0, 0xE6, 0xD0);
const MUTED: Color32 = Color32::from_rgb(0xBC, 0xB0, 0x9F);
const RUST: Color32 = Color32::from_rgb(0x9E, 0x54, 0x22);
const RUST_HOVER: Color32 = Color32::from_rgb(0xAE, 0x60, 0x2B);
const RED: Color32 = Color32::from_rgb(0xA8, 0x3A, 0x35);
const ERROR_TEXT: Color32 = Color32::from_rgb(0xF4, 0x9C, 0x8A);

const ROW_HEIGHT: f32 = 46.0;
const PAD: i8 = 16;

fn condensed(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("condensed".into()))
}

pub fn set_style(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    for (name, bytes) in [
        ("barlow", include_bytes!("../assets/Barlow-Medium.ttf").as_slice()),
        ("barlow-condensed", include_bytes!("../assets/BarlowCondensed-SemiBold.ttf").as_slice()),
    ] {
        fonts.font_data.insert(name.into(), Arc::new(FontData::from_static(bytes)));
    }
    let fallback = fonts.families[&FontFamily::Proportional].clone();
    fonts.families.get_mut(&FontFamily::Proportional).unwrap().insert(0, "barlow".into());
    let mut family = vec!["barlow-condensed".to_string()];
    family.extend(fallback);
    fonts.families.insert(FontFamily::Name("condensed".into()), family);
    ctx.set_fonts(fonts);
    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(|style| {
        use egui::TextStyle::*;
        style.text_styles.insert(Heading, condensed(28.0));
        style.text_styles.insert(Body, FontId::proportional(15.0));
        style.text_styles.insert(Button, FontId::proportional(15.0));
        style.text_styles.insert(Small, FontId::proportional(13.0));
        style.spacing.button_padding = vec2(12.0, 6.0);
        style.spacing.item_spacing = vec2(8.0, 6.0);
        style.interaction.selectable_labels = false;
        let v = &mut style.visuals;
        v.panel_fill = WALL;
        v.window_fill = PLATE;
        v.window_stroke = Stroke::new(1.0, EDGE);
        v.extreme_bg_color = WALL;
        v.selection.bg_fill = RUST;
        v.selection.stroke = Stroke::new(1.0, CREAM);
        v.hyperlink_color = CREAM;
        v.override_text_color = Some(CREAM);
        let w = &mut v.widgets;
        for (state, fill) in [
            (&mut w.noninteractive, PLATE),
            (&mut w.inactive, PLATE),
            (&mut w.hovered, PLATE_HOVER),
            (&mut w.active, EDGE),
            (&mut w.open, PLATE_HOVER),
        ] {
            state.bg_fill = fill;
            state.weak_bg_fill = fill;
            state.bg_stroke = Stroke::new(1.0, EDGE);
            state.fg_stroke = Stroke::new(1.5, CREAM);
            state.corner_radius = CornerRadius::same(3);
            state.expansion = 0.0;
        }
    });
}

enum Dialog {
    Rename { path: PathBuf, folder: String, text: String, focused: bool },
    Remove { path: PathBuf, name: String },
    RemoveSpray { path: PathBuf, name: String },
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Tab {
    Huds,
    Sprays,
    Decals,
}

const FRONT: View = View { yaw: 0.0, pitch: 0.12, zoom: 1.0, shift: [0.0; 2] };

/// Where the camera starts. Demoman's buttons sit on top of his shoulders, so
/// look down on him a little.
fn start_view(flair: Option<Class>) -> View {
    View { pitch: if flair == Some(Class::Demoman) { 0.55 } else { FRONT.pitch }, ..FRONT }
}

/// Choices on the item decal tab. The picture itself lives in `State` until
/// it's saved or dropped, and never on disk.
struct DecalOptions {
    item: Option<Item>,
    fit: Fit,
    palette: Option<usize>,
    how: Match,
    view: View,
    class: Class,
    /// Which picture is in each quarter of the Flair! sheet, and the set of
    /// pictures that arrangement was made for.
    order: (u64, Order),
}

/// Everything the picture on the model depends on.
#[derive(Clone, Copy, PartialEq)]
struct SkinKey {
    pictures: u64,
    files: u64,
    fit: Fit,
    palette: Option<usize>,
    how: Match,
    order: Order,
}

/// Everything the 3D preview depends on, so it's only redrawn when needed.
#[derive(Clone, Copy, PartialEq)]
struct PreviewKey {
    pictures: u64,
    files: u64,
    fit: Fit,
    palette: Option<usize>,
    how: Match,
    order: Order,
    view: View,
    draft: bool,
    size: [u32; 2],
}

pub struct App {
    tx: Sender<Command>,
    shared: SharedState,
    dialog: Option<Dialog>,
    tab: Tab,
    spray_fit: Fit,
    decal: DecalOptions,
    preview: Option<(PreviewKey, egui::TextureHandle)>,
    skin: Option<(SkinKey, RgbaImage)>,
    zoomed_at: f64,
    pictures: HashMap<u64, egui::TextureHandle>,
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.draw(ui);
    }
}

impl App {
    pub fn new(tx: Sender<Command>, shared: SharedState) -> Self {
        Self {
            tx,
            shared,
            dialog: None,
            tab: Tab::Huds,
            spray_fit: Fit::Whole,
            decal: DecalOptions { item: None, fit: Fit::Crop, palette: None, how: Match::Brightness, view: FRONT, class: Class::Heavy, order: (0, [0; 4]) },
            preview: None,
            skin: None,
            zoomed_at: f64::MIN,
            pictures: HashMap::new(),
        }
    }

    pub fn show_tab(&mut self, tab: Tab) {
        self.tab = tab;
    }

    fn send(&self, command: Command) {
        let _ = self.tx.send(command);
    }

    fn fail(&self, text: String) {
        self.send(Command::Say(Message { text, is_error: true }));
    }

    pub fn draw(&mut self, ui: &mut Ui) {
        let state = self.shared.lock().unwrap().clone();
        let (dropped, hovering) = ui.input(|i| {
            let paths: Vec<_> = i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect();
            (paths, !i.raw.hovered_files.is_empty())
        });
        if !dropped.is_empty() {
            self.give(dropped);
        }
        if state.ready {
            if state.tf2.is_some() {
                self.main_view(ui, &state);
            } else {
                self.missing_tf2_view(ui, &state);
            }
        } else {
            egui::CentralPanel::default().show(ui, |_| {});
        }
        self.dialogs(ui, &state);
        if hovering {
            drop_overlay(ui.ctx(), self.tab);
        }
    }

    /// Files dropped on the window or picked with Browse go to the open tab.
    fn give(&mut self, files: Vec<PathBuf>) {
        self.send(match self.tab {
            Tab::Huds => Command::Add(files),
            Tab::Sprays => Command::AddSprays(files, self.spray_fit),
            Tab::Decals => Command::LoadPictures(files),
        });
    }

    fn missing_tf2_view(&mut self, ui: &mut Ui, state: &State) {
        egui::CentralPanel::default().frame(Frame::new().fill(WALL).inner_margin(24)).show(ui, |ui| {
            ui.add_space(ui.available_height() * 0.3);
            ui.heading("TF2 wasn't found on this PC");
            ui.label(RichText::new("Pick your Team Fortress 2 folder. In Steam, right-click TF2, then Manage, then Browse local files to see where it is.").color(MUTED));
            ui.add_space(12.0);
            if ui.add(Button::new("Choose TF2 folder").fill(RUST)).clicked() {
                self.pick_tf2_dir(ui.ctx());
            }
            if let Some(m) = &state.message {
                ui.add_space(8.0);
                ui.colored_label(if m.is_error { ERROR_TEXT } else { CREAM }, &m.text);
            }
        });
    }

    fn main_view(&mut self, ui: &mut Ui, state: &State) {
        Panel::top("header")
            .frame(Frame::new().fill(WALL).inner_margin(Margin { left: PAD, right: PAD, top: 14, bottom: 14 }))
            .show_separator_line(false)
            .show(ui, |ui| self.header(ui, state));
        Panel::bottom("footer")
            .frame(Frame::new().fill(WALL).inner_margin(Margin { left: PAD, right: PAD, top: 8, bottom: 10 }))
            .show_separator_line(false)
            .show(ui, |ui| self.footer(ui, state));
        egui::CentralPanel::default()
            .frame(Frame::new().fill(WALL).inner_margin(Margin::symmetric(PAD, 0)))
            .show(ui, |ui| match self.tab {
                Tab::Huds => self.list(ui, state),
                Tab::Sprays => self.spray_list(ui, state),
                Tab::Decals => self.decal_view(ui, state),
            });
    }

    fn header(&mut self, ui: &mut Ui, state: &State) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 20.0;
            for (tab, label) in [(Tab::Huds, "HUDs"), (Tab::Sprays, "Sprays"), (Tab::Decals, "Item decals")] {
                let on = self.tab == tab;
                let text = RichText::new(label).font(condensed(26.0)).color(if on { CREAM } else { MUTED });
                let r = ui.add(egui::Label::new(text).sense(Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand);
                r.widget_info(|| WidgetInfo::selected(Role::Tab, true, on, label));
                if on || r.has_focus() {
                    let y = r.rect.bottom() + 2.0;
                    ui.painter().hline(r.rect.x_range(), y, Stroke::new(3.0, if on { RUST_HOVER } else { MUTED }));
                }
                if r.clicked() && !on {
                    self.tab = tab;
                    self.send(Command::ClearMessage);
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if state.running {
                    ui.label(RichText::new("TF2 is running").color(MUTED));
                } else if ui.button("Launch TF2").clicked()
                    && let Err(e) = steam::launch()
                {
                    self.fail(format!("Couldn't start TF2 through Steam: {e}"));
                }
                // Laid out from the right, so this lands to the button's left.
                ui.add_space(6.0);
                ui.label(RichText::new(concat!("v", env!("CARGO_PKG_VERSION"))).small().color(MUTED));
            });
        });
    }

    fn list(&mut self, ui: &mut Ui, state: &State) {
        let any_on = state.huds.iter().any(|h| h.active);
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 5.0;
            let row = Row { name: "Default TF2 HUD", note: None, on: !any_on, next: state.pending == Some(None) };
            if row.show(ui, "default", false).0.clicked() {
                self.choose(state, None, !any_on);
            }
            for hud in &state.huds {
                self.hud_row(ui, state, hud);
            }
            if state.huds.is_empty() {
                ui.add_space(10.0);
                ui.label(RichText::new("HUDs you add show up here. Click one to switch to it.").color(MUTED));
            }
        });
    }

    fn hud_row(&mut self, ui: &mut Ui, state: &State, hud: &Hud) {
        let target = Some(hud.path.clone());
        let row = Row {
            name: &hud.name,
            note: hud.problem,
            on: hud.active,
            next: state.pending.as_ref() == Some(&target),
        };
        let (response, dots) = row.show(ui, &hud.path, true);
        // With several on at once, clicking one of them turns the others off.
        let only_one_on = state.huds.iter().filter(|h| h.active).count() == 1;
        if response.clicked() {
            self.choose(state, target, hud.active && only_one_on);
        }
        let mut menu = |ui: &mut Ui| {
            ui.set_min_width(150.0);
            if ui.button("Rename").clicked() {
                self.dialog = Some(Dialog::Rename {
                    path: hud.path.clone(),
                    folder: hud.folder.clone(),
                    text: hud.name.clone(),
                    focused: false,
                });
            }
            if ui.button("Open folder").clicked()
                && let Err(e) = open::that_detached(&hud.path)
            {
                self.fail(format!("Couldn't open the folder: {e}"));
            }
            if hud.found && ui.button("This isn't a HUD").on_hover_text("Leave this folder alone when switching").clicked() {
                self.send(Command::NotAHud(hud.path.clone()));
            }
            if ui.button("Remove").clicked() {
                self.dialog = Some(Dialog::Remove { path: hud.path.clone(), name: hud.name.clone() });
            }
        };
        if let Some(dots) = dots {
            Popup::menu(&dots).show(&mut menu);
        }
        Popup::context_menu(&response).id(response.id.with("context")).show(&mut menu);
    }

    fn choose(&self, state: &State, target: Target, already_on: bool) {
        if state.pending.as_ref() == Some(&target) || (already_on && state.pending.is_some()) {
            self.send(Command::CancelPending);
        } else if !already_on {
            self.send(Command::Switch(target));
        }
    }

    fn footer(&mut self, ui: &mut Ui, state: &State) {
        self.status(ui, state);
        ui.add_space(4.0);
        // The decal tab has its own drop area until it has a picture.
        if self.tab != Tab::Decals {
            self.drop_area(ui, 72.0);
            ui.add_space(2.0);
        }
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let change = ui.add(Button::new(RichText::new("Change").small().underline()).frame(false));
                if change.on_hover_text("Use a different TF2 folder").clicked() {
                    self.pick_tf2_dir(ui.ctx());
                }
                let path = state.tf2.as_ref().map(|p| p.display().to_string()).unwrap_or_default();
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.add(egui::Label::new(RichText::new(&path).small().color(MUTED)).truncate()).on_hover_text(path);
                });
            });
        });
    }

    fn status(&self, ui: &mut Ui, state: &State) {
        let on = state.huds.iter().filter(|h| h.active).count();
        let (text, color) = if let Some(busy) = &state.busy {
            (format!("{busy}…"), CREAM)
        } else if let Some(m) = state.message.as_ref().filter(|_| self.tab != Tab::Huds) {
            (m.text.clone(), if m.is_error { ERROR_TEXT } else { CREAM })
        } else if self.tab != Tab::Huds {
            return;
        } else if let Some(target) = &state.pending {
            let name = match target {
                None => "the default TF2 HUD",
                Some(p) => state.huds.iter().find(|h| h.path == *p).map_or("the HUD you picked", |h| &h.name),
            };
            (format!("Switching to {name} when you close TF2. Click it again to cancel."), CREAM)
        } else if let Some(m) = &state.message {
            (m.text.clone(), if m.is_error { ERROR_TEXT } else { CREAM })
        } else if on > 1 {
            (format!("{on} HUDs are on at once and will clash. Click the one you want."), ERROR_TEXT)
        } else {
            return;
        };
        ui.horizontal_top(|ui| {
            if state.busy.is_some() {
                ui.add(egui::Spinner::new().size(16.0).color(CREAM));
            }
            ui.add(egui::Label::new(RichText::new(text).color(color)).wrap());
        });
    }

    fn drop_area(&mut self, ui: &mut Ui, height: f32) {
        let (title, hint) = match self.tab {
            Tab::Huds => ("Drop a HUD here", "Folder, .zip, .7z or .rar"),
            Tab::Sprays => ("Drop a picture here to make a spray", "PNG, JPG, WebP, TGA, BMP or an animated GIF"),
            Tab::Decals => ("Drop a picture here", "PNG, JPG, WebP, TGA, BMP or GIF. Up to four for Flair!"),
        };
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
        let edge = [rect.left_top(), rect.right_top(), rect.right_bottom(), rect.left_bottom(), rect.left_top()];
        ui.painter().extend(egui::Shape::dashed_line(&edge, Stroke::new(1.5, EDGE), 7.0, 5.0));
        let mut inner = ui.new_child(
            UiBuilder::new().max_rect(rect.shrink2(vec2(16.0, 0.0))).layout(Layout::right_to_left(Align::Center)),
        );
        if inner.button("Browse").clicked() {
            self.browse(ui.ctx());
        }
        let painter = ui.painter();
        let left = rect.left_center() + vec2(18.0, 0.0);
        painter.text(left - vec2(0.0, 1.0), Align2::LEFT_BOTTOM, title, condensed(20.0), CREAM);
        painter.text(left + vec2(0.0, 5.0), Align2::LEFT_TOP, hint, FontId::proportional(13.0), MUTED);
    }

    fn browse(&self, ctx: &egui::Context) {
        let (tx, ctx, tab, fit) = (self.tx.clone(), ctx.clone(), self.tab, self.spray_fit);
        std::thread::spawn(move || {
            let dialog = rfd::FileDialog::new();
            let picked = match tab {
                Tab::Huds => dialog.set_title("Add HUDs").add_filter("HUD downloads", &archive::EXTENSIONS),
                _ => dialog.set_title("Choose pictures").add_filter("Pictures", &picture::EXTENSIONS),
            }
            .pick_files();
            if let Some(files) = picked {
                let _ = tx.send(match tab {
                    Tab::Huds => Command::Add(files),
                    Tab::Sprays => Command::AddSprays(files, fit),
                    Tab::Decals => Command::LoadPictures(files),
                });
                ctx.request_repaint();
            }
        });
    }

    fn texture(&mut self, ctx: &egui::Context, id: u64, image: &RgbaImage) -> egui::TextureHandle {
        self.pictures.entry(id).or_insert_with(|| upload(ctx, image)).clone()
    }

    fn spray_list(&mut self, ui: &mut Ui, state: &State) {
        ui.horizontal(|ui| {
            ui.set_min_height(30.0);
            ui.label(RichText::new("New sprays").color(MUTED));
            fit_choice(ui, &mut self.spray_fit, &[Fit::Whole, Fit::Crop]);
        });
        ui.add_space(6.0);
        // Let go of thumbnails for sprays that are gone.
        self.pictures.retain(|id, _| state.thumbnails.values().any(|t| t.id() == *id));
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 5.0;
            for spray in &state.sprays {
                self.spray_row(ui, state, spray);
            }
            if state.sprays.is_empty() {
                ui.label(RichText::new("Sprays you make show up here and in TF2's spray menu.").color(MUTED));
            }
            ui.add_space(6.0);
            ui.label(RichText::new("To use one, open Options, then Multiplayer in TF2 and pick it as your spray. TF2 hides player sprays until you turn them on in Advanced Options, and Valve's own servers never show them.").small().color(MUTED));
        });
    }

    fn spray_row(&mut self, ui: &mut Ui, state: &State, spray: &Spray) {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 60.0), Sense::hover());
        ui.painter().rect_filled(rect, 3, PLATE);
        let image = Rect::from_min_size(rect.min + vec2(6.0, 6.0), Vec2::splat(48.0));
        checkerboard(ui.painter(), image);
        if let Some(t) = state.thumbnails.get(&spray.path) {
            let texture = self.texture(ui.ctx(), t.id(), &t.0);
            ui.painter().image(texture.id(), image, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        }
        let mut inner = ui.new_child(
            UiBuilder::new().max_rect(rect.shrink2(vec2(10.0, 0.0))).layout(Layout::right_to_left(Align::Center)),
        );
        if inner.button("Remove").clicked() {
            self.dialog = Some(Dialog::RemoveSpray { path: spray.path.clone(), name: spray.name.clone() });
        }
        let left = image.right() + 14.0;
        let width = inner.min_rect().left() - left - 10.0;
        let mut job = egui::text::LayoutJob::simple_singleline(spray.name.clone(), condensed(20.0), CREAM);
        job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(20.0));
        let title = ui.painter().layout_job(job);
        ui.painter().galley(pos2(left, rect.center().y - title.size().y + 3.0), title, CREAM);
        let size = format!("{} KB", spray.bytes.div_ceil(1024));
        ui.painter().text(pos2(left, rect.center().y + 5.0), Align2::LEFT_TOP, size, FontId::proportional(13.0), MUTED);
    }

    fn decal_view(&mut self, ui: &mut Ui, state: &State) {
        let Some(pictures) = &state.pictures else {
            self.preview = None;
            self.skin = None;
            self.pictures.clear();
            self.decal.item = None;
            self.drop_area(ui, 120.0);
            ui.add_space(8.0);
            ui.label("Gets a picture ready for TF2's Decal Tool and shows it on the item first.");
            ui.label(RichText::new("Works with the Conscientious Objector, Photo Badge, Clan Pride and Flair!, the four items TF2 lets you put a picture on. The picture isn't kept after you save it.").color(MUTED));
            ui.add_space(10.0);
            self.clear_button(ui);
            return;
        };
        match self.decal.item {
            None => self.item_question(ui, pictures),
            Some(item) => self.item_preview(ui, state, pictures, item),
        }
    }

    fn item_question(&mut self, ui: &mut Ui, pictures: &Shared<Vec<RgbaImage>>) {
        ui.horizontal(|ui| {
            for (i, image) in pictures.0.iter().enumerate() {
                let texture = self.texture(ui.ctx(), pictures.id() + i as u64, image);
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(88.0), Sense::hover());
                checkerboard(ui.painter(), rect);
                let size = texture.resolution_vec2();
                let fitted = Rect::from_center_size(rect.center(), size * (rect.width() / size.max_elem()));
                ui.painter().image(texture.id(), fitted, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
            }
        });
        ui.add_space(10.0);
        ui.heading("What is it for?");
        ui.add_space(4.0);
        for item in Item::ALL {
            let row = Row { name: item.name(), note: Some(item.describe()), on: false, next: false };
            if row.show(ui, item.name(), false).0.clicked() {
                self.set_item(item);
            }
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if ui.button("Use a different picture").clicked() {
                self.send(Command::ForgetPictures);
            }
            self.clear_button(ui);
        });
    }

    fn set_item(&mut self, item: Item) {
        self.decal.item = Some(item);
        self.decal.view = start_view((item == Item::Flair).then_some(self.decal.class));
        // The picture's own colors where TF2 can show them, and otherwise the
        // first set, which is what the Decal Tool starts on.
        self.decal.palette = (!item.takes_full_color()).then_some(0);
        if item.is_cosmetic() {
            self.send(Command::LoadWorn(item, self.decal.class));
        } else {
            self.send(Command::LoadItem(item));
        }
    }

    fn item_preview(&mut self, ui: &mut Ui, state: &State, pictures: &Shared<Vec<RgbaImage>>, item: Item) {
        let mut chosen = item;
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("item").selected_text(item.name()).width(210.0).show_ui(ui, |ui| {
                for i in Item::ALL {
                    ui.selectable_value(&mut chosen, i, i.name());
                }
            });
            fit_choice(ui, &mut self.decal.fit, &[Fit::Crop, Fit::Whole, Fit::Stretch]);
        });
        if chosen != item {
            self.set_item(chosen);
        }
        ui.add_space(4.0);

        if self.decal.order.0 != pictures.id() {
            self.decal.order = (pictures.id(), decal::starting_order(pictures.0.len()));
        }
        let flair = item == Item::Flair;
        let files = if item.is_cosmetic() {
            self.class_buttons(ui, item);
            let wanted = (item, self.decal.class);
            state.worn.as_ref().filter(|(k, _)| *k == wanted).map(|(_, f)| f)
        } else {
            state.items.get(&item)
        };
        // The Flair! has a row of pictures to arrange under the model.
        let controls = if flair { 208.0 } else { 138.0 };
        let size = vec2(ui.available_width(), (ui.available_height() - controls).max(160.0));
        self.preview_3d(ui, pictures, files, size);

        let mut note = "Drag to turn it, scroll to zoom, double-click to reset.".to_string();
        if let Some(from) = files.and_then(|f| f.0.overlay.as_ref()?.from_mod.as_ref()).filter(|_| self.decal.palette.is_some()) {
            note = format!("Your \"{from}\" mod changes what TF2 lays over the picture, so it's shown that way here.");
        } else if flair {
            note = if pictures.0.len() > 1 {
                "Drag one picture onto another to swap them, or click one to change it.".into()
            } else {
                "Every button gets this picture. Load up to four at once to arrange them.".into()
            };
        } else if pictures.0.len() > 1 {
            note = "Only the first picture is used. Flair! is the one that takes several.".into();
        }
        if flair {
            self.arrange(ui, pictures, files.map_or([0; 4], |f| f.0.shown));
        }
        ui.label(RichText::new(note).small().color(MUTED));
        ui.add_space(4.0);

        let sign = item == Item::Objector;
        let full = item.takes_full_color() && (sign || self.decal.palette.is_none());
        ui.label(match () {
            _ if sign => "The sign gets exactly this picture. Original keeps your own colors.",
            _ if full => "Your own colors, set up through a file in tf\\custom.",
            _ => "TF2 recolors this one. Choose the same colors in the Decal Tool to match.",
        });
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 5.0;
            for (i, colors) in PALETTES.iter().enumerate() {
                if swatch(ui, colors, self.decal.palette == Some(i), i + 1).clicked() {
                    self.decal.palette = Some(i);
                }
            }
            if item.takes_full_color() {
                let original = choice(ui, self.decal.palette.is_none(), "Original");
                if original.on_hover_text("The picture's own colors").clicked() {
                    self.decal.palette = None;
                }
            }
        });
        ui.horizontal(|ui| {
            ui.set_min_height(30.0);
            ui.label(RichText::new("Match by").color(MUTED));
            for (how, label) in [(Match::Brightness, "Brightness"), (Match::Color, "Color")] {
                if choice(ui, self.decal.how == how, label).clicked() {
                    self.decal.how = how;
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if full {
                    let label = if sign { "Put on sign" } else { "Put on Flair!" };
                    let put = ui.add(Button::new(label).fill(RUST));
                    if put.on_hover_text("Writes to tf\\custom\\userstuff. A picture already there goes to the Recycle Bin.").clicked() {
                        let picture = self.decal_skin(pictures, item, None);
                        self.send(Command::SetLayer(item, Box::new(picture)));
                    }
                } else if ui.add(Button::new("Save picture").fill(RUST)).clicked() {
                    self.save_picture(ui.ctx(), pictures, item);
                }
                if ui.button("Start over").clicked() {
                    self.send(Command::ForgetPictures);
                }
            });
        });
    }

    fn class_buttons(&mut self, ui: &mut Ui, item: Item) {
        let was = self.decal.class;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.spacing_mut().button_padding.x = 4.0;
            let width = (ui.available_width() - 4.0 * 8.0) / 9.0;
            for class in Class::ALL {
                let on = self.decal.class == class;
                let label = RichText::new(class.name()).size(12.0);
                let button = Button::new(label).fill(if on { RUST } else { PLATE }).min_size(vec2(width, 24.0));
                let r = ui.add(button);
                r.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, on, class.name()));
                if r.clicked() {
                    self.decal.class = class;
                }
            }
        });
        if was != self.decal.class {
            self.decal.view = start_view((item == Item::Flair).then_some(self.decal.class));
            self.send(Command::LoadWorn(item, self.decal.class));
        }
        ui.add_space(4.0);
    }

    /// The four quarters of the Flair! sheet. Dragging one onto another swaps
    /// them, and clicking one moves it on to the next picture.
    fn arrange(&mut self, ui: &mut Ui, pictures: &Shared<Vec<RgbaImage>>, shown: [usize; 4]) {
        let count = pictures.0.len();
        let mut order = self.decal.order.1;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let width = (ui.available_width() - 3.0 * 8.0) / 4.0;
            for slot in 0..4 {
                let (rect, r) = ui.allocate_exact_size(vec2(width, 56.0), Sense::click_and_drag());
                let which = self.decal.order.1[slot] % count;
                let texture = self.texture(ui.ctx(), pictures.id() + which as u64, &pictures.0[which]);
                if count > 1 {
                    r.dnd_set_drag_payload(slot);
                }
                let target = r.dnd_hover_payload::<usize>().is_some();
                ui.painter().rect_filled(rect, 3, PLATE);
                if target || r.hovered() && count > 1 {
                    ui.painter().rect_stroke(rect, 3, Stroke::new(1.5, if target { CREAM } else { EDGE }), egui::StrokeKind::Inside);
                }
                let image = Rect::from_min_size(rect.min + vec2(4.0, 4.0), Vec2::splat(48.0));
                checkerboard(ui.painter(), image);
                let size = texture.resolution_vec2();
                let fitted = Rect::from_center_size(image.center(), size * (image.width() / size.max_elem()));
                let all = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                ui.painter().image(texture.id(), fitted, all, Color32::WHITE);
                let buttons = match shown[slot] {
                    1 => "1 button".to_string(),
                    n => format!("{n} buttons"),
                };
                let at = pos2(image.right() + 8.0, rect.center().y);
                ui.painter().text(at - vec2(0.0, 1.0), Align2::LEFT_BOTTOM, format!("Spot {}", slot + 1), condensed(17.0), CREAM);
                ui.painter().text(at + vec2(0.0, 3.0), Align2::LEFT_TOP, &buttons, FontId::proportional(12.0), MUTED);
                // The picture follows the pointer while it's carried.
                if count > 1
                    && r.dragged()
                    && let Some(to) = ui.ctx().pointer_interact_pos()
                {
                    let layer = egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("carried"));
                    let carried = Rect::from_center_size(to, Vec2::splat(44.0));
                    ui.ctx().layer_painter(layer).image(texture.id(), carried, all, Color32::WHITE);
                }
                if let Some(from) = r.dnd_release_payload::<usize>() {
                    order.swap(*from, slot);
                } else if r.clicked() && count > 1 {
                    order[slot] = (which + 1) % count;
                }
                let label = format!("Spot {}: picture {}, {buttons}", slot + 1, which + 1);
                r.widget_info(|| WidgetInfo::labeled(Role::Button, true, &label));
            }
        });
        if order != self.decal.order.1 {
            self.decal.order.1 = order;
            ui.ctx().request_repaint();
        }
        ui.add_space(4.0);
    }

    fn preview_3d(&mut self, ui: &mut Ui, pictures: &Shared<Vec<RgbaImage>>, files: Option<&Shared<ItemFiles>>, size: Vec2) {
        let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
        ui.painter().rect_filled(rect, 3, Color32::from_rgb(0x24, 0x21, 0x1F));
        let Some((files, item)) = files.zip(self.decal.item) else {
            ui.put(Rect::from_center_size(rect.center(), Vec2::splat(28.0)), egui::Spinner::new().color(MUTED));
            return;
        };
        let view = &mut self.decal.view;
        if response.dragged() {
            let d = response.drag_delta();
            view.yaw += d.x * 0.01;
            view.pitch = (view.pitch + d.y * 0.01).clamp(-1.4, 1.4);
        }
        if response.double_clicked() {
            *view = start_view((self.decal.item == Some(Item::Flair)).then_some(self.decal.class));
        }
        let now = ui.input(|i| i.time);
        if response.hovered() {
            let scroll = ui.input(|i| i.smooth_scroll_delta().y);
            if scroll != 0.0 {
                view.zoom = (view.zoom * (scroll * 0.003).exp()).clamp(0.4, 5.0);
                self.zoomed_at = now;
            }
        }
        // Draw roughly while it's moving, then sharpen once it stops.
        let draft = response.dragged() || now - self.zoomed_at < 0.2;
        if draft {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(220));
        }
        let ppp = ui.ctx().pixels_per_point();
        let key = PreviewKey {
            pictures: pictures.id(),
            files: files.id(),
            fit: self.decal.fit,
            palette: self.decal.palette,
            how: self.decal.how,
            order: self.decal.order.1,
            view: *view,
            draft,
            size: [(rect.width() * ppp) as u32, (rect.height() * ppp) as u32].map(|v| v.clamp(16, 1600)),
        };
        if self.preview.as_ref().is_none_or(|(k, _)| *k != key) {
            // Turning the model doesn't change the picture on it, so keep that.
            let skin_key = SkinKey { pictures: key.pictures, files: key.files, fit: key.fit, palette: key.palette, how: key.how, order: key.order };
            if self.skin.as_ref().is_none_or(|(k, _)| *k != skin_key) {
                self.skin = Some((skin_key, self.decal_skin(pictures, item, files.0.overlay.as_ref().filter(|_| key.palette.is_some()))));
            }
            let Some((_, skin)) = &self.skin else { return };
            // Without the game's model, show the finished picture flat.
            let image = match &files.0.model {
                Some(m) if key.draft => model::render_draft(m, skin, key.view, key.size[0], key.size[1]),
                Some(m) => model::render(m, skin, key.view, key.size[0], key.size[1]),
                None => skin.clone(),
            };
            let texture = upload(ui.ctx(), &image);
            self.preview = Some((key, texture));
        }
        if let Some((_, texture)) = &self.preview {
            let area = if files.0.model.is_some() {
                rect
            } else {
                Rect::from_center_size(rect.center(), Vec2::splat(rect.height().min(rect.width()) - 40.0))
            };
            ui.painter().image(texture.id(), area, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
            if files.0.model.is_none() {
                let at = rect.center_bottom() - vec2(0.0, 4.0);
                ui.painter().text(at, Align2::CENTER_BOTTOM, "TF2's model for this item couldn't be read", FontId::proportional(13.0), MUTED);
            }
        }
    }

    /// The picture as it will look on the item.
    fn decal_skin(&self, pictures: &Shared<Vec<RgbaImage>>, item: Item, overlay: Option<&Overlay>) -> RgbaImage {
        let prepared = decal::prepare(&pictures.0, item, self.decal.fit, self.decal.order.1);
        decal::in_game(&prepared, self.decal.palette, self.decal.how, overlay)
    }

    fn save_picture(&self, ctx: &egui::Context, pictures: &Shared<Vec<RgbaImage>>, item: Item) {
        let picture = Box::new(decal::prepare(&pictures.0, item, self.decal.fit, self.decal.order.1));
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let mut dialog = rfd::FileDialog::new()
                .set_title("Save the picture for the Decal Tool")
                .set_file_name(item.file_name())
                .add_filter("PNG", &["png"]);
            if let Some(dir) = dirs::picture_dir() {
                dialog = dialog.set_directory(dir);
            }
            if let Some(to) = dialog.save_file() {
                let _ = tx.send(Command::SavePicture { to: to.with_extension("png"), picture, item });
                ctx.request_repaint();
            }
        });
    }

    fn pick_tf2_dir(&self, ctx: &egui::Context) {
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            if let Some(dir) = rfd::FileDialog::new().set_title("Choose your Team Fortress 2 folder").pick_folder() {
                let _ = tx.send(Command::SetTf2Dir(dir));
                ctx.request_repaint();
            }
        });
    }

    fn tutorial(&self, ui: &mut Ui, t: &Tutorial) {
        // Stays until it's dismissed, so a stray click can't lose it.
        dialog_box(ui, "tutorial", |ui| {
            ui.heading("Now apply it in TF2");
            ui.label("1. Restart TF2 if it's open.");
            ui.label(format!("2. Use a Decal Tool on your {}.", t.item.name()));
            ui.label("3. Browse to this folder and choose the plain white picture:");
            ui.label(RichText::new(t.pick).font(condensed(22.0)).color(CREAM));
            let folder = t.folder.display().to_string();
            ui.label(RichText::new(&folder).small().color(MUTED));
            if ui.button("Copy folder path").clicked() {
                ui.ctx().copy_text(folder);
            }
            ui.label(if t.item == Item::Flair {
                "4. Press >> once for the second colors, then apply."
            } else {
                "4. Leave the colors as they are and apply."
            });
            if let Some(other) = &t.beaten_by {
                let warning = format!("\"{other}\" in tf\\custom has its own copy, which TF2 uses instead. Clear it first.");
                ui.label(RichText::new(warning).color(RED));
            }
            ui.add_space(8.0);
            if ui.add(Button::new("Got it").fill(RUST)).clicked() {
                self.send(Command::DismissTutorial);
            }
        });
    }

    fn confirm_clear(&self, ui: &mut Ui, state: &State, files: &[PathBuf]) {
        let shut = dialog_box(ui, "clear", |ui| {
            ui.heading("Clear decal pictures?");
            ui.label("These go to the Recycle Bin. Items you've already decorated keep their pictures.");
            ui.add_space(4.0);
            let game = state.tf2.as_ref().map(|d| d.join("tf"));
            ScrollArea::vertical().max_height(180.0).show(ui, |ui| {
                for file in files {
                    // The mod folder and the file are the parts that matter.
                    let inside = game.as_ref().and_then(|g| file.strip_prefix(g).ok()).unwrap_or(file);
                    let parts: Vec<_> = inside.iter().map(|p| p.to_string_lossy()).collect();
                    let from = if parts.first().is_some_and(|p| p == "custom") { parts[1].clone() } else { "tf".into() };
                    let name = parts.last().cloned().unwrap_or_default();
                    ui.label(RichText::new(format!("{from}: {name}")).color(CREAM));
                }
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.add(Button::new("Clear them").fill(RED)).clicked() {
                    self.send(Command::ClearLayers(files.to_vec()));
                }
                if ui.button("Cancel").clicked() {
                    self.send(Command::KeepLayers);
                }
            });
        });
        if shut {
            self.send(Command::KeepLayers);
        }
    }

    fn clear_button(&self, ui: &mut Ui) {
        let button = ui.button("Clear decal pictures from TF2");
        let hint = "Removes paper_overlay.png and flair_template_guide.png overrides, which can clash with other things";
        if button.on_hover_text(hint).clicked() {
            self.send(Command::FindLayers);
        }
    }

    fn dialogs(&mut self, ui: &mut Ui, state: &State) {
        if let Some(tutorial) = &state.tutorial {
            self.tutorial(ui, tutorial);
            return;
        }
        if let Some(files) = &state.layers {
            self.confirm_clear(ui, state, files);
            return;
        }
        if let Some(folder) = &state.conflict {
            dialog_box(ui, "conflict", |ui| {
                ui.heading(format!("You already have {folder}"));
                ui.label("Replace it with the new copy? The old one goes to the Recycle Bin, including any changes you made to it.");
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    if ui.add(Button::new("Replace").fill(RUST)).clicked() {
                        self.send(Command::Resolve(Some(OnConflict::Replace)));
                    }
                    if ui.button("Keep both").clicked() {
                        self.send(Command::Resolve(Some(OnConflict::KeepBoth)));
                    }
                    if ui.button("Skip").clicked() {
                        self.send(Command::Resolve(None));
                    }
                });
            });
            return;
        }
        let mut close = false;
        match &mut self.dialog {
            None => return,
            Some(Dialog::Rename { path, folder, text, focused }) => {
                let mut save = false;
                let shut = dialog_box(ui, "rename", |ui| {
                    ui.heading("Rename HUD");
                    let edit = ui.add(TextEdit::singleline(text).desired_width(f32::INFINITY).hint_text(folder.as_str()).char_limit(60));
                    if !*focused {
                        edit.request_focus();
                        *focused = true;
                    }
                    save = edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    ui.label(RichText::new(format!("Only changes the name shown here. The folder stays {folder}.")).small().color(MUTED));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        save |= ui.add(Button::new("Rename").fill(RUST)).clicked();
                        close |= ui.button("Cancel").clicked();
                    });
                });
                close |= shut;
                if save {
                    let _ = self.tx.send(Command::Rename(path.clone(), text.clone()));
                    close = true;
                }
            }
            Some(Dialog::RemoveSpray { path, name }) => {
                close |= dialog_box(ui, "remove-spray", |ui| {
                    ui.heading(format!("Remove {name}?"));
                    ui.label("The spray goes to the Recycle Bin.");
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.add(Button::new("Remove").fill(RED)).clicked() {
                            let _ = self.tx.send(Command::RemoveSpray(path.clone()));
                            close = true;
                        }
                        close |= ui.button("Cancel").clicked();
                    });
                });
            }
            Some(Dialog::Remove { path, name }) => {
                close |= dialog_box(ui, "remove", |ui| {
                    ui.heading(format!("Remove {name}?"));
                    ui.label("Its folder goes to the Recycle Bin.");
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.add(Button::new("Remove").fill(RED)).clicked() {
                            let _ = self.tx.send(Command::Remove(path.clone()));
                            close = true;
                        }
                        close |= ui.button("Cancel").clicked();
                    });
                });
            }
        }
        if close {
            self.dialog = None;
        }
    }
}

/// Returns true if it should close (Escape or a click outside).
fn dialog_box(ui: &Ui, id: &str, content: impl FnOnce(&mut Ui)) -> bool {
    Modal::new(egui::Id::unique(id))
        .frame(Frame::new().fill(PLATE).stroke(Stroke::new(1.0, EDGE)).corner_radius(4).inner_margin(20))
        .show(ui.ctx(), |ui| {
            ui.set_width(300.0);
            content(ui);
        })
        .should_close()
}

fn upload(ctx: &egui::Context, image: &RgbaImage) -> egui::TextureHandle {
    let size = [image.width() as usize, image.height() as usize];
    let pixels = egui::ColorImage::from_rgba_unmultiplied(size, image);
    ctx.load_texture("picture", pixels, egui::TextureOptions::LINEAR)
}

/// The usual backdrop for see-through pictures.
fn checkerboard(painter: &egui::Painter, rect: Rect) {
    painter.rect_filled(rect, 0, Color32::from_gray(120));
    let step = 8.0;
    for y in 0..(rect.height() / step).ceil() as i32 {
        for x in (y % 2..(rect.width() / step).ceil() as i32).step_by(2) {
            let min = rect.min + vec2(x as f32, y as f32) * step;
            painter.rect_filled(Rect::from_min_size(min, Vec2::splat(step)).intersect(rect), 0, Color32::from_gray(150));
        }
    }
}

fn choice(ui: &mut Ui, on: bool, label: &str) -> Response {
    let r = ui.add(Button::new(label).fill(if on { RUST } else { PLATE }));
    r.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, on, label));
    r
}

fn fit_choice(ui: &mut Ui, fit: &mut Fit, options: &[Fit]) {
    ui.spacing_mut().item_spacing.x = 5.0;
    for &option in options {
        let (label, hint) = match option {
            Fit::Whole => ("Whole picture", "Shows all of it, with space at the sides if it isn't square"),
            Fit::Crop => ("Fill", "Fills the square and cuts off what sticks out"),
            Fit::Stretch => ("Stretch", "Squashes it into a square"),
        };
        if choice(ui, *fit == option, label).on_hover_text(hint).clicked() {
            *fit = option;
        }
    }
}

fn swatch(ui: &mut Ui, colors: &[[u8; 3]], on: bool, number: usize) -> Response {
    let (rect, r) = ui.allocate_exact_size(vec2(36.0, 28.0), Sense::click());
    r.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, on, format!("Color set {number}")));
    let width = rect.width() / colors.len() as f32;
    for (i, c) in colors.iter().enumerate() {
        let min = rect.min + vec2(i as f32 * width, 0.0);
        ui.painter().rect_filled(Rect::from_min_size(min, vec2(width, rect.height())), 0, Color32::from_rgb(c[0], c[1], c[2]));
    }
    if on || r.hovered() || r.has_focus() {
        ui.painter().rect_stroke(rect, 0, Stroke::new(if on { 3.0 } else { 1.0 }, if on { RUST_HOVER } else { CREAM }), StrokeKind::Outside);
    }
    r.on_hover_text(format!("Color set {number} in the Decal Tool")).on_hover_cursor(egui::CursorIcon::PointingHand)
}

struct Row<'a> {
    name: &'a str,
    note: Option<&'a str>,
    on: bool,
    next: bool,
}

impl Row<'_> {
    /// Returns the row's response and, if asked for, its menu button's.
    fn show(&self, ui: &mut Ui, id: impl std::hash::Hash + std::fmt::Debug, menu: bool) -> (Response, Option<Response>) {
        let height = if self.note.is_some() { ROW_HEIGHT + 14.0 } else { ROW_HEIGHT };
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
        let id = ui.scope_id().with(id);
        let response = ui.interact(rect, id, Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        response.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, self.on, self.name));
        let hot = response.hovered();
        let fill = match (self.on, hot) {
            (true, true) => RUST_HOVER,
            (true, false) => RUST,
            (false, true) => PLATE_HOVER,
            (false, false) => PLATE,
        };
        let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
        painter.rect_filled(rect, 3, fill);
        if response.has_focus() {
            painter.rect_stroke(rect, 3, Stroke::new(2.0, CREAM), StrokeKind::Inside);
        }

        // The health cross from the game's HUD: solid for the one that's on.
        cross(&painter, pos2(rect.left() + 25.0, rect.center().y), 9.5, self.on, self.on || self.next || hot);

        let mut right = rect.right() - 14.0;
        let dots = menu.then(|| {
            let spot = Rect::from_center_size(pos2(rect.right() - 22.0, rect.center().y), Vec2::splat(32.0));
            right = spot.left() - 6.0;
            let r = ui.interact(spot, id.with("menu"), Sense::click()).on_hover_text("More");
            r.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("More options for {}", self.name)));
            if r.hovered() || r.has_focus() {
                painter.rect_filled(spot, 3, Color32::from_black_alpha(50));
            }
            for dy in [-6.0, 0.0, 6.0] {
                painter.circle_filled(spot.center() + vec2(0.0, dy), 1.8, CREAM);
            }
            r
        });
        let tag = if self.next { "Next" } else if self.on { "On" } else { "" };
        if !tag.is_empty() {
            let r = painter.text(pos2(right, rect.center().y), Align2::RIGHT_CENTER, tag, FontId::proportional(14.0), CREAM);
            right = r.left() - 10.0;
        }

        let left = rect.left() + 50.0;
        let fit = |text: &str, font: FontId, color: Color32| {
            let mut job = egui::text::LayoutJob::simple_singleline(text.into(), font, color);
            job.wrap = egui::text::TextWrapping::truncate_at_width((right - left).max(20.0));
            painter.layout_job(job)
        };
        let title = fit(self.name, condensed(21.0), CREAM);
        match self.note {
            None => {
                painter.galley(pos2(left, rect.center().y - title.size().y / 2.0), title, CREAM);
            }
            Some(note) => {
                let note = fit(note, FontId::proportional(13.0), if self.on { CREAM } else { MUTED });
                let top = rect.center().y - (title.size().y + note.size().y) / 2.0;
                let below = top + title.size().y;
                painter.galley(pos2(left, top), title, CREAM);
                painter.galley(pos2(left, below), note, CREAM);
            }
        }
        (response, dots)
    }
}

fn cross(painter: &egui::Painter, center: Pos2, r: f32, solid: bool, bright: bool) {
    let t = r * 0.38;
    let corners = [
        (-t, -r), (t, -r), (t, -t), (r, -t), (r, t), (t, t),
        (t, r), (-t, r), (-t, t), (-r, t), (-r, -t), (-t, -t),
    ];
    if solid {
        painter.rect_filled(Rect::from_center_size(center, vec2(t * 2.0, r * 2.0)), 0, CREAM);
        painter.rect_filled(Rect::from_center_size(center, vec2(r * 2.0, t * 2.0)), 0, CREAM);
    } else {
        let points = corners.iter().map(|&(x, y)| center + vec2(x, y)).collect();
        painter.add(egui::Shape::closed_line(points, Stroke::new(1.5, if bright { CREAM } else { MUTED })));
    }
}

fn drop_overlay(ctx: &egui::Context, tab: Tab) {
    let rect = ctx.content_rect();
    let text = match tab {
        Tab::Huds => "Drop to add this HUD",
        Tab::Sprays => "Drop to make a spray",
        Tab::Decals => "Drop to use this picture",
    };
    let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("drop")));
    painter.rect_filled(rect, 0, RUST.gamma_multiply(0.96));
    painter.rect_stroke(rect.shrink(12.0), 3, Stroke::new(2.0, CREAM), StrokeKind::Inside);
    cross(&painter, rect.center() - vec2(0.0, 40.0), 34.0, true, true);
    painter.text(rect.center() + vec2(0.0, 12.0), Align2::CENTER_TOP, text, condensed(34.0), CREAM);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::sync::Mutex;
    use std::sync::mpsc::channel;

    #[derive(Debug)]
    struct Dropped(PathBuf);
    impl egui::DroppedFile for Dropped {
        fn path(&self) -> &Path {
            &self.0
        }
        fn bytes(&self) -> Result<Vec<u8>, String> {
            Err(String::new())
        }
    }

    #[test]
    fn drops_go_to_the_open_tab() {
        let (tx, rx) = channel();
        let state = State { ready: true, tf2: Some("tf2".into()), ..Default::default() };
        let mut app = App::new(tx, Arc::new(Mutex::new(state)));
        let ctx = egui::Context::default();
        set_style(&ctx);
        for tab in [Tab::Huds, Tab::Sprays, Tab::Decals] {
            app.show_tab(tab);
            let input = egui::RawInput { dropped_files: vec![Arc::new(Dropped("a.zip".into()))], ..Default::default() };
            ctx.run_ui(input, |ui| app.draw(ui)).textures_delta.clear();
            let got = rx.try_recv().expect("a command");
            assert!(
                matches!((tab, &got), (Tab::Huds, Command::Add(_)) | (Tab::Sprays, Command::AddSprays(..)) | (Tab::Decals, Command::LoadPictures(_))),
                "{tab:?} {got:?}"
            );
        }
    }
}
