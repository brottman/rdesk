//! Native egui UI for the pure-Rust rDesk app.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, Layout, Margin, RichText, Sense, Stroke,
    StrokeKind, Ui,
};
use tokio::sync::mpsc;

use rdesk_core::capture::{self, Monitor};
use rdesk_core::events::HostStatusUpdate;
use rdesk_core::protocol::{ClientMsg, Mods, MouseButton};
use rdesk_core::relay::RelayDevice;
use rdesk_core::util;

use crate::config::{self, AddressEntry, EguiConfig};
use crate::host::{HostEvent, HostHandle, HostLaunch};
use crate::icons::Icon as LucideIcon;
use crate::secrets::{self, SavedDevice};
use crate::viewer::{self, ViewerEvent, ViewerHandle, ViewerHello};

const FONT_MEDIUM: &str = "rdesk-inter-medium";
const FONT_SEMIBOLD: &str = "rdesk-inter-semibold";

fn medium_family() -> egui::FontFamily {
    egui::FontFamily::Name(FONT_MEDIUM.into())
}

fn semibold_family() -> egui::FontFamily {
    egui::FontFamily::Name(FONT_SEMIBOLD.into())
}

fn regular_font(size: f32) -> egui::FontId {
    egui::FontId::proportional(size)
}

fn medium_font(size: f32) -> egui::FontId {
    egui::FontId::new(size, medium_family())
}

fn semibold_font(size: f32) -> egui::FontId {
    egui::FontId::new(size, semibold_family())
}

fn install_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let regular = "Inter-Regular";
    let medium = "Inter-Medium";
    let semibold = "Inter-SemiBold";
    let mono = "LiberationMono-Regular";
    fonts.font_data.insert(
        regular.to_string(),
        Arc::new(egui::FontData::from_static(include_bytes!(
            "../assets/fonts/Inter-Regular.ttf"
        ))),
    );
    fonts.font_data.insert(
        medium.to_string(),
        Arc::new(egui::FontData::from_static(include_bytes!(
            "../assets/fonts/Inter-Medium.ttf"
        ))),
    );
    fonts.font_data.insert(
        semibold.to_string(),
        Arc::new(egui::FontData::from_static(include_bytes!(
            "../assets/fonts/Inter-SemiBold.ttf"
        ))),
    );
    fonts.font_data.insert(
        mono.to_string(),
        Arc::new(egui::FontData::from_static(include_bytes!(
            "../assets/fonts/LiberationMono-Regular.ttf"
        ))),
    );

    let default_proportional = fonts
        .families
        .get(&egui::FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    let default_monospace = fonts
        .families
        .get(&egui::FontFamily::Monospace)
        .cloned()
        .unwrap_or_default();

    let mut proportional = vec![regular.to_string()];
    proportional.extend(default_proportional.iter().cloned());
    fonts
        .families
        .insert(egui::FontFamily::Proportional, proportional);

    let mut medium_chain = vec![medium.to_string(), regular.to_string()];
    medium_chain.extend(default_proportional.iter().cloned());
    fonts
        .families
        .insert(egui::FontFamily::Name(FONT_MEDIUM.into()), medium_chain);

    let mut semibold_chain = vec![semibold.to_string(), regular.to_string()];
    semibold_chain.extend(default_proportional.iter().cloned());
    fonts
        .families
        .insert(egui::FontFamily::Name(FONT_SEMIBOLD.into()), semibold_chain);

    let mut monospace = vec![mono.to_string()];
    monospace.extend(default_monospace);
    fonts
        .families
        .insert(egui::FontFamily::Monospace, monospace);

    ctx.set_fonts(fonts);
}

#[derive(Clone, Copy)]
struct Palette {
    bg: Color32,
    sidebar: Color32,
    panel: Color32,
    panel_raised: Color32,
    border: Color32,
    text: Color32,
    text_soft: Color32,
    muted: Color32,
    muted_2: Color32,
    accent: Color32,
    accent_text: Color32,
    accent_text_strong: Color32,
    green: Color32,
    green_text: Color32,
    amber: Color32,
    amber_text: Color32,
    red: Color32,
    red_text: Color32,
    extreme_bg: Color32,
    faint_bg: Color32,
    code_bg: Color32,
    hyperlink: Color32,
    active_bg: Color32,
    nav_active: Color32,
    id_color: Color32,
    inset_bg: Color32,
}

/// The exact soft-light palette from the Tauri app's `src/styles.css` (:root).
const PALETTE: Palette = Palette {
    bg: Color32::from_rgb(219, 225, 234),           // --bg #dbe1ea
    sidebar: Color32::from_rgb(213, 220, 230),      // --sidebar #d5dce6
    panel: Color32::from_rgb(231, 236, 242),        // --panel #e7ecf2
    panel_raised: Color32::from_rgb(238, 242, 247), // --card-top #eef2f7
    border: Color32::from_rgb(184, 196, 210),       // --border #b8c4d2
    text: Color32::from_rgb(27, 36, 48),            // --text #1b2430
    text_soft: Color32::from_rgb(56, 68, 84),       // --text-soft #384454
    muted: Color32::from_rgb(92, 105, 123),         // --muted #5c697b
    muted_2: Color32::from_rgb(122, 135, 152),      // --muted-2 #7a8798
    accent: Color32::from_rgb(0, 98, 214),          // --accent #0062d6
    accent_text: Color32::from_rgb(0, 76, 158),     // --accent-text #004c9e
    accent_text_strong: Color32::from_rgb(0, 60, 124), // --accent-text-strong #003c7c
    green: Color32::from_rgb(10, 138, 118),         // --green #0a8a76
    green_text: Color32::from_rgb(5, 101, 87),      // --green-text #056557
    amber: Color32::from_rgb(165, 106, 22),         // --amber #a56a16
    amber_text: Color32::from_rgb(125, 80, 8),      // --amber-text #7d5008
    red: Color32::from_rgb(192, 48, 66),            // --red #c03042
    red_text: Color32::from_rgb(166, 30, 47),       // --red-text #a61e2f
    extreme_bg: Color32::from_rgb(240, 243, 248),   // --input-bg / --modal-top #f0f3f8
    faint_bg: Color32::from_rgb(225, 231, 238),     // --panel-2 #e1e7ee
    code_bg: Color32::from_rgb(217, 224, 233),      // --panel-3 #d9e0e9
    hyperlink: Color32::from_rgb(0, 76, 158),       // --accent-text #004c9e
    active_bg: Color32::from_rgb(207, 222, 239),
    nav_active: Color32::from_rgb(210, 225, 243), // accent 0.09 over --panel
    id_color: Color32::from_rgb(0, 119, 159),     // --id #00779f
    inset_bg: Color32::from_rgb(218, 223, 230),   // --inset-bg over --panel
};

fn palette() -> Palette {
    PALETTE
}

fn theme_bg() -> Color32 {
    palette().bg
}
fn theme_sidebar() -> Color32 {
    palette().sidebar
}
fn theme_panel() -> Color32 {
    palette().panel
}
fn theme_panel_raised() -> Color32 {
    palette().panel_raised
}
fn theme_border() -> Color32 {
    palette().border
}
fn theme_text() -> Color32 {
    palette().text
}
fn theme_text_soft() -> Color32 {
    palette().text_soft
}
fn theme_muted() -> Color32 {
    palette().muted
}
fn theme_muted_2() -> Color32 {
    palette().muted_2
}
fn theme_accent() -> Color32 {
    palette().accent
}
fn theme_accent_text() -> Color32 {
    palette().accent_text
}
fn theme_accent_text_strong() -> Color32 {
    palette().accent_text_strong
}
fn theme_accent_soft() -> Color32 {
    Color32::from_rgba_unmultiplied(0, 98, 214, 31) // rgba(0,98,214,0.12)
}
fn theme_green() -> Color32 {
    palette().green
}
fn theme_green_text() -> Color32 {
    palette().green_text
}
fn theme_amber() -> Color32 {
    palette().amber
}
fn theme_amber_text() -> Color32 {
    palette().amber_text
}
fn theme_amber_bg() -> Color32 {
    Color32::from_rgba_unmultiplied(229, 163, 59, 26) // rgba(229,163,59,0.1)
}
fn theme_red() -> Color32 {
    palette().red
}
fn theme_red_text() -> Color32 {
    palette().red_text
}
fn theme_hover_bg() -> Color32 {
    Color32::from_rgba_unmultiplied(15, 23, 42, 15) // rgba(15,23,42,0.06)
}
fn theme_hover_border() -> Color32 {
    Color32::from_rgba_unmultiplied(15, 23, 42, 31) // --border-soft
}
fn theme_surface_hover() -> Color32 {
    Color32::from_rgba_unmultiplied(15, 23, 42, 9) // rgba(15,23,42,0.035)
}
fn theme_row_hover_bg() -> Color32 {
    Color32::from_rgba_unmultiplied(15, 23, 42, 9)
}
fn theme_row_hover_border() -> Color32 {
    Color32::from_rgba_unmultiplied(15, 23, 42, 31)
}
fn theme_nav_active() -> Color32 {
    palette().nav_active
}
fn theme_id_color() -> Color32 {
    palette().id_color
}
fn theme_inset_bg() -> Color32 {
    palette().inset_bg
}
fn theme_tab_bg() -> Color32 {
    Color32::from_rgb(211, 218, 228) // --tab-bg #d3dae4
}
fn theme_secondary_bg() -> Color32 {
    Color32::from_rgb(226, 232, 239) // --secondary-bg #e2e8ef
}
fn theme_secondary_hover() -> Color32 {
    Color32::from_rgb(216, 224, 233) // --secondary-hover #d8e0e9
}
fn theme_secondary_border() -> Color32 {
    Color32::from_rgb(177, 190, 206) // --secondary-border #b1bece
}
fn theme_secondary_hover_border() -> Color32 {
    Color32::from_rgb(149, 166, 186) // --secondary-hover-border #95a6ba
}
fn theme_nav_stroke() -> Color32 {
    Color32::from_rgba_unmultiplied(0, 113, 255, 66) // rgba(0,113,255,0.26)
}

fn theme_input_bg() -> Color32 {
    Color32::from_rgb(240, 243, 248) // --input-bg #f0f3f8
}

fn theme_input_border() -> Color32 {
    Color32::from_rgb(177, 190, 206) // --input-border #b1bece
}

fn theme_placeholder() -> Color32 {
    Color32::from_rgb(132, 145, 162) // --placeholder #8491a2
}

fn tauri_text_input(
    ui: &mut Ui,
    value: &mut String,
    hint: &str,
    password: bool,
    desired_width: f32,
    compact: bool,
) -> egui::Response {
    tauri_text_input_shell(
        ui,
        value,
        hint,
        password,
        desired_width,
        compact,
        None,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
fn tauri_text_input_shell(
    ui: &mut Ui,
    value: &mut String,
    hint: &str,
    password: bool,
    desired_width: f32,
    compact: bool,
    leading: Option<(LucideIcon, f32)>,
    trailing_visibility: Option<&mut bool>,
) -> egui::Response {
    let (height, radius, pad_x, gap, font_size, icon_size, action_size) = if compact {
        (36.0, 7, 9.0, 8.0, 11.5, 16.0, 26.0)
    } else {
        (45.0, 9, 11.0, 9.0, 13.0, 17.0, 26.0)
    };
    let width = if desired_width.is_infinite() {
        ui.available_width()
    } else {
        desired_width.min(ui.available_width())
    };
    let width = width.max(60.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, height), Sense::hover());
    let painter = ui.painter_at(rect.expand(5.0));
    painter.rect(
        rect,
        CornerRadius::same(radius),
        theme_input_bg(),
        Stroke::new(1.0, theme_input_border()),
        StrokeKind::Inside,
    );
    let inner = rect.shrink(1.0);
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(inner)
            .layout(Layout::left_to_right(Align::Center)),
    );
    child.set_clip_rect(inner);
    child.spacing_mut().item_spacing.x = gap;
    child.add_space(pad_x - 1.0);
    if let Some((icon, size)) = leading {
        let (icon_rect, _) = child.allocate_exact_size(egui::vec2(size, size), Sense::hover());
        icon.draw(
            &child.painter_at(icon_rect),
            icon_rect.center(),
            theme_muted_2(),
            size,
        );
    }
    let reserve = if trailing_visibility.is_some() {
        action_size + gap
    } else {
        0.0
    };
    let text_width = (child.available_width() - reserve).max(20.0);
    let response = child.add(
        egui::TextEdit::singleline(value)
            .password(password)
            .hint_text(
                RichText::new(hint)
                    .size(font_size)
                    .color(theme_placeholder()),
            )
            .desired_width(text_width)
            .min_size(egui::vec2(text_width, 0.0))
            .frame(egui::Frame::new())
            .font(regular_font(font_size))
            .text_color(theme_text()),
    );
    if let Some(show) = trailing_visibility {
        let (action_rect, action_response) =
            child.allocate_exact_size(egui::vec2(action_size, action_size), Sense::click());
        let action_hovered = action_response.hovered();
        if action_hovered {
            child.painter_at(action_rect).rect_filled(
                action_rect,
                CornerRadius::same(5),
                Color32::from_rgba_unmultiplied(15, 23, 42, 13),
            );
        }
        let icon = if *show {
            LucideIcon::EyeOff
        } else {
            LucideIcon::Eye
        };
        icon.draw(
            &child.painter_at(action_rect),
            action_rect.center(),
            if action_hovered {
                theme_text_soft()
            } else {
                theme_muted_2()
            },
            icon_size - 1.0,
        );
        if action_response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            *show = !*show;
        }
    }
    if response.has_focus() {
        painter.rect_stroke(
            rect.expand(2.0),
            CornerRadius::same(radius + 2),
            Stroke::new(3.0, Color32::from_rgba_unmultiplied(0, 113, 255, 26)),
            StrokeKind::Middle,
        );
        painter.rect_stroke(
            rect,
            CornerRadius::same(radius),
            Stroke::new(1.0, Color32::from_rgba_unmultiplied(0, 113, 255, 158)),
            StrokeKind::Inside,
        );
    }
    response
}

fn tauri_text_area(ui: &mut Ui, value: &mut String, desired_rows: usize) -> egui::Response {
    let response = ui.add(
        egui::TextEdit::multiline(value)
            .hint_text(
                RichText::new("Where it is, what it is used for…")
                    .size(12.5)
                    .color(theme_placeholder()),
            )
            .desired_rows(desired_rows)
            .desired_width(f32::INFINITY)
            .frame(
                egui::Frame::new()
                    .fill(theme_input_bg())
                    .stroke(Stroke::new(1.0, theme_input_border()))
                    .corner_radius(CornerRadius::same(9))
                    .inner_margin(Margin::symmetric(11, 10)),
            )
            .font(regular_font(12.5))
            .text_color(theme_text()),
    );
    if response.has_focus() {
        ui.painter_at(response.rect).rect_stroke(
            response.rect,
            CornerRadius::same(9),
            Stroke::new(1.0, Color32::from_rgba_unmultiplied(0, 113, 255, 158)),
            StrokeKind::Inside,
        );
    }
    response
}

fn tauri_combo_icon(
    ui: &Ui,
    rect: egui::Rect,
    visuals: &egui::style::WidgetVisuals,
    _is_open: bool,
) {
    LucideIcon::ChevronDown.draw(
        &ui.painter_at(rect),
        rect.center(),
        visuals.fg_stroke.color,
        14.0,
    );
}

fn tauri_combobox(
    ui: &mut Ui,
    id_salt: &str,
    selected: &str,
    width: f32,
    add_contents: impl FnOnce(&mut Ui),
) {
    ui.scope(|ui| {
        let style = ui.style_mut();
        style.spacing.interact_size.y = 36.0;
        style.spacing.button_padding = egui::vec2(10.0, 8.0);
        let input_bg = theme_input_bg();
        let input_border = theme_input_border();
        let focus_border = Color32::from_rgba_unmultiplied(0, 113, 255, 158);
        let visuals = &mut style.visuals.widgets;
        visuals.inactive.bg_fill = input_bg;
        visuals.inactive.weak_bg_fill = input_bg;
        visuals.inactive.bg_stroke = Stroke::new(1.0, input_border);
        visuals.inactive.fg_stroke = Stroke::new(1.0, theme_muted());
        visuals.inactive.corner_radius = CornerRadius::same(7);
        visuals.hovered.bg_fill = input_bg;
        visuals.hovered.weak_bg_fill = input_bg;
        visuals.hovered.bg_stroke = Stroke::new(1.0, focus_border);
        visuals.hovered.fg_stroke = Stroke::new(1.0, theme_muted());
        visuals.hovered.corner_radius = CornerRadius::same(7);
        visuals.open.bg_fill = input_bg;
        visuals.open.weak_bg_fill = input_bg;
        visuals.open.bg_stroke = Stroke::new(1.0, focus_border);
        visuals.open.fg_stroke = Stroke::new(1.0, theme_muted());
        visuals.open.corner_radius = CornerRadius::same(7);
        let w = width.min(ui.available_width()).max(80.0);
        egui::ComboBox::from_id_salt(id_salt)
            .selected_text(RichText::new(selected).size(11.5).color(theme_text_soft()))
            .icon(tauri_combo_icon)
            .width(w)
            .show_ui(ui, add_contents);
    });
}

fn tauri_number_input(
    ui: &mut Ui,
    value: &mut u16,
    range: std::ops::RangeInclusive<u16>,
    enabled: bool,
) -> egui::Response {
    ui.scope(|ui| {
        let style = ui.style_mut();
        style.spacing.interact_size = egui::vec2(118.0, 36.0);
        style.spacing.button_padding = egui::vec2(10.0, 8.0);
        let input_bg = theme_input_bg();
        let input_border = theme_input_border();
        let focus_border = Color32::from_rgba_unmultiplied(0, 113, 255, 158);
        let visuals = &mut style.visuals.widgets;
        visuals.inactive.bg_fill = input_bg;
        visuals.inactive.weak_bg_fill = input_bg;
        visuals.inactive.bg_stroke = Stroke::new(1.0, input_border);
        visuals.inactive.fg_stroke = Stroke::new(1.0, theme_text_soft());
        visuals.inactive.corner_radius = CornerRadius::same(7);
        visuals.hovered.bg_fill = input_bg;
        visuals.hovered.weak_bg_fill = input_bg;
        visuals.hovered.bg_stroke = Stroke::new(1.0, focus_border);
        visuals.hovered.fg_stroke = Stroke::new(1.0, theme_text());
        visuals.hovered.corner_radius = CornerRadius::same(7);
        visuals.active.bg_fill = input_bg;
        visuals.active.weak_bg_fill = input_bg;
        visuals.active.bg_stroke = Stroke::new(1.0, focus_border);
        visuals.active.fg_stroke = Stroke::new(1.0, theme_text());
        visuals.active.corner_radius = CornerRadius::same(7);
        style
            .text_styles
            .insert(egui::TextStyle::Button, regular_font(12.0));
        ui.add_enabled(enabled, egui::DragValue::new(value).range(range).speed(1.0))
    })
    .inner
}

fn apply_theme_style(ctx: &egui::Context, theme: egui::Theme, p: Palette) {
    let mut style = (*ctx.style_of(theme)).clone();
    let mut visuals = egui::Visuals::light();
    visuals.panel_fill = p.bg;
    visuals.window_fill = p.panel;
    visuals.extreme_bg_color = p.extreme_bg;
    visuals.faint_bg_color = p.faint_bg;
    visuals.code_bg_color = p.code_bg;
    visuals.window_stroke = Stroke::new(1.0, p.border);
    visuals.window_corner_radius = CornerRadius::same(14);
    visuals.menu_corner_radius = CornerRadius::same(9);
    visuals.hyperlink_color = p.hyperlink;
    visuals.error_fg_color = p.red;
    visuals.warn_fg_color = p.amber;
    visuals.selection.bg_fill = theme_accent_soft();
    visuals.selection.stroke = Stroke::new(1.0, p.accent);
    visuals.weak_text_color = Some(p.muted);

    visuals.widgets.noninteractive.bg_fill = p.panel;
    visuals.widgets.noninteractive.weak_bg_fill = p.panel;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, p.border);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, p.text_soft);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(9);

    visuals.widgets.inactive.bg_fill = theme_secondary_bg();
    visuals.widgets.inactive.weak_bg_fill = theme_secondary_bg();
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, theme_secondary_border());
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, p.text_soft);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(8);

    visuals.widgets.hovered.bg_fill = theme_secondary_hover();
    visuals.widgets.hovered.weak_bg_fill = theme_secondary_hover();
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, theme_secondary_hover_border());
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, p.text);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(8);

    visuals.widgets.active.bg_fill = p.active_bg;
    visuals.widgets.active.weak_bg_fill = p.active_bg;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, p.accent);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0, p.text);
    visuals.widgets.active.corner_radius = CornerRadius::same(8);

    visuals.widgets.open.bg_fill = theme_secondary_bg();
    visuals.widgets.open.weak_bg_fill = theme_secondary_bg();
    visuals.widgets.open.bg_stroke = Stroke::new(1.0, theme_secondary_border());
    visuals.widgets.open.corner_radius = CornerRadius::same(8);

    style.visuals = visuals;
    style.spacing.item_spacing = egui::vec2(8.0, 8.0);
    style.spacing.button_padding = egui::vec2(11.0, 6.0);
    style.spacing.interact_size.y = 28.0;
    ctx.set_style_of(theme, style);
}

