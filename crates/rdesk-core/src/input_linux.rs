//! Linux input injection through a pair of uinput virtual devices.
//!
//! Wayland does not let a normal client move the pointer or type keys. The
//! kernel's uinput interface is the display-server-independent way to do it:
//! the host creates a virtual mouse and keyboard, and the compositor treats
//! them like real hardware. `/dev/uinput` must be writable by the user running
//! rDesk (the NixOS module installs a udev rule for this).

use std::cell::RefCell;

use evdev::uinput::VirtualDevice;
use evdev::{
    AbsInfo, AbsoluteAxisCode, AttributeSet, EventType, InputEvent, KeyCode, PropType,
    RelativeAxisCode, UinputAbsSetup,
};

use crate::capture::{self, Monitor};
use crate::protocol::MouseButton;

/// The pointer's absolute range. 0..=32767 is the conventional range used by
/// absolute pointing devices; the compositor maps it onto the desktop.
const ABS_MAX: i32 = 32767;

struct Devices {
    mouse: VirtualDevice,
    keyboard: VirtualDevice,
}

thread_local! {
    static DEVICES: RefCell<Option<Devices>> = const { RefCell::new(None) };
    /// Virtual-desktop bounds used to map the selected monitor's normalized
    /// pointer coordinates onto the absolute uinput axes.
    static BOUNDS: RefCell<Option<(i32, i32, u32, u32)>> = const { RefCell::new(None) };
}

/// Creates the virtual devices on the calling thread. Call this from the input
/// worker before applying events; the devices live in that thread's TLS.
pub fn init() -> Result<(), String> {
    // The worker thread is long-lived, so create the devices once. A full key
    // range keeps the device usable with any keyboard layout the viewer sends.
    let mut keys = AttributeSet::<KeyCode>::new();
    for code in 1..=0x2ffu16 {
        keys.insert(KeyCode(code));
    }

    let mut buttons = AttributeSet::<KeyCode>::new();
    for code in 0x110..=0x117u16 {
        buttons.insert(KeyCode(code));
    }

    let mut relative = AttributeSet::<RelativeAxisCode>::new();
    relative.insert(RelativeAxisCode::REL_WHEEL);
    relative.insert(RelativeAxisCode::REL_HWHEEL);

    let mut props = AttributeSet::<PropType>::new();
    props.insert(PropType::POINTER);

    let mouse = VirtualDevice::builder()
        .map_err(|err| format!("could not open /dev/uinput: {err}"))?
        .name("rDesk virtual mouse")
        .with_properties(&props)
        .map_err(|err| format!("could not mark the virtual mouse as a pointer: {err}"))?
        .with_keys(&buttons)
        .map_err(|err| format!("could not advertise mouse buttons: {err}"))?
        .with_relative_axes(&relative)
        .map_err(|err| format!("could not advertise mouse wheel: {err}"))?
        .with_absolute_axis(&UinputAbsSetup::new(
            AbsoluteAxisCode::ABS_X,
            AbsInfo::new(0, 0, ABS_MAX, 0, 0, 0),
        ))
        .map_err(|err| format!("could not advertise the pointer X axis: {err}"))?
        .with_absolute_axis(&UinputAbsSetup::new(
            AbsoluteAxisCode::ABS_Y,
            AbsInfo::new(0, 0, ABS_MAX, 0, 0, 0),
        ))
        .map_err(|err| format!("could not advertise the pointer Y axis: {err}"))?
        .build()
        .map_err(|err| format!("could not create the virtual mouse: {err}"))?;

    let keyboard = VirtualDevice::builder()
        .map_err(|err| format!("could not open /dev/uinput: {err}"))?
        .name("rDesk virtual keyboard")
        .with_keys(&keys)
        .map_err(|err| format!("could not advertise keyboard keys: {err}"))?
        .build()
        .map_err(|err| format!("could not create the virtual keyboard: {err}"))?;

    DEVICES.with(|slot| *slot.borrow_mut() = Some(Devices { mouse, keyboard }));
    BOUNDS.with(|slot| *slot.borrow_mut() = None);
    refresh_bounds();
    Ok(())
}

/// Recomputes the virtual-desktop bounds. Called at startup and whenever the
/// session's monitor changes.
pub fn refresh_bounds() {
    let monitors = capture::list_monitors().unwrap_or_default();
    let bounds = virtual_bounds(&monitors);
    BOUNDS.with(|slot| *slot.borrow_mut() = bounds);
}

fn virtual_bounds(monitors: &[Monitor]) -> Option<(i32, i32, u32, u32)> {
    let first = monitors.first()?;
    let mut left = first.x;
    let mut top = first.y;
    let mut right = first.x.saturating_add(first.width as i32);
    let mut bottom = first.y.saturating_add(first.height as i32);
    for monitor in &monitors[1..] {
        left = left.min(monitor.x);
        top = top.min(monitor.y);
        right = right.max(monitor.x.saturating_add(monitor.width as i32));
        bottom = bottom.max(monitor.y.saturating_add(monitor.height as i32));
    }
    Some((
        left,
        top,
        (right - left).max(1) as u32,
        (bottom - top).max(1) as u32,
    ))
}

