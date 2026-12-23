//! Native UI for the pure-Rust rDesk app.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, Layout, Margin, RichText, Sense, Stroke,
    StrokeKind, Ui,
};
use tokio::sync::mpsc;

use rdesk_core::capture::{self, Monitor};
use rdesk_core::events::{HostIndicatorUpdate, HostStatusUpdate};
use rdesk_core::ipc::{ServiceStatus, UiConfig};
use rdesk_core::protocol::{ClientMsg, FileEntry, Mods, MouseButton};
use rdesk_core::relay::RelayDevice;
use rdesk_core::util;

use crate::buffers::BufferPool;
use crate::config::{self, AddressEntry, Config, SavedPlace};
use crate::frames;
use crate::host::{HostEvent, HostHandle, HostLaunch};
use crate::icons::Icon as LucideIcon;
use crate::secrets::{self, SavedDevice, SavedLogin};
use crate::service::{ServiceClient, ServiceEvent};
use crate::single_instance::{InstanceHandle, InstanceMessage};
use crate::transfer::{
    self, FileTransfer, ToolMode, TransferDirection, TransferState, UploadControl,
};
use crate::tray::{TrayAction, TrayHandle, TrayStatus};
use crate::updates::{self, UpdateCheck};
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

/// The soft-light palette used across the rDesk UI.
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