pub fn install_theme(ctx: &egui::Context) {
    // The egui app follows the Tauri shell's default soft-light theme only.
    install_fonts(ctx);
    apply_theme_style(ctx, egui::Theme::Light, palette());
    apply_theme_style(ctx, egui::Theme::Dark, palette());
    ctx.set_theme(egui::ThemePreference::Light);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Home,
    Address,
    Settings,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HomeTab {
    Saved,
    Recent,
    Relay,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum TabId {
    Session(u64),
    Pending(u64),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PendingPhase {
    Contacting,
    Password,
    Connecting,
    Error,
}

enum PendingAction {
    None,
    Close,
    RetryContact,
    ConnectPassword,
    AskApproval,
    UsePassword,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ViewerAction {
    None,
    Close,
    ViewOnlyToggled,
}

struct TabAction {
    select: bool,
    close: bool,
    menu: Option<HostMenuAction>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HostMenuAction {
    OpenCli,
    OpenFiles,
    CopyId,
    UpdateHost,
    WindowsUpdate,
    ForgetPassword,
    RestartMachine,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RemoteTaskKind {
    Update,
    Restart,
    WindowsUpdate,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SettingsConfirm {
    NewId,
    NewPassword,
}

#[derive(Clone)]
struct HostConfirmRequest {
    kind: RemoteTaskKind,
    target: String,
    host_id: String,
    label: String,
    password: String,
}

struct DeviceCard {
    key: String,
    host_id: String,
    name: String,
    detail: String,
    badge: String,
    online: bool,
    busy: bool,
    notice: Option<String>,
    update_label: Option<String>,
    update_enabled: bool,
    saved_password: bool,
}

struct DeviceCardAction {
    connect: bool,
    update: bool,
    menu: Option<HostMenuAction>,
}

const RECONNECT_DELAYS_SECS: [u64; 9] = [1, 2, 3, 5, 8, 13, 21, 30, 30];

struct PendingSession {
    id: u64,
    target: String,
    hostname: String,
    host_id: String,
    address: String,
    password: String,
    connect_password: String,
    phase: PendingPhase,
    error: Option<String>,
    approval_code: Option<String>,
    show_password: bool,
    remember: bool,
    saved: bool,
    handle: Option<ViewerHandle>,
    rx: Option<mpsc::UnboundedReceiver<ViewerEvent>>,
    contact_rx: Option<mpsc::UnboundedReceiver<Result<viewer::ContactInfo, String>>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ViewerPreset {
    Speed,
    Balanced,
    Quality,
}

impl ViewerPreset {
    fn from_config(value: &str) -> Self {
        match value {
            "speed" => Self::Speed,
            "quality" => Self::Quality,
            _ => Self::Balanced,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Speed => "Speed",
            Self::Balanced => "Balanced",
            Self::Quality => "Quality",
        }
    }

    fn fps(self) -> u8 {
        30
    }

    fn quality(self) -> u8 {
        match self {
            Self::Speed => 52,
            Self::Balanced => 62,
            Self::Quality => 80,
        }
    }

    fn max_width(self) -> u16 {
        match self {
            Self::Quality => 1920,
            _ => 1600,
        }
    }
}

struct ViewerSession {
    id: u64,
    target: String,
    password: String,
    resume_token: String,
    handle: Option<ViewerHandle>,
    rx: Option<mpsc::UnboundedReceiver<ViewerEvent>>,
    status: String,
    error: Option<String>,
    hello: Option<ViewerHello>,
    connected: bool,
    input_enabled: bool,
    approval_code: Option<String>,
    stats: ViewerStats,
    texture: Option<egui::TextureHandle>,
    frame_size: Option<(u32, u32)>,
    pending_frame: Option<Vec<u8>>,
    displays: Vec<rdesk_core::protocol::DisplayInfo>,
    selected_display: Option<usize>,
    pressed_keys: HashMap<String, (String, String, Mods)>,
    pressed_buttons: HashSet<MouseButton>,
    reconnecting: bool,
    reconnect_attempts: usize,
    reconnect_after: Option<Instant>,
    latency_ms: Option<u64>,
    quality_choice: Option<ViewerPreset>,
    auto_preset: ViewerPreset,
    menu_open: bool,
    maximized: bool,
    fullscreen: bool,
}

enum UpdateTaskEvent {
    ApprovalCode {
        id: String,
        code: String,
    },
    Done {
        id: String,
        result: Result<String, String>,
    },
}

struct PendingApproval {
    request_id: String,
    peer: String,
    name: String,
    code: String,
    decision: tokio::sync::oneshot::Sender<bool>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ToastKind {
    Info,
    Success,
    Error,
}

#[derive(Clone)]
struct Toast {
    id: u64,
    text: String,
    kind: ToastKind,
    at: Instant,
}

#[derive(Default)]
struct ViewerStats {
    fps: f32,
    kbps: f32,
    width: u32,
    height: u32,
    capture_ms: f32,
    encode_ms: f32,
}

pub struct RdeskApp {
    config: EguiConfig,
    page: Page,
    home_tab: HomeTab,
    remote_update_enabled: bool,
    relay_devices: Vec<RelayDevice>,
    relay_loading: bool,
    relay_error: Option<String>,
    relay_rx: Option<mpsc::UnboundedReceiver<Result<Vec<RelayDevice>, String>>>,
    relay_last_refresh: Option<Instant>,
    update_tx: mpsc::UnboundedSender<UpdateTaskEvent>,
    update_rx: mpsc::UnboundedReceiver<UpdateTaskEvent>,
    updating_hosts: HashSet<String>,
    update_approval_codes: HashMap<String, String>,
    task_labels: HashMap<String, String>,
    confirm_request: Option<HostConfirmRequest>,
    bulk_update: Option<(usize, usize, usize)>,
    local_ip: String,
    hostname: String,
    monitors: Vec<Monitor>,
    show_password: bool,
    editing_password: bool,
    password_draft: String,
    password_error: Option<String>,
    relay_check_rx: Option<mpsc::UnboundedReceiver<Result<rdesk_core::relay::RelayCheck, String>>>,
    relay_checking: bool,
    relay_check_error: Option<String>,
    lan_peers: Vec<rdesk_core::discovery::Peer>,
    lan_scanning: bool,
    lan_scan_rx: Option<mpsc::UnboundedReceiver<Result<Vec<rdesk_core::discovery::Peer>, String>>>,
    settings_snapshot: Option<EguiConfig>,
    settings_confirm: Option<SettingsConfirm>,
    relay_dialog_open: bool,
    relay_dialog_url: String,
    relay_dialog_secret: String,
    relay_dialog_error: Option<String>,
    relay_check_ok: Option<String>,

    host_tx: mpsc::UnboundedSender<HostEvent>,
    host_rx: mpsc::UnboundedReceiver<HostEvent>,
    host_handle: Option<HostHandle>,
    host_port: Option<u16>,
    host_running: bool,
    host_connected: bool,
    host_allow_input: bool,
    host_peer: Option<String>,
    host_monitor: String,
    host_stats: ViewerStats,
    host_relay: bool,
    approvals: Vec<PendingApproval>,
    logs: Vec<String>,

    target: String,
    sessions: Vec<ViewerSession>,
    pending_sessions: Vec<PendingSession>,
    active_tab: Option<TabId>,
    next_session_id: u64,
    next_pending_id: u64,
    viewer_view_only: bool,

    addr_label: String,
    addr_target: String,
    addr_notes: String,
    addr_search: String,
    addr_dialog_open: bool,
    addr_dialog_id: Option<String>,
    addr_dialog_error: Option<String>,
    addr_focus_name: bool,
    addr_delete_id: Option<String>,
    master_dialog_open: bool,
    master_dialog_draft: String,
    master_dialog_confirm: String,
    master_dialog_error: Option<String>,
    saved_devices: Vec<SavedDevice>,
    addr_password: String,
    toasts: Vec<Toast>,
    next_toast_id: u64,
    last_view_only_title: bool,
    applied_fullscreen: bool,
    maximize_after_frames: u8,
}

impl RdeskApp {
    pub fn new(_cc: &eframe::CreationContext<'_>) -> Self {
        let mut config = config::load();
        let saved_devices = secrets::list().unwrap_or_default();
        if !config.address_book_seeded {
            for device in &saved_devices {
                let host_id = device.host_id.trim();
                if host_id.is_empty() {
                    continue;
                }
                if config.address_book.iter().any(|entry| {
                    entry.host_id == host_id
                        || entry.target.eq_ignore_ascii_case(device.target.trim())
                }) {
                    continue;
                }
                let label = if device.label.trim().is_empty() || device.label == "Unknown" {
                    format_id(host_id)
                } else {
                    device.label.clone()
                };
                config.address_book.push(AddressEntry {
                    id: util::random_hex(8),
                    label,
                    target: device.target.clone(),
                    host_id: host_id.to_string(),
                    notes: String::new(),
                    created_at: device.updated_at,
                    updated_at: device.updated_at,
                    last_connected: Some(device.updated_at),
                });
            }
            config.address_book_seeded = true;
            config = config.validate();
            let _ = config::save(&config);
        }
        let (host_tx, host_rx) = mpsc::unbounded_channel();
        let (update_tx, update_rx) = mpsc::unbounded_channel();
        let monitors = capture::list_monitors().unwrap_or_default();
        Self {
            config,
            page: Page::Home,
            home_tab: HomeTab::Saved,
            remote_update_enabled: false,
            relay_devices: Vec::new(),
            relay_loading: false,
            relay_error: None,
            relay_rx: None,
            relay_last_refresh: None,
            update_tx,
            update_rx,
            updating_hosts: HashSet::new(),
            update_approval_codes: HashMap::new(),
            task_labels: HashMap::new(),
            confirm_request: None,
            bulk_update: None,
            local_ip: util::local_ip(),
            hostname: util::hostname(),
            monitors,
            show_password: false,
            editing_password: false,
            password_draft: String::new(),
            password_error: None,
            relay_check_rx: None,
            relay_checking: false,
            relay_check_error: None,
            lan_peers: Vec::new(),
            lan_scanning: false,
            lan_scan_rx: None,
            settings_snapshot: None,
            settings_confirm: None,
            relay_dialog_open: false,
            relay_dialog_url: String::new(),
            relay_dialog_secret: String::new(),
            relay_dialog_error: None,
            relay_check_ok: None,
            host_tx,
            host_rx,
            host_handle: None,
            host_port: None,
            host_running: false,
            host_connected: false,
            host_allow_input: true,
            host_peer: None,
            host_monitor: "Display 1".to_string(),
            host_stats: ViewerStats::default(),
            host_relay: false,
            approvals: Vec::new(),
            logs: Vec::new(),
            target: String::new(),
            sessions: Vec::new(),
            pending_sessions: Vec::new(),
            active_tab: None,
            next_session_id: 1,
            next_pending_id: 1,
            viewer_view_only: false,
            addr_label: String::new(),
            addr_target: String::new(),
            addr_notes: String::new(),
            addr_search: String::new(),
            addr_dialog_open: false,
            addr_dialog_id: None,
            addr_dialog_error: None,
            addr_focus_name: false,
            addr_delete_id: None,
            addr_password: String::new(),
            saved_devices,
            master_dialog_open: false,
            master_dialog_draft: String::new(),
            master_dialog_confirm: String::new(),
            master_dialog_error: None,
            toasts: Vec::new(),
            next_toast_id: 1,
            last_view_only_title: false,
            applied_fullscreen: false,
            maximize_after_frames: 2,
        }
    }

    fn toast(&mut self, text: impl Into<String>, error: bool) {
        self.push_toast(
            text.into(),
            if error {
                ToastKind::Error
            } else {
                ToastKind::Info
            },
        );
    }

    fn toast_success(&mut self, text: impl Into<String>) {
        self.push_toast(text.into(), ToastKind::Success);
    }

    fn push_toast(&mut self, text: String, kind: ToastKind) {
        let id = self.next_toast_id;
        self.next_toast_id += 1;
        self.toasts.push(Toast {
            id,
            text,
            kind,
            at: Instant::now(),
        });
        self.toasts.truncate(3);
    }

    fn save_config(&mut self) {
        if let Err(err) = config::save(&self.config) {
            self.toast(err, true);
        }
    }

    fn saved_password_for_host(&self, host_id: &str, target: &str) -> Option<String> {
        let trimmed_id = host_id.trim();
        let trimmed_target = target.trim();
        let device = self.saved_devices.iter().find(|device| {
            (!trimmed_id.is_empty() && device.host_id == trimmed_id)
                || device.target.eq_ignore_ascii_case(trimmed_target)
        })?;
        let password = secrets::get_password(&device.host_id).ok().flatten()?;
        if password.trim().is_empty() {
            None
        } else {
            Some(password)
        }
    }

    fn has_saved_password(&self, host_id: &str) -> bool {
        let trimmed = host_id.trim();
        !trimmed.is_empty()
            && self
                .saved_devices
                .iter()
                .any(|device| device.host_id == trimmed)
    }

    fn save_saved_password(
        &mut self,
        host_id: &str,
        label: &str,
        target: &str,
        password: &str,
    ) -> bool {
        match secrets::save(host_id, label, target, password) {
            Ok(saved) => {
                self.saved_devices = saved;
                self.toast_success("Password saved for this machine");
                true
            }
            Err(err) => {
                self.toast(format!("Could not save the password: {err}"), true);
                false
            }
        }
    }

    fn forget_saved_password(&mut self, host_id: &str) -> bool {
        let host_id = host_id.trim();
        if host_id.is_empty() || !self.has_saved_password(host_id) {
            self.toast("No saved password for this host.", false);
            return false;
        }
        match secrets::forget(host_id) {
            Ok(saved) => {
                self.saved_devices = saved;
                self.toast("Saved password removed", false);
                true
            }
            Err(err) => {
                self.toast(err, true);
                false
            }
        }
    }

    fn apply_host_password(&mut self, password: String) {
        self.config.password = password;
        if let Some(handle) = self.host_handle.as_ref() {
            handle.set_password(self.config.password.clone());
        }
        self.save_config();
    }

    fn test_host_relay(&mut self) {
        if self.relay_checking {
            return;
        }
        let Some(config) = self.config.relay() else {
            self.toast("Set up a relay server first.", true);
            return;
        };
        let id = self.config.id.clone();
        let (tx, rx) = mpsc::unbounded_channel();
        self.relay_check_rx = Some(rx);
        self.relay_checking = true;
        self.relay_check_error = None;
        self.relay_check_ok = None;
        std::thread::spawn(move || {
            let result = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime.block_on(rdesk_core::relay::check(&config, &id)),
                Err(err) => Err(format!("Could not start the relay check: {err}")),
            };
            let _ = tx.send(result);
        });
    }

    fn open_relay_dialog(&mut self) {
        self.relay_dialog_url = self.config.relay_url.trim().to_string();
        self.relay_dialog_secret = self.config.relay_secret.trim().to_string();
        self.relay_dialog_error = None;
        self.relay_check_error = None;
        self.relay_check_ok = None;
        self.relay_dialog_open = true;
    }

    fn test_relay_settings(&mut self, url: String, secret: String) {
        if self.relay_checking {
            return;
        }
        let url = url.trim().to_string();
        let secret = secret.trim().to_string();
        if url.is_empty() {
            self.relay_dialog_error = Some("Enter a relay server address.".to_string());
            return;
        }
        if secret.len() < 16 {
            self.relay_dialog_error =
                Some("The relay secret must be at least 16 characters.".to_string());
            return;
        }
        let Some(config) = rdesk_core::relay::RelayConfig::from_settings(&url, &secret) else {
            self.relay_dialog_error =
                Some("Enter a valid ws:// or wss:// relay address.".to_string());
            return;
        };
        let id = self.config.id.clone();
        let (tx, rx) = mpsc::unbounded_channel();
        self.relay_dialog_error = None;
        self.relay_check_rx = Some(rx);
        self.relay_checking = true;
        self.relay_check_error = None;
        self.relay_check_ok = None;
        std::thread::spawn(move || {
            let result = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime.block_on(rdesk_core::relay::check(&config, &id)),
                Err(err) => Err(format!("Could not start the relay check: {err}")),
            };
            let _ = tx.send(result);
        });
    }

    fn relay_setup_modal(&mut self, ctx: &egui::Context) {
        if !self.relay_dialog_open {
            return;
        }
        let configured = !self.config.relay_url.trim().is_empty();
        let mut url = self.relay_dialog_url.clone();
        let mut secret = self.relay_dialog_secret.clone();
        let dialog_error = self.relay_dialog_error.clone();
        let check_error = self.relay_check_error.clone();
        let check_ok = self.relay_check_ok.clone();
        let checking = self.relay_checking;
        let mut cancel = false;
        let mut test = false;
        let mut save = false;
        let mut remove = false;
        let response = rdesk_modal(ctx, "relay-setup", 470.0, |ui| {
            let title = if configured {
                "Change relay"
            } else {
                "Set up relay"
            };
            let close_clicked = modal_header(
                ui,
                ModalTone::Accent,
                ModalIcon::Server,
                title,
                "Relay setup in one screen: server + secret, one Connect button. The relay forwards encrypted bytes only.",
                !checking,
            );
            if close_clicked {
                cancel = true;
            }
            ui.add_space(12.0);
            modal_field_label(ui, "Relay server");
            tauri_text_input(
                ui,
                &mut url,
                "wss://relay.example.com",
                false,
                f32::INFINITY,
                false,
            );
            ui.add_space(6.0);
            modal_field_label(ui, "Relay secret");
            tauri_text_input(
                ui,
                &mut secret,
                "Shared RELAY_SECRET (at least 16 characters)",
                true,
                f32::INFINITY,
                false,
            );
            ui.add_space(6.0);
            if let Some(error) = dialog_error.as_ref() {
                modal_error_text(ui, error);
            } else if let Some(error) = check_error.as_ref() {
                modal_error_text(ui, &format!("Relay check failed: {error}"));
            } else if checking {
                ui.label(
                    RichText::new("Testing relay connection…")
                        .size(11.0)
                        .color(theme_muted()),
                );
            } else if let Some(ok) = check_ok.as_ref() {
                let width = ui.available_width();
                ui.allocate_ui_with_layout(
                    egui::vec2(width, 0.0),
                    Layout::top_down(Align::Min),
                    |ui| {
                        ui.set_width(width);
                        ui.add(
                            egui::Label::new(
                                RichText::new(ok).size(11.0).color(theme_modal_green_text()),
                            )
                            .wrap(),
                        );
                    },
                );
            } else {
                ui.label(RichText::new("not checked").size(11.0).color(theme_muted()));
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if configured && modal_button(ui, "Remove relay", ModalButtonKind::Text, !checking)
                {
                    remove = true;
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if modal_button(
                        ui,
                        if configured {
                            "Connect"
                        } else {
                            "Set up relay"
                        },
                        ModalButtonKind::Primary,
                        !checking,
                    ) {
                        save = true;
                    }
                    if modal_button(ui, "Test", ModalButtonKind::Secondary, !checking) {
                        test = true;
                    }
                    if modal_button(ui, "Cancel", ModalButtonKind::Secondary, !checking) {
                        cancel = true;
                    }
                });
            });
        });
        self.relay_dialog_url = url;
        self.relay_dialog_secret = secret;
        if !checking && response.should_close() {
            cancel = true;
        }
        if cancel {
            self.relay_dialog_open = false;
            self.relay_dialog_error = None;
            return;
        }
        if test {
            let url = self.relay_dialog_url.clone();
            let secret = self.relay_dialog_secret.clone();
            self.relay_dialog_error = None;
            self.test_relay_settings(url, secret);
            return;
        }
        if remove {
            self.config.relay_url.clear();
            self.config.relay_secret.clear();
            if let Some(snapshot) = self.settings_snapshot.as_mut() {
                snapshot.relay_url.clear();
                snapshot.relay_secret.clear();
            }
            self.save_config();
            self.relay_dialog_open = false;
            self.relay_dialog_error = None;
            self.toast_success("Relay removed");
            return;
        }
        if !save {
            return;
        }
        let url = self.relay_dialog_url.trim().to_string();
        let secret = self.relay_dialog_secret.trim().to_string();
        if url.is_empty() {
            self.config.relay_url.clear();
            self.config.relay_secret.clear();
        } else {
            let Ok(base) = rdesk_core::relay::normalize_base(&url) else {
                self.relay_dialog_error =
                    Some("Enter a valid ws:// or wss:// relay address.".to_string());
                return;
            };
            if secret.len() < 16 {
                self.relay_dialog_error =
                    Some("The relay secret must be at least 16 characters.".to_string());
                return;
            }
            self.config.relay_url = base;
            self.config.relay_secret = secret;
        }
        if let Some(snapshot) = self.settings_snapshot.as_mut() {
            snapshot.relay_url = self.config.relay_url.clone();
            snapshot.relay_secret = self.config.relay_secret.clone();
        }
        self.save_config();
        self.relay_dialog_open = false;
        self.relay_dialog_error = None;
        self.toast_success(if self.config.relay_url.is_empty() {
            "Relay removed"
        } else if self.host_running {
            "Relay settings saved — stop and start hosting to apply"
        } else {
            "Relay settings saved"
        });
    }

    fn settings_confirm_modal(&mut self, ctx: &egui::Context) {
        let Some(kind) = self.settings_confirm else {
            return;
        };
        let (title, description, confirm_label, tone, confirm_kind) = match kind {
            SettingsConfirm::NewId => (
                "Generate a new device ID?",
                "The current ID will stop working immediately. Any active viewer will stay connected, but new sessions will need the new ID.",
                "Generate ID",
                ModalTone::Danger,
                ModalButtonKind::Danger,
            ),
            SettingsConfirm::NewPassword => (
                "Generate a new password?",
                "The current password will stop working immediately. Any active viewer will stay connected, but new sessions will need the new password.",
                "Generate password",
                ModalTone::Warning,
                ModalButtonKind::Primary,
            ),
        };
        let mut cancel = false;
        let mut confirm = false;
        let response = rdesk_modal(ctx, "settings-confirm", 470.0, |ui| {
            if modal_header(ui, tone, ModalIcon::Alert, title, description, true) {
                cancel = true;
            }
            ui.add_space(14.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if modal_button(ui, confirm_label, confirm_kind, true) {
                    confirm = true;
                }
                if modal_button(ui, "Cancel", ModalButtonKind::Secondary, true) {
                    cancel = true;
                }
            });
        });
        if response.should_close() {
            cancel = true;
        }
        if cancel {
            self.settings_confirm = None;
            return;
        }
        if !confirm {
            return;
        }
        self.settings_confirm = None;
        match kind {
            SettingsConfirm::NewId => {
                if self.host_running {
                    self.toast("Stop remote control before generating a new ID.", true);
                    return;
                }
                self.config.id = util::generate_id();
                if let Some(snapshot) = self.settings_snapshot.as_mut() {
                    snapshot.id = self.config.id.clone();
                }
                self.save_config();
                self.toast_success("A new device ID was generated");
            }
            SettingsConfirm::NewPassword => {
                let password = util::generate_password();
                self.apply_host_password(password);
                if let Some(snapshot) = self.settings_snapshot.as_mut() {
                    snapshot.password = self.config.password.clone();
                }
                self.toast_success("A new host password was generated");
            }
        }
    }

    fn scan_lan(&mut self) {
        if self.lan_scanning {
            return;
        }
        let discovery_port = self.config.discovery_port;
        let local_id = self.config.id.clone();
        let (tx, rx) = mpsc::unbounded_channel();
        self.lan_scan_rx = Some(rx);
        self.lan_scanning = true;
        std::thread::spawn(move || {
            let result = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime.block_on(rdesk_core::discovery::discover(
                    2400,
                    discovery_port,
                    Some(&local_id),
                )),
                Err(err) => Err(format!("Could not start the LAN scan: {err}")),
            };
            let _ = tx.send(result);
        });
    }

    fn direct_address(&self) -> String {
        format!(
            "{}:{}",
            self.local_ip,
            self.host_port.unwrap_or(self.config.host_port)
        )
    }

    fn start_host(&mut self) {
        if self.host_handle.is_some() {
            return;
        }
        let monitor = self
            .monitors
            .iter()
            .find(|monitor| monitor.index == self.config.monitor_index)
            .or_else(|| self.monitors.first())
            .cloned();
        let Some(monitor) = monitor else {
            self.toast("No display monitor is available for hosting", true);
            return;
        };
        if !self.config.relay_url.trim().is_empty() && self.config.relay_secret.trim().len() < 16 {
            self.toast("The relay secret must be at least 16 characters", true);
            return;
        }
        let relay = if self.config.relay_url.trim().is_empty() {
            None
        } else {
            match rdesk_core::relay::normalize_base(&self.config.relay_url) {
                Ok(_) => self.config.relay(),
                Err(err) => {
                    self.toast(err, true);
                    return;
                }
            }
        };
        let launch = HostLaunch {
            id: self.config.id.clone(),
            password: self.config.password.clone(),
            master_password: if self.config.master_password.is_empty() {
                None
            } else {
                Some(self.config.master_password.clone())
            },
            hostname: self.hostname.clone(),
            port: self.config.host_port,
            discovery_port: self.config.discovery_port,
            monitor,
            allow_input: true,
            allow_multiple: self.config.allow_multiple_viewers,
            relay,
        };
        match HostHandle::start(launch, self.host_tx.clone()) {
            Ok((handle, port)) => {
                self.host_handle = Some(handle);
                self.host_port = Some(port);
                self.host_running = true;
                self.host_error_clear();
                self.logs.push(format!("Host listening on port {port}"));
            }
            Err(err) => self.toast(err, true),
        }
    }

    fn host_error_clear(&mut self) {
        self.host_connected = false;
        self.host_peer = None;
    }

    fn stop_host(&mut self) {
        if let Some(mut handle) = self.host_handle.take() {
            handle.stop();
        }
        self.host_running = false;
        self.host_connected = false;
        self.host_allow_input = true;
        self.host_peer = None;
        self.host_relay = false;
    }

    fn open_connection(
        &mut self,
        target: String,
        hostname: Option<String>,
        host_id: Option<String>,
        initial_password: Option<String>,
    ) {
        let target = target.trim().to_string();
        if target.is_empty() {
            self.toast("Enter a device ID or address", true);
            return;
        }
        let id = self.next_pending_id;
        self.next_pending_id += 1;
        let host_id = host_id
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| target_host_id(&target));
        self.pending_sessions.push(PendingSession {
            id,
            target,
            hostname: hostname.unwrap_or_default(),
            host_id,
            address: String::new(),
            password: initial_password.unwrap_or_default(),
            connect_password: String::new(),
            phase: PendingPhase::Contacting,
            error: None,
            approval_code: None,
            show_password: false,
            remember: true,
            saved: false,
            handle: None,
            rx: None,
            contact_rx: None,
        });
        self.page = Page::Home;
        self.active_tab = Some(TabId::Pending(id));
        self.contact_pending(id);
    }

    fn start_viewer(&mut self) {
        let target = self.target.trim().to_string();
        if target.is_empty() {
            self.toast("Enter a device ID or address", true);
            return;
        }
        self.target.clear();
        self.open_connection(target, None, None, None);
    }

    fn contact_pending(&mut self, id: u64) {
        let Some(index) = self
            .pending_sessions
            .iter()
            .position(|pending| pending.id == id)
        else {
            return;
        };
        if let Some(mut handle) = self.pending_sessions[index].handle.take() {
            handle.stop();
        }
        self.pending_sessions[index].rx = None;
        self.pending_sessions[index].phase = PendingPhase::Contacting;
        self.pending_sessions[index].error = None;
        self.pending_sessions[index].approval_code = None;
        self.pending_sessions[index].address.clear();
        let target = self.pending_sessions[index].target.clone();
        let config = self.config.clone();
        let (tx, rx) = mpsc::unbounded_channel();
        self.pending_sessions[index].contact_rx = Some(rx);
        std::thread::spawn(move || {
            let result = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime.block_on(viewer::contact(&target, &config)),
                Err(err) => Err(format!("Could not start the contact request: {err}")),
            };
            let _ = tx.send(result);
        });
    }

    fn start_pending_connect(&mut self, id: u64, use_password: bool, from_saved: bool) {
        let Some(index) = self
            .pending_sessions
            .iter()
            .position(|pending| pending.id == id)
        else {
            return;
        };
        if let Some(mut handle) = self.pending_sessions[index].handle.take() {
            handle.stop();
        }
        let password = if use_password {
            self.pending_sessions[index].password.clone()
        } else {
            String::new()
        };
        self.pending_sessions[index].connect_password = password.clone();
        self.pending_sessions[index].saved = from_saved;
        self.pending_sessions[index].phase = PendingPhase::Connecting;
        self.pending_sessions[index].error = None;
        self.pending_sessions[index].approval_code = None;
        self.pending_sessions[index].rx = None;
        let target = self.pending_sessions[index].target.clone();
        let config = self.config.clone();
        let (handle, rx) = viewer::start(target, password, config, None);
        self.pending_sessions[index].handle = Some(handle);
        self.pending_sessions[index].rx = Some(rx);
        self.active_tab = Some(TabId::Pending(id));
    }

    fn send_pending_password_proof(&mut self, id: u64) {
        let Some(pending) = self
            .pending_sessions
            .iter_mut()
            .find(|pending| pending.id == id)
        else {
            return;
        };
        if pending.password.is_empty() {
            self.toast("Enter the device password first", true);
            return;
        }
        pending.connect_password = pending.password.clone();
        let password = pending.password.clone();
        if let Some(handle) = pending.handle.as_ref() {
            handle.send_password_proof(password);
            self.toast("Password sent — waiting for the host", false);
        }
    }

    fn close_pending(&mut self, id: u64) {
        let Some(index) = self
            .pending_sessions
            .iter()
            .position(|pending| pending.id == id)
        else {
            return;
        };
        let mut pending = self.pending_sessions.remove(index);
        if let Some(mut handle) = pending.handle.take() {
            handle.stop();
        }
        if self.active_tab == Some(TabId::Pending(id)) {
            self.select_fallback_tab();
        }
    }

    fn close_session(&mut self, id: u64) {
        let Some(index) = self.sessions.iter().position(|session| session.id == id) else {
            return;
        };
        let mut session = self.sessions.remove(index);
        if let Some(mut handle) = session.handle.take() {
            handle.stop();
        }
        if self.active_tab == Some(TabId::Session(id)) {
            self.select_fallback_tab();
        }
    }

    fn select_fallback_tab(&mut self) {
        if let Some(session) = self.sessions.last() {
            self.active_tab = Some(TabId::Session(session.id));
        } else if let Some(pending) = self.pending_sessions.last() {
            self.active_tab = Some(TabId::Pending(pending.id));
        } else {
            self.active_tab = None;
            self.page = Page::Home;
        }
    }

    fn active_tab_exists(&self) -> bool {
        match self.active_tab {
            Some(TabId::Session(id)) => self.sessions.iter().any(|session| session.id == id),
            Some(TabId::Pending(id)) => {
                self.pending_sessions.iter().any(|pending| pending.id == id)
            }
            None => false,
        }
    }

    fn process_host_events(&mut self) {
        while let Ok(event) = self.host_rx.try_recv() {
            match event {
                HostEvent::Log(line) => {
                    self.logs.push(line);
                    if self.logs.len() > 200 {
                        self.logs.drain(0..self.logs.len() - 200);
                    }
                }
                HostEvent::Error(line) => {
                    self.logs.push(format!("Error: {line}"));
                    self.toast(line, true);
                }
                HostEvent::Relay(online) => self.host_relay = online,
                HostEvent::Status(update) => match update {
                    HostStatusUpdate::Connected {
                        peer,
                        monitor,
                        allow_input,
                    } => {
                        self.host_running = true;
                        self.host_connected = true;
                        self.host_allow_input = allow_input;
                        self.host_peer = Some(peer);
                        self.host_monitor = monitor;
                    }
                    HostStatusUpdate::Stats {
                        fps,
                        kbps,
                        width,
                        height,
                        allow_input,
                    } => {
                        self.host_allow_input = allow_input;
                        self.host_stats = ViewerStats {
                            fps,
                            kbps,
                            width,
                            height,
                            ..Default::default()
                        };
                    }
                    HostStatusUpdate::Peer { label } => self.host_peer = Some(label),
                    HostStatusUpdate::Disconnected { allow_input } => {
                        self.host_connected = false;
                        self.host_allow_input = allow_input;
                        self.host_peer = None;
                        self.host_stats = ViewerStats::default();
                    }
                    HostStatusUpdate::Stopped => {
                        self.host_running = false;
                        self.host_connected = false;
                        self.host_allow_input = true;
                        self.host_peer = None;
                        self.host_relay = false;
                    }
                },
                HostEvent::Approval {
                    request_id,
                    peer,
                    name,
                    code,
                    decision,
                } => {
                    self.approvals.push(PendingApproval {
                        request_id,
                        peer,
                        name,
                        code,
                        decision,
                    });
                }
                HostEvent::ApprovalClosed(request_id) => {
                    self.approvals
                        .retain(|approval| approval.request_id != request_id);
                }
            }
        }
    }

    fn process_pending_events(&mut self) {
        let ids: Vec<u64> = self
            .pending_sessions
            .iter()
            .map(|pending| pending.id)
            .collect();
        for id in ids {
            let Some(index) = self
                .pending_sessions
                .iter()
                .position(|pending| pending.id == id)
            else {
                continue;
            };
            let contact_result = match self.pending_sessions[index].contact_rx.as_mut() {
                Some(rx) => match rx.try_recv() {
                    Ok(result) => Some(result),
                    Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => {
                        Some(Err("The contact request stopped unexpectedly".to_string()))
                    }
                    Err(tokio::sync::mpsc::error::TryRecvError::Empty) => None,
                },
                None => None,
            };
            if let Some(result) = contact_result {
                let mut connect_with_password = false;
                let mut loaded_saved = false;
                let saved_lookup = match &result {
                    Ok(info) => {
                        let pending = &self.pending_sessions[index];
                        if pending.password.trim().is_empty() && !pending.saved {
                            let lookup_id = if !info.host_id.trim().is_empty() {
                                info.host_id.as_str()
                            } else {
                                pending.host_id.as_str()
                            };
                            self.saved_password_for_host(lookup_id, &pending.target)
                        } else {
                            None
                        }
                    }
                    Err(_) => None,
                };
                {
                    let pending = &mut self.pending_sessions[index];
                    pending.contact_rx = None;
                    match result {
                        Ok(info) => {
                            if !info.hostname.trim().is_empty() {
                                pending.hostname = info.hostname;
                            }
                            if !info.host_id.trim().is_empty() {
                                pending.host_id = info.host_id;
                            }
                            pending.address = info.address;
                            pending.error = None;
                            if pending.password.trim().is_empty() {
                                if let Some(password) = saved_lookup {
                                    pending.password = password;
                                    pending.saved = true;
                                    loaded_saved = true;
                                }
                            }
                            if pending.password.trim().is_empty() {
                                pending.phase = PendingPhase::Password;
                            } else {
                                connect_with_password = true;
                            }
                        }
                        Err(err) => {
                            pending.phase = PendingPhase::Error;
                            pending.error = Some(err);
                        }
                    }
                }
                if loaded_saved {
                    self.toast_success("Saved password loaded");
                }
                if connect_with_password {
                    self.start_pending_connect(id, true, loaded_saved);
                }
                continue;
            }

            let mut event = None;
            let mut disconnected = false;
            if let Some(rx) = self.pending_sessions[index].rx.as_mut() {
                match rx.try_recv() {
                    Ok(next) => event = Some(next),
                    Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => {
                        disconnected = true;
                    }
                    Err(tokio::sync::mpsc::error::TryRecvError::Empty) => {}
                }
            }
            if disconnected {
                self.pending_sessions[index].rx = None;
                event = Some(ViewerEvent::Closed("Connection ended".to_string()));
            }
            if let Some(event) = event {
                self.apply_pending_event(id, event);
            }
        }
    }

    fn apply_pending_event(&mut self, id: u64, event: ViewerEvent) {
        let Some(index) = self
            .pending_sessions
            .iter()
            .position(|pending| pending.id == id)
        else {
            return;
        };
        match event {
            ViewerEvent::ApprovalCode(code) => {
                let pending = &mut self.pending_sessions[index];
                pending.approval_code = Some(code);
                pending.error = None;
            }
            ViewerEvent::Hello(hello) => {
                let pending = self.pending_sessions.remove(index);
                let target = if pending.target.is_empty() {
                    hello.host_id.clone()
                } else {
                    pending.target.clone()
                };
                let host_id = if hello.host_id.is_empty() {
                    pending.host_id.clone()
                } else {
                    hello.host_id.clone()
                };
                let remember_password = pending.remember;
                let password_was_saved = pending.saved;
                let connected_password = pending.connect_password.clone();
                if !host_id.is_empty() && host_id != self.config.id {
                    config::remember_recent(&mut self.config, &target, &hello.hostname, &host_id);
                    config::touch_address_entry(
                        &mut self.config,
                        &target,
                        &hello.hostname,
                        &host_id,
                    );
                }
                if remember_password && !password_was_saved && !connected_password.trim().is_empty()
                {
                    let save_host = if host_id.trim().is_empty() {
                        target.clone()
                    } else {
                        host_id.clone()
                    };
                    let save_label = if hello.hostname.trim().is_empty() {
                        save_host.clone()
                    } else {
                        hello.hostname.clone()
                    };
                    let save_target = if target.trim().is_empty() {
                        save_host.clone()
                    } else {
                        target.clone()
                    };
                    self.save_saved_password(
                        &save_host,
                        &save_label,
                        &save_target,
                        &connected_password,
                    );
                }
                let session_id = self.next_session_id;
                self.next_session_id += 1;
                let initial_preset = ViewerPreset::from_config(&self.config.viewer_preset);
                self.sessions.push(ViewerSession {
                    id: session_id,
                    target,
                    password: pending.connect_password,
                    resume_token: hello.resume_token.clone(),
                    handle: pending.handle,
                    rx: pending.rx,
                    status: "Connected — waiting for frames".to_string(),
                    error: None,
                    hello: Some(hello.clone()),
                    connected: true,
                    input_enabled: hello.input_enabled,
                    approval_code: None,
                    stats: ViewerStats {
                        fps: 0.0,
                        kbps: 0.0,
                        width: hello.width,
                        height: hello.height,
                        ..Default::default()
                    },
                    texture: None,
                    frame_size: Some((hello.width, hello.height)),
                    pending_frame: None,
                    displays: Vec::new(),
                    selected_display: None,
                    pressed_keys: HashMap::new(),
                    pressed_buttons: HashSet::new(),
                    reconnecting: false,
                    reconnect_attempts: 0,
                    reconnect_after: None,
                    latency_ms: None,
                    quality_choice: None,
                    auto_preset: initial_preset,
                    menu_open: false,
                    maximized: false,
                    fullscreen: false,
                });
                self.active_tab = Some(TabId::Session(session_id));
                self.toast_success(format!("Connected to {}", hello.hostname));
            }
            ViewerEvent::Error(message) => {
                let pending = &mut self.pending_sessions[index];
                pending.error = Some(message.clone());
                pending.phase = PendingPhase::Error;
                pending.approval_code = None;
                pending.rx = None;
                if let Some(mut handle) = pending.handle.take() {
                    handle.stop();
                }
                self.toast(message, true);
            }
            ViewerEvent::Closed(reason) => {
                let pending = &mut self.pending_sessions[index];
                if pending.phase == PendingPhase::Connecting {
                    pending.phase = PendingPhase::Error;
                    pending.error = Some(reason);
                    pending.approval_code = None;
                    pending.rx = None;
                    if let Some(mut handle) = pending.handle.take() {
                        handle.stop();
                    }
                }
            }
            ViewerEvent::InputState(_)
            | ViewerEvent::Stats { .. }
            | ViewerEvent::Latency(_)
            | ViewerEvent::Displays(_, _)
            | ViewerEvent::Info(_)
            | ViewerEvent::Frame(_) => {}
        }
    }

    fn process_session_events(&mut self) {
        let ids: Vec<u64> = self.sessions.iter().map(|session| session.id).collect();
        for id in ids {
            for _ in 0..4 {
                let Some(index) = self.sessions.iter().position(|session| session.id == id) else {
                    break;
                };
                let mut event = None;
                let mut disconnected = false;
                if let Some(rx) = self.sessions[index].rx.as_mut() {
                    match rx.try_recv() {
                        Ok(next) => event = Some(next),
                        Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => {
                            disconnected = true;
                        }
                        Err(tokio::sync::mpsc::error::TryRecvError::Empty) => break,
                    }
                }
                if disconnected {
                    self.sessions[index].rx = None;
                    event = Some(ViewerEvent::Closed("Connection ended".to_string()));
                }
                let Some(event) = event else {
                    break;
                };
                let is_terminal = matches!(event, ViewerEvent::Closed(_));
                if !self.apply_session_event(id, event) {
                    self.close_session(id);
                    break;
                }
                if is_terminal {
                    break;
                }
            }
        }
    }

    fn apply_session_event(&mut self, id: u64, event: ViewerEvent) -> bool {
        let Some(index) = self.sessions.iter().position(|session| session.id == id) else {
            return false;
        };
        match event {
            ViewerEvent::ApprovalCode(code) => {
                let session = &mut self.sessions[index];
                session.approval_code = Some(code);
                session.error = None;
                session.status = "Waiting for the target machine to accept…".to_string();
                true
            }
            ViewerEvent::Hello(hello) => {
                let was_reconnecting = self.sessions[index].reconnecting;
                let target = self.sessions[index].target.clone();
                let host_id = if hello.host_id.is_empty() {
                    target.clone()
                } else {
                    hello.host_id.clone()
                };
                let hostname = hello.hostname.clone();
                {
                    let session = &mut self.sessions[index];
                    session.connected = true;
                    session.reconnecting = false;
                    session.reconnect_attempts = 0;
                    session.reconnect_after = None;
                    session.status = "Connected — waiting for frames".to_string();
                    session.error = None;
                    session.approval_code = None;
                    session.input_enabled = hello.input_enabled;
                    session.resume_token = hello.resume_token.clone();
                    session.latency_ms = None;
                    session.stats = ViewerStats {
                        fps: 0.0,
                        kbps: 0.0,
                        width: hello.width,
                        height: hello.height,
                        ..Default::default()
                    };
                    session.frame_size = Some((hello.width, hello.height));
                    session.hello = Some(hello);
                }
                if !host_id.is_empty() && host_id != self.config.id {
                    config::remember_recent(&mut self.config, &target, &hostname, &host_id);
                    config::touch_address_entry(&mut self.config, &target, &hostname, &host_id);
                }
                if was_reconnecting {
                    self.toast_success(format!("Reconnected to {hostname}"));
                }
                true
            }
            ViewerEvent::Frame(bytes) => {
                self.sessions[index].pending_frame = Some(bytes);
                true
            }
            ViewerEvent::Stats {
                fps,
                kbps,
                width,
                height,
                input_enabled,
                capture_ms,
                encode_ms,
                secure: _,
            } => {
                let session = &mut self.sessions[index];
                session.stats = ViewerStats {
                    fps,
                    kbps,
                    width,
                    height,
                    capture_ms,
                    encode_ms,
                };
                session.input_enabled = input_enabled;
                true
            }
            ViewerEvent::Latency(ms) => {
                self.sessions[index].latency_ms = Some(ms);
                true
            }
            ViewerEvent::InputState(enabled) => {
                self.sessions[index].input_enabled = enabled;
                true
            }
            ViewerEvent::Displays(displays, selected) => {
                let session = &mut self.sessions[index];
                session.displays = displays;
                session.selected_display = Some(selected);
                true
            }
            ViewerEvent::Info(message) => {
                self.sessions[index].status = message;
                true
            }
            ViewerEvent::Error(message) => {
                let in_reconnect_attempt = {
                    let session = &mut self.sessions[index];
                    session.error = Some(message.clone());
                    session.status = message.clone();
                    session.reconnecting && !session.connected && session.reconnect_after.is_none()
                };
                if in_reconnect_attempt {
                    self.fail_reconnect_attempt(id);
                } else {
                    self.toast(message, true);
                }
                true
            }
            ViewerEvent::Closed(reason) => {
                let connected = self.sessions[index].connected;
                let reconnecting = self.sessions[index].reconnecting;
                let scheduled = self.sessions[index].reconnect_after.is_some();
                if connected {
                    if reason == "Disconnected" {
                        self.toast(
                            format!("Session ended: {}", self.sessions[index].target),
                            false,
                        );
                        return false;
                    }
                    self.begin_reconnect(id);
                    true
                } else if reconnecting && !scheduled {
                    self.fail_reconnect_attempt(id);
                    true
                } else if reconnecting && scheduled {
                    self.sessions[index].rx = None;
                    true
                } else {
                    false
                }
            }
        }
    }

    fn begin_reconnect(&mut self, id: u64) {
        let Some(index) = self.sessions.iter().position(|session| session.id == id) else {
            return;
        };
        if self.sessions[index].reconnecting {
            return;
        }
        let label;
        {
            let session = &mut self.sessions[index];
            if let Some(mut handle) = session.handle.take() {
                handle.stop();
            }
            session.rx = None;
            session.connected = false;
            session.reconnecting = true;
            session.reconnect_attempts = 0;
            session.reconnect_after =
                Some(Instant::now() + Duration::from_secs(RECONNECT_DELAYS_SECS[0]));
            session.approval_code = None;
            session.input_enabled = false;
            session.pressed_keys.clear();
            session.error = None;
            session.status = "Connection lost — reconnecting…".to_string();
            label = session
                .hello
                .as_ref()
                .map(|hello| hello.hostname.clone())
                .filter(|name| !name.trim().is_empty())
                .unwrap_or_else(|| session.target.clone());
        }
        self.toast(format!("Connection lost — reconnecting to {label}…"), false);
    }

    fn fail_reconnect_attempt(&mut self, id: u64) {
        let Some(index) = self.sessions.iter().position(|session| session.id == id) else {
            return;
        };
        let mut remove = false;
        let mut message = String::new();
        {
            let session = &mut self.sessions[index];
            if let Some(mut handle) = session.handle.take() {
                handle.stop();
            }
            session.rx = None;
            if session.reconnect_attempts >= RECONNECT_DELAYS_SECS.len() {
                remove = true;
                let label = session
                    .hello
                    .as_ref()
                    .map(|hello| hello.hostname.clone())
                    .filter(|name| !name.trim().is_empty())
                    .unwrap_or_else(|| session.target.clone());
                message = format!("Could not reconnect to {label}.");
            } else {
                let delay = RECONNECT_DELAYS_SECS[session.reconnect_attempts];
                session.reconnect_after = Some(Instant::now() + Duration::from_secs(delay));
                session.status = "Connection lost — reconnecting…".to_string();
            }
        }
        if remove {
            self.toast(message, true);
            self.close_session(id);
        }
    }

    fn process_reconnects(&mut self) {
        let now = Instant::now();
        let due: Vec<u64> = self
            .sessions
            .iter()
            .filter(|session| {
                session.reconnecting
                    && session
                        .reconnect_after
                        .is_some_and(|attempt_at| attempt_at <= now)
            })
            .map(|session| session.id)
            .collect();
        for id in due {
            let Some(index) = self.sessions.iter().position(|session| session.id == id) else {
                continue;
            };
            let target = self.sessions[index].target.clone();
            let password = self.sessions[index].password.clone();
            let token = self.sessions[index].resume_token.trim().to_string();
            let resume = if token.is_empty() { None } else { Some(token) };
            let config = self.config.clone();
            let (handle, rx) = viewer::start(target, password, config, resume);
            let session = &mut self.sessions[index];
            session.handle = Some(handle);
            session.rx = Some(rx);
            session.reconnect_after = None;
            session.reconnect_attempts += 1;
            session.connected = false;
            session.reconnecting = true;
            session.status = "Reconnecting…".to_string();
            session.error = None;
            session.approval_code = None;
            session.input_enabled = false;
            session.pressed_keys.clear();
        }
    }

    fn process_background_events(&mut self) {
        if let Some(rx) = self.relay_rx.as_mut() {
            match rx.try_recv() {
                Ok(result) => {
                    self.relay_loading = false;
                    self.relay_rx = None;
                    match result {
                        Ok(devices) => {
                            self.relay_devices = devices;
                            self.relay_error = None;
                        }
                        Err(err) => {
                            self.relay_devices.clear();
                            self.relay_error = Some(err);
                        }
                    }
                }
                Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => {
                    self.relay_loading = false;
                    self.relay_rx = None;
                    self.relay_error = Some("The relay request stopped unexpectedly".to_string());
                }
                Err(tokio::sync::mpsc::error::TryRecvError::Empty) => {}
            }
        }

        let mut relay_check_result = None;
        if let Some(rx) = self.relay_check_rx.as_mut() {
            match rx.try_recv() {
                Ok(result) => relay_check_result = Some(result),
                Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => {
                    relay_check_result =
                        Some(Err("The relay check stopped unexpectedly".to_string()));
                }
                Err(tokio::sync::mpsc::error::TryRecvError::Empty) => {}
            }
        }
        if let Some(result) = relay_check_result {
            self.relay_checking = false;
            self.relay_check_rx = None;
            match result {
                Ok(check) => {
                    let message = format!(
                        "Relay accepted the connection in {} ms{}",
                        check.latency_ms,
                        if check.online {
                            " · this device is registered"
                        } else {
                            ""
                        }
                    );
                    self.relay_check_error = None;
                    self.relay_check_ok = Some(message.clone());
                    self.toast_success(message);
                }
                Err(err) => {
                    self.relay_check_error = Some(err.clone());
                    self.relay_check_ok = None;
                    self.toast(format!("Relay check failed: {err}"), true);
                }
            }
        }

        let mut lan_result = None;
        if let Some(rx) = self.lan_scan_rx.as_mut() {
            match rx.try_recv() {
                Ok(result) => lan_result = Some(result),
                Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => {
                    lan_result = Some(Err("The LAN scan stopped unexpectedly".to_string()));
                }
                Err(tokio::sync::mpsc::error::TryRecvError::Empty) => {}
            }
        }
        if let Some(result) = lan_result {
            self.lan_scanning = false;
            self.lan_scan_rx = None;
            match result {
                Ok(peers) => {
                    let empty = peers.is_empty();
                    self.lan_peers = peers;
                    if empty {
                        self.toast(
                            "No nearby devices answered. Ask the other device to start remote control.",
                            false,
                        );
                    }
                }
                Err(err) => self.toast(format!("LAN scan failed: {err}"), true),
            }
        }

        let mut updates = Vec::new();
        while let Ok(event) = self.update_rx.try_recv() {
            updates.push(event);
        }
        for event in updates {
            match event {
                UpdateTaskEvent::ApprovalCode { id, code } => {
                    self.update_approval_codes.insert(id.clone(), code.clone());
                    let label = self.relay_label(&id);
                    self.toast(
                        format!(
                            "Approval code {} for {} — accept it on the host.",
                            format_code(&code),
                            label
                        ),
                        false,
                    );
                }
                UpdateTaskEvent::Done { id, result } => {
                    self.updating_hosts.remove(&id);
                    self.update_approval_codes.remove(&id);
                    let label = self.relay_label(&id);
                    self.task_labels.remove(&id);
                    let succeeded = result.is_ok();
                    if self.bulk_update.is_none() {
                        match result {
                            Ok(message) => self.toast(format!("{label}: {message}"), false),
                            Err(err) => self
                                .toast(format!("Remote request failed for {label}: {err}"), true),
                        }
                    } else if let Err(err) = &result {
                        self.toast(format!("Remote request failed for {label}: {err}"), true);
                    }
                    let mut summary = None;
                    if let Some((remaining, _total, successes)) = self.bulk_update.as_mut() {
                        *remaining = remaining.saturating_sub(1);
                        if succeeded {
                            *successes += 1;
                        }
                        if *remaining == 0 {
                            let (_, total, successes) =
                                self.bulk_update.take().expect("bulk state");
                            summary = Some((total, successes));
                        }
                    }
                    if let Some((total, successes)) = summary {
                        let failed = total.saturating_sub(successes);
                        if failed == 0 {
                            self.toast_success(format!(
                                "Update started on {successes} machine{}",
                                if successes == 1 { "" } else { "s" }
                            ));
                        } else {
                            self.toast(
                                format!(
                                    "Update started on {successes} machine{}; {failed} failed",
                                    if successes == 1 { "" } else { "s" }
                                ),
                                true,
                            );
                        }
                    }
                    if succeeded && (self.bulk_update.is_none() || summary.is_some()) {
                        self.refresh_relay_devices();
                    }
                }
            }
        }
    }

    fn relay_label(&self, id: &str) -> String {
        if let Some(label) = self.task_labels.get(id) {
            return label.clone();
        }
        self.relay_devices
            .iter()
            .find(|device| device.id == id)
            .map(|device| {
                if device.name.trim().is_empty() {
                    format_id(&device.id)
                } else {
                    device.name.clone()
                }
            })
            .unwrap_or_else(|| format_id(id))
    }

    fn refresh_relay_devices(&mut self) {
        if self.relay_loading {
            return;
        }
        if self.config.relay().is_none() {
            self.relay_devices.clear();
            self.relay_error =
                Some("No relay server configured. Add one in Settings › Network.".to_string());
            return;
        }
        let (tx, rx) = mpsc::unbounded_channel();
        self.relay_rx = Some(rx);
        self.relay_loading = true;
        self.relay_error = None;
        self.relay_last_refresh = Some(Instant::now());
        let cfg = self.config.clone();
        std::thread::spawn(move || {
            let result = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime.block_on(viewer::list_relay_devices(&cfg)),
                Err(err) => Err(format!("Could not start the relay request: {err}")),
            };
            let _ = tx.send(result);
        });
    }

    fn request_remote_update(&mut self, device: &RelayDevice, bulk: bool) {
        let id = device.id.clone();
        if id.is_empty() || self.updating_hosts.contains(&id) {
            return;
        }
        let label = if device.name.trim().is_empty() {
            format_id(&id)
        } else {
            device.name.clone()
        };
        if !bulk {
            self.toast(format!("Requesting immediate update for {label}…"), false);
        }
        let password = self.saved_password_for_host(&id, &id).unwrap_or_default();
        self.start_remote_task(
            id.clone(),
            label,
            format!("relay:{id}"),
            password,
            RemoteTaskKind::Update,
        );
    }

    fn start_remote_task(
        &mut self,
        key: String,
        label: String,
        target: String,
        password: String,
        kind: RemoteTaskKind,
    ) {
        if key.is_empty() || self.updating_hosts.contains(&key) {
            return;
        }
        let cfg = self.config.clone();
        self.updating_hosts.insert(key.clone());
        self.task_labels.insert(key.clone(), label);
        self.update_approval_codes.remove(&key);
        let tx = self.update_tx.clone();
        let task_id = key;
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build();
            let result = match runtime {
                Ok(runtime) => {
                    let approval_tx = tx.clone();
                    let approval_id = task_id.clone();
                    let notifier = move |code| {
                        let _ = approval_tx.send(UpdateTaskEvent::ApprovalCode {
                            id: approval_id.clone(),
                            code,
                        });
                    };
                    runtime.block_on(async move {
                        match kind {
                            RemoteTaskKind::Update => {
                                viewer::remote_update(&target, &password, &cfg, notifier).await
                            }
                            RemoteTaskKind::Restart => {
                                viewer::remote_restart(&target, &password, &cfg, notifier).await
                            }
                            RemoteTaskKind::WindowsUpdate => {
                                viewer::remote_windows_update(&target, &password, &cfg, notifier)
                                    .await
                            }
                        }
                    })
                }
                Err(err) => Err(format!("Could not start the remote request: {err}")),
            };
            let _ = tx.send(UpdateTaskEvent::Done {
                id: task_id,
                result,
            });
        });
    }

    fn handle_host_menu(
        &mut self,
        ctx: &egui::Context,
        action: HostMenuAction,
        target: String,
        host_id: String,
        label: String,
        password: String,
    ) {
        match action {
            HostMenuAction::OpenCli => {
                self.toast("Remote CLI is not available in the egui app yet.", false);
            }
            HostMenuAction::OpenFiles => {
                self.toast(
                    "Remote file transfer is not available in the egui app yet.",
                    false,
                );
            }
            HostMenuAction::CopyId => {
                if host_id.trim().is_empty() {
                    self.toast("No device ID is known for this host yet.", true);
                } else {
                    ctx.copy_text(format_id(&host_id));
                    self.toast_success("Device ID copied");
                }
            }
            HostMenuAction::UpdateHost => {
                let key = format!(
                    "host:{}",
                    if host_id.trim().is_empty() {
                        target.as_str()
                    } else {
                        host_id.as_str()
                    }
                );
                if self.updating_hosts.contains(&key) {
                    return;
                }
                self.toast(format!("Requesting immediate update for {label}…"), false);
                self.start_remote_task(key, label, target, password, RemoteTaskKind::Update);
            }
            HostMenuAction::WindowsUpdate => {
                self.confirm_request = Some(HostConfirmRequest {
                    kind: RemoteTaskKind::WindowsUpdate,
                    target,
                    host_id,
                    label,
                    password,
                });
            }
            HostMenuAction::RestartMachine => {
                self.confirm_request = Some(HostConfirmRequest {
                    kind: RemoteTaskKind::Restart,
                    target,
                    host_id,
                    label,
                    password,
                });
            }
            HostMenuAction::ForgetPassword => {
                self.forget_saved_password(&host_id);
            }
        }
    }

    fn host_confirm_modal(&mut self, ctx: &egui::Context) {
        let Some(request) = self.confirm_request.clone() else {
            return;
        };
        let mut confirm = false;
        let mut cancel = false;
        let (title, description, confirm_label) = match request.kind {
            RemoteTaskKind::Restart => (
                format!("Restart {}?", request.label),
                format!(
                    "Restart the machine now? Any open applications on {} will close and active sessions will be interrupted.",
                    request.label
                ),
                "Restart machine",
            ),
            RemoteTaskKind::WindowsUpdate => (
                format!("Install Windows updates on {}?", request.label),
                format!(
                    "The host service on {} will scan, download, and install available Windows updates. The machine may restart when required.",
                    request.label
                ),
                "Install Windows updates",
            ),
            RemoteTaskKind::Update => return,
        };
        let response = rdesk_modal(ctx, "host-confirm", 470.0, |ui| {
            if modal_header(
                ui,
                ModalTone::Danger,
                ModalIcon::Alert,
                &title,
                &description,
                true,
            ) {
                cancel = true;
            }
            ui.add_space(14.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if modal_button(ui, confirm_label, ModalButtonKind::Danger, true) {
                    confirm = true;
                }
                if modal_button(ui, "Cancel", ModalButtonKind::Secondary, true) {
                    cancel = true;
                }
            });
        });
        if response.should_close() {
            cancel = true;
        }
        if cancel {
            self.confirm_request = None;
            return;
        }
        if confirm {
            let request = self.confirm_request.take().expect("confirm request");
            let key = format!(
                "host:{}",
                if request.host_id.trim().is_empty() {
                    request.target.as_str()
                } else {
                    request.host_id.as_str()
                }
            );
            let noun = match request.kind {
                RemoteTaskKind::Restart => "machine restart",
                RemoteTaskKind::WindowsUpdate => "Windows Update",
                RemoteTaskKind::Update => "host update",
            };
            self.toast(format!("Requesting {} for {}…", noun, request.label), false);
            self.start_remote_task(
                key,
                request.label,
                request.target,
                request.password,
                request.kind,
            );
        }
    }

    fn update_all_relay_hosts(&mut self) {
        let devices: Vec<RelayDevice> = self
            .relay_devices
            .iter()
            .filter(|device| {
                device.id != self.config.id
                    && device_needs_update(device)
                    && !self.updating_hosts.contains(&device.id)
            })
            .cloned()
            .collect();
        if devices.is_empty() {
            return;
        }
        let total = devices.len();
        self.bulk_update = Some((total, total, 0));
        self.toast(
            format!(
                "Requesting immediate updates for {total} online machine{}…",
                if total == 1 { "" } else { "s" }
            ),
            false,
        );
        for device in &devices {
            self.request_remote_update(device, true);
        }
    }

    fn handle_hidden_hotkeys(&mut self, ctx: &egui::Context) {
        let events = ctx.input(|input| input.events.clone());
        let mut keys = Vec::new();
        for event in &events {
            if let egui::Event::Key {
                pressed: true,
                repeat: false,
                ..
            } = event
            {
                if let Some(key) = hidden_hotkey_key(event) {
                    keys.push(key);
                }
            }
        }
        if keys.is_empty() {
            return;
        }
        ctx.input_mut(|input| {
            input
                .events
                .retain(|event| hidden_hotkey_key(event).is_none());
        });
        for key in keys {
            match key {
                egui::Key::V => {
                    self.viewer_view_only = !self.viewer_view_only;
                    self.sync_view_only_change();
                }
                egui::Key::R => {
                    self.remote_update_enabled = !self.remote_update_enabled;
                    if self.remote_update_enabled {
                        self.page = Page::Home;
                        self.home_tab = HomeTab::Relay;
                        self.active_tab = None;
                        self.refresh_relay_devices();
                        self.toast(
                            "Remote update mode enabled — Relay tab visible with Update buttons for older hosts",
                            false,
                        );
                    } else {
                        if self.home_tab == HomeTab::Relay {
                            self.home_tab = HomeTab::Saved;
                        }
                        self.toast("Remote update mode disabled", false);
                    }
                }
                egui::Key::M => self.open_master_dialog(),
                _ => {}
            }
        }
    }

    fn open_master_dialog(&mut self) {
        self.master_dialog_draft.clear();
        self.master_dialog_confirm.clear();
        self.master_dialog_error = None;
        self.master_dialog_open = true;
    }

    fn close_master_dialog(&mut self) {
        self.master_dialog_open = false;
        self.master_dialog_draft.clear();
        self.master_dialog_confirm.clear();
        self.master_dialog_error = None;
    }

    fn master_password_modal(&mut self, ctx: &egui::Context) {
        if !self.master_dialog_open {
            return;
        }
        let draft = &mut self.master_dialog_draft;
        let confirm = &mut self.master_dialog_confirm;
        let error = self.master_dialog_error.clone();
        let mut cancel = false;
        let mut submit = false;
        let response = rdesk_modal(ctx, "master-password", 470.0, |ui| {
            let close_clicked = modal_header(
                ui,
                ModalTone::Accent,
                ModalIcon::Key,
                "Change master password",
                "Enter a new hidden system master password for this computer. It is kept separate from the host password shown on Home and works as an alternate password for connections. Anyone who knows it can connect without an approval prompt. Active viewers stay connected.",
                true,
            );
            if close_clicked {
                cancel = true;
            }
            ui.add_space(12.0);
            modal_field_label(ui, "Master password");
            tauri_text_input(
                ui,
                &mut *draft,
                "At least 12 characters",
                true,
                f32::INFINITY,
                false,
            );
            ui.add_space(8.0);
            modal_field_label(ui, "Confirm master password");
            tauri_text_input(ui, &mut *confirm, "", true, f32::INFINITY, false);
            if !draft.is_empty() && draft.len() < 12 {
                ui.add_space(5.0);
                modal_error_text(ui, "Use at least 12 characters.");
            }
            if !confirm.is_empty() && *draft != *confirm {
                ui.add_space(5.0);
                modal_error_text(ui, "Passwords do not match.");
            }
            if let Some(message) = error.as_ref() {
                ui.add_space(5.0);
                modal_error_text(ui, message);
            }
            ui.add_space(10.0);
            let can_submit = draft.len() >= 12 && *draft == *confirm;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if modal_button(ui, "Cancel", ModalButtonKind::Secondary, true) {
                    cancel = true;
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if modal_button(ui, "Change password", ModalButtonKind::Primary, can_submit) {
                        submit = true;
                    }
                });
            });
        });
        if response.should_close() {
            cancel = true;
        }
        if cancel {
            self.close_master_dialog();
            return;
        }
        if !submit {
            return;
        }
        let draft = self.master_dialog_draft.clone();
        let confirm = self.master_dialog_confirm.clone();
        if draft.len() < 12 || draft.len() > 64 {
            self.master_dialog_error = Some("Use 12 to 64 characters.".to_string());
            return;
        }
        if draft != confirm {
            self.master_dialog_error = Some("Passwords do not match.".to_string());
            return;
        }
        self.config.master_password = draft.clone();
        self.save_config();
        if let Some(handle) = self.host_handle.as_ref() {
            handle.set_master_password(if draft.is_empty() { None } else { Some(draft) });
        }
        self.close_master_dialog();
        self.toast_success("Master password changed. The host password on Home was not changed.");
    }

    fn decode_pending_frames(&mut self, ctx: &egui::Context) {
        for session in &mut self.sessions {
            let Some(bytes) = session.pending_frame.take() else {
                continue;
            };
            let Ok(image) = image::load_from_memory(&bytes) else {
                continue;
            };
            let rgba = image.to_rgba8();
            let (width, height) = rgba.dimensions();
            let color = egui::ColorImage::from_rgba_unmultiplied(
                [width as usize, height as usize],
                rgba.as_raw(),
            );
            if let Some(texture) = session.texture.as_mut() {
                texture.set(color, egui::TextureOptions::LINEAR);
            } else {
                session.texture = Some(ctx.load_texture(
                    format!("rdesk-remote-frame-{}", session.id),
                    color,
                    egui::TextureOptions::LINEAR,
                ));
            }
            session.frame_size = Some((width, height));
        }
    }

    fn update_viewer_title(&mut self, ctx: &egui::Context) {
        let wanted = self.viewer_view_only;
        if wanted != self.last_view_only_title {
            self.last_view_only_title = wanted;
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(if wanted {
                "rDesk — View Only".to_string()
            } else {
                "rDesk".to_string()
            }));
        }
    }

    fn active_session_index(&self) -> Option<usize> {
        let TabId::Session(id) = self.active_tab? else {
            return None;
        };
        self.sessions.iter().position(|session| session.id == id)
    }

    fn chrome_hidden(&self) -> bool {
        self.active_session_index()
            .is_some_and(|index| self.sessions[index].fullscreen || self.sessions[index].maximized)
    }

    fn sync_view_only_change(&mut self) {
        let next = self.viewer_view_only;
        if next {
            for session in &mut self.sessions {
                release_session_input(session);
            }
        }
        self.toast(
            if next {
                "View-only mode enabled for all sessions"
            } else {
                "Full control enabled for all sessions"
            },
            false,
        );
    }

    fn handle_viewer_hotkeys(&mut self, ctx: &egui::Context) {
        let Some(index) = self.active_session_index() else {
            return;
        };
        let events = ctx.input(|input| input.events.clone());
        let mut toggle_fullscreen = false;
        let mut close_menu = false;
        let mut exit_fullscreen = false;
        let mut consume_escape = false;
        let mut saw_f11 = false;
        for event in &events {
            if let egui::Event::Key {
                key,
                physical_key,
                pressed,
                repeat,
                ..
            } = event
            {
                let chosen = physical_key.unwrap_or(*key);
                if chosen == egui::Key::F11 {
                    saw_f11 = true;
                    if *pressed && !*repeat {
                        toggle_fullscreen = true;
                    }
                } else if chosen == egui::Key::Escape && *pressed && !*repeat {
                    if self.sessions[index].menu_open {
                        close_menu = true;
                        consume_escape = true;
                    } else if self.sessions[index].fullscreen {
                        exit_fullscreen = true;
                        consume_escape = true;
                    }
                }
            }
        }
        if toggle_fullscreen {
            let session = &mut self.sessions[index];
            session.menu_open = false;
            session.fullscreen = !session.fullscreen;
        } else if close_menu {
            self.sessions[index].menu_open = false;
        } else if exit_fullscreen {
            self.sessions[index].fullscreen = false;
        }
        if saw_f11 || consume_escape {
            ctx.input_mut(|input| {
                input.events.retain(|event| {
                    let egui::Event::Key {
                        key, physical_key, ..
                    } = event
                    else {
                        return true;
                    };
                    let chosen = physical_key.unwrap_or(*key);
                    if saw_f11 && chosen == egui::Key::F11 {
                        return false;
                    }
                    if consume_escape && chosen == egui::Key::Escape {
                        return false;
                    }
                    true
                });
            });
        }
    }

    fn sync_fullscreen(&mut self, ctx: &egui::Context) {
        let desired = self
            .active_session_index()
            .is_some_and(|index| self.sessions[index].fullscreen);
        if desired != self.applied_fullscreen {
            self.applied_fullscreen = desired;
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(desired));
        }
    }

    fn connection_indicator(&self, ctx: &egui::Context) {
        let visible = self.host_connected
            && self.host_allow_input
            && self.host_stats.width > 0
            && self.host_stats.height > 0;
        if !visible {
            return;
        }
        let peer = self
            .host_peer
            .clone()
            .filter(|value| !value.trim().is_empty());
        let mut builder = egui::ViewportBuilder::default()
            .with_title("rDesk connection")
            .with_inner_size([360.0, 78.0])
            .with_min_inner_size([360.0, 78.0])
            .with_max_inner_size([360.0, 78.0])
            .with_resizable(false)
            .with_decorations(false)
            .with_transparent(true)
            .with_window_level(egui::WindowLevel::AlwaysOnTop)
            .with_taskbar(false)
            .with_active(false)
            .with_mouse_passthrough(true)
            .with_has_shadow(false)
            .with_close_button(false)
            .with_minimize_button(false)
            .with_maximize_button(false);
        if let Some(size) = ctx.input(|input| input.viewport().monitor_size) {
            if size.x >= 378.0 && size.y >= 96.0 {
                builder =
                    builder.with_position(egui::pos2(size.x - 360.0 - 18.0, size.y - 78.0 - 18.0));
            }
        }
        let indicator_id = egui::ViewportId::from_hash_of("rdesk-connection-indicator");
        ctx.show_viewport_deferred(indicator_id, builder, move |ui, _class| {
            draw_connection_indicator(ui, peer.as_deref());
        });
    }

    fn sidebar(&mut self, ui: &mut Ui) {
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            logo(ui, 36.0);
            ui.add_space(3.0);
            ui.vertical(|ui| {
                ui.label(
                    RichText::new("rDesk")
                        .size(16.5)
                        .strong()
                        .family(semibold_family())
                        .color(theme_text()),
                );
                ui.add_space(1.0);
                ui.label(
                    RichText::new("REMOTE DESKTOP")
                        .size(10.5)
                        .color(theme_muted())
                        .strong()
                        .family(semibold_family()),
                );
            });
        });
        ui.add_space(22.0);
        ui.horizontal(|ui| {
            ui.add_space(8.0);
            ui.label(
                RichText::new("WORKSPACE")
                    .size(10.0)
                    .color(theme_muted())
                    .strong()
                    .family(semibold_family()),
            );
        });
        ui.add_space(4.0);
        let showing_page = self.active_tab.is_none();
        if sidebar_nav_item(
            ui,
            NavIcon::Monitor,
            "Remote Control",
            showing_page && self.page == Page::Home,
        ) {
            self.active_tab = None;
            self.page = Page::Home;
        }
        ui.add_space(4.0);
        if sidebar_nav_item(ui, NavIcon::Folder, "File Transfer", false) {
            if self.sessions.is_empty() {
                self.toast("Connect to a device before transferring files.", false);
            } else {
                self.toast("File transfer is not available in the egui app yet.", false);
            }
        }
        ui.add_space(4.0);
        if sidebar_nav_item(
            ui,
            NavIcon::BookUser,
            "Address Book",
            showing_page && self.page == Page::Address,
        ) {
            self.active_tab = None;
            self.page = Page::Address;
        }
        ui.add_space(4.0);
        if sidebar_nav_item(
            ui,
            NavIcon::Settings,
            "Settings",
            showing_page && self.page == Page::Settings,
        ) {
            self.active_tab = None;
            self.page = Page::Settings;
        }
        let spacer = (ui.available_height() - 204.0).max(0.0);
        ui.add_space(spacer);
        if sidebar_update_link(ui) {
            self.toast(
                "Updates are installed with the AppImage build script or your package manager.",
                false,
            );
        }
        ui.add_space(2.0);
        self.sidebar_host_card(ui);
    }

    fn sidebar_host_card(&mut self, ui: &mut Ui) {
        let connected = self.host_connected;
        let running = self.host_running;
        let relay_configured = !self.config.relay_url.trim().is_empty();
        let relay = self.host_relay;
        let relay_label = if !relay_configured {
            "LAN only"
        } else if relay {
            "LAN + relay"
        } else {
            "LAN · relay offline"
        };
        let message = if connected {
            format!(
                "{} is connected to this device.",
                self.host_peer.as_deref().unwrap_or("A viewer")
            )
        } else if running {
            format!(
                "Listening for encrypted {} sessions.",
                if relay_configured {
                    "LAN and relay"
                } else {
                    "LAN"
                }
            )
        } else {
            "Start remote control to accept connections.".to_string()
        };
        let border = if connected {
            Stroke::new(1.0, theme_amber())
        } else {
            Stroke::new(1.0, theme_border())
        };
        egui::Frame::new()
            .fill(theme_panel())
            .stroke(border)
            .corner_radius(CornerRadius::same(13))
            .inner_margin(Margin::same(13))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    status_dot(
                        ui,
                        if connected {
                            theme_amber()
                        } else if running {
                            theme_green()
                        } else {
                            theme_muted()
                        },
                    );
                    ui.label(
                        RichText::new(if connected {
                            "Session active"
                        } else if running {
                            "Host online"
                        } else {
                            "Host offline"
                        })
                        .size(12.0)
                        .strong()
                        .family(semibold_family())
                        .color(theme_text()),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let (rect, _) =
                            ui.allocate_exact_size(egui::vec2(17.0, 15.0), Sense::hover());
                        draw_wifi_icon(&ui.painter_at(rect), rect.center(), theme_muted());
                    });
                });
                ui.add_space(4.0);
                ui.label(RichText::new(message).size(11.0).color(theme_muted()));
                ui.add_space(8.0);
                ui.separator();
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(relay_label).size(10.0).color(theme_muted()));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            RichText::new(format!("v{}", rdesk_core::APP_VERSION))
                                .size(10.0)
                                .color(theme_muted()),
                        );
                    });
                });
            });
    }

    fn home_page(&mut self, ui: &mut Ui) {
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if self.host_connected {
                    let mut end_session = false;
                    let peer = self
                        .host_peer
                        .clone()
                        .unwrap_or_else(|| "A viewer".to_string());
                    let mut detail = format!("{peer} is connected");
                    if self.host_stats.width > 0 && self.host_stats.height > 0 {
                        detail.push_str(&format!(
                            " · {}×{} · {} fps",
                            self.host_stats.width,
                            self.host_stats.height,
                            self.host_stats.fps.round()
                        ));
                    }
                    egui::Frame::new()
                        .fill(theme_panel_raised())
                        .stroke(Stroke::new(1.0, theme_amber()))
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(Margin::symmetric(14, 10))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                status_dot(ui, theme_amber());
                                ui.vertical(|ui| {
                                    ui.label(
                                        RichText::new("Remote session in progress")
                                            .size(11.5)
                                            .strong()
                                            .family(semibold_family())
                                            .color(theme_text()),
                                    );
                                    ui.label(
                                        RichText::new(detail.clone())
                                            .size(10.5)
                                            .color(theme_muted()),
                                    );
                                });
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if tauri_button(
                                        ui,
                                        "End session",
                                        ModalButtonKind::Danger,
                                        true,
                                        ButtonSize::Small,
                                        ButtonIcon::None,
                                        0.0,
                                    ) {
                                        end_session = true;
                                    }
                                });
                            });
                        });
                    if end_session {
                        self.stop_host();
                    }
                    ui.add_space(12.0);
                }
                let available = ui.available_width();
                let gutter = if available >= 820.0 { 28.0 } else { 16.0 };
                let left_total = if available >= 820.0 {
                    384.0
                } else {
                    (available * 0.42).clamp(210.0, 330.0)
                };
                let left_content = (left_total - gutter).max(160.0);
                let right_width = (available - left_total - gutter).max(160.0);
                let row = ui.horizontal_top(|ui| {
                    ui.allocate_ui_with_layout(
                        egui::vec2(left_content, 0.0),
                        Layout::top_down(Align::Min),
                        |ui| {
                            ui.set_width(left_content);
                            self.device_card(ui);
                        },
                    );
                    ui.add_space(gutter);
                    ui.add_space(gutter);
                    ui.allocate_ui_with_layout(
                        egui::vec2(right_width, 0.0),
                        Layout::top_down(Align::Min),
                        |ui| {
                            ui.set_width(right_width);
                            self.connect_card(ui);
                        },
                    );
                });
                let row_rect = row.response.rect;
                let divider_x = row_rect.left() + left_total;
                ui.painter().line_segment(
                    [
                        egui::pos2(divider_x, row_rect.top()),
                        egui::pos2(divider_x, row_rect.bottom()),
                    ],
                    Stroke::new(1.0, theme_border()),
                );
                ui.add_space(14.0);
                egui::CollapsingHeader::new(
                    RichText::new(format!("Host log ({})", self.logs.len()))
                        .size(12.5)
                        .color(theme_text_soft()),
                )
                .default_open(false)
                .show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .max_height(180.0)
                        .stick_to_bottom(true)
                        .show(ui, |ui| {
                            if self.logs.is_empty() {
                                ui.label(
                                    RichText::new("No events yet.")
                                        .size(11.0)
                                        .color(theme_muted()),
                                );
                            }
                            for line in &self.logs {
                                ui.label(
                                    RichText::new(line)
                                        .size(10.5)
                                        .monospace()
                                        .color(theme_text_soft()),
                                );
                            }
                        });
                });
                ui.add_space(14.0);
                ui.separator();
                ui.add_space(6.0);
                let running = self.host_running;
                let address = self.direct_address();
                let mut open_settings = false;
                ui.horizontal(|ui| {
                    status_dot(
                        ui,
                        if running {
                            theme_green()
                        } else {
                            theme_muted()
                        },
                    );
                    ui.label(
                        RichText::new(if running {
                            format!("Host ready on {address}")
                        } else {
                            "Host is not listening. Start remote control when you are ready."
                                .to_string()
                        })
                        .size(10.5)
                        .color(theme_muted()),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if tauri_button(
                            ui,
                            "Connection settings",
                            ModalButtonKind::Text,
                            true,
                            ButtonSize::Regular,
                            ButtonIcon::ArrowRight,
                            0.0,
                        ) {
                            open_settings = true;
                        }
                    });
                });
                if open_settings {
                    self.active_tab = None;
                    self.page = Page::Settings;
                }
            });
    }

    fn device_card(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("THIS DEVICE")
                    .size(9.5)
                    .strong()
                    .family(semibold_family())
                    .color(theme_muted()),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                device_status_chip(ui, self.host_connected, self.host_running);
            });
        });
        ui.add_space(4.0);

        ui.label(RichText::new("Your ID").size(11.0).color(theme_muted()));
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format_id(&self.config.id))
                    .size(29.0)
                    .monospace()
                    .color(theme_id_color())
                    .strong()
                    .family(semibold_family()),
            );
            if ui_icon_button(ui, UiIcon::Copy, "Copy device ID") {
                ui.ctx().copy_text(format_id(&self.config.id));
                self.toast_success("ID copied");
            }
        });
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Direct address")
                    .size(10.5)
                    .color(theme_muted()),
            );
            egui::Frame::new()
                .fill(theme_inset_bg())
                .corner_radius(CornerRadius::same(6))
                .inner_margin(Margin::symmetric(6, 2))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(self.direct_address())
                            .size(10.5)
                            .monospace()
                            .color(theme_text_soft()),
                    );
                });
            if ui_icon_button(ui, UiIcon::Copy, "Copy direct address") {
                ui.ctx().copy_text(self.direct_address());
                self.toast_success("Address copied");
            }
        });

        let relay_configured = !self.config.relay_url.trim().is_empty();
        let relay_label = if !relay_configured {
            "not configured".to_string()
        } else if self.host_running {
            if self.host_relay {
                "connected".to_string()
            } else {
                "offline".to_string()
            }
        } else {
            self.config.relay_url.clone()
        };
        let mut test_relay = false;
        let mut change_relay = false;
        ui.horizontal(|ui| {
            ui.label(RichText::new("Relay").size(10.5).color(theme_muted()));
            ui.label(
                RichText::new(relay_label)
                    .size(10.5)
                    .monospace()
                    .color(if self.host_relay {
                        theme_green()
                    } else {
                        theme_muted()
                    }),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if tauri_button(
                    ui,
                    if relay_configured { "Change" } else { "Set up" },
                    ModalButtonKind::Secondary,
                    true,
                    ButtonSize::Subtle,
                    ButtonIcon::None,
                    0.0,
                ) {
                    change_relay = true;
                }
                if relay_configured {
                    let can_test = !self.relay_checking
                        && self.config.relay_secret.trim().len() >= 16
                        && self.config.relay().is_some();
                    let label = if self.relay_checking {
                        "Testing…"
                    } else {
                        "Test"
                    };
                    if tauri_button(
                        ui,
                        label,
                        ModalButtonKind::Secondary,
                        can_test,
                        ButtonSize::Subtle,
                        ButtonIcon::None,
                        0.0,
                    ) {
                        test_relay = true;
                    }
                }
            });
        });
        if test_relay {
            self.test_host_relay();
        }
        if change_relay {
            self.open_relay_dialog();
        }
        if let Some(err) = self.relay_check_error.clone() {
            if relay_configured && !self.host_running {
                ui.label(
                    RichText::new(format!("Relay test failed: {err}"))
                        .size(10.0)
                        .color(theme_red()),
                );
            }
        }
        ui.separator();
        ui.label(RichText::new("Password").size(11.0).color(theme_muted()));
        if self.editing_password {
            tauri_text_input(
                ui,
                &mut self.password_draft,
                "",
                false,
                f32::INFINITY,
                false,
            );
            if let Some(error) = self.password_error.as_ref() {
                ui.label(RichText::new(error).size(10.0).color(theme_red()));
            }
            let mut cancel_edit = false;
            let mut save_password = false;
            ui.horizontal(|ui| {
                if tauri_button(
                    ui,
                    "Save",
                    ModalButtonKind::Primary,
                    true,
                    ButtonSize::Small,
                    ButtonIcon::None,
                    0.0,
                ) {
                    save_password = true;
                }
                if tauri_button(
                    ui,
                    "Cancel",
                    ModalButtonKind::Secondary,
                    true,
                    ButtonSize::Small,
                    ButtonIcon::None,
                    0.0,
                ) {
                    cancel_edit = true;
                }
            });
            if cancel_edit {
                self.editing_password = false;
                self.password_draft.clear();
                self.password_error = None;
            } else if save_password {
                let draft = self.password_draft.trim().to_string();
                if draft.len() < 6 || draft.len() > 64 {
                    self.password_error = Some("Use between 6 and 64 characters.".to_string());
                } else {
                    self.apply_host_password(draft);
                    self.editing_password = false;
                    self.password_draft.clear();
                    self.password_error = None;
                    self.toast_success("Host password updated");
                }
            }
        } else {
            let mut toggle_show = false;
            let mut copy_password = false;
            let mut edit_password = false;
            let mut new_password = false;
            ui.horizontal(|ui| {
                let display = if self.show_password {
                    self.config.password.clone()
                } else {
                    "••••••••••".to_string()
                };
                ui.label(
                    RichText::new(display)
                        .size(15.0)
                        .monospace()
                        .color(theme_text_soft()),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui_icon_button(ui, UiIcon::Refresh, "Generate a new host password") {
                        new_password = true;
                    }
                    if ui_icon_button(ui, UiIcon::Edit, "Change the host password") {
                        edit_password = true;
                    }
                    if ui_icon_button(ui, UiIcon::Copy, "Copy the host password") {
                        copy_password = true;
                    }
                    if ui_icon_button(
                        ui,
                        UiIcon::Eye(self.show_password),
                        if self.show_password {
                            "Hide the host password"
                        } else {
                            "Show the host password"
                        },
                    ) {
                        toggle_show = true;
                    }
                });
            });
            if toggle_show {
                self.show_password = !self.show_password;
            }
            if copy_password {
                ui.ctx().copy_text(self.config.password.clone());
                self.toast_success("Password copied");
            }
            if edit_password {
                self.editing_password = true;
                self.password_draft = self.config.password.clone();
                self.password_error = None;
            }
            if new_password {
                let password = util::generate_password();
                self.apply_host_password(password);
                self.editing_password = false;
                self.password_draft.clear();
                self.password_error = None;
                self.toast_success("A new host password was generated");
            }
        }
        ui.label(
            RichText::new("Optional fallback. The normal flow is an on-device approval.")
                .size(10.0)
                .color(theme_muted()),
        );
        ui.separator();
        ui.horizontal(|ui| {
            status_dot(
                ui,
                if self.host_running {
                    theme_green()
                } else {
                    theme_muted()
                },
            );
            ui.vertical(|ui| {
                ui.label(
                    RichText::new(if self.host_running {
                        "Ready for connections"
                    } else {
                        "Remote control is off"
                    })
                    .size(12.5)
                    .strong()
                    .family(semibold_family())
                    .color(theme_text()),
                );
                ui.label(
                    RichText::new(if self.host_running {
                        format!("Listening on {}", self.direct_address())
                    } else {
                        "Start hosting to accept encrypted sessions.".to_string()
                    })
                    .size(10.0)
                    .color(theme_muted()),
                );
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let running = self.host_running;
                if tauri_button(
                    ui,
                    if running { "Stop" } else { "Start" },
                    if running {
                        ModalButtonKind::Secondary
                    } else {
                        ModalButtonKind::Primary
                    },
                    true,
                    ButtonSize::Small,
                    if running {
                        ButtonIcon::Stop
                    } else {
                        ButtonIcon::Play
                    },
                    0.0,
                ) {
                    if running {
                        self.stop_host();
                    } else {
                        self.start_host();
                    }
                }
            });
        });
        ui.separator();
        egui::Frame::new()
            .fill(theme_inset_bg())
            .stroke(Stroke::new(1.0, theme_border()))
            .corner_radius(CornerRadius::same(9))
            .inner_margin(Margin::same(12))
            .show(ui, |ui| {
                ui.label(
                    RichText::new("Default display")
                        .size(10.5)
                        .color(theme_muted()),
                );
                let current = self
                    .monitors
                    .iter()
                    .find(|monitor| monitor.index == self.config.monitor_index)
                    .or_else(|| self.monitors.first());
                let current_text = current
                    .map(monitor_label)
                    .unwrap_or_else(|| "Primary display".to_string());
                tauri_combobox(
                    ui,
                    "home-monitor",
                    &current_text,
                    ui.available_width(),
                    |ui| {
                        if self.monitors.is_empty() {
                            ui.selectable_value(
                                &mut self.config.monitor_index,
                                0,
                                "Primary display",
                            );
                        }
                        for monitor in &self.monitors {
                            ui.selectable_value(
                                &mut self.config.monitor_index,
                                monitor.index,
                                monitor_label(monitor),
                            );
                        }
                    },
                );
                ui.add_space(8.0);
                ui.separator();
                ui.add_space(4.0);
                let mut allow_multiple = self.config.allow_multiple_viewers;
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new("Allow multiple viewers")
                                .size(11.0)
                                .color(theme_text_soft()),
                        );
                        ui.label(
                            RichText::new("Extra viewers join view-only")
                                .size(10.0)
                                .color(theme_muted()),
                        );
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        toggle_switch(ui, &mut allow_multiple);
                    });
                });
                if allow_multiple != self.config.allow_multiple_viewers {
                    self.config.allow_multiple_viewers = allow_multiple;
                    if let Some(handle) = self.host_handle.as_ref() {
                        handle.set_allow_multiple(allow_multiple);
                    }
                    self.save_config();
                }
            });
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let (icon_rect, _) = ui.allocate_exact_size(egui::vec2(14.0, 14.0), Sense::hover());
            LucideIcon::LockKeyhole.draw(
                &ui.painter_at(icon_rect),
                icon_rect.center(),
                theme_muted_2(),
                13.0,
            );
            ui.add_space(1.0);
            ui.label(
                RichText::new("Keys never leave this device in plaintext.")
                    .size(9.5)
                    .color(theme_muted_2()),
            );
        });
    }

    fn connect_card(&mut self, ui: &mut Ui) {
        flat_section(ui, "NEW SESSION", |ui| {
            ui.label(
                RichText::new("Connect to a remote device")
                    .size(23.0)
                    .strong()
                    .family(semibold_family())
                    .color(theme_text()),
            );
            ui.add(
                egui::Label::new(
                    RichText::new(
                        "Enter a 9-digit rDesk ID on your LAN or through the relay, or a direct IP:port address.",
                    )
                    .size(11.5)
                    .color(theme_muted()),
                )
                .wrap(),
            );
            ui.add_space(6.0);
            ui.label(
                RichText::new("Remote ID or address")
                    .size(10.5)
                    .color(theme_muted()),
            );
            tauri_text_input_shell(
                ui,
                &mut self.target,
                "123 456 789  or  192.168.1.20:47100",
                false,
                f32::INFINITY,
                false,
                Some((LucideIcon::Hash, 17.0)),
                None,
            );
            ui.horizontal(|ui| {
                let hint_width = (ui.available_width() - 162.0).clamp(120.0, 270.0);
                ui.allocate_ui_with_layout(
                    egui::vec2(hint_width, 0.0),
                    Layout::top_down(Align::Min),
                    |ui| {
                        ui.set_width(hint_width);
                        ui.set_max_width(hint_width);
                        ui.add(
                            egui::Label::new(
                                RichText::new(
                                    "Opens a connection tab right away with the device details, where you can enter the password or request approval.",
                                )
                                .size(9.5)
                                .color(theme_muted_2()),
                            )
                            .wrap(),
                        );
                    },
                );
                ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                    let can_connect = !self.target.trim().is_empty();
                    if tauri_button(
                        ui,
                        "Connect",
                        ModalButtonKind::Primary,
                        can_connect,
                        ButtonSize::Large,
                        ButtonIcon::ArrowRight,
                        148.0,
                    ) {
                        self.start_viewer();
                    }
                });
            });
            ui.separator();
            let mut selected_tab = self.home_tab;
            ui.horizontal(|ui| {
                if tab_button(ui, HomeTab::Saved, selected_tab == HomeTab::Saved) {
                    selected_tab = HomeTab::Saved;
                }
                if tab_button(ui, HomeTab::Recent, selected_tab == HomeTab::Recent) {
                    selected_tab = HomeTab::Recent;
                }
                if self.remote_update_enabled
                    && tab_button(ui, HomeTab::Relay, selected_tab == HomeTab::Relay)
                {
                    selected_tab = HomeTab::Relay;
                }
            });
            if selected_tab != self.home_tab {
                self.home_tab = selected_tab;
                if self.home_tab == HomeTab::Relay {
                    self.refresh_relay_devices();
                }
            }
            ui.add_space(4.0);
            match self.home_tab {
                HomeTab::Saved => self.saved_hosts_list(ui),
                HomeTab::Recent => self.recent_hosts_list(ui),
                HomeTab::Relay => self.relay_hosts_list(ui),
            }
        });
    }

    fn saved_hosts_list(&mut self, ui: &mut Ui) {
        if self.config.address_book.is_empty() {
            home_empty_state(
                ui,
                LucideIcon::BookUser,
                "No saved hosts",
                "Save hosts in the Address Book, or save a password when connecting, and they appear here.",
            );
            return;
        }
        let own_id = self.config.id.clone();
        let entries: Vec<AddressEntry> = self
            .config
            .address_book
            .iter()
            .filter(|entry| {
                own_id.is_empty() || (entry.host_id != own_id && entry.target != own_id)
            })
            .cloned()
            .collect();
        if entries.is_empty() {
            home_empty_state(
                ui,
                LucideIcon::BookUser,
                "No saved hosts",
                "Save hosts in the Address Book, or save a password when connecting, and they appear here.",
            );
            return;
        }
        let cards: Vec<DeviceCard> = entries
            .iter()
            .map(|entry| {
                let name = if entry.label.trim().is_empty() {
                    entry.target.clone()
                } else {
                    entry.label.clone()
                };
                let mut detail = if entry.host_id.trim().is_empty() {
                    entry.target.clone()
                } else {
                    let clean_target = entry
                        .target
                        .trim()
                        .strip_prefix("relay:")
                        .or_else(|| entry.target.trim().strip_prefix("RELAY:"))
                        .unwrap_or(entry.target.trim());
                    let id_text = format_id(&entry.host_id);
                    if clean_target == entry.host_id {
                        id_text
                    } else {
                        format!("{id_text} · {}", entry.target)
                    }
                };
                if let Some(at) = entry.last_connected {
                    detail.push_str(&format!(" · connected {}", relative_time(at)));
                }
                DeviceCard {
                    key: format!("saved:{}", entry.id),
                    host_id: entry.host_id.clone(),
                    name,
                    detail,
                    badge: "Saved".to_string(),
                    online: false,
                    busy: false,
                    notice: None,
                    update_label: None,
                    update_enabled: false,
                    saved_password: self.has_saved_password(&entry.host_id),
                }
            })
            .collect();
        let (connect, _, menu) = draw_device_grid(ui, &cards);
        if let Some((index, action)) = menu {
            let entry = &entries[index];
            let label = if entry.label.trim().is_empty() {
                entry.target.clone()
            } else {
                entry.label.clone()
            };
            let ctx = ui.ctx().clone();
            self.handle_host_menu(
                &ctx,
                action,
                entry.target.clone(),
                entry.host_id.clone(),
                label,
                String::new(),
            );
        }
        if let Some(index) = connect {
            let entry = &entries[index];
            let host_id = if entry.host_id.trim().is_empty() {
                None
            } else {
                Some(entry.host_id.clone())
            };
            self.open_connection(
                entry.target.clone(),
                Some(entry.label.clone()),
                host_id,
                None,
            );
        }
    }

    fn recent_hosts_list(&mut self, ui: &mut Ui) {
        let mut scan = false;
        ui.horizontal(|ui| {
            let count = self.config.recent.len();
            ui.label(
                RichText::new(if count > 0 {
                    format!("Recent ({count})")
                } else {
                    "Recent".to_string()
                })
                .size(11.5)
                .color(theme_text_soft())
                .strong()
                .family(semibold_family()),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let label = if self.lan_scanning {
                    "Scanning…"
                } else {
                    "Scan LAN"
                };
                if tauri_button(
                    ui,
                    label,
                    ModalButtonKind::Text,
                    !self.lan_scanning,
                    ButtonSize::Regular,
                    ButtonIcon::Refresh,
                    0.0,
                ) {
                    scan = true;
                }
            });
        });
        if scan {
            self.scan_lan();
        }
        ui.add_space(4.0);

        let recent: Vec<_> = self.config.recent.iter().take(10).cloned().collect();
        if recent.is_empty() {
            if self.lan_peers.is_empty() {
                home_empty_state(
                    ui,
                    LucideIcon::History,
                    if self.lan_scanning {
                        "Looking for devices…"
                    } else {
                        "No recent hosts"
                    },
                    "Hosts you connect to and devices on your LAN appear here.",
                );
            }
        } else {
            let cards: Vec<DeviceCard> = recent
                .iter()
                .map(|entry| {
                    let name = if entry.label.trim().is_empty() {
                        entry.target.clone()
                    } else {
                        entry.label.clone()
                    };
                    let mut detail = if entry.host_id.trim().is_empty() {
                        entry.target.clone()
                    } else {
                        format!("{} · {}", format_id(&entry.host_id), entry.target)
                    };
                    detail.push_str(&format!(" · {}", relative_time(entry.at)));
                    DeviceCard {
                        key: format!("recent:{}:{}", entry.target, entry.at),
                        host_id: entry.host_id.clone(),
                        name,
                        detail,
                        badge: "Recent".to_string(),
                        online: false,
                        busy: false,
                        notice: None,
                        update_label: None,
                        update_enabled: false,
                        saved_password: self.has_saved_password(&entry.host_id),
                    }
                })
                .collect();
            let (connect, _, menu) = draw_device_grid(ui, &cards);
            if let Some((index, action)) = menu {
                let entry = &recent[index];
                let label = if entry.label.trim().is_empty() {
                    entry.target.clone()
                } else {
                    entry.label.clone()
                };
                let ctx = ui.ctx().clone();
                self.handle_host_menu(
                    &ctx,
                    action,
                    entry.target.clone(),
                    entry.host_id.clone(),
                    label,
                    String::new(),
                );
            }
            if let Some(index) = connect {
                let entry = &recent[index];
                let hostname = if entry.label.trim().is_empty() {
                    None
                } else {
                    Some(entry.label.clone())
                };
                let host_id = if entry.host_id.trim().is_empty() {
                    None
                } else {
                    Some(entry.host_id.clone())
                };
                self.open_connection(entry.target.clone(), hostname, host_id, None);
            }
        }

        let peers = self.lan_peers.clone();
        if !peers.is_empty() {
            ui.add_space(10.0);
            ui.label(
                RichText::new(format!("On your network ({})", peers.len()))
                    .size(11.5)
                    .color(theme_text_soft())
                    .strong()
                    .family(semibold_family()),
            );
            let cards: Vec<DeviceCard> = peers
                .iter()
                .map(|peer| {
                    let version = if peer.version.trim().is_empty() {
                        String::new()
                    } else {
                        format!(" · v{}", peer.version.trim_start_matches('v'))
                    };
                    DeviceCard {
                        key: format!("nearby:{}", peer.id),
                        host_id: peer.id.clone(),
                        name: if peer.hostname.trim().is_empty() {
                            format_id(&peer.id)
                        } else {
                            peer.hostname.clone()
                        },
                        detail: format!(
                            "{} · {}:{}{}",
                            format_id(&peer.id),
                            peer.ip,
                            peer.port,
                            version
                        ),
                        badge: "Online".to_string(),
                        online: true,
                        busy: false,
                        notice: None,
                        update_label: None,
                        update_enabled: false,
                        saved_password: self.has_saved_password(&peer.id),
                    }
                })
                .collect();
            let (connect, _, menu) = draw_device_grid(ui, &cards);
            if let Some((index, action)) = menu {
                let peer = &peers[index];
                let target = format!("{}:{}", peer.ip, peer.port);
                let label = if peer.hostname.trim().is_empty() {
                    format_id(&peer.id)
                } else {
                    peer.hostname.clone()
                };
                let ctx = ui.ctx().clone();
                self.handle_host_menu(&ctx, action, target, peer.id.clone(), label, String::new());
            }
            if let Some(index) = connect {
                let peer = &peers[index];
                let hostname = if peer.hostname.trim().is_empty() {
                    None
                } else {
                    Some(peer.hostname.clone())
                };
                self.open_connection(
                    format!("{}:{}", peer.ip, peer.port),
                    hostname,
                    Some(peer.id.clone()),
                    None,
                );
            }
        }
    }

    fn relay_hosts_list(&mut self, ui: &mut Ui) {
        let devices: Vec<RelayDevice> = self
            .relay_devices
            .iter()
            .filter(|device| device.id != self.config.id)
            .cloned()
            .collect();
        let updateable = devices
            .iter()
            .filter(|device| device_needs_update(device))
            .count();
        let mut refresh = false;
        let mut update_all = false;
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!("Relay hosts ({} online)", devices.len()))
                    .size(11.5)
                    .color(theme_text_soft())
                    .strong()
                    .family(semibold_family()),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if tauri_button(
                    ui,
                    if self.relay_loading {
                        "Refreshing…"
                    } else {
                        "Refresh"
                    },
                    ModalButtonKind::Text,
                    !self.relay_loading,
                    ButtonSize::Regular,
                    ButtonIcon::Refresh,
                    0.0,
                ) {
                    refresh = true;
                }
                let label = if self.bulk_update.is_some() {
                    "Updating all…".to_string()
                } else if updateable > 0 {
                    format!("Update all ({updateable})")
                } else {
                    "Update all".to_string()
                };
                if tauri_button(
                    ui,
                    &label,
                    ModalButtonKind::Text,
                    updateable > 0 && self.bulk_update.is_none(),
                    ButtonSize::Regular,
                    ButtonIcon::Refresh,
                    0.0,
                ) {
                    update_all = true;
                }
            });
        });
        if refresh {
            self.refresh_relay_devices();
        }
        if update_all {
            self.update_all_relay_hosts();
        }
        ui.add_space(4.0);
        if devices.is_empty() {
            if let Some(err) = self.relay_error.clone() {
                ui.label(
                    RichText::new("Relay list unavailable")
                        .strong()
                        .family(semibold_family())
                        .color(theme_text()),
                );
                ui.label(RichText::new(err).size(10.5).color(theme_red()));
            } else {
                let title = if self.relay_loading {
                    "Checking the relay…"
                } else {
                    "No other devices online"
                };
                let detail = if self.config.relay().is_some() {
                    "Start remote control on another device that uses this relay."
                } else {
                    "No relay server configured. Add one in Settings › Network."
                };
                ui.label(
                    RichText::new(title)
                        .strong()
                        .family(semibold_family())
                        .color(theme_text()),
                );
                ui.label(RichText::new(detail).size(10.5).color(theme_muted()));
            }
            return;
        }
        let cards: Vec<DeviceCard> = devices
            .iter()
            .map(|device| {
                let name = if device.name.trim().is_empty() {
                    "Unnamed device".to_string()
                } else {
                    device.name.clone()
                };
                let version = if device.version.trim().is_empty() {
                    String::new()
                } else {
                    format!(" · v{}", device.version.trim_start_matches('v'))
                };
                let detail = format!("{} · via relay{version}", format_id(&device.id));
                let updating = self.updating_hosts.contains(&device.id);
                let needs_update = device_needs_update(device);
                let update_label = if updating {
                    Some("Updating…".to_string())
                } else if needs_update {
                    Some("Update".to_string())
                } else {
                    None
                };
                DeviceCard {
                    key: format!("relay:{}", device.id),
                    host_id: device.id.clone(),
                    name,
                    detail,
                    badge: "Online".to_string(),
                    online: true,
                    busy: device.busy,
                    notice: self
                        .update_approval_codes
                        .get(&device.id)
                        .map(|code| format!("Approval code {}", format_code(code))),
                    update_label,
                    update_enabled: !updating,
                    saved_password: self.has_saved_password(&device.id),
                }
            })
            .collect();
        let (connect, update, menu) = draw_device_grid(ui, &cards);
        if let Some((index, action)) = menu {
            let device = &devices[index];
            let id = device.id.clone();
            let label = if device.name.trim().is_empty() {
                "Unnamed device".to_string()
            } else {
                device.name.clone()
            };
            let ctx = ui.ctx().clone();
            self.handle_host_menu(&ctx, action, id.clone(), id, label, String::new());
        }
        if let Some(index) = update {
            let device = devices[index].clone();
            self.request_remote_update(&device, false);
        }
        if let Some(index) = connect {
            let device = &devices[index];
            let id = device.id.clone();
            let name = if device.name.trim().is_empty() {
                "Unnamed device".to_string()
            } else {
                device.name.clone()
            };
            self.open_connection(id.clone(), Some(name), Some(id), None);
        }
        if let Some(err) = self.relay_error.clone() {
            ui.label(
                RichText::new(format!("Relay list unavailable: {err}"))
                    .size(10.0)
                    .color(theme_red()),
            );
        }
    }

    fn open_address_dialog(&mut self, entry: Option<&AddressEntry>) {
        self.addr_dialog_id = entry.map(|entry| entry.id.clone());
        self.addr_label = entry.map(|entry| entry.label.clone()).unwrap_or_default();
        self.addr_target = entry.map(|entry| entry.target.clone()).unwrap_or_default();
        self.addr_notes = entry.map(|entry| entry.notes.clone()).unwrap_or_default();
        self.addr_password.clear();
        self.addr_dialog_error = None;
        self.addr_dialog_open = true;
        self.addr_focus_name = true;
    }

    fn address_dialog_modal(&mut self, ctx: &egui::Context) {
        if !self.addr_dialog_open {
            return;
        }
        let editing = self.addr_dialog_id.is_some();
        let editing_host_id = self
            .addr_dialog_id
            .as_ref()
            .and_then(|id| {
                self.config
                    .address_book
                    .iter()
                    .find(|entry| &entry.id == id)
                    .map(|entry| entry.host_id.clone())
            })
            .unwrap_or_default();
        let mut label = self.addr_label.clone();
        let mut target = self.addr_target.clone();
        let mut notes = self.addr_notes.clone();
        let mut password = self.addr_password.clone();
        let initial_label = label.clone();
        let initial_target = target.clone();
        let initial_notes = notes.clone();
        let initial_password = password.clone();
        let error = self.addr_dialog_error.clone();
        let focus_name = std::mem::take(&mut self.addr_focus_name);
        let saved_devices = self.saved_devices.clone();
        let mut cancel = false;
        let mut save = false;
        let mut forget_host_id: Option<String> = None;
        let response = rdesk_modal(ctx, "address-entry", 500.0, |ui| {
            let title = if editing {
                "Edit device"
            } else {
                "Add a device"
            };
            if modal_header(
                ui,
                ModalTone::Accent,
                ModalIcon::BookUser,
                title,
                "A 9-digit ID works on the LAN and through the relay. You can also store a direct IP:port address.",
                true,
            ) {
                cancel = true;
            }
            ui.add_space(12.0);
            modal_field_label(ui, "Name");
            let name_response = tauri_text_input_shell(
                ui,
                &mut label,
                "Office PC",
                false,
                f32::INFINITY,
                false,
                Some((LucideIcon::BookUser, 15.0)),
                None,
            );
            if focus_name {
                name_response.request_focus();
            }
            ui.add_space(6.0);
            modal_field_label(ui, "Device ID or address");
            let target_response = tauri_text_input_shell(
                ui,
                &mut target,
                "123 456 789 or 192.168.1.20:47100",
                false,
                f32::INFINITY,
                false,
                Some((LucideIcon::Monitor, 15.0)),
                None,
            );
            if target_response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter))
            {
                save = true;
            }
            ui.add_space(6.0);
            modal_field_label(ui, "Notes (optional)");
            tauri_text_area(ui, &mut notes, 3);
            let field_host_id = target_host_id(&target);
            let saved_host_id = if editing && !editing_host_id.trim().is_empty() {
                editing_host_id.clone()
            } else {
                field_host_id.clone()
            };
            let is_saved = !saved_host_id.trim().is_empty()
                && saved_devices
                    .iter()
                    .any(|device| device.host_id == saved_host_id);
            if !field_host_id.trim().is_empty() {
                ui.add_space(6.0);
                modal_field_label(
                    ui,
                    if is_saved {
                        "Replace saved password (optional)"
                    } else {
                        "Saved password (optional)"
                    },
                );
                let password_hint = if is_saved {
                    "Leave empty to keep the current one"
                } else {
                    "Leave empty to ask each time"
                };
                tauri_text_input_shell(
                    ui,
                    &mut password,
                    password_hint,
                    true,
                    f32::INFINITY,
                    false,
                    Some((LucideIcon::KeyRound, 15.0)),
                    None,
                );
                if editing && is_saved && !saved_host_id.is_empty() {
                    ui.add_space(4.0);
                    if modal_button(
                        ui,
                        "Forget the saved password",
                        ModalButtonKind::TextDanger,
                        true,
                    ) {
                        forget_host_id = Some(saved_host_id.clone());
                    }
                }
            }
            if let Some(message) = error.as_ref() {
                ui.add_space(8.0);
                modal_form_error(ui, message);
            }
            ui.add_space(12.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if tauri_button(
                    ui,
                    "Save device",
                    ModalButtonKind::Primary,
                    true,
                    ButtonSize::Regular,
                    ButtonIcon::Save,
                    0.0,
                ) {
                    save = true;
                }
                if modal_button(ui, "Cancel", ModalButtonKind::Secondary, true) {
                    cancel = true;
                }
            });
        });
        if response.should_close() {
            cancel = true;
        }
        if label.chars().count() > 64 {
            label = label.chars().take(64).collect();
        }
        if target.chars().count() > 255 {
            target = target.chars().take(255).collect();
        }
        if notes.chars().count() > 500 {
            notes = notes.chars().take(500).collect();
        }
        if password.chars().count() > 64 {
            password = password.chars().take(64).collect();
        }
        let changed = label != initial_label
            || target != initial_target
            || notes != initial_notes
            || password != initial_password;
        self.addr_label = label.clone();
        self.addr_target = target.clone();
        self.addr_notes = notes.clone();
        self.addr_password = password.clone();
        if let Some(host_id) = forget_host_id {
            self.forget_saved_password(&host_id);
            self.addr_dialog_open = false;
            self.addr_dialog_error = None;
            self.addr_password.clear();
            return;
        }
        if cancel {
            self.addr_dialog_open = false;
            self.addr_dialog_error = None;
            self.addr_password.clear();
            return;
        }
        if changed {
            self.addr_dialog_error = None;
        }
        if !save {
            return;
        }
        let id = self.addr_dialog_id.clone().unwrap_or_default();
        let host_id = target_host_id(&target);
        let entered_password = password.trim().to_string();
        if let Err(err) =
            config::save_address_entry(&mut self.config, &id, &label, &target, &host_id, &notes)
        {
            self.addr_dialog_error = Some(err);
            return;
        }
        self.addr_dialog_open = false;
        self.addr_dialog_error = None;
        self.addr_focus_name = false;
        self.addr_password.clear();
        self.toast_success("Address book updated");
        if !entered_password.is_empty() && !host_id.is_empty() {
            let save_label = if label.trim().is_empty() {
                format_id(&host_id)
            } else {
                label.trim().to_string()
            };
            self.save_saved_password(&host_id, &save_label, &target, &entered_password);
        }
    }

    fn address_delete_modal(&mut self, ctx: &egui::Context) {
        let Some(id) = self.addr_delete_id.clone() else {
            return;
        };
        let entry = self
            .config
            .address_book
            .iter()
            .find(|entry| entry.id == id)
            .cloned();
        let Some(entry) = entry else {
            self.addr_delete_id = None;
            return;
        };
        let mut cancel = false;
        let mut confirm = false;
        let response = rdesk_modal(ctx, "address-delete", 470.0, |ui| {
            let copy = format!(
                "{} will be removed from this list. A saved password, if any, stays in Settings until you forget it there.",
                entry.label
            );
            if modal_header(
                ui,
                ModalTone::Danger,
                ModalIcon::Alert,
                "Remove from the address book?",
                &copy,
                true,
            ) {
                cancel = true;
            }
            ui.add_space(14.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if modal_button(ui, "Remove", ModalButtonKind::Danger, true) {
                    confirm = true;
                }
                if modal_button(ui, "Cancel", ModalButtonKind::Secondary, true) {
                    cancel = true;
                }
            });
        });
        if response.should_close() {
            cancel = true;
        }
        if cancel {
            self.addr_delete_id = None;
            return;
        }
        if confirm {
            if let Err(err) = config::remove_address_entry(&mut self.config, &id) {
                self.toast(err, true);
            } else {
                self.toast("Removed from the address book", false);
            }
            self.addr_delete_id = None;
        }
    }

    fn address_page(&mut self, ui: &mut Ui) {
        let mut add_new = false;
        let mut edit_id: Option<String> = None;
        let mut delete_id: Option<String> = None;
        let mut connect_entry: Option<AddressEntry> = None;
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let count = self.config.address_book.len();
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("CONTACTS")
                                    .size(10.5)
                                    .color(theme_accent_text())
                                    .strong().family(semibold_family()),
                            );
                            egui::Frame::new()
                                .fill(theme_inset_bg())
                                .stroke(Stroke::new(1.0, theme_border()))
                                .corner_radius(CornerRadius::same(9))
                                .inner_margin(Margin::symmetric(8, 3))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        let (icon_rect, _) = ui.allocate_exact_size(
                                            egui::vec2(12.0, 12.0),
                                            Sense::hover(),
                                        );
                                        draw_book_user_icon(
                                            &ui.painter_at(icon_rect),
                                            icon_rect.center(),
                                            theme_text_soft(),
                                            12.0,
                                        );
                                        ui.add_space(1.0);
                                        ui.label(
                                            RichText::new(format!("{count} saved"))
                                                .size(10.0)
                                                .color(theme_text_soft()),
                                        );
                                    });
                                });
                        });
                        ui.label(
                            RichText::new("Address Book")
                                .size(29.0)
                                .strong().family(semibold_family())
                                .color(theme_text()),
                        );
                        ui.label(
                            RichText::new(
                                "Devices you can reach by 9-digit ID, LAN address, or through your relay. Successful connections are added automatically.",
                            )
                            .size(12.5)
                            .color(theme_muted()),
                        );
                    });
                    ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                        if tauri_button(
                            ui,
                            "Add device",
                            ModalButtonKind::Primary,
                            true,
                            ButtonSize::Regular,
                            ButtonIcon::Plus,
                            0.0,
                        ) {
                            add_new = true;
                        }
                    });
                });
                ui.add_space(14.0);

                let entries = self.config.address_book.clone();
                let query = self.addr_search.trim().to_lowercase();
                let visible: Vec<AddressEntry> = entries
                    .iter()
                    .filter(|entry| {
                        query.is_empty()
                            || entry.label.to_lowercase().contains(&query)
                            || entry.target.to_lowercase().contains(&query)
                            || entry.host_id.to_lowercase().contains(&query)
                            || entry.notes.to_lowercase().contains(&query)
                    })
                    .cloned()
                    .collect();

                egui::Frame::new()
                    .fill(theme_panel())
                    .stroke(Stroke::new(1.0, theme_border()))
                    .corner_radius(CornerRadius::same(13))
                    .inner_margin(Margin::same(18))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        let mut search_text = self.addr_search.clone();
                        let mut clear_search = false;
                        ui.horizontal(|ui| {
                            let search_width =
                                (ui.available_width() * 0.56).clamp(220.0, 380.0);
                            egui::Frame::new()
                                .fill(theme_input_bg())
                                .stroke(Stroke::new(1.0, theme_input_border()))
                                .corner_radius(CornerRadius::same(9))
                                .inner_margin(Margin::symmetric(10, 9))
                                .show(ui, |ui| {
                                    ui.set_width((search_width - 20.0).max(160.0));
                                    ui.horizontal(|ui| {
                                        let (rect, _) = ui.allocate_exact_size(
                                            egui::vec2(16.0, 16.0),
                                            Sense::hover(),
                                        );
                                        draw_ui_icon(
                                            &ui.painter_at(rect),
                                            UiIcon::Search,
                                            rect.center(),
                                            theme_muted(),
                                            15.0,
                                        );
                                        ui.add(
                                            egui::TextEdit::singleline(&mut search_text)
                                                .frame(egui::Frame::new())
                                                .hint_text(
                                                    RichText::new(
                                                        "Search name, ID, address, or notes",
                                                    )
                                                    .size(12.0)
                                                    .color(theme_placeholder()),
                                                )
                                                .font(regular_font(12.0))
                                                .text_color(theme_text())
                                                .desired_width(
                                                    (search_width - 84.0).max(100.0),
                                                ),
                                        );
                                        if !search_text.is_empty()
                                            && tauri_button(
                                                ui,
                                                "",
                                                ModalButtonKind::Secondary,
                                                true,
                                                ButtonSize::Subtle,
                                                ButtonIcon::X,
                                                0.0,
                                            )
                                        {
                                            clear_search = true;
                                        }
                                    });
                                });
                            if clear_search {
                                search_text.clear();
                            }
                            self.addr_search = search_text.clone();
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let count_text = if query.is_empty() {
                                    format!(
                                        "{} device{}",
                                        visible.len(),
                                        if visible.len() == 1 { "" } else { "s" }
                                    )
                                } else {
                                    format!("{} of {}", visible.len(), entries.len())
                                };
                                ui.label(
                                    RichText::new(count_text).size(10.5).color(theme_muted()),
                                );
                            });
                        });
                        ui.add_space(4.0);
                        if entries.is_empty() {
                            address_empty_state(
                                ui,
                                AddressEmptyIcon::BookUser,
                                "No saved devices yet",
                                "Add one here, or connect to a device — successful connections are remembered.",
                            );
                        } else if visible.is_empty() {
                            address_empty_state(
                                ui,
                                AddressEmptyIcon::Search,
                                "No matches",
                                "Try a different name, ID, or address.",
                            );
                        } else {
                            for entry in visible {
                                let saved_password = self.has_saved_password(&entry.host_id);
                                let has_id = !entry.host_id.trim().is_empty();
                                let target_id = target_host_id(&entry.target);
                                let target_is_id =
                                    !target_id.is_empty() && target_id == entry.host_id;
                                let via_relay = entry
                                    .target
                                    .trim()
                                    .to_ascii_lowercase()
                                    .starts_with("relay:");
                                let mut location = if has_id {
                                    format!(
                                        "{}{}{}",
                                        if via_relay { "relay · " } else { "" },
                                        format_id(&entry.host_id),
                                        if target_is_id {
                                            String::new()
                                        } else {
                                            format!(" · {}", entry.target)
                                        }
                                    )
                                } else {
                                    entry.target.clone()
                                };
                                if let Some(at) = entry.last_connected {
                                    location.push_str(&format!(
                                        " · connected {}",
                                        relative_time(at)
                                    ));
                                }
                                let mut row_connect = false;
                                let mut row_edit = false;
                                let mut row_delete = false;
                                let where_to_put = ui.painter().add(egui::Shape::Noop);
                                let row_response = egui::Frame::new()
                                    .inner_margin(Margin::symmetric(12, 10))
                                    .show(ui, |ui| {
                                        ui.horizontal_top(|ui| {
                                            let (avatar, _) = ui.allocate_exact_size(
                                                egui::vec2(35.0, 35.0),
                                                Sense::hover(),
                                            );
                                            let painter = ui.painter_at(avatar);
                                            painter.rect(
                                                avatar,
                                                CornerRadius::same(9),
                                                Color32::from_rgba_unmultiplied(0, 113, 255, 26),
                                                Stroke::new(
                                                    1.0,
                                                    Color32::from_rgba_unmultiplied(0, 113, 255, 51),
                                                ),
                                                StrokeKind::Inside,
                                            );
                                            draw_monitor_icon(
                                                &painter,
                                                avatar.center(),
                                                theme_accent_text(),
                                                18.0,
                                            );
                                            ui.add_space(4.0);
                                            let info_width = (ui.available_width() - 155.0)
                                                .max(160.0);
                                            ui.allocate_ui_with_layout(
                                                egui::vec2(info_width, 0.0),
                                                Layout::top_down(Align::Min),
                                                |ui| {
                                                    ui.set_width(info_width);
                                                    ui.set_max_width(info_width);
                                                    ui.horizontal(|ui| {
                                                        let title_width = info_width
                                                            - if saved_password { 20.0 } else { 0.0 };
                                                        ui.allocate_ui_with_layout(
                                                            egui::vec2(title_width.max(40.0), 0.0),
                                                            Layout::left_to_right(Align::Center),
                                                            |ui| {
                                                                ui.set_max_width(title_width.max(40.0));
                                                                ui.add(
                                                                    egui::Label::new(
                                                                        RichText::new(&entry.label)
                                                                            .size(12.5)
                                                                            .strong()
                                                                            .family(semibold_family())
                                                                            .color(theme_text()),
                                                                    )
                                                                    .truncate(),
                                                                );
                                                            },
                                                        );
                                                        if saved_password {
                                                            let (key_rect, _) =
                                                                ui.allocate_exact_size(
                                                                    egui::vec2(12.0, 12.0),
                                                                    Sense::hover(),
                                                                );
                                                            LucideIcon::KeyRound.draw(
                                                                &ui.painter_at(key_rect),
                                                                key_rect.center(),
                                                                theme_green_text(),
                                                                12.0,
                                                            );
                                                        }
                                                    });
                                                    ui.add(
                                                        egui::Label::new(
                                                            RichText::new(location)
                                                                .size(10.5)
                                                                .monospace()
                                                                .color(theme_muted()),
                                                        )
                                                        .truncate(),
                                                    );
                                                    if !entry.notes.is_empty() {
                                                        ui.add(
                                                            egui::Label::new(
                                                                RichText::new(&entry.notes)
                                                                    .size(11.0)
                                                                    .color(theme_text_soft()),
                                                            )
                                                            .wrap(),
                                                        );
                                                    }
                                                },
                                            );
                                            ui.with_layout(
                                                Layout::right_to_left(Align::Min),
                                                |ui| {
                                                    if ui_icon_button_danger(
                                                        ui,
                                                        UiIcon::Delete,
                                                        "Remove",
                                                    ) {
                                                        row_delete = true;
                                                    }
                                                    if ui_icon_button(
                                                        ui,
                                                        UiIcon::Edit,
                                                        "Edit",
                                                    ) {
                                                        row_edit = true;
                                                    }
                                                    if tauri_button(
                                                        ui,
                                                        "Connect",
                                                        ModalButtonKind::Primary,
                                                        true,
                                                        ButtonSize::Small,
                                                        ButtonIcon::Play,
                                                        0.0,
                                                    ) {
                                                        row_connect = true;
                                                    }
                                                },
                                            );
                                        });
                                    })
                                    .response;
                                if ui.rect_contains_pointer(row_response.rect) {
                                    ui.painter().set(
                                        where_to_put,
                                        egui::Shape::Rect(egui::epaint::RectShape::new(
                                            row_response.rect,
                                            CornerRadius::same(9),
                                            theme_row_hover_bg(),
                                            Stroke::new(1.0, theme_row_hover_border()),
                                            StrokeKind::Inside,
                                        )),
                                    );
                                }
                                ui.add_space(2.0);
                                if row_edit {
                                    edit_id = Some(entry.id.clone());
                                }
                                if row_delete {
                                    delete_id = Some(entry.id.clone());
                                }
                                if row_connect {
                                    connect_entry = Some(entry);
                                }
                            }
                        }
                    });
            });
        if add_new {
            self.open_address_dialog(None);
        }
        if let Some(id) = edit_id {
            if let Some(entry) = self
                .config
                .address_book
                .iter()
                .find(|entry| entry.id == id)
                .cloned()
            {
                self.open_address_dialog(Some(&entry));
            }
        }
        if let Some(id) = delete_id {
            self.addr_delete_id = Some(id);
        }
        if let Some(entry) = connect_entry {
            let host_id = if entry.host_id.trim().is_empty() {
                None
            } else {
                Some(entry.host_id.clone())
            };
            self.open_connection(
                entry.target.clone(),
                Some(entry.label.clone()),
                host_id,
                None,
            );
        }
    }

    fn settings_page(&mut self, ui: &mut Ui) {
        if self.settings_snapshot.is_none() {
            self.settings_snapshot = Some(self.config.clone());
        }
        let dirty = self
            .settings_snapshot
            .as_ref()
            .is_some_and(|snapshot| *snapshot != self.config);
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let mut save = false;
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new("PREFERENCES")
                                .size(10.5)
                                .color(theme_accent_text())
                                .strong().family(semibold_family()),
                        );
                        ui.label(
                            RichText::new("Settings")
                                .size(29.0)
                                .strong().family(semibold_family())
                                .color(theme_text()),
                        );
                        ui.label(
                            RichText::new(
                                "Manage this device's identity, network listener, and streaming defaults.",
                            )
                            .size(12.5)
                            .color(theme_muted()),
                        );
                    });
                    ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                        if tauri_button(
                            ui,
                            "Save changes",
                            ModalButtonKind::Primary,
                            dirty,
                            ButtonSize::Regular,
                            ButtonIcon::Save,
                            0.0,
                        ) {
                            save = true;
                        }
                    });
                });
                if self.host_running {
                    ui.add_space(12.0);
                    egui::Frame::new()
                        .fill(theme_inset_bg())
                        .stroke(Stroke::new(1.0, theme_border()))
                        .corner_radius(CornerRadius::same(9))
                        .inner_margin(Margin::symmetric(11, 8))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                status_dot(ui, theme_green());
                                ui.label(
                                    RichText::new(
                                        "Remote control is running. Ports and the default display are locked until you stop hosting.",
                                    )
                                    .size(10.5)
                                    .color(theme_muted()),
                                );
                            });
                        });
                }
                ui.add_space(18.0);
                let available = ui.available_width();
                if available >= 620.0 {
                    ui.scope(|ui| {
                        ui.set_max_width((ui.available_width() - 36.0).max(320.0));
                        ui.spacing_mut().item_spacing.x = 18.0;
                        ui.columns(2, |columns| {
                            columns[0].spacing_mut().item_spacing.x = 8.0;
                            columns[1].spacing_mut().item_spacing.x = 8.0;
                            self.settings_identity(&mut columns[0]);
                            columns[0].add_space(14.0);
                            self.settings_network(&mut columns[0]);
                            self.settings_display(&mut columns[1]);
                            columns[1].add_space(14.0);
                            self.settings_saved(&mut columns[1]);
                            columns[1].add_space(14.0);
                            self.settings_about(&mut columns[1]);
                            columns[1].add_space(14.0);
                            self.settings_local_footer(&mut columns[1]);
                        });
                    });
                } else {
                    self.settings_identity(ui);
                    ui.add_space(12.0);
                    self.settings_network(ui);
                    ui.add_space(12.0);
                    self.settings_display(ui);
                    ui.add_space(12.0);
                    self.settings_saved(ui);
                    ui.add_space(12.0);
                    self.settings_about(ui);
                    ui.add_space(12.0);
                    self.settings_local_footer(ui);
                }
                if save {
                    self.save_settings();
                }
            });
    }

    fn settings_identity(&mut self, ui: &mut Ui) {
        let mut copy_id = false;
        let mut new_id = false;
        let mut new_password = false;
        settings_card(
            ui,
            SettingsIcon::Key,
            "Identity & security",
            "The credentials a viewer needs before any pixels are sent.",
            |ui| {
                settings_row(
                    ui,
                    "Device ID",
                    "A stable 9-digit address for LAN discovery and the relay.",
                    |ui| {
                        ui.horizontal(|ui| {
                            egui::Frame::new()
                                .fill(theme_inset_bg())
                                .corner_radius(CornerRadius::same(6))
                                .inner_margin(Margin::symmetric(6, 2))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new(format_id(&self.config.id))
                                            .size(11.5)
                                            .monospace()
                                            .color(theme_id_color()),
                                    );
                                });
                            if ui_icon_button(ui, UiIcon::Copy, "Copy device ID") {
                                copy_id = true;
                            }
                            if tauri_button(
                                ui,
                                "New ID",
                                ModalButtonKind::Secondary,
                                !self.host_running,
                                ButtonSize::Small,
                                ButtonIcon::Refresh,
                                0.0,
                            ) {
                                new_id = true;
                            }
                        });
                    },
                );
                settings_row(
                    ui,
                    "Password",
                    "Optional fallback. Normal connections are approved on this device.",
                    |ui| {
                        ui.horizontal(|ui| {
                            tauri_text_input_shell(
                                ui,
                                &mut self.config.password,
                                "",
                                !self.show_password,
                                150.0,
                                true,
                                Some((LucideIcon::LockKeyhole, 16.0)),
                                Some(&mut self.show_password),
                            );
                            if tauri_button(
                                ui,
                                "Generate",
                                ModalButtonKind::Secondary,
                                true,
                                ButtonSize::Small,
                                ButtonIcon::Refresh,
                                0.0,
                            ) {
                                new_password = true;
                            }
                        });
                    },
                );
                settings_switch_row(
                    ui,
                    "Allow multiple viewers",
                    "Let up to four viewers watch together. The first viewer keeps input; additional viewers join view-only.",
                    &mut self.config.allow_multiple_viewers,
                );
                settings_callout(
                    ui,
                    SettingsIcon::Shield,
                    "Encrypted session channel",
                    "Host approval uses ephemeral X25519 + HKDF key agreement. The optional password fallback uses PBKDF2-HMAC-SHA256. Records use AES-256-GCM.",
                );
            },
        );
        if copy_id {
            ui.ctx().copy_text(format_id(&self.config.id));
            self.toast("ID copied", false);
        }
        if new_id {
            self.settings_confirm = Some(SettingsConfirm::NewId);
        }
        if new_password {
            self.settings_confirm = Some(SettingsConfirm::NewPassword);
        }
    }

    fn settings_network(&mut self, ui: &mut Ui) {
        let mut open_relay = false;
        let running = self.host_running;
        let relay_configured = !self.config.relay_url.trim().is_empty();
        let relay_url = self.config.relay_url.trim().to_string();
        let relay_status = if self.relay_checking {
            "checking…".to_string()
        } else if running {
            if self.host_relay {
                "connected".to_string()
            } else {
                "offline".to_string()
            }
        } else if relay_configured && self.config.relay_secret.trim().len() < 16 {
            "secret missing".to_string()
        } else if let Some(error) = self.relay_check_error.as_ref() {
            format!("unreachable — {error}")
        } else if let Some(ok) = self.relay_check_ok.as_ref() {
            ok.clone()
        } else {
            "not checked".to_string()
        };
        let relay_ok =
            self.host_relay || (self.relay_check_error.is_none() && self.relay_check_ok.is_some());
        settings_card(
            ui,
            SettingsIcon::Network,
            "Network",
            "Where this device listens and how remote viewers find it.",
            |ui| {
                settings_row(
                    ui,
                    "Host port",
                    "TCP port for encrypted screen and input streams.",
                    |ui| {
                        tauri_number_input(ui, &mut self.config.host_port, 1024..=65535, !running);
                    },
                );
                settings_row(
                    ui,
                    "Discovery port",
                    "UDP port for 9-digit ID announcements on the LAN.",
                    |ui| {
                        tauri_number_input(
                            ui,
                            &mut self.config.discovery_port,
                            1024..=65535,
                            !running,
                        );
                    },
                );
                settings_row(
                    ui,
                    "Relay server",
                    if relay_configured {
                        relay_url.as_str()
                    } else {
                        "Optional. Lets your 9-digit ID work over the internet without a port forward. Leave unset for LAN-only."
                    },
                    |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(if relay_configured {
                                    if self.host_relay {
                                        "Connected"
                                    } else {
                                        "Offline"
                                    }
                                } else {
                                    "Not set"
                                })
                                .size(10.5)
                                .strong()
                                .family(semibold_family())
                                .color(if self.host_relay {
                                    theme_green()
                                } else {
                                    theme_muted()
                                }),
                            );
                            if tauri_button(
                                ui,
                                if relay_configured {
                                    "Change…"
                                } else {
                                    "Set up relay"
                                },
                                ModalButtonKind::Primary,
                                true,
                                ButtonSize::Small,
                                ButtonIcon::None,
                                0.0,
                            ) {
                                open_relay = true;
                            }
                        });
                    },
                );
                ui.label(
                    RichText::new(format!("Relay status: {relay_status}"))
                        .size(10.0)
                        .color(if relay_ok {
                            theme_green()
                        } else {
                            theme_muted()
                        }),
                );
                ui.add_space(8.0);
                settings_callout(
                    ui,
                    SettingsIcon::Network,
                    "Relay forwarding",
                    "The relay forwards encrypted bytes only. Paste the secret that your relay deployment generated for RELAY_SECRET; the relay listens on port 8790 by default (put a TLS proxy in front for wss://).",
                );
            },
        );
        if open_relay {
            self.open_relay_dialog();
        }
    }

    fn settings_display(&mut self, ui: &mut Ui) {
        let running = self.host_running;
        settings_card(
            ui,
            SettingsIcon::Sliders,
            "Display & streaming",
            "Defaults for outgoing captures and new viewer sessions.",
            |ui| {
                settings_row(
                    ui,
                    "Default display",
                    "The display shown when a viewer connects. Viewers can switch displays from the viewer toolbar.",
                    |ui| {
                        let current = self
                            .monitors
                            .iter()
                            .find(|monitor| monitor.index == self.config.monitor_index)
                            .or_else(|| self.monitors.first());
                        let current_text = current
                            .map(monitor_label)
                            .unwrap_or_else(|| "Primary display".to_string());
                        ui.add_enabled_ui(!running, |ui| {
                            tauri_combobox(
                                ui,
                                "settings-monitor",
                                &current_text,
                                200.0,
                                |ui| {
                                    if self.monitors.is_empty() {
                                        ui.selectable_value(
                                            &mut self.config.monitor_index,
                                            0,
                                            "Primary display",
                                        );
                                    }
                                    for monitor in &self.monitors {
                                        ui.selectable_value(
                                            &mut self.config.monitor_index,
                                            monitor.index,
                                            monitor_label(monitor),
                                        );
                                    }
                                },
                            );
                        });
                    },
                );
                settings_row(
                    ui,
                    "Starting quality",
                    "Quality preset used for new viewer sessions.",
                    |ui| {
                        let selected = match self.config.viewer_preset.as_str() {
                            "speed" => "Speed",
                            "quality" => "Quality",
                            _ => "Balanced",
                        };
                        tauri_combobox(ui, "settings-quality", selected, 180.0, |ui| {
                            for (value, label) in [
                                ("speed", "Speed"),
                                ("balanced", "Balanced"),
                                ("quality", "Quality"),
                            ] {
                                ui.selectable_value(
                                    &mut self.config.viewer_preset,
                                    value.to_string(),
                                    label,
                                );
                            }
                        });
                    },
                );
                settings_callout(
                    ui,
                    SettingsIcon::Sliders,
                    "Streaming defaults",
                    "Hosts capture the selected display and stream JPEG frames. The default display is only the starting display — viewers can switch monitors, including All displays, from the viewer toolbar.",
                );
            },
        );
    }

    fn settings_saved(&mut self, ui: &mut Ui) {
        let saved = self.saved_devices.clone();
        let mut forget: Option<String> = None;
        settings_card(
            ui,
            SettingsIcon::Key,
            "Saved machines",
            "Remote passwords saved on this machine, encrypted at rest.",
            |ui| {
                if saved.is_empty() {
                    ui.add_space(6.0);
                    ui.allocate_ui_with_layout(
                        egui::vec2(ui.available_width(), 0.0),
                        Layout::top_down(Align::Center),
                        |ui| {
                            let (rect, _) = ui.allocate_exact_size(
                                egui::vec2(22.0, 22.0),
                                Sense::hover(),
                            );
                            draw_settings_icon(
                                &ui.painter_at(rect),
                                SettingsIcon::Key,
                                rect.center(),
                                theme_muted_2(),
                                22.0,
                            );
                            ui.add_space(3.0);
                            ui.label(
                                RichText::new("No saved passwords")
                                    .size(12.0)
                                    .strong().family(semibold_family())
                                    .color(theme_text_soft()),
                            );
                            ui.add_space(2.0);
                            ui.allocate_ui_with_layout(
                                egui::vec2(280.0_f32.min(ui.available_width()), 0.0),
                                Layout::top_down(Align::Center),
                                |ui| {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(
                                                "Enable Remember password when connecting. Only the ciphertext is stored on disk.",
                                            )
                                            .size(10.5)
                                            .color(theme_muted()),
                                        )
                                        .wrap(),
                                    );
                                },
                            );
                        },
                    );
                    ui.add_space(6.0);
                } else {
                    for device in &saved {
                        egui::Frame::new()
                            .fill(theme_inset_bg())
                            .stroke(Stroke::new(1.0, theme_border()))
                            .corner_radius(CornerRadius::same(9))
                            .inner_margin(Margin::symmetric(10, 8))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    let (icon_rect, _) = ui.allocate_exact_size(
                                        egui::vec2(33.0, 33.0),
                                        Sense::hover(),
                                    );
                                    let painter = ui.painter_at(icon_rect);
                                    painter.rect(
                                        icon_rect,
                                        CornerRadius::same(8),
                                        Color32::from_rgba_unmultiplied(50, 190, 166, 20),
                                        Stroke::new(
                                            1.0,
                                            Color32::from_rgba_unmultiplied(50, 190, 166, 46),
                                        ),
                                        StrokeKind::Inside,
                                    );
                                    draw_settings_icon(
                                        &painter,
                                        SettingsIcon::Key,
                                        icon_rect.center(),
                                        theme_green_text(),
                                        17.0,
                                    );
                                    ui.add_space(2.0);
                                    let text_width = (ui.available_width() - 82.0).max(100.0);
                                    ui.allocate_ui_with_layout(
                                        egui::vec2(text_width, 0.0),
                                        Layout::top_down(Align::Min),
                                        |ui| {
                                            ui.set_width(text_width);
                                            ui.set_max_width(text_width);
                                            let name = if device.label.trim().is_empty() {
                                                "Saved machine"
                                            } else {
                                                device.label.as_str()
                                            };
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(name)
                                                        .size(11.5)
                                                        .strong()
                                                        .family(semibold_family())
                                                        .color(theme_text()),
                                                )
                                                .truncate(),
                                            );
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(format!(
                                                        "{} · {}",
                                                        format_id(&device.host_id),
                                                        device.target
                                                    ))
                                                    .size(10.0)
                                                    .monospace()
                                                    .color(theme_muted()),
                                                )
                                                .truncate(),
                                            );
                                        },
                                    );
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if tauri_button(
                                            ui,
                                            "Forget",
                                            ModalButtonKind::Danger,
                                            true,
                                            ButtonSize::Small,
                                            ButtonIcon::Trash,
                                            0.0,
                                        ) {
                                            forget = Some(device.host_id.clone());
                                        }
                                    });
                                });
                            });
                        ui.add_space(6.0);
                    }
                }
                ui.horizontal(|ui| {
                    let (rect, _) =
                        ui.allocate_exact_size(egui::vec2(14.0, 14.0), Sense::hover());
                    LucideIcon::LockKeyhole.draw(
                        &ui.painter_at(rect),
                        rect.center(),
                        theme_muted_2(),
                        14.0,
                    );
                    ui.add(
                        egui::Label::new(
                            RichText::new(
                                "Saved passwords are encrypted for this user on this machine. They are not synced or uploaded. Forgetting one removes it immediately.",
                            )
                            .size(10.0)
                            .color(theme_muted()),
                        )
                        .wrap(),
                    );
                });
            },
        );
        if let Some(host_id) = forget {
            self.forget_saved_password(&host_id);
        }
    }

    fn settings_about(&mut self, ui: &mut Ui) {
        let mut copy_version = false;
        let platform = {
            let raw = std::env::consts::OS;
            let mut chars = raw.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
                None => raw.to_string(),
            }
        };
        settings_card(
            ui,
            SettingsIcon::Info,
            "About rDesk",
            "Version and connection details.",
            |ui| {
                let width = ((ui.available_width() - 8.0) / 2.0).max(90.0);
                ui.horizontal(|ui| {
                    about_fact(
                        ui,
                        "Version",
                        &format!("v{}", rdesk_core::APP_VERSION),
                        width,
                    );
                    ui.add_space(8.0);
                    about_fact(ui, "Platform", &platform, width);
                });
                ui.add_space(10.0);
                egui::Frame::new()
                    .fill(theme_amber_bg())
                    .stroke(Stroke::new(1.0, theme_amber()))
                    .corner_radius(CornerRadius::same(9))
                    .inner_margin(Margin::same(11))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new("LAN and self-hosted relay")
                                .size(11.0)
                                .strong().family(semibold_family())
                                .color(theme_amber_text()),
                        );
                        ui.add(
                            egui::Label::new(
                                RichText::new(
                                    "Use your local network or a relay you run yourself. There is no hosted service, NAT traversal/hole punching, or audio.",
                                )
                                .size(10.0)
                                .color(theme_text_soft()),
                            )
                            .wrap(),
                        );
                    });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("No account").size(10.0).color(theme_muted()));
                    ui.label(
                        RichText::new("· No telemetry")
                            .size(10.0)
                            .color(theme_muted()),
                    );
                    ui.label(
                        RichText::new("· Self-hosted relay")
                            .size(10.0)
                            .color(theme_muted()),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if tauri_button(
                            ui,
                            "Copy version",
                            ModalButtonKind::Text,
                            true,
                            ButtonSize::Regular,
                            ButtonIcon::Copy,
                            0.0,
                        ) {
                            copy_version = true;
                        }
                    });
                });
            },
        );
        if copy_version {
            ui.ctx()
                .copy_text(format!("rDesk v{}", rdesk_core::APP_VERSION));
            self.toast_success("Version copied");
        }
    }

    fn settings_local_footer(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Settings are stored locally on this machine.")
                    .size(10.0)
                    .color(theme_muted()),
            );
        });
    }

    fn save_settings(&mut self) {
        self.config = self.config.clone().validate();
        if let Some(handle) = self.host_handle.as_ref() {
            handle.set_password(self.config.password.clone());
            handle.set_master_password(if self.config.master_password.is_empty() {
                None
            } else {
                Some(self.config.master_password.clone())
            });
            handle.set_allow_multiple(self.config.allow_multiple_viewers);
        }
        self.save_config();
        self.settings_snapshot = Some(self.config.clone());
        self.toast_success("Settings saved");
    }

    fn session_tabs_bar(&mut self, ui: &mut Ui) {
        let mut select: Option<TabId> = None;
        let mut close: Option<TabId> = None;
        let mut menu: Option<(TabId, HostMenuAction)> = None;
        let mut new_session = false;
        let ctx = ui.ctx().clone();
        let width = ui.available_width();
        let (bar_rect, _) = ui.allocate_exact_size(egui::vec2(width, 42.0), Sense::hover());
        let painter = ui.painter_at(bar_rect);
        painter.rect_filled(bar_rect, CornerRadius::ZERO, theme_tab_bg());
        painter.line_segment(
            [
                egui::pos2(bar_rect.left(), bar_rect.bottom() - 0.5),
                egui::pos2(bar_rect.right(), bar_rect.bottom() - 0.5),
            ],
            Stroke::new(1.0, Color32::from_rgba_unmultiplied(15, 23, 42, 31)),
        );
        let content_rect = egui::Rect::from_min_max(
            egui::pos2(bar_rect.left() + 10.0, bar_rect.top() + 8.0),
            egui::pos2(bar_rect.right() - 10.0, bar_rect.bottom() - 1.0),
        );
        let mut content_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(content_rect)
                .layout(Layout::left_to_right(Align::Center)),
        );
        content_ui.set_clip_rect(content_rect);
        content_ui.spacing_mut().item_spacing = egui::vec2(2.0, 0.0);
        egui::ScrollArea::horizontal()
            .id_salt("session-tabs-scroll")
            .auto_shrink([false, false])
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .show(&mut content_ui, |ui| {
                ui.spacing_mut().item_spacing = egui::vec2(2.0, 0.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(2.0, 0.0);
                    for session in &self.sessions {
                        let title = session
                            .hello
                            .as_ref()
                            .map(|hello| hello.hostname.clone())
                            .filter(|name| !name.trim().is_empty())
                            .unwrap_or_else(|| session.target.clone());
                        let title = if session.reconnecting {
                            format!("{title} · reconnecting")
                        } else {
                            title
                        };
                        let host_id = session
                            .hello
                            .as_ref()
                            .map(|hello| hello.host_id.clone())
                            .unwrap_or_default();
                        let tab_id = TabId::Session(session.id);
                        let active = self.active_tab == Some(tab_id);
                        let saved_password = self.has_saved_password(&host_id);
                        let action = session_tab_widget(
                            ui,
                            tab_id,
                            &title,
                            active,
                            &host_id,
                            saved_password,
                        );
                        if action.close {
                            close = Some(tab_id);
                        } else if action.select {
                            select = Some(tab_id);
                        } else if let Some(menu_action) = action.menu {
                            menu = Some((tab_id, menu_action));
                        }
                    }
                    for pending in &self.pending_sessions {
                        let title = if pending.hostname.trim().is_empty() {
                            pending.target.clone()
                        } else {
                            pending.hostname.clone()
                        };
                        let tab_id = TabId::Pending(pending.id);
                        let active = self.active_tab == Some(tab_id);
                        let saved_password = self.has_saved_password(&pending.host_id);
                        let action = session_tab_widget(
                            ui,
                            tab_id,
                            &title,
                            active,
                            &pending.host_id,
                            saved_password,
                        );
                        if action.close {
                            close = Some(tab_id);
                        } else if action.select {
                            select = Some(tab_id);
                        } else if let Some(menu_action) = action.menu {
                            menu = Some((tab_id, menu_action));
                        }
                    }
                    if session_tab_plus(ui) {
                        new_session = true;
                    }
                });
            });
        if let Some(tab_id) = close {
            match tab_id {
                TabId::Session(id) => self.close_session(id),
                TabId::Pending(id) => self.close_pending(id),
            }
        } else if let Some((tab_id, action)) = menu {
            self.handle_tab_menu(&ctx, tab_id, action);
        } else if let Some(tab_id) = select {
            self.active_tab = Some(tab_id);
        }
        if new_session {
            self.active_tab = None;
            self.page = Page::Home;
        }
    }

    fn handle_tab_menu(&mut self, ctx: &egui::Context, tab_id: TabId, action: HostMenuAction) {
        let (target, host_id, label, password) = match tab_id {
            TabId::Session(id) => {
                let Some(session) = self.sessions.iter().find(|session| session.id == id) else {
                    return;
                };
                let host_id = session
                    .hello
                    .as_ref()
                    .map(|hello| hello.host_id.clone())
                    .filter(|value| !value.trim().is_empty())
                    .unwrap_or_else(|| session.target.clone());
                let label = session
                    .hello
                    .as_ref()
                    .map(|hello| hello.hostname.clone())
                    .filter(|value| !value.trim().is_empty())
                    .unwrap_or_else(|| session.target.clone());
                (
                    session.target.clone(),
                    host_id,
                    label,
                    session.password.clone(),
                )
            }
            TabId::Pending(id) => {
                let Some(pending) = self
                    .pending_sessions
                    .iter()
                    .find(|pending| pending.id == id)
                else {
                    return;
                };
                let label = if pending.hostname.trim().is_empty() {
                    pending.target.clone()
                } else {
                    pending.hostname.clone()
                };
                let host_id = if pending.host_id.trim().is_empty() {
                    target_host_id(&pending.target)
                } else {
                    pending.host_id.clone()
                };
                let password = if pending.connect_password.is_empty() {
                    pending.password.clone()
                } else {
                    pending.connect_password.clone()
                };
                (pending.target.clone(), host_id, label, password)
            }
        };
        self.handle_host_menu(ctx, action, target, host_id, label, password);
    }

    fn draw_pending_page(&mut self, ui: &mut Ui, id: u64) {
        let Some(index) = self
            .pending_sessions
            .iter()
            .position(|pending| pending.id == id)
        else {
            return;
        };
        let preset = self.config.viewer_preset.clone();
        let mut action = PendingAction::None;
        {
            let pending = &mut self.pending_sessions[index];
            egui::Frame::new()
                .fill(theme_bg())
                .inner_margin(Margin::symmetric(32, 42))
                .show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.vertical_centered(|ui| {
                                egui::Frame::new()
                                    .fill(theme_panel())
                                    .stroke(Stroke::new(1.0, theme_border()))
                                    .corner_radius(CornerRadius::same(16))
                                    .inner_margin(Margin::symmetric(28, 26))
                                    .shadow(egui::epaint::Shadow {
                                        offset: [0, 12],
                                        blur: 30,
                                        spread: 0,
                                        color: Color32::from_rgba_unmultiplied(15, 23, 42, 31),
                                    })
                                    .show(ui, |ui| {
                                        let card_width = 700.0_f32.min(ui.available_width());
                                        ui.set_width(card_width);
                                        ui.with_layout(Layout::top_down(Align::Min), |ui| {
                                        ui.set_width(card_width);
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = 12.0;
                                            let (icon_rect, _) = ui.allocate_exact_size(
                                                egui::vec2(40.0, 40.0),
                                                Sense::hover(),
                                            );
                                            let icon_painter = ui.painter_at(icon_rect);
                                            icon_painter.rect(
                                                icon_rect,
                                                CornerRadius::same(11),
                                                theme_accent_soft(),
                                                Stroke::new(
                                                    1.0,
                                                    Color32::from_rgba_unmultiplied(0, 113, 255, 51),
                                                ),
                                                StrokeKind::Inside,
                                            );
                                            LucideIcon::Monitor.draw(
                                                &icon_painter,
                                                icon_rect.center(),
                                                theme_accent_text(),
                                                20.0,
                                            );
                                            ui.vertical(|ui| {
                                                ui.add_space(1.0);
                                                ui.label(
                                                    RichText::new("CONNECTING")
                                                        .size(10.5)
                                                        .color(theme_accent_text())
                                                        .strong()
                                                        .family(semibold_family()),
                                                );
                                                let title = if pending.hostname.trim().is_empty() {
                                                    pending.target.clone()
                                                } else {
                                                    pending.hostname.clone()
                                                };
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(title)
                                                            .size(18.0)
                                                            .strong()
                                                            .family(semibold_family())
                                                            .color(theme_text()),
                                                    )
                                                    .truncate(),
                                                );
                                            });
                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    let (close_rect, close_response) = ui
                                                        .allocate_exact_size(
                                                            egui::vec2(31.0, 31.0),
                                                            Sense::click(),
                                                        );
                                                    let close_hovered = close_response.hovered();
                                                    let close_painter = ui.painter_at(close_rect);
                                                    if close_hovered {
                                                        close_painter.rect(
                                                            close_rect,
                                                            CornerRadius::same(7),
                                                            theme_hover_bg(),
                                                            Stroke::new(
                                                                1.0,
                                                                theme_row_hover_border(),
                                                            ),
                                                            StrokeKind::Inside,
                                                        );
                                                    }
                                                    LucideIcon::X.draw(
                                                        &close_painter,
                                                        close_rect.center(),
                                                        if close_hovered {
                                                            theme_text()
                                                        } else {
                                                            theme_muted()
                                                        },
                                                        18.0,
                                                    );
                                                    if close_response
                                                        .on_hover_text("Close")
                                                        .on_hover_cursor(
                                                            egui::CursorIcon::PointingHand,
                                                        )
                                                        .clicked()
                                                    {
                                                        action = PendingAction::Close;
                                                    }
                                                },
                                            );
                                        });
                                        ui.add_space(14.0);
                                        egui::Frame::new()
                                            .fill(Color32::from_rgba_unmultiplied(15, 23, 42, 5))
                                            .stroke(Stroke::new(
                                                1.0,
                                                Color32::from_rgba_unmultiplied(15, 23, 42, 31),
                                            ))
                                            .corner_radius(CornerRadius::same(11))
                                            .inner_margin(Margin::same(16))
                                            .show(ui, |ui| {
                                                ui.set_width(ui.available_width());
                                                egui::Grid::new("pending-facts")
                                                    .num_columns(2)
                                                    .spacing([18.0, 8.0])
                                                    .show(ui, |ui| {
                                                        ui.label(
                                                            RichText::new("DEVICE")
                                                                .size(9.5)
                                                                .color(theme_muted()),
                                                        );
                                                        ui.label(
                                                            RichText::new(
                                                                if pending.hostname.trim().is_empty() {
                                                                    "Resolving…".to_string()
                                                                } else {
                                                                    pending.hostname.clone()
                                                                },
                                                            )
                                                            .size(13.0)
                                                            .color(theme_text()),
                                                        );
                                                        ui.end_row();
                                                        ui.label(
                                                            RichText::new("DEVICE ID")
                                                                .size(9.5)
                                                                .color(theme_muted()),
                                                        );
                                                        ui.label(
                                                            RichText::new(
                                                                if pending.host_id.trim().is_empty() {
                                                                    "—".to_string()
                                                                } else {
                                                                    format_id(&pending.host_id)
                                                                },
                                                            )
                                                            .size(13.0)
                                                            .monospace()
                                                            .color(theme_text()),
                                                        );
                                                        ui.end_row();
                                                        ui.label(
                                                            RichText::new("TARGET")
                                                                .size(9.5)
                                                                .color(theme_muted()),
                                                        );
                                                        ui.label(
                                                            RichText::new(&pending.target)
                                                                .size(13.0)
                                                                .color(theme_text()),
                                                        );
                                                        ui.end_row();
                                                        ui.label(
                                                            RichText::new("ADDRESS")
                                                                .size(9.5)
                                                                .color(theme_muted()),
                                                        );
                                                        ui.label(
                                                            RichText::new(
                                                                if pending.address.trim().is_empty() {
                                                                    "Resolving…".to_string()
                                                                } else {
                                                                    pending.address.clone()
                                                                },
                                                            )
                                                            .size(13.0)
                                                            .color(theme_text()),
                                                        );
                                                        ui.end_row();
                                                        ui.label(
                                                            RichText::new("QUALITY")
                                                                .size(9.5)
                                                                .color(theme_muted()),
                                                        );
                                                        ui.label(
                                                            RichText::new(preset.clone())
                                                                .size(13.0)
                                                                .color(theme_text()),
                                                        );
                                                        ui.end_row();
                                                        ui.label(
                                                            RichText::new("STATUS")
                                                                .size(9.5)
                                                                .color(theme_muted()),
                                                        );
                                                        let approval_pending = pending.phase
                                                            == PendingPhase::Connecting
                                                            && pending.approval_code.is_some();
                                                        let status = match pending.phase {
                                                            PendingPhase::Contacting => {
                                                                "Contacting device…"
                                                            }
                                                            PendingPhase::Password => {
                                                                "Device reached — enter the password"
                                                            }
                                                            PendingPhase::Connecting
                                                                if approval_pending =>
                                                            {
                                                                "Waiting for the target to accept…"
                                                            }
                                                            PendingPhase::Connecting => {
                                                                "Authenticating…"
                                                            }
                                                            PendingPhase::Error => {
                                                                "Connection failed"
                                                            }
                                                        };
                                                        ui.label(
                                                            RichText::new(status)
                                                                .size(13.0)
                                                                .color(theme_text()),
                                                        );
                                                        ui.end_row();
                                                    });
                                            });
                                        if pending.phase == PendingPhase::Error {
                                            if let Some(error) = pending.error.as_ref() {
                                                ui.add_space(6.0);
                                                ui.label(RichText::new(error).size(11.0).color(theme_red()));
                                            }
                                        }
                                        if pending.phase == PendingPhase::Contacting {
                                            ui.add_space(8.0);
                                            ui.horizontal(|ui| {
                                                let (spinner_rect, _) = ui.allocate_exact_size(
                                                    egui::vec2(16.0, 16.0),
                                                    Sense::hover(),
                                                );
                                                let time = ui.input(|input| input.time);
                                                draw_viewer_spinner(
                                                    &ui.painter_at(spinner_rect),
                                                    spinner_rect.center(),
                                                    6.2,
                                                    theme_accent_text(),
                                                    time,
                                                    1.9,
                                                );
                                                ui.label(
                                                    RichText::new(format!(
                                                        "Contacting {}…",
                                                        pending.target
                                                    ))
                                                    .size(11.5)
                                                    .color(theme_muted()),
                                                );
                                            });
                                        }
                                        let approval_pending = pending.phase == PendingPhase::Connecting
                                            && pending.approval_code.is_some();
                                        if approval_pending {
                                            ui.add_space(8.0);
                                            if let Some(code) = pending.approval_code.as_ref() {
                                                ui.label(
                                                    RichText::new(format!(
                                                        "Waiting for the target to accept — compare code {} with the host, or use the device password below.",
                                                        format_code(code)
                                                    ))
                                                    .size(11.0)
                                                    .color(theme_amber_text()),
                                                );
                                            }
                                        }
                                        let can_enter_password = matches!(
                                            pending.phase,
                                            PendingPhase::Password | PendingPhase::Error
                                        ) || approval_pending;
                                        if can_enter_password {
                                            ui.add_space(12.0);
                                            ui.label(
                                                RichText::new("Device password")
                                                    .size(10.5)
                                                    .family(medium_family())
                                                    .color(theme_muted()),
                                            );
                                            let password_response = tauri_text_input_shell(
                                                ui,
                                                &mut pending.password,
                                                "Enter the device password to connect directly",
                                                !pending.show_password,
                                                f32::INFINITY,
                                                false,
                                                Some((LucideIcon::LockKeyhole, 17.0)),
                                                Some(&mut pending.show_password),
                                            );
                                            if password_response.lost_focus()
                                                && ui.input(|input| {
                                                    input.key_pressed(egui::Key::Enter)
                                                })
                                                && !approval_pending
                                            {
                                                action = if pending.password.trim().is_empty() {
                                                    PendingAction::AskApproval
                                                } else {
                                                    PendingAction::ConnectPassword
                                                };
                                            }
                                            ui.add_space(4.0);
                                            ui.label(
                                                RichText::new(
                                                    "With the host password the host accepts straight away — no approval prompt on the target.",
                                                )
                                                .size(10.0)
                                                .color(theme_muted_2()),
                                            );
                                            ui.add_space(12.0);
                                            ui.horizontal(|ui| {
                                                ui.vertical(|ui| {
                                                    ui.label(
                                                        RichText::new("Remember password")
                                                            .size(11.5)
                                                            .family(medium_family())
                                                            .color(theme_text_soft()),
                                                    );
                                                    ui.label(
                                                        RichText::new(
                                                            "Save it after connecting, encrypted at rest on this machine",
                                                        )
                                                        .size(10.0)
                                                        .color(theme_muted_2()),
                                                    );
                                                });
                                                ui.with_layout(
                                                    Layout::right_to_left(Align::Center),
                                                    |ui| {
                                                        toggle_switch(ui, &mut pending.remember);
                                                    },
                                                );
                                            });
                                        }
                                        ui.add_space(10.0);
                                        ui.horizontal(|ui| {
                                            if pending.phase == PendingPhase::Error
                                                && pending.address.trim().is_empty()
                                            {
                                                if tauri_button(
                                                    ui,
                                                    "Try again",
                                                    ModalButtonKind::Primary,
                                                    true,
                                                    ButtonSize::Regular,
                                                    ButtonIcon::None,
                                                    0.0,
                                                ) {
                                                    action = PendingAction::RetryContact;
                                                }
                                            } else if can_enter_password && !approval_pending {
                                                let password_ready =
                                                    !pending.password.trim().is_empty();
                                                if tauri_button(
                                                    ui,
                                                    "Connect with password",
                                                    ModalButtonKind::Primary,
                                                    password_ready,
                                                    ButtonSize::Regular,
                                                    ButtonIcon::Key,
                                                    0.0,
                                                ) {
                                                    action = PendingAction::ConnectPassword;
                                                }
                                                if tauri_button(
                                                    ui,
                                                    "Ask target to accept",
                                                    ModalButtonKind::Secondary,
                                                    true,
                                                    ButtonSize::Regular,
                                                    ButtonIcon::None,
                                                    0.0,
                                                ) {
                                                    action = PendingAction::AskApproval;
                                                }
                                            } else if approval_pending {
                                                let password_ready =
                                                    !pending.password.trim().is_empty();
                                                if tauri_button(
                                                    ui,
                                                    "Use password",
                                                    ModalButtonKind::Primary,
                                                    password_ready,
                                                    ButtonSize::Regular,
                                                    ButtonIcon::Key,
                                                    0.0,
                                                ) {
                                                    action = PendingAction::UsePassword;
                                                }
                                            }
                                            if pending.phase == PendingPhase::Connecting
                                                && !approval_pending
                                            {
                                                ui.horizontal(|ui| {
                                                    let (spinner_rect, _) = ui.allocate_exact_size(
                                                        egui::vec2(16.0, 16.0),
                                                        Sense::hover(),
                                                    );
                                                    let time = ui.input(|input| input.time);
                                                    draw_viewer_spinner(
                                                        &ui.painter_at(spinner_rect),
                                                        spinner_rect.center(),
                                                        6.2,
                                                        theme_accent_text(),
                                                        time,
                                                        1.9,
                                                    );
                                                    ui.label(
                                                        RichText::new("Connecting…")
                                                            .size(11.5)
                                                            .color(theme_muted()),
                                                    );
                                                });
                                            }
                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    if tauri_button(
                                                        ui,
                                                        "Cancel",
                                                        ModalButtonKind::Text,
                                                        true,
                                                        ButtonSize::Regular,
                                                        ButtonIcon::ArrowRight,
                                                        0.0,
                                                    ) {
                                                        action = PendingAction::Close;
                                                    }
                                                },
                                            );
                                        });
                                        });
                                    });
                            });
                        });
                });
        }
        match action {
            PendingAction::None => {}
            PendingAction::Close => self.close_pending(id),
            PendingAction::RetryContact => self.contact_pending(id),
            PendingAction::ConnectPassword => self.start_pending_connect(id, true, false),
            PendingAction::AskApproval => self.start_pending_connect(id, false, false),
            PendingAction::UsePassword => self.send_pending_password_proof(id),
        }
    }

    fn central_area(&mut self, ui: &mut Ui, ctx: &egui::Context, show_tabs: bool) {
        if show_tabs && (!self.sessions.is_empty() || !self.pending_sessions.is_empty()) {
            let spacing = ui.spacing().item_spacing;
            ui.spacing_mut().item_spacing.y = 0.0;
            self.session_tabs_bar(ui);
            ui.spacing_mut().item_spacing = spacing;
        }
        if self.active_tab.is_some() && !self.active_tab_exists() {
            self.select_fallback_tab();
        }
        if let Some(TabId::Session(active_id)) = self.active_tab {
            for session in &mut self.sessions {
                if session.id != active_id {
                    session.menu_open = false;
                }
            }
        }
        match self.active_tab {
            Some(TabId::Session(id)) => {
                if let Some(index) = self.sessions.iter().position(|session| session.id == id) {
                    let action = draw_viewer_session(
                        ui,
                        ctx,
                        &mut self.sessions[index],
                        &mut self.viewer_view_only,
                    );
                    match action {
                        ViewerAction::Close => self.close_session(id),
                        ViewerAction::ViewOnlyToggled => self.sync_view_only_change(),
                        ViewerAction::None => {}
                    }
                } else {
                    self.select_fallback_tab();
                }
            }
            Some(TabId::Pending(id)) => self.draw_pending_page(ui, id),
            None => {
                egui::Frame::new()
                    .fill(theme_bg())
                    .inner_margin(Margin {
                        left: 32,
                        right: 32,
                        top: 28,
                        bottom: 22,
                    })
                    .show(ui, |ui| match self.page {
                        Page::Home => self.home_page(ui),
                        Page::Address => self.address_page(ui),
                        Page::Settings => self.settings_page(ui),
                    });
            }
        }
    }

    fn approval_modal(&mut self, ctx: &egui::Context) {
        let Some(index) = self.approvals.len().checked_sub(1) else {
            return;
        };
        let approval = &self.approvals[index];
        let name = approval.name.clone();
        let peer = approval.peer.clone();
        let code = format_code(&approval.code);
        let mut decision = None;
        let response = rdesk_modal(ctx, "approval", 470.0, |ui| {
            let title = format!("Accept connection from {name}?");
            let copy = format!(
                "A viewer at {peer} wants to control this device. Compare the verification code {code} with the code shown on the viewer. Accept only if you expect this connection."
            );
            if modal_header(
                ui,
                ModalTone::Accent,
                ModalIcon::UserCheck,
                &title,
                &copy,
                true,
            ) {
                decision = Some(false);
            }
            ui.add_space(14.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if modal_button(ui, "Accept", ModalButtonKind::Primary, true) {
                    decision = Some(true);
                }
                if modal_button(ui, "Deny", ModalButtonKind::Secondary, true) {
                    decision = Some(false);
                }
            });
        });
        if response.should_close() && decision.is_none() {
            decision = Some(false);
        }
        if let Some(accept) = decision {
            let approval = self.approvals.remove(index);
            let _ = approval.decision.send(accept);
        }
    }

    fn toasts(&mut self, ctx: &egui::Context) {
        let now = Instant::now();
        self.toasts
            .retain(|toast| now.duration_since(toast.at) < Duration::from_millis(4800));
        if self.toasts.is_empty() {
            return;
        }
        let screen_width = ctx.content_rect().width();
        let stack_max = 390.0_f32.min((screen_width - 40.0).max(220.0));
        let text_max = (stack_max - 73.0).max(90.0);
        let toasts = self.toasts.clone();
        let mut dismissed: Vec<u64> = Vec::new();
        egui::Area::new(egui::Id::unique("rdesk-toasts"))
            .order(egui::Order::Tooltip)
            .anchor(Align2::RIGHT_BOTTOM, [-20.0, -20.0])
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing = egui::vec2(0.0, 8.0);
                let stack_width = toasts
                    .iter()
                    .map(|toast| {
                        let galley = ui.painter().layout(
                            toast.text.clone(),
                            egui::FontId::proportional(11.5),
                            theme_text_soft(),
                            text_max,
                        );
                        (73.0 + galley.size().x).min(stack_max)
                    })
                    .fold(0.0_f32, f32::max)
                    .max(120.0);
                for toast in &toasts {
                    let galley = ui.painter().layout(
                        toast.text.clone(),
                        egui::FontId::proportional(11.5),
                        theme_text_soft(),
                        text_max,
                    );
                    let card_height = galley.size().y.max(18.0) + 22.0;
                    let (rect, _) = ui
                        .allocate_exact_size(egui::vec2(stack_width, card_height), Sense::hover());
                    let painter = ui.painter_at(rect);
                    let shadow = egui::epaint::Shadow {
                        offset: [0, 12],
                        blur: 34,
                        spread: 0,
                        color: Color32::from_rgba_unmultiplied(0, 0, 0, 102),
                    };
                    painter.add(shadow.as_shape(rect, CornerRadius::same(10)));
                    painter.rect(
                        rect,
                        CornerRadius::same(10),
                        theme_toast_bg(),
                        Stroke::new(1.0, theme_modal_border()),
                        StrokeKind::Inside,
                    );
                    let icon_center = egui::pos2(rect.left() + 12.0 + 9.0, rect.top() + 11.0 + 9.0);
                    draw_toast_icon(&painter, toast.kind, icon_center);
                    let text_x = rect.left() + 12.0 + 18.0 + 9.0;
                    painter.galley(
                        egui::pos2(text_x, rect.top() + 11.0),
                        galley,
                        theme_text_soft(),
                    );
                    let close_rect = egui::Rect::from_center_size(
                        egui::pos2(rect.right() - 12.0 - 8.0, rect.top() + 11.0 + 8.0),
                        egui::vec2(22.0, 22.0),
                    );
                    let close_response = ui.interact(
                        close_rect,
                        ui.make_persistent_id(("toast-close", toast.id)),
                        Sense::click(),
                    );
                    let close_hovered = close_response.hovered();
                    if close_hovered {
                        painter.rect_filled(close_rect, CornerRadius::same(5), theme_hover_bg());
                    }
                    draw_viewer_icon(
                        &painter,
                        ViewerIcon::Close,
                        close_rect.center(),
                        if close_hovered {
                            theme_text()
                        } else {
                            theme_muted()
                        },
                        15.0,
                    );
                    let response = close_response
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text("Dismiss notification");
                    if response.clicked() {
                        dismissed.push(toast.id);
                    }
                }
            });
        if !dismissed.is_empty() {
            self.toasts.retain(|toast| !dismissed.contains(&toast.id));
        }
    }
}

