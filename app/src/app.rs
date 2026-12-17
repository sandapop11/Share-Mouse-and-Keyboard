//! Settings window. Layout follows the original's settings form: a 571x391 window
//! with three flat tabs (Machine Setup, Other Options, IP Mappings), page colour
//! RGB(246,245,242), four 106x106 computer tiles, Apply/Close buttons.

use crate::net::{Engine, MachineState};
use crate::settings::{self, Settings};
use crate::switching::{EasyMouse, Layout};
use egui::{Color32, CornerRadius, Pos2, Rect, RichText, Sense, Stroke, Vec2};
use std::path::PathBuf;
use std::sync::Arc;

pub const WINDOW_W: f32 = 571.0;
pub const WINDOW_H: f32 = 451.0; // 391 + 60 px the original adds for its taller layouts

const PAGE_BG: Color32 = Color32::from_rgb(246, 245, 242);
const CONTROL_BG: Color32 = Color32::from_rgb(240, 240, 240);
const ACCENT: Color32 = Color32::from_rgb(0, 120, 215);
const TILE: f32 = 106.0;
/// Vertical layout: size of one computer's row.
const ROW_W: f32 = 320.0;
const ROW_STEP: f32 = 54.0;

#[derive(PartialEq, Clone, Copy)]
enum Tab {
    MachineSetup,
    OtherOptions,
    IpMappings,
}

pub struct ShareMouse {
    engine: Arc<Engine>,
    saved: Settings,
    edit: Settings,
    key_text: String,
    show_key: bool,
    tab: Tab,
    /// Which tiles have their name box unlocked for typing.
    name_editable: [bool; 4],
    dragging: Option<usize>,
    confirm_new_key: bool,
    show_log: bool,
    show_about: bool,
    show_setup: bool,
    message: Option<String>,
    screenshot: Option<PathBuf>,
    frames: u32,
    shot_requested: bool,
}

impl ShareMouse {
    pub fn new(cc: &eframe::CreationContext<'_>, screenshot: Option<PathBuf>) -> Self {
        setup_style(&cc.egui_ctx);
        let mut s = Settings::load();
        let local = settings::local_machine_name();
        if s.machine_matrix.iter().all(|m| m.is_empty()) {
            s.machine_matrix[0] = local.clone();
        }
        let mut key = s.key();
        if key.is_empty() {
            key = settings::create_random_key();
            s.set_key(&key);
            s.save();
        }
        // The screenshot run is a look-only check: no hooks, no network.
        let engine = Engine::start(s.clone(), screenshot.is_none(), cc.egui_ctx.clone());
        let first = s.first_run && screenshot.is_none();
        let mut name_editable = [false; 4];
        for (i, n) in s.machine_matrix.iter().enumerate() {
            name_editable[i] = !n.is_empty() && *n != local;
        }
        Self {
            engine,
            saved: s.clone(),
            edit: s,
            key_text: settings::key_display(&key),
            show_key: false,
            tab: Tab::MachineSetup,
            name_editable,
            dragging: None,
            confirm_new_key: false,
            show_log: false,
            show_about: false,
            show_setup: first,
            message: None,
            screenshot,
            frames: 0,
            shot_requested: false,
        }
    }

    fn apply(&mut self) {
        let key = settings::strip_key(&self.key_text);
        if !settings::is_key_valid(&key) {
            self.message = Some(
                "Key must have at least 16 characters in length (spaces are discarded). \
                 Key must be auto generated in one of the machines."
                    .into(),
            );
            return;
        }
        for n in self.edit.machine_matrix.iter_mut() {
            *n = n.trim().to_uppercase();
        }
        self.edit.set_key(&key);
        self.edit.first_run = false;
        if !self.edit.same_matrix(&self.saved) {
            self.edit.touch_matrix();
        }
        self.edit.save();
        self.saved = self.edit.clone();
        self.engine.apply(self.edit.clone());
        self.engine.log("Settings applied.");
    }

    fn dirty(&self) -> bool {
        let key = settings::strip_key(&self.key_text);
        self.edit != self.saved || key != self.saved.key()
    }