fn rdesk_text_input(
    ui: &mut Ui,
    value: &mut String,
    hint: &str,
    password: bool,
    desired_width: f32,
    compact: bool,
) -> egui::Response {
    rdesk_text_input_shell(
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
fn rdesk_text_input_shell(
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

fn rdesk_text_area(ui: &mut Ui, value: &mut String, desired_rows: usize) -> egui::Response {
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

fn rdesk_combo_icon(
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

fn rdesk_combobox(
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
            .icon(rdesk_combo_icon)
            .width(w)
            .show_ui(ui, add_contents);
    });
}

fn rdesk_number_input(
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
    // rDesk uses the soft-light theme only.
    install_fonts(ctx);
    apply_theme_style(ctx, egui::Theme::Light, palette());
    apply_theme_style(ctx, egui::Theme::Dark, palette());
    ctx.set_theme(egui::ThemePreference::Light);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Home,
    Address,
    Activity,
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
    Waking,
}

enum PendingAction {
    None,
    Close,
    RetryContact,
    ConnectPassword,
    AskApproval,
    UsePassword,
    Wake,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ViewerAction {
    None,
    Close,
    ToggleViewOnlyMode,
}

struct TabAction {
    select: bool,
    close: bool,
    menu: Option<HostMenuAction>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HostMenuAction {
    ViewOnly,
    ToggleViewOnly,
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
    RestartService,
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
/// Background tabs keep a low-rate stream so switching back is instant
/// without decoding/uploading full-rate frames for a hidden session.
const BACKGROUND_STREAM_FPS: u8 = 5;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum TerminalStatus {
    Idle,
    Starting,
    Running,
    Exited,
}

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
    view_only: bool,
    mac: String,
    wake_deadline: Option<Instant>,
    wake_next_probe: Option<Instant>,
    wake_last_error: Option<String>,
    mac_rx: Option<mpsc::UnboundedReceiver<Option<String>>>,
    open_terminal: bool,
    open_files: bool,
    tool: Option<ToolMode>,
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

    fn index(self) -> usize {
        match self {
            Self::Speed => 0,
            Self::Balanced => 1,
            Self::Quality => 2,
        }
    }

    fn from_index(index: usize) -> Self {
        match index {
            0 => Self::Speed,
            1 => Self::Balanced,
            _ => Self::Quality,
        }
    }
}

fn stream_fps(background: bool, preset: ViewerPreset) -> u8 {
    if background {
        BACKGROUND_STREAM_FPS
    } else {
        preset.fps()
    }
}

fn session_is_background(active_session_id: Option<u64>, session_id: u64) -> bool {
    active_session_id != Some(session_id)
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
    view_only: bool,
    texture: Option<egui::TextureHandle>,
    frame_size: Option<(u32, u32)>,
    pending_frames: VecDeque<Vec<u8>>,
    pending_rgba: Option<(u32, u32, Vec<u8>)>,
    buffer_pool: Arc<BufferPool>,
    frame_decoder: Option<frames::FrameDecoder>,
    decode_in_flight: usize,
    decode_epoch: u64,
    canvas_rgba: Vec<u8>,
    background: bool,
    texture_dirty: bool,
    partial_mode: bool,
    cursor_overlay: bool,
    cursor_shape: String,
    video_codec: String,
    video_generation: u16,
    video_generation_frames: u64,
    video_decode_ms: f32,
    ui_prepare_ms: f32,
    video_queue: viewer::VideoQueueMetrics,
    video_keyframe_requests: u64,
    last_profile_log: Instant,
    video_empty_before: bool,
    video_fallback: bool,
    video_requested: bool,
    pending_update_task: Option<String>,
    connected_at: Instant,
    first_frame_keyframe_requested: bool,
    first_frame_jpeg_fallback_sent: bool,
    tool: Option<ToolMode>,
    displays: Vec<rdesk_core::protocol::DisplayInfo>,
    selected_display: Option<usize>,
    display_restored: bool,
    remembered_display: Option<usize>,
    display_pref_changed: bool,
    pressed_keys: HashMap<String, (String, String, Mods)>,
    pressed_buttons: HashSet<MouseButton>,
    reconnecting: bool,
    reconnect_attempts: usize,
    reconnect_after: Option<Instant>,
    latency_ms: Option<u64>,
    quality_choice: Option<ViewerPreset>,
    auto_preset: ViewerPreset,
    auto_received: u32,
    auto_dropped: u32,
    auto_decode_ms: f32,
    auto_last_change: Instant,
    auto_ceiling: usize,
    auto_next_tick: Instant,
    host_file_v2: bool,
    host_file_v3: bool,
    file_transfer_v2: bool,
    clipboard_enabled: bool,
    last_local_clipboard: Option<String>,
    last_clipboard_poll: Instant,
    secure_login: bool,
    sas_supported: bool,
    secure_desktop: bool,
    was_secure_desktop: bool,
    sign_in_open: bool,
    sign_in_focus_requested: bool,
    login_user: String,
    login_password: String,
    show_login_password: bool,
    remember_login: bool,
    login_status: Option<String>,
    has_saved_credentials: bool,
    saved_login_ref: bool,
    auto_sign_in_pending: Option<Instant>,
    saved_logins_dirty: bool,
    shell_supported: bool,
    shell_kind: String,
    terminal_open: bool,
    terminal_status: TerminalStatus,
    terminal_output: String,
    terminal_message: Option<String>,
    terminal_input: String,
    terminal_history: Vec<String>,
    terminal_history_index: Option<usize>,
    terminal_focus: bool,
    files_open: bool,
    files_path: String,
    files_home: String,
    files_drives: Vec<String>,
    files_entries: Vec<FileEntry>,
    files_error: Option<String>,
    saved_places: Vec<SavedPlace>,
    places_changed: bool,
    transfers: Vec<FileTransfer>,
    next_transfer_id: u64,
    pending_uploads: Vec<transfer::PendingUpload>,
    new_folder_open: bool,
    new_folder_name: String,
    delete_confirm: Option<FileEntry>,
    toast_request: Option<(String, bool)>,
    menu_open: bool,
    maximized: bool,
    fullscreen: bool,
}

impl ViewerSession {
    fn input_allowed(&self) -> bool {
        self.connected
            && !self.reconnecting
            && self.error.is_none()
            && self.input_enabled
            && !self.view_only
    }

    fn clear_pending_rgba(&mut self) {
        if let Some((_, _, old)) = self.pending_rgba.take() {
            self.buffer_pool.release(old);
        }
    }

    fn replace_pending_rgba(&mut self, width: u32, height: u32, rgba: Vec<u8>) {
        if let Some((_, _, old)) = self.pending_rgba.replace((width, height, rgba)) {
            self.buffer_pool.release(old);
        }
    }

    fn send_preset_start(&self, preset: ViewerPreset) {
        if let Some(handle) = self.handle.as_ref() {
            handle.send(ClientMsg::Start {
                fps: stream_fps(self.background, preset),
                quality: preset.quality(),
                max_width: preset.max_width(),
                name: String::new(),
                cursor: true,
                partial: true,
                video: self.video_requested,
                file_v2: true,
                file_v3: self.host_file_v3,
                view_only: self.view_only,
            });
        }
    }

    fn apply_quality_choice(&mut self, choice: Option<ViewerPreset>) {
        self.auto_received = 0;
        self.auto_dropped = 0;
        self.auto_decode_ms = 0.0;
        self.auto_last_change = Instant::now();
        self.auto_ceiling = 2;
        self.quality_choice = choice;
        if let Some(preset) = choice {
            self.auto_preset = preset;
            self.send_preset_start(preset);
        }
    }

    fn select_display(&mut self, index: usize) {
        self.selected_display = Some(index);
        self.remembered_display = Some(index);
        self.display_pref_changed = true;
        if let Some(handle) = self.handle.as_ref() {
            handle.send(ClientMsg::SelectDisplay { index });
        }
    }

    fn request_file_list(&mut self, path: String) {
        self.files_error = None;
        if let Some(handle) = self.handle.as_ref() {
            handle.send(ClientMsg::FileList { path });
        }
    }

    fn open_files_panel(&mut self) {
        self.files_open = true;
        self.terminal_open = false;
        if matches!(
            self.terminal_status,
            TerminalStatus::Starting | TerminalStatus::Running
        ) {
            if let Some(handle) = self.handle.as_ref() {
                handle.send(ClientMsg::ShellStop);
            }
        }
        self.terminal_status = TerminalStatus::Idle;
        self.files_error = None;
        let path = self.files_path.clone();
        self.request_file_list(path);
    }

    fn open_terminal_panel(&mut self) {
        self.terminal_open = true;
        self.files_open = false;
        if matches!(
            self.terminal_status,
            TerminalStatus::Starting | TerminalStatus::Running
        ) {
            self.terminal_focus = true;
            return;
        }
        self.terminal_output.clear();
        self.terminal_message = None;
        self.terminal_input.clear();
        self.terminal_history.clear();
        self.terminal_history_index = None;
        self.terminal_focus = true;
        self.terminal_status = TerminalStatus::Starting;
        if self.shell_supported {
            if let Some(handle) = self.handle.as_ref() {
                handle.send(ClientMsg::ShellStart);
            }
        } else {
            self.terminal_status = TerminalStatus::Exited;
            self.terminal_message = Some(
                "This host does not support the remote CLI. Update rDesk on that machine."
                    .to_string(),
            );
        }
    }

    fn close_terminal_panel(&mut self) {
        self.terminal_open = false;
        if matches!(
            self.terminal_status,
            TerminalStatus::Starting | TerminalStatus::Running
        ) {
            if let Some(handle) = self.handle.as_ref() {
                handle.send(ClientMsg::ShellStop);
            }
        }
        self.terminal_status = TerminalStatus::Idle;
        self.terminal_message = None;
    }

    fn append_terminal_output(&mut self, chunk: &str) {
        if chunk.is_empty() {
            return;
        }
        self.terminal_output.push_str(chunk);
        let len = self.terminal_output.len();
        if len > 250_000 {
            let drain = len - 250_000;
            let boundary = self
                .terminal_output
                .char_indices()
                .find(|(index, _)| *index >= drain)
                .map(|(index, _)| index)
                .unwrap_or(len);
            self.terminal_output.drain(..boundary);
        }
    }

    fn submit_terminal(&mut self) {
        if self.terminal_status != TerminalStatus::Running {
            return;
        }
        let command = self.terminal_input.clone();
        let prompt = if self.shell_kind.to_lowercase().contains("power") {
            "PS>"
        } else {
            "$"
        };
        self.append_terminal_output(&format!("{prompt} {command}\n"));
        if !command.trim().is_empty() {
            self.terminal_history.push(command.clone());
            if self.terminal_history.len() > 100 {
                self.terminal_history.remove(0);
            }
        }
        self.terminal_history_index = None;
        self.terminal_input.clear();
        if let Some(handle) = self.handle.as_ref() {
            handle.send(ClientMsg::ShellInput {
                data: format!("{command}\n"),
            });
        }
        self.terminal_focus = true;
    }

    fn close_sign_in(&mut self) {
        self.sign_in_open = false;
        self.login_password.clear();
        self.show_login_password = false;
        self.login_status = None;
    }

    fn send_sas(&mut self) {
        if !self.input_allowed() {
            return;
        }
        self.login_status = Some("Sending Ctrl+Alt+Del…".to_string());
        if let Some(handle) = self.handle.as_ref() {
            handle.send(ClientMsg::SendSas);
        }
    }

    fn send_login(&mut self) {
        if !self.input_allowed() {
            return;
        }
        let username = self.login_user.trim().to_string();
        let password = self.login_password.clone();
        if password.is_empty() {
            self.sign_in_open = true;
            self.login_status = Some("Enter the Windows password first.".to_string());
            return;
        }
        let host_id = self
            .hello
            .as_ref()
            .map(|hello| hello.host_id.clone())
            .filter(|id| !id.trim().is_empty())
            .unwrap_or_else(|| self.target.clone());
        if !host_id.trim().is_empty() {
            if self.remember_login {
                match secrets::save_login(&host_id, &username, &password) {
                    Ok(()) => {
                        self.saved_login_ref = true;
                        self.has_saved_credentials = true;
                        self.saved_logins_dirty = true;
                    }
                    Err(err) => self.login_status = Some(err),
                }
            } else if self.saved_login_ref {
                let _ = secrets::forget_login(&host_id);
                self.saved_login_ref = false;
                self.has_saved_credentials = false;
                self.saved_logins_dirty = true;
            }
        }
        if let Some(handle) = self.handle.as_ref() {
            handle.send(ClientMsg::Login {
                username: username.clone(),
                password: password.clone(),
                submit: true,
                sas: false,
                dismiss_lock: self.secure_login,
            });
            handle.send(ClientMsg::ViewerLog {
                message: format!(
                    "sign-in: sent login (account {} chars, password {} chars, dismiss {})",
                    username.chars().count(),
                    password.chars().count(),
                    self.secure_login
                ),
            });
        }
        self.login_status = Some(if self.secure_login {
            "Swiping up the lock screen, then signing in…".to_string()
        } else {
            "Signing in on the remote desktop…".to_string()
        });
    }

    fn handle_sign_in_action(&mut self) {
        if !self.input_allowed() {
            return;
        }
        if self.sign_in_open {
            self.close_sign_in();
            return;
        }
        if self.has_saved_credentials && !self.login_password.is_empty() {
            self.auto_sign_in_pending = Some(Instant::now());
            if let Some(handle) = self.handle.as_ref() {
                handle.send(ClientMsg::ViewerLog {
                    message: format!(
                        "sign-in: one-click attempt (secure {})",
                        self.secure_desktop
                    ),
                });
            }
            self.send_login();
            return;
        }
        if let Some(handle) = self.handle.as_ref() {
            handle.send(ClientMsg::ViewerLog {
                message: format!(
                    "sign-in: opening panel (saved {}, password {}, secure {})",
                    self.has_saved_credentials,
                    !self.login_password.is_empty(),
                    self.secure_desktop
                ),
            });
        }
        self.sign_in_open = true;
        self.sign_in_focus_requested = true;
        self.login_status = None;
    }

    fn poll_clipboard(&mut self, force: bool) {
        if !self.clipboard_enabled || self.view_only || !self.connected || self.reconnecting {
            return;
        }
        let now = Instant::now();
        if !force && now.duration_since(self.last_clipboard_poll) < Duration::from_millis(400) {
            return;
        }
        self.last_clipboard_poll = now;
        let Some(text) = rdesk_core::clipboard::get() else {
            return;
        };
        if text.len() > rdesk_core::clipboard::MAX_TEXT {
            return;
        }
        if self.last_local_clipboard.as_deref() == Some(text.as_str()) {
            return;
        }
        self.last_local_clipboard = Some(text.clone());
        if let Some(handle) = self.handle.as_ref() {
            handle.send(ClientMsg::Clipboard { text });
        }
    }

    fn queue_upload_paths(&mut self, paths: Vec<std::path::PathBuf>) {
        if paths.is_empty() {
            return;
        }
        let (items, errors) = transfer::collect_upload_items(&paths);
        if let Some(error) = errors.first() {
            self.files_error = Some(error.clone());
        }
        if items.is_empty() {
            return;
        }
        if self.files_path.is_empty() {
            self.pending_uploads.extend(items);
            self.files_open = true;
            self.files_error = None;
            self.request_file_list(String::new());
            return;
        }
        let directory = self.files_path.clone();
        self.start_upload_items_into(&directory, items);
    }

    fn start_upload_items_into(&mut self, directory: &str, items: Vec<transfer::PendingUpload>) {
        for item in items {
            let metadata = match std::fs::metadata(&item.local_path) {
                Ok(metadata) => metadata,
                Err(err) => {
                    self.files_error = Some(format!(
                        "Could not inspect {}: {err}",
                        item.local_path.display()
                    ));
                    continue;
                }
            };
            let name = item
                .local_path
                .file_name()
                .map(|name| name.to_string_lossy().to_string())
                .unwrap_or_else(|| {
                    item.parts
                        .last()
                        .cloned()
                        .unwrap_or_else(|| "file".to_string())
                });
            let remote_path = transfer::join_remote_parts(directory, &item.parts);
            let id = self.next_transfer_id;
            self.next_transfer_id += 1;
            let control = Arc::new(UploadControl::new());
            self.transfers.push(FileTransfer::upload(
                id,
                name,
                metadata.len(),
                control.clone(),
            ));
            if let Some(handle) = self.handle.as_ref() {
                let uploads = handle.upload_handle();
                transfer::spawn_upload(
                    item.local_path,
                    remote_path,
                    id,
                    metadata.len(),
                    control,
                    uploads,
                    self.host_file_v3,
                );
            } else {
                control.fail("The session is not connected".to_string());
            }
        }
    }

    fn start_download(&mut self, entry: &FileEntry) {
        let Some(path) = rfd::FileDialog::new()
            .set_file_name(&entry.name)
            .save_file()
        else {
            return;
        };
        let path = path.to_string_lossy().to_string();
        let id = self.next_transfer_id;
        self.next_transfer_id += 1;
        self.transfers.push(FileTransfer::download(
            id,
            entry.name.clone(),
            entry.size,
            path,
            self.host_file_v2,
        ));
        if let Some(handle) = self.handle.as_ref() {
            handle.send(ClientMsg::FileDownload {
                transfer_id: id,
                path: entry.path.clone(),
            });
        }
    }

    fn toggle_transfer_pause(&mut self, id: u64) {
        let Some(index) = self.transfers.iter().position(|item| item.id == id) else {
            return;
        };
        let direction = self.transfers[index].direction;
        let state = self.transfers[index].state;
        if !matches!(state, TransferState::Active | TransferState::Paused) {
            return;
        }
        if direction == TransferDirection::Down && !self.transfers[index].pausable {
            return;
        }
        let pausing = state == TransferState::Active;
        self.transfers[index].state = if pausing {
            TransferState::Paused
        } else {
            TransferState::Active
        };
        self.transfers[index].speed = 0.0;
        if direction == TransferDirection::Up {
            if let Some(control) = self.transfers[index].upload.as_ref() {
                control.set_paused(pausing);
            }
        } else if let Some(handle) = self.handle.as_ref() {
            handle.send(ClientMsg::FileTransferPause {
                transfer_id: id,
                paused: pausing,
            });
        }
    }

    fn cancel_transfer(&mut self, id: u64) {
        let Some(index) = self.transfers.iter().position(|item| item.id == id) else {
            return;
        };
        let direction = self.transfers[index].direction;
        let state = self.transfers[index].state;
        if !matches!(state, TransferState::Active | TransferState::Paused) {
            return;
        }
        if direction == TransferDirection::Up {
            if let Some(control) = self.transfers[index].upload.as_ref() {
                control.cancel();
            }
        } else {
            self.transfers[index].abort_download(true);
        }
        self.transfers[index].state = TransferState::Cancelled;
        self.transfers[index].speed = 0.0;
        if let Some(handle) = self.handle.as_ref() {
            handle.send(ClientMsg::FileTransferCancel { transfer_id: id });
        }
    }

    fn refresh_transfers(&mut self) {
        for transfer in &mut self.transfers {
            transfer.sample_progress();
            if transfer.direction == TransferDirection::Up {
                let Some(control) = transfer.upload.as_ref() else {
                    continue;
                };
                if matches!(
                    transfer.state,
                    TransferState::Active | TransferState::Paused
                ) {
                    if let Some(error) = control.error() {
                        transfer.state = TransferState::Error;
                        transfer.error = Some(error);
                        transfer.speed = 0.0;
                        transfer.upload = None;
                    }
                }
            }
        }
    }

    fn mark_transfers_interrupted(&mut self, message: &str) {
        for transfer in &mut self.transfers {
            if matches!(
                transfer.state,
                TransferState::Active | TransferState::Paused
            ) {
                if transfer.direction == TransferDirection::Up {
                    if let Some(control) = transfer.upload.as_ref() {
                        control.cancel();
                    }
                } else {
                    transfer.abort_download(false);
                }
                transfer.state = TransferState::Error;
                transfer.error = Some(message.to_string());
                transfer.speed = 0.0;
            }
        }
    }

    fn shutdown(&mut self) {
        for transfer in &mut self.transfers {
            if transfer.direction == TransferDirection::Up {
                if let Some(control) = transfer.upload.as_ref() {
                    control.cancel();
                }
            } else {
                transfer.abort_download(true);
            }
        }
        if matches!(
            self.terminal_status,
            TerminalStatus::Starting | TerminalStatus::Running
        ) {
            if let Some(handle) = self.handle.as_ref() {
                handle.send(ClientMsg::ShellStop);
            }
        }
    }
}

impl ViewerSession {
    fn handle_download_chunks(&mut self, transfer_id: u64, chunks: Vec<String>) {
        if chunks.is_empty() {
            return;
        }
        let host_v2 = self.file_transfer_v2;
        let mut ack_count: u32 = 0;
        let mut failed = false;
        {
            let Some(index) = self
                .transfers
                .iter()
                .position(|transfer| transfer.id == transfer_id)
            else {
                return;
            };
            let transfer = &mut self.transfers[index];
            if transfer.direction != TransferDirection::Down {
                return;
            }
            if matches!(
                transfer.state,
                TransferState::Error | TransferState::Cancelled | TransferState::Done
            ) {
                return;
            }
            match transfer.write_download_chunks(&chunks) {
                Ok(written) => {
                    transfer.done = transfer.done.saturating_add(written as u64);
                    if host_v2 {
                        ack_count = chunks.len() as u32;
                    }
                }
                Err(err) => {
                    transfer.state = TransferState::Error;
                    transfer.error = Some(err);
                    transfer.speed = 0.0;
                    transfer.abort_download(true);
                    failed = true;
                }
            }
        }
        if failed {
            if let Some(handle) = self.handle.as_ref() {
                handle.send(ClientMsg::FileTransferCancel { transfer_id });
            }
        } else if ack_count > 0 {
            if let Some(handle) = self.handle.as_ref() {
                handle.send(ClientMsg::FileAck {
                    transfer_id,
                    count: ack_count,
                });
            }
        }
    }

    fn handle_file_done(&mut self, transfer_id: u64, error: String) {
        let directory = self.files_path.clone();
        let mut request_list = false;
        {
            let Some(index) = self
                .transfers
                .iter()
                .position(|transfer| transfer.id == transfer_id)
            else {
                return;
            };
            let transfer = &mut self.transfers[index];
            if transfer.direction == TransferDirection::Down {
                if matches!(
                    transfer.state,
                    TransferState::Cancelled | TransferState::Error
                ) {
                    transfer.abort_download(true);
                } else if !error.is_empty() {
                    transfer.abort_download(true);
                    transfer.state = TransferState::Error;
                    transfer.error = Some(error);
                    transfer.speed = 0.0;
                } else {
                    match transfer.finish_download() {
                        Ok(()) => {
                            transfer.state = TransferState::Done;
                            transfer.done = transfer.total.max(transfer.done);
                            transfer.speed = 0.0;
                        }
                        Err(err) => {
                            transfer.abort_download(true);
                            transfer.state = TransferState::Error;
                            transfer.error = Some(err);
                            transfer.speed = 0.0;
                        }
                    }
                }
            } else if !matches!(
                transfer.state,
                TransferState::Error | TransferState::Done | TransferState::Cancelled
            ) {
                if !error.is_empty() {
                    if let Some(control) = transfer.upload.as_ref() {
                        control.cancel();
                    }
                    transfer.state = TransferState::Error;
                    transfer.error = Some(error);
                    transfer.speed = 0.0;
                    transfer.upload = None;
                } else {
                    if let Some(control) = transfer.upload.as_ref() {
                        control
                            .done
                            .store(transfer.total, std::sync::atomic::Ordering::Relaxed);
                    }
                    transfer.state = TransferState::Done;
                    transfer.done = transfer.total.max(transfer.done);
                    transfer.speed = 0.0;
                    transfer.upload = None;
                    request_list = true;
                }
            }
        }
        if request_list {
            self.request_file_list(directory);
        }
    }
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

enum UpdateUiEvent {
    Checked {
        auto_install: bool,
        result: Result<UpdateCheck, String>,
    },
    DirectInstall(Result<std::path::PathBuf, String>),
}

enum ApprovalDecision {
    Local(tokio::sync::oneshot::Sender<bool>),
    Service,
}

struct PendingApproval {
    request_id: String,
    peer: String,
    name: String,
    code: String,
    decision: ApprovalDecision,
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
    config: Config,
    instance: Option<InstanceHandle>,
    tray: Option<TrayHandle>,
    tray_hint_shown: bool,
    quitting: bool,
    service: Arc<ServiceClient>,
    service_tx: mpsc::UnboundedSender<ServiceEvent>,
    service_rx: mpsc::UnboundedReceiver<ServiceEvent>,
    service_mode: bool,
    service_status: Option<ServiceStatus>,
    service_config: Option<UiConfig>,
    service_restart_required: bool,
    update_ui_rx: Option<mpsc::UnboundedReceiver<UpdateUiEvent>>,
    update_checking: bool,
    update_installing: bool,
    update_check: Option<UpdateCheck>,
    update_dialog_open: bool,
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
    settings_snapshot: Option<Config>,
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
    connection_indicator_was_visible: bool,
    host_indicator_active: bool,
    host_indicator_device: Option<String>,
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
    view_only_mode: bool,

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
    master_dialog_setup: bool,
    master_dialog_busy: bool,
    master_dialog_draft: String,
    master_dialog_confirm: String,
    master_dialog_error: Option<String>,
    saved_devices: Vec<SavedDevice>,
    addr_password: String,
    saved_logins: Vec<SavedLogin>,
    toasts: Vec<Toast>,
    activity: Vec<Toast>,
    activity_unread: usize,
    next_toast_id: u64,
    applied_fullscreen: bool,
    window_title: String,
    latest_published_version: String,
    published_version_checking: bool,
    published_rx: Option<mpsc::UnboundedReceiver<Result<String, String>>>,
    close_for_update: bool,
}

impl RdeskApp {
    pub fn new(cc: &eframe::CreationContext<'_>, instance: Option<InstanceHandle>) -> Self {
        let mut config = config::load();
        let saved_devices = secrets::list().unwrap_or_default();
        let saved_logins = secrets::list_logins().unwrap_or_default();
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
        let (service_tx, service_rx) = mpsc::unbounded_channel();
        let service = ServiceClient::start(cc.egui_ctx.clone(), service_tx.clone());
        service.wait_ready_blocking(Duration::from_millis(1500));
        let service_mode = service.connected();
        let service_status = service.status();
        let service_config = service.config();
        if let Some(host) = service_config.as_ref() {
            apply_service_config(&mut config, host);
        }
        let latest_published_version = config.latest_published_version.clone();
        let mut app = Self {
            config,
            instance: None,
            tray: None,
            tray_hint_shown: false,
            quitting: false,
            service,
            service_tx,
            service_rx,
            service_mode,
            service_status,
            service_config,
            service_restart_required: false,
            update_ui_rx: None,
            update_checking: false,
            update_installing: false,
            update_check: None,
            update_dialog_open: false,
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
            connection_indicator_was_visible: false,
            host_indicator_active: false,
            host_indicator_device: None,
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
            view_only_mode: false,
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
            saved_logins,
            master_dialog_open: false,
            master_dialog_setup: false,
            master_dialog_busy: false,
            master_dialog_draft: String::new(),
            master_dialog_confirm: String::new(),
            master_dialog_error: None,
            toasts: Vec::new(),
            activity: Vec::new(),
            activity_unread: 0,
            next_toast_id: 1,
            applied_fullscreen: false,
            window_title: "rDesk".to_string(),
            latest_published_version,
            published_version_checking: false,
            published_rx: None,
            close_for_update: false,
        };
        if let Some(instance) = instance {
            instance.attach_context(&cc.egui_ctx);
            app.instance = Some(instance);
        }
        if let Some(status) = app.service_status.clone() {
            app.apply_service_status(&status);
        }
        let tray_result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            TrayHandle::install(&cc.egui_ctx)
        }));
        match tray_result {
            Ok(Ok(tray)) => app.tray = Some(tray),
            Ok(Err(err)) => eprintln!("rdesk: tray icon unavailable: {err}"),
            Err(_) => eprintln!("rdesk: tray icon unavailable; continuing without tray"),
        }
        if app.service_mode {
            if let Some(host) = app.service.config() {
                apply_service_config(&mut app.config, &host);
            }
        } else if app.config.auto_start {
            app.start_host(&cc.egui_ctx);
        }
        if !app.config.master_password_set {
            app.open_master_dialog_setup();
        }
        app.refresh_published_version();
        app.update_tray();
        app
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
        let entry = Toast {
            id,
            text,
            kind,
            at: Instant::now(),
        };
        self.activity.push(entry.clone());
        if self.activity.len() > 100 {
            let excess = self.activity.len() - 100;
            self.activity.drain(0..excess);
        }
        if !(self.page == Page::Activity && self.active_tab.is_none()) {
            self.activity_unread = self.activity_unread.saturating_add(1);
        }
        // Errors still pop up briefly; routine progress and confirmations live
        // in Activity so they do not cover the app or the remote view.
        if kind == ToastKind::Error {
            self.toasts.push(entry);
            self.toasts.truncate(3);
        }
    }

    fn save_config(&mut self) {
        if let Err(err) = config::save(&self.config) {
            self.toast(err, true);
        }
    }

    fn window_should_poll(&self) -> bool {
        self.service_mode
            || self.relay_loading
            || self.update_checking
            || self.update_installing
            || self.published_version_checking
            || self.host_connected
            || self.host_indicator_active
    }

    fn comparison_version(&self) -> String {
        let published = self.latest_published_version.trim();
        if published.is_empty() {
            rdesk_core::APP_VERSION.to_string()
        } else {
            published.to_string()
        }
    }

    fn remember_published_version(&mut self, version: &str) {
        let version = version.trim().trim_start_matches(['v', 'V']).to_string();
        if version.is_empty() || version == self.latest_published_version {
            return;
        }
        self.latest_published_version = version.clone();
        if self.config.latest_published_version != version {
            self.config.latest_published_version = version;
            self.save_config();
        }
    }

    fn refresh_published_version(&mut self) {
        if self.published_version_checking {
            return;
        }
        let (tx, rx) = mpsc::unbounded_channel();
        self.published_rx = Some(rx);
        self.published_version_checking = true;
        std::thread::spawn(move || {
            let result = updates::latest_published_version();
            let _ = tx.send(result);
        });
    }

    fn process_published_version_event(&mut self) {
        let mut result = None;
        if let Some(rx) = self.published_rx.as_mut() {
            match rx.try_recv() {
                Ok(value) => result = Some(value),
                Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => {
                    result = Some(Err("The release check stopped unexpectedly".to_string()));
                }
                Err(tokio::sync::mpsc::error::TryRecvError::Empty) => {}
            }
        }
        if let Some(result) = result {
            self.published_rx = None;
            self.published_version_checking = false;
            if let Ok(version) = result {
                self.remember_published_version(&version);
            }
        }
    }

    fn update_tray(&mut self) {
        let status = TrayStatus {
            running: self.host_running,
            connected: self.host_connected,
            relay: self.host_relay,
            relay_configured: !self.config.relay_url.trim().is_empty(),
            service_mode: self.service_mode,
        };
        let peer = self.host_peer.clone();
        if let Some(tray) = self.tray.as_mut() {
            tray.update(status, peer.as_deref());
        }
    }

    fn show_window(&mut self, ctx: &egui::Context) {
        self.quitting = false;
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        ctx.request_repaint();
    }

    fn stop_local_host_for_service(&mut self) {
        if let Some(mut handle) = self.host_handle.take() {
            handle.stop();
            self.logs
                .push("Stopped the in-process host; the Windows service is hosting".to_string());
        }
        self.host_running = false;
        self.host_connected = false;
        self.host_indicator_active = false;
        self.host_indicator_device = None;
        self.host_peer = None;
        self.host_relay = false;
        self.host_stats = ViewerStats::default();
    }

    fn apply_service_status(&mut self, status: &ServiceStatus) {
        self.service_mode = true;
        self.service_status = Some(status.clone());
        if !status.id.trim().is_empty() {
            self.config.id = status.id.clone();
        }
        self.host_running = true;
        self.host_port = Some(status.port);
        self.host_connected = status.session_active;
        self.host_peer = status.peer.clone();
        self.host_indicator_active = status.indicator_active;
        self.host_indicator_device = if status.indicator_active {
            status.peer.clone()
        } else {
            None
        };
        self.host_relay = status.relay;
        self.host_monitor = format!("Display {}", status.monitor + 1);
        self.host_stats = ViewerStats {
            fps: status.fps,
            kbps: status.kbps,
            width: status.width,
            height: status.height,
            ..Default::default()
        };
    }

    fn apply_service_config_from(&mut self, host: &UiConfig) {
        apply_service_config(&mut self.config, host);
    }

    fn request_service_set_config(&self, config: UiConfig) -> bool {
        if !self.service_mode {
            return false;
        }
        let service = self.service.clone();
        let tx = self.service_tx.clone();
        std::thread::spawn(move || {
            let result = block_on_service(async move { service.set_config(config).await });
            let _ = tx.send(ServiceEvent::ConfigResult(result));
        });
        true
    }

    fn request_service_password(&self, password: String) {
        let service = self.service.clone();
        let tx = self.service_tx.clone();
        std::thread::spawn(move || {
            let result = block_on_service(async move { service.set_password(password).await });
            let _ = tx.send(ServiceEvent::PasswordResult(result));
        });
    }

    fn request_service_master_password(&self, password: String) {
        let service = self.service.clone();
        let tx = self.service_tx.clone();
        std::thread::spawn(move || {
            let result =
                block_on_service(async move { service.set_master_password(password).await });
            let _ = tx.send(ServiceEvent::MasterPasswordResult(result));
        });
    }

    fn request_service_restart(&mut self) {
        if !self.service_mode {
            self.toast("The Windows service is not connected.", true);
            return;
        }
        let service = self.service.clone();
        let tx = self.service_tx.clone();
        std::thread::spawn(move || {
            let result = block_on_service(async move { service.restart().await });
            let _ = tx.send(ServiceEvent::RestartResult(result));
        });
    }

    fn service_ui_config(&self) -> UiConfig {
        let master = self
            .service
            .config()
            .map(|host| host.master_password)
            .unwrap_or_else(|| self.config.master_password.clone());
        UiConfig {
            id: self.config.id.clone(),
            password: self.config.password.clone(),
            master_password: master,
            host_port: self.config.host_port,
            discovery_port: self.config.discovery_port,
            monitor_index: self.config.monitor_index,
            allow_input: true,
            allow_multiple_viewers: self.config.allow_multiple_viewers,
            relay_url: self.config.relay_url.clone(),
            relay_secret: self.config.relay_secret.clone(),
            auto_update: false,
        }
    }

    fn start_update_check(&mut self, auto_install: bool) {
        if self.update_checking || self.update_installing {
            return;
        }
        let (tx, rx) = mpsc::unbounded_channel();
        self.update_ui_rx = Some(rx);
        self.update_checking = true;
        std::thread::spawn(move || {
            let result = updates::check_for_update();
            let _ = tx.send(UpdateUiEvent::Checked {
                auto_install,
                result,
            });
        });
    }

    fn spawn_direct_update(&mut self, check: UpdateCheck) {
        let (tx, rx) = mpsc::unbounded_channel();
        self.update_ui_rx = Some(rx);
        self.update_installing = true;
        std::thread::spawn(move || {
            let result = updates::download_and_install(&check);
            let _ = tx.send(UpdateUiEvent::DirectInstall(result));
        });
    }

    fn install_update(&mut self, check: UpdateCheck) {
        if !check.available {
            return;
        }
        self.update_check = Some(check.clone());
        self.update_dialog_open = true;
        #[cfg(not(windows))]
        {
            let _ = check;
            self.update_installing = false;
            self.toast(
                format!(
                    "rDesk {} is available. Rebuild the AppImage with scripts/build-appimage.sh or update through your package manager.",
                    self.update_check
                        .as_ref()
                        .map(|check| check.latest_version.clone())
                        .unwrap_or_default()
                ),
                false,
            );
        }
        #[cfg(windows)]
        {
            if self.service_mode {
                self.update_installing = true;
                let service = self.service.clone();
                let tx = self.service_tx.clone();
                std::thread::spawn(move || {
                    let result =
                        block_on_service(async move { service.install_update_now().await });
                    let _ = tx.send(ServiceEvent::UpdateInstallResult(result));
                });
            } else {
                self.spawn_direct_update(check);
            }
        }
    }

    fn process_external_events(&mut self, ctx: &egui::Context) {
        if ctx.input(|input| input.viewport().close_requested())
            && !self.quitting
            && self.tray.is_some()
            && self.config.minimize_to_tray
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            if !self.tray_hint_shown {
                self.tray_hint_shown = true;
                self.toast(
                    "rDesk is still running in the tray. Click its icon to reopen, or Quit from the tray menu.",
                    false,
                );
            }
        }

        self.process_service_events(ctx);
        self.process_update_events(ctx);
        self.process_published_version_event();

        let tray_actions: Vec<TrayAction> = self
            .tray
            .as_ref()
            .map(|tray| tray.poll())
            .unwrap_or_default();
        for action in tray_actions {
            match action {
                TrayAction::Open => self.show_window(ctx),
                TrayAction::CopyId => {
                    let id = self
                        .service
                        .status()
                        .map(|status| status.id)
                        .filter(|id| !id.trim().is_empty())
                        .unwrap_or_else(|| self.config.id.clone());
                    ctx.copy_text(format_id(&id));
                    self.toast_success("Device ID copied");
                }
                TrayAction::ToggleHosting => {
                    if self.service_mode {
                        self.toast("The host is managed by the Windows service.", false);
                    } else if self.host_running {
                        self.stop_host();
                    } else {
                        self.start_host(ctx);
                    }
                }
                TrayAction::RestartService => {
                    if self.service_mode {
                        self.request_service_restart();
                    } else {
                        self.toast("The Windows service is not connected.", true);
                    }
                }
                TrayAction::Settings => {
                    self.show_window(ctx);
                    self.active_tab = None;
                    self.page = Page::Settings;
                }
                TrayAction::CheckUpdates => {
                    self.show_window(ctx);
                    self.start_update_check(false);
                }
                TrayAction::Quit => {
                    self.quitting = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }

        let instance_actions: Vec<InstanceMessage> = self
            .instance
            .as_ref()
            .map(|instance| instance.poll())
            .unwrap_or_default();
        for message in instance_actions {
            match message {
                InstanceMessage::Show => self.show_window(ctx),
                InstanceMessage::Settings => {
                    self.show_window(ctx);
                    self.active_tab = None;
                    self.page = Page::Settings;
                }
                InstanceMessage::CheckUpdates => {
                    self.show_window(ctx);
                    self.start_update_check(false);
                }
            }
        }

        self.update_tray();
    }

    fn process_service_events(&mut self, ctx: &egui::Context) {
        let mut events = Vec::new();
        while let Ok(event) = self.service_rx.try_recv() {
            events.push(event);
        }
        for event in events {
            match event {
                ServiceEvent::Connected => {
                    let was_mode = self.service_mode;
                    self.service_mode = self.service.connected();
                    if !was_mode && self.service_mode {
                        self.stop_local_host_for_service();
                        if let Some(host) = self.service.config() {
                            self.service_config = Some(host.clone());
                            self.apply_service_config_from(&host);
                        }
                        if let Some(status) = self.service.status() {
                            self.apply_service_status(&status);
                        }
                        self.toast("Connected to the rDesk Windows service.", false);
                    }
                }
                ServiceEvent::Disconnected => {
                    self.service_mode = false;
                    self.service_status = None;
                    self.host_running = false;
                    self.host_connected = false;
                    self.host_indicator_active = false;
                    self.host_indicator_device = None;
                    self.host_peer = None;
                    self.host_relay = false;
                    self.host_stats = ViewerStats::default();
                    self.toast("The rDesk Windows service stopped.", true);
                }
                ServiceEvent::Status(status) => {
                    if !self.service_mode {
                        self.service_mode = true;
                        self.stop_local_host_for_service();
                        if let Some(host) = self.service.config() {
                            self.service_config = Some(host.clone());
                            self.apply_service_config_from(&host);
                        }
                    }
                    self.apply_service_status(&status);
                }
                ServiceEvent::Config(host) => {
                    self.service_config = Some(host.clone());
                    if self.service_mode {
                        self.apply_service_config_from(&host);
                    }
                }
                ServiceEvent::ApprovalRequest {
                    request_id,
                    peer,
                    name,
                    code,
                } => {
                    if !self
                        .approvals
                        .iter()
                        .any(|approval| approval.request_id == request_id)
                    {
                        self.approvals.push(PendingApproval {
                            request_id,
                            peer,
                            name,
                            code,
                            decision: ApprovalDecision::Service,
                        });
                    }
                }
                ServiceEvent::ApprovalClosed(request_id) => {
                    self.approvals
                        .retain(|approval| approval.request_id != request_id);
                }
                ServiceEvent::Error(message) => {
                    self.toast(message, true);
                }
                ServiceEvent::ConfigResult(result) => match result {
                    Ok((host, restart_required)) => {
                        self.service_config = Some(host.clone());
                        self.apply_service_config_from(&host);
                        self.service_restart_required = restart_required;
                        self.settings_snapshot = Some(self.config.clone());
                        self.save_config();
                        if restart_required {
                            self.toast(
                                "Settings saved — restart the rDesk Windows service to apply them.",
                                false,
                            );
                        } else {
                            self.toast_success("Settings saved");
                        }
                    }
                    Err(err) => self.toast(format!("Could not save settings: {err}"), true),
                },
                ServiceEvent::PasswordResult(result) => match result {
                    Ok(host) => {
                        self.service_config = Some(host.clone());
                        self.apply_service_config_from(&host);
                        if let Some(snapshot) = self.settings_snapshot.as_mut() {
                            snapshot.password = self.config.password.clone();
                        }
                    }
                    Err(err) => self.toast(err, true),
                },
                ServiceEvent::MasterPasswordResult(result) => {
                    self.master_dialog_busy = false;
                    match result {
                        Ok(host) => {
                            self.service_config = Some(host.clone());
                            self.apply_service_config_from(&host);
                            self.config.master_password_set = true;
                            self.save_config();
                            let was_setup = self.master_dialog_setup;
                            self.close_master_dialog();
                            if was_setup {
                                self.toast_success(
                                    "Master password set separately from the host password on Home.",
                                );
                            } else {
                                self.toast_success(
                                    "Master password changed. The host password on Home was not changed.",
                                );
                            }
                        }
                        Err(err) => {
                            self.master_dialog_error = Some(err);
                        }
                    }
                }
                ServiceEvent::RestartResult(result) => match result {
                    Ok(()) => {
                        self.service_restart_required = false;
                        self.toast("Restarting the rDesk Windows service…", false);
                    }
                    Err(err) => self.toast(err, true),
                },
                ServiceEvent::UpdateInstallResult(result) => match result {
                    Ok(()) => {
                        self.update_installing = false;
                        self.update_dialog_open = false;
                        self.toast_success(
                            "Update install started — the host service is restarting",
                        );
                    }
                    Err(err) => {
                        self.toast(
                            format!(
                                "The Windows service could not start the update: {err}. Trying the installer directly…"
                            ),
                            true,
                        );
                        if let Some(check) = self.update_check.clone() {
                            self.spawn_direct_update(check);
                        } else {
                            self.update_installing = false;
                        }
                    }
                },
            }
        }
        let _ = ctx;
    }

    fn process_update_events(&mut self, ctx: &egui::Context) {
        let mut events = Vec::new();
        if let Some(rx) = self.update_ui_rx.as_mut() {
            loop {
                match rx.try_recv() {
                    Ok(event) => events.push(event),
                    Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => {
                        self.update_ui_rx = None;
                        break;
                    }
                    Err(tokio::sync::mpsc::error::TryRecvError::Empty) => break,
                }
            }
        }
        for event in events {
            match event {
                UpdateUiEvent::Checked {
                    auto_install,
                    result,
                } => {
                    self.update_checking = false;
                    match result {
                        Ok(check) => {
                            self.remember_published_version(&check.latest_version);
                            if !check.available {
                                self.update_check = None;
                                self.toast_success("rDesk is up to date");
                            } else if auto_install {
                                self.install_update(check);
                            } else {
                                self.toast(
                                    format!("rDesk {} is available.", check.latest_version),
                                    false,
                                );
                                self.update_check = Some(check);
                                self.update_dialog_open = true;
                            }
                        }
                        Err(err) => {
                            self.toast(format!("Update check failed: {err}"), true);
                        }
                    }
                }
                UpdateUiEvent::DirectInstall(result) => {
                    self.update_installing = false;
                    match result {
                        Ok(_) => {
                            self.update_dialog_open = false;
                            self.toast_success(
                                "Update installer started — rDesk will stay closed until reopened",
                            );
                            self.quitting = true;
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                        Err(err) => {
                            self.toast(format!("Update failed: {err}"), true);
                        }
                    }
                }
            }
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
        if self.service_mode {
            self.request_service_password(password);
            return;
        }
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
        let host_port = self.host_port.unwrap_or(self.config.host_port);
        let (tx, rx) = mpsc::unbounded_channel();
        self.relay_check_rx = Some(rx);
        self.relay_checking = true;
        self.relay_check_error = None;
        self.relay_check_ok = None;
        std::thread::spawn(move || {
            let result = relay_check_and_register(config, id, host_port);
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
        let host_port = self.config.host_port;
        let (tx, rx) = mpsc::unbounded_channel();
        self.relay_dialog_error = None;
        self.relay_check_rx = Some(rx);
        self.relay_checking = true;
        self.relay_check_error = None;
        self.relay_check_ok = None;
        std::thread::spawn(move || {
            let result = relay_check_and_register(config, id, host_port);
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
            rdesk_text_input(
                ui,
                &mut url,
                "wss://relay.example.com",
                false,
                f32::INFINITY,
                false,
            );
            ui.add_space(6.0);
            modal_field_label(ui, "Relay secret");
            rdesk_text_input(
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
            if self.service_mode {
                let ui_config = self.service_ui_config();
                self.request_service_set_config(ui_config);
            } else {
                self.toast_success("Relay removed");
            }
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
        if self.service_mode {
            let ui_config = self.service_ui_config();
            self.request_service_set_config(ui_config);
        } else {
            self.toast_success(if self.config.relay_url.is_empty() {
                "Relay removed"
            } else if self.host_running {
                "Relay settings saved — stop and start hosting to apply"
            } else {
                "Relay settings saved"
            });
        }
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
            SettingsConfirm::RestartService => (
                "Restart the Windows service?",
                "The saved port, display, or relay changes take effect after the rDesk Windows service restarts. Active remote sessions will disconnect and can reconnect automatically.",
                "Restart service",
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
                if self.service_mode {
                    self.toast(
                        "The device ID is managed by the rDesk Windows service.",
                        true,
                    );
                    return;
                }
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
                if !self.service_mode {
                    if let Some(snapshot) = self.settings_snapshot.as_mut() {
                        snapshot.password = self.config.password.clone();
                    }
                }
                self.toast_success("A new host password was generated");
            }
            SettingsConfirm::RestartService => {
                self.request_service_restart();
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

    fn start_host(&mut self, ctx: &egui::Context) {
        if self.service_mode {
            self.toast("The host is managed by the rDesk Windows service.", false);
            return;
        }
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
        match HostHandle::start(launch, self.host_tx.clone(), Some(ctx.clone())) {
            Ok((handle, port)) => {
                self.host_handle = Some(handle);
                self.host_port = Some(port);
                self.host_running = true;
                self.host_error_clear();
                self.config.auto_start = true;
                self.save_config();
                self.logs.push(format!("Host listening on port {port}"));
            }
            Err(err) => self.toast(err, true),
        }
    }

    fn host_error_clear(&mut self) {
        self.host_connected = false;
        self.host_indicator_active = false;
        self.host_indicator_device = None;
        self.host_peer = None;
    }

    fn stop_host(&mut self) {
        if self.service_mode {
            self.toast("The host is managed by the rDesk Windows service.", false);
            return;
        }
        if let Some(mut handle) = self.host_handle.take() {
            handle.stop();
        }
        self.host_running = false;
        self.host_connected = false;
        self.host_indicator_active = false;
        self.host_indicator_device = None;
        self.host_peer = None;
        self.host_relay = false;
        if self.config.auto_start {
            self.config.auto_start = false;
            self.save_config();
        }
    }

    fn open_connection(
        &mut self,
        target: String,
        hostname: Option<String>,
        host_id: Option<String>,
        initial_password: Option<String>,
        view_only: bool,
        tool: Option<ToolMode>,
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
        let view_only = (view_only || self.view_only_mode) && tool.is_none();
        let mac = self.config.remembered_mac(&host_id, &target);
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
            view_only,
            mac,
            wake_deadline: None,
            wake_next_probe: None,
            wake_last_error: None,
            mac_rx: None,
            open_terminal: false,
            open_files: false,
            tool,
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
        self.open_connection(target, None, None, None, false, None);
    }

    fn spawn_pending_contact(&mut self, id: u64) {
        let Some(index) = self
            .pending_sessions
            .iter()
            .position(|pending| pending.id == id)
        else {
            return;
        };
        let target = self.pending_sessions[index].target.clone();
        let config = self.config.clone();
        let (tx, rx) = mpsc::unbounded_channel();
        self.pending_sessions[index].contact_rx = Some(rx);
        self.pending_sessions[index].wake_next_probe = None;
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
        self.pending_sessions[index].wake_deadline = None;
        self.pending_sessions[index].wake_next_probe = None;
        self.pending_sessions[index].wake_last_error = None;
        self.spawn_pending_contact(id);
    }

    fn spawn_mac_lookup(&mut self, id: u64) {
        let Some(index) = self
            .pending_sessions
            .iter()
            .position(|pending| pending.id == id)
        else {
            return;
        };
        let target = self.pending_sessions[index].target.clone();
        if target.trim().to_ascii_lowercase().starts_with("relay:") {
            return;
        }
        let (tx, rx) = mpsc::unbounded_channel();
        self.pending_sessions[index].mac_rx = Some(rx);
        std::thread::spawn(move || {
            let found = rdesk_core::wol::lookup_mac(&target);
            let _ = tx.send(found);
        });
    }

    fn wake_pending(&mut self, id: u64) {
        let Some(index) = self
            .pending_sessions
            .iter()
            .position(|pending| pending.id == id)
        else {
            return;
        };
        let raw = self.pending_sessions[index].mac.clone();
        let Some(mac) = transfer::normalize_mac(&raw) else {
            self.pending_sessions[index].error =
                Some("Enter a MAC address like AA:BB:CC:DD:EE:FF.".to_string());
            return;
        };
        self.pending_sessions[index].mac = mac.clone();
        let host_id = self.pending_sessions[index].host_id.clone();
        let target = self.pending_sessions[index].target.clone();
        if self.config.remember_mac(&host_id, &target, &mac) {
            self.save_config();
        }
        match rdesk_core::wol::send_magic_packet(&mac) {
            Ok(()) => {
                let now = Instant::now();
                let pending = &mut self.pending_sessions[index];
                pending.phase = PendingPhase::Waking;
                pending.error = None;
                pending.wake_deadline = Some(now + Duration::from_secs(60));
                pending.wake_next_probe = Some(now);
                pending.wake_last_error = None;
                pending.contact_rx = None;
                self.toast("Wake packet sent — waiting for the host", false);
            }
            Err(err) => {
                let pending = &mut self.pending_sessions[index];
                pending.phase = PendingPhase::Error;
                pending.error = Some(err.clone());
                self.toast(err, true);
            }
        }
    }

    fn process_pending_wakes(&mut self) {
        let now = Instant::now();
        let due: Vec<u64> = self
            .pending_sessions
            .iter()
            .filter(|pending| {
                pending.phase == PendingPhase::Waking
                    && pending.contact_rx.is_none()
                    && pending.wake_next_probe.is_some_and(|at| at <= now)
            })
            .map(|pending| pending.id)
            .collect();
        for id in due {
            let Some(index) = self
                .pending_sessions
                .iter()
                .position(|pending| pending.id == id)
            else {
                continue;
            };
            let expired = self.pending_sessions[index]
                .wake_deadline
                .is_some_and(|deadline| deadline <= now);
            if expired {
                let last_error = self.pending_sessions[index].wake_last_error.clone();
                let pending = &mut self.pending_sessions[index];
                pending.phase = PendingPhase::Error;
                pending.wake_deadline = None;
                pending.wake_next_probe = None;
                pending.error = Some(match last_error {
                    Some(last) if !last.trim().is_empty() => format!(
                        "The host still did not answer after the wake packet ({last}). Check that Wake-on-LAN is enabled in its BIOS and network adapter."
                    ),
                    _ => "The host still did not answer after the wake packet. Check that Wake-on-LAN is enabled in its BIOS and network adapter.".to_string(),
                });
                self.toast("Host did not wake in time", true);
            } else {
                self.spawn_pending_contact(id);
            }
        }
    }

    fn start_pending_connect(
        &mut self,
        id: u64,
        use_password: bool,
        from_saved: bool,
        ctx: &egui::Context,
    ) {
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
        let tools_only = self.pending_sessions[index].tool.is_some();
        let view_only = self.pending_sessions[index].view_only;
        let (handle, rx) = viewer::start(
            target,
            password,
            config,
            None,
            tools_only,
            view_only,
            false,
            Some(ctx.clone()),
            None,
        );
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
        session.shutdown();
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
                    HostStatusUpdate::Connected { peer, monitor, .. } => {
                        self.host_running = true;
                        self.host_connected = true;
                        self.host_peer = Some(peer);
                        self.host_monitor = monitor;
                    }
                    HostStatusUpdate::Stats {
                        fps,
                        kbps,
                        width,
                        height,
                        ..
                    } => {
                        self.host_stats = ViewerStats {
                            fps,
                            kbps,
                            width,
                            height,
                            ..Default::default()
                        };
                    }
                    HostStatusUpdate::Peer { label } => self.host_peer = Some(label),
                    HostStatusUpdate::Disconnected { .. } => {
                        self.host_connected = false;
                        self.host_indicator_active = false;
                        self.host_indicator_device = None;
                        self.host_peer = None;
                        self.host_stats = ViewerStats::default();
                    }
                    HostStatusUpdate::Stopped => {
                        self.host_running = false;
                        self.host_connected = false;
                        self.host_indicator_active = false;
                        self.host_indicator_device = None;
                        self.host_peer = None;
                        self.host_relay = false;
                    }
                },
                HostEvent::Indicator(update) => match update {
                    HostIndicatorUpdate::Active { device } => {
                        self.host_indicator_active = true;
                        self.host_indicator_device = Some(device);
                    }
                    HostIndicatorUpdate::Hidden => {
                        self.host_indicator_active = false;
                        self.host_indicator_device = None;
                    }
                    HostIndicatorUpdate::Peer { device } => {
                        self.host_indicator_device = Some(device);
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
                        decision: ApprovalDecision::Local(decision),
                    });
                }
                HostEvent::ApprovalClosed(request_id) => {
                    self.approvals
                        .retain(|approval| approval.request_id != request_id);
                }
                HostEvent::UpdateInstalling(message) => {
                    self.logs.push(format!("remote update: {message}"));
                    self.close_for_update = true;
                }
            }
        }
    }

    fn process_pending_events(&mut self, ctx: &egui::Context) {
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
            let mut mac_lookup: Option<Option<String>> = None;
            if let Some(rx) = self.pending_sessions[index].mac_rx.as_mut() {
                match rx.try_recv() {
                    Ok(found) => mac_lookup = Some(found),
                    Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => {
                        mac_lookup = Some(None);
                    }
                    Err(tokio::sync::mpsc::error::TryRecvError::Empty) => {}
                }
            }
            if let Some(found) = mac_lookup {
                let mut remembered = None;
                {
                    let pending = &mut self.pending_sessions[index];
                    pending.mac_rx = None;
                    if pending.phase == PendingPhase::Error
                        && pending.mac.trim().is_empty()
                        && !pending.target.to_ascii_lowercase().starts_with("relay:")
                    {
                        if let Some(raw) = found {
                            if let Some(mac) = transfer::normalize_mac(&raw) {
                                pending.mac = mac.clone();
                                remembered =
                                    Some((pending.host_id.clone(), pending.target.clone(), mac));
                            }
                        }
                    }
                }
                if let Some((host_id, target, mac)) = remembered {
                    if self.config.remember_mac(&host_id, &target, &mac) {
                        self.save_config();
                    }
                }
            }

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
                let was_waking = self.pending_sessions[index].phase == PendingPhase::Waking;
                let mut connect_with_password = false;
                let mut loaded_saved = false;
                match result {
                    Ok(info) => {
                        let saved_lookup = {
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
                        };
                        let mut remember_mac = None;
                        {
                            let pending = &mut self.pending_sessions[index];
                            pending.contact_rx = None;
                            pending.wake_deadline = None;
                            pending.wake_next_probe = None;
                            pending.wake_last_error = None;
                            if !info.hostname.trim().is_empty() {
                                pending.hostname = info.hostname;
                            }
                            if !info.host_id.trim().is_empty() {
                                pending.host_id = info.host_id;
                            }
                            pending.address = info.address;
                            pending.error = None;
                            if let Some(mac) = info.mac.as_deref().and_then(transfer::normalize_mac)
                            {
                                pending.mac = mac.clone();
                                remember_mac =
                                    Some((pending.host_id.clone(), pending.target.clone(), mac));
                            }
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
                        if let Some((host_id, target, mac)) = remember_mac {
                            if self.config.remember_mac(&host_id, &target, &mac) {
                                self.save_config();
                            }
                        }
                        let _ = was_waking;
                        if loaded_saved {
                            self.toast_success("Saved password loaded");
                        }
                        if connect_with_password {
                            self.start_pending_connect(id, true, loaded_saved, ctx);
                        }
                    }
                    Err(err) => {
                        if was_waking {
                            let now = Instant::now();
                            let mut expired_message: Option<String> = None;
                            {
                                let pending = &mut self.pending_sessions[index];
                                pending.contact_rx = None;
                                if pending
                                    .wake_deadline
                                    .is_some_and(|deadline| deadline <= now)
                                {
                                    pending.phase = PendingPhase::Error;
                                    pending.wake_deadline = None;
                                    pending.wake_next_probe = None;
                                    pending.error = Some(format!(
                                        "The host still did not answer after the wake packet ({err}). Check that Wake-on-LAN is enabled in its BIOS and network adapter."
                                    ));
                                    expired_message = pending.error.clone();
                                } else {
                                    pending.wake_last_error = Some(err);
                                    let delay = pending
                                        .wake_deadline
                                        .map(|deadline| deadline.saturating_duration_since(now))
                                        .unwrap_or(Duration::from_secs(2))
                                        .min(Duration::from_secs(2));
                                    pending.wake_next_probe = Some(now + delay);
                                }
                            }
                            if expired_message.is_some() {
                                self.toast("Host did not wake in time", true);
                            }
                        } else {
                            let needs_mac_lookup = {
                                let pending = &mut self.pending_sessions[index];
                                pending.contact_rx = None;
                                pending.phase = PendingPhase::Error;
                                pending.error = Some(err);
                                pending.mac.trim().is_empty()
                                    && !pending.target.to_ascii_lowercase().starts_with("relay:")
                            };
                            if needs_mac_lookup {
                                self.spawn_mac_lookup(id);
                            }
                        }
                    }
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
                let view_only = pending.view_only || self.view_only_mode;
                let host_key = if !host_id.trim().is_empty() {
                    host_id.clone()
                } else {
                    target.clone()
                };
                let saved_places = self.config.places_for_host(&host_key);
                let remembered_display = self.config.remembered_display(&host_key);
                let pending_tool = pending.tool;
                let auto_terminal = pending.open_terminal || pending_tool == Some(ToolMode::Cli);
                let auto_files = pending.open_files || pending_tool == Some(ToolMode::Files);
                let saved_login = if !host_id.trim().is_empty() {
                    secrets::get_login(&host_id).ok().flatten()
                } else {
                    None
                };
                let login_user = saved_login
                    .as_ref()
                    .map(|login| login.username.clone())
                    .unwrap_or_default();
                let login_password = saved_login
                    .as_ref()
                    .map(|login| login.password.clone())
                    .unwrap_or_default();
                let has_saved_credentials = saved_login
                    .as_ref()
                    .is_some_and(|login| !login.password.is_empty());
                let saved_login_ref = saved_login.is_some();
                let now = Instant::now();
                let initial_clipboard = if hello.clipboard {
                    rdesk_core::clipboard::get()
                } else {
                    None
                };
                let buffer_pool = pending
                    .handle
                    .as_ref()
                    .map(ViewerHandle::buffer_pool)
                    .unwrap_or_else(|| Arc::new(BufferPool::new()));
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
                    view_only,
                    texture: None,
                    frame_size: Some((hello.width, hello.height)),
                    pending_frames: VecDeque::new(),
                    pending_rgba: None,
                    buffer_pool,
                    frame_decoder: None,
                    decode_in_flight: 0,
                    decode_epoch: 0,
                    canvas_rgba: Vec::new(),
                    background: false,
                    texture_dirty: false,
                    partial_mode: false,
                    cursor_overlay: false,
                    cursor_shape: "default".to_string(),
                    video_codec: String::new(),
                    video_generation: 0,
                    video_generation_frames: 0,
                    video_decode_ms: 0.0,
                    ui_prepare_ms: 0.0,
                    video_queue: viewer::VideoQueueMetrics::default(),
                    video_keyframe_requests: 0,
                    last_profile_log: now,
                    video_empty_before: false,
                    video_fallback: false,
                    video_requested: true,
                    pending_update_task: None,
                    connected_at: now,
                    first_frame_keyframe_requested: false,
                    first_frame_jpeg_fallback_sent: false,
                    tool: pending_tool,
                    displays: Vec::new(),
                    selected_display: None,
                    display_restored: false,
                    remembered_display,
                    display_pref_changed: false,
                    pressed_keys: HashMap::new(),
                    pressed_buttons: HashSet::new(),
                    reconnecting: false,
                    reconnect_attempts: 0,
                    reconnect_after: None,
                    latency_ms: None,
                    quality_choice: None,
                    auto_preset: initial_preset,
                    auto_received: 0,
                    auto_dropped: 0,
                    auto_decode_ms: 0.0,
                    auto_last_change: now,
                    auto_ceiling: 2,
                    auto_next_tick: now + Duration::from_secs(2),
                    host_file_v2: hello.file_transfer_v2,
                    host_file_v3: hello.file_transfer_v3,
                    file_transfer_v2: hello.file_transfer_v2,
                    clipboard_enabled: hello.clipboard,
                    last_local_clipboard: initial_clipboard,
                    last_clipboard_poll: now,
                    secure_login: hello.secure_login,
                    sas_supported: hello.sas,
                    secure_desktop: false,
                    was_secure_desktop: false,
                    sign_in_open: false,
                    sign_in_focus_requested: false,
                    login_user,
                    login_password,
                    show_login_password: false,
                    remember_login: true,
                    login_status: None,
                    has_saved_credentials,
                    saved_login_ref,
                    auto_sign_in_pending: None,
                    saved_logins_dirty: false,
                    shell_supported: !hello.shell.trim().is_empty(),
                    shell_kind: hello.shell.clone(),
                    terminal_open: false,
                    terminal_status: TerminalStatus::Idle,
                    terminal_output: String::new(),
                    terminal_message: None,
                    terminal_input: String::new(),
                    terminal_history: Vec::new(),
                    terminal_history_index: None,
                    terminal_focus: false,
                    files_open: false,
                    files_path: String::new(),
                    files_home: String::new(),
                    files_drives: Vec::new(),
                    files_entries: Vec::new(),
                    files_error: None,
                    saved_places,
                    places_changed: false,
                    transfers: Vec::new(),
                    next_transfer_id: util::now_ms().max(1),
                    pending_uploads: Vec::new(),
                    new_folder_open: false,
                    new_folder_name: String::new(),
                    delete_confirm: None,
                    toast_request: None,
                    menu_open: false,
                    maximized: false,
                    fullscreen: false,
                });
                if let Some(session) = self.sessions.last_mut() {
                    if auto_files {
                        session.open_files_panel();
                    } else if auto_terminal {
                        session.open_terminal_panel();
                    }
                    if session.connected {
                        if let Some(handle) = session.handle.as_ref() {
                            handle.send(ClientMsg::SetViewOnly {
                                enabled: session.view_only,
                            });
                        }
                    }
                }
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
            | ViewerEvent::Frame(_)
            | ViewerEvent::VideoFrame { .. }
            | ViewerEvent::VideoQueue(_)
            | ViewerEvent::VideoMode { .. }
            | ViewerEvent::VideoFailed(_)
            | ViewerEvent::RemoteUpdateResult { .. }
            | ViewerEvent::StreamMode(_)
            | ViewerEvent::CursorMode(_)
            | ViewerEvent::Cursor(_)
            | ViewerEvent::Clipboard(_)
            | ViewerEvent::ShellStarted(_)
            | ViewerEvent::ShellOutput(_)
            | ViewerEvent::ShellExited(_)
            | ViewerEvent::FileList { .. }
            | ViewerEvent::FileStart { .. }
            | ViewerEvent::FileChunk { .. }
            | ViewerEvent::FileChunks { .. }
            | ViewerEvent::FileDone { .. }
            | ViewerEvent::FileOpDone(_) => {}
        }
    }

    fn process_session_events(&mut self) {
        let ids: Vec<u64> = self.sessions.iter().map(|session| session.id).collect();
        for id in ids {
            for _ in 0..64 {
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
                    session.host_file_v2 = hello.file_transfer_v2;
                    session.host_file_v3 = hello.file_transfer_v3;
                    session.file_transfer_v2 = hello.file_transfer_v2;
                    session.clipboard_enabled = hello.clipboard;
                    if hello.clipboard {
                        session.last_local_clipboard = rdesk_core::clipboard::get();
                        session.last_clipboard_poll = Instant::now();
                    }
                    session.secure_login = hello.secure_login;
                    session.sas_supported = hello.sas;
                    session.shell_supported = !hello.shell.trim().is_empty();
                    session.shell_kind = hello.shell.clone();
                    session.video_codec.clear();
                    session.video_generation = 0;
                    session.video_generation_frames = 0;
                    session.video_empty_before = false;
                    session.video_fallback = false;
                    session.video_requested = true;
                    session.connected_at = Instant::now();
                    session.first_frame_keyframe_requested = false;
                    session.first_frame_jpeg_fallback_sent = false;
                    session.pending_frames.clear();
                    session.clear_pending_rgba();
                    session.decode_epoch = session.decode_epoch.wrapping_add(1);
                    session.partial_mode = false;
                    session.cursor_overlay = false;
                    session.cursor_shape = "default".to_string();
                    session.display_restored = false;
                    session.hello = Some(hello);
                }
                if !host_id.is_empty() && host_id != self.config.id {
                    config::remember_recent(&mut self.config, &target, &hostname, &host_id);
                    config::touch_address_entry(&mut self.config, &target, &hostname, &host_id);
                }
                if self.sessions[index].tool.is_none() {
                    // Refresh the stream settings after a reconnect: the tab may
                    // have moved between active and background while offline.
                    let preset = self.sessions[index]
                        .quality_choice
                        .unwrap_or(self.sessions[index].auto_preset);
                    self.sessions[index].send_preset_start(preset);
                }
                if was_reconnecting {
                    let terminal_open = self.sessions[index].terminal_open;
                    let files_open = self.sessions[index].files_open;
                    if terminal_open {
                        let session = &mut self.sessions[index];
                        if session.shell_supported {
                            session.terminal_status = TerminalStatus::Starting;
                            session.terminal_message = None;
                            session.terminal_focus = true;
                            if let Some(handle) = session.handle.as_ref() {
                                handle.send(ClientMsg::ShellStart);
                            }
                        } else {
                            session.terminal_status = TerminalStatus::Exited;
                            session.terminal_message = Some(
                                "This host does not support the remote CLI. Update rDesk on that machine."
                                    .to_string(),
                            );
                        }
                    }
                    if files_open {
                        let path = self.sessions[index].files_path.clone();
                        self.sessions[index].request_file_list(path);
                    }
                    self.toast_success(format!("Reconnected to {hostname}"));
                }
                true
            }
            ViewerEvent::Frame(bytes) => {
                let session = &mut self.sessions[index];
                session.auto_received = session.auto_received.saturating_add(1);
                let header = bytes.len() >= 18
                    && u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
                        == rdesk_core::protocol::FRAME_MAGIC;
                let partial = header && (bytes[4] & rdesk_core::protocol::FRAME_FLAG_PARTIAL) != 0;
                if partial {
                    session.partial_mode = true;
                    if session.pending_frames.len() >= 24 {
                        session.pending_frames.pop_front();
                        session.auto_dropped = session.auto_dropped.saturating_add(1);
                    }
                    session.pending_frames.push_back(bytes);
                } else {
                    if !session.pending_frames.is_empty() {
                        let dropped = session.pending_frames.len() as u32;
                        session.auto_dropped = session.auto_dropped.saturating_add(dropped);
                        session.pending_frames.clear();
                    }
                    session.decode_epoch = session.decode_epoch.wrapping_add(1);
                    session.pending_frames.push_back(bytes);
                }
                true
            }
            ViewerEvent::VideoFrame {
                width,
                height,
                rgba,
                decode_ms,
            } => {
                let session = &mut self.sessions[index];
                session.video_generation_frames = session.video_generation_frames.saturating_add(1);
                session.video_empty_before = false;
                session.video_decode_ms = if session.video_decode_ms == 0.0 {
                    decode_ms
                } else {
                    session.video_decode_ms * 0.8 + decode_ms * 0.2
                };
                session.replace_pending_rgba(width, height, rgba);
                true
            }
            ViewerEvent::VideoQueue(metrics) => {
                self.sessions[index].video_queue = metrics;
                true
            }
            ViewerEvent::VideoMode {
                enabled,
                codec,
                width: _,
                height: _,
                generation,
            } => {
                let mut fallback_message = false;
                {
                    let session = &mut self.sessions[index];
                    session.decode_epoch = session.decode_epoch.wrapping_add(1);
                    if enabled {
                        if session.video_fallback {
                            session.video_requested = false;
                            session.video_codec.clear();
                            session.pending_frames.clear();
                            let preset = session.quality_choice.unwrap_or(session.auto_preset);
                            session.send_preset_start(preset);
                        } else if session.video_empty_before {
                            session.video_fallback = true;
                            session.video_requested = false;
                            session.video_codec.clear();
                            session.video_generation = 0;
                            session.video_empty_before = false;
                            session.pending_frames.clear();
                            let preset = session.quality_choice.unwrap_or(session.auto_preset);
                            session.send_preset_start(preset);
                            fallback_message = true;
                        } else {
                            if session.texture.is_none() {
                                session.connected_at = Instant::now();
                                session.first_frame_keyframe_requested = false;
                                session.first_frame_jpeg_fallback_sent = false;
                            }
                            session.video_requested = true;
                            session.video_generation = generation;
                            session.video_generation_frames = 0;
                            session.video_codec = codec;
                            session.pending_frames.clear();
                        }
                    } else {
                        session.video_empty_before = !session.video_fallback
                            && !session.video_codec.is_empty()
                            && session.video_generation_frames == 0;
                        session.video_requested = false;
                        session.video_generation = 0;
                        session.video_codec.clear();
                        session.pending_frames.clear();
                    }
                }
                if fallback_message {
                    self.toast(
                        "Host H.264 encoder is unavailable — using JPEG screen updates",
                        false,
                    );
                }
                true
            }
            ViewerEvent::VideoFailed(message) => {
                let session = &mut self.sessions[index];
                session.video_requested = false;
                session.video_codec.clear();
                session.video_generation = 0;
                session.video_generation_frames = 0;
                session.video_empty_before = false;
                session.video_fallback = true;
                session.pending_frames.clear();
                session.clear_pending_rgba();
                session.decode_epoch = session.decode_epoch.wrapping_add(1);
                let preset = session.quality_choice.unwrap_or(session.auto_preset);
                if let Some(handle) = session.handle.as_ref() {
                    handle.send(ClientMsg::ViewerLog {
                        message: format!("viewer H.264 fallback: {message}"),
                    });
                }
                session.send_preset_start(preset);
                self.toast(
                    "H.264 stream unavailable — switched to JPEG screen updates",
                    false,
                );
                true
            }
            ViewerEvent::RemoteUpdateResult { ok, message } => {
                if let Some(key) = self.sessions[index].pending_update_task.take() {
                    let result = if ok { Ok(message) } else { Err(message) };
                    let _ = self
                        .update_tx
                        .send(UpdateTaskEvent::Done { id: key, result });
                }
                true
            }
            ViewerEvent::StreamMode(partial) => {
                self.sessions[index].partial_mode = partial;
                true
            }
            ViewerEvent::CursorMode(enabled) => {
                self.sessions[index].cursor_overlay = enabled;
                true
            }
            ViewerEvent::Cursor(shape) => {
                self.sessions[index].cursor_shape = shape;
                true
            }
            ViewerEvent::Clipboard(text) => {
                let _ = rdesk_core::clipboard::set(&text);
                for session in &mut self.sessions {
                    if session.clipboard_enabled {
                        session.last_local_clipboard = Some(text.clone());
                    }
                }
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
                secure,
            } => {
                let close_sign_in;
                {
                    let session = &mut self.sessions[index];
                    session.stats = ViewerStats {
                        fps,
                        kbps,
                        width,
                        height,
                        capture_ms,
                        encode_ms,
                    };
                    let was_input = session.input_enabled;
                    session.input_enabled = input_enabled;
                    if was_input && !input_enabled {
                        release_session_input(session);
                    }
                    let was_secure = session.secure_desktop;
                    session.secure_desktop = secure;
                    close_sign_in =
                        was_secure && !secure || !session.input_allowed() || !input_enabled;
                }
                if close_sign_in {
                    let session = &mut self.sessions[index];
                    if session.sign_in_open {
                        session.close_sign_in();
                    } else {
                        session.login_password.clear();
                    }
                }
                true
            }
            ViewerEvent::Latency(ms) => {
                self.sessions[index].latency_ms = Some(ms);
                true
            }
            ViewerEvent::InputState(enabled) => {
                let close_sign_in;
                {
                    let session = &mut self.sessions[index];
                    let was = session.input_enabled;
                    session.input_enabled = enabled;
                    if was && !enabled {
                        release_session_input(session);
                    }
                    close_sign_in = !enabled || !session.input_allowed();
                }
                if close_sign_in && self.sessions[index].sign_in_open {
                    self.sessions[index].close_sign_in();
                }
                true
            }
            ViewerEvent::Displays(displays, selected) => {
                let session = &mut self.sessions[index];
                session.displays = displays;
                session.selected_display = Some(selected);
                if !session.display_restored {
                    session.display_restored = true;
                    let remembered = session.remembered_display;
                    if let Some(remembered) = remembered {
                        let offered = session
                            .displays
                            .iter()
                            .any(|display| display.index == remembered);
                        if offered && remembered != selected {
                            session.selected_display = Some(remembered);
                            if let Some(handle) = session.handle.as_ref() {
                                handle.send(ClientMsg::SelectDisplay { index: remembered });
                            }
                        }
                    }
                }
                true
            }
            ViewerEvent::ShellStarted(shell) => {
                let session = &mut self.sessions[index];
                session.shell_kind = shell;
                session.terminal_status = TerminalStatus::Running;
                session.terminal_message = None;
                true
            }
            ViewerEvent::ShellOutput(data) => {
                self.sessions[index].append_terminal_output(&data);
                true
            }
            ViewerEvent::ShellExited(message) => {
                let session = &mut self.sessions[index];
                session.terminal_status = TerminalStatus::Exited;
                session.terminal_message = Some(if message.trim().is_empty() {
                    "The remote CLI exited.".to_string()
                } else {
                    message
                });
                true
            }
            ViewerEvent::FileList {
                path,
                home,
                drives,
                entries,
                error,
            } => {
                let session = &mut self.sessions[index];
                session.files_path = path;
                session.files_home = home;
                session.files_drives = drives;
                session.files_entries = entries;
                session.files_error = if error.is_empty() { None } else { Some(error) };
                if session.files_error.is_none() && !session.pending_uploads.is_empty() {
                    let items = std::mem::take(&mut session.pending_uploads);
                    let directory = session.files_path.clone();
                    session.start_upload_items_into(&directory, items);
                }
                true
            }
            ViewerEvent::FileStart {
                transfer_id,
                name,
                size,
            } => {
                let session = &mut self.sessions[index];
                let mut cancel_failed = false;
                if let Some(transfer) = session
                    .transfers
                    .iter_mut()
                    .find(|transfer| transfer.id == transfer_id)
                {
                    if !name.trim().is_empty() {
                        transfer.name = name;
                    }
                    transfer.total = size;
                    if transfer.direction == TransferDirection::Down {
                        if let Err(err) = transfer.begin_download() {
                            transfer.state = TransferState::Error;
                            transfer.error = Some(err);
                            transfer.speed = 0.0;
                            cancel_failed = true;
                        }
                    }
                }
                if cancel_failed {
                    if let Some(handle) = self.sessions[index].handle.as_ref() {
                        handle.send(ClientMsg::FileTransferCancel { transfer_id });
                    }
                }
                true
            }
            ViewerEvent::FileChunk { transfer_id, data } => {
                self.sessions[index].handle_download_chunks(transfer_id, vec![data]);
                true
            }
            ViewerEvent::FileChunks {
                transfer_id,
                chunks,
            } => {
                self.sessions[index].handle_download_chunks(transfer_id, chunks);
                true
            }
            ViewerEvent::FileDone { transfer_id, error } => {
                self.sessions[index].handle_file_done(transfer_id, error);
                true
            }
            ViewerEvent::FileOpDone(error) => {
                let session = &mut self.sessions[index];
                if error.is_empty() {
                    let path = session.files_path.clone();
                    session.request_file_list(path);
                } else {
                    session.files_error = Some(error);
                }
                true
            }
            ViewerEvent::Info(message) => {
                let session = &mut self.sessions[index];
                session.status = message.clone();
                session.login_status = Some(message);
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
                if let Some(key) = self.sessions[index].pending_update_task.take() {
                    let _ = self.update_tx.send(UpdateTaskEvent::Done {
                        id: key,
                        result: Err(
                            "Connection closed before the host answered the update request"
                                .to_string(),
                        ),
                    });
                }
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
            session.video_codec.clear();
            session.pending_frames.clear();
            session.clear_pending_rgba();
            session.decode_epoch = session.decode_epoch.wrapping_add(1);
            session.partial_mode = false;
            session.secure_desktop = false;
            session.was_secure_desktop = false;
            if session.sign_in_open {
                session.close_sign_in();
            }
            session.mark_transfers_interrupted("Connection lost");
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

    fn process_reconnects(&mut self, ctx: &egui::Context) {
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
            let tools_only = self.sessions[index].tool.is_some();
            let view_only = self.sessions[index].view_only;
            let background = self.sessions[index].background;
            let buffer_pool = self.sessions[index].buffer_pool.clone();
            let (handle, rx) = viewer::start(
                target,
                password,
                config,
                resume,
                tools_only,
                view_only,
                background,
                Some(ctx.clone()),
                Some(buffer_pool),
            );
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
            session.video_codec.clear();
            session.pending_frames.clear();
            session.clear_pending_rgba();
            session.decode_epoch = session.decode_epoch.wrapping_add(1);
            session.partial_mode = false;
            if session.sign_in_open {
                session.close_sign_in();
            }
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

    fn active_screen_session_for_host(&self, host_id: &str) -> Option<usize> {
        let relay_target = format!("relay:{host_id}");
        self.sessions.iter().position(|session| {
            session.tool.is_none()
                && session.connected
                && !session.reconnecting
                && session.error.is_none()
                && session.handle.is_some()
                && session.pending_update_task.is_none()
                && session
                    .hello
                    .as_ref()
                    .is_some_and(|hello| {
                        hello.host_id == host_id || session.target == relay_target
                    })
        })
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
        // Reuse an open screen session to the host instead of opening a second
        // connection; the update result comes back over that existing session.
        if let Some(index) = self.active_screen_session_for_host(&id) {
            self.updating_hosts.insert(id.clone());
            self.task_labels.insert(id.clone(), label);
            self.update_approval_codes.remove(&id);
            self.sessions[index].pending_update_task = Some(id);
            if let Some(handle) = self.sessions[index].handle.as_ref() {
                handle.send(ClientMsg::RemoteUpdate);
            }
            return;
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
        let password = if password.trim().is_empty() {
            self.saved_password_for_host(&host_id, &target)
                .unwrap_or_default()
        } else {
            password
        };
        match action {
            HostMenuAction::ViewOnly => {
                if self.remote_update_enabled {
                    let host_id = if host_id.trim().is_empty() {
                        None
                    } else {
                        Some(host_id)
                    };
                    self.open_connection(target, Some(label), host_id, None, true, None);
                }
            }
            HostMenuAction::ToggleViewOnly => {}
            HostMenuAction::OpenCli | HostMenuAction::OpenFiles => {
                let host_id = if host_id.trim().is_empty() {
                    None
                } else {
                    Some(host_id)
                };
                let tool = if action == HostMenuAction::OpenCli {
                    ToolMode::Cli
                } else {
                    ToolMode::Files
                };
                self.open_connection(target, Some(label), host_id, None, false, Some(tool));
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
        let needs_password = request.password.trim().is_empty();
        let mut password = request.password.clone();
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
            if needs_password {
                ui.add_space(12.0);
                modal_field_label(ui, "Host password");
                rdesk_text_input(
                    ui,
                    &mut password,
                    "Host password",
                    true,
                    f32::INFINITY,
                    false,
                );
                ui.add(
                    egui::Label::new(
                        RichText::new(
                            "Approval prompts cannot be accepted while the host GUI is closed. Enter the host password or save it once by connecting with the password.",
                        )
                        .size(10.0)
                        .color(theme_muted()),
                    )
                    .wrap(),
                );
            }
            ui.add_space(14.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if modal_button(
                    ui,
                    confirm_label,
                    ModalButtonKind::Danger,
                    !needs_password || !password.trim().is_empty(),
                ) {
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
            let mut request = self.confirm_request.take().expect("confirm request");
            if needs_password {
                request.password = password.trim().to_string();
            }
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
        let comparison = self.comparison_version();
        let devices: Vec<RelayDevice> = self
            .relay_devices
            .iter()
            .filter(|device| {
                device.id != self.config.id
                    && device_needs_update(device, &comparison)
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
                egui::Key::R => {
                    self.remote_update_enabled = !self.remote_update_enabled;
                    if self.remote_update_enabled {
                        self.page = Page::Home;
                        self.home_tab = HomeTab::Relay;
                        self.active_tab = None;
                        self.refresh_published_version();
                        self.refresh_relay_devices();
                        self.toast(
                            "Remote update and view-only mode enabled — Relay tab and view-only options are available",
                            false,
                        );
                    } else {
                        self.set_view_only_mode(false);
                        if self.home_tab == HomeTab::Relay {
                            self.home_tab = HomeTab::Saved;
                        }
                        self.toast("Remote update and view-only mode disabled", false);
                    }
                }
                egui::Key::M => self.open_master_dialog(),
                _ => {}
            }
        }
    }

    fn open_master_dialog(&mut self) {
        self.master_dialog_setup = false;
        self.master_dialog_busy = false;
        self.master_dialog_draft.clear();
        self.master_dialog_confirm.clear();
        self.master_dialog_error = None;
        self.master_dialog_open = true;
    }

    fn open_master_dialog_setup(&mut self) {
        self.master_dialog_setup = true;
        self.master_dialog_busy = false;
        self.master_dialog_draft.clear();
        self.master_dialog_confirm.clear();
        self.master_dialog_error = None;
        self.master_dialog_open = true;
    }

    fn close_master_dialog(&mut self) {
        self.master_dialog_open = false;
        self.master_dialog_busy = false;
        self.master_dialog_setup = false;
        self.master_dialog_draft.clear();
        self.master_dialog_confirm.clear();
        self.master_dialog_error = None;
    }

    fn master_password_modal(&mut self, ctx: &egui::Context) {
        if !self.master_dialog_open {
            return;
        }
        let setup = self.master_dialog_setup;
        let busy = self.master_dialog_busy;
        let draft = &mut self.master_dialog_draft;
        let confirm = &mut self.master_dialog_confirm;
        let error = self.master_dialog_error.clone();
        let mut cancel = false;
        let mut submit = false;
        let response = rdesk_modal(ctx, "master-password", 470.0, |ui| {
            let title = if setup {
                "Set your master password"
            } else {
                "Change master password"
            };
            let copy = if setup {
                "Choose a hidden system master password for this computer. It is kept separate from the host password shown on Home and works as an alternate password for direct and relay connections. Anyone who knows it can connect without an approval prompt, so make it long. It does not replace the host password."
            } else {
                "Enter a new hidden system master password for this computer. It is kept separate from the host password shown on Home and works as an alternate password for connections. Anyone who knows it can connect without an approval prompt. Active viewers stay connected."
            };
            let close_clicked =
                modal_header(ui, ModalTone::Accent, ModalIcon::Key, title, copy, !busy);
            if close_clicked {
                cancel = true;
            }
            ui.add_space(12.0);
            ui.add_enabled_ui(!busy, |ui| {
                modal_field_label(ui, "Master password");
                rdesk_text_input(
                    ui,
                    &mut *draft,
                    "At least 12 characters",
                    true,
                    f32::INFINITY,
                    false,
                );
                ui.add_space(8.0);
                modal_field_label(ui, "Confirm master password");
                rdesk_text_input(ui, &mut *confirm, "", true, f32::INFINITY, false);
            });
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
            let can_submit = !busy && draft.len() >= 12 && draft.len() <= 64 && *draft == *confirm;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if modal_button(
                    ui,
                    if setup { "Skip for now" } else { "Cancel" },
                    ModalButtonKind::Secondary,
                    !busy,
                ) {
                    cancel = true;
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let submit_label = if busy {
                        "Saving…"
                    } else if setup {
                        "Set master password"
                    } else {
                        "Change password"
                    };
                    if modal_button(ui, submit_label, ModalButtonKind::Primary, can_submit) {
                        submit = true;
                    }
                });
            });
        });
        if !busy && response.should_close() {
            cancel = true;
        }
        if cancel {
            if setup {
                self.config.master_password_set = true;
                self.save_config();
            }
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
        if self.service_mode {
            self.master_dialog_busy = true;
            self.master_dialog_error = None;
            self.request_service_master_password(draft);
            return;
        }
        self.config.master_password = draft.clone();
        self.config.master_password_set = true;
        self.save_config();
        if let Some(handle) = self.host_handle.as_ref() {
            handle.set_master_password(if draft.is_empty() { None } else { Some(draft) });
        }
        self.close_master_dialog();
        if setup {
            self.toast_success("Master password set separately from the host password on Home.");
        } else {
            self.toast_success(
                "Master password changed. The host password on Home was not changed.",
            );
        }
    }

    fn update_modal(&mut self, ctx: &egui::Context) {
        if !self.update_dialog_open {
            return;
        }
        let Some(check) = self.update_check.clone() else {
            self.update_dialog_open = false;
            return;
        };
        let installing = self.update_installing;
        let notes = check.notes.clone().filter(|notes| !notes.trim().is_empty());
        let mut cancel = false;
        let mut install = false;
        let response = rdesk_modal(ctx, "update-available", 520.0, |ui| {
            let title = format!("rDesk {} is available", check.latest_version);
            let copy = format!(
                "You have v{}. The update downloads the newest installer, verifies its SHA-256, and starts it.",
                check.current_version
            );
            if modal_header(
                ui,
                ModalTone::Accent,
                ModalIcon::Server,
                &title,
                &copy,
                !installing,
            ) {
                cancel = true;
            }
            if let Some(notes) = notes.as_ref() {
                ui.add_space(10.0);
                modal_field_label(ui, "Release notes");
                egui::ScrollArea::vertical()
                    .max_height(190.0)
                    .show(ui, |ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(notes).size(10.5).color(theme_text_soft()),
                            )
                            .wrap(),
                        );
                    });
            }
            if !cfg!(windows) {
                ui.add_space(8.0);
                ui.add(
                    egui::Label::new(
                        RichText::new(
                            "Automatic installer launch is Windows-only. On Linux, rebuild the AppImage with scripts/build-appimage.sh or update through your package manager.",
                        )
                        .size(10.0)
                        .color(theme_muted()),
                    )
                    .wrap(),
                );
            }
            ui.add_space(12.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if cfg!(windows)
                    && modal_button(
                        ui,
                        if installing {
                            "Installing…"
                        } else {
                            "Install update"
                        },
                        ModalButtonKind::Primary,
                        !installing,
                    )
                {
                    install = true;
                }
                if modal_button(ui, "Later", ModalButtonKind::Secondary, !installing) {
                    cancel = true;
                }
            });
        });
        if !installing && response.should_close() {
            cancel = true;
        }
        if cancel {
            self.update_dialog_open = false;
            return;
        }
        if install && !installing {
            self.install_update(check);
        }
    }

    fn decode_pending_frames(&mut self, ctx: &egui::Context) {
        const MAX_DECODE_JOBS: usize = 4;
        for session in &mut self.sessions {
            let mut upload_batch = FrameUploadBatch::default();
            let prepare_started = Instant::now();
            if let Some((width, height, rgba)) = session.pending_rgba.take() {
                let old = std::mem::replace(&mut session.canvas_rgba, rgba);
                if !old.is_empty() {
                    session.buffer_pool.release(old);
                }
                session.frame_size = Some((width, height));
                upload_batch.mark_full();
            }
            if let Some(decoder) = session.frame_decoder.as_ref() {
                let results = decoder.drain();
                for result in results {
                    session.decode_in_flight = session.decode_in_flight.saturating_sub(1);
                    apply_decoded_frame(session, result, &mut upload_batch);
                }
            }
            if !upload_batch.is_empty() {
                flush_frame_upload(ctx, session, &mut upload_batch);
                let prepare_ms = prepare_started.elapsed().as_secs_f32() * 1000.0;
                session.ui_prepare_ms = if session.ui_prepare_ms == 0.0 {
                    prepare_ms
                } else {
                    session.ui_prepare_ms * 0.8 + prepare_ms * 0.2
                };
            }

            while session.decode_in_flight < MAX_DECODE_JOBS
                && !session.pending_frames.is_empty()
            {
                let bytes = session
                    .pending_frames
                    .pop_front()
                    .expect("pending frame queue checked above");
                let job = frames::DecodeJob {
                    epoch: session.decode_epoch,
                    bytes,
                    has_canvas: session.frame_size.is_some() && !session.canvas_rgba.is_empty(),
                };
                if session.frame_decoder.is_none() {
                    session.frame_decoder = frames::FrameDecoder::spawn(ctx.clone());
                }
                if let Some(decoder) = session.frame_decoder.as_ref() {
                    if decoder.submit(job) {
                        session.decode_in_flight += 1;
                        continue;
                    }
                    break;
                }
                // Spawning the decoder thread failed; decode synchronously
                // rather than dropping the frame.
                let result = frames::decode_job(job);
                let mut upload_batch = FrameUploadBatch::default();
                apply_decoded_frame(session, result, &mut upload_batch);
                flush_frame_upload(ctx, session, &mut upload_batch);
            }
        }
    }

    fn process_clipboard_sync(&mut self) {
        if let Some(index) = self.active_session_index() {
            self.sessions[index].poll_clipboard(false);
        }
    }

    /// Match each session's host stream rate to whether its tab is visible.
    /// Active sessions run at the chosen preset; background sessions stream at
    /// 5 fps and skip texture uploads until they are selected again.
    fn sync_session_streaming(&mut self, ctx: &egui::Context) {
        let active_id = match self.active_tab {
            Some(TabId::Session(id)) => Some(id),
            _ => None,
        };
        let now = Instant::now();
        for session in &mut self.sessions {
            let background = session_is_background(active_id, session.id);
            if session.background == background {
                continue;
            }
            session.background = background;
            session.auto_received = 0;
            session.auto_dropped = 0;
            session.auto_decode_ms = 0.0;
            session.auto_last_change = now;
            session.auto_next_tick = now + Duration::from_secs(2);
            if session.connected && !session.reconnecting && session.error.is_none() {
                let preset = session.quality_choice.unwrap_or(session.auto_preset);
                session.send_preset_start(preset);
                if !background && !session.video_codec.is_empty() {
                    if let Some(handle) = session.handle.as_ref() {
                        handle.send(ClientMsg::RequestKeyframe);
                    }
                    session.video_keyframe_requests =
                        session.video_keyframe_requests.saturating_add(1);
                }
            }
            if !background && session.texture_dirty {
                upload_session_canvas(ctx, session);
            }
        }
    }

    fn needs_fast_repaint(&self) -> bool {
        if let Some(index) = self.active_session_index() {
            let session = &self.sessions[index];
            if session.reconnecting
                || !session.connected
                || (session.error.is_none() && session.texture.is_none())
                || (session.tool.is_some() && !session.files_open && !session.terminal_open)
            {
                return true;
            }
        }
        if let Some(TabId::Pending(id)) = self.active_tab {
            if let Some(pending) = self.pending_sessions.iter().find(|pending| pending.id == id) {
                if matches!(
                    pending.phase,
                    PendingPhase::Contacting | PendingPhase::Waking | PendingPhase::Connecting
                ) {
                    return true;
                }
            }
        }
        false
    }

    fn process_adaptive_presets(&mut self) {
        let now = Instant::now();
        for index in 0..self.sessions.len() {
            let due = {
                let session = &self.sessions[index];
                session.connected
                    && !session.reconnecting
                    && session.error.is_none()
                    && !session.background
                    && session.quality_choice.is_none()
                    && session.video_codec.is_empty()
                    && session.auto_next_tick <= now
            };
            if !due {
                continue;
            }
            let session = &mut self.sessions[index];
            session.auto_next_tick = now + Duration::from_secs(2);
            let received = std::mem::take(&mut session.auto_received);
            let dropped = std::mem::take(&mut session.auto_dropped);
            let decode_ms = session.auto_decode_ms;
            if received < 4 {
                continue;
            }
            let current = session.auto_preset;
            let preset_index = current.index();
            let host_fps = session.stats.fps;
            let host_slow = host_fps > 0.0 && host_fps < current.fps() as f32 * 0.9;
            let drop_ratio = dropped as f32 / received as f32;
            if drop_ratio > 0.15 || decode_ms > 26.0 || host_slow {
                if preset_index > 0
                    && now.duration_since(session.auto_last_change) > Duration::from_secs(3)
                {
                    if host_slow {
                        session.auto_ceiling = preset_index - 1;
                    }
                    let next = ViewerPreset::from_index(preset_index - 1);
                    session.auto_preset = next;
                    session.auto_last_change = now;
                    session.send_preset_start(next);
                }
            } else if drop_ratio < 0.04
                && decode_ms < 14.0
                && preset_index < 2
                && preset_index < session.auto_ceiling
                && now.duration_since(session.auto_last_change) > Duration::from_secs(15)
            {
                let next = ViewerPreset::from_index(preset_index + 1);
                session.auto_preset = next;
                session.auto_last_change = now;
                session.send_preset_start(next);
            }
        }
    }

    fn process_session_timers(&mut self) {
        let mut toasts: Vec<(String, bool)> = Vec::new();
        let mut first_frame_fallback = false;
        for session in &mut self.sessions {
            session.refresh_transfers();
            // Some hardware H.264 encoders advertise a stream but never emit a
            // usable first keyframe. Ask for a keyframe, then fall back to JPEG
            // if no frame has appeared, instead of spinning forever.
            if session.connected
                && !session.reconnecting
                && session.error.is_none()
                && session.texture.is_none()
                && session.pending_frames.is_empty()
                && session.pending_rgba.is_none()
                && !session.video_codec.is_empty()
                && !session.video_fallback
            {
                let elapsed = session.connected_at.elapsed();
                if elapsed >= Duration::from_millis(1200)
                    && !session.first_frame_keyframe_requested
                {
                    session.first_frame_keyframe_requested = true;
                    if let Some(handle) = session.handle.as_ref() {
                        handle.send(ClientMsg::RequestKeyframe);
                        handle.send(ClientMsg::ViewerLog {
                            message: "viewer requested a keyframe while waiting for the first H.264 frame"
                                .to_string(),
                        });
                    }
                    session.video_keyframe_requests =
                        session.video_keyframe_requests.saturating_add(1);
                }
                if elapsed >= Duration::from_secs(4) && !session.first_frame_jpeg_fallback_sent {
                    session.first_frame_jpeg_fallback_sent = true;
                    session.video_requested = false;
                    session.video_fallback = true;
                    session.video_codec.clear();
                    session.video_generation = 0;
                    session.video_generation_frames = 0;
                    session.video_empty_before = false;
                    session.pending_frames.clear();
                    session.decode_epoch = session.decode_epoch.wrapping_add(1);
                    let preset = session.quality_choice.unwrap_or(session.auto_preset);
                    if let Some(handle) = session.handle.as_ref() {
                        handle.send(ClientMsg::ViewerLog {
                            message: "first H.264 frame timed out; falling back to JPEG"
                                .to_string(),
                        });
                    }
                    session.send_preset_start(preset);
                    first_frame_fallback = true;
                }
            }
            if let Some(at) = session.auto_sign_in_pending {
                if at.elapsed() >= Duration::from_secs(5) {
                    session.auto_sign_in_pending = None;
                    if session.secure_desktop && !session.sign_in_open {
                        session.sign_in_open = true;
                        session.sign_in_focus_requested = true;
                        session.login_status = Some(
                            "Sign-in did not complete. Check the account and password.".to_string(),
                        );
                    }
                }
            }
            if !session.secure_desktop {
                session.auto_sign_in_pending = None;
            }
            if !session.input_allowed() && session.sign_in_open {
                session.close_sign_in();
            }
            if let Some((message, error)) = session.toast_request.take() {
                toasts.push((message, error));
            }
        }
        if first_frame_fallback {
            toasts.push((
                "Host H.264 stream did not start — using JPEG screen updates".to_string(),
                false,
            ));
        }
        for (message, error) in toasts {
            self.toast(message, error);
        }
    }

    fn log_viewer_profile(&mut self) {
        let Some(index) = self.active_session_index() else {
            return;
        };
        let now = Instant::now();
        let session = &mut self.sessions[index];
        if !session.connected || session.reconnecting || session.error.is_some() {
            return;
        }
        if session.stats.fps <= 0.0
            || now.duration_since(session.last_profile_log) < Duration::from_secs(5)
        {
            return;
        }
        session.last_profile_log = now;
        let keyframe_requests = session
            .video_queue
            .keyframe_requests
            .saturating_add(session.video_keyframe_requests);
        let stream = if session.video_codec.is_empty() {
            "JPEG"
        } else {
            "H.264"
        };
        eprintln!(
            "rdesk: viewer {stream} {:.1} fps | decode jpeg {:.1} ms h264 {:.1} ms | ui prepare {:.1} ms | queue drops {} resyncs {} keyframe requests {}",
            session.stats.fps,
            session.auto_decode_ms,
            session.video_decode_ms,
            session.ui_prepare_ms,
            session.video_queue.queue_drops,
            session.video_queue.resyncs,
            keyframe_requests,
        );
    }

    fn persist_session_preferences(&mut self) {
        let mut config_dirty = false;
        let mut refresh_logins = false;
        for index in 0..self.sessions.len() {
            let host_key = {
                let session = &self.sessions[index];
                session
                    .hello
                    .as_ref()
                    .map(|hello| hello.host_id.clone())
                    .filter(|id| !id.trim().is_empty())
                    .unwrap_or_else(|| session.target.clone())
            };
            let places_update = if self.sessions[index].places_changed {
                self.sessions[index].places_changed = false;
                Some(self.sessions[index].saved_places.clone())
            } else {
                None
            };
            if let Some(places) = places_update {
                self.config.set_places_for_host(&host_key, places);
                config_dirty = true;
            }
            let display_update = if self.sessions[index].display_pref_changed {
                self.sessions[index].display_pref_changed = false;
                self.sessions[index].remembered_display
            } else {
                None
            };
            if let Some(display) = display_update {
                if self.config.remembered_display(&host_key) != Some(display) {
                    self.config.remember_display(&host_key, display);
                    config_dirty = true;
                }
            }
            if self.sessions[index].saved_logins_dirty {
                self.sessions[index].saved_logins_dirty = false;
                refresh_logins = true;
            }
        }
        if config_dirty {
            self.save_config();
        }
        if refresh_logins {
            self.saved_logins = secrets::list_logins().unwrap_or_default();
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

    fn set_view_only_mode(&mut self, enabled: bool) {
        self.view_only_mode = enabled;
        for session in &mut self.sessions {
            session.view_only = enabled;
            if enabled {
                release_session_input(session);
            }
            if session.connected {
                if let Some(handle) = session.handle.as_ref() {
                    handle.send(ClientMsg::SetViewOnly { enabled });
                }
            }
        }
        for pending in &mut self.pending_sessions {
            pending.view_only = enabled;
        }
    }

    fn toggle_tab_view_only(&mut self, tab_id: TabId) {
        if !self.remote_update_enabled {
            return;
        }
        match tab_id {
            TabId::Session(id) => {
                if let Some(session) = self.sessions.iter_mut().find(|session| session.id == id) {
                    session.view_only = !session.view_only;
                    if session.view_only {
                        release_session_input(session);
                    }
                    if session.connected {
                        if let Some(handle) = session.handle.as_ref() {
                            handle.send(ClientMsg::SetViewOnly {
                                enabled: session.view_only,
                            });
                        }
                    }
                }
            }
            TabId::Pending(id) => {
                if let Some(pending) = self
                    .pending_sessions
                    .iter_mut()
                    .find(|pending| pending.id == id)
                {
                    pending.view_only = !pending.view_only;
                }
            }
        }
    }

    fn handle_viewer_hotkeys(&mut self, ctx: &egui::Context) {
        let Some(index) = self.active_session_index() else {
            return;
        };
        let events = ctx.input(|input| input.events.clone());
        let mut toggle_fullscreen = false;
        let mut close_menu = false;
        let mut close_sign_in = false;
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
                    if self.sessions[index].sign_in_open {
                        close_sign_in = true;
                        consume_escape = true;
                    } else if self.sessions[index].menu_open {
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
        } else if close_sign_in {
            self.sessions[index].close_sign_in();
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

    fn sync_window_title(&mut self, ctx: &egui::Context) {
        let desired = if self.view_only_mode {
            "rDesk — View Only"
        } else {
            "rDesk"
        };
        if self.window_title != desired {
            self.window_title = desired.to_string();
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(desired.to_string()));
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

    fn sync_connection_indicator_window(&mut self, ctx: &egui::Context) {
        let visible = self.host_indicator_active;
        if visible != self.connection_indicator_was_visible {
            self.connection_indicator_was_visible = visible;
            // The root window may be minimized, hidden in the tray, or
            // occluded. Force one full UI pass so egui creates/removes the
            // deferred floating indicator viewport even while the root is not
            // being painted.
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaintWhileHidden);
        }
    }

    fn connection_indicator(&self, ctx: &egui::Context) {
        let visible = self.host_indicator_active;
        if !visible {
            return;
        }
        let device = self
            .host_indicator_device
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
                    builder.with_position(egui::pos2(size.x - 360.0 - 18.0, 18.0));
            }
        }
        let indicator_id = egui::ViewportId::from_hash_of("rdesk-connection-indicator");
        ctx.show_viewport_deferred(indicator_id, builder, move |ui, _class| {
            draw_connection_indicator(ui, device.as_deref());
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
            let session_id = self
                .active_session_index()
                .map(|index| self.sessions[index].id)
                .or_else(|| self.sessions.first().map(|session| session.id));
            if let Some(id) = session_id {
                self.active_tab = Some(TabId::Session(id));
                if let Some(session) = self.sessions.iter_mut().find(|session| session.id == id) {
                    session.open_files_panel();
                }
            } else {
                self.toast("Connect to a device before transferring files.", false);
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
        if sidebar_nav_item_badge(
            ui,
            NavIcon::History,
            "Activity",
            showing_page && self.page == Page::Activity,
            (self.activity_unread > 0).then_some(self.activity_unread),
        ) {
            self.active_tab = None;
            self.page = Page::Activity;
            self.activity_unread = 0;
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
            self.start_update_check(true);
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

    fn activity_page(&mut self, ui: &mut Ui) {
        self.activity_unread = 0;
        let activity = self.activity.clone();
        let mut clear = false;
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new("ACTIVITY")
                                .size(10.5)
                                .color(theme_accent_text())
                                .strong()
                                .family(semibold_family()),
                        );
                        ui.label(
                            RichText::new("Activity")
                                .size(29.0)
                                .strong()
                                .family(semibold_family())
                                .color(theme_text()),
                        );
                        ui.label(
                            RichText::new(
                                "Routine app and session messages appear here instead of popping up over your work.",
                            )
                            .size(12.5)
                            .color(theme_muted()),
                        );
                    });
                    ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                        if rdesk_button(
                            ui,
                            "Clear",
                            ModalButtonKind::Secondary,
                            !activity.is_empty(),
                            ButtonSize::Small,
                            ButtonIcon::Trash,
                            0.0,
                        ) {
                            clear = true;
                        }
                    });
                });
                ui.add_space(16.0);
                if activity.is_empty() {
                    egui::Frame::new()
                        .fill(theme_panel())
                        .stroke(Stroke::new(1.0, theme_border()))
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(Margin::symmetric(14, 12))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new("No activity yet")
                                    .size(12.0)
                                    .strong()
                                    .family(semibold_family())
                                    .color(theme_text_soft()),
                            );
                            ui.label(
                                RichText::new(
                                    "Connection, update, and settings messages will appear here.",
                                )
                                .size(11.0)
                                .color(theme_muted()),
                            );
                        });
                } else {
                    for entry in activity.iter().rev() {
                        let age = format_notice_age(entry.at.elapsed());
                        egui::Frame::new()
                            .fill(theme_panel())
                            .stroke(Stroke::new(1.0, theme_border()))
                            .corner_radius(CornerRadius::same(10))
                            .inner_margin(Margin::symmetric(12, 9))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    let (icon_rect, _) = ui.allocate_exact_size(
                                        egui::vec2(18.0, 18.0),
                                        Sense::hover(),
                                    );
                                    draw_toast_icon(
                                        &ui.painter_at(icon_rect),
                                        entry.kind,
                                        icon_rect.center(),
                                    );
                                    ui.vertical(|ui| {
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(&entry.text)
                                                    .size(12.0)
                                                    .color(theme_text_soft()),
                                            )
                                            .wrap(),
                                        );
                                        ui.label(
                                            RichText::new(age)
                                                .size(10.0)
                                                .color(theme_muted()),
                                        );
                                    });
                                });
                            });
                        ui.add_space(6.0);
                    }
                }
            });
        if clear {
            self.activity.clear();
            self.activity_unread = 0;
        }
    }

    fn home_page(&mut self, ui: &mut Ui) {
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
                            if rdesk_button(
                                ui,
                                "End session",
                                ModalButtonKind::Danger,
                                !self.service_mode,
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
        let row_height = ui.available_height().max(280.0);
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
                egui::vec2(left_content, row_height),
                Layout::top_down(Align::Min),
                |ui| {
                    ui.set_width(left_content);
                    ui.set_min_height(row_height);
                    egui::ScrollArea::vertical()
                        .id_salt("home-device-column")
                        .auto_shrink([false, false])
                        .max_height(row_height)
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            self.device_card(ui);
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
                        });
                },
            );
            ui.add_space(gutter);
            ui.add_space(gutter);
            ui.allocate_ui_with_layout(
                egui::vec2(right_width, row_height),
                Layout::top_down(Align::Min),
                |ui| {
                    ui.set_width(right_width);
                    ui.set_min_height(row_height);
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
                if rdesk_button(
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
                    if rdesk_button(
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
            rdesk_text_input(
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
                if rdesk_button(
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
                if rdesk_button(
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
            RichText::new(if self.service_mode {
                "Changing the password here updates the Windows service."
            } else if self.host_running {
                "New connections use the current password. Active sessions stay connected."
            } else {
                "Optional fallback for password access. The normal flow is an on-device approval."
            })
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
            let service_mode = self.service_mode;
            let running = self.host_running;
            let status_title = if service_mode {
                "Hosted by the Windows service"
            } else if running {
                "Ready for connections"
            } else {
                "Remote control is off"
            };
            let status_detail = if service_mode {
                format!(
                    "Listening on port {} · managed by the Windows service",
                    self.host_port.unwrap_or(self.config.host_port)
                )
            } else if running {
                format!("Listening on {}", self.direct_address())
            } else {
                "Start hosting to accept encrypted sessions.".to_string()
            };
            ui.vertical(|ui| {
                ui.label(
                    RichText::new(status_title)
                        .size(12.5)
                        .strong()
                        .family(semibold_family())
                        .color(theme_text()),
                );
                ui.label(RichText::new(status_detail).size(10.0).color(theme_muted()));
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if service_mode {
                    egui::Frame::new()
                        .fill(theme_inset_bg())
                        .stroke(Stroke::new(1.0, theme_border()))
                        .corner_radius(CornerRadius::same(9))
                        .inner_margin(Margin::symmetric(8, 4))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new("Windows service")
                                    .size(10.0)
                                    .color(theme_text_soft()),
                            );
                        });
                } else if rdesk_button(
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
                        self.start_host(ui.ctx());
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
                let monitor_before = self.config.monitor_index;
                rdesk_combobox(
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
                if self.config.monitor_index != monitor_before {
                    if self.service_mode {
                        let ui_config = self.service_ui_config();
                        self.request_service_set_config(ui_config);
                    } else {
                        self.save_config();
                    }
                }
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
                    if self.service_mode {
                        let ui_config = self.service_ui_config();
                        self.request_service_set_config(ui_config);
                    } else {
                        if let Some(handle) = self.host_handle.as_ref() {
                            handle.set_allow_multiple(allow_multiple);
                        }
                        self.save_config();
                    }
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
            rdesk_text_input_shell(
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
                    if rdesk_button(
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
            let list_height = ui.available_height().max(120.0);
            egui::ScrollArea::vertical()
                .id_salt("home-host-list")
                .auto_shrink([false, false])
                .max_height(list_height)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    match self.home_tab {
                        HomeTab::Saved => self.saved_hosts_list(ui),
                        HomeTab::Recent => self.recent_hosts_list(ui),
                        HomeTab::Relay => self.relay_hosts_list(ui),
                    }
                });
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
        let (connect, _, menu) = draw_device_grid(ui, &cards, self.remote_update_enabled);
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
                false,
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
                if rdesk_button(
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
            let (connect, _, menu) = draw_device_grid(ui, &cards, self.remote_update_enabled);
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
                self.open_connection(entry.target.clone(), hostname, host_id, None, false, None);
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
            let (connect, _, menu) = draw_device_grid(ui, &cards, self.remote_update_enabled);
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
                    false,
                    None,
                );
            }
        }
    }

    fn relay_hosts_list(&mut self, ui: &mut Ui) {
        let comparison = self.comparison_version();
        let devices: Vec<RelayDevice> = self
            .relay_devices
            .iter()
            .filter(|device| device.id != self.config.id)
            .cloned()
            .collect();
        let updateable = devices
            .iter()
            .filter(|device| device_needs_update(device, &comparison))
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
                if rdesk_button(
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
                if rdesk_button(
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
                let needs_update = device_needs_update(device, &comparison);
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
        let (connect, update, menu) = draw_device_grid(ui, &cards, self.remote_update_enabled);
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
            self.open_connection(id.clone(), Some(name), Some(id), None, false, None);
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
            let name_response = rdesk_text_input_shell(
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
            let target_response = rdesk_text_input_shell(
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
            rdesk_text_area(ui, &mut notes, 3);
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
                rdesk_text_input_shell(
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
                if rdesk_button(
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
                        if rdesk_button(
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
                                            && rdesk_button(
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
                                                    if rdesk_button(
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
                false,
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
                        if rdesk_button(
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
                if self.service_mode {
                    ui.add_space(12.0);
                    egui::Frame::new()
                        .fill(theme_inset_bg())
                        .stroke(Stroke::new(1.0, theme_border()))
                        .corner_radius(CornerRadius::same(9))
                        .inner_margin(Margin::symmetric(11, 8))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                let (icon_rect, _) = ui.allocate_exact_size(
                                    egui::vec2(15.0, 15.0),
                                    Sense::hover(),
                                );
                                LucideIcon::Server.draw(
                                    &ui.painter_at(icon_rect),
                                    icon_rect.center(),
                                    theme_accent_text(),
                                    15.0,
                                );
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(
                                            "Host settings are saved by the rDesk Windows service. Password changes apply to new sessions; port, display, or relay changes need a service restart, and the app will ask before restarting it.",
                                        )
                                        .size(10.5)
                                        .color(theme_muted()),
                                    )
                                    .wrap(),
                                );
                            });
                        });
                }
                if self.service_restart_required {
                    ui.add_space(12.0);
                    egui::Frame::new()
                        .fill(theme_amber_bg())
                        .stroke(Stroke::new(1.0, theme_amber()))
                        .corner_radius(CornerRadius::same(9))
                        .inner_margin(Margin::symmetric(11, 8))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                let (icon_rect, _) = ui.allocate_exact_size(
                                    egui::vec2(15.0, 15.0),
                                    Sense::hover(),
                                );
                                LucideIcon::RefreshCw.draw(
                                    &ui.painter_at(icon_rect),
                                    icon_rect.center(),
                                    theme_amber_text(),
                                    15.0,
                                );
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(
                                            "Settings saved. Restart the rDesk Windows service to apply the new port, display, or relay settings.",
                                        )
                                        .size(10.5)
                                        .color(theme_text_soft()),
                                    )
                                    .wrap(),
                                );
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if rdesk_button(
                                        ui,
                                        "Restart service",
                                        ModalButtonKind::Primary,
                                        true,
                                        ButtonSize::Small,
                                        ButtonIcon::Refresh,
                                        0.0,
                                    ) {
                                        self.settings_confirm =
                                            Some(SettingsConfirm::RestartService);
                                    }
                                });
                            });
                        });
                }
                if self.host_running && !self.service_mode {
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
                            if rdesk_button(
                                ui,
                                "New ID",
                                ModalButtonKind::Secondary,
                                !self.host_running && !self.service_mode,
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
                            rdesk_text_input_shell(
                                ui,
                                &mut self.config.password,
                                "",
                                !self.show_password,
                                150.0,
                                true,
                                Some((LucideIcon::LockKeyhole, 16.0)),
                                Some(&mut self.show_password),
                            );
                            if rdesk_button(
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
        let locked = self.host_running && !self.service_mode;
        let relay_configured = !self.config.relay_url.trim().is_empty();
        let relay_url = self.config.relay_url.trim().to_string();
        let relay_status = if self.relay_checking {
            "checking…".to_string()
        } else if self.host_running {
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
                        rdesk_number_input(ui, &mut self.config.host_port, 1024..=65535, !locked);
                    },
                );
                settings_row(
                    ui,
                    "Discovery port",
                    "UDP port for 9-digit ID announcements on the LAN.",
                    |ui| {
                        rdesk_number_input(
                            ui,
                            &mut self.config.discovery_port,
                            1024..=65535,
                            !locked,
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
                            if rdesk_button(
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
                let mut minimize_to_tray = self.config.minimize_to_tray;
                settings_switch_row(
                    ui,
                    "Minimize to tray on close",
                    "Hide the window instead of quitting; reopen or quit from the tray icon.",
                    &mut minimize_to_tray,
                );
                if minimize_to_tray != self.config.minimize_to_tray {
                    self.config.minimize_to_tray = minimize_to_tray;
                    self.config.minimize_to_tray_explicit = true;
                }
                let service_mode = self.service_mode;
                settings_row(
                    ui,
                    "Start host on launch",
                    "Begin listening automatically when rDesk opens.",
                    |ui| {
                        if service_mode {
                            egui::Frame::new()
                                .fill(theme_inset_bg())
                                .stroke(Stroke::new(1.0, theme_border()))
                                .corner_radius(CornerRadius::same(9))
                                .inner_margin(Margin::symmetric(8, 4))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new("Windows service")
                                            .size(10.0)
                                            .color(theme_text_soft()),
                                    );
                                });
                        } else {
                            toggle_switch(ui, &mut self.config.auto_start);
                        }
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
        let locked = self.host_running && !self.service_mode;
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
                        ui.add_enabled_ui(!locked, |ui| {
                            rdesk_combobox(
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
                        rdesk_combobox(ui, "settings-quality", selected, 180.0, |ui| {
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
        let saved_logins = self.saved_logins.clone();
        let mut forget: Option<String> = None;
        let mut forget_login: Option<String> = None;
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
                                        if rdesk_button(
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
                if !saved_logins.is_empty() {
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new("Windows sign-ins")
                            .size(10.0)
                            .strong()
                            .family(semibold_family())
                            .color(theme_muted()),
                    );
                    ui.add_space(2.0);
                    for login in &saved_logins {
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
                                        Color32::from_rgba_unmultiplied(0, 113, 255, 23),
                                        Stroke::new(
                                            1.0,
                                            Color32::from_rgba_unmultiplied(0, 113, 255, 46),
                                        ),
                                        StrokeKind::Inside,
                                    );
                                    draw_settings_icon(
                                        &painter,
                                        SettingsIcon::Key,
                                        icon_rect.center(),
                                        theme_accent_text(),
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
                                            ui.label(
                                                RichText::new("Windows sign-in")
                                                    .size(11.5)
                                                    .strong()
                                                    .family(semibold_family())
                                                    .color(theme_text()),
                                            );
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(format_id(&login.host_id))
                                                        .size(10.0)
                                                        .monospace()
                                                        .color(theme_muted()),
                                                )
                                                .truncate(),
                                            );
                                        },
                                    );
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if rdesk_button(
                                            ui,
                                            "Forget",
                                            ModalButtonKind::Danger,
                                            true,
                                            ButtonSize::Small,
                                            ButtonIcon::Trash,
                                            0.0,
                                        ) {
                                            forget_login = Some(login.host_id.clone());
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
                                "Saved passwords and Windows sign-ins are encrypted for this user on this machine. They are not synced or uploaded. Forgetting one removes it immediately. Windows sign-ins are typed into the remote screen only when you press Sign in in the viewer.",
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
        if let Some(host_id) = forget_login {
            self.forget_saved_login(&host_id);
        }
    }

    fn forget_saved_login(&mut self, host_id: &str) -> bool {
        let host_id = host_id.trim();
        if host_id.is_empty() {
            return false;
        }
        match secrets::forget_login(host_id) {
            Ok(()) => {
                self.saved_logins = secrets::list_logins().unwrap_or_default();
                self.toast("Saved Windows sign-in removed", false);
                true
            }
            Err(err) => {
                self.toast(err, true);
                false
            }
        }
    }

    fn settings_about(&mut self, ui: &mut Ui) {
        let mut copy_version = false;
        let mut check_updates = false;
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
                        if rdesk_button(
                            ui,
                            if self.update_checking {
                                "Checking…"
                            } else {
                                "Check for updates"
                            },
                            ModalButtonKind::Text,
                            !self.update_checking && !self.update_installing,
                            ButtonSize::Regular,
                            ButtonIcon::Refresh,
                            0.0,
                        ) {
                            check_updates = true;
                        }
                        if rdesk_button(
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
        if check_updates {
            self.start_update_check(false);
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
        let mut next = self.config.clone();
        if next.password.len() < 6 || next.password.len() > 64 {
            self.toast("Password must be between 6 and 64 characters.", true);
            return;
        }
        if !next.relay_url.trim().is_empty() {
            let Ok(base) = rdesk_core::relay::normalize_base(&next.relay_url) else {
                self.toast("The relay server address is not valid.", true);
                return;
            };
            if next.relay_secret.trim().len() < 16 {
                self.toast("The relay secret must be at least 16 characters.", true);
                return;
            }
            next.relay_url = base;
            next.relay_secret = next.relay_secret.trim().to_string();
        }
        next = next.validate();
        self.config = next;
        if self.service_mode {
            let ui_config = self.service_ui_config();
            self.save_config();
            self.request_service_set_config(ui_config);
            return;
        }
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
                            session.view_only,
                            self.remote_update_enabled,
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
                            pending.view_only,
                            self.remote_update_enabled,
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
        if action == HostMenuAction::ToggleViewOnly {
            self.toggle_tab_view_only(tab_id);
            return;
        }
        if matches!(action, HostMenuAction::OpenCli | HostMenuAction::OpenFiles) {
            match tab_id {
                TabId::Session(id) => {
                    self.active_tab = Some(TabId::Session(id));
                    if let Some(session) = self.sessions.iter_mut().find(|session| session.id == id)
                    {
                        if action == HostMenuAction::OpenCli {
                            session.open_terminal_panel();
                        } else {
                            session.open_files_panel();
                        }
                    }
                }
                TabId::Pending(id) => {
                    self.active_tab = Some(TabId::Pending(id));
                    if let Some(pending) = self
                        .pending_sessions
                        .iter_mut()
                        .find(|pending| pending.id == id)
                    {
                        let tool = if action == HostMenuAction::OpenCli {
                            ToolMode::Cli
                        } else {
                            ToolMode::Files
                        };
                        if pending.tool.is_some() {
                            pending.tool = Some(tool);
                        } else if tool == ToolMode::Cli {
                            pending.open_terminal = true;
                        } else {
                            pending.open_files = true;
                        }
                    }
                    self.toast(
                        if action == HostMenuAction::OpenCli {
                            "The remote CLI will open when the connection is ready."
                        } else {
                            "Remote files will open when the connection is ready."
                        },
                        false,
                    );
                }
            }
            return;
        }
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
                                                            PendingPhase::Waking => {
                                                                "Waiting for the host to wake…"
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
                                        if pending.phase == PendingPhase::Waking {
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
                                                ui.vertical(|ui| {
                                                    ui.label(
                                                        RichText::new("Wake packet sent")
                                                            .size(11.5)
                                                            .strong()
                                                            .family(semibold_family())
                                                            .color(theme_text()),
                                                    );
                                                    ui.label(
                                                        RichText::new(format!(
                                                            "Waiting for {} to wake and answer…",
                                                            if pending.hostname.trim().is_empty() {
                                                                pending.target.as_str()
                                                            } else {
                                                                pending.hostname.as_str()
                                                            }
                                                        ))
                                                        .size(10.5)
                                                        .color(theme_muted()),
                                                    );
                                                });
                                            });
                                        }
                                        if pending.phase == PendingPhase::Error
                                            && pending.address.trim().is_empty()
                                        {
                                            ui.add_space(12.0);
                                            egui::Frame::new()
                                                .fill(theme_inset_bg())
                                                .stroke(Stroke::new(1.0, theme_border()))
                                                .corner_radius(CornerRadius::same(9))
                                                .inner_margin(Margin::same(12))
                                                .show(ui, |ui| {
                                                    ui.set_width(ui.available_width());
                                                    ui.horizontal(|ui| {
                                                        let (icon_rect, _) = ui.allocate_exact_size(
                                                            egui::vec2(16.0, 16.0),
                                                            Sense::hover(),
                                                        );
                                                        LucideIcon::Power.draw(
                                                            &ui.painter_at(icon_rect),
                                                            icon_rect.center(),
                                                            theme_muted(),
                                                            15.0,
                                                        );
                                                        ui.label(
                                                            RichText::new(
                                                                "Wake this host on the local network",
                                                            )
                                                            .size(11.5)
                                                            .strong()
                                                            .family(semibold_family())
                                                            .color(theme_text()),
                                                        );
                                                    });
                                                    ui.add_space(3.0);
                                                    ui.add(
                                                        egui::Label::new(
                                                            RichText::new(
                                                                "Send a Wake-on-LAN magic packet, then wait up to a minute for the host to wake. Requires Wake-on-LAN in the host’s BIOS and network adapter.",
                                                            )
                                                            .size(10.0)
                                                            .color(theme_muted()),
                                                        )
                                                        .wrap(),
                                                    );
                                                    ui.add_space(8.0);
                                                    modal_field_label(ui, "Host MAC address");
                                                    rdesk_text_input_shell(
                                                        ui,
                                                        &mut pending.mac,
                                                        "AA:BB:CC:DD:EE:FF",
                                                        false,
                                                        f32::INFINITY,
                                                        false,
                                                        Some((LucideIcon::Power, 15.0)),
                                                        None,
                                                    );
                                                    ui.add_space(8.0);
                                                    let mac_valid = transfer::normalize_mac(&pending.mac).is_some();
                                                    if rdesk_button(
                                                        ui,
                                                        "Wake & retry",
                                                        ModalButtonKind::Primary,
                                                        mac_valid,
                                                        ButtonSize::Regular,
                                                        ButtonIcon::None,
                                                        0.0,
                                                    ) {
                                                        action = PendingAction::Wake;
                                                    }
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
                                            let password_response = rdesk_text_input_shell(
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
                                                if rdesk_button(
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
                                                if rdesk_button(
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
                                                if rdesk_button(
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
                                                if rdesk_button(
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
                                                    if rdesk_button(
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
        let ctx = ui.ctx().clone();
        match action {
            PendingAction::None => {}
            PendingAction::Close => self.close_pending(id),
            PendingAction::RetryContact => self.contact_pending(id),
            PendingAction::ConnectPassword => self.start_pending_connect(id, true, false, &ctx),
            PendingAction::AskApproval => self.start_pending_connect(id, false, false, &ctx),
            PendingAction::UsePassword => self.send_pending_password_proof(id),
            PendingAction::Wake => self.wake_pending(id),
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
                    let comparison = self.comparison_version();
                    let action = draw_viewer_session(
                        ui,
                        ctx,
                        &mut self.sessions[index],
                        &comparison,
                        self.remote_update_enabled,
                        self.view_only_mode,
                    );
                    match action {
                        ViewerAction::Close => self.close_session(id),
                        ViewerAction::ToggleViewOnlyMode => {
                            let next = !self.view_only_mode;
                            self.set_view_only_mode(next);
                        }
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
                        Page::Activity => self.activity_page(ui),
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
            match approval.decision {
                ApprovalDecision::Local(sender) => {
                    let _ = sender.send(accept);
                }
                ApprovalDecision::Service => {
                    self.service.respond_approval(&approval.request_id, accept);
                }
            }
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

    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        crate::apply_opaque_title_bar();
        self.process_external_events(ctx);
        self.process_host_events();
        self.sync_connection_indicator_window(ctx);
        if self.close_for_update {
            self.close_for_update = false;
            self.quitting = true;
            self.toast_success("Update installer started");
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        self.process_pending_events(ctx);
        self.process_pending_wakes();
        self.process_session_events();
        self.process_reconnects(ctx);
        self.process_background_events();
        self.sync_session_streaming(ctx);
        self.process_adaptive_presets();
        self.process_session_timers();
        self.log_viewer_profile();
        self.process_clipboard_sync();
        self.persist_session_preferences();
        self.handle_hidden_hotkeys(ctx);
        self.handle_viewer_hotkeys(ctx);
        self.sync_window_title(ctx);
        self.sync_fullscreen(ctx);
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
        self.decode_pending_frames(ctx);
        if self.active_tab.is_some() && !self.active_tab_exists() {
            self.select_fallback_tab();
        }
        if self.needs_fast_repaint() {
            ctx.request_repaint_after(Duration::from_millis(16));
        } else if self.host_handle.is_some()
            || !self.sessions.is_empty()
            || !self.pending_sessions.is_empty()
            || self.update_checking
            || self.update_installing
            || self.update_ui_rx.is_some()
            || self.remote_update_enabled
            || self.relay_loading
            || !self.updating_hosts.is_empty()
            || self.bulk_update.is_some()
            || !self.toasts.is_empty()
            || (self.page == Page::Activity && self.active_tab.is_none())
            || self.window_should_poll()
        {
            // Viewer events and decode workers wake the UI immediately; this
            // slow tick only services timers, clipboard polling, and toasts.
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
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
        self.approval_modal(&ctx);
        self.master_password_modal(&ctx);
        self.update_modal(&ctx);
        self.host_confirm_modal(&ctx);
        self.relay_setup_modal(&ctx);
        self.settings_confirm_modal(&ctx);
        self.address_dialog_modal(&ctx);
        self.address_delete_modal(&ctx);
        self.toasts(&ctx);
        self.connection_indicator(&ctx);
    }
}

fn relay_check_and_register(
    config: rdesk_core::relay::RelayConfig,
    id: String,
    host_port: u16,
) -> Result<rdesk_core::relay::RelayCheck, String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|err| format!("Could not start the relay check: {err}"))?;
    runtime.block_on(async move {
        let check = rdesk_core::relay::check(&config, &id).await?;
        if check.online {
            return Ok(check);
        }
        let _ = rdesk_core::relay::test_registration(&config, &id, host_port).await?;
        Ok(check)
    })
}

fn block_on_service<T, F>(future: F) -> Result<T, String>
where
    F: std::future::Future<Output = Result<T, String>>,
{
    match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime.block_on(future),
        Err(err) => Err(format!("Could not start the service request: {err}")),
    }
}

fn apply_service_config(config: &mut Config, host: &UiConfig) {
    if !host.id.trim().is_empty() {
        config.id = host.id.clone();
    }
    config.password = host.password.clone();
    config.master_password = host.master_password.clone();
    if !host.master_password.is_empty() {
        config.master_password_set = true;
    }
    config.host_port = host.host_port;
    config.discovery_port = host.discovery_port;
    config.monitor_index = host.monitor_index;
    config.allow_multiple_viewers = host.allow_multiple_viewers;
    config.relay_url = host.relay_url.clone();
    config.relay_secret = host.relay_secret.clone();
    config.auto_start = true;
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

#[allow(clippy::too_many_arguments)]
fn session_tab_widget(
    ui: &mut Ui,
    tab_id: TabId,
    title: &str,
    active: bool,
    view_only: bool,
    view_only_enabled: bool,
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
    let fill = if view_only {
        if active {
            Color32::from_rgb(246, 231, 209)
        } else if response.hovered() {
            Color32::from_rgba_unmultiplied(207, 133, 15, 46)
        } else {
            Color32::from_rgba_unmultiplied(207, 133, 15, 30)
        }
    } else if active {
        theme_bg()
    } else if response.hovered() {
        theme_surface_hover()
    } else {
        Color32::TRANSPARENT
    };
    let stroke = if active {
        if view_only {
            Stroke::new(1.0, Color32::from_rgba_unmultiplied(207, 133, 15, 120))
        } else {
            Stroke::new(1.0, Color32::from_rgba_unmultiplied(15, 23, 42, 31))
        }
    } else if view_only {
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(207, 133, 15, 70))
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
            Stroke::new(
                1.0,
                if view_only {
                    Color32::from_rgb(246, 231, 209)
                } else {
                    theme_bg()
                },
            ),
        );
    }
    let icon_center = egui::pos2(rect.left() + 18.0, rect.center().y);
    let icon_color = if view_only {
        theme_amber_text()
    } else if active {
        theme_accent_text()
    } else if response.hovered() {
        theme_text_soft()
    } else {
        theme_muted()
    };
    draw_monitor_icon(&painter, icon_center, icon_color, 14.0);
    let text_color = if view_only {
        theme_amber_text()
    } else if active {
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
            if view_only {
                Color32::from_rgba_unmultiplied(207, 133, 15, 48)
            } else {
                Color32::from_rgba_unmultiplied(15, 23, 42, 23)
            },
        );
    }
    LucideIcon::X.draw(
        &painter,
        close_rect.center(),
        if view_only {
            if close_response.hovered() {
                theme_amber_text()
            } else {
                theme_amber_text().gamma_multiply(0.85)
            }
        } else if close_response.hovered() {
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
        menu = host_context_menu(
            ui,
            host_id,
            saved_password,
            Some(view_only),
            view_only_enabled,
        );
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

fn context_menu_separator(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(188.0, 7.0), Sense::hover());
    ui.painter().line_segment(
        [
            egui::pos2(rect.left() + 3.0, rect.center().y),
            egui::pos2(rect.right() - 3.0, rect.center().y),
        ],
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(15, 23, 42, 31)),
    );
}

fn host_context_menu(
    ui: &mut Ui,
    host_id: &str,
    saved_password: bool,
    tab_view_only: Option<bool>,
    view_only_enabled: bool,
) -> Option<HostMenuAction> {
    let mut action = None;
    if view_only_enabled {
        if let Some(view_only) = tab_view_only {
            let label = if view_only {
                "Switch to full control"
            } else {
                "Switch to view only"
            };
            let icon = if view_only {
                LucideIcon::Eye
            } else {
                LucideIcon::EyeOff
            };
            if context_menu_item(ui, label, icon, false, true) {
                ui.close();
                return Some(HostMenuAction::ToggleViewOnly);
            }
        } else if context_menu_item(ui, "View-only session", LucideIcon::EyeOff, false, true) {
            ui.close();
            return Some(HostMenuAction::ViewOnly);
        }
        context_menu_separator(ui);
    }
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
    Keyboard,
    MousePointer,
    KeyRound,
    Folder,
    EyeOff,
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
        ViewerIcon::Keyboard => LucideIcon::Keyboard,
        ViewerIcon::MousePointer => LucideIcon::MousePointer,
        ViewerIcon::KeyRound => LucideIcon::KeyRound,
        ViewerIcon::Folder => LucideIcon::Folder,
        ViewerIcon::EyeOff => LucideIcon::EyeOff,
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

fn draw_connection_indicator(ui: &mut Ui, device: Option<&str>) {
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
    let subtitle = match device {
        Some(name) => format!("Connected device: {name}"),
        None => "Connected device".to_string(),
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

fn paint_viewer_stage_background(painter: &egui::Painter, rect: egui::Rect) {
    let center = Color32::from_rgb(24, 27, 38);
    let edge = Color32::from_rgb(7, 8, 11);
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
    let dot = Color32::from_rgba_unmultiplied(255, 255, 255, 4);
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
    let fill = if hot {
        Color32::from_rgba_unmultiplied(255, 255, 255, 31)
    } else {
        Color32::from_rgba_unmultiplied(255, 255, 255, 15)
    };
    let border = if hot {
        Color32::from_rgba_unmultiplied(90, 164, 255, 128)
    } else {
        Color32::from_rgba_unmultiplied(255, 255, 255, 36)
    };
    let text_color = if hot {
        Color32::WHITE
    } else {
        Color32::from_rgb(215, 221, 232)
    };
    let icon_color = Color32::from_rgb(138, 184, 248);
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
fn viewer_menu_separator(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(240.0, 9.0), Sense::hover());
    ui.painter().line_segment(
        [
            egui::pos2(rect.left() + 2.0, rect.center().y),
            egui::pos2(rect.right() - 2.0, rect.center().y),
        ],
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 26)),
    );
}
fn viewer_menu_item(ui: &mut Ui, icon: ViewerIcon, label: &str, danger: bool) -> bool {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(240.0, 32.0), Sense::click());
    let hovered = response.hovered();
    let painter = ui.painter_at(rect);
    if hovered {
        painter.rect_filled(
            rect,
            CornerRadius::same(7),
            Color32::from_rgba_unmultiplied(255, 255, 255, 26),
        );
    }
    let color = if danger {
        Color32::from_rgb(255, 143, 154)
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
fn viewer_select_visuals() -> egui::Visuals {
    let mut visuals = egui::Visuals::dark();
    let fill = Color32::from_rgb(16, 18, 24);
    let border = Color32::from_rgba_unmultiplied(255, 255, 255, 46);
    visuals.window_fill = Color32::from_rgb(25, 27, 34);
    visuals.panel_fill = visuals.window_fill;
    visuals.window_stroke = Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 41));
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
    enabled: bool,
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
    let visuals = viewer_select_visuals();
    let popup_visuals = visuals.clone();
    if !enabled {
        let label_now = options.get(chosen).cloned().unwrap_or_default();
        let galley = painter.layout_no_wrap(
            label_now,
            egui::FontId::proportional(10.0),
            Color32::from_rgba_unmultiplied(241, 243, 248, 165),
        );
        let rect = egui::Rect::from_min_max(
            select_rect.min,
            egui::pos2(select_rect.max.x, select_rect.min.y + 26.0),
        );
        painter.rect(
            rect,
            CornerRadius::same(6),
            Color32::from_rgb(16, 18, 24),
            Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 20)),
            StrokeKind::Inside,
        );
        painter.galley(
            egui::pos2(rect.left() + 8.0, rect.center().y - galley.size().y / 2.0),
            galley,
            Color32::from_rgba_unmultiplied(241, 243, 248, 165),
        );
        return None;
    }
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
fn physical_monitor_displays(
    displays: &[rdesk_core::protocol::DisplayInfo],
) -> Vec<&rdesk_core::protocol::DisplayInfo> {
    displays
        .iter()
        .filter(|display| display.index != capture::ALL_MONITORS_INDEX)
        .collect()
}

fn active_monitor_indices(
    physical: &[&rdesk_core::protocol::DisplayInfo],
    selected: Option<usize>,
) -> Vec<usize> {
    if physical.is_empty() {
        return Vec::new();
    }
    match selected {
        Some(index) if index == capture::ALL_MONITORS_INDEX => {
            physical.iter().map(|display| display.index).collect()
        }
        Some(index) if physical.iter().any(|display| display.index == index) => vec![index],
        _ => {
            let fallback = physical
                .iter()
                .find(|display| display.primary)
                .or_else(|| physical.first())
                .map(|display| display.index)
                .unwrap_or(0);
            vec![fallback]
        }
    }
}

/// Two-monitor hosts expose two toggle boxes: both on means the composite all
/// displays stream, one on means that single monitor. With 3+ monitors the
/// protocol can only represent one monitor or all displays, so physical boxes
/// are radio selections and an extra All displays box selects the composite.
fn next_monitor_selection(
    displays: &[rdesk_core::protocol::DisplayInfo],
    selected: Option<usize>,
    clicked: usize,
) -> Option<usize> {
    let physical = physical_monitor_displays(displays);
    if physical.len() < 2 {
        return None;
    }
    if clicked == capture::ALL_MONITORS_INDEX {
        if physical.len() > 2 && selected != Some(capture::ALL_MONITORS_INDEX) {
            return Some(capture::ALL_MONITORS_INDEX);
        }
        return None;
    }
    if !physical.iter().any(|display| display.index == clicked) {
        return None;
    }
    if physical.len() == 2 {
        let mut active = active_monitor_indices(&physical, selected);
        if active.contains(&clicked) {
            if active.len() <= 1 {
                return None;
            }
            active.retain(|index| *index != clicked);
        } else {
            active.push(clicked);
        }
        if active.len() == 1 {
            return Some(active[0]);
        }
        if active.len() == physical.len() {
            return Some(capture::ALL_MONITORS_INDEX);
        }
        return None;
    }
    if selected == Some(clicked) {
        None
    } else {
        Some(clicked)
    }
}

fn draw_viewer_monitor_boxes(
    ui: &mut Ui,
    session: &ViewerSession,
    stage_rect: egui::Rect,
) -> (Option<usize>, Vec<egui::Rect>) {
    let physical = physical_monitor_displays(&session.displays);
    if physical.len() < 2 {
        return (None, Vec::new());
    }
    let active_indices = active_monitor_indices(&physical, session.selected_display);
    let all_selected = session.selected_display == Some(capture::ALL_MONITORS_INDEX);
    let mut choices: Vec<(usize, String, String, bool)> = physical
        .iter()
        .map(|display| {
            let subtitle = if display.primary {
                format!("Primary · {}×{}", display.width, display.height)
            } else {
                format!("{}×{}", display.width, display.height)
            };
            (
                display.index,
                format!("Display {}", display.index + 1),
                subtitle,
                false,
            )
        })
        .collect();
    if physical.len() > 2 {
        let (width, height) = session
            .displays
            .iter()
            .find(|display| display.index == capture::ALL_MONITORS_INDEX)
            .map(|display| (display.width, display.height))
            .unwrap_or((0, 0));
        choices.push((
            capture::ALL_MONITORS_INDEX,
            "All displays".to_string(),
            format!("{width}×{height}"),
            true,
        ));
    }
    let count = choices.len();
    let margin = 12.0;
    let gap = 8.0;
    let available = stage_rect.width() - margin * 2.0 - gap * count.saturating_sub(1) as f32;
    let box_width = (available / count as f32).clamp(78.0, 148.0);
    let box_height = 44.0;
    let mut clicked = None;
    let mut rects = Vec::with_capacity(count);
    for (slot, (index, title, subtitle, all_box)) in choices.into_iter().enumerate() {
        let rect = egui::Rect::from_min_size(
            egui::pos2(
                stage_rect.left() + margin + slot as f32 * (box_width + gap),
                stage_rect.top() + margin,
            ),
            egui::vec2(box_width, box_height),
        );
        if rect.right() > stage_rect.right() - margin + 0.5 {
            break;
        }
        let active = if all_box {
            all_selected
        } else {
            active_indices.contains(&index)
        };
        let response = ui.interact(
            rect,
            ui.make_persistent_id(("viewer-monitor-box", session.id, index)),
            Sense::click(),
        );
        let hovered = response.hovered();
        let painter = ui.painter_at(rect);
        let fill = if active {
            if hovered {
                Color32::from_rgba_unmultiplied(31, 61, 108, 242)
            } else {
                Color32::from_rgba_unmultiplied(22, 43, 77, 232)
            }
        } else if hovered {
            Color32::from_rgba_unmultiplied(31, 36, 48, 238)
        } else {
            Color32::from_rgba_unmultiplied(17, 20, 27, 214)
        };
        let border = if active {
            Stroke::new(1.5, Color32::from_rgb(109, 168, 255))
        } else if hovered {
            Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 84))
        } else {
            Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 38))
        };
        painter.rect(rect, CornerRadius::same(9), fill, border, StrokeKind::Inside);
        let icon_color = if active {
            Color32::from_rgb(138, 184, 248)
        } else {
            Color32::from_rgb(170, 179, 195)
        };
        LucideIcon::Monitor.draw(
            &painter,
            egui::pos2(rect.left() + 19.0, rect.center().y),
            icon_color,
            16.0,
        );
        let check_center = egui::pos2(rect.right() - 15.0, rect.center().y);
        painter.circle_stroke(
            check_center,
            6.5,
            Stroke::new(1.0, if active { icon_color } else { border.color }),
        );
        if active {
            LucideIcon::Check.draw(&painter, check_center, icon_color, 10.0);
        }
        let text_x = rect.left() + 36.0;
        let text_width = (rect.right() - 27.0 - text_x).max(18.0);
        let title_galley = ellipsize(
            &painter,
            &title,
            semibold_font(10.2),
            Color32::from_rgb(241, 243, 248),
            text_width,
        );
        let title_y = rect.center().y - 11.0;
        painter.galley(
            egui::pos2(text_x, title_y),
            title_galley,
            Color32::from_rgb(241, 243, 248),
        );
        let subtitle_galley = ellipsize(
            &painter,
            &subtitle,
            regular_font(8.6),
            Color32::from_rgb(165, 177, 196),
            text_width,
        );
        painter.galley(
            egui::pos2(text_x, title_y + 16.0),
            subtitle_galley,
            Color32::from_rgb(165, 177, 196),
        );
        let tooltip = if all_box {
            if active {
                "All displays selected".to_string()
            } else {
                "Show all displays".to_string()
            }
        } else if physical.len() == 2 {
            if active {
                if active_indices.len() > 1 {
                    format!(
                        "Turn off Display {} (show only the other monitor)",
                        index + 1
                    )
                } else {
                    format!(
                        "Display {} is on; turn on the other monitor to show both",
                        index + 1
                    )
                }
            } else {
                format!("Turn on Display {} (show both monitors)", index + 1)
            }
        } else if active {
            format!("Display {} selected", index + 1)
        } else {
            format!("Select Display {}", index + 1)
        };
        let response = response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(tooltip);
        if response.clicked() {
            clicked = Some(index);
        }
        rects.push(rect);
    }
    (clicked, rects)
}

fn draw_viewer_controls_menu(
    ctx: &egui::Context,
    session: &mut ViewerSession,
    controls_rect: egui::Rect,
    hidden_features_enabled: bool,
    view_only_mode: bool,
) -> ViewerAction {
    if !session.menu_open {
        return ViewerAction::None;
    }
    let session_id = session.id;
    let auto_preset = session.auto_preset;
    let video_active = !session.video_codec.is_empty();
    let input_allowed = session.input_allowed();
    let sas_supported = session.sas_supported;
    let sign_in_open = session.sign_in_open;
    let files_open = session.files_open;
    let initial_quality = match session.quality_choice {
        None => 0usize,
        Some(ViewerPreset::Speed) => 1,
        Some(ViewerPreset::Balanced) => 2,
        Some(ViewerPreset::Quality) => 3,
    };
    let quality_options = vec![
        format!("Adaptive — {}", auto_preset.label()),
        format!("Speed · {} fps", ViewerPreset::Speed.fps()),
        format!("Balanced · {} fps", ViewerPreset::Balanced.fps()),
        format!("Quality · {} fps", ViewerPreset::Quality.fps()),
    ];
    let mut set_quality: Option<usize> = None;
    let mut close_menu = false;
    let mut toggle_maximized = false;
    let mut toggle_fullscreen = false;
    let mut disconnect = false;
    let mut sign_in_clicked = false;
    let mut sas_clicked = false;
    let mut toggle_files = false;
    let mut toggle_view_only_mode = false;

    let area = egui::Area::new(egui::Id::unique(("viewer-controls-menu", session_id)))
        .order(egui::Order::Foreground)
        .anchor(Align2::RIGHT_BOTTOM, [-16.0, -32.0])
        .movable(false)
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(Color32::from_rgb(25, 27, 34))
                .stroke(Stroke::new(
                    1.0,
                    Color32::from_rgba_unmultiplied(255, 255, 255, 41),
                ))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::same(6))
                .show(ui, |ui| {
                    ui.set_width(240.0);
                    ui.spacing_mut().item_spacing = egui::vec2(0.0, 2.0);
                    if hidden_features_enabled {
                        let (icon, label) = if view_only_mode {
                            (ViewerIcon::MousePointer, "Full control (all sessions)")
                        } else {
                            (ViewerIcon::EyeOff, "View only (all sessions)")
                        };
                        if viewer_menu_item(ui, icon, label, false) {
                            toggle_view_only_mode = true;
                            close_menu = true;
                        }
                        viewer_menu_separator(ui);
                    }
                    if input_allowed
                        && viewer_menu_item(
                            ui,
                            ViewerIcon::KeyRound,
                            if sign_in_open {
                                "Close sign-in"
                            } else {
                                "Sign in"
                            },
                            false,
                        )
                    {
                        sign_in_clicked = true;
                        close_menu = true;
                    }
                    if sas_supported
                        && input_allowed
                        && viewer_menu_item(ui, ViewerIcon::Keyboard, "Ctrl+Alt+Del", false)
                    {
                        sas_clicked = true;
                        close_menu = true;
                    }
                    if viewer_menu_item(
                        ui,
                        ViewerIcon::Folder,
                        if files_open { "Close files" } else { "Files" },
                        false,
                    ) {
                        toggle_files = true;
                        close_menu = true;
                    }
                    viewer_menu_separator(ui);
                    if let Some(choice) = viewer_select_row(
                        ui,
                        ("viewer-menu-quality", session_id),
                        "Quality",
                        &quality_options,
                        initial_quality,
                        !video_active,
                    ) {
                        set_quality = Some(choice);
                    }
                    viewer_menu_separator(ui);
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
                        false,
                    ) {
                        toggle_fullscreen = true;
                        close_menu = true;
                    }
                    viewer_menu_separator(ui);
                    if viewer_menu_item(ui, ViewerIcon::Close, "Disconnect", true) {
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
    if toggle_maximized {
        session.maximized = !session.maximized;
    }
    if toggle_fullscreen {
        session.fullscreen = !session.fullscreen;
    }
    if sign_in_clicked {
        session.handle_sign_in_action();
    }
    if sas_clicked {
        session.send_sas();
    }
    if toggle_view_only_mode {
        return ViewerAction::ToggleViewOnlyMode;
    }
    if toggle_files {
        if session.files_open {
            session.files_open = false;
        } else {
            session.open_files_panel();
        }
    }
    if let Some(choice) = set_quality {
        let next_choice = match choice {
            0 => None,
            1 => Some(ViewerPreset::Speed),
            2 => Some(ViewerPreset::Balanced),
            _ => Some(ViewerPreset::Quality),
        };
        session.apply_quality_choice(next_choice);
    }
    if disconnect {
        ViewerAction::Close
    } else {
        ViewerAction::None
    }
}

fn draw_viewer_statusbar(
    ui: &mut Ui,
    ctx: &egui::Context,
    session: &mut ViewerSession,
    comparison_version: &str,
    hidden_features_enabled: bool,
    view_only_mode: bool,
) -> ViewerAction {
    let status_rect = ui.max_rect();
    let center_y = status_rect.center().y;
    let status_bg = Color32::from_rgb(16, 17, 22);
    let border_top = Color32::from_rgb(36, 38, 48);
    let base = Color32::from_rgb(174, 183, 197);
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
    let stream_text = if !session.video_codec.is_empty() {
        "H.264 stream".to_string()
    } else if session.quality_choice.is_none() {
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
                "Host capture {:.1} ms · encode {:.1} ms\nViewer JPEG decode {:.1} ms · H.264 decode {:.1} ms\nUI prepare {:.1} ms · queue drops {} · resyncs {} · keyframe requests {}",
                stats.capture_ms,
                stats.encode_ms,
                session.auto_decode_ms,
                session.video_decode_ms,
                session.ui_prepare_ms,
                session.video_queue.queue_drops,
                session.video_queue.resyncs,
                session
                    .video_queue
                    .keyframe_requests
                    .saturating_add(session.video_keyframe_requests)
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

    let meta_right = fullscreen_rect.left() - 10.0;
    let available = (meta_right - (left_end_x + 15.0)).max(0.0);
    let mut meta: Vec<(String, Color32, Option<String>)> = Vec::new();
    if let Some(ms) = session.latency_ms {
        meta.push((
            format!("{ms} ms"),
            base,
            Some("Measured round-trip time".to_string()),
        ));
    }
    if let Some(hello) = session.hello.as_ref() {
        if !hello.host_version.trim().is_empty() {
            let health = version_health(&hello.host_version, comparison_version);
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
            meta.push((
                format_app_version(&hello.host_version),
                color,
                Some(tooltip.to_string()),
            ));
        }
        if !hello.session_id.trim().is_empty() {
            let short: String = hello.session_id.trim().chars().take(8).collect();
            meta.push((format!("Session {short}"), base, None));
        }
        if !hello.peer_addr.trim().is_empty() {
            let lowered = hello.peer_addr.to_lowercase();
            let via_relay = lowered.contains("via relay") || lowered.starts_with("relay:");
            meta.push((
                if via_relay { "Relay" } else { "Direct" }.to_string(),
                base,
                None,
            ));
        }
    }
    let widths: Vec<f32> = meta
        .iter()
        .map(|(text, color, _)| {
            painter
                .layout_no_wrap(text.clone(), egui::FontId::proportional(9.5), *color)
                .size()
                .x
        })
        .collect();
    let dot_width = painter
        .layout_no_wrap("·".to_string(), egui::FontId::proportional(9.5), sep_color)
        .size()
        .x;
    let total: f32 =
        widths.iter().sum::<f32>() + meta.len().saturating_sub(1) as f32 * (7.0 + dot_width + 7.0);
    let mut visible_count = meta.len();
    if total > available {
        visible_count = 1;
        if visible_count > 0 && widths[0] > available {
            visible_count = 0;
        }
    }
    let shown_total: f32 = widths.iter().take(visible_count).sum::<f32>()
        + visible_count.saturating_sub(1) as f32 * (7.0 + dot_width + 7.0);
    let mut meta_x = meta_right - shown_total;
    for (index, (text, color, tooltip)) in meta.iter().take(visible_count).enumerate() {
        if index > 0 {
            meta_x += 7.0;
            meta_x += paint_viewer_dot(&painter, meta_x, center_y, sep_color);
            meta_x += 7.0;
        }
        paint_viewer_text(&painter, meta_x, center_y, text, 9.5, *color);
        if let Some(tooltip) = tooltip.as_ref() {
            let rect = egui::Rect::from_min_size(
                egui::pos2(meta_x, center_y - 10.0),
                egui::vec2(widths[index], 20.0),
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
        meta_x += widths[index];
    }

    if session.menu_open {
        draw_viewer_controls_menu(
            ctx,
            session,
            controls_rect,
            hidden_features_enabled,
            view_only_mode,
        )
    } else {
        let _ = available;
        ViewerAction::None
    }
}
fn draw_viewer_session(
    ui: &mut Ui,
    ctx: &egui::Context,
    session: &mut ViewerSession,
    comparison_version: &str,
    hidden_features_enabled: bool,
    view_only_mode: bool,
) -> ViewerAction {
    let is_view_only = session.view_only;
    let time = ui.input(|input| input.time);
    let available = ui.available_size();
    if session.connected && session.handle.is_some() {
        handle_viewer_dropped_files(ctx, session);
    }
    if session.tool.is_some() {
        return draw_tool_session(ui, ctx, session, available);
    }
    let status_h = 28.0;
    let stage_h = (available.y - status_h).max(100.0);
    ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
    let mut action = ViewerAction::None;
    let mut stage_screen_rect = egui::Rect::NOTHING;
    let stage_action = ui
        .allocate_ui_with_layout(
            egui::vec2(available.x.max(1.0), stage_h),
            Layout::top_down(Align::Min),
            |ui| {
                let (stage_rect, stage_response) =
                    ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
                stage_screen_rect = stage_rect;
                let blocking_overlay =
                    session.reconnecting || !session.connected || session.error.is_some();
                let mut stage_action = ViewerAction::None;
                let painter = ui.painter_at(stage_rect);
                paint_viewer_stage_background(&painter, stage_rect);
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
                let (display_click, monitor_boxes) = if live
                    && !session.files_open
                    && !session.terminal_open
                    && !session.sign_in_open
                {
                    draw_viewer_monitor_boxes(ui, session, stage_rect)
                } else {
                    (None, Vec::new())
                };
                if let Some(index) = display_click {
                    if let Some(selection) = next_monitor_selection(
                        &session.displays,
                        session.selected_display,
                        index,
                    ) {
                        session.select_display(selection);
                    }
                }
                let pointer_on_monitor_box = ui
                    .input(|input| input.pointer.hover_pos())
                    .is_some_and(|pos| monitor_boxes.iter().any(|rect| rect.contains(pos)));
                let pointer_pressed_on_stage = ui.input(|input| {
                    input.pointer.any_pressed()
                        && input.pointer.interact_pos().is_some_and(|pos| {
                            stage_rect.contains(pos)
                                && !monitor_boxes.iter().any(|rect| rect.contains(pos))
                        })
                });
                if !blocking_overlay
                    && !pointer_on_monitor_box
                    && (stage_response.clicked()
                        || stage_response.drag_started()
                        || pointer_pressed_on_stage)
                {
                    stage_response.request_focus();
                }
                let focused = stage_response.has_focus();
                if !focused
                    && (!session.pressed_keys.is_empty() || !session.pressed_buttons.is_empty())
                {
                    release_session_input(session);
                }
                let pointer_over_remote = ui
                    .input(|input| input.pointer.hover_pos())
                    .is_some_and(|pos| fit_rect.contains(pos) && !monitor_boxes.iter().any(|rect| rect.contains(pos)));
                if live && frame_ready && pointer_over_remote {
                    let icon = if session.cursor_overlay && session.input_enabled {
                        cursor_icon_for_shape(&session.cursor_shape)
                    } else {
                        // The host cannot provide a separate pointer shape (or
                        // embeds it in the frames); keep the normal local
                        // cursor so Linux/X11 and portable hosts still have a
                        // visible pointer.
                        egui::CursorIcon::Default
                    };
                    ui.ctx().set_cursor_icon(icon);
                }
                if is_view_only {
                    painter.rect_stroke(
                        stage_rect,
                        CornerRadius::ZERO,
                        Stroke::new(3.0, Color32::from_rgba_unmultiplied(240, 163, 62, 191)),
                        StrokeKind::Inside,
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
                    && !is_view_only
                    && session.input_enabled
                    && session.error.is_none()
                {
                    handle_viewer_input_session(
                        ctx,
                        fit_rect,
                        focused,
                        session,
                        is_view_only,
                        &monitor_boxes,
                    );
                }
                stage_action
            },
        )
        .inner;
    if stage_action != ViewerAction::None {
        action = stage_action;
    }
    if session.error.is_none() && !session.reconnecting && stage_screen_rect.is_positive() {
        if session.files_open {
            draw_files_panel(ctx, stage_screen_rect, session);
        }
        if session.terminal_open {
            draw_terminal_panel(ctx, stage_screen_rect, session);
        }
        if session.sign_in_open && session.input_allowed() {
            draw_signin_panel(ctx, stage_screen_rect, session);
        }
    }
    let status_action = ui
        .allocate_ui_with_layout(
            egui::vec2(available.x.max(1.0), status_h),
            Layout::top_down(Align::Min),
            |ui| {
                draw_viewer_statusbar(
                    ui,
                    ctx,
                    session,
                    comparison_version,
                    hidden_features_enabled,
                    view_only_mode,
                )
            },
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
    blocked_rects: &[egui::Rect],
) {
    if view_only || !session.input_enabled || !session.connected || session.reconnecting {
        return;
    }
    let blocked = |pos: egui::Pos2| blocked_rects.iter().any(|rect| rect.contains(pos));
    // Pointer movement and clicks are forwarded before the stage has keyboard
    // focus, so hovering remote controls feels immediate and the first click
    // lands instead of being spent only on focusing the stage.
    let events = ctx.input(|input| input.events.clone());
    let pointer_pos = ctx.input(|input| input.pointer.hover_pos());
    let current_modifiers = ctx.input(|input| input.modifiers);
    let mut messages = Vec::new();
    for event in events {
        match event {
            egui::Event::PointerMoved(pos) => {
                if fit_rect.contains(pos) && !blocked(pos) {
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
                    if fit_rect.contains(pos) && !blocked(pos) {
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
                if pointer_pos.is_some_and(|pos| fit_rect.contains(pos) && !blocked(pos)) {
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
            egui::Event::Copy if focused => {
                let mut mods = viewer::modifiers(current_modifiers);
                if !mods.ctrl && !mods.meta {
                    mods.ctrl = true;
                }
                for down in [true, false] {
                    messages.push(ClientMsg::Key {
                        code: "KeyC".to_string(),
                        key: "c".to_string(),
                        down,
                        mods,
                        repeat: false,
                    });
                }
            }
            egui::Event::Cut if focused => {
                let mut mods = viewer::modifiers(current_modifiers);
                if !mods.ctrl && !mods.meta {
                    mods.ctrl = true;
                }
                for down in [true, false] {
                    messages.push(ClientMsg::Key {
                        code: "KeyX".to_string(),
                        key: "x".to_string(),
                        down,
                        mods,
                        repeat: false,
                    });
                }
            }
            egui::Event::Paste(text) if focused => {
                if session.clipboard_enabled
                    && !text.is_empty()
                    && text.len() <= rdesk_core::clipboard::MAX_TEXT
                {
                    session.last_local_clipboard = Some(text.clone());
                    messages.push(ClientMsg::Clipboard { text });
                }
                let mut mods = viewer::modifiers(current_modifiers);
                if !mods.ctrl && !mods.meta {
                    mods.ctrl = true;
                }
                for down in [true, false] {
                    messages.push(ClientMsg::Key {
                        code: "KeyV".to_string(),
                        key: "v".to_string(),
                        down,
                        mods,
                        repeat: false,
                    });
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
                    if code == "KeyV"
                        && pressed
                        && (modifiers.ctrl || modifiers.mac_cmd || modifiers.command)
                        && session.clipboard_enabled
                    {
                        if let Some(text) = rdesk_core::clipboard::get() {
                            if text.len() <= rdesk_core::clipboard::MAX_TEXT {
                                session.last_local_clipboard = Some(text.clone());
                                messages.push(ClientMsg::Clipboard { text });
                            }
                        }
                    }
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

fn upload_session_texture(
    ctx: &egui::Context,
    session_id: u64,
    texture: &mut Option<egui::TextureHandle>,
    width: u32,
    height: u32,
    rgba: &[u8],
) {
    let expected = width as usize * height as usize * 4;
    if width == 0 || height == 0 || rgba.len() < expected {
        return;
    }
    // Captured desktop frames (JPEG and H.264) are opaque, so premultiplied
    // and unmultiplied RGBA are identical; skipping alpha scaling avoids
    // per-pixel normalization on every texture update.
    let color = egui::ColorImage::from_rgba_premultiplied(
        [width as usize, height as usize],
        &rgba[..expected],
    );
    if let Some(texture) = texture.as_mut() {
        texture.set(color, egui::TextureOptions::LINEAR);
    } else {
        *texture = Some(ctx.load_texture(
            format!("rdesk-remote-frame-{session_id}"),
            color,
            egui::TextureOptions::LINEAR,
        ));
    }
}

fn upload_session_canvas(ctx: &egui::Context, session: &mut ViewerSession) {
    let Some((width, height)) = session.frame_size else {
        return;
    };
    if width == 0 || height == 0 || session.canvas_rgba.is_empty() {
        return;
    }
    upload_session_texture(
        ctx,
        session.id,
        &mut session.texture,
        width,
        height,
        &session.canvas_rgba,
    );
    session.texture_dirty = false;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DirtyRect {
    x: u32,
    y: u32,
    w: u32,
    h: u32,
}

impl DirtyRect {
    fn union(self, other: Self) -> Self {
        let x0 = self.x.min(other.x);
        let y0 = self.y.min(other.y);
        let x1 = (self.x + self.w).max(other.x + other.w);
        let y1 = (self.y + self.h).max(other.y + other.h);
        Self {
            x: x0,
            y: y0,
            w: x1 - x0,
            h: y1 - y0,
        }
    }

    fn near(self, other: Self, gap: u32) -> bool {
        let gap = gap as i64;
        let ax0 = self.x as i64;
        let ay0 = self.y as i64;
        let ax1 = self.x as i64 + self.w as i64;
        let ay1 = self.y as i64 + self.h as i64;
        let bx0 = other.x as i64;
        let by0 = other.y as i64;
        let bx1 = other.x as i64 + other.w as i64;
        let by1 = other.y as i64 + other.h as i64;
        ax0 <= bx1 + gap && bx0 <= ax1 + gap && ay0 <= by1 + gap && by0 <= ay1 + gap
    }
}

/// Merge overlapping or nearby dirty rectangles so multi-crop frames upload a
/// few compact subimages instead of one full canvas or many tiny updates.
fn merge_dirty_rects(rects: Vec<DirtyRect>, gap: u32) -> Vec<DirtyRect> {
    let mut merged: Vec<DirtyRect> = Vec::with_capacity(rects.len());
    for rect in rects {
        if rect.w == 0 || rect.h == 0 {
            continue;
        }
        let mut next = rect;
        let mut index = 0;
        while index < merged.len() {
            if next.near(merged[index], gap) {
                next = next.union(merged.swap_remove(index));
                index = 0;
            } else {
                index += 1;
            }
        }
        merged.push(next);
    }
    merged
}

fn crop_color_image(
    canvas: &[u8],
    canvas_w: u32,
    canvas_h: u32,
    rect: DirtyRect,
) -> Option<egui::ColorImage> {
    if rect.w == 0 || rect.h == 0 {
        return None;
    }
    let x = rect.x as usize;
    let y = rect.y as usize;
    let w = rect.w as usize;
    let h = rect.h as usize;
    let cw = canvas_w as usize;
    let ch = canvas_h as usize;
    if x + w > cw || y + h > ch || canvas.len() < cw * ch * 4 {
        return None;
    }
    let mut pixels = Vec::with_capacity(w * h);
    for row in y..y + h {
        let start = (row * cw + x) * 4;
        let slice = &canvas[start..start + w * 4];
        let (pixels4, _) = slice.as_chunks::<4>();
        pixels.extend(
            pixels4
                .iter()
                .map(|p| Color32::from_rgba_premultiplied(p[0], p[1], p[2], p[3])),
        );
    }
    Some(egui::ColorImage::new([w, h], pixels))
}

fn upload_partial_texture(
    texture: &mut Option<egui::TextureHandle>,
    canvas: &[u8],
    canvas_w: u32,
    canvas_h: u32,
    rect: DirtyRect,
) -> bool {
    let Some(texture) = texture.as_mut() else {
        return false;
    };
    if texture.size() != [canvas_w as usize, canvas_h as usize] {
        return false;
    }
    if rect.w == 0 || rect.h == 0 {
        return true;
    }
    let Some(image) = crop_color_image(canvas, canvas_w, canvas_h, rect) else {
        return false;
    };
    texture.set_partial(
        [rect.x as usize, rect.y as usize],
        image,
        egui::TextureOptions::LINEAR,
    );
    true
}

fn upload_dirty_rects(
    ctx: &egui::Context,
    session: &mut ViewerSession,
    canvas_w: u32,
    canvas_h: u32,
    rects: Vec<DirtyRect>,
) {
    if rects.is_empty() {
        return;
    }
    if session.background {
        session.texture_dirty = true;
        return;
    }
    if session.texture_dirty {
        // The existing texture missed updates while the tab was hidden; a
        // full upload brings every region back in sync.
        upload_session_canvas(ctx, session);
        return;
    }
    for rect in merge_dirty_rects(rects, 24) {
        if !upload_partial_texture(
            &mut session.texture,
            &session.canvas_rgba,
            canvas_w,
            canvas_h,
            rect,
        ) {
            upload_session_canvas(ctx, session);
            return;
        }
    }
}

#[derive(Default)]
struct FrameUploadBatch {
    full: bool,
    dirty: Vec<DirtyRect>,
}

impl FrameUploadBatch {
    fn mark_full(&mut self) {
        self.full = true;
        self.dirty.clear();
    }

    fn push_dirty(&mut self, rect: DirtyRect) {
        if !self.full {
            self.dirty.push(rect);
        }
    }

    fn is_empty(&self) -> bool {
        !self.full && self.dirty.is_empty()
    }
}

fn flush_frame_upload(
    ctx: &egui::Context,
    session: &mut ViewerSession,
    batch: &mut FrameUploadBatch,
) {
    if batch.is_empty() {
        return;
    }
    if session.background {
        session.texture_dirty = true;
        batch.full = false;
        batch.dirty.clear();
        return;
    }
    if batch.full {
        upload_session_canvas(ctx, session);
        batch.full = false;
        batch.dirty.clear();
        return;
    }
    let Some((canvas_w, canvas_h)) = session.frame_size else {
        batch.dirty.clear();
        return;
    };
    let rects = std::mem::take(&mut batch.dirty);
    upload_dirty_rects(ctx, session, canvas_w, canvas_h, rects);
}

fn release_decoded_frame(pool: &BufferPool, frame: frames::DecodedFrame) {
    match frame {
        frames::DecodedFrame::Full { rgba, .. }
        | frames::DecodedFrame::Crop { rgba, .. } => pool.release(rgba),
        frames::DecodedFrame::Multi { crops, .. } => {
            for crop in crops {
                pool.release(crop.rgba);
            }
        }
        frames::DecodedFrame::Invalid => {}
    }
}

fn apply_decoded_frame(
    session: &mut ViewerSession,
    result: frames::DecodeResult,
    upload: &mut FrameUploadBatch,
) {
    if result.epoch != session.decode_epoch {
        release_decoded_frame(&session.buffer_pool, result.frame);
        return;
    }
    let mut decoded_any = false;
    match result.frame {
        frames::DecodedFrame::Full {
            width,
            height,
            rgba,
        } => {
            let old = std::mem::replace(&mut session.canvas_rgba, rgba);
            if !old.is_empty() {
                session.buffer_pool.release(old);
            }
            session.frame_size = Some((width, height));
            upload.mark_full();
            decoded_any = true;
        }
        frames::DecodedFrame::Crop {
            width,
            height,
            x,
            y,
            screen_width,
            screen_height,
            rgba,
        } => {
            session.partial_mode = true;
            let rect = if let Some((canvas_w, canvas_h)) = session.frame_size {
                if screen_width > 0 && screen_height > 0 {
                    blit_crop_rgba(
                        &mut session.canvas_rgba,
                        canvas_w,
                        canvas_h,
                        &rgba,
                        width,
                        height,
                        x,
                        y,
                        screen_width,
                        screen_height,
                    )
                } else {
                    None
                }
            } else {
                None
            };
            session.buffer_pool.release(rgba);
            if let Some(rect) = rect {
                upload.push_dirty(rect);
                decoded_any = true;
            }
        }
        frames::DecodedFrame::Multi {
            screen_width,
            screen_height,
            crops,
        } => {
            session.partial_mode = true;
            let mut dirty = Vec::new();
            for crop in crops {
                let rect = if let Some((canvas_w, canvas_h)) = session.frame_size {
                    if screen_width > 0 && screen_height > 0 {
                        blit_crop_rgba(
                            &mut session.canvas_rgba,
                            canvas_w,
                            canvas_h,
                            &crop.rgba,
                            crop.width,
                            crop.height,
                            crop.x,
                            crop.y,
                            screen_width,
                            screen_height,
                        )
                    } else {
                        None
                    }
                } else {
                    None
                };
                session.buffer_pool.release(crop.rgba);
                if let Some(rect) = rect {
                    dirty.push(rect);
                }
            }
            if !dirty.is_empty() {
                if upload.full {
                    // A full canvas replacement in this batch covers these
                    // crop changes; no separate partial updates are needed.
                } else {
                    upload.dirty.extend(dirty);
                }
                decoded_any = true;
            }
        }
        frames::DecodedFrame::Invalid => {}
    }
    if decoded_any {
        let elapsed = result.decode_ms;
        session.auto_decode_ms = if session.auto_decode_ms == 0.0 {
            elapsed
        } else {
            session.auto_decode_ms * 0.8 + elapsed * 0.2
        };
    }
}

#[allow(clippy::too_many_arguments)]
fn blit_crop_rgba(
    canvas: &mut [u8],
    canvas_w: u32,
    canvas_h: u32,
    source: &[u8],
    source_w: u32,
    source_h: u32,
    x: u32,
    y: u32,
    screen_w: u32,
    screen_h: u32,
) -> Option<DirtyRect> {
    if screen_w == 0 || screen_h == 0 || canvas_w == 0 || canvas_h == 0 {
        return None;
    }
    let scale_x = canvas_w as f32 / screen_w as f32;
    let scale_y = canvas_h as f32 / screen_h as f32;
    let dst_x = (x as f32 * scale_x).round() as i64;
    let dst_y = (y as f32 * scale_y).round() as i64;
    let src_w = source_w as i64;
    let src_h = source_h as i64;
    let cw = canvas_w as i64;
    let ch = canvas_h as i64;
    let start_x = dst_x.max(0);
    let end_x = (dst_x + src_w).min(cw);
    let start_y = dst_y.max(0);
    let end_y = (dst_y + src_h).min(ch);
    if start_x >= end_x || start_y >= end_y {
        return None;
    }
    for row in start_y..end_y {
        let src_row = (row - dst_y) as usize;
        let dst_row = row as usize;
        let src_col0 = (start_x - dst_x) as usize;
        let count = (end_x - start_x) as usize;
        let src_start = (src_row * src_w as usize + src_col0) * 4;
        let dst_start = (dst_row * canvas_w as usize + start_x as usize) * 4;
        if src_start + count * 4 <= source.len() && dst_start + count * 4 <= canvas.len() {
            canvas[dst_start..dst_start + count * 4]
                .copy_from_slice(&source[src_start..src_start + count * 4]);
        }
    }
    Some(DirtyRect {
        x: start_x as u32,
        y: start_y as u32,
        w: (end_x - start_x) as u32,
        h: (end_y - start_y) as u32,
    })
}

fn panel_bg() -> Color32 {
    Color32::from_rgba_unmultiplied(24, 26, 33, 250)
}
fn panel_signin_bg() -> Color32 {
    Color32::from_rgba_unmultiplied(17, 19, 25, 247)
}
const PANEL_TEXT: Color32 = Color32::from_rgb(230, 234, 241);
const PANEL_TITLE: Color32 = Color32::from_rgb(241, 243, 248);
const PANEL_MUTED: Color32 = Color32::from_rgb(174, 183, 197);
const PANEL_SOFT: Color32 = Color32::from_rgb(181, 191, 206);
const PANEL_ACCENT: Color32 = Color32::from_rgb(138, 184, 248);
const PANEL_FIELD_BG: Color32 = Color32::from_rgb(16, 18, 24);
fn panel_border() -> Color32 {
    Color32::from_rgba_unmultiplied(255, 255, 255, 41)
}
const PANEL_GREEN: Color32 = Color32::from_rgb(127, 224, 200);
const PANEL_AMBER: Color32 = Color32::from_rgb(240, 184, 90);
const PANEL_RED: Color32 = Color32::from_rgb(255, 154, 164);

#[derive(Clone, Copy)]
enum PanelButtonKind {
    Primary,
    Secondary,
    Danger,
}

fn panel_shell<R>(
    ctx: &egui::Context,
    id: egui::Id,
    rect: egui::Rect,
    fill: Color32,
    min_height: bool,
    add: impl FnOnce(&mut Ui) -> R,
) -> R {
    egui::Area::new(id)
        .order(egui::Order::Foreground)
        .fixed_pos(rect.min)
        .movable(false)
        .show(ctx, |ui| {
            ui.set_width(rect.width());
            let inner_w = (rect.width() - 24.0).max(80.0);
            egui::Frame::new()
                .fill(fill)
                .stroke(Stroke::new(
                    1.0,
                    Color32::from_rgba_unmultiplied(255, 255, 255, 41),
                ))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(Margin::same(12))
                .shadow(egui::epaint::Shadow {
                    offset: [0, 18],
                    blur: 44,
                    spread: 0,
                    color: Color32::from_rgba_unmultiplied(0, 0, 0, 128),
                })
                .show(ui, |ui| {
                    ui.set_width(inner_w);
                    ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                    if min_height {
                        ui.set_min_height((rect.height() - 24.0).max(0.0));
                    }
                    add(ui)
                })
                .inner
        })
        .inner
}

fn panel_button(ui: &mut Ui, label: &str, kind: PanelButtonKind, enabled: bool) -> bool {
    let (fill, border, text, hover_fill) = match kind {
        PanelButtonKind::Primary => (
            Color32::from_rgb(20, 131, 255),
            Color32::from_rgba_unmultiplied(90, 164, 255, 128),
            Color32::WHITE,
            Color32::from_rgb(44, 145, 255),
        ),
        PanelButtonKind::Secondary => (
            Color32::from_rgba_unmultiplied(255, 255, 255, 20),
            Color32::from_rgba_unmultiplied(255, 255, 255, 41),
            PANEL_TEXT,
            Color32::from_rgba_unmultiplied(255, 255, 255, 36),
        ),
        PanelButtonKind::Danger => (
            Color32::from_rgba_unmultiplied(224, 79, 95, 61),
            Color32::from_rgba_unmultiplied(224, 79, 95, 107),
            PANEL_RED,
            Color32::from_rgba_unmultiplied(224, 79, 95, 92),
        ),
    };
    let button = egui::Button::new(RichText::new(label).size(10.5).color(text))
        .fill(fill)
        .stroke(Stroke::new(1.0, border))
        .corner_radius(CornerRadius::same(6))
        .min_size(egui::vec2(0.0, 26.0));
    let response = ui.add_enabled(enabled, button);
    if response.hovered() {
        // Egui draws the inactive fill on hover; this keeps the dark panels consistent.
        let rect = response.rect;
        ui.painter()
            .rect_filled(rect.shrink(1.0), CornerRadius::same(5), hover_fill);
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            label,
            egui::FontId::proportional(10.5),
            text,
        );
    }
    response.clicked() && enabled
}

fn panel_icon_button(
    ui: &mut Ui,
    icon: LucideIcon,
    tooltip: &str,
    active: bool,
    size: f32,
) -> bool {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(size, size), Sense::click());
    let hovered = response.hovered();
    let painter = ui.painter_at(rect);
    if hovered || active {
        let fill = if active {
            Color32::from_rgba_unmultiplied(90, 164, 255, 41)
        } else {
            Color32::from_rgba_unmultiplied(255, 255, 255, 26)
        };
        painter.rect(
            rect,
            CornerRadius::same(6),
            fill,
            Stroke::new(
                1.0,
                if active {
                    Color32::from_rgba_unmultiplied(90, 164, 255, 128)
                } else {
                    Color32::TRANSPARENT
                },
            ),
            StrokeKind::Inside,
        );
    }
    let color = if hovered || active {
        Color32::WHITE
    } else {
        PANEL_SOFT
    };
    icon.draw(
        &painter,
        rect.center(),
        color,
        (size * 0.52).clamp(11.0, 15.0),
    );
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(tooltip)
        .clicked()
}

fn panel_text_input(
    ui: &mut Ui,
    value: &mut String,
    placeholder: &str,
    password: bool,
    width: f32,
) -> egui::Response {
    let response = ui.add(
        egui::TextEdit::singleline(value)
            .password(password)
            .hint_text(
                RichText::new(placeholder)
                    .size(11.0)
                    .color(Color32::from_rgb(143, 153, 168)),
            )
            .font(egui::FontId::proportional(11.5))
            .text_color(PANEL_TITLE)
            .desired_width(width.max(40.0))
            .frame(
                egui::Frame::new()
                    .fill(PANEL_FIELD_BG)
                    .stroke(Stroke::new(
                        1.0,
                        Color32::from_rgba_unmultiplied(255, 255, 255, 41),
                    ))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::symmetric(8, 6)),
            ),
    );
    if response.has_focus() {
        ui.painter_at(response.rect).rect_stroke(
            response.rect,
            CornerRadius::same(6),
            Stroke::new(1.0, Color32::from_rgb(90, 164, 255)),
            StrokeKind::Inside,
        );
    }
    response
}

fn panel_checkbox(ui: &mut Ui, checked: &mut bool, label: &str) {
    let (box_rect, response) = ui.allocate_exact_size(egui::vec2(13.0, 13.0), Sense::click());
    let painter = ui.painter_at(box_rect);
    painter.rect(
        box_rect,
        CornerRadius::same(3),
        if *checked {
            Color32::from_rgb(20, 131, 255)
        } else {
            PANEL_FIELD_BG
        },
        Stroke::new(
            1.0,
            if *checked {
                Color32::from_rgb(90, 164, 255)
            } else {
                Color32::from_rgba_unmultiplied(255, 255, 255, 90)
            },
        ),
        StrokeKind::Inside,
    );
    if *checked {
        LucideIcon::Check.draw(&painter, box_rect.center(), Color32::WHITE, 10.0);
    }
    let label_response = ui
        .add(
            egui::Label::new(RichText::new(label).size(10.5).color(PANEL_TEXT))
                .sense(Sense::click()),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
        || label_response.clicked()
    {
        *checked = !*checked;
    }
}

fn panel_progress_bar(ui: &mut Ui, fraction: f32, width: f32, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 5.0), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(
        rect,
        CornerRadius::same(2),
        Color32::from_rgba_unmultiplied(255, 255, 255, 24),
    );
    let fraction = fraction.clamp(0.0, 1.0);
    if fraction > 0.0 {
        let fill =
            egui::Rect::from_min_size(rect.min, egui::vec2(rect.width() * fraction, rect.height()));
        painter.rect_filled(fill, CornerRadius::same(2), color);
    }
}

fn panel_heading(ui: &mut Ui, icon: LucideIcon, title: &str, close_tooltip: &str) -> bool {
    let mut close = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let (icon_rect, _) = ui.allocate_exact_size(egui::vec2(15.0, 15.0), Sense::hover());
        icon.draw(
            &ui.painter_at(icon_rect),
            icon_rect.center(),
            PANEL_ACCENT,
            15.0,
        );
        ui.label(
            RichText::new(title)
                .size(12.0)
                .strong()
                .family(semibold_family())
                .color(PANEL_TITLE),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if panel_icon_button(ui, LucideIcon::X, close_tooltip, false, 26.0) {
                close = true;
            }
        });
    });
    close
}

fn handle_viewer_dropped_files(ctx: &egui::Context, session: &mut ViewerSession) {
    let dropped: Vec<std::path::PathBuf> = ctx
        .input_mut(|input| std::mem::take(&mut input.raw.dropped_files))
        .iter()
        .map(|file| file.path().to_path_buf())
        .collect();
    if dropped.is_empty() || session.handle.is_none() {
        return;
    }
    session.files_open = true;
    session.terminal_open = false;
    session.queue_upload_paths(dropped);
}

fn draw_files_panel(ctx: &egui::Context, stage_rect: egui::Rect, session: &mut ViewerSession) {
    let panel_w = (stage_rect.width() - 28.0).clamp(260.0, 560.0);
    let panel_h = (stage_rect.height() - 24.0).max(220.0);
    let rect = egui::Rect::from_min_size(
        egui::pos2(stage_rect.right() - 14.0 - panel_w, stage_rect.top() + 12.0),
        egui::vec2(panel_w, panel_h),
    );
    let mut close_panel = false;
    let mut request_path: Option<String> = None;
    let mut download_entry: Option<FileEntry> = None;
    let mut delete_path: Option<String> = None;
    let mut mkdir_path: Option<String> = None;
    let mut picked_paths: Vec<std::path::PathBuf> = Vec::new();
    let mut transfer_toggle: Option<u64> = None;
    let mut transfer_cancel: Option<u64> = None;

    panel_shell(
        ctx,
        egui::Id::unique(("rdesk-files-panel", session.id)),
        rect,
        panel_bg(),
        true,
        |ui| {
            if panel_heading(
                ui,
                LucideIcon::Folder,
                "Remote files",
                "Close file transfer",
            ) {
                close_panel = true;
            }
            if ui.input(|input| input.key_pressed(egui::Key::Escape)) {
                close_panel = true;
            }
            let inner_w = ui.available_width();

            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                if panel_icon_button(ui, LucideIcon::ArrowUp, "Parent folder", false, 26.0) {
                    request_path = Some(transfer::parent_path(&session.files_path));
                }
                if panel_button(ui, "Home", PanelButtonKind::Secondary, true) {
                    request_path = Some(session.files_home.clone());
                }
                let input_w = (inner_w - 26.0 - 44.0 - 28.0 - 28.0 - 20.0).max(70.0);
                let response =
                    panel_text_input(ui, &mut session.files_path, "C:\\Users", false, input_w);
                if response.has_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)) {
                    request_path = Some(session.files_path.clone());
                }
                let current_saved = session
                    .saved_places
                    .iter()
                    .any(|place| transfer::same_path(&place.path, &session.files_path));
                if panel_icon_button(
                    ui,
                    LucideIcon::Star,
                    if current_saved {
                        "Remove this saved location"
                    } else {
                        "Save this location"
                    },
                    current_saved,
                    26.0,
                ) {
                    if current_saved {
                        let current = session.files_path.clone();
                        session
                            .saved_places
                            .retain(|place| !transfer::same_path(&place.path, &current));
                    } else if !session.files_path.trim().is_empty() {
                        let path = session.files_path.trim().to_string();
                        session
                            .saved_places
                            .retain(|place| !transfer::same_path(&place.path, &path));
                        session.saved_places.insert(
                            0,
                            SavedPlace {
                                label: transfer::place_label(&path),
                                path,
                                at: util::now_ms(),
                            },
                        );
                        session.saved_places.truncate(12);
                    }
                    session.places_changed = true;
                }
                if panel_icon_button(ui, LucideIcon::RefreshCw, "Refresh", false, 26.0) {
                    request_path = Some(session.files_path.clone());
                }
            });

            if !session.files_drives.is_empty() || !session.saved_places.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
                    let drives = session.files_drives.clone();
                    for drive in drives {
                        let active = transfer::same_path(&drive, &session.files_path);
                        let label = drive.trim_end_matches(['/', '\\']).to_string();
                        if panel_button(
                            ui,
                            &label,
                            if active {
                                PanelButtonKind::Primary
                            } else {
                                PanelButtonKind::Secondary
                            },
                            true,
                        ) {
                            request_path = Some(drive);
                        }
                    }
                    let places = session.saved_places.clone();
                    for place in places {
                        let active = transfer::same_path(&place.path, &session.files_path);
                        let label = format!("★ {}", place.label);
                        if panel_button(
                            ui,
                            &label,
                            if active {
                                PanelButtonKind::Primary
                            } else {
                                PanelButtonKind::Secondary
                            },
                            true,
                        ) {
                            request_path = Some(place.path.clone());
                        }
                        if panel_icon_button(
                            ui,
                            LucideIcon::X,
                            "Remove saved location",
                            false,
                            24.0,
                        ) {
                            session
                                .saved_places
                                .retain(|item| !transfer::same_path(&item.path, &place.path));
                            session.places_changed = true;
                        }
                    }
                });
            }

            if let Some(error) = session.files_error.clone() {
                egui::Frame::new()
                    .fill(Color32::from_rgba_unmultiplied(224, 79, 95, 41))
                    .stroke(Stroke::new(
                        1.0,
                        Color32::from_rgba_unmultiplied(224, 79, 95, 115),
                    ))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::symmetric(8, 6))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.add(
                            egui::Label::new(RichText::new(error).size(10.5).color(PANEL_RED))
                                .wrap(),
                        );
                    });
            }

            let list_height = (panel_h - 245.0).clamp(100.0, 520.0);
            egui::Frame::new()
                .fill(Color32::from_rgb(15, 17, 23))
                .stroke(Stroke::new(
                    1.0,
                    Color32::from_rgba_unmultiplied(255, 255, 255, 31),
                ))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::same(2))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    egui::ScrollArea::vertical()
                        .id_salt(("rdesk-files-list", session.id))
                        .auto_shrink([false, false])
                        .max_height(list_height)
                        .show(ui, |ui| {
                            let entries = session.files_entries.clone();
                            if entries.is_empty() && session.files_error.is_none() {
                                ui.add_space(18.0);
                                ui.vertical_centered(|ui| {
                                    ui.label(
                                        RichText::new("This folder is empty.")
                                            .size(11.0)
                                            .color(PANEL_MUTED),
                                    );
                                });
                                ui.add_space(18.0);
                            }
                            for entry in entries {
                                ui.push_id(("file-row", entry.path.clone()), |ui| {
                                    let row = egui::Frame::new()
                                        .inner_margin(Margin::symmetric(8, 5))
                                        .show(ui, |ui| {
                                            ui.set_width(ui.available_width());
                                            ui.horizontal(|ui| {
                                                ui.spacing_mut().item_spacing.x = 6.0;
                                                let (icon_rect, _) = ui.allocate_exact_size(
                                                    egui::vec2(15.0, 15.0),
                                                    Sense::hover(),
                                                );
                                                let icon = if entry.is_dir {
                                                    LucideIcon::Folder
                                                } else {
                                                    LucideIcon::FileText
                                                };
                                                icon.draw(
                                                    &ui.painter_at(icon_rect),
                                                    icon_rect.center(),
                                                    if entry.is_dir {
                                                        PANEL_ACCENT
                                                    } else {
                                                        PANEL_MUTED
                                                    },
                                                    15.0,
                                                );
                                                let row_w = ui.available_width();
                                                let name_w =
                                                    (row_w - 18.0 - 64.0 - 92.0 - 48.0 - 30.0)
                                                        .max(60.0);
                                                let name_color = if entry.is_dir {
                                                    PANEL_ACCENT
                                                } else {
                                                    PANEL_TEXT
                                                };
                                                ui.allocate_ui_with_layout(
                                                    egui::vec2(name_w, 20.0),
                                                    Layout::left_to_right(Align::Center),
                                                    |ui| {
                                                        ui.set_max_width(name_w);
                                                        let response = ui
                                                            .add(
                                                                egui::Label::new(
                                                                    RichText::new(&entry.name)
                                                                        .size(11.0)
                                                                        .color(name_color),
                                                                )
                                                                .sense(Sense::click())
                                                                .truncate(),
                                                            )
                                                            .on_hover_text(&entry.path);
                                                        if response.hovered() {
                                                            ui.painter().line_segment(
                                                                [
                                                                    egui::pos2(
                                                                        response.rect.left(),
                                                                        response.rect.bottom(),
                                                                    ),
                                                                    egui::pos2(
                                                                        response.rect.right(),
                                                                        response.rect.bottom(),
                                                                    ),
                                                                ],
                                                                Stroke::new(1.0, PANEL_ACCENT),
                                                            );
                                                        }
                                                        if response.clicked() && entry.is_dir {
                                                            request_path = Some(entry.path.clone());
                                                        }
                                                    },
                                                );
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(if entry.is_dir {
                                                            String::new()
                                                        } else {
                                                            transfer::format_file_size(entry.size)
                                                        })
                                                        .size(10.0)
                                                        .color(PANEL_MUTED),
                                                    )
                                                    .truncate(),
                                                );
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(transfer::format_file_date(
                                                            entry.modified_ms,
                                                        ))
                                                        .size(10.0)
                                                        .color(PANEL_MUTED),
                                                    )
                                                    .truncate(),
                                                );
                                                if !entry.is_dir
                                                    && panel_icon_button(
                                                        ui,
                                                        LucideIcon::Download,
                                                        "Download",
                                                        false,
                                                        24.0,
                                                    )
                                                {
                                                    download_entry = Some(entry.clone());
                                                }
                                                if panel_icon_button(
                                                    ui,
                                                    LucideIcon::Trash2,
                                                    "Delete",
                                                    false,
                                                    24.0,
                                                ) {
                                                    session.delete_confirm = Some(entry.clone());
                                                }
                                            });
                                        });
                                    if row.response.hovered() {
                                        let rect = row.response.rect;
                                        ui.painter().rect_filled(
                                            rect,
                                            CornerRadius::ZERO,
                                            Color32::from_rgba_unmultiplied(255, 255, 255, 12),
                                        );
                                    }
                                });
                            }
                        });
                });

            if let Some(entry) = session.delete_confirm.clone() {
                egui::Frame::new()
                    .fill(Color32::from_rgba_unmultiplied(224, 79, 95, 23))
                    .stroke(Stroke::new(
                        1.0,
                        Color32::from_rgba_unmultiplied(224, 79, 95, 77),
                    ))
                    .corner_radius(CornerRadius::same(7))
                    .inner_margin(Margin::symmetric(8, 6))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!("Delete {}?", entry.name))
                                    .size(10.5)
                                    .color(PANEL_RED),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if panel_button(ui, "Delete", PanelButtonKind::Danger, true) {
                                    delete_path = Some(entry.path.clone());
                                    session.delete_confirm = None;
                                }
                                if panel_button(ui, "Cancel", PanelButtonKind::Secondary, true) {
                                    session.delete_confirm = None;
                                }
                            });
                        });
                    });
            }

            if session.new_folder_open {
                egui::Frame::new()
                    .fill(Color32::from_rgba_unmultiplied(255, 255, 255, 10))
                    .stroke(Stroke::new(1.0, panel_border()))
                    .corner_radius(CornerRadius::same(7))
                    .inner_margin(Margin::symmetric(8, 6))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("New folder").size(10.5).color(PANEL_SOFT));
                            let input_w = (ui.available_width() - 130.0).max(70.0);
                            let response = panel_text_input(
                                ui,
                                &mut session.new_folder_name,
                                "Folder name",
                                false,
                                input_w,
                            );
                            let _ = response;
                            let can_create = !session.new_folder_name.trim().is_empty();
                            if panel_button(ui, "Create", PanelButtonKind::Primary, can_create)
                                && can_create
                            {
                                let path = transfer::join_remote(
                                    &session.files_path,
                                    session.new_folder_name.trim(),
                                );
                                mkdir_path = Some(path);
                                session.new_folder_open = false;
                                session.new_folder_name.clear();
                            }
                            if panel_button(ui, "Cancel", PanelButtonKind::Secondary, true) {
                                session.new_folder_open = false;
                                session.new_folder_name.clear();
                            }
                        });
                    });
            }

            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if panel_button(ui, "Upload", PanelButtonKind::Secondary, true) {
                    if let Some(paths) = rfd::FileDialog::new().pick_files() {
                        picked_paths.extend(paths);
                    }
                }
                if panel_button(ui, "New folder", PanelButtonKind::Secondary, true) {
                    session.new_folder_open = true;
                    session.new_folder_name.clear();
                }
            });

            egui::Frame::new()
                .fill(Color32::from_rgba_unmultiplied(255, 255, 255, 10))
                .stroke(Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 41)))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::symmetric(9, 7))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        let (icon_rect, _) = ui.allocate_exact_size(
                            egui::vec2(13.0, 13.0),
                            Sense::hover(),
                        );
                        LucideIcon::Upload.draw(
                            &ui.painter_at(icon_rect),
                            icon_rect.center(),
                            PANEL_SOFT,
                            13.0,
                        );
                        ui.add(
                            egui::Label::new(
                                RichText::new(
                                    "Drop local files into the viewer to upload · use Download on a remote file",
                                )
                                .size(10.0)
                                .color(PANEL_SOFT),
                            )
                            .wrap(),
                        );
                    });
                });

            if !session.transfers.is_empty() {
                egui::ScrollArea::vertical()
                    .id_salt(("rdesk-file-transfers", session.id))
                    .auto_shrink([false, false])
                    .max_height(190.0)
                    .show(ui, |ui| {
                        for index in 0..session.transfers.len() {
                            let transfer = &session.transfers[index];
                            ui.push_id(("file-transfer", transfer.id), |ui| {
                                let percent = if transfer.state == TransferState::Done {
                                    100u32
                                } else if transfer.total > 0 {
                                    ((transfer.done as f64 / transfer.total as f64) * 100.0)
                                        .floor()
                                        .clamp(0.0, 100.0)
                                        as u32
                                } else {
                                    0u32
                                };
                                let speed_text = transfer::format_transfer_speed(transfer.speed);
                                let eta_text = if transfer.state == TransferState::Active
                                    && transfer.speed > 0.0
                                {
                                    transfer::format_transfer_eta(
                                        (transfer.total.saturating_sub(transfer.done) as f64)
                                            / transfer.speed,
                                    )
                                } else {
                                    String::new()
                                };
                                let state_label = match transfer.state {
                                    TransferState::Done => "Done".to_string(),
                                    TransferState::Error => "Failed".to_string(),
                                    TransferState::Cancelled => "Cancelled".to_string(),
                                    TransferState::Paused => "Paused".to_string(),
                                    TransferState::Active => {
                                        if transfer.total > 0 {
                                            format!("{percent}%")
                                        } else {
                                            "Active".to_string()
                                        }
                                    }
                                };
                                let can_pause = matches!(
                                    transfer.state,
                                    TransferState::Active | TransferState::Paused
                                ) && (transfer.direction == TransferDirection::Up
                                    || transfer.pausable);
                                let progress_rate = [speed_text, eta_text]
                                    .into_iter()
                                    .filter(|part| !part.is_empty())
                                    .collect::<Vec<_>>()
                                    .join(" · ");
                                let detail = match transfer.state {
                                    TransferState::Error => transfer
                                        .error
                                        .clone()
                                        .unwrap_or_else(|| "Error".to_string()),
                                    TransferState::Done => "Complete".to_string(),
                                    TransferState::Cancelled => "Cancelled".to_string(),
                                    TransferState::Paused => format!("{percent}% · paused"),
                                    TransferState::Active => {
                                        if !progress_rate.is_empty() {
                                            progress_rate
                                        } else if transfer.total > 0
                                            && transfer.done >= transfer.total
                                        {
                                            "Finishing…".to_string()
                                        } else {
                                            "Starting…".to_string()
                                        }
                                    }
                                };
                                let state_color = match transfer.state {
                                    TransferState::Done => PANEL_GREEN,
                                    TransferState::Error => PANEL_RED,
                                    TransferState::Paused => PANEL_ACCENT,
                                    _ => PANEL_MUTED,
                                };
                                egui::Frame::new()
                                    .fill(Color32::from_rgba_unmultiplied(255, 255, 255, 10))
                                    .stroke(Stroke::new(
                                        1.0,
                                        Color32::from_rgba_unmultiplied(255, 255, 255, 26),
                                    ))
                                    .corner_radius(CornerRadius::same(8))
                                    .inner_margin(Margin::symmetric(7, 6))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
                                        ui.horizontal(|ui| {
                                            let (icon_rect, _) = ui.allocate_exact_size(
                                                egui::vec2(11.0, 11.0),
                                                Sense::hover(),
                                            );
                                            let icon =
                                                if transfer.direction == TransferDirection::Up {
                                                    LucideIcon::Upload
                                                } else {
                                                    LucideIcon::Download
                                                };
                                            icon.draw(
                                                &ui.painter_at(icon_rect),
                                                icon_rect.center(),
                                                PANEL_TEXT,
                                                11.0,
                                            );
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(&transfer.name)
                                                        .size(10.5)
                                                        .color(PANEL_TEXT),
                                                )
                                                .truncate(),
                                            );
                                            ui.label(
                                                RichText::new(&state_label)
                                                    .size(9.5)
                                                    .color(state_color),
                                            );
                                            if can_pause {
                                                let paused =
                                                    transfer.state == TransferState::Paused;
                                                if panel_icon_button(
                                                    ui,
                                                    if paused {
                                                        LucideIcon::Play
                                                    } else {
                                                        LucideIcon::Pause
                                                    },
                                                    if paused {
                                                        "Resume transfer"
                                                    } else {
                                                        "Pause transfer"
                                                    },
                                                    paused,
                                                    20.0,
                                                ) {
                                                    transfer_toggle = Some(transfer.id);
                                                }
                                            }
                                            if matches!(
                                                transfer.state,
                                                TransferState::Active | TransferState::Paused
                                            ) && panel_icon_button(
                                                ui,
                                                LucideIcon::X,
                                                "Cancel transfer",
                                                false,
                                                20.0,
                                            ) {
                                                transfer_cancel = Some(transfer.id);
                                            }
                                        });
                                        let width = ui.available_width();
                                        panel_progress_bar(
                                            ui,
                                            percent as f32 / 100.0,
                                            width,
                                            if transfer.state == TransferState::Error {
                                                PANEL_RED
                                            } else {
                                                Color32::from_rgb(90, 164, 255)
                                            },
                                        );
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                RichText::new(format!(
                                                    "{}{}",
                                                    transfer::format_file_size(transfer.done),
                                                    if transfer.total > 0 {
                                                        format!(
                                                            " / {}",
                                                            transfer::format_file_size(
                                                                transfer.total
                                                            )
                                                        )
                                                    } else {
                                                        String::new()
                                                    }
                                                ))
                                                .size(9.5)
                                                .color(PANEL_MUTED),
                                            );
                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    ui.add(
                                                        egui::Label::new(
                                                            RichText::new(&detail).size(9.5).color(
                                                                if transfer.state
                                                                    == TransferState::Error
                                                                {
                                                                    PANEL_RED
                                                                } else {
                                                                    PANEL_MUTED
                                                                },
                                                            ),
                                                        )
                                                        .truncate(),
                                                    );
                                                },
                                            );
                                        });
                                    });
                            });
                        }
                    });
            }
        },
    );

    if close_panel {
        session.files_open = false;
    }
    if let Some(path) = request_path {
        session.request_file_list(path);
    }
    if let Some(entry) = download_entry {
        session.start_download(&entry);
    }
    if let Some(path) = delete_path {
        if let Some(handle) = session.handle.as_ref() {
            handle.send(ClientMsg::FileDelete { path });
        }
    }
    if let Some(path) = mkdir_path {
        if let Some(handle) = session.handle.as_ref() {
            handle.send(ClientMsg::FileMkdir { path });
        }
    }
    if !picked_paths.is_empty() {
        session.queue_upload_paths(picked_paths);
    }
    if let Some(id) = transfer_toggle {
        session.toggle_transfer_pause(id);
    }
    if let Some(id) = transfer_cancel {
        session.cancel_transfer(id);
    }
}