impl eframe::App for RdeskApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 0.0]
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if self.maximize_after_frames > 0 {
            self.maximize_after_frames -= 1;
            if self.maximize_after_frames == 0 {
                ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(true));
            } else {
                ctx.request_repaint();
            }
        }
        self.process_host_events();
        self.process_pending_events();
        self.process_session_events();
        self.process_reconnects();
        self.process_background_events();
        self.handle_hidden_hotkeys(&ctx);
        self.handle_viewer_hotkeys(&ctx);
        self.sync_fullscreen(&ctx);
        if self.remote_update_enabled
            && self.page == Page::Home
            && self.home_tab == HomeTab::Relay
            && self.config.relay().is_some()
            && !self.relay_loading
            && self
                .relay_last_refresh
                .is_none_or(|at| at.elapsed() >= Duration::from_secs(10))
        {
            self.refresh_relay_devices();
        }
        self.decode_pending_frames(&ctx);
        self.update_viewer_title(&ctx);
        if self.active_tab.is_some() && !self.active_tab_exists() {
            self.select_fallback_tab();
        }

        let hide_chrome = self.chrome_hidden();
        if !hide_chrome {
            egui::Panel::left("rdesk-sidebar")
                .exact_size(234.0)
                .resizable(false)
                .frame(
                    egui::Frame::new()
                        .fill(theme_sidebar())
                        .inner_margin(Margin::symmetric(15, 15)),
                )
                .show(ui, |ui| self.sidebar(ui));
        }
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(theme_bg())
                    .inner_margin(Margin::same(0)),
            )
            .show(ui, |ui| self.central_area(ui, &ctx, !hide_chrome));
        self.sync_fullscreen(&ctx);
        self.approval_modal(&ctx);
        self.master_password_modal(&ctx);
        self.host_confirm_modal(&ctx);
        self.relay_setup_modal(&ctx);
        self.settings_confirm_modal(&ctx);
        self.address_dialog_modal(&ctx);
        self.address_delete_modal(&ctx);
        self.toasts(&ctx);
        self.connection_indicator(&ctx);
        if self.host_handle.is_some()
            || !self.sessions.is_empty()
            || !self.pending_sessions.is_empty()
        {
            ctx.request_repaint_after(Duration::from_millis(16));
        } else if self.remote_update_enabled
            || self.relay_loading
            || !self.updating_hosts.is_empty()
            || self.bulk_update.is_some()
            || !self.toasts.is_empty()
        {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
    }
}