    fn handle_screenshot(&mut self, ctx: &egui::Context) {
        let Some(path) = self.screenshot.clone() else { return };
        self.frames += 1;
        ctx.request_repaint();
        if self.frames >= 120 && !self.shot_requested {
            self.shot_requested = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
        }
        let shot = ctx.input(|i| {
            i.raw.events.iter().find_map(|e| match e {
                egui::Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        });
        if let Some(img) = shot {
            let [w, h] = img.size;
            let mut buf = image::RgbaImage::new(w as u32, h as u32);
            for (i, px) in img.pixels.iter().enumerate() {
                buf.put_pixel((i % w) as u32, (i / w) as u32, image::Rgba(px.to_array()));
            }
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            if let Err(e) = buf.save(&path) {
                eprintln!("screenshot failed: {e}");
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}

#[cfg(not(windows))]
fn banner_frame() -> egui::Frame {
    egui::Frame::new().fill(Color32::from_rgb(255, 244, 206)).inner_margin(egui::Margin::symmetric(10, 6))
}

fn setup_style(ctx: &egui::Context) {
    let mut v = egui::Visuals::light();
    v.panel_fill = PAGE_BG;
    v.window_fill = PAGE_BG;
    v.extreme_bg_color = Color32::WHITE;
    v.selection.bg_fill = ACCENT;
    v.widgets.inactive.weak_bg_fill = Color32::from_rgb(225, 225, 225);
    v.widgets.inactive.bg_stroke = Stroke::new(1.0, Color32::from_rgb(173, 173, 173));
    v.widgets.hovered.weak_bg_fill = Color32::from_rgb(229, 241, 251);
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT);
    v.widgets.active.weak_bg_fill = Color32::from_rgb(204, 228, 247);
    for w in [
        &mut v.widgets.noninteractive,
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
    ] {
        w.corner_radius = CornerRadius::same(0);
    }
    ctx.set_visuals(v);
    let mut style = (*ctx.global_style()).clone();
    style.spacing.item_spacing = Vec2::new(6.0, 5.0);
    style.spacing.button_padding = Vec2::new(8.0, 3.0);
    for (ts, size) in [
        (egui::TextStyle::Body, 12.5),
        (egui::TextStyle::Button, 12.5),
        (egui::TextStyle::Small, 10.5),
    ] {
        if let Some(f) = style.text_styles.get_mut(&ts) {
            f.size = size;
        }
    }
    ctx.set_global_style(style);
}

impl eframe::App for ShareMouse {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.handle_screenshot(&ctx);
        if self.screenshot.is_none() {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
        if self.engine.take_show_settings() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }
        if let Some(s) = self.engine.take_settings_update() {
            self.edit = s.clone();
            self.saved = s;
        }
        if self.engine.should_exit() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }

        #[cfg(target_os = "macos")]
        self.permission_banner(ui);
        #[cfg(not(windows))]
        self.fetch_banner(ui);
        egui::Panel::bottom("footer")
            .frame(egui::Frame::new().fill(CONTROL_BG).inner_margin(egui::Margin::symmetric(10, 6)))
            .show(ui, |ui| self.footer(ui));
        egui::Panel::top("tabs")
            .frame(egui::Frame::new().fill(CONTROL_BG).inner_margin(egui::Margin::symmetric(4, 4)))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    for (t, label) in [
                        (Tab::MachineSetup, "Machine Setup"),
                        (Tab::OtherOptions, "Other Options"),
                        (Tab::IpMappings, "IP Mappings"),
                    ] {
                        let sel = self.tab == t;
                        let b = egui::Button::new(RichText::new(label).color(if sel {
                            Color32::WHITE
                        } else {
                            Color32::BLACK
                        }))
                        .fill(if sel { ACCENT } else { Color32::from_rgb(225, 225, 225) })
                        .min_size(Vec2::new(110.0, 24.0));
                        if ui.add(b).clicked() {
                            self.tab = t;
                        }
                    }
                });
            });
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(PAGE_BG).inner_margin(egui::Margin::same(6)))
            .show(ui, |ui| {
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| match self.tab {
                    Tab::MachineSetup => self.machine_setup(ui),
                    Tab::OtherOptions => self.other_options(ui),
                    Tab::IpMappings => self.ip_mappings(ui),
                })
            });

        self.dialogs(&ctx);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.engine.shutdown();
    }
}