fn draw_terminal_panel(ctx: &egui::Context, stage_rect: egui::Rect, session: &mut ViewerSession) {
    let panel_w = (stage_rect.width() - 28.0).clamp(300.0, 680.0);
    let panel_h = (stage_rect.height() - 24.0).max(220.0);
    let rect = egui::Rect::from_min_size(
        egui::pos2(stage_rect.right() - 14.0 - panel_w, stage_rect.top() + 12.0),
        egui::vec2(panel_w, panel_h),
    );
    let mut close = false;
    let mut submit = false;

    panel_shell(
        ctx,
        egui::Id::unique(("rdesk-terminal-panel", session.id)),
        rect,
        panel_bg(),
        true,
        |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let (icon_rect, _) = ui.allocate_exact_size(egui::vec2(15.0, 15.0), Sense::hover());
                LucideIcon::Terminal.draw(
                    &ui.painter_at(icon_rect),
                    icon_rect.center(),
                    PANEL_ACCENT,
                    15.0,
                );
                let title = if session.shell_kind.trim().is_empty() {
                    "Remote CLI".to_string()
                } else {
                    session.shell_kind.clone()
                };
                ui.label(
                    RichText::new(title)
                        .size(12.0)
                        .strong()
                        .family(semibold_family())
                        .color(PANEL_TITLE),
                );
                let (status_label, status_color) = match session.terminal_status {
                    TerminalStatus::Starting => ("Starting…", PANEL_AMBER),
                    TerminalStatus::Running => ("Connected", PANEL_GREEN),
                    TerminalStatus::Exited => ("Exited", PANEL_RED),
                    TerminalStatus::Idle => ("Closed", PANEL_MUTED),
                };
                let galley = ui.painter().layout_no_wrap(
                    status_label.to_string(),
                    egui::FontId::proportional(9.0),
                    status_color,
                );
                let pill_size = egui::vec2(galley.size().x + 14.0, 20.0);
                let (pill_rect, _) = ui.allocate_exact_size(pill_size, Sense::hover());
                ui.painter().rect(
                    pill_rect,
                    CornerRadius::same(10),
                    Color32::from_rgba_unmultiplied(255, 255, 255, 8),
                    Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 36)),
                    StrokeKind::Inside,
                );
                ui.painter().galley(
                    egui::pos2(
                        pill_rect.center().x - galley.size().x / 2.0,
                        pill_rect.center().y - galley.size().y / 2.0,
                    ),
                    galley,
                    status_color,
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if panel_icon_button(ui, LucideIcon::X, "Close remote CLI", false, 26.0) {
                        close = true;
                    }
                });
            });

            let output_h = (panel_h - 126.0).max(100.0);
            egui::Frame::new()
                .fill(Color32::from_rgb(13, 15, 20))
                .stroke(Stroke::new(
                    1.0,
                    Color32::from_rgba_unmultiplied(255, 255, 255, 31),
                ))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::same(10))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.set_min_height(output_h);
                    let placeholder = if session.terminal_output.is_empty() {
                        match session.terminal_status {
                            TerminalStatus::Starting => {
                                format!("Starting {}…", session.shell_kind)
                            }
                            TerminalStatus::Running => format!(
                                "Connected to {}. Type a command and press Enter.",
                                if session.shell_kind.trim().is_empty() {
                                    "shell"
                                } else {
                                    session.shell_kind.as_str()
                                }
                            ),
                            _ => String::new(),
                        }
                    } else {
                        String::new()
                    };
                    let output_text = if placeholder.is_empty() {
                        session.terminal_output.clone()
                    } else {
                        placeholder
                    };
                    egui::ScrollArea::vertical()
                        .id_salt(("rdesk-terminal-output", session.id))
                        .auto_shrink([false, false])
                        .max_height((output_h - 16.0).max(60.0))
                        .stick_to_bottom(true)
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.add(
                                egui::Label::new(
                                    RichText::new(output_text)
                                        .font(egui::FontId::monospace(10.5))
                                        .color(if session.terminal_output.is_empty() {
                                            Color32::from_rgb(143, 153, 168)
                                        } else {
                                            Color32::from_rgb(223, 230, 242)
                                        }),
                                )
                                .wrap(),
                            );
                        });
                });

            if let Some(message) = session.terminal_message.clone() {
                egui::Frame::new()
                    .fill(Color32::from_rgba_unmultiplied(255, 255, 255, 15))
                    .stroke(Stroke::new(
                        1.0,
                        Color32::from_rgba_unmultiplied(255, 255, 255, 31),
                    ))
                    .corner_radius(CornerRadius::same(7))
                    .inner_margin(Margin::symmetric(10, 8))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.add(
                            egui::Label::new(RichText::new(message).size(10.5).color(PANEL_AMBER))
                                .wrap(),
                        );
                    });
            }

            let running = session.terminal_status == TerminalStatus::Running;
            egui::Frame::new()
                .fill(PANEL_FIELD_BG)
                .stroke(Stroke::new(
                    1.382,
                    Color32::from_rgba_unmultiplied(255, 255, 255, 38),
                ))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::symmetric(10, 6))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        let prompt = if session.shell_kind.to_lowercase().contains("power") {
                            "PS>"
                        } else {
                            "$"
                        };
                        ui.label(
                            RichText::new(prompt)
                                .font(egui::FontId::monospace(11.0))
                                .color(PANEL_ACCENT),
                        );
                        let input_w = (ui.available_width() - 10.0).max(80.0);
                        let response = ui.add_enabled(
                            running,
                            egui::TextEdit::singleline(&mut session.terminal_input)
                                .hint_text(
                                    RichText::new(match session.terminal_status {
                                        TerminalStatus::Running => "Type a command and press Enter",
                                        TerminalStatus::Starting => "Starting shell…",
                                        _ => "Shell closed",
                                    })
                                    .font(egui::FontId::monospace(11.0))
                                    .color(Color32::from_rgb(143, 153, 168)),
                                )
                                .font(egui::FontId::monospace(11.0))
                                .text_color(PANEL_TITLE)
                                .desired_width(input_w)
                                .frame(egui::Frame::new()),
                        );
                        if running {
                            if response.has_focus() || response.lost_focus() {
                                if ui.input(|input| input.key_pressed(egui::Key::ArrowUp)) {
                                    if !session.terminal_history.is_empty() {
                                        let current = session
                                            .terminal_history_index
                                            .unwrap_or(session.terminal_history.len());
                                        let next = current.saturating_sub(1);
                                        session.terminal_history_index = Some(next);
                                        if let Some(value) =
                                            session.terminal_history.get(next).cloned()
                                        {
                                            session.terminal_input = value;
                                        }
                                    }
                                } else if ui.input(|input| input.key_pressed(egui::Key::ArrowDown))
                                {
                                    if let Some(current) = session.terminal_history_index {
                                        let next = current + 1;
                                        if next >= session.terminal_history.len() {
                                            session.terminal_history_index = None;
                                            session.terminal_input.clear();
                                        } else {
                                            session.terminal_history_index = Some(next);
                                            if let Some(value) =
                                                session.terminal_history.get(next).cloned()
                                            {
                                                session.terminal_input = value;
                                            }
                                        }
                                    }
                                }
                                if ui.input(|input| input.key_pressed(egui::Key::Enter)) {
                                    submit = true;
                                }
                            }
                            if session.terminal_focus {
                                response.request_focus();
                                session.terminal_focus = false;
                            }
                        } else {
                            session.terminal_focus = false;
                        }
                    });
                });
            if ui.input(|input| input.key_pressed(egui::Key::Escape)) {
                close = true;
            }
        },
    );

    if close {
        session.close_terminal_panel();
    } else if submit {
        session.submit_terminal();
    }
}