fn release_session_input(session: &mut ViewerSession) {
    if let Some(handle) = session.handle.as_ref() {
        for (code, (_, key, mods)) in session.pressed_keys.drain() {
            handle.send(ClientMsg::Key {
                code,
                key,
                down: false,
                mods,
                repeat: false,
            });
        }
        for button in session.pressed_buttons.drain() {
            handle.send(ClientMsg::Button {
                button,
                down: false,
                x: 0.5,
                y: 0.5,
            });
        }
    }
}

fn session_tab_widget(
    ui: &mut Ui,
    tab_id: TabId,
    title: &str,
    active: bool,
    host_id: &str,
    saved_password: bool,
) -> TabAction {
    let shown = if title.chars().count() > 30 {
        format!("{}…", title.chars().take(29).collect::<String>())
    } else {
        title.to_string()
    };
    let font = regular_font(12.0);
    let galley = ui
        .painter()
        .layout_no_wrap(shown.clone(), font.clone(), theme_text());
    let width = (61.0 + galley.size().x).clamp(90.0, 250.0);
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, 33.0), Sense::click());
    let close_rect = egui::Rect::from_center_size(
        egui::pos2(rect.right() - 14.0, rect.center().y),
        egui::vec2(20.0, 20.0),
    );
    let close_response = ui.interact(
        close_rect,
        ui.make_persistent_id(("session-tab-close", tab_id)),
        Sense::click(),
    );
    let painter = ui.painter_at(rect);
    let radius = CornerRadius {
        nw: 8,
        ne: 8,
        sw: 0,
        se: 0,
    };
    let fill = if active {
        theme_bg()
    } else if response.hovered() {
        theme_surface_hover()
    } else {
        Color32::TRANSPARENT
    };
    let stroke = if active {
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(15, 23, 42, 31))
    } else {
        Stroke::NONE
    };
    painter.rect(rect, radius, fill, stroke, StrokeKind::Inside);
    if active {
        painter.line_segment(
            [
                egui::pos2(rect.left() + 1.0, rect.bottom() - 0.5),
                egui::pos2(rect.right() - 1.0, rect.bottom() - 0.5),
            ],
            Stroke::new(1.0, theme_bg()),
        );
    }
    let icon_center = egui::pos2(rect.left() + 18.0, rect.center().y);
    let icon_color = if active {
        theme_accent_text()
    } else if response.hovered() {
        theme_text_soft()
    } else {
        theme_muted()
    };
    draw_monitor_icon(&painter, icon_center, icon_color, 14.0);
    let text_color = if active {
        theme_text()
    } else if response.hovered() {
        theme_text_soft()
    } else {
        theme_muted()
    };
    let text_pos = egui::pos2(rect.left() + 31.0, rect.center().y - galley.size().y / 2.0);
    painter.galley(text_pos, galley, text_color);
    if close_response.hovered() {
        painter.rect_filled(
            close_rect,
            CornerRadius::same(5),
            Color32::from_rgba_unmultiplied(15, 23, 42, 23),
        );
    }
    LucideIcon::X.draw(
        &painter,
        close_rect.center(),
        if close_response.hovered() {
            theme_text()
        } else {
            theme_muted_2()
        },
        13.0,
    );
    let close = close_response.clicked() || response.middle_clicked();
    let select = response.clicked() && !close_response.clicked() && !response.middle_clicked();
    let mut menu = None;
    response.context_menu(|ui| {
        menu = host_context_menu(ui, host_id, saved_password);
    });
    TabAction {
        select,
        close,
        menu,
    }
}