fn with_devices(f: impl FnOnce(&mut Devices)) {
    DEVICES.with(|slot| {
        if let Some(devices) = slot.borrow_mut().as_mut() {
            f(devices);
        }
    });
}

/// Moves the pointer to a normalized position inside `monitor`.
pub fn move_abs(monitor: &Monitor, nx: f64, ny: f64) {
    let (vx, vy, vw, vh) = BOUNDS
        .with(|slot| *slot.borrow())
        .unwrap_or((0, 0, monitor.width.max(1), monitor.height.max(1)));
    let px = monitor.x as f64 + nx.clamp(0.0, 1.0) * (monitor.width.saturating_sub(1)) as f64;
    let py = monitor.y as f64 + ny.clamp(0.0, 1.0) * (monitor.height.saturating_sub(1)) as f64;
    let ax = (((px - vx as f64) * ABS_MAX as f64) / (vw.saturating_sub(1)).max(1) as f64)
        .round()
        .clamp(0.0, ABS_MAX as f64) as i32;
    let ay = (((py - vy as f64) * ABS_MAX as f64) / (vh.saturating_sub(1)).max(1) as f64)
        .round()
        .clamp(0.0, ABS_MAX as f64) as i32;
    with_devices(|devices| {
        let _ = devices.mouse.emit(&[
            InputEvent::new(EventType::ABSOLUTE.0, AbsoluteAxisCode::ABS_X.0, ax),
            InputEvent::new(EventType::ABSOLUTE.0, AbsoluteAxisCode::ABS_Y.0, ay),
        ]);
    });
}

pub fn button(button: MouseButton, down: bool) {
    let code = match button {
        MouseButton::Left => 0x110,    // BTN_LEFT
        MouseButton::Right => 0x111,   // BTN_RIGHT
        MouseButton::Middle => 0x112,  // BTN_MIDDLE
        MouseButton::Back => 0x113,    // BTN_SIDE
        MouseButton::Forward => 0x114, // BTN_EXTRA
    };
    with_devices(|devices| {
        let _ = devices.mouse.emit(&[InputEvent::new(
            EventType::KEY.0,
            code,
            i32::from(down),
        )]);
    });
}

pub fn wheel(dx: f32, dy: f32) {
    with_devices(|devices| {
        let vertical = (-dy).round() as i32;
        if vertical != 0 {
            let _ = devices.mouse.emit(&[InputEvent::new(
                EventType::RELATIVE.0,
                RelativeAxisCode::REL_WHEEL.0,
                vertical,
            )]);
        }
        let horizontal = dx.round() as i32;
        if horizontal != 0 {
            let _ = devices.mouse.emit(&[InputEvent::new(
                EventType::RELATIVE.0,
                RelativeAxisCode::REL_HWHEEL.0,
                horizontal,
            )]);
        }
    });
}

/// Emits a Windows virtual-key code as a Linux key. The viewer already maps
/// UI key events to VK values, so this is the only translation left.
pub fn key_vk(vk: u16, up: bool) -> Result<(), String> {
    let code = vk_to_evdev(vk).ok_or_else(|| format!("unsupported key code 0x{vk:02x}"))?;
    emit_key(code, up);
    Ok(())
}

/// Types one UTF-16 code unit. Printable ASCII is translated to the matching
/// key and, when needed, Shift; other characters are skipped because uinput
/// has no text event.
pub fn key_unicode(unit: u16, up: bool) -> Result<(), String> {
    let Some(ch) = char::from_u32(unit as u32) else {
        return Ok(());
    };
    let Some((code, shift)) = char_to_evdev(ch) else {
        return Ok(());
    };
    if shift {
        emit_key(KEY_LEFTSHIFT, false);
    }
    emit_key(code, up);
    if shift {
        emit_key(KEY_LEFTSHIFT, true);
    }
    Ok(())
}

fn emit_key(code: u16, up: bool) {
    with_devices(|devices| {
        let _ = devices
            .keyboard
            .emit(&[InputEvent::new(EventType::KEY.0, code, i32::from(!up))]);
    });
}

const KEY_LEFTSHIFT: u16 = 42;