fn draw_signin_panel(ctx: &egui::Context, stage_rect: egui::Rect, session: &mut ViewerSession) {
    let panel_w = (stage_rect.width() - 24.0).clamp(240.0, 312.0);
    let rect = egui::Rect::from_min_size(
        egui::pos2(stage_rect.right() - 12.0 - panel_w, stage_rect.top() + 12.0),
        egui::vec2(panel_w, 100.0),
    );
    let mut close = false;
    let mut sign_in_clicked = false;
    let inner_w = (panel_w - 24.0).max(120.0);

    panel_shell(
        ctx,
        egui::Id::unique(("rdesk-signin-panel", session.id)),
        rect,
        panel_signin_bg(),
        false,
        |ui| {
            ui.spacing_mut().item_spacing = egui::vec2(4.0, 6.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 7.0;
                let (icon_rect, _) = ui.allocate_exact_size(egui::vec2(15.0, 15.0), Sense::hover());
                LucideIcon::ShieldCheck.draw(
                    &ui.painter_at(icon_rect),
                    icon_rect.center(),
                    PANEL_ACCENT,
                    15.0,
                );
                ui.label(
                    RichText::new("Windows sign-in")
                        .size(12.0)
                        .strong()
                        .family(semibold_family())
                        .color(PANEL_TITLE),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if panel_icon_button(ui, LucideIcon::X, "Close the sign-in panel", false, 26.0)
                    {
                        close = true;
                    }
                });
            });
            ui.label(
                RichText::new("ACCOUNT")
                    .size(9.5)
                    .strong()
                    .family(semibold_family())
                    .color(PANEL_SOFT),
            );
            let account_response = panel_text_input(
                ui,
                &mut session.login_user,
                "DOMAIN\\user or user@domain",
                false,
                inner_w - 2.0,
            );
            ui.label(
                RichText::new("PASSWORD")
                    .size(9.5)
                    .strong()
                    .family(semibold_family())
                    .color(PANEL_SOFT),
            );
            let _password_response = egui::Frame::new()
                .fill(PANEL_FIELD_BG)
                .stroke(Stroke::new(
                    1.0,
                    Color32::from_rgba_unmultiplied(255, 255, 255, 41),
                ))
                .corner_radius(CornerRadius::same(7))
                .inner_margin(Margin::symmetric(8, 3))
                .show(ui, |ui| {
                    ui.set_width(inner_w - 2.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        let edit_w = (ui.available_width() - 28.0).max(60.0);
                        let response = ui.add(
                            egui::TextEdit::singleline(&mut session.login_password)
                                .password(!session.show_login_password)
                                .hint_text(
                                    RichText::new("Windows password")
                                        .size(11.5)
                                        .color(Color32::from_rgb(143, 153, 168)),
                                )
                                .font(egui::FontId::proportional(11.5))
                                .text_color(PANEL_TITLE)
                                .desired_width(edit_w)
                                .frame(egui::Frame::new()),
                        );
                        if panel_icon_button(
                            ui,
                            if session.show_login_password {
                                LucideIcon::EyeOff
                            } else {
                                LucideIcon::Eye
                            },
                            if session.show_login_password {
                                "Hide the password"
                            } else {
                                "Show the password"
                            },
                            false,
                            24.0,
                        ) {
                            session.show_login_password = !session.show_login_password;
                        }
                        response
                    })
                    .inner
                })
                .inner;
            ui.add_space(2.0);
            panel_checkbox(ui, &mut session.remember_login, "Remember on this PC");
            if panel_button(ui, "Sign in", PanelButtonKind::Primary, true) {
                sign_in_clicked = true;
            }
            let note = session.login_status.clone().unwrap_or_else(|| {
                if session.secure_login {
                    "The saved account signs in automatically. If it is missing or rejected, enter the account and password here.".to_string()
                } else {
                    "The host is not running the rDesk Windows service, so it cannot reach the sign-in or lock screen. This panel types into the focused field on the current desktop.".to_string()
                }
            });
            ui.add(egui::Label::new(RichText::new(note).size(9.5).color(PANEL_MUTED)).wrap());
            if session.sign_in_focus_requested {
                account_response.request_focus();
                session.sign_in_focus_requested = false;
            }
            if ui.input(|input| input.key_pressed(egui::Key::Escape)) {
                close = true;
            } else if ui.input(|input| input.key_pressed(egui::Key::Enter)) {
                sign_in_clicked = true;
            }
        },
    );

    if close {
        session.close_sign_in();
    } else if sign_in_clicked {
        session.send_login();
    }
}