fn session_tab_plus(ui: &mut Ui) -> bool {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(30.0, 30.0), Sense::click());
    let hovered = response.hovered();
    let painter = ui.painter_at(rect);
    if hovered {
        painter.rect(
            rect,
            CornerRadius::same(7),
            theme_hover_bg(),
            Stroke::new(1.0, theme_row_hover_border()),
            StrokeKind::Inside,
        );
    }
    let center = rect.center();
    let color = if hovered {
        theme_text()
    } else {
        theme_muted_2()
    };
    LucideIcon::Plus.draw(&painter, center, color, 16.0);
    response.on_hover_text("New session").clicked()
}

fn context_menu_item(
    ui: &mut Ui,
    label: &str,
    icon: LucideIcon,
    danger: bool,
    enabled: bool,
) -> bool {
    let width = 188.0;
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(width, 32.0),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let hovered = enabled && response.hovered();
    let painter = ui.painter_at(rect);
    if hovered {
        let fill = if danger {
            Color32::from_rgba_unmultiplied(192, 48, 66, 33)
        } else {
            Color32::from_rgba_unmultiplied(15, 23, 42, 18)
        };
        painter.rect_filled(rect, CornerRadius::same(7), fill);
    }
    let text_color = if !enabled {
        theme_muted_2()
    } else if danger {
        theme_red_text()
    } else if hovered {
        theme_text()
    } else {
        theme_text_soft()
    };
    let icon_color = if !enabled {
        theme_muted_2()
    } else if danger {
        theme_red()
    } else {
        theme_muted()
    };
    let icon_center = egui::pos2(rect.left() + 9.0 + 7.0, rect.center().y);
    icon.draw(&painter, icon_center, icon_color, 14.0);
    painter.text(
        egui::pos2(rect.left() + 9.0 + 14.0 + 9.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        regular_font(11.0),
        text_color,
    );
    if enabled {
        response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
    } else {
        false
    }
}

fn host_context_menu(ui: &mut Ui, host_id: &str, saved_password: bool) -> Option<HostMenuAction> {
    let mut action = None;
    if context_menu_item(ui, "Open CLI", LucideIcon::Terminal, false, true) {
        action = Some(HostMenuAction::OpenCli);
        ui.close();
    }
    if context_menu_item(ui, "Open files", LucideIcon::FolderOpen, false, true) {
        action = Some(HostMenuAction::OpenFiles);
        ui.close();
    }
    if context_menu_item(
        ui,
        "Copy device ID",
        LucideIcon::Copy,
        false,
        !host_id.trim().is_empty(),
    ) {
        action = Some(HostMenuAction::CopyId);
        ui.close();
    }
    if context_menu_item(ui, "Update host now", LucideIcon::RefreshCw, false, true) {
        action = Some(HostMenuAction::UpdateHost);
        ui.close();
    }
    if context_menu_item(
        ui,
        "Install Windows updates",
        LucideIcon::RefreshCw,
        true,
        true,
    ) {
        action = Some(HostMenuAction::WindowsUpdate);
        ui.close();
    }
    if context_menu_item(
        ui,
        "Forget saved password",
        LucideIcon::Trash2,
        true,
        saved_password && !host_id.trim().is_empty(),
    ) {
        action = Some(HostMenuAction::ForgetPassword);
        ui.close();
    }
    if context_menu_item(ui, "Restart machine", LucideIcon::RotateCcw, true, true) {
        action = Some(HostMenuAction::RestartMachine);
        ui.close();
    }
    action
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ViewerIcon {
    Sliders,
    ChevronUp,
    Fullscreen,
    Shrink,
    Maximize,
    Minimize,
    Close,
    EyeOff,
    Keyboard,
    MousePointer,
}

fn draw_viewer_icon(
    painter: &egui::Painter,
    icon: ViewerIcon,
    center: egui::Pos2,
    color: Color32,
    size: f32,
) {
    let lucide = match icon {
        ViewerIcon::Sliders => LucideIcon::SlidersHorizontal,
        ViewerIcon::ChevronUp => LucideIcon::ChevronUp,
        ViewerIcon::Fullscreen | ViewerIcon::Maximize => LucideIcon::Maximize,
        ViewerIcon::Shrink | ViewerIcon::Minimize => LucideIcon::Minimize,
        ViewerIcon::Close => LucideIcon::X,
        ViewerIcon::EyeOff => LucideIcon::EyeOff,
        ViewerIcon::Keyboard => LucideIcon::Keyboard,
        ViewerIcon::MousePointer => LucideIcon::MousePointer,
    };
    lucide.draw(painter, center, color, size);
}
fn draw_viewer_spinner(
    painter: &egui::Painter,
    center: egui::Pos2,
    radius: f32,
    color: Color32,
    time: f64,
    width: f32,
) {
    let start = (time * 1.6) % std::f64::consts::TAU;
    let sweep = std::f64::consts::TAU * 0.75;
    let points: Vec<egui::Pos2> = (0..=26)
        .map(|step| {
            let angle = start + sweep * (step as f64 / 26.0);
            center + egui::vec2(angle.cos() as f32, angle.sin() as f32) * radius
        })
        .collect();
    painter.add(egui::Shape::line(points, Stroke::new(width, color)));
}

fn draw_connection_indicator(ui: &mut Ui, peer: Option<&str>) {
    ui.ctx().request_repaint_after(Duration::from_millis(80));
    let rect = ui.max_rect();
    let painter = ui.painter().clone();
    painter.rect(
        rect,
        CornerRadius::same(14),
        Color32::from_rgba_unmultiplied(18, 22, 29, 240),
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(69, 212, 131, 97)),
        StrokeKind::Inside,
    );
    let logo_rect = egui::Rect::from_min_size(
        egui::pos2(rect.left() + 14.0, rect.center().y - 15.0),
        egui::vec2(30.0, 30.0),
    );
    draw_logo_mark(&painter, logo_rect, Color32::from_rgb(18, 124, 255));
    let time = ui.input(|input| input.time);
    let phase = ((time * std::f64::consts::TAU / 1.8).sin() as f32 * 0.5 + 0.5).clamp(0.0, 1.0);
    let dot_center = egui::pos2(logo_rect.right() - 4.0, logo_rect.bottom() - 4.0);
    painter.circle_stroke(
        dot_center,
        6.5 + phase * 1.5,
        Stroke::new(
            2.0,
            Color32::from_rgba_unmultiplied(69, 212, 131, (12.0 + 26.0 * (1.0 - phase)) as u8),
        ),
    );
    painter.circle_filled(dot_center, 5.0, Color32::from_rgb(18, 22, 29));
    painter.circle_filled(dot_center, 3.0, Color32::from_rgb(69, 212, 131));

    let title_galley = painter.layout_no_wrap(
        "Remote control active".to_string(),
        egui::FontId::proportional(13.0),
        Color32::from_rgb(241, 243, 248),
    );
    let subtitle = match peer {
        Some(name) => format!("{name} · Full control"),
        None => "A remote viewer is connected with full control".to_string(),
    };
    let subtitle_color = Color32::from_rgb(169, 180, 196);
    let title_x = logo_rect.right() + 11.0;
    let title_y = rect.center().y - (title_galley.size().y + 3.0 + 13.0) / 2.0;
    painter.galley(
        egui::pos2(title_x, title_y),
        title_galley.clone(),
        Color32::from_rgb(241, 243, 248),
    );
    let brand_galley = painter.layout_no_wrap(
        "rDesk".to_string(),
        egui::FontId::proportional(9.0),
        Color32::from_rgb(198, 207, 219),
    );
    let brand_width = brand_galley.size().x + 12.0;
    let brand_rect = egui::Rect::from_min_size(
        egui::pos2(rect.right() - 14.0 - brand_width, rect.top() + 12.0),
        egui::vec2(brand_width, 16.0),
    );
    painter.rect(
        brand_rect,
        CornerRadius::same(8),
        Color32::from_rgba_unmultiplied(255, 255, 255, 15),
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 31)),
        StrokeKind::Inside,
    );
    painter.galley(
        egui::pos2(
            brand_rect.center().x - brand_galley.size().x / 2.0,
            brand_rect.center().y - brand_galley.size().y / 2.0,
        ),
        brand_galley,
        Color32::from_rgb(198, 207, 219),
    );
    let max_width = (brand_rect.left() - 10.0 - title_x).max(60.0);
    let subtitle_galley = ellipsize(
        &painter,
        &subtitle,
        egui::FontId::proportional(10.5),
        subtitle_color,
        max_width,
    );
    painter.galley(
        egui::pos2(title_x, title_y + title_galley.size().y + 3.0),
        subtitle_galley,
        subtitle_color,
    );
}