/// Windows virtual-key code to Linux input-event code.
fn vk_to_evdev(vk: u16) -> Option<u16> {
    let code = match vk {
        0x08 => 14,         // Backspace
        0x09 => 15,         // Tab
        0x0D => 28,         // Enter
        0x13 => 119,        // Pause
        0x14 => 58,         // CapsLock
        0x1B => 1,          // Escape
        0x20 => 57,         // Space
        0x21 => 104,        // PageUp
        0x22 => 109,        // PageDown
        0x23 => 107,        // End
        0x24 => 102,        // Home
        0x25 => 105,        // Left
        0x26 => 103,        // Up
        0x27 => 106,        // Right
        0x28 => 108,        // Down
        0x2C => 99,         // PrintScreen
        0x2D => 110,        // Insert
        0x2E => 111,        // Delete
        0x5B => 125,        // MetaLeft
        0x5C => 126,        // MetaRight
        0x5D => 127,        // ContextMenu
        0x60 => 82,         // Numpad0
        0x61 => 79,         // Numpad1
        0x62 => 80,         // Numpad2
        0x63 => 81,         // Numpad3
        0x64 => 75,         // Numpad4
        0x65 => 76,         // Numpad5
        0x66 => 77,         // Numpad6
        0x67 => 71,         // Numpad7
        0x68 => 72,         // Numpad8
        0x69 => 73,         // Numpad9
        0x6A => 55,         // NumpadMultiply
        0x6B => 78,         // NumpadAdd
        0x6D => 74,         // NumpadSubtract
        0x6E => 83,         // NumpadDecimal
        0x6F => 98,         // NumpadDivide
        0x70..=0x78 => 59 + (vk - 0x70), // F1..F9
        0x79 => 68,         // F10
        0x7A => 87,         // F11
        0x7B => 88,         // F12
        0x90 => 69,         // NumLock
        0x91 => 70,         // ScrollLock
        0xA0 | 0x10 => 42,  // ShiftLeft
        0xA1 => 54,         // ShiftRight
        0xA2 | 0x11 => 29,  // ControlLeft
        0xA3 => 97,         // ControlRight
        0xA4 | 0x12 => 56,  // AltLeft
        0xA5 => 100,        // AltRight
        0xBA => 39,         // Semicolon
        0xBB => 13,         // Equal
        0xBC => 51,         // Comma
        0xBD => 12,         // Minus
        0xBE => 52,         // Period
        0xBF => 53,         // Slash
        0xC0 => 41,         // Backquote
        0xDB => 26,         // BracketLeft
        0xDC => 43,         // Backslash
        0xDD => 27,         // BracketRight
        0xDE => 40,         // Quote
        0xE2 => 86,         // IntlBackslash
        0x30 => 11,         // Digit0
        0x31..=0x39 => 2 + (vk - 0x31), // Digit1..9
        0x41..=0x5A => 30 + (vk - 0x41), // KeyA..Z (30..55)
        _ => return None,
    };
    Some(code)
}

/// ASCII character to (key code, needs Shift).
fn char_to_evdev(ch: char) -> Option<(u16, bool)> {
    let code = match ch {
        'a'..='z' => 30 + (ch as u16 - 'a' as u16),
        'A'..='Z' => 30 + (ch as u16 - 'A' as u16),
        '0' => 11,
        '1'..='9' => 2 + (ch as u16 - '1' as u16),
        ' ' => 57,
        '\n' | '\r' => 28,
        '\t' => 15,
        '-' => 12,
        '=' => 13,
        '[' => 26,
        ']' => 27,
        '\\' => 43,
        ';' => 39,
        '\'' => 40,
        '`' => 41,
        ',' => 51,
        '.' => 52,
        '/' => 53,
        _ => {
            let shifted = match ch {
                '!' => ('1', true),
                '@' => ('2', true),
                '#' => ('3', true),
                '$' => ('4', true),
                '%' => ('5', true),
                '^' => ('6', true),
                '&' => ('7', true),
                '*' => ('8', true),
                '(' => ('9', true),
                ')' => ('0', true),
                '_' => ('-', true),
                '+' => ('=', true),
                '{' => ('[', true),
                '}' => (']', true),
                '|' => ('\\', true),
                ':' => (';', true),
                '"' => ('\'', true),
                '~' => ('`', true),
                '<' => (',', true),
                '>' => ('.', true),
                '?' => ('/', true),
                _ => return None,
            };
            let (base, _) = char_to_evdev(shifted.0)?;
            return Some((base, true));
        }
    };
    let shift = ch.is_ascii_uppercase();
    Some((code, shift))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_letters_and_digits() {
        assert_eq!(vk_to_evdev(0x41), Some(30));
        assert_eq!(vk_to_evdev(0x5A), Some(55));
        assert_eq!(vk_to_evdev(0x30), Some(11));
        assert_eq!(vk_to_evdev(0x39), Some(10));
    }

    #[test]
    fn maps_function_keys() {
        assert_eq!(vk_to_evdev(0x70), Some(59));
        assert_eq!(vk_to_evdev(0x7B), Some(88));
    }

    #[test]
    fn maps_shifted_punctuation() {
        assert_eq!(char_to_evdev('a'), Some((30, false)));
        assert_eq!(char_to_evdev('A'), Some((30, true)));
        assert_eq!(char_to_evdev('!'), Some((2, true)));
        assert_eq!(char_to_evdev(' '), Some((57, false)));
    }
}