fn draw_tool_session(
    ui: &mut Ui,
    ctx: &egui::Context,
    session: &mut ViewerSession,
    available: egui::Vec2,
) -> ViewerAction {
    ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
    let (stage_rect, _) =
        ui.allocate_exact_size(available.max(egui::vec2(1.0, 1.0)), Sense::hover());
    paint_viewer_stage_background(&ui.painter_at(stage_rect), stage_rect);
    if !session.files_open && !session.terminal_open {
        let time = ui.input(|input| input.time);
        let painter = ui.painter_at(stage_rect);
        draw_viewer_spinner(
            &painter,
            egui::pos2(stage_rect.center().x, stage_rect.center().y - 18.0),
            10.0,
            Color32::from_rgb(109, 168, 255),
            time,
            2.2,
        );
        let message = match session.tool {
            Some(ToolMode::Cli) => "Remote CLI closed. Right-click the session tab to reopen it.",
            Some(ToolMode::Files) => {
                "Remote files closed. Right-click the session tab to reopen them."
            }
            None => "Right-click the session tab to open remote files or the CLI.",
        };
        let galley = painter.layout_no_wrap(
            message.to_string(),
            egui::FontId::proportional(11.5),
            Color32::from_rgb(174, 183, 197),
        );
        painter.galley(
            egui::pos2(
                stage_rect.center().x - galley.size().x / 2.0,
                stage_rect.center().y + 4.0,
            ),
            galley,
            Color32::from_rgb(174, 183, 197),
        );
    }
    if session.files_open {
        draw_files_panel(ctx, stage_rect, session);
    }
    if session.terminal_open {
        draw_terminal_panel(ctx, stage_rect, session);
    }
    ViewerAction::None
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
fn device_card_widget(
    ui: &mut Ui,
    card: &DeviceCard,
    width: f32,
    height: f32,
    view_only_enabled: bool,
) -> DeviceCardAction {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, height), Sense::click());
    let hovered = response.hovered();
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
        semibold_font(16.0),
        theme_text(),
        (content_right - reserve_update - name_left).max(24.0),
    );
    let name_pos = egui::pos2(name_left, avatar.center().y - name_galley.size().y / 2.0);
    painter.galley(name_pos, name_galley.clone(), theme_text());
    painter.galley(name_pos + egui::vec2(0.35, 0.0), name_galley, theme_text());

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

    if card.saved_password {
        LucideIcon::KeyRound.draw(
            &painter,
            egui::pos2(badge_rect.right() + 10.0, badge_rect.center().y),
            theme_green_text(),
            12.0,
        );
    }

    if hovered {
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
    let connect_clicked = !update_clicked && response.clicked();
    let mut menu_action = None;
    response.context_menu(|ui| {
        menu_action = host_context_menu(
            ui,
            &card.host_id,
            card.saved_password,
            None,
            view_only_enabled,
        );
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
    view_only_enabled: bool,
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
                let action = device_card_widget(ui, card, card_width, height, view_only_enabled);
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

fn format_notice_age(elapsed: Duration) -> String {
    let seconds = elapsed.as_secs();
    if seconds < 5 {
        "just now".to_string()
    } else if seconds < 60 {
        format!("{seconds}s ago")
    } else if seconds < 3600 {
        format!("{}m ago", seconds / 60)
    } else if seconds < 86_400 {
        format!("{}h ago", seconds / 3600)
    } else {
        format!("{}d ago", seconds / 86_400)
    }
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
    rdesk_button(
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

fn rdesk_button(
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
    let opacity: f32 = if enabled { 1.0 } else { 0.52 };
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
                {
                    let shadow = egui::epaint::Shadow {
                        offset: [0, if hovered { 10 } else { 8 }],
                        blur: if hovered { 26 } else { 22 },
                        spread: 0,
                        color: if hovered {
                            Color32::from_rgba_unmultiplied(0, 100, 240, 77)
                        } else {
                            Color32::from_rgba_unmultiplied(
                                0,
                                91,
                                220,
                                (56.0 * opacity).round() as u8,
                            )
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
    let cap = (radius as f32).min(rect.height() / 2.0);
    let mid_top = rect.top() + cap;
    let mid_bottom = rect.bottom() - cap;
    if mid_bottom > mid_top {
        let mut mesh = egui::Mesh::default();
        mesh.colored_vertex(egui::pos2(rect.left(), mid_top), top);
        mesh.colored_vertex(egui::pos2(rect.right(), mid_top), top);
        mesh.colored_vertex(egui::pos2(rect.left(), mid_bottom), bottom);
        mesh.colored_vertex(egui::pos2(rect.right(), mid_bottom), bottom);
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(1, 3, 2);
        painter.add(egui::Shape::mesh(mesh));
    }
    let top_cap = egui::Rect::from_min_max(rect.min, egui::pos2(rect.max.x, mid_top));
    painter.rect_filled(
        top_cap,
        CornerRadius {
            nw: radius,
            ne: radius,
            sw: 0,
            se: 0,
        },
        top,
    );
    let bottom_cap = egui::Rect::from_min_max(egui::pos2(rect.min.x, mid_bottom), rect.max);
    painter.rect_filled(
        bottom_cap,
        CornerRadius {
            nw: 0,
            ne: 0,
            sw: radius,
            se: radius,
        },
        bottom,
    );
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
                ui.add(
                    egui::Label::new(
                        RichText::new(title)
                            .size(11.5)
                            .strong()
                            .family(semibold_family())
                            .color(theme_text()),
                    )
                    .wrap(),
                );
                if !description.is_empty() {
                    ui.add(
                        egui::Label::new(
                            RichText::new(description).size(10.0).color(theme_muted_2()),
                        )
                        .wrap(),
                    );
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
                ui.add(
                    egui::Label::new(
                        RichText::new(title)
                            .size(11.5)
                            .strong()
                            .family(semibold_family())
                            .color(theme_text()),
                    )
                    .wrap(),
                );
                if !description.is_empty() {
                    ui.add(
                        egui::Label::new(
                            RichText::new(description).size(10.0).color(theme_muted_2()),
                        )
                        .wrap(),
                    );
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
    History,
    Settings,
}

fn sidebar_nav_item(ui: &mut Ui, icon: NavIcon, label: &str, active: bool) -> bool {
    sidebar_nav_item_badge(ui, icon, label, active, None)
}

fn sidebar_nav_item_badge(
    ui: &mut Ui,
    icon: NavIcon,
    label: &str,
    active: bool,
    badge: Option<usize>,
) -> bool {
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
    if let Some(count) = badge.filter(|count| *count > 0) {
        let text = if count > 99 {
            "99+".to_string()
        } else {
            count.to_string()
        };
        let galley = painter.layout_no_wrap(text, semibold_font(9.5), Color32::WHITE);
        let badge_width = galley.size().x + 11.0;
        let badge_rect = egui::Rect::from_min_size(
            egui::pos2(
                rect.right() - 9.0 - badge_width,
                rect.center().y - 8.5,
            ),
            egui::vec2(badge_width, 17.0),
        );
        painter.rect_filled(badge_rect, CornerRadius::same(9), theme_accent());
        painter.galley(
            egui::pos2(
                badge_rect.center().x - galley.size().x / 2.0,
                badge_rect.center().y - galley.size().y / 2.0,
            ),
            galley,
            Color32::WHITE,
        );
    }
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
        NavIcon::History => LucideIcon::History,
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
    matches!(chosen, egui::Key::M | egui::Key::R).then_some(chosen)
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

fn device_needs_update(device: &RelayDevice, current: &str) -> bool {
    !device.version.trim().is_empty() && is_older_version(&device.version, current)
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

fn cursor_icon_for_shape(shape: &str) -> egui::CursorIcon {
    match shape.trim().to_ascii_lowercase().as_str() {
        "none" => egui::CursorIcon::None,
        "text" => egui::CursorIcon::Text,
        "pointer" | "hand" => egui::CursorIcon::PointingHand,
        "wait" => egui::CursorIcon::Wait,
        "progress" => egui::CursorIcon::Progress,
        "crosshair" | "cross" => egui::CursorIcon::Crosshair,
        "ns-resize" | "row-resize" => egui::CursorIcon::ResizeVertical,
        "ew-resize" | "col-resize" => egui::CursorIcon::ResizeHorizontal,
        "nwse-resize" => egui::CursorIcon::ResizeNwSe,
        "nesw-resize" => egui::CursorIcon::ResizeNeSw,
        "move" | "size-all" => egui::CursorIcon::Move,
        "not-allowed" | "no-drop" => egui::CursorIcon::NotAllowed,
        "help" => egui::CursorIcon::Help,
        "grab" => egui::CursorIcon::Grab,
        "grabbing" => egui::CursorIcon::Grabbing,
        "copy" => egui::CursorIcon::Copy,
        "alias" => egui::CursorIcon::Alias,
        "cell" => egui::CursorIcon::Cell,
        "context-menu" => egui::CursorIcon::ContextMenu,
        "vertical-text" => egui::CursorIcon::VerticalText,
        "zoom-in" => egui::CursorIcon::ZoomIn,
        "zoom-out" => egui::CursorIcon::ZoomOut,
        _ => egui::CursorIcon::Default,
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

    #[test]
    fn remote_cursor_shapes_map_to_egui_icons() {
        assert_eq!(
            cursor_icon_for_shape("pointer"),
            egui::CursorIcon::PointingHand
        );
        assert_eq!(cursor_icon_for_shape("text"), egui::CursorIcon::Text);
        assert_eq!(
            cursor_icon_for_shape("ns-resize"),
            egui::CursorIcon::ResizeVertical
        );
        assert_eq!(
            cursor_icon_for_shape("nwse-resize"),
            egui::CursorIcon::ResizeNwSe
        );
        assert_eq!(cursor_icon_for_shape("none"), egui::CursorIcon::None);
    }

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
        assert_eq!(hidden_hotkey_key(&key_event(egui::Key::U, all)), None);
        assert_eq!(hidden_hotkey_key(&key_event(egui::Key::V, all)), None);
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
    fn activity_age_labels_are_short() {
        assert_eq!(format_notice_age(Duration::from_secs(0)), "just now");
        assert_eq!(format_notice_age(Duration::from_secs(4)), "just now");
        assert_eq!(format_notice_age(Duration::from_secs(15)), "15s ago");
        assert_eq!(format_notice_age(Duration::from_secs(125)), "2m ago");
        assert_eq!(format_notice_age(Duration::from_secs(7200)), "2h ago");
        assert_eq!(format_notice_age(Duration::from_secs(180_000)), "2d ago");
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

    #[test]
    fn service_config_overlays_host_fields_but_keeps_local_preferences() {
        let mut config = Config {
            viewer_preset: "quality".to_string(),
            minimize_to_tray: false,
            address_book_seeded: true,
            ..Default::default()
        };
        let host = UiConfig {
            id: "123456789".to_string(),
            password: "service-password".to_string(),
            master_password: "service-master-password".to_string(),
            host_port: 48000,
            discovery_port: 48001,
            monitor_index: 2,
            allow_input: true,
            allow_multiple_viewers: false,
            relay_url: "wss://relay.example".to_string(),
            relay_secret: "0123456789abcdef0123456789abcdef".to_string(),
            auto_update: false,
        };
        apply_service_config(&mut config, &host);
        assert_eq!(config.id, "123456789");
        assert_eq!(config.password, "service-password");
        assert_eq!(config.master_password, "service-master-password");
        assert!(config.master_password_set);
        assert_eq!(config.host_port, 48000);
        assert_eq!(config.discovery_port, 48001);
        assert_eq!(config.monitor_index, 2);
        assert!(!config.allow_multiple_viewers);
        assert_eq!(config.relay_url, "wss://relay.example");
        assert!(config.auto_start);
        assert_eq!(config.viewer_preset, "quality");
        assert!(!config.minimize_to_tray);
    }

    #[test]
    fn partial_crop_blit_reports_clipped_dirty_rect() {
        let mut canvas = vec![0u8; 4 * 4 * 4];
        let source: Vec<u8> = (0..(2 * 2 * 4)).map(|i| (i % 251) as u8).collect();
        let rect = blit_crop_rgba(
            &mut canvas,
            4,
            4,
            &source,
            2,
            2,
            3,
            2,
            4,
            4,
        )
        .expect("visible crop");
        assert_eq!(
            rect,
            DirtyRect {
                x: 3,
                y: 2,
                w: 1,
                h: 2,
            }
        );
        // Only the visible one-pixel column is written.
        assert_eq!(&canvas[(2 * 4 + 3) * 4..(2 * 4 + 4) * 4], &source[..4]);
        assert_eq!(&canvas[(3 * 4 + 3) * 4..(3 * 4 + 4) * 4], &source[8..12]);
        assert!(canvas[(2 * 4 + 2) * 4..(2 * 4 + 3) * 4]
            .iter()
            .all(|byte| *byte == 0));
    }

    #[test]
    fn offscreen_crop_blit_returns_no_dirty_rect() {
        let mut canvas = vec![0u8; 4 * 4 * 4];
        let source = vec![1u8; 2 * 2 * 4];
        assert_eq!(
            blit_crop_rgba(&mut canvas, 4, 4, &source, 2, 2, 4, 4, 4, 4),
            None
        );
        assert!(canvas.iter().all(|byte| *byte == 0));
    }

    #[test]
    fn dirty_rects_merge_overlapping_and_nearby_regions() {
        let merged = merge_dirty_rects(
            vec![
                DirtyRect { x: 0, y: 0, w: 4, h: 4 },
                DirtyRect { x: 10, y: 0, w: 4, h: 4 },
                DirtyRect { x: 40, y: 0, w: 4, h: 4 },
                DirtyRect { x: 42, y: 3, w: 4, h: 4 },
            ],
            8,
        );
        assert_eq!(
            merged,
            vec![
                DirtyRect { x: 0, y: 0, w: 14, h: 4 },
                DirtyRect { x: 40, y: 0, w: 6, h: 7 },
            ]
        );
    }

    #[test]
    fn crop_color_image_extracts_only_the_dirty_rows() {
        let mut canvas = vec![0u8; 3 * 3 * 4];
        for y in 0..3 {
            for x in 0..3 {
                let i = (y * 3 + x) * 4;
                canvas[i] = x as u8;
                canvas[i + 1] = y as u8;
                canvas[i + 2] = (x + y) as u8;
                canvas[i + 3] = 255;
            }
        }
        let image = crop_color_image(
            &canvas,
            3,
            3,
            DirtyRect { x: 1, y: 1, w: 2, h: 2 },
        )
        .expect("subimage");
        assert_eq!(image.size, [2, 2]);
        assert_eq!(image.pixels[0].to_array(), [1, 1, 2, 255]);
        assert_eq!(image.pixels[1].to_array(), [2, 1, 3, 255]);
        assert_eq!(image.pixels[2].to_array(), [1, 2, 3, 255]);
        assert_eq!(image.pixels[3].to_array(), [2, 2, 4, 255]);
    }

    #[test]
    fn active_sessions_stream_at_preset_rate_and_background_at_low_rate() {
        assert_eq!(stream_fps(false, ViewerPreset::Speed), 30);
        assert_eq!(stream_fps(false, ViewerPreset::Balanced), 30);
        assert_eq!(stream_fps(false, ViewerPreset::Quality), 30);
        assert_eq!(stream_fps(true, ViewerPreset::Quality), BACKGROUND_STREAM_FPS);
        assert!(!session_is_background(Some(7), 7));
        assert!(session_is_background(Some(8), 7));
        assert!(session_is_background(None, 7));
    }

    #[test]
    fn upload_batch_prefers_full_frames_over_partial_rects() {
        let mut batch = FrameUploadBatch::default();
        batch.push_dirty(DirtyRect { x: 1, y: 2, w: 3, h: 4 });
        assert!(!batch.is_empty());
        batch.mark_full();
        assert!(batch.full);
        assert!(batch.dirty.is_empty());
        batch.push_dirty(DirtyRect { x: 0, y: 0, w: 2, h: 2 });
        assert!(batch.dirty.is_empty());
    }

    fn display(index: usize, width: u32, height: u32, primary: bool) -> rdesk_core::protocol::DisplayInfo {
        rdesk_core::protocol::DisplayInfo {
            index,
            name: format!("DISPLAY{index}"),
            width,
            height,
            primary,
        }
    }

    #[test]
    fn two_monitor_boxes_toggle_between_single_and_all() {
        let displays = vec![
            display(0, 1920, 1080, true),
            display(1, 2560, 1440, false),
            display(capture::ALL_MONITORS_INDEX, 4480, 1440, false),
        ];
        // Only monitor 0 is on; selecting monitor 1 turns both on => All.
        assert_eq!(next_monitor_selection(&displays, Some(0), 1), Some(capture::ALL_MONITORS_INDEX));
        // Both on; clicking monitor 0 turns it off => only monitor 1 remains.
        assert_eq!(next_monitor_selection(&displays, Some(capture::ALL_MONITORS_INDEX), 0), Some(1));
        // Cannot turn off the last remaining monitor.
        assert_eq!(next_monitor_selection(&displays, Some(0), 0), None);
    }

    #[test]
    fn three_monitor_boxes_select_single_or_all() {
        let displays = vec![
            display(0, 1920, 1080, true),
            display(1, 2560, 1440, false),
            display(2, 1920, 1080, false),
            display(capture::ALL_MONITORS_INDEX, 6400, 1440, false),
        ];
        assert_eq!(next_monitor_selection(&displays, Some(0), 2), Some(2));
        assert_eq!(next_monitor_selection(&displays, Some(2), capture::ALL_MONITORS_INDEX), Some(capture::ALL_MONITORS_INDEX));
        assert_eq!(next_monitor_selection(&displays, Some(capture::ALL_MONITORS_INDEX), 1), Some(1));
    }

    #[test]
    fn published_version_drives_remote_update_comparison() {
        let device = RelayDevice {
            id: "123456789".to_string(),
            name: "Host".to_string(),
            version: "0.4.50".to_string(),
            addrs: Vec::new(),
            busy: false,
        };
        assert!(device_needs_update(&device, "0.4.60"));
        assert!(!device_needs_update(&device, "0.4.50"));
        assert!(!device_needs_update(&device, "0.4.40"));
    }
}