fn draw_logo_mark(painter: &egui::Painter, rect: egui::Rect, fill: Color32) {
    let size = rect.width();
    painter.rect_filled(
        rect,
        CornerRadius::same((size * 0.25).round().clamp(2.0, 24.0) as u8),
        fill,
    );
    let white = Color32::WHITE;
    let monitor = egui::Rect::from_min_size(
        egui::pos2(rect.left() + size * 0.22, rect.top() + size * 0.26),
        egui::vec2(size * 0.56, size * 0.4),
    );
    painter.rect_stroke(
        monitor,
        CornerRadius::same((size * 0.06).round().clamp(1.0, 6.0) as u8),
        Stroke::new((size * 0.052).max(1.4), white),
        StrokeKind::Inside,
    );
    let stem_x = rect.center().x;
    let stem_bottom = rect.top() + size * 0.78;
    let stand_stroke = Stroke::new((size * 0.052).max(1.4), white);
    painter.line_segment(
        [
            egui::pos2(stem_x, monitor.bottom()),
            egui::pos2(stem_x, stem_bottom),
        ],
        stand_stroke,
    );
    painter.line_segment(
        [
            egui::pos2(stem_x - size * 0.16, stem_bottom),
            egui::pos2(stem_x + size * 0.16, stem_bottom),
        ],
        stand_stroke,
    );
    let dot_center = egui::pos2(rect.center().x, rect.top() + size * 0.46);
    painter.circle_filled(dot_center, size * 0.081, white);
    painter.circle_filled(dot_center, size * 0.034, fill);
}

fn paint_viewer_stage_background(painter: &egui::Painter, rect: egui::Rect, view_only: bool) {
    let (center, edge) = if view_only {
        (Color32::from_rgb(39, 27, 10), Color32::from_rgb(11, 8, 4))
    } else {
        (Color32::from_rgb(24, 27, 38), Color32::from_rgb(7, 8, 11))
    };
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(rect.center(), center);
    let corners = [
        rect.left_top(),
        rect.right_top(),
        rect.right_bottom(),
        rect.left_bottom(),
    ];
    for corner in corners {
        mesh.colored_vertex(corner, edge);
    }
    for index in 0..4u32 {
        mesh.add_triangle(0, index + 1, (index + 1) % 4 + 1);
    }
    painter.add(egui::Shape::mesh(mesh));
    let dot_alpha = if view_only { 3 } else { 4 };
    let dot = Color32::from_rgba_unmultiplied(255, 255, 255, dot_alpha);
    let mut y = rect.top() + 11.0;
    while y < rect.bottom() {
        let mut x = rect.left() + 11.0;
        while x < rect.right() {
            painter.circle_filled(egui::pos2(x, y), 0.7, dot);
            x += 22.0;
        }
        y += 22.0;
    }
}

fn format_resolution(width: u32, height: u32) -> String {
    if width > 0 && height > 0 {
        format!("{width} × {height}")
    } else {
        "—".to_string()
    }
}

fn format_rate(kbps: f32) -> String {
    if !kbps.is_finite() || kbps <= 0.0 {
        return "0 Mbps".to_string();
    }
    let mbps = kbps / 1000.0;
    if mbps < 1.0 {
        format!("{} Kbps", kbps.round())
    } else if mbps >= 10.0 {
        format!("{} Mbps", mbps.round() as i64)
    } else {
        let rounded = (mbps * 10.0).round() / 10.0;
        format!("{rounded:.1} Mbps")
    }
}

fn format_app_version(version: &str) -> String {
    let trimmed = version.trim();
    if let Some(rest) = trimmed.strip_prefix("1.0.") {
        if !rest.is_empty() && rest.chars().all(|ch| ch.is_ascii_digit()) {
            return format!("build {rest}");
        }
    }
    format!("v{trimmed}")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VersionHealth {
    Current,
    Warning,
    Danger,
}

fn version_health(version: &str, current: &str) -> VersionHealth {
    if version.trim().is_empty() || current.trim().is_empty() || !is_older_version(version, current)
    {
        return VersionHealth::Current;
    }
    let remote = parse_version(version);
    let local = parse_version(current);
    if remote.is_empty() || local.is_empty() {
        return VersionHealth::Current;
    }
    if remote.first().copied().unwrap_or(0) < local.first().copied().unwrap_or(0)
        || remote.get(1).copied().unwrap_or(0) < local.get(1).copied().unwrap_or(0)
    {
        VersionHealth::Danger
    } else {
        VersionHealth::Warning
    }
}

#[allow(clippy::too_many_arguments)]
fn viewer_overlay_card(
    ui: &mut Ui,
    stage_rect: egui::Rect,
    session_id: u64,
    title: &str,
    body: &str,
    detail: &str,
    detail_color: Color32,
    button_label: &str,
    spinner: bool,
    error: bool,
) -> bool {
    let time = ui.input(|input| input.time);
    let painter = ui.painter_at(stage_rect);
    painter.rect_filled(
        stage_rect,
        0.0,
        Color32::from_rgba_unmultiplied(6, 7, 10, 184),
    );

    let title_font = egui::FontId::proportional(18.0);
    let body_font = egui::FontId::proportional(11.5);
    let detail_font = egui::FontId::proportional(9.5);
    let button_font = egui::FontId::proportional(11.5);
    let body_galley = painter.layout(
        body.to_string(),
        body_font,
        Color32::from_rgb(141, 146, 159),
        320.0,
    );
    let detail_galley = painter.layout_no_wrap(
        detail.to_string(),
        detail_font,
        Color32::from_rgb(141, 146, 159),
    );
    let button_galley = painter.layout_no_wrap(
        button_label.to_string(),
        button_font,
        Color32::from_rgb(230, 234, 241),
    );
    let title_height = 22.0;
    let body_height = body_galley.size().y;
    let detail_height = 24.0;
    let button_height = 32.0;
    let content_height = 50.0
        + 14.0
        + title_height
        + 7.0
        + body_height
        + 15.0
        + detail_height
        + 18.0
        + button_height;
    let card_width = (stage_rect.width() - 40.0).clamp(280.0, 410.0);
    let card_height = (content_height + 56.0).min(stage_rect.height() - 20.0);
    let card_rect =
        egui::Rect::from_center_size(stage_rect.center(), egui::vec2(card_width, card_height));
    for (offset, alpha) in [(10.0, 26u8), (5.0, 38u8), (1.0, 56u8)] {
        painter.rect_filled(
            card_rect
                .translate(egui::vec2(0.0, offset * 0.6))
                .expand(offset),
            CornerRadius::same(22),
            Color32::from_rgba_unmultiplied(0, 0, 0, alpha),
        );
    }
    painter.rect(
        card_rect,
        CornerRadius::same(16),
        Color32::from_rgb(28, 30, 38),
        Stroke::new(1.0, Color32::from_rgb(52, 54, 65)),
        StrokeKind::Inside,
    );

    let icon_rect = egui::Rect::from_center_size(
        egui::pos2(card_rect.center().x, card_rect.top() + 28.0 + 25.0),
        egui::vec2(50.0, 50.0),
    );
    painter.rect(
        icon_rect,
        CornerRadius::same(13),
        Color32::from_rgba_unmultiplied(0, 113, 255, 28),
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(0, 113, 255, 56)),
        StrokeKind::Inside,
    );
    if spinner {
        draw_viewer_spinner(
            &painter,
            icon_rect.center(),
            10.5,
            Color32::from_rgb(111, 168, 255),
            time,
            2.4,
        );
    } else if error {
        draw_viewer_icon(
            &painter,
            ViewerIcon::Close,
            icon_rect.center(),
            Color32::from_rgb(255, 143, 154),
            22.0,
        );
    } else {
        draw_viewer_icon(
            &painter,
            ViewerIcon::Fullscreen,
            icon_rect.center(),
            Color32::from_rgb(111, 168, 255),
            22.0,
        );
    }

    let mut cursor_y = card_rect.top() + 28.0 + 50.0 + 14.0;
    let title_galley = painter.layout_no_wrap(
        title.to_string(),
        title_font,
        Color32::from_rgb(241, 243, 248),
    );
    painter.galley(
        egui::pos2(
            card_rect.center().x - title_galley.size().x / 2.0,
            cursor_y + (title_height - title_galley.size().y) / 2.0,
        ),
        title_galley,
        Color32::from_rgb(241, 243, 248),
    );
    cursor_y += title_height + 7.0;
    painter.galley(
        egui::pos2(card_rect.center().x - body_galley.size().x / 2.0, cursor_y),
        body_galley.clone(),
        Color32::from_rgb(141, 146, 159),
    );
    cursor_y += body_height + 15.0;

    let detail_width = 10.0 + 7.0 + 7.0 + detail_galley.size().x + 10.0;
    let detail_rect = egui::Rect::from_center_size(
        egui::pos2(card_rect.center().x, cursor_y + detail_height / 2.0),
        egui::vec2(detail_width, detail_height),
    );
    painter.rect(
        detail_rect,
        CornerRadius::same(12),
        Color32::TRANSPARENT,
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 22)),
        StrokeKind::Inside,
    );
    painter.circle_filled(
        egui::pos2(detail_rect.left() + 10.0 + 3.5, detail_rect.center().y),
        3.5,
        detail_color,
    );
    painter.galley(
        egui::pos2(
            detail_rect.left() + 10.0 + 7.0 + 7.0,
            detail_rect.center().y - detail_galley.size().y / 2.0,
        ),
        detail_galley,
        Color32::from_rgb(141, 146, 159),
    );
    cursor_y += detail_height + 18.0;

    let button_width = (button_galley.size().x + 30.0).max(78.0);
    let button_rect = egui::Rect::from_center_size(
        egui::pos2(card_rect.center().x, cursor_y + button_height / 2.0),
        egui::vec2(button_width, button_height),
    );
    let response = ui.interact(
        button_rect,
        ui.make_persistent_id(("viewer-overlay-button", session_id)),
        Sense::click(),
    );
    let hovered = response.hovered();
    painter.rect(
        button_rect,
        CornerRadius::same(9),
        if hovered {
            Color32::from_rgba_unmultiplied(255, 255, 255, 36)
        } else {
            Color32::from_rgba_unmultiplied(255, 255, 255, 20)
        },
        Stroke::new(
            1.0,
            if hovered {
                Color32::from_rgba_unmultiplied(255, 255, 255, 61)
            } else {
                Color32::from_rgba_unmultiplied(255, 255, 255, 41)
            },
        ),
        StrokeKind::Inside,
    );
    painter.galley(
        egui::pos2(
            button_rect.center().x - button_galley.size().x / 2.0,
            button_rect.center().y - button_galley.size().y / 2.0,
        ),
        button_galley,
        Color32::from_rgb(230, 234, 241),
    );
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    response.clicked()
}

fn paint_viewer_text(
    painter: &egui::Painter,
    x: f32,
    center_y: f32,
    text: &str,
    size: f32,
    color: Color32,
) -> (f32, f32) {
    let galley = painter.layout_no_wrap(text.to_string(), egui::FontId::proportional(size), color);
    let width = galley.size().x;
    let height = galley.size().y;
    painter.galley(egui::pos2(x, center_y - height / 2.0), galley, color);
    (width, height)
}

fn paint_viewer_dot(painter: &egui::Painter, x: f32, center_y: f32, color: Color32) -> f32 {
    let (width, _) = paint_viewer_text(painter, x, center_y, "·", 9.5, color);
    width
}

#[allow(clippy::too_many_arguments)]
fn viewer_chrome_button(
    ui: &mut Ui,
    painter: &egui::Painter,
    right: f32,
    center_y: f32,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    icon: ViewerIcon,
    label: &str,
    active: bool,
    view_only: bool,
    tooltip: &str,
    chevron: bool,
) -> (egui::Response, egui::Rect) {
    let text_galley = painter.layout_no_wrap(
        label.to_string(),
        egui::FontId::proportional(9.5),
        Color32::WHITE,
    );
    let text_w = text_galley.size().x;
    let width = 7.0 + 13.0 + 5.0 + text_w + if chevron { 4.0 + 10.0 } else { 0.0 } + 7.0;
    let rect = egui::Rect::from_min_size(
        egui::pos2(right - width, center_y - 11.0),
        egui::vec2(width, 22.0),
    );
    let response = ui
        .interact(rect, ui.make_persistent_id(id_salt), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let hot = active || response.hovered();
    let (fill, border, text_color, icon_color) = if view_only {
        (
            if hot {
                Color32::from_rgba_unmultiplied(255, 185, 75, 56)
            } else {
                Color32::from_rgba_unmultiplied(255, 185, 75, 31)
            },
            if hot {
                Color32::from_rgba_unmultiplied(255, 196, 92, 179)
            } else {
                Color32::from_rgba_unmultiplied(255, 185, 75, 107)
            },
            if hot {
                Color32::from_rgb(255, 242, 214)
            } else {
                Color32::from_rgb(255, 224, 168)
            },
            Color32::from_rgb(255, 197, 107),
        )
    } else {
        (
            if hot {
                Color32::from_rgba_unmultiplied(255, 255, 255, 31)
            } else {
                Color32::from_rgba_unmultiplied(255, 255, 255, 15)
            },
            if hot {
                Color32::from_rgba_unmultiplied(90, 164, 255, 128)
            } else {
                Color32::from_rgba_unmultiplied(255, 255, 255, 36)
            },
            if hot {
                Color32::WHITE
            } else {
                Color32::from_rgb(215, 221, 232)
            },
            Color32::from_rgb(138, 184, 248),
        )
    };
    painter.rect(
        rect,
        CornerRadius::same(6),
        fill,
        Stroke::new(1.0, border),
        StrokeKind::Inside,
    );
    draw_viewer_icon(
        painter,
        icon,
        egui::pos2(rect.left() + 7.0 + 6.5, center_y),
        icon_color,
        13.0,
    );
    let text_x = rect.left() + 7.0 + 13.0 + 5.0;
    painter.galley(
        egui::pos2(text_x, center_y - text_galley.size().y / 2.0),
        text_galley,
        text_color,
    );
    if chevron {
        draw_viewer_icon(
            painter,
            ViewerIcon::ChevronUp,
            egui::pos2(text_x + text_w + 4.0 + 5.0, center_y - 0.5),
            icon_color,
            10.0,
        );
    }
    (response.on_hover_text(tooltip), rect)
}

fn viewer_menu_separator(ui: &mut Ui, view_only: bool) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(240.0, 9.0), Sense::hover());
    ui.painter().line_segment(
        [
            egui::pos2(rect.left() + 2.0, rect.center().y),
            egui::pos2(rect.right() - 2.0, rect.center().y),
        ],
        Stroke::new(
            1.0,
            if view_only {
                Color32::from_rgba_unmultiplied(255, 185, 75, 36)
            } else {
                Color32::from_rgba_unmultiplied(255, 255, 255, 26)
            },
        ),
    );
}

fn viewer_menu_item(
    ui: &mut Ui,
    icon: ViewerIcon,
    label: &str,
    view_only: bool,
    danger: bool,
) -> bool {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(240.0, 32.0), Sense::click());
    let hovered = response.hovered();
    let painter = ui.painter_at(rect);
    if hovered {
        painter.rect_filled(
            rect,
            CornerRadius::same(7),
            if view_only {
                Color32::from_rgba_unmultiplied(255, 185, 75, 36)
            } else {
                Color32::from_rgba_unmultiplied(255, 255, 255, 26)
            },
        );
    }
    let color = if danger {
        Color32::from_rgb(255, 143, 154)
    } else if view_only {
        if hovered {
            Color32::from_rgb(255, 242, 214)
        } else {
            Color32::from_rgb(255, 230, 184)
        }
    } else if hovered {
        Color32::WHITE
    } else {
        Color32::from_rgb(230, 234, 241)
    };
    let icon_color = if danger {
        color
    } else {
        Color32::from_rgb(138, 184, 248)
    };
    draw_viewer_icon(
        &painter,
        icon,
        egui::pos2(rect.left() + 9.0 + 7.0, rect.center().y),
        icon_color,
        14.0,
    );
    painter.text(
        egui::pos2(rect.left() + 9.0 + 14.0 + 9.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        egui::FontId::proportional(11.0),
        color,
    );
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    response.clicked()
}

fn viewer_select_visuals(view_only: bool) -> egui::Visuals {
    let mut visuals = egui::Visuals::dark();
    let fill = Color32::from_rgb(16, 18, 24);
    let border = Color32::from_rgba_unmultiplied(255, 255, 255, 46);
    visuals.window_fill = if view_only {
        Color32::from_rgb(36, 24, 5)
    } else {
        Color32::from_rgb(25, 27, 34)
    };
    visuals.panel_fill = visuals.window_fill;
    visuals.window_stroke = Stroke::new(
        1.0,
        if view_only {
            Color32::from_rgba_unmultiplied(255, 185, 75, 107)
        } else {
            Color32::from_rgba_unmultiplied(255, 255, 255, 41)
        },
    );
    visuals.extreme_bg_color = fill;
    visuals.widgets.inactive.bg_fill = fill;
    visuals.widgets.inactive.weak_bg_fill = fill;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, border);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, Color32::from_rgb(241, 243, 248));
    visuals.widgets.hovered.bg_fill = Color32::from_rgb(24, 28, 37);
    visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(24, 28, 37);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, Color32::from_rgb(90, 164, 255));
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, Color32::WHITE);
    visuals.widgets.open.bg_fill = fill;
    visuals.widgets.open.weak_bg_fill = fill;
    visuals.widgets.open.bg_stroke = Stroke::new(1.0, Color32::from_rgb(90, 164, 255));
    visuals.widgets.open.fg_stroke = Stroke::new(1.0, Color32::WHITE);
    visuals.selection.bg_fill = Color32::from_rgba_unmultiplied(90, 164, 255, 64);
    visuals.selection.stroke = Stroke::new(1.0, Color32::WHITE);
    visuals
}

fn viewer_select_row(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug + Clone + Send + Sync + 'static,
    label: &str,
    options: &[String],
    selected: usize,
    view_only: bool,
) -> Option<usize> {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(240.0, 34.0), Sense::hover());
    let painter = ui.painter_at(rect);
    let label_text = label.to_uppercase();
    let label_galley = painter.layout_no_wrap(
        label_text,
        egui::FontId::proportional(9.5),
        Color32::from_rgb(181, 191, 206),
    );
    let label_w = label_galley.size().x;
    painter.galley(
        egui::pos2(
            rect.left() + 9.0,
            rect.center().y - label_galley.size().y / 2.0,
        ),
        label_galley,
        Color32::from_rgb(181, 191, 206),
    );
    let select_rect = egui::Rect::from_min_max(
        egui::pos2(rect.left() + 9.0 + label_w + 12.0, rect.top() + 4.0),
        egui::pos2(rect.right() - 9.0, rect.bottom() - 4.0),
    );
    let mut chosen = selected;
    let mut changed = false;
    let visuals = viewer_select_visuals(view_only);
    let popup_visuals = visuals.clone();
    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(select_rect)
            .layout(Layout::left_to_right(Align::Center)),
        |ui| {
            ui.style_mut().visuals = visuals;
            ui.spacing_mut().interact_size.y = 26.0;
            let label_now = options.get(chosen).cloned().unwrap_or_default();
            egui::ComboBox::from_id_salt(id_salt)
                .selected_text(
                    RichText::new(label_now)
                        .size(10.0)
                        .color(Color32::from_rgb(241, 243, 248)),
                )
                .width(select_rect.width())
                .popup_style(egui::style::StyleModifier::new(move |style| {
                    style.visuals = popup_visuals.clone();
                }))
                .show_ui(ui, |ui| {
                    for (index, option) in options.iter().enumerate() {
                        let selected_now = index == chosen;
                        if ui
                            .selectable_label(
                                selected_now,
                                RichText::new(option.clone())
                                    .size(10.0)
                                    .color(Color32::from_rgb(241, 243, 248)),
                            )
                            .clicked()
                        {
                            chosen = index;
                            changed = true;
                        }
                    }
                });
        },
    );
    changed.then_some(chosen)
}

fn viewer_toggle_switch(
    ui: &mut Ui,
    rect: egui::Rect,
    checked: bool,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
) -> bool {
    let response = ui
        .interact(rect, ui.make_persistent_id(id_salt), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let painter = ui.painter_at(rect);
    let fill = if checked {
        Color32::from_rgb(24, 131, 246)
    } else {
        Color32::from_rgb(45, 50, 62)
    };
    let border = if checked {
        Color32::from_rgb(56, 141, 255)
    } else {
        Color32::from_rgba_unmultiplied(255, 255, 255, 46)
    };
    painter.rect(
        rect,
        CornerRadius::same(11),
        fill,
        Stroke::new(1.0, border),
        StrokeKind::Inside,
    );
    let knob_x = if checked {
        rect.right() - 11.0
    } else {
        rect.left() + 11.0
    };
    painter.circle_filled(egui::pos2(knob_x, rect.center().y), 8.0, Color32::WHITE);
    response.clicked()
}

fn draw_viewer_controls_menu(
    ctx: &egui::Context,
    session: &mut ViewerSession,
    view_only: &mut bool,
    controls_rect: egui::Rect,
) -> ViewerAction {
    if !session.menu_open {
        return ViewerAction::None;
    }
    let old_view_only = *view_only;
    let session_id = session.id;
    let initial_view_only = *view_only;
    let auto_preset = session.auto_preset;
    let initial_quality = match session.quality_choice {
        None => 0usize,
        Some(ViewerPreset::Speed) => 1,
        Some(ViewerPreset::Balanced) => 2,
        Some(ViewerPreset::Quality) => 3,
    };
    let displays = session.displays.clone();
    let selected_display_index = session
        .selected_display
        .and_then(|selected| {
            displays
                .iter()
                .position(|display| display.index == selected)
        })
        .unwrap_or(0);
    let quality_options = vec![
        format!("Adaptive — {}", auto_preset.label()),
        format!("Speed · {} fps", ViewerPreset::Speed.fps()),
        format!("Balanced · {} fps", ViewerPreset::Balanced.fps()),
        format!("Quality · {} fps", ViewerPreset::Quality.fps()),
    ];
    let display_options: Vec<String> = displays.iter().map(display_label).collect();
    let mut toggle_view_only = false;
    let mut set_quality: Option<usize> = None;
    let mut set_display: Option<usize> = None;
    let mut close_menu = false;
    let mut toggle_maximized = false;
    let mut toggle_fullscreen = false;
    let mut disconnect = false;

    let area = egui::Area::new(egui::Id::unique(("viewer-controls-menu", session_id)))
        .order(egui::Order::Foreground)
        .anchor(Align2::RIGHT_BOTTOM, [-16.0, -32.0])
        .movable(false)
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(if initial_view_only {
                    Color32::from_rgb(36, 24, 5)
                } else {
                    Color32::from_rgb(25, 27, 34)
                })
                .stroke(Stroke::new(
                    1.0,
                    if initial_view_only {
                        Color32::from_rgba_unmultiplied(255, 185, 75, 107)
                    } else {
                        Color32::from_rgba_unmultiplied(255, 255, 255, 41)
                    },
                ))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::same(6))
                .show(ui, |ui| {
                    ui.set_width(240.0);
                    ui.spacing_mut().item_spacing = egui::vec2(0.0, 2.0);
                    let (row_rect, _) =
                        ui.allocate_exact_size(egui::vec2(240.0, 30.0), Sense::hover());
                    let painter = ui.painter_at(row_rect);
                    let label_galley = painter.layout_no_wrap(
                        "VIEW ONLY (ALL SESSIONS)".to_string(),
                        egui::FontId::proportional(9.5),
                        Color32::from_rgb(181, 191, 206),
                    );
                    painter.galley(
                        egui::pos2(
                            row_rect.left() + 9.0,
                            row_rect.center().y - label_galley.size().y / 2.0,
                        ),
                        label_galley,
                        Color32::from_rgb(181, 191, 206),
                    );
                    let switch_rect = egui::Rect::from_min_size(
                        egui::pos2(row_rect.right() - 9.0 - 39.0, row_rect.center().y - 11.0),
                        egui::vec2(39.0, 22.0),
                    );
                    let row_hover = ui.interact(
                        row_rect,
                        ui.make_persistent_id(("viewer-menu-view-only-row", session_id)),
                        Sense::hover(),
                    );
                    let _ = row_hover.on_hover_text("Toggle view-only for every session");
                    if viewer_toggle_switch(
                        ui,
                        switch_rect,
                        initial_view_only,
                        ("viewer-menu-view-only", session_id),
                    ) {
                        toggle_view_only = true;
                    }
                    viewer_menu_separator(ui, initial_view_only);
                    if let Some(choice) = viewer_select_row(
                        ui,
                        ("viewer-menu-quality", session_id),
                        "Quality",
                        &quality_options,
                        initial_quality,
                        initial_view_only,
                    ) {
                        set_quality = Some(choice);
                    }
                    if displays.len() > 1 {
                        viewer_menu_separator(ui, initial_view_only);
                        if let Some(choice) = viewer_select_row(
                            ui,
                            ("viewer-menu-display", session_id),
                            "Display",
                            &display_options,
                            selected_display_index,
                            initial_view_only,
                        ) {
                            set_display = Some(choice);
                        }
                    }
                    viewer_menu_separator(ui, initial_view_only);
                    if viewer_menu_item(
                        ui,
                        if session.maximized {
                            ViewerIcon::Minimize
                        } else {
                            ViewerIcon::Maximize
                        },
                        if session.maximized {
                            "Restore app chrome"
                        } else {
                            "Maximize remote"
                        },
                        initial_view_only,
                        false,
                    ) {
                        toggle_maximized = true;
                        close_menu = true;
                    }
                    if viewer_menu_item(
                        ui,
                        if session.fullscreen {
                            ViewerIcon::Shrink
                        } else {
                            ViewerIcon::Fullscreen
                        },
                        if session.fullscreen {
                            "Exit fullscreen"
                        } else {
                            "Fullscreen"
                        },
                        initial_view_only,
                        false,
                    ) {
                        toggle_fullscreen = true;
                        close_menu = true;
                    }
                    viewer_menu_separator(ui, initial_view_only);
                    if viewer_menu_item(
                        ui,
                        ViewerIcon::Close,
                        "Disconnect",
                        initial_view_only,
                        true,
                    ) {
                        disconnect = true;
                        close_menu = true;
                    }
                });
        });
    let menu_rect = area.response.rect;
    let pointer_clicked = ctx.input(|input| input.pointer.any_click());
    let click_pos = ctx.input(|input| input.pointer.interact_pos());
    if pointer_clicked
        && click_pos.is_some_and(|pos| !menu_rect.contains(pos) && !controls_rect.contains(pos))
    {
        close_menu = true;
    }
    if close_menu {
        session.menu_open = false;
    }
    if toggle_view_only {
        *view_only = !*view_only;
        if *view_only {
            release_session_input(session);
        }
    }
    if toggle_maximized {
        session.maximized = !session.maximized;
    }
    if toggle_fullscreen {
        session.fullscreen = !session.fullscreen;
    }
    if let Some(choice) = set_quality {
        let next_choice = match choice {
            0 => None,
            1 => Some(ViewerPreset::Speed),
            2 => Some(ViewerPreset::Balanced),
            _ => Some(ViewerPreset::Quality),
        };
        session.quality_choice = next_choice;
        if let Some(preset) = next_choice {
            session.auto_preset = preset;
            if let Some(handle) = session.handle.as_ref() {
                handle.send(ClientMsg::Start {
                    fps: preset.fps(),
                    quality: preset.quality(),
                    max_width: preset.max_width(),
                    name: String::new(),
                    cursor: false,
                    partial: false,
                    video: false,
                    file_v2: false,
                    file_v3: false,
                });
            }
        }
    }
    if let Some(choice) = set_display {
        if let Some(display) = displays.get(choice) {
            session.selected_display = Some(display.index);
            if let Some(handle) = session.handle.as_ref() {
                handle.send(ClientMsg::SelectDisplay {
                    index: display.index,
                });
            }
        }
    }
    if disconnect {
        ViewerAction::Close
    } else if *view_only != old_view_only {
        ViewerAction::ViewOnlyToggled
    } else {
        ViewerAction::None
    }
}