impl ShareMouse {
    fn footer(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if ui.link("Help").clicked() {
                self.show_about = true;
            }
            if ui.link("Mini Log").clicked() {
                self.show_log = !self.show_log;
            }
            if ui.link("About").clicked() {
                self.show_about = true;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(egui::Button::new("Close").min_size(Vec2::new(75.0, 23.0))).clicked() {
                    if self.engine.is_running() {
                        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                    } else {
                        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                }
                let dirty = self.dirty();
                if ui
                    .add_enabled(dirty, egui::Button::new("Apply").min_size(Vec2::new(75.0, 23.0)))
                    .clicked()
                {
                    self.apply();
                }
                let me = self.engine.active_name();
                ui.label(
                    RichText::new(format!("Keyboard and mouse: {me}"))
                        .small()
                        .color(Color32::DARK_GRAY),
                );
            });
        });
    }

    #[cfg(target_os = "macos")]
    fn permission_banner(&self, ui: &mut egui::Ui) {
        if !crate::input::needs_permission() {
            return;
        }
        egui::Panel::top("permission").frame(banner_frame()).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label("To share the mouse and keyboard, turn on ShareMouse under Accessibility.");
                if ui.button("Open System Settings").clicked() {
                    crate::input::open_permission_settings();
                }
            });
        });
    }

    /// Files copied on another computer: offer to get them, or show how far that is.
    #[cfg(not(windows))]
    fn fetch_banner(&self, ui: &mut egui::Ui) {
        use crate::download::Stage;
        let Some(f) = self.engine.fetch().filter(|f| f.stage != Stage::Done) else { return };
        egui::Panel::top("fetch").frame(banner_frame()).show(ui, |ui| {
            ui.horizontal(|ui| {
                let mb = |b: u64| b as f64 / 1e6;
                let total = f.list.bytes();
                ui.label(format!("{} file(s), {:.1} MB, from {}", f.list.files(), mb(total), f.remote.from));
                if f.stage == Stage::Waiting {
                    if ui.button("Get files").on_hover_text("Then paste them where you want").clicked() {
                        self.engine.fetch_files();
                    }
                } else {
                    let got = f.received.load(std::sync::atomic::Ordering::SeqCst);
                    ui.add(egui::ProgressBar::new(got as f32 / total.max(1) as f32).desired_width(160.0).show_percentage());
                }
                if ui.button("Cancel").clicked() {
                    self.engine.cancel_fetch();
                }
            });
        });
    }

    fn machine_setup(&mut self, ui: &mut egui::Ui) {
        group(ui, " Shared encryption key", |ui| {
            ui.horizontal(|ui| {
                ui.label("Security Key:");
                let edit = egui::TextEdit::singleline(&mut self.key_text)
                    .password(!self.show_key)
                    .char_limit(settings::MAX_KEY_LEN)
                    .font(egui::FontId::monospace(15.0))
                    .desired_width(304.0);
                ui.add(edit);
                ui.checkbox(&mut self.show_key, "Show text");
                if ui.button("New Key").clicked() {
                    self.confirm_new_key = true;
                }
            });
            ui.label(
                RichText::new("Use the same key on every computer you want to link.")
                    .small()
                    .color(Color32::DARK_GRAY),
            );
        });
        ui.add_space(6.0);
        group(
            ui,
            " Computer Matrix  - Drag and drop computer thumbnails below to match computer \
             physical layout. Check the box next to each computer thumbnail to type in computer name.",
            |ui| {
                ui.horizontal(|ui| {
                    let mut layout = self.edit.layout();
                    ui.label("Layout:");
                    for (l, label, hint) in [
                        (Layout::Horizontal, "Horizontal", "Side by side: cross the left or right screen edge"),
                        (Layout::Vertical, "Vertical", "Stacked, 1 on top: cross the top or bottom screen edge"),
                        (Layout::TwoRows, "Two rows", "Two by two: cross any screen edge"),
                    ] {
                        if ui.radio_value(&mut layout, l, label).on_hover_text(hint).changed() {
                            self.edit.set_layout(l);
                        }
                    }
                    ui.add_space(20.0);
                    if ui.link("Go through the setup experience").clicked() {
                        self.show_setup = true;
                    }
                });
                self.matrix(ui);
            },
        );
    }

    fn matrix(&mut self, ui: &mut egui::Ui) {
        let layout = self.edit.layout();
        let avail_w = ui.available_width();
        let area_h = match layout {
            Layout::Horizontal => 150.0,
            Layout::Vertical => 4.0 * ROW_STEP + 8.0,
            Layout::TwoRows => 2.0 * (TILE + 2.0) + 20.0,
        };
        let (area, _) = ui.allocate_exact_size(Vec2::new(avail_w, area_h), Sense::hover());
        // Original: step w = (group width - 40) / 4; one row left = 22 + i*w; two rows use
        // a 2x2 block that starts one step in, rows TILE+2 apart.
        let w = (avail_w - 40.0) / 4.0;
        let local = settings::local_machine_name();
        let states = self.engine.states();
        let mut rects = [Rect::NOTHING; 4];
        for i in 0..4 {
            let (left, top, size) = match layout {
                Layout::Horizontal => (22.0 + i as f32 * w, 14.0, Vec2::splat(TILE)),
                Layout::Vertical => (
                    (avail_w - ROW_W) / 2.0,
                    6.0 + i as f32 * ROW_STEP,
                    Vec2::new(ROW_W, ROW_STEP - 4.0),
                ),
                Layout::TwoRows => (
                    22.0 + w + (i % 2) as f32 * w,
                    6.0 + (i / 2) as f32 * (TILE + 2.0),
                    Vec2::splat(TILE),
                ),
            };
            rects[i] = Rect::from_min_size(area.min + Vec2::new(left, top), size);
        }
        let pointer = ui.ctx().pointer_interact_pos();
        let mut drop_target = None;
        let mut tiles_ui = ui.new_child(egui::UiBuilder::new().max_rect(area));
        for i in 0..4 {
            let r = rects[i];
            let name = self.edit.machine_matrix[i].clone();
            let st = states.iter().find(|s| !name.is_empty() && s.name == name);
            self.tile(&mut tiles_ui, i, r, &name, &local, st);
            if self.dragging.is_some() {
                if let Some(p) = pointer {
                    if r.contains(p) {
                        drop_target = Some(i);
                    }
                }
            }
        }
        if let Some(from) = self.dragging {
            if let Some(p) = pointer {
                let ghost = Rect::from_center_size(p, Vec2::splat(TILE * 0.6));
                ui.painter().rect_filled(ghost, 4.0, ACCENT.gamma_multiply(0.35));
                ui.painter().text(
                    ghost.center(),
                    egui::Align2::CENTER_CENTER,
                    self.edit.machine_matrix[from].clone(),
                    egui::FontId::proportional(11.0),
                    Color32::BLACK,
                );
            }
            if ui.input(|i| i.pointer.any_released()) {
                if let Some(to) = drop_target {
                    if to != from {
                        self.edit.machine_matrix.swap(from, to);
                        self.name_editable.swap(from, to);
                    }
                }
                self.dragging = None;
            }
        }
    }

    fn tile(
        &mut self,
        ui: &mut egui::Ui,
        i: usize,
        r: Rect,
        name: &str,
        local: &str,
        st: Option<&MachineState>,
    ) {
        let is_local = !name.is_empty() && name == local;
        let connected = st.map(|s| s.connected).unwrap_or(false);
        let active = st.map(|s| s.active).unwrap_or(false);
        let status = if name.is_empty() {
            "...".to_string()
        } else if is_local {
            "local machine".to_string()
        } else if connected {
            " --> connected".to_string()
        } else {
            " <-- not connected".to_string()
        };
        // Square tile: status, name and screen stacked. Vertical layout: screen, name and
        // status side by side, so four rows fit the window.
        let at = |x: f32, y: f32, w: f32, h: f32| Rect::from_min_size(r.min + Vec2::new(x, y), Vec2::new(w, h));
        let (status_pos, status_align, logo, cb_rect, nm_rect) = if self.edit.layout() == Layout::Vertical {
            (
                r.min + Vec2::new(232.0, 20.0),
                egui::Align2::LEFT_CENTER,
                at(4.0, 2.0, 60.0, 36.0),
                at(82.0, 10.0, 18.0, 20.0),
                at(100.0, 10.0, 124.0, 20.0),
            )
        } else {
            (
                Pos2::new(r.center().x, r.top() + 8.0),
                egui::Align2::CENTER_CENTER,
                at(18.0, 40.0, 70.0, 46.0),
                at(0.0, 16.0, 18.0, 20.0),
                at(18.0, 16.0, TILE - 18.0, 20.0),
            )
        };
        let p = ui.painter();
        // Status line (106x16)
        p.text(
            status_pos,
            status_align,
            status,
            egui::FontId::proportional(10.5),
            if connected || is_local { Color32::from_rgb(16, 124, 16) } else { Color32::DARK_GRAY },
        );
        // Logo area (106x54): a simple screen shape, green when reachable.
        let screen_col = if name.is_empty() {
            Color32::from_rgb(210, 210, 210)
        } else if is_local || connected {
            Color32::from_rgb(70, 160, 90)
        } else {
            Color32::from_rgb(150, 150, 150)
        };
        p.rect_filled(logo, 3.0, screen_col);
        if active {
            p.rect_stroke(logo.expand(3.0), 4.0, Stroke::new(2.5, ACCENT), egui::StrokeKind::Outside);
        }
        p.rect_filled(
            Rect::from_center_size(Pos2::new(logo.center().x, logo.bottom() + 5.0), Vec2::new(24.0, 6.0)),
            1.0,
            Color32::from_rgb(120, 120, 120),
        );
        p.text(
            logo.center(),
            egui::Align2::CENTER_CENTER,
            format!("{}", i + 1),
            egui::FontId::proportional(20.0),
            Color32::WHITE,
        );
        // Drag handle on the logo
        let resp = ui.interact(logo, ui.id().with(("tile", i)), Sense::click_and_drag());
        if resp.drag_started() && !name.is_empty() {
            self.dragging = Some(i);
        }
        if resp.double_clicked() && !is_local && connected {
            self.engine.switch_to_name(name);
        }
        let resp = resp.on_hover_text("Drag to rearrange. Double-click to switch to this computer.");
        let _ = resp;

        // Checkbox (15x14) + name box (106x20)
        let mut ed = self.name_editable[i];
        if !is_local
            && ui
                .put(cb_rect, egui::Checkbox::without_text(&mut ed))
                .on_hover_text("Check to type in the computer name")
                .changed()
        {
            self.name_editable[i] = ed;
            if !ed {
                self.edit.machine_matrix[i].clear();
            }
        }
        let mut text = self.edit.machine_matrix[i].clone();
        let te = egui::TextEdit::singleline(&mut text)
            .char_limit(settings::MAX_NAME_LEN)
            .hint_text(if is_local { "" } else { "computer name" })
            .horizontal_align(egui::Align::Center)
            .interactive(self.name_editable[i] && !is_local);
        if ui.put(nm_rect, te).changed() {
            self.edit.machine_matrix[i] = text;
        }
    }

    fn other_options(&mut self, ui: &mut egui::Ui) {
        let e = &mut self.edit;
        ui.columns(2, |cols| {
            let ui = &mut cols[0];
            ui.checkbox(&mut e.share_clipboard, "Share Clipboard");
            ui.add_enabled_ui(e.share_clipboard, |ui| {
                ui.checkbox(&mut e.transfer_file, "Transfer files").on_hover_text(
                    "Copy files or folders on one computer and paste them on another. \
                     Both computers need ShareMouse.",
                );
            });
            ui.checkbox(&mut e.block_screen_saver, "Block Screen Saver on other machines");
            ui.checkbox(&mut e.hide_logon_logo, "Hide logo from Logon Screen");
            ui.checkbox(&mut e.disable_cad, "Disable CAD");
            ui.checkbox(&mut e.matrix_circle, "Wrap Mouse");
            ui.checkbox(&mut e.block_mouse_at_corners, "Block mouse at screen corners");
            ui.checkbox(&mut e.hide_mouse, "Hide mouse at screen edge");
            let ui = &mut cols[1];
            ui.checkbox(&mut e.move_mouse_relatively, "Move mouse relatively");
            ui.checkbox(&mut e.draw_mouse, "Draw mouse cursor");
            ui.checkbox(&mut e.reverse_lookup, "Validate remote machine IP Address");
            ui.checkbox(&mut e.use_vk_map, "Use Key Mappings");
            ui.checkbox(&mut e.same_subnet_only, "Same subnet only");
            ui.checkbox(&mut e.show_clip_net_status, "Show clipboard/network status messages");
            #[cfg(target_os = "macos")]
            ui.checkbox(&mut e.mac_swap_ctrl_command, "Swap Ctrl and Command").on_hover_text(
                "Shortcuts feel the same on both: Ctrl+C on a Windows keyboard copies on this Mac, \
                 and Command+C here copies on Windows.",
            );
        });
        ui.add_space(6.0);
        group(ui, " Keyboard Shortcuts ", |ui| {
            egui::Grid::new("hotkeys").num_columns(2).spacing([14.0, 4.0]).show(ui, |ui| {
                ui.label("Easy Mouse:");
                egui::ComboBox::from_id_salt("easy")
                    .selected_text(EasyMouse::from_i32(e.easy_mouse).label())
                    .show_ui(ui, |ui| {
                        for m in [EasyMouse::Enable, EasyMouse::Ctrl, EasyMouse::Shift, EasyMouse::Disable] {
                            ui.selectable_value(&mut e.easy_mouse, m as i32, m.label());
                        }
                    });
                ui.end_row();

                ui.label("Switch between machines, Ctrl+Alt+:");
                ui.horizontal(|ui| {
                    ui.radio_value(&mut e.hotkey_switch_machine, 0, "Disable");
                    ui.radio_value(&mut e.hotkey_switch_machine, 49, "1, 2, 3, 4");
                    ui.radio_value(&mut e.hotkey_switch_machine, 112, "F1, F2, F3, F4");
                });
                ui.end_row();

                hotkey_row(ui, "Show Settings Form, Ctrl+Alt+:", "hk_set", &mut e.hotkey_show_settings);
                hotkey_row(ui, "Lock machine(s), Ctrl+Alt+:", "hk_lock", &mut e.hotkey_lock);
                hotkey_row(ui, "Reconnect to other machines, Ctrl+Alt+:", "hk_rec", &mut e.hotkey_reconnect);
                hotkey_row(ui, "Exit the application, Ctrl+Alt+Shift+:", "hk_exit", &mut e.hotkey_exit);
                hotkey_row(ui, "Toggle Easy Mouse, Ctrl+Alt+:", "hk_easy", &mut e.hotkey_toggle_easy_mouse);
                hotkey_row(ui, "Custom screen capture, Ctrl+Shift+:", "hk_cap", &mut e.hotkey_capture);

                ui.label("Switch to ALL PC mode:");
                egui::ComboBox::from_id_salt("hk_all")
                    .selected_text(match e.hotkey_switch_all {
                        0 => "Disable".to_string(),
                        1 => "Ctrl*3".to_string(),
                        v => format!("Ctrl+Alt+{}", char::from_u32(v).unwrap_or('?')),
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut e.hotkey_switch_all, 0, "Disable");
                        ui.selectable_value(&mut e.hotkey_switch_all, 1, "Ctrl*3");
                        for c in b'A'..=b'Z' {
                            ui.selectable_value(
                                &mut e.hotkey_switch_all,
                                c as u32,
                                format!("Ctrl+Alt+{}", c as char),
                            );
                        }
                    });
                ui.end_row();
            });
        });
    }

    fn ip_mappings(&mut self, ui: &mut egui::Ui) {
        group(ui, " Machine name to IP address mappings ", |ui| {
            ui.label(
                RichText::new(
                    "One mapping per line: computer name, a space, then its IP address. \
                     Used when a name can't be found on the network.",
                )
                .small(),
            );
            ui.add(
                egui::TextEdit::multiline(&mut self.edit.name2ip)
                    .char_limit(1024)
                    .font(egui::FontId::monospace(13.0))
                    .desired_rows(12)
                    .desired_width(f32::INFINITY),
            );
        });
        ui.add_space(8.0);
        ui.label(format!(
            "This computer: {}    Port: {} (input), {} (clipboard)",
            settings::local_machine_name(),
            self.edit.tcp_port + 1,
            self.edit.tcp_port
        ));
    }

    fn dialogs(&mut self, ctx: &egui::Context) {
        if self.confirm_new_key {
            egui::Window::new("New key")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.label("Do you really want to generate a new key?");
                    ui.label("Every other computer will need the new key too.");
                    ui.horizontal(|ui| {
                        if ui.button("Yes").clicked() {
                            let k = settings::create_random_key();
                            self.key_text = settings::key_display(&k);
                            self.show_key = true;
                            self.confirm_new_key = false;
                            self.message = Some(
                                "New security key was generated, update other machines to the same key."
                                    .into(),
                            );
                        }
                        if ui.button("No").clicked() {
                            self.confirm_new_key = false;
                        }
                    });
                });
        }
        if let Some(msg) = self.message.clone() {
            egui::Window::new("ShareMouse")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.set_max_width(320.0);
                    ui.label(msg);
                    if ui.button("OK").clicked() {
                        self.message = None;
                    }
                });
        }
        if self.show_log {
            let lines = self.engine.log_lines();
            let mut open = true;
            egui::Window::new("Mini Log")
                .open(&mut open)
                .default_size([420.0, 220.0])
                .show(ctx, |ui| {
                    egui::ScrollArea::vertical().stick_to_bottom(true).show(ui, |ui| {
                        for l in lines {
                            ui.label(RichText::new(l).monospace().size(11.0));
                        }
                    });
                });
            self.show_log = open;
        }
        if self.show_about {
            let mut open = true;
            egui::Window::new("About ShareMouse")
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .show(ctx, |ui| {
                    ui.label(RichText::new("ShareMouse").strong().size(16.0));
                    ui.label(format!("Version {}", env!("CARGO_PKG_VERSION")));
                    ui.add_space(4.0);
                    ui.label("Control up to four computers with one mouse and keyboard.");
                    ui.label("Move the pointer past a screen edge to switch computers.");
                    ui.label("Ctrl+Alt+F1..F4 jumps straight to a computer.");
                    ui.label("Copy on one computer, paste on another.");
                });
            self.show_about = open;
        }
        if self.show_setup {
            let mut open = true;
            let mut done = false;
            egui::Window::new("Let's get started")
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.set_max_width(380.0);
                    ui.label(RichText::new("Link your computers").strong().size(15.0));
                    ui.add_space(4.0);
                    ui.label("1. Install this app on every computer you want to link.");
                    ui.label("2. Use one SECURITY CODE on all of them:");
                    ui.label(
                        RichText::new(settings::key_display(&settings::strip_key(&self.key_text)))
                            .monospace()
                            .size(16.0)
                            .strong(),
                    );
                    ui.label(format!("THIS COMPUTER'S NAME: {}", settings::local_machine_name()));
                    ui.label("3. Type the OTHER COMPUTER'S NAME into an empty tile and press Apply.");
                    ui.add_space(6.0);
                    if ui.button("Done").clicked() {
                        done = true;
                    }
                });
            if done || !open {
                self.show_setup = false;
                if self.edit.first_run {
                    self.edit.first_run = false;
                    self.saved.first_run = false;
                    let mut s = self.saved.clone();
                    s.first_run = false;
                    s.save();
                }
            }
        }
    }
}

fn hotkey_row(ui: &mut egui::Ui, label: &str, id: &str, value: &mut u32) {
    ui.label(label);
    egui::ComboBox::from_id_salt(id)
        .selected_text(if *value == 0 {
            "Disable".to_string()
        } else {
            char::from_u32(*value).map(|c| c.to_string()).unwrap_or_default()
        })
        .show_ui(ui, |ui| {
            ui.selectable_value(value, 0, "Disable");
            for c in b'A'..=b'Z' {
                ui.selectable_value(value, c as u32, (c as char).to_string());
            }
        });
    ui.end_row();
}

fn group(ui: &mut egui::Ui, title: &str, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .stroke(Stroke::new(1.0, Color32::from_rgb(213, 223, 229)))
        .inner_margin(egui::Margin { left: 8, right: 8, top: 4, bottom: 6 })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(title.trim()).color(Color32::from_rgb(0, 70, 140)));
            add(ui);
        });
}