fn draw_viewer_statusbar(
    ui: &mut Ui,
    ctx: &egui::Context,
    session: &mut ViewerSession,
    view_only: &mut bool,
) -> ViewerAction {
    let status_rect = ui.max_rect();
    let center_y = status_rect.center().y;
    let status_bg = if *view_only {
        Color32::from_rgb(42, 27, 6)
    } else {
        Color32::from_rgb(16, 17, 22)
    };
    let border_top = if *view_only {
        Color32::from_rgb(125, 83, 22)
    } else {
        Color32::from_rgb(36, 38, 48)
    };
    let base = if *view_only {
        Color32::from_rgb(255, 223, 166)
    } else {
        Color32::from_rgb(174, 183, 197)
    };
    let sep_color = Color32::from_rgb(86, 92, 107);
    let painter = ui.painter_at(status_rect);
    painter.rect_filled(status_rect, 0.0, status_bg);
    painter.line_segment(
        [
            egui::pos2(status_rect.left(), status_rect.top() + 0.5),
            egui::pos2(status_rect.right(), status_rect.top() + 0.5),
        ],
        Stroke::new(1.0, border_top),
    );

    let stats = &session.stats;
    let active_preset = session.quality_choice.unwrap_or(session.auto_preset);
    let stream_text = if session.quality_choice.is_none() {
        format!("Adaptive · {} stream", active_preset.label())
    } else {
        format!("{} stream", active_preset.label())
    };
    let resolution = format_resolution(stats.width, stats.height);
    let fps_text = format!("{} fps", stats.fps.round());
    let rate_text = format_rate(stats.kbps);
    let mut x = status_rect.left() + 16.0;
    let (width, _) = paint_viewer_text(&painter, x, center_y, &resolution, 9.5, base);
    x += width + 7.0;
    x += paint_viewer_dot(&painter, x, center_y, sep_color) + 7.0;
    let (width, _) = paint_viewer_text(&painter, x, center_y, &stream_text, 9.5, base);
    x += width + 7.0;
    x += paint_viewer_dot(&painter, x, center_y, sep_color) + 7.0;
    let fps_start = x;
    let (width, _) = paint_viewer_text(&painter, x, center_y, &fps_text, 9.5, base);
    x += width;
    if !fps_text.is_empty() {
        let fps_rect = egui::Rect::from_min_max(
            egui::pos2(fps_start, status_rect.top()),
            egui::pos2(x, status_rect.bottom()),
        );
        let response = ui
            .interact(
                fps_rect,
                ui.make_persistent_id(("viewer-fps", session.id)),
                Sense::hover(),
            )
            .on_hover_text(format!(
                "Host capture {} ms · encode {} ms",
                stats.capture_ms.round(),
                stats.encode_ms.round()
            ));
        let _ = response;
    }
    x += 7.0;
    x += paint_viewer_dot(&painter, x, center_y, sep_color) + 7.0;
    let (width, _) = paint_viewer_text(&painter, x, center_y, &rate_text, 9.5, base);
    let left_end_x = x + width;

    let controls_label = "Controls";
    let (controls_response, controls_rect) = viewer_chrome_button(
        ui,
        &painter,
        status_rect.right() - 16.0,
        center_y,
        ("viewer-controls", session.id),
        ViewerIcon::Sliders,
        controls_label,
        session.menu_open,
        *view_only,
        "Viewer controls",
        true,
    );
    let fullscreen_label = if session.fullscreen {
        "Exit fullscreen"
    } else {
        "Fullscreen"
    };
    let (fullscreen_response, fullscreen_rect) = viewer_chrome_button(
        ui,
        &painter,
        controls_rect.left() - 10.0,
        center_y,
        ("viewer-fullscreen", session.id),
        if session.fullscreen {
            ViewerIcon::Shrink
        } else {
            ViewerIcon::Fullscreen
        },
        fullscreen_label,
        session.fullscreen,
        *view_only,
        if session.fullscreen {
            "Exit fullscreen (Esc)"
        } else {
            "Go fullscreen (F11)"
        },
        false,
    );
    if controls_response.clicked() {
        session.menu_open = !session.menu_open;
    }
    if fullscreen_response.clicked() {
        session.menu_open = false;
        session.fullscreen = !session.fullscreen;
    }

    struct MetaItem {
        pill_icon: Option<ViewerIcon>,
        text: String,
        color: Color32,
        width: f32,
        tooltip: Option<String>,
    }
    let mut meta: Vec<MetaItem> = Vec::new();
    let meta_text = |text: String, color: Color32, tooltip: Option<String>| {
        let width = painter
            .layout_no_wrap(text.clone(), egui::FontId::proportional(9.5), color)
            .size()
            .x;
        MetaItem {
            pill_icon: None,
            text,
            color,
            width,
            tooltip,
        }
    };
    if *view_only {
        let text = "VIEW ONLY".to_string();
        let text_width = painter
            .layout_no_wrap(
                text.clone(),
                egui::FontId::proportional(9.0),
                Color32::from_rgb(231, 189, 120),
            )
            .size()
            .x;
        meta.push(MetaItem {
            pill_icon: Some(ViewerIcon::EyeOff),
            text,
            color: if *view_only {
                Color32::from_rgb(255, 208, 128)
            } else {
                Color32::from_rgb(231, 189, 120)
            },
            width: 6.0 + 10.0 + 4.0 + text_width + 6.0,
            tooltip: None,
        });
    }
    if let Some(ms) = session.latency_ms {
        meta.push(meta_text(
            format!("{ms} ms"),
            base,
            Some("Measured round-trip time".to_string()),
        ));
    }
    if let Some(hello) = session.hello.as_ref() {
        if !hello.host_version.trim().is_empty() {
            let health = version_health(&hello.host_version, rdesk_core::APP_VERSION);
            let color = match health {
                VersionHealth::Current => base,
                VersionHealth::Warning => Color32::from_rgb(240, 184, 90),
                VersionHealth::Danger => Color32::from_rgb(255, 143, 154),
            };
            let tooltip = match health {
                VersionHealth::Danger => "Host is on a significantly older release",
                VersionHealth::Warning => "Host is on an older release",
                VersionHealth::Current => "Host rDesk version",
            };
            meta.push(meta_text(
                format_app_version(&hello.host_version),
                color,
                Some(tooltip.to_string()),
            ));
        }
        if !hello.session_id.trim().is_empty() {
            let short: String = hello.session_id.trim().chars().take(8).collect();
            meta.push(meta_text(format!("Session {short}"), base, None));
        }
        if !hello.peer_addr.trim().is_empty() {
            let lowered = hello.peer_addr.to_lowercase();
            let via_relay = lowered.contains("via relay") || lowered.starts_with("relay:");
            meta.push(meta_text(
                if via_relay { "Relay" } else { "Direct" }.to_string(),
                base,
                None,
            ));
        }
    }

    let meta_right = fullscreen_rect.left() - 10.0;
    let available = (meta_right - (left_end_x + 15.0)).max(0.0);
    let dot_width = painter
        .layout_no_wrap("·".to_string(), egui::FontId::proportional(9.5), sep_color)
        .size()
        .x;
    let meta_total = |items: &[MetaItem]| -> f32 {
        let items_w: f32 = items.iter().map(|item| item.width).sum();
        let seps = items.len().saturating_sub(1) as f32;
        items_w + seps * (7.0 + dot_width + 7.0)
    };
    if meta_total(&meta) > available {
        meta.retain(|item| item.pill_icon.is_some());
        meta.truncate(1);
        if meta_total(&meta) > available {
            meta.clear();
        }
    }
    let total = meta_total(&meta);
    let mut meta_x = meta_right - total;
    for (index, item) in meta.iter().enumerate() {
        if index > 0 {
            meta_x += 7.0;
            meta_x += paint_viewer_dot(&painter, meta_x, center_y, sep_color);
            meta_x += 7.0;
        }
        let item_start = meta_x;
        if item.pill_icon.is_some() {
            let pill_rect = egui::Rect::from_min_size(
                egui::pos2(item_start, center_y - 8.0),
                egui::vec2(item.width, 16.0),
            );
            let (border, fill, text_color) = if *view_only {
                (
                    Color32::from_rgba_unmultiplied(255, 185, 75, 140),
                    Color32::from_rgba_unmultiplied(255, 185, 75, 51),
                    Color32::from_rgb(255, 208, 128),
                )
            } else {
                (
                    Color32::from_rgba_unmultiplied(229, 163, 59, 77),
                    Color32::from_rgba_unmultiplied(229, 163, 59, 31),
                    Color32::from_rgb(231, 189, 120),
                )
            };
            painter.rect(
                pill_rect,
                CornerRadius::same(8),
                fill,
                Stroke::new(1.0, border),
                StrokeKind::Inside,
            );
            if let Some(icon) = item.pill_icon {
                draw_viewer_icon(
                    &painter,
                    icon,
                    egui::pos2(pill_rect.left() + 6.0 + 5.0, center_y),
                    text_color,
                    10.0,
                );
            }
            let text_galley = painter.layout_no_wrap(
                item.text.clone(),
                egui::FontId::proportional(9.0),
                text_color,
            );
            painter.galley(
                egui::pos2(
                    pill_rect.left() + 6.0 + 10.0 + 4.0,
                    center_y - text_galley.size().y / 2.0,
                ),
                text_galley,
                text_color,
            );
        } else {
            paint_viewer_text(&painter, item_start, center_y, &item.text, 9.5, item.color);
            if let Some(tooltip) = item.tooltip.as_ref() {
                let rect = egui::Rect::from_min_size(
                    egui::pos2(item_start, center_y - 10.0),
                    egui::vec2(item.width, 20.0),
                );
                let response = ui
                    .interact(
                        rect,
                        ui.make_persistent_id(("viewer-meta", session.id, index)),
                        Sense::hover(),
                    )
                    .on_hover_text(tooltip.clone());
                let _ = response;
            }
        }
        meta_x += item.width;
    }

    if session.menu_open {
        draw_viewer_controls_menu(ctx, session, view_only, controls_rect)
    } else {
        let _ = available;
        ViewerAction::None
    }
}

fn draw_viewer_session(
    ui: &mut Ui,
    ctx: &egui::Context,
    session: &mut ViewerSession,
    view_only: &mut bool,
) -> ViewerAction {
    let is_view_only = *view_only;
    let time = ui.input(|input| input.time);
    let available = ui.available_size();
    let status_h = 28.0;
    let stage_h = (available.y - status_h).max(100.0);
    ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
    let mut action = ViewerAction::None;
    let stage_action = ui
        .allocate_ui_with_layout(
            egui::vec2(available.x.max(1.0), stage_h),
            Layout::top_down(Align::Min),
            |ui| {
                let (stage_rect, stage_response) =
                    ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
                let blocking_overlay =
                    session.reconnecting || !session.connected || session.error.is_some();
                if !blocking_overlay
                    && (stage_response.clicked() || stage_response.drag_started())
                {
                    stage_response.request_focus();
                }
                let focused = stage_response.has_focus();
                if !focused
                    && (!session.pressed_keys.is_empty() || !session.pressed_buttons.is_empty())
                {
                    release_session_input(session);
                }
                let mut stage_action = ViewerAction::None;
                let painter = ui.painter_at(stage_rect);
                paint_viewer_stage_background(&painter, stage_rect, is_view_only);
                let remote_dims = session
                    .frame_size
                    .or_else(|| session.hello.as_ref().map(|hello| (hello.width, hello.height)))
                    .unwrap_or((16, 9));
                let fit_rect = fit_rect(stage_rect, remote_dims.0 as f32, remote_dims.1 as f32);
                if let Some(texture) = &session.texture {
                    painter.image(
                        texture.id(),
                        fit_rect,
                        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                        Color32::WHITE,
                    );
                }
                let frame_ready = session.texture.is_some();
                let live =
                    session.connected && !session.reconnecting && session.error.is_none();
                if is_view_only {
                    painter.rect_stroke(
                        stage_rect,
                        CornerRadius::ZERO,
                        Stroke::new(3.0, Color32::from_rgba_unmultiplied(240, 163, 62, 191)),
                        StrokeKind::Inside,
                    );
                }
                if live && is_view_only {
                    let badge_rect = egui::Rect::from_min_max(
                        egui::pos2(stage_rect.left() + 12.0, stage_rect.top() + 10.0),
                        egui::pos2(stage_rect.right() - 12.0, stage_rect.top() + 54.0),
                    );
                    let title_galley = painter.layout_no_wrap(
                        "VIEW ONLY MODE".to_string(),
                        egui::FontId::proportional(13.0),
                        Color32::from_rgb(255, 197, 107),
                    );
                    let detail_galley = painter.layout_no_wrap(
                        "Input is not being sent to the remote host".to_string(),
                        egui::FontId::proportional(13.0),
                        Color32::from_rgb(255, 227, 179),
                    );
                    let content_width = 18.0
                        + 10.0
                        + title_galley.size().x
                        + 10.0
                        + detail_galley.size().x;
                    painter.rect(
                        badge_rect.expand(3.0),
                        CornerRadius::same(15),
                        Color32::TRANSPARENT,
                        Stroke::new(3.0, Color32::from_rgba_unmultiplied(229, 163, 59, 46)),
                        StrokeKind::Inside,
                    );
                    painter.rect(
                        badge_rect,
                        CornerRadius::same(12),
                        Color32::from_rgba_unmultiplied(86, 52, 9, 245),
                        Stroke::new(
                            2.0,
                            Color32::from_rgba_unmultiplied(255, 185, 75, 217),
                        ),
                        StrokeKind::Inside,
                    );
                    let start_x = badge_rect.center().x - content_width / 2.0;
                    draw_viewer_icon(
                        &painter,
                        ViewerIcon::EyeOff,
                        egui::pos2(start_x + 9.0, badge_rect.center().y),
                        Color32::from_rgb(255, 197, 107),
                        18.0,
                    );
                    let title_x = start_x + 18.0 + 10.0;
                    painter.galley(
                        egui::pos2(
                            title_x,
                            badge_rect.center().y - title_galley.size().y / 2.0,
                        ),
                        title_galley.clone(),
                        Color32::from_rgb(255, 197, 107),
                    );
                    painter.galley(
                        egui::pos2(
                            title_x + title_galley.size().x + 10.0,
                            badge_rect.center().y - detail_galley.size().y / 2.0,
                        ),
                        detail_galley,
                        Color32::from_rgb(255, 227, 179),
                    );
                }
                if live && !is_view_only && session.input_enabled && frame_ready {
                    let text_galley = painter.layout_no_wrap(
                        "Full control".to_string(),
                        egui::FontId::proportional(10.5),
                        Color32::from_rgb(169, 231, 194),
                    );
                    let badge_w = 10.0 + 6.0 + 6.0 + 13.0 + 6.0 + text_galley.size().x + 10.0;
                    let badge_rect = egui::Rect::from_min_max(
                        egui::pos2(
                            stage_rect.right() - 14.0 - badge_w,
                            stage_rect.bottom() - 14.0 - 27.0,
                        ),
                        egui::pos2(stage_rect.right() - 14.0, stage_rect.bottom() - 14.0),
                    );
                    painter.rect(
                        badge_rect,
                        CornerRadius::same(8),
                        Color32::from_rgba_unmultiplied(17, 24, 21, 224),
                        Stroke::new(
                            1.0,
                            Color32::from_rgba_unmultiplied(69, 212, 131, 82),
                        ),
                        StrokeKind::Inside,
                    );
                    let dot_center = egui::pos2(badge_rect.left() + 10.0 + 3.0, badge_rect.center().y);
                    painter.circle_filled(dot_center, 6.0, Color32::from_rgba_unmultiplied(69, 212, 131, 41));
                    painter.circle_filled(dot_center, 3.0, Color32::from_rgb(69, 212, 131));
                    let icon_x = badge_rect.left() + 10.0 + 6.0 + 6.0 + 6.5;
                    draw_viewer_icon(
                        &painter,
                        ViewerIcon::MousePointer,
                        egui::pos2(icon_x, badge_rect.center().y),
                        Color32::from_rgb(169, 231, 194),
                        13.0,
                    );
                    let text_x = badge_rect.left() + 10.0 + 6.0 + 6.0 + 13.0 + 6.0;
                    painter.galley(
                        egui::pos2(
                            text_x,
                            badge_rect.center().y - text_galley.size().y / 2.0,
                        ),
                        text_galley,
                        Color32::from_rgb(169, 231, 194),
                    );
                }
                if live && !is_view_only && session.input_enabled && frame_ready && !focused {
                    let text_galley = painter.layout_no_wrap(
                        "Click the remote screen to send keyboard and mouse input".to_string(),
                        egui::FontId::proportional(10.5),
                        Color32::from_rgb(241, 243, 248),
                    );
                    let width = 13.0 + 16.0 + 7.0 + text_galley.size().x + 13.0;
                    let rect = egui::Rect::from_center_size(
                        egui::pos2(stage_rect.center().x, stage_rect.top() + 18.0 + 17.0),
                        egui::vec2(width, 34.0),
                    );
                    painter.rect(
                        rect,
                        CornerRadius::same(17),
                        Color32::from_rgba_unmultiplied(22, 24, 31, 235),
                        Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 31)),
                        StrokeKind::Inside,
                    );
                    draw_viewer_icon(
                        &painter,
                        ViewerIcon::Keyboard,
                        egui::pos2(rect.left() + 13.0 + 8.0, rect.center().y),
                        Color32::from_rgb(127, 177, 247),
                        16.0,
                    );
                    painter.galley(
                        egui::pos2(
                            rect.left() + 13.0 + 16.0 + 7.0,
                            rect.center().y - text_galley.size().y / 2.0,
                        ),
                        text_galley,
                        Color32::from_rgb(241, 243, 248),
                    );
                }
                if live && !frame_ready && session.error.is_none() {
                    let start_y = stage_rect.center().y - 36.0;
                    draw_viewer_spinner(
                        &painter,
                        egui::pos2(stage_rect.center().x, start_y + 12.0),
                        11.0,
                        Color32::from_rgb(109, 168, 255),
                        time,
                        2.4,
                    );
                    let title_galley = painter.layout_no_wrap(
                        "Waiting for the first frame…".to_string(),
                        egui::FontId::proportional(12.5),
                        Color32::from_rgb(195, 199, 210),
                    );
                    let sub_galley = painter.layout_no_wrap(
                        "The host is starting its screen capture.".to_string(),
                        egui::FontId::proportional(10.5),
                        Color32::from_rgb(114, 119, 133),
                    );
                    let title_y = start_y + 28.0;
                    painter.galley(
                        egui::pos2(
                            stage_rect.center().x - title_galley.size().x / 2.0,
                            title_y,
                        ),
                        title_galley.clone(),
                        Color32::from_rgb(195, 199, 210),
                    );
                    painter.galley(
                        egui::pos2(
                            stage_rect.center().x - sub_galley.size().x / 2.0,
                            title_y + title_galley.size().y + 7.0,
                        ),
                        sub_galley,
                        Color32::from_rgb(114, 119, 133),
                    );
                }

                if session.reconnecting {
                    let label = session
                        .hello
                        .as_ref()
                        .map(|hello| hello.hostname.clone())
                        .filter(|name| !name.trim().is_empty())
                        .unwrap_or_else(|| session.target.clone());
                    let (body, detail, detail_color) =
                        if let Some(code) = session.approval_code.as_ref() {
                            (
                                format!(
                                    "Waiting for approval on the host — compare code {} with the target.",
                                    format_code(code)
                                ),
                                "Waiting for approval",
                                Color32::from_rgb(240, 163, 62),
                            )
                        } else {
                            (
                                format!(
                                    "Reconnecting to {label} after the remote service restart…"
                                ),
                                "Retrying with the same credentials",
                                Color32::from_rgb(141, 146, 159),
                            )
                        };
                    if viewer_overlay_card(
                        ui,
                        stage_rect,
                        session.id,
                        "Connection lost",
                        &body,
                        detail,
                        detail_color,
                        "Cancel",
                        true,
                        false,
                    ) {
                        stage_action = ViewerAction::Close;
                    }
                } else if let Some(error) = session.error.clone() {
                    if viewer_overlay_card(
                        ui,
                        stage_rect,
                        session.id,
                        "Connection failed",
                        &error,
                        "Session ended",
                        Color32::from_rgb(141, 146, 159),
                        "Close tab",
                        false,
                        true,
                    ) {
                        stage_action = ViewerAction::Close;
                    }
                } else if !session.connected {
                    let label = session
                        .hello
                        .as_ref()
                        .map(|hello| hello.hostname.clone())
                        .filter(|name| !name.trim().is_empty())
                        .unwrap_or_else(|| session.target.clone());
                    let body = format!(
                        "Authenticated with {label}. Waiting for the encrypted screen stream to start."
                    );
                    if viewer_overlay_card(
                        ui,
                        stage_rect,
                        session.id,
                        "Opening secure session",
                        &body,
                        "Access granted · AES-256-GCM",
                        Color32::from_rgb(50, 190, 166),
                        "Cancel",
                        true,
                        false,
                    ) {
                        stage_action = ViewerAction::Close;
                    }
                }
                if live
                    && !session.menu_open
                    && focused
                    && !is_view_only
                    && session.input_enabled
                    && session.error.is_none()
                {
                    handle_viewer_input_session(ctx, fit_rect, focused, session, is_view_only);
                }
                stage_action
            },
        )
        .inner;
    if stage_action != ViewerAction::None {
        action = stage_action;
    }
    let status_action = ui
        .allocate_ui_with_layout(
            egui::vec2(available.x.max(1.0), status_h),
            Layout::top_down(Align::Min),
            |ui| draw_viewer_statusbar(ui, ctx, session, view_only),
        )
        .inner;
    if status_action != ViewerAction::None {
        action = status_action;
    }
    action
}

fn handle_viewer_input_session(
    ctx: &egui::Context,
    fit_rect: egui::Rect,
    focused: bool,
    session: &mut ViewerSession,
    view_only: bool,
) {
    if view_only || !session.input_enabled || !session.connected || session.reconnecting {
        return;
    }
    let events = ctx.input(|input| input.events.clone());
    let pointer_pos = ctx.input(|input| input.pointer.hover_pos());
    let mut messages = Vec::new();
    for event in events {
        match event {
            egui::Event::PointerMoved(pos) => {
                if fit_rect.contains(pos) {
                    let (x, y) = normalize_pointer(pos, fit_rect);
                    messages.push(ClientMsg::Pointer { x, y });
                }
            }
            egui::Event::PointerButton {
                pos,
                button,
                pressed,
                ..
            } => {
                let button = match button {
                    egui::PointerButton::Primary => MouseButton::Left,
                    egui::PointerButton::Secondary => MouseButton::Right,
                    egui::PointerButton::Middle => MouseButton::Middle,
                    egui::PointerButton::Extra1 => MouseButton::Back,
                    egui::PointerButton::Extra2 => MouseButton::Forward,
                };
                if pressed {
                    if fit_rect.contains(pos) {
                        let (x, y) = normalize_pointer(pos, fit_rect);
                        session.pressed_buttons.insert(button);
                        messages.push(ClientMsg::Button {
                            button,
                            down: true,
                            x,
                            y,
                        });
                    }
                } else if session.pressed_buttons.remove(&button) {
                    let (x, y) = normalize_pointer(pos, fit_rect);
                    messages.push(ClientMsg::Button {
                        button,
                        down: false,
                        x,
                        y,
                    });
                }
            }
            egui::Event::MouseWheel { delta, .. } => {
                if pointer_pos.is_some_and(|pos| fit_rect.contains(pos)) {
                    messages.push(ClientMsg::Wheel {
                        dx: delta.x,
                        dy: delta.y,
                    });
                }
            }
            egui::Event::Text(text) if focused => {
                if !text.is_empty() {
                    messages.push(ClientMsg::TypeText { text });
                }
            }
            egui::Event::Paste(text) if focused => {
                if !text.is_empty() {
                    messages.push(ClientMsg::TypeText { text });
                }
            }
            egui::Event::Key {
                key,
                physical_key,
                pressed,
                repeat,
                modifiers,
                ..
            } if focused => {
                let chosen = physical_key.unwrap_or(key);
                let mapping = viewer::key_mapping(chosen);
                if let Some((code, key_name)) = mapping {
                    let printable =
                        code.starts_with("Key") || code.starts_with("Digit") || code == "Space";
                    let shortcut = modifiers.ctrl || modifiers.alt || modifiers.mac_cmd;
                    if !printable || shortcut || !pressed {
                        if printable && !shortcut && pressed {
                            continue;
                        }
                        if printable && !shortcut && !repeat {
                            continue;
                        }
                        let mods = viewer::modifiers(modifiers);
                        if pressed {
                            session
                                .pressed_keys
                                .insert(code.clone(), (code.clone(), key_name.clone(), mods));
                        } else {
                            session.pressed_keys.remove(&code);
                        }
                        let repeated = repeat && (printable || code.starts_with("F"));
                        messages.push(ClientMsg::Key {
                            code,
                            key: key_name,
                            down: pressed,
                            mods,
                            repeat: repeated,
                        });
                    }
                }
            }
            _ => {}
        }
    }
    if let Some(handle) = session.handle.as_ref() {
        for message in messages {
            handle.send(message);
        }
    }
}

fn ellipsize(
    painter: &egui::Painter,
    text: &str,
    font: egui::FontId,
    color: Color32,
    max_width: f32,
) -> std::sync::Arc<egui::Galley> {
    let full = painter.layout_no_wrap(text.to_string(), font.clone(), color);
    if full.size().x <= max_width {
        return full;
    }
    let mut prefix = String::new();
    for ch in text.chars() {
        let candidate = format!("{prefix}{ch}…");
        let galley = painter.layout_no_wrap(candidate, font.clone(), color);
        if galley.size().x > max_width {
            break;
        }
        prefix.push(ch);
    }
    if prefix.is_empty() {
        painter.layout_no_wrap("…".to_string(), font, color)
    } else {
        painter.layout_no_wrap(format!("{prefix}…"), font, color)
    }
}

fn draw_monitor_icon(painter: &egui::Painter, center: egui::Pos2, color: Color32, size: f32) {
    LucideIcon::Monitor.draw(painter, center, color, size);
}
fn device_card_widget(ui: &mut Ui, card: &DeviceCard, width: f32, height: f32) -> DeviceCardAction {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, height), Sense::click());
    let hovered = response.hovered() && !card.busy;
    let fill = if hovered {
        theme_surface_hover()
    } else {
        Color32::TRANSPARENT
    };
    let stroke = if hovered {
        Stroke::new(1.0, theme_row_hover_border())
    } else {
        Stroke::new(1.0, Color32::TRANSPARENT)
    };
    let painter = ui.painter_at(rect);
    painter.rect(
        rect,
        CornerRadius::same(10),
        fill,
        stroke,
        StrokeKind::Inside,
    );
    let pad = 10.0;
    let content_left = rect.left() + pad;
    let content_right = rect.right() - pad;

    let avatar = egui::Rect::from_min_size(
        egui::pos2(content_left, rect.top() + pad),
        egui::vec2(30.0, 30.0),
    );
    let (avatar_bg, avatar_border, avatar_fg) = if card.online {
        (
            Color32::from_rgba_unmultiplied(0, 113, 255, 26),
            Color32::from_rgba_unmultiplied(0, 113, 255, 51),
            theme_accent_text(),
        )
    } else {
        (
            Color32::from_rgb(221, 227, 235),
            Color32::from_rgba_unmultiplied(15, 23, 42, 31),
            Color32::from_rgb(89, 102, 120),
        )
    };
    painter.rect(
        avatar,
        CornerRadius::same(8),
        avatar_bg,
        Stroke::new(1.0, avatar_border),
        StrokeKind::Inside,
    );
    draw_monitor_icon(&painter, avatar.center(), avatar_fg, 16.0);

    let mut update_rect = egui::Rect::NOTHING;
    let mut reserve_update = 0.0;
    if let Some(label) = card.update_label.as_ref() {
        let button_width = if label.chars().count() > 8 {
            68.0
        } else {
            50.0
        };
        update_rect = egui::Rect::from_min_size(
            egui::pos2(content_right - button_width, rect.top() + pad),
            egui::vec2(button_width, 22.0),
        );
        reserve_update = button_width + 6.0;
    }

    let name_left = avatar.right() + 8.0;
    let name_galley = ellipsize(
        &painter,
        &card.name,
        semibold_font(12.0),
        theme_text(),
        (content_right - reserve_update - name_left).max(24.0),
    );
    painter.galley(
        egui::pos2(name_left, avatar.center().y - name_galley.size().y / 2.0),
        name_galley,
        theme_text(),
    );

    let detail_y = avatar.bottom() + 6.0;
    let detail_galley = ellipsize(
        &painter,
        &card.detail,
        regular_font(11.0),
        theme_muted(),
        content_right - content_left,
    );
    let detail_height = detail_galley.size().y;
    painter.galley(
        egui::pos2(content_left, detail_y),
        detail_galley,
        theme_muted(),
    );

    if let Some(notice) = card.notice.as_ref() {
        let notice_galley = ellipsize(
            &painter,
            notice,
            semibold_font(10.0),
            theme_amber_text(),
            content_right - content_left,
        );
        painter.galley(
            egui::pos2(content_left, detail_y + detail_height + 2.0),
            notice_galley,
            theme_amber_text(),
        );
    }

    let footer_top = rect.bottom() - pad - 18.0;
    let badge_color = if card.online {
        theme_green()
    } else {
        theme_muted()
    };
    let badge_galley = painter.layout_no_wrap(card.badge.clone(), semibold_font(9.0), badge_color);
    let badge_rect = egui::Rect::from_min_size(
        egui::pos2(content_left, footer_top),
        egui::vec2(badge_galley.size().x + 22.0, 18.0),
    );
    painter.rect(
        badge_rect,
        CornerRadius::same(9),
        theme_inset_bg(),
        Stroke::new(
            1.0,
            if card.online {
                theme_green()
            } else {
                theme_border()
            },
        ),
        StrokeKind::Inside,
    );
    painter.circle_filled(
        egui::pos2(badge_rect.left() + 8.0, badge_rect.center().y),
        2.8,
        badge_color,
    );
    painter.galley(
        egui::pos2(
            badge_rect.left() + 13.0,
            badge_rect.center().y - badge_galley.size().y / 2.0,
        ),
        badge_galley,
        badge_color,
    );

    if card.busy {
        let busy_galley =
            painter.layout_no_wrap("In session".to_string(), semibold_font(9.0), theme_green());
        let busy_rect = egui::Rect::from_min_size(
            egui::pos2(badge_rect.right() + 5.0, footer_top),
            egui::vec2(busy_galley.size().x + 12.0, 18.0),
        );
        painter.rect(
            busy_rect,
            CornerRadius::same(9),
            theme_inset_bg(),
            Stroke::new(1.0, theme_green()),
            StrokeKind::Inside,
        );
        painter.galley(
            egui::pos2(
                busy_rect.left() + 6.0,
                busy_rect.center().y - busy_galley.size().y / 2.0,
            ),
            busy_galley,
            theme_green(),
        );
    }

    if !card.busy && card.saved_password {
        LucideIcon::KeyRound.draw(
            &painter,
            egui::pos2(badge_rect.right() + 10.0, badge_rect.center().y),
            theme_green_text(),
            12.0,
        );
    }

    if hovered && !card.busy {
        let use_galley =
            painter.layout_no_wrap("Use".to_string(), semibold_font(10.5), theme_accent_text());
        let pill = egui::Rect::from_min_size(
            egui::pos2(
                content_right - use_galley.size().x - 18.0,
                footer_top + 9.0 - 10.5,
            ),
            egui::vec2(use_galley.size().x + 18.0, 21.0),
        );
        painter.rect(
            pill,
            CornerRadius::same(6),
            Color32::from_rgba_unmultiplied(0, 113, 255, 20),
            Stroke::new(1.0, Color32::from_rgba_unmultiplied(0, 113, 255, 43)),
            StrokeKind::Inside,
        );
        painter.galley(
            egui::pos2(
                pill.left() + 9.0,
                pill.center().y - use_galley.size().y / 2.0,
            ),
            use_galley,
            theme_accent_text(),
        );
    }

    let mut update_clicked = false;
    if let Some(label) = card.update_label.as_ref() {
        let update_response = ui.interact(
            update_rect,
            ui.make_persistent_id(("device-update", card.key.as_str())),
            Sense::click(),
        );
        let button_fill = if !card.update_enabled {
            theme_muted()
        } else if update_response.hovered() {
            theme_hover_border()
        } else {
            theme_accent()
        };
        painter.rect(
            update_rect,
            CornerRadius::same(6),
            button_fill,
            Stroke::NONE,
            StrokeKind::Inside,
        );
        painter.text(
            update_rect.center(),
            Align2::CENTER_CENTER,
            label,
            semibold_font(9.5),
            Color32::WHITE,
        );
        if card.update_enabled && update_response.clicked() {
            update_clicked = true;
        }
    }
    let connect_clicked = !card.busy && !update_clicked && response.clicked();
    let mut menu_action = None;
    response.context_menu(|ui| {
        menu_action = host_context_menu(ui, &card.host_id, card.saved_password);
    });
    DeviceCardAction {
        connect: connect_clicked,
        update: update_clicked,
        menu: menu_action,
    }
}

fn draw_device_grid(
    ui: &mut Ui,
    cards: &[DeviceCard],
) -> (
    Option<usize>,
    Option<usize>,
    Option<(usize, HostMenuAction)>,
) {
    if cards.is_empty() {
        return (None, None, None);
    }
    let available = ui.available_width().max(160.0);
    let gap = 8.0;
    let min_width = 200.0;
    let columns = (((available + gap) / (min_width + gap)).floor() as usize).max(1);
    let card_width = ((available - gap * (columns.saturating_sub(1)) as f32) / columns as f32)
        .floor()
        .max(150.0);
    let mut connect = None;
    let mut update = None;
    let mut menu = None;
    for (row_index, row) in cards.chunks(columns).enumerate() {
        let height = if row.iter().any(|card| card.notice.is_some()) {
            114.0
        } else {
            98.0
        };
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            for (column_index, card) in row.iter().enumerate() {
                let index = row_index * columns + column_index;
                let action = device_card_widget(ui, card, card_width, height);
                if action.connect {
                    connect = Some(index);
                }
                if action.update {
                    update = Some(index);
                }
                if let Some(menu_action) = action.menu {
                    menu = Some((index, menu_action));
                }
                if column_index + 1 < row.len() {
                    ui.add_space(gap);
                }
            }
        });
        ui.add_space(gap);
    }
    (connect, update, menu)
}

#[derive(Clone, Copy)]
enum SettingsIcon {
    Key,
    Network,
    Sliders,
    Info,
    Shield,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ModalTone {
    Warning,
    Danger,
    Accent,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ModalIcon {
    Alert,
    Key,
    Server,
    BookUser,
    UserCheck,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ModalButtonKind {
    Primary,
    Secondary,
    Danger,
    Text,
    TextDanger,
}

fn theme_scrim() -> Color32 {
    Color32::from_rgba_unmultiplied(15, 23, 42, 107) // --scrim rgba(15,23,42,0.42)
}

fn theme_modal_bg() -> Color32 {
    // Midway between --modal-top (#f0f3f8) and --modal-bottom (#e1e6ee).
    Color32::from_rgb(233, 237, 243)
}

fn theme_modal_border() -> Color32 {
    Color32::from_rgb(179, 191, 206) // --modal-border #b3bfce
}

fn theme_modal_input_bg() -> Color32 {
    Color32::from_rgb(240, 243, 248) // --input-bg #f0f3f8
}

fn theme_modal_input_border() -> Color32 {
    Color32::from_rgb(177, 190, 206) // --input-border #b1bece
}

fn theme_modal_danger_text() -> Color32 {
    theme_red_text()
}

fn theme_modal_green_text() -> Color32 {
    theme_green_text()
}

fn theme_toast_bg() -> Color32 {
    Color32::from_rgb(235, 239, 245) // --toast-bg #ebeff5
}

fn draw_toast_icon(painter: &egui::Painter, kind: ToastKind, center: egui::Pos2) {
    let (icon, color) = match kind {
        ToastKind::Success => (LucideIcon::CircleCheck, theme_green()),
        ToastKind::Error => (LucideIcon::CircleAlert, theme_modal_danger_text()),
        ToastKind::Info => (LucideIcon::Info, theme_accent_text()),
    };
    icon.draw(painter, center, color, 18.0);
}
fn modal_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(theme_modal_bg())
        .stroke(Stroke::new(1.0, theme_modal_border()))
        .corner_radius(CornerRadius::same(15))
        .inner_margin(Margin::same(20))
        .shadow(egui::epaint::Shadow {
            offset: [0, 20],
            blur: 55,
            spread: 0,
            color: Color32::from_rgba_unmultiplied(0, 0, 0, 128),
        })
}

fn rdesk_modal<T>(
    ctx: &egui::Context,
    id_salt: &'static str,
    total_width: f32,
    add: impl FnOnce(&mut Ui) -> T,
) -> egui::ModalResponse<T> {
    let screen_width = ctx.content_rect().width();
    let total = total_width.min((screen_width - 40.0).max(240.0));
    let content_width = (total - 42.0).max(180.0);
    egui::Modal::new(egui::Id::unique(("rdesk-modal", id_salt)))
        .backdrop_color(theme_scrim())
        .frame(modal_frame())
        .show(ctx, |ui| {
            ui.set_width(content_width);
            ui.set_min_width(content_width);
            ui.spacing_mut().item_spacing = egui::vec2(8.0, 6.0);
            let visuals = ui.visuals_mut();
            visuals.extreme_bg_color = theme_modal_input_bg();
            visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, theme_modal_input_border());
            visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, theme_text());
            visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, theme_hover_border());
            visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, theme_text());
            visuals.widgets.active.bg_stroke = Stroke::new(1.0, theme_accent());
            visuals.widgets.active.fg_stroke = Stroke::new(1.0, theme_text());
            add(ui)
        })
}

fn draw_modal_icon(painter: &egui::Painter, icon: ModalIcon, center: egui::Pos2, color: Color32) {
    match icon {
        ModalIcon::Alert => LucideIcon::TriangleAlert.draw(painter, center, color, 20.0),
        ModalIcon::Key => LucideIcon::KeyRound.draw(painter, center, color, 20.0),
        ModalIcon::Server => LucideIcon::Server.draw(painter, center, color, 20.0),
        ModalIcon::BookUser => LucideIcon::BookUser.draw(painter, center, color, 20.0),
        ModalIcon::UserCheck => LucideIcon::UserCheck.draw(painter, center, color, 20.0),
    }
}
fn modal_header(
    ui: &mut Ui,
    tone: ModalTone,
    icon: ModalIcon,
    title: &str,
    copy: &str,
    closable: bool,
) -> bool {
    let total = ui.available_width();
    let icon_size = 38.0;
    let close_size = 31.0;
    let gap = 12.0;
    let text_width = (total - icon_size - close_size - gap * 2.0).max(80.0);
    let mut close_clicked = false;
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        let (icon_rect, _) =
            ui.allocate_exact_size(egui::vec2(icon_size, icon_size), Sense::hover());
        let (fill, border, color) = match tone {
            ModalTone::Warning => (
                Color32::from_rgba_unmultiplied(229, 163, 59, 26),
                Color32::from_rgba_unmultiplied(229, 163, 59, 61),
                theme_amber_text(),
            ),
            ModalTone::Danger => (
                Color32::from_rgba_unmultiplied(192, 48, 66, 33),
                Color32::from_rgba_unmultiplied(224, 79, 95, 66),
                theme_modal_danger_text(),
            ),
            ModalTone::Accent => (
                Color32::from_rgba_unmultiplied(50, 190, 166, 26),
                Color32::from_rgba_unmultiplied(50, 190, 166, 61),
                theme_modal_green_text(),
            ),
        };
        let painter = ui.painter_at(icon_rect);
        painter.rect(
            icon_rect,
            CornerRadius::same(9),
            fill,
            Stroke::new(1.0, border),
            StrokeKind::Inside,
        );
        draw_modal_icon(&painter, icon, icon_rect.center(), color);
        ui.allocate_ui_with_layout(
            egui::vec2(text_width, 0.0),
            Layout::top_down(Align::Min),
            |ui| {
                ui.set_width(text_width);
                ui.set_max_width(text_width);
                ui.add_space(1.0);
                ui.label(
                    RichText::new(title)
                        .size(16.0)
                        .strong()
                        .family(semibold_family())
                        .color(theme_text()),
                );
                ui.add_space(2.0);
                if !copy.is_empty() {
                    ui.add(
                        egui::Label::new(RichText::new(copy).size(11.5).color(theme_muted()))
                            .wrap(),
                    );
                }
            },
        );
        let (close_rect, close_response) = ui.allocate_exact_size(
            egui::vec2(close_size, close_size),
            if closable {
                Sense::click()
            } else {
                Sense::hover()
            },
        );
        let close_hovered = closable && close_response.hovered();
        let close_painter = ui.painter_at(close_rect);
        if close_hovered {
            close_painter.rect(
                close_rect,
                CornerRadius::same(7),
                theme_hover_bg(),
                Stroke::new(1.0, theme_row_hover_border()),
                StrokeKind::Inside,
            );
        }
        let close_color = if !closable {
            theme_muted().gamma_multiply(0.5)
        } else if close_hovered {
            theme_text()
        } else {
            theme_muted()
        };
        draw_viewer_icon(
            &close_painter,
            ViewerIcon::Close,
            close_rect.center(),
            close_color,
            17.0,
        );
        if closable {
            let response = close_response
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text("Close");
            if response.clicked() {
                close_clicked = true;
            }
        }
    });
    close_clicked
}

fn modal_button(ui: &mut Ui, label: &str, kind: ModalButtonKind, enabled: bool) -> bool {
    tauri_button(
        ui,
        label,
        kind,
        enabled,
        ButtonSize::Regular,
        ButtonIcon::None,
        0.0,
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ButtonSize {
    Regular,
    Small,
    Large,
    Subtle,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ButtonIcon {
    None,
    Play,
    Stop,
    ArrowRight,
    Plus,
    Refresh,
    Trash,
    Copy,
    Key,
    Save,
    X,
}

fn tauri_button(
    ui: &mut Ui,
    label: &str,
    kind: ModalButtonKind,
    enabled: bool,
    size: ButtonSize,
    icon: ButtonIcon,
    min_width: f32,
) -> bool {
    let text_only = matches!(kind, ModalButtonKind::Text | ModalButtonKind::TextDanger);
    let (height, pad_x, font_size, radius, gap, icon_size) = if text_only {
        (28.0, 2.0, 11.5, 7, 6.0, 14.0)
    } else {
        match size {
            ButtonSize::Regular => (40.0, 16.0, 13.0, 9, 8.0, 16.0),
            ButtonSize::Small => (34.0, 12.0, 11.5, 8, 6.0, 14.0),
            ButtonSize::Large => (44.0, 23.0, 13.5, 9, 8.0, 17.0),
            ButtonSize::Subtle => (24.0, 7.0, 10.0, 5, 4.0, 12.0),
        }
    };
    let font = if size == ButtonSize::Subtle && !text_only {
        regular_font(font_size)
    } else {
        semibold_font(font_size)
    };
    let measure_color = if enabled {
        Color32::WHITE
    } else {
        theme_muted()
    };
    let measured = ui
        .painter()
        .layout_no_wrap(label.to_string(), font.clone(), measure_color);
    let has_icon = icon != ButtonIcon::None;
    let icon_space = if has_icon { icon_size + gap } else { 0.0 };
    let width = if text_only {
        (measured.size().x + icon_space + 6.0).max(min_width)
    } else {
        (measured.size().x + icon_space + pad_x * 2.0)
            .max(min_width)
            .max(46.0)
    };
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(width, height),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let hovered = enabled && response.hovered();
    let pressed = enabled && response.is_pointer_button_down_on();
    let opacity = if enabled { 1.0 } else { 0.52 };
    let shift = if pressed { 1.0 } else { 0.0 };
    let draw_rect = rect.translate(egui::vec2(0.0, shift));
    let painter = ui.painter_at(rect.expand(32.0));
    let text_color = match kind {
        ModalButtonKind::Primary => {
            Color32::from_rgba_unmultiplied(255, 255, 255, if enabled { 255 } else { 132 })
        }
        ModalButtonKind::Secondary => {
            if !enabled {
                if size == ButtonSize::Subtle {
                    theme_muted()
                } else {
                    theme_muted().gamma_multiply(0.52)
                }
            } else if hovered {
                theme_text()
            } else {
                theme_text_soft()
            }
        }
        ModalButtonKind::Danger => {
            if enabled {
                theme_modal_danger_text()
            } else {
                theme_modal_danger_text().gamma_multiply(0.52)
            }
        }
        ModalButtonKind::Text | ModalButtonKind::TextDanger => {
            if !enabled {
                theme_muted_2()
            } else if hovered {
                match kind {
                    ModalButtonKind::TextDanger => theme_red(),
                    _ => theme_accent_text_strong(),
                }
            } else if matches!(kind, ModalButtonKind::TextDanger) {
                theme_red_text()
            } else {
                theme_accent_text()
            }
        }
    };
    if !text_only {
        match kind {
            ModalButtonKind::Primary => {
                let (top, bottom) = if hovered {
                    (
                        Color32::from_rgb(44, 145, 255),
                        Color32::from_rgb(8, 115, 245),
                    )
                } else {
                    (
                        Color32::from_rgb(20, 131, 255),
                        Color32::from_rgb(0, 104, 234),
                    )
                };
                if enabled {
                    let shadow = egui::epaint::Shadow {
                        offset: [0, if hovered { 10 } else { 8 }],
                        blur: if hovered { 26 } else { 22 },
                        spread: 0,
                        color: if hovered {
                            Color32::from_rgba_unmultiplied(0, 100, 240, 77)
                        } else {
                            Color32::from_rgba_unmultiplied(0, 91, 220, 56)
                        },
                    };
                    painter.add(shadow.as_shape(draw_rect, CornerRadius::same(radius)));
                }
                paint_primary_gradient(
                    &painter,
                    draw_rect,
                    radius,
                    top.gamma_multiply(opacity),
                    bottom.gamma_multiply(opacity),
                    Color32::from_rgba_unmultiplied(90, 164, 255, (128.0 * opacity) as u8),
                );
                if enabled {
                    let inset = egui::Rect::from_min_max(
                        egui::pos2(draw_rect.left() + radius as f32, draw_rect.top() + 1.5),
                        egui::pos2(draw_rect.right() - radius as f32, draw_rect.top() + 1.5),
                    );
                    painter.line_segment(
                        [inset.left_center(), inset.right_center()],
                        Stroke::new(
                            1.0,
                            Color32::from_rgba_unmultiplied(
                                255,
                                255,
                                255,
                                if hovered { 51 } else { 46 },
                            ),
                        ),
                    );
                }
            }
            ModalButtonKind::Secondary => {
                if size == ButtonSize::Subtle {
                    let fill = if hovered {
                        Color32::from_rgba_unmultiplied(15, 23, 42, 18)
                    } else {
                        Color32::from_rgba_unmultiplied(15, 23, 42, 8)
                    }
                    .gamma_multiply(opacity);
                    painter.rect(
                        draw_rect,
                        CornerRadius::same(radius),
                        fill,
                        Stroke::new(
                            1.0,
                            Color32::from_rgba_unmultiplied(15, 23, 42, 31).gamma_multiply(opacity),
                        ),
                        StrokeKind::Inside,
                    );
                } else {
                    let fill = if hovered {
                        theme_secondary_hover()
                    } else {
                        theme_secondary_bg()
                    }
                    .gamma_multiply(opacity);
                    let border = if hovered {
                        theme_secondary_hover_border()
                    } else {
                        theme_secondary_border()
                    }
                    .gamma_multiply(opacity);
                    painter.rect(
                        draw_rect,
                        CornerRadius::same(radius),
                        fill,
                        Stroke::new(1.0, border),
                        StrokeKind::Inside,
                    );
                }
            }
            ModalButtonKind::Danger => {
                let fill = if hovered {
                    Color32::from_rgba_unmultiplied(224, 79, 95, 54)
                } else {
                    Color32::from_rgba_unmultiplied(192, 48, 66, 33)
                }
                .gamma_multiply(opacity);
                painter.rect(
                    draw_rect,
                    CornerRadius::same(radius),
                    fill,
                    Stroke::new(
                        1.0,
                        Color32::from_rgba_unmultiplied(224, 79, 95, (82.0 * opacity) as u8),
                    ),
                    StrokeKind::Inside,
                );
            }
            ModalButtonKind::Text | ModalButtonKind::TextDanger => unreachable!(),
        }
    }
    let galley = painter.layout_no_wrap(label.to_string(), font, text_color);
    let text_width = galley.size().x;
    let content_width = text_width + icon_space;
    let start_x = draw_rect.center().x - content_width / 2.0;
    if icon == ButtonIcon::ArrowRight && has_icon {
        painter.galley(
            egui::pos2(start_x, draw_rect.center().y - galley.size().y / 2.0),
            galley,
            text_color,
        );
        draw_button_icon(
            &painter,
            icon,
            egui::pos2(
                start_x + text_width + gap + icon_size / 2.0,
                draw_rect.center().y,
            ),
            text_color,
            icon_size,
        );
    } else {
        if has_icon {
            draw_button_icon(
                &painter,
                icon,
                egui::pos2(start_x + icon_size / 2.0, draw_rect.center().y),
                text_color,
                icon_size,
            );
        }
        painter.galley(
            egui::pos2(
                start_x + icon_space,
                draw_rect.center().y - galley.size().y / 2.0,
            ),
            galley,
            text_color,
        );
    }
    if enabled {
        response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
    } else {
        false
    }
}

fn paint_primary_gradient(
    painter: &egui::Painter,
    rect: egui::Rect,
    radius: u8,
    top: Color32,
    bottom: Color32,
    border: Color32,
) {
    if top.a() < 255 || bottom.a() < 255 {
        painter.rect(
            rect,
            CornerRadius::same(radius),
            bottom,
            Stroke::new(1.0, border),
            StrokeKind::Inside,
        );
        return;
    }
    painter.rect_filled(rect, CornerRadius::same(radius), bottom);
    let bands = 18;
    for index in 0..bands {
        let t = (index as f32 + 0.5) / bands as f32;
        let color = Color32::from_rgb(
            (top.r() as f32 + (bottom.r() as f32 - top.r() as f32) * t).round() as u8,
            (top.g() as f32 + (bottom.g() as f32 - top.g() as f32) * t).round() as u8,
            (top.b() as f32 + (bottom.b() as f32 - top.b() as f32) * t).round() as u8,
        );
        let y0 = rect.top() + rect.height() * index as f32 / bands as f32;
        let y1 = rect.top() + rect.height() * (index + 1) as f32 / bands as f32;
        let band =
            egui::Rect::from_min_max(egui::pos2(rect.left(), y0), egui::pos2(rect.right(), y1));
        let cr = if index == 0 {
            CornerRadius {
                nw: radius,
                ne: radius,
                sw: 0,
                se: 0,
            }
        } else if index == bands - 1 {
            CornerRadius {
                nw: 0,
                ne: 0,
                sw: radius,
                se: radius,
            }
        } else {
            CornerRadius::ZERO
        };
        painter.rect_filled(band, cr, color);
    }
    painter.rect_stroke(
        rect,
        CornerRadius::same(radius),
        Stroke::new(1.0, border),
        StrokeKind::Inside,
    );
}

fn draw_button_icon(
    painter: &egui::Painter,
    icon: ButtonIcon,
    center: egui::Pos2,
    color: Color32,
    size: f32,
) {
    let lucide = match icon {
        ButtonIcon::None => return,
        ButtonIcon::Play => LucideIcon::Play,
        ButtonIcon::Stop => LucideIcon::Square,
        ButtonIcon::ArrowRight => LucideIcon::ArrowRight,
        ButtonIcon::Plus => LucideIcon::Plus,
        ButtonIcon::Refresh => LucideIcon::RefreshCw,
        ButtonIcon::Trash => LucideIcon::Trash2,
        ButtonIcon::Copy => LucideIcon::Copy,
        ButtonIcon::Key => LucideIcon::KeyRound,
        ButtonIcon::Save => LucideIcon::Save,
        ButtonIcon::X => LucideIcon::X,
    };
    lucide.draw(painter, center, color, size);
}
fn modal_field_label(ui: &mut Ui, label: &str) {
    ui.label(RichText::new(label).size(11.0).color(theme_muted()));
    ui.add_space(1.0);
}

fn modal_form_error(ui: &mut Ui, message: &str) {
    egui::Frame::new()
        .fill(Color32::from_rgba_unmultiplied(192, 48, 66, 33))
        .stroke(Stroke::new(
            1.0,
            Color32::from_rgba_unmultiplied(224, 79, 95, 82),
        ))
        .corner_radius(CornerRadius::same(7))
        .inner_margin(Margin::symmetric(10, 8))
        .show(ui, |ui| {
            let width = ui.available_width();
            ui.set_width(width);
            ui.add(
                egui::Label::new(
                    RichText::new(message)
                        .size(11.0)
                        .color(theme_modal_danger_text()),
                )
                .wrap(),
            );
        });
}

fn modal_error_text(ui: &mut Ui, message: &str) {
    let width = ui.available_width();
    ui.allocate_ui_with_layout(egui::vec2(width, 0.0), Layout::top_down(Align::Min), |ui| {
        ui.set_width(width);
        ui.add(
            egui::Label::new(
                RichText::new(message)
                    .size(11.0)
                    .color(theme_modal_danger_text()),
            )
            .wrap(),
        );
    });
}

fn settings_card(
    ui: &mut Ui,
    icon: SettingsIcon,
    title: &str,
    description: &str,
    add: impl FnOnce(&mut Ui),
) {
    egui::Frame::new()
        .fill(theme_panel())
        .stroke(Stroke::new(1.0, theme_border()))
        .corner_radius(CornerRadius::same(13))
        .inner_margin(Margin::same(18))
        .show(ui, |ui| {
            let inner_width = ui.available_width();
            ui.set_width(inner_width);
            ui.set_max_width(inner_width);
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(egui::vec2(37.0, 37.0), Sense::hover());
                let painter = ui.painter_at(rect);
                painter.rect(
                    rect,
                    CornerRadius::same(9),
                    Color32::from_rgba_unmultiplied(0, 113, 255, 23),
                    Stroke::new(1.0, Color32::from_rgba_unmultiplied(0, 113, 255, 43)),
                    StrokeKind::Inside,
                );
                draw_settings_icon(&painter, icon, rect.center(), theme_accent_text(), 19.0);
                ui.add_space(4.0);
                let text_width = (inner_width - 37.0 - 12.0).max(80.0);
                ui.allocate_ui_with_layout(
                    egui::vec2(text_width, 0.0),
                    Layout::top_down(Align::Min),
                    |ui| {
                        ui.set_width(text_width);
                        ui.set_max_width(text_width);
                        ui.label(
                            RichText::new(title)
                                .size(15.0)
                                .strong()
                                .family(semibold_family())
                                .color(theme_text()),
                        );
                        ui.add(
                            egui::Label::new(
                                RichText::new(description).size(10.5).color(theme_muted_2()),
                            )
                            .wrap(),
                        );
                    },
                );
            });
            ui.add_space(10.0);
            ui.separator();
            ui.add_space(8.0);
            add(ui);
        });
}

fn draw_settings_icon(
    painter: &egui::Painter,
    icon: SettingsIcon,
    center: egui::Pos2,
    color: Color32,
    size: f32,
) {
    let lucide = match icon {
        SettingsIcon::Key => LucideIcon::KeyRound,
        SettingsIcon::Network => LucideIcon::Network,
        SettingsIcon::Sliders => LucideIcon::SlidersHorizontal,
        SettingsIcon::Info => LucideIcon::Info,
        SettingsIcon::Shield => LucideIcon::ShieldCheck,
    };
    lucide.draw(painter, center, color, size);
}
fn settings_row(ui: &mut Ui, title: &str, description: &str, add_control: impl FnOnce(&mut Ui)) {
    let total = ui.available_width();
    let label_width = (total * 0.34).clamp(105.0, 240.0);
    ui.horizontal_top(|ui| {
        ui.allocate_ui_with_layout(
            egui::vec2(label_width, 0.0),
            Layout::top_down(Align::Min),
            |ui| {
                ui.set_width(label_width);
                ui.label(
                    RichText::new(title)
                        .size(11.5)
                        .strong()
                        .family(semibold_family())
                        .color(theme_text()),
                );
                if !description.is_empty() {
                    ui.label(RichText::new(description).size(10.0).color(theme_muted_2()));
                }
            },
        );
        ui.add_space(10.0);
        let control_width = (total - label_width - 10.0).max(80.0);
        ui.allocate_ui_with_layout(
            egui::vec2(control_width, 0.0),
            Layout::top_down(Align::Min),
            |ui| {
                ui.set_width(control_width);
                add_control(ui);
            },
        );
    });
    ui.add_space(10.0);
}

fn settings_switch_row(ui: &mut Ui, title: &str, description: &str, checked: &mut bool) {
    let total = ui.available_width();
    let label_width = (total * 0.62).clamp(130.0, 300.0);
    ui.horizontal_top(|ui| {
        ui.allocate_ui_with_layout(
            egui::vec2(label_width, 0.0),
            Layout::top_down(Align::Min),
            |ui| {
                ui.set_width(label_width);
                ui.label(
                    RichText::new(title)
                        .size(11.5)
                        .strong()
                        .family(semibold_family())
                        .color(theme_text()),
                );
                if !description.is_empty() {
                    ui.label(RichText::new(description).size(10.0).color(theme_muted_2()));
                }
            },
        );
        ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
            toggle_switch(ui, checked);
        });
    });
    ui.add_space(10.0);
}

fn settings_callout(ui: &mut Ui, icon: SettingsIcon, title: &str, text: &str) {
    egui::Frame::new()
        .fill(Color32::from_rgba_unmultiplied(0, 113, 255, 13))
        .stroke(Stroke::new(
            1.0,
            Color32::from_rgba_unmultiplied(0, 113, 255, 31),
        ))
        .corner_radius(CornerRadius::same(9))
        .inner_margin(Margin::same(11))
        .show(ui, |ui| {
            let inner_width = ui.available_width();
            ui.set_width(inner_width);
            ui.set_max_width(inner_width);
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(egui::vec2(20.0, 20.0), Sense::hover());
                draw_settings_icon(
                    &ui.painter_at(rect),
                    icon,
                    rect.center(),
                    theme_accent_text(),
                    16.0,
                );
                ui.add_space(2.0);
                let text_width = (inner_width - 20.0 - 10.0).max(80.0);
                ui.allocate_ui_with_layout(
                    egui::vec2(text_width, 0.0),
                    Layout::top_down(Align::Min),
                    |ui| {
                        ui.set_width(text_width);
                        ui.set_max_width(text_width);
                        ui.label(
                            RichText::new(title)
                                .size(10.5)
                                .strong()
                                .family(semibold_family())
                                .color(theme_accent_text_strong()),
                        );
                        ui.add(
                            egui::Label::new(RichText::new(text).size(9.5).color(theme_muted()))
                                .wrap(),
                        );
                    },
                );
            });
        });
}

fn about_fact(ui: &mut Ui, label: &str, value: &str, width: f32) {
    egui::Frame::new()
        .fill(theme_inset_bg())
        .stroke(Stroke::new(1.0, theme_border()))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::same(10))
        .show(ui, |ui| {
            ui.set_width((width - 20.0).max(40.0));
            ui.label(
                RichText::new(label.to_uppercase())
                    .size(9.0)
                    .color(theme_muted()),
            );
            ui.label(
                RichText::new(value)
                    .size(11.5)
                    .strong()
                    .family(semibold_family())
                    .color(theme_text_soft()),
            );
        });
}

fn flat_section(ui: &mut Ui, kicker: &str, add: impl FnOnce(&mut Ui)) {
    ui.label(
        RichText::new(kicker)
            .size(9.5)
            .strong()
            .family(semibold_family())
            .color(theme_muted()),
    );
    ui.add_space(4.0);
    add(ui);
}

fn tab_button(ui: &mut Ui, tab: HomeTab, active: bool) -> bool {
    let label = match tab {
        HomeTab::Saved => "Saved",
        HomeTab::Recent => "Recent",
        HomeTab::Relay => "Relay",
    };
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), semibold_font(11.5), theme_text());
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(galley.size().x + 15.0 + 6.0 + 22.0, 35.0),
        Sense::click(),
    );
    let hovered = response.hovered();
    let painter = ui.painter_at(rect);
    let text_color = if active {
        theme_text()
    } else if hovered {
        theme_text_soft()
    } else {
        theme_muted()
    };
    let galley = painter.layout_no_wrap(label.to_string(), semibold_font(11.5), text_color);
    let content_width = 15.0 + 6.0 + galley.size().x;
    let start_x = rect.center().x - content_width / 2.0;
    let icon_center = egui::pos2(start_x + 7.5, rect.center().y - 1.0);
    let icon_color = text_color;
    let icon = match tab {
        HomeTab::Saved => LucideIcon::BookUser,
        HomeTab::Recent => LucideIcon::History,
        HomeTab::Relay => LucideIcon::Globe,
    };
    icon.draw(&painter, icon_center, icon_color, 15.0);
    painter.galley(
        egui::pos2(
            start_x + 15.0 + 6.0,
            rect.center().y - galley.size().y / 2.0 - 1.0,
        ),
        galley,
        text_color,
    );
    if active {
        let underline = egui::Rect::from_min_size(
            egui::pos2(rect.left() + 10.0, rect.bottom() - 2.0),
            egui::vec2((rect.width() - 20.0).max(1.0), 2.0),
        );
        painter.rect_filled(underline, CornerRadius::same(2), theme_accent());
    }
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

#[derive(Clone, Copy)]
enum NavIcon {
    Monitor,
    Folder,
    BookUser,
    Settings,
}

fn sidebar_nav_item(ui: &mut Ui, icon: NavIcon, label: &str, active: bool) -> bool {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, 42.0), Sense::click());
    let hovered = response.hovered();
    let fill = if active {
        theme_nav_active()
    } else if hovered {
        theme_surface_hover()
    } else {
        Color32::TRANSPARENT
    };
    let stroke = if active {
        Stroke::new(1.0, theme_nav_stroke())
    } else {
        Stroke::NONE
    };
    let painter = ui.painter_at(rect);
    painter.rect(
        rect,
        CornerRadius::same(10),
        fill,
        stroke,
        StrokeKind::Inside,
    );
    let icon_center = egui::pos2(rect.left() + 20.5, rect.center().y);
    let icon_color = if active {
        theme_accent_text()
    } else if hovered {
        theme_text_soft()
    } else {
        theme_muted()
    };
    draw_nav_icon(
        &painter,
        icon,
        icon_center,
        icon_color,
        if active { 2.2 } else { 1.8 },
    );
    painter.text(
        egui::pos2(rect.left() + 40.5, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        medium_font(13.5),
        if active || hovered {
            theme_text()
        } else {
            theme_text_soft()
        },
    );
    if active {
        let bar = egui::Rect::from_center_size(
            egui::pos2(rect.right() - 13.0, rect.center().y),
            egui::vec2(3.0, 17.0),
        );
        painter.rect_filled(bar, CornerRadius::same(2), theme_accent());
    }
    response.clicked()
}

fn draw_nav_icon(
    painter: &egui::Painter,
    icon: NavIcon,
    center: egui::Pos2,
    color: Color32,
    stroke_width: f32,
) {
    let lucide = match icon {
        NavIcon::Monitor => LucideIcon::Monitor,
        NavIcon::Folder => LucideIcon::FolderOpen,
        NavIcon::BookUser => LucideIcon::BookUser,
        NavIcon::Settings => LucideIcon::Settings,
    };
    lucide.draw_stroked(painter, center, color, 19.0, stroke_width);
}
fn draw_wifi_icon(painter: &egui::Painter, center: egui::Pos2, color: Color32) {
    LucideIcon::Wifi.draw(painter, center, color, 15.0);
}

fn sidebar_update_link(ui: &mut Ui) -> bool {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, 36.0), Sense::click());
    let hovered = response.hovered();
    let painter = ui.painter_at(rect);
    if hovered {
        painter.rect_filled(rect, CornerRadius::same(8), theme_hover_bg());
    }
    let center = egui::pos2(rect.left() + 20.0, rect.center().y);
    LucideIcon::RefreshCw.draw(
        &painter,
        center,
        if hovered {
            theme_text()
        } else {
            theme_accent_text()
        },
        17.0,
    );
    painter.text(
        egui::pos2(rect.left() + 37.0, rect.center().y),
        Align2::LEFT_CENTER,
        "Check & install update",
        regular_font(12.0),
        if hovered {
            theme_text()
        } else {
            theme_accent_text()
        },
    );
    response
        .on_hover_text("Check GitHub and install the newest rDesk release in one click")
        .clicked()
}

fn status_dot(ui: &mut Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), Sense::hover());
    ui.painter().circle_filled(rect.center(), 4.0, color);
}

#[derive(Clone, Copy)]
enum AddressEmptyIcon {
    BookUser,
    Search,
}

fn draw_book_user_icon(painter: &egui::Painter, center: egui::Pos2, color: Color32, size: f32) {
    LucideIcon::BookUser.draw(painter, center, color, size);
}
fn draw_search_icon(painter: &egui::Painter, center: egui::Pos2, color: Color32, size: f32) {
    LucideIcon::Search.draw(painter, center, color, size);
}
fn address_empty_state(ui: &mut Ui, icon: AddressEmptyIcon, title: &str, body: &str) {
    ui.allocate_ui_with_layout(
        egui::vec2(ui.available_width(), 210.0),
        Layout::top_down(Align::Center),
        |ui| {
            ui.add_space(38.0);
            let (icon_rect, _) = ui.allocate_exact_size(egui::vec2(24.0, 24.0), Sense::hover());
            match icon {
                AddressEmptyIcon::BookUser => {
                    draw_book_user_icon(
                        &ui.painter_at(icon_rect),
                        icon_rect.center(),
                        theme_muted(),
                        24.0,
                    );
                }
                AddressEmptyIcon::Search => {
                    draw_search_icon(
                        &ui.painter_at(icon_rect),
                        icon_rect.center(),
                        theme_muted(),
                        24.0,
                    );
                }
            }
            ui.add_space(7.0);
            ui.label(
                RichText::new(title)
                    .size(12.0)
                    .strong()
                    .family(semibold_family())
                    .color(theme_muted()),
            );
            ui.add_space(2.0);
            ui.allocate_ui_with_layout(
                egui::vec2(270.0_f32.min(ui.available_width()), 0.0),
                Layout::top_down(Align::Center),
                |ui| {
                    ui.add(
                        egui::Label::new(RichText::new(body).size(10.5).color(theme_muted()))
                            .wrap(),
                    );
                },
            );
        },
    );
}

fn home_empty_state(ui: &mut Ui, icon: LucideIcon, title: &str, body: &str) {
    ui.allocate_ui_with_layout(
        egui::vec2(ui.available_width(), 210.0),
        Layout::top_down(Align::Center),
        |ui| {
            ui.add_space(52.0);
            let (icon_rect, _) = ui.allocate_exact_size(egui::vec2(24.0, 24.0), Sense::hover());
            icon.draw(
                &ui.painter_at(icon_rect),
                icon_rect.center(),
                theme_muted_2(),
                24.0,
            );
            ui.add_space(7.0);
            ui.label(
                RichText::new(title)
                    .size(12.0)
                    .strong()
                    .family(semibold_family())
                    .color(theme_muted()),
            );
            ui.add_space(2.0);
            ui.allocate_ui_with_layout(
                egui::vec2(270.0_f32.min(ui.available_width()), 0.0),
                Layout::top_down(Align::Center),
                |ui| {
                    ui.add(
                        egui::Label::new(RichText::new(body).size(10.5).color(theme_muted_2()))
                            .wrap(),
                    );
                },
            );
        },
    );
}

fn relative_time(timestamp_ms: u64) -> String {
    let seconds = util::now_ms().saturating_sub(timestamp_ms) / 1000;
    if seconds < 60 {
        "just now".to_string()
    } else if seconds < 3600 {
        format!("{} min ago", seconds / 60)
    } else if seconds < 86_400 {
        format!("{} hr ago", seconds / 3600)
    } else {
        let days = seconds / 86_400;
        if days == 1 {
            "yesterday".to_string()
        } else {
            format!("{days} days ago")
        }
    }
}

enum UiIcon {
    Eye(bool),
    Copy,
    Edit,
    Refresh,
    Delete,
    Search,
}

fn ui_icon_button(ui: &mut Ui, icon: UiIcon, tooltip: &str) -> bool {
    ui_icon_button_styled(ui, icon, tooltip, false)
}

fn ui_icon_button_danger(ui: &mut Ui, icon: UiIcon, tooltip: &str) -> bool {
    ui_icon_button_styled(ui, icon, tooltip, true)
}

fn ui_icon_button_styled(ui: &mut Ui, icon: UiIcon, tooltip: &str, danger: bool) -> bool {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(31.0, 31.0), Sense::click());
    let hovered = response.hovered();
    let painter = ui.painter_at(rect);
    if hovered {
        if danger {
            painter.rect(
                rect,
                CornerRadius::same(7),
                Color32::from_rgba_unmultiplied(192, 48, 66, 33),
                Stroke::new(1.0, Color32::from_rgba_unmultiplied(224, 79, 95, 82)),
                StrokeKind::Inside,
            );
        } else {
            painter.rect(
                rect,
                CornerRadius::same(7),
                theme_hover_bg(),
                Stroke::new(1.0, theme_row_hover_border()),
                StrokeKind::Inside,
            );
        }
    }
    let color = if danger {
        if hovered {
            theme_red_text()
        } else {
            theme_red_text().gamma_multiply(0.85)
        }
    } else if hovered {
        theme_text()
    } else {
        theme_muted()
    };
    draw_ui_icon(&painter, icon, rect.center(), color, 16.0);
    response.on_hover_text(tooltip).clicked()
}

fn draw_ui_icon(
    painter: &egui::Painter,
    icon: UiIcon,
    center: egui::Pos2,
    color: Color32,
    size: f32,
) {
    let lucide = match icon {
        UiIcon::Eye(shown) => {
            if shown {
                LucideIcon::EyeOff
            } else {
                LucideIcon::Eye
            }
        }
        UiIcon::Copy => LucideIcon::Copy,
        UiIcon::Edit => LucideIcon::Pencil,
        UiIcon::Refresh => LucideIcon::RefreshCw,
        UiIcon::Delete => LucideIcon::Trash2,
        UiIcon::Search => LucideIcon::Search,
    };
    lucide.draw(painter, center, color, size);
}
fn toggle_switch(ui: &mut Ui, checked: &mut bool) -> bool {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(40.0, 22.0), Sense::click());
    let clicked = response.clicked();
    if clicked {
        *checked = !*checked;
    }
    let on = *checked;
    let painter = ui.painter_at(rect);
    let fill = if on {
        Color32::from_rgb(0, 104, 232) // on gradient #1e88ff -> #0068e8
    } else {
        Color32::from_rgb(197, 208, 220) // --switch-bg #c5d0dc
    };
    let border = if on {
        Color32::from_rgb(56, 141, 255) // #388dff
    } else {
        Color32::from_rgb(167, 181, 198) // --switch-border #a7b5c6
    };
    painter.rect(
        rect,
        CornerRadius::same(11),
        fill,
        Stroke::new(1.0, border),
        StrokeKind::Inside,
    );
    let knob_x = if on {
        rect.right() - 11.0
    } else {
        rect.left() + 11.0
    };
    let thumb = if on {
        theme_text()
    } else {
        Color32::from_rgb(244, 247, 250) // --switch-thumb #f4f7fa
    };
    painter.circle_filled(egui::pos2(knob_x, rect.center().y), 7.6, thumb);
    let _ = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    clicked
}

fn device_status_chip(ui: &mut Ui, connected: bool, running: bool) {
    let (text, color) = if connected {
        ("In session", theme_amber())
    } else if running {
        ("Online", theme_green())
    } else {
        ("Offline", theme_muted())
    };
    egui::Frame::new()
        .fill(theme_inset_bg())
        .stroke(Stroke::new(1.0, color))
        .corner_radius(CornerRadius::same(9))
        .inner_margin(Margin::symmetric(8, 4))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                let (dot, _) = ui.allocate_exact_size(egui::vec2(6.0, 6.0), Sense::hover());
                ui.painter().circle_filled(dot.center(), 3.0, color);
                ui.label(
                    RichText::new(text)
                        .size(10.0)
                        .strong()
                        .family(semibold_family())
                        .color(color),
                );
            });
        });
}

fn logo(ui: &mut Ui, size: f32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(size, size), Sense::hover());
    draw_logo_mark(&ui.painter_at(rect), rect, theme_accent());
}

fn target_host_id(raw: &str) -> String {
    let trimmed = raw.trim();
    let candidate = if trimmed
        .get(..6)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("relay:"))
    {
        &trimmed[6..]
    } else {
        trimmed
    };
    util::normalize_id(candidate).unwrap_or_default()
}

fn format_id(id: &str) -> String {
    let compact: String = id.chars().filter(|ch| ch.is_ascii_digit()).collect();
    if compact.len() == 9 {
        format!("{} {} {}", &compact[0..3], &compact[3..6], &compact[6..9])
    } else if compact.is_empty() {
        id.to_string()
    } else {
        compact
    }
}

fn format_code(code: &str) -> String {
    if code.len() == 6 {
        format!("{} {}", &code[..3], &code[3..])
    } else {
        code.to_string()
    }
}

fn hidden_hotkey_key(event: &egui::Event) -> Option<egui::Key> {
    let egui::Event::Key {
        key,
        physical_key,
        modifiers,
        ..
    } = event
    else {
        return None;
    };
    if !modifiers.ctrl || !modifiers.shift || !modifiers.alt || modifiers.mac_cmd {
        return None;
    }
    let chosen = physical_key.unwrap_or(*key);
    matches!(chosen, egui::Key::M | egui::Key::R | egui::Key::V).then_some(chosen)
}

fn parse_version(value: &str) -> Vec<u64> {
    value
        .trim()
        .trim_start_matches(['v', 'V'])
        .split(|ch: char| !ch.is_ascii_digit())
        .filter(|part| !part.is_empty())
        .take(3)
        .filter_map(|part| part.parse().ok())
        .collect()
}

fn is_older_version(version: &str, current: &str) -> bool {
    let left = parse_version(version);
    let right = parse_version(current);
    if left.is_empty() || right.is_empty() {
        return false;
    }
    for index in 0..3 {
        let a = left.get(index).copied().unwrap_or(0);
        let b = right.get(index).copied().unwrap_or(0);
        if a != b {
            return a < b;
        }
    }
    false
}

fn device_needs_update(device: &RelayDevice) -> bool {
    !device.version.trim().is_empty() && is_older_version(&device.version, rdesk_core::APP_VERSION)
}

fn monitor_label(monitor: &Monitor) -> String {
    format!(
        "Display {}{} ({}×{})",
        monitor.index + 1,
        if monitor.primary { " · Primary" } else { "" },
        monitor.width,
        monitor.height
    )
}

fn display_label(display: &rdesk_core::protocol::DisplayInfo) -> String {
    if display.index == capture::ALL_MONITORS_INDEX {
        format!("All displays ({}×{})", display.width, display.height)
    } else {
        format!(
            "Display {}{} ({}×{})",
            display.index + 1,
            if display.primary { " · Primary" } else { "" },
            display.width,
            display.height
        )
    }
}

fn fit_rect(area: egui::Rect, remote_width: f32, remote_height: f32) -> egui::Rect {
    let rw = remote_width.max(1.0);
    let rh = remote_height.max(1.0);
    let scale = (area.width() / rw).min(area.height() / rh);
    let size = egui::vec2(rw * scale, rh * scale);
    egui::Rect::from_center_size(area.center(), size)
}

fn normalize_pointer(pos: egui::Pos2, rect: egui::Rect) -> (f32, f32) {
    let x = ((pos.x - rect.left()) / rect.width().max(1.0)).clamp(0.0, 1.0);
    let y = ((pos.y - rect.top()) / rect.height().max(1.0)).clamp(0.0, 1.0);
    (x, y)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key_event(key: egui::Key, modifiers: egui::Modifiers) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    #[test]
    fn hidden_shortcuts_require_ctrl_shift_and_alt() {
        let all = egui::Modifiers {
            alt: true,
            ctrl: true,
            shift: true,
            mac_cmd: false,
            command: true,
        };
        assert_eq!(
            hidden_hotkey_key(&key_event(egui::Key::R, all)),
            Some(egui::Key::R)
        );
        assert_eq!(
            hidden_hotkey_key(&key_event(egui::Key::M, all)),
            Some(egui::Key::M)
        );
        assert_eq!(
            hidden_hotkey_key(&key_event(egui::Key::V, all)),
            Some(egui::Key::V)
        );
        let missing_shift = egui::Modifiers {
            shift: false,
            ..all
        };
        assert_eq!(
            hidden_hotkey_key(&key_event(egui::Key::R, missing_shift)),
            None
        );
        assert_eq!(hidden_hotkey_key(&key_event(egui::Key::A, all)), None);
    }

    #[test]
    fn viewer_version_and_rate_formatting() {
        assert_eq!(format_app_version("0.4.55"), "v0.4.55");
        assert_eq!(format_app_version("1.0.123"), "build 123");
        assert_eq!(version_health("0.3.9", "0.4.55"), VersionHealth::Danger);
        assert_eq!(version_health("0.4.54", "0.4.55"), VersionHealth::Warning);
        assert_eq!(version_health("0.4.55", "0.4.55"), VersionHealth::Current);
        assert_eq!(format_rate(0.0), "0 Mbps");
        assert_eq!(format_rate(750.0), "750 Kbps");
        assert_eq!(format_rate(2300.0), "2.3 Mbps");
        assert_eq!(format_rate(12500.0), "13 Mbps");
        assert_eq!(format_resolution(1600, 900), "1600 × 900");
        assert_eq!(format_resolution(0, 0), "—");
    }

    #[test]
    fn relay_update_compares_versions_numerically() {
        assert!(is_older_version("0.4.9", "0.4.10"));
        assert!(is_older_version("v0.4.43", "0.4.44"));
        assert!(!is_older_version("0.4.44", "0.4.44"));
        assert!(!is_older_version("0.5.0", "0.4.99"));
        assert!(!is_older_version("", "0.4.44"));
        assert!(parse_version("v1.2.3-beta").starts_with(&[1, 2, 3]));
    }
}
