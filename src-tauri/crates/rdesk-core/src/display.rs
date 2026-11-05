#![cfg_attr(not(windows), allow(dead_code))]

//! Changes the shared monitor's display mode so the viewer can show it 1:1.
//!
//! The viewer reports the area it has for the remote screen. The host switches
//! the captured display to the supported mode that fits that area best, which
//! keeps text and window layout at their native size instead of scaling a large
//! desktop down into a small window. The mode that was active before the first
//! change is put back when the session ends.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DisplaySize {
    pub width: u32,
    pub height: u32,
}

impl DisplaySize {
    fn area(self) -> u64 {
        self.width as u64 * self.height as u64
    }
}

/// Smallest and largest modes we are willing to pick. The lower bound keeps a
/// tiny viewer window from shrinking the host into an unusable resolution.
const MIN_WIDTH: u32 = 640;
const MIN_HEIGHT: u32 = 480;
const MAX_WIDTH: u32 = 7680;
const MAX_HEIGHT: u32 = 4320;

/// A mode only wins if it beats the current one by this much. Without the
/// margin every window resize would flip modes.
const SWITCH_MARGIN: f64 = 0.04;

/// How strongly a mode is penalized for being far from the viewer's 1:1 size.
/// With `SWITCH_MARGIN` this leaves a dead band of roughly ±30% around it.
const SCALE_PENALTY: f64 = 0.15;

/// The factor by which `mode` is scaled to fit inside `desired`.
fn fit_scale(mode: DisplaySize, desired: DisplaySize) -> f64 {
    let sx = desired.width as f64 / mode.width.max(1) as f64;
    let sy = desired.height as f64 / mode.height.max(1) as f64;
    sx.min(sy)
}

/// How much of the available area the mode covers after being aspect-fitted,
/// in `0.0..=1.0`. Same-aspect modes all score 1.0 no matter their size, so
/// [`display_score`] adds the distance from 1:1 as a tie-breaker.
fn fill_ratio(mode: DisplaySize, desired: DisplaySize) -> f64 {
    let scale = fit_scale(mode, desired);
    let covered = mode.area() as f64 * scale * scale;
    (covered / desired.area().max(1) as f64).min(1.0)
}

fn display_score(mode: DisplaySize, desired: DisplaySize) -> f64 {
    fill_ratio(mode, desired) - SCALE_PENALTY * fit_scale(mode, desired).ln().abs()
}

/// Converts the viewer's reported area into a desired mode. New viewers send
/// their logical (CSS) size and set `logical`; the host then scales by its own
/// display scaling so the remote UI keeps the same apparent size. Older
/// viewers send physical pixels and keep the original behavior.
pub fn desired_for_viewer(
    width: u32,
    height: u32,
    logical: bool,
    host_scale: f32,
) -> DisplaySize {
    if !logical {
        return DisplaySize {
            width: width.max(1),
            height: height.max(1),
        };
    }
    let host_scale = usable_scale(host_scale);
    let convert = |value: u32| ((value as f64 * host_scale).round() as u32).max(1);
    DisplaySize {
        width: convert(width),
        height: convert(height),
    }
}

/// Keeps a bad or missing scale from producing absurd display modes, while
/// still allowing the common Windows scaling steps (100% through 400%).
fn usable_scale(scale: f32) -> f64 {
    if scale.is_finite() && scale > 0.0 {
        f64::from(scale.clamp(0.5, 4.0))
    } else {
        1.0
    }
}

/// Picks the mode that fills `desired` best. `current` is kept unless another
/// mode scores clearly better.
fn best_mode(
    modes: &[DisplaySize],
    desired: DisplaySize,
    current: Option<DisplaySize>,
) -> Option<DisplaySize> {
    let mut best: Option<(DisplaySize, f64)> = None;
    for &mode in modes {
        let score = display_score(mode, desired);
        best = match best {
            None => Some((mode, score)),
            Some((best_mode, best_score)) => {
                let better = score > best_score + 1e-9
                    || ((score - best_score).abs() <= 1e-9 && mode.area() > best_mode.area());
                if better {
                    Some((mode, score))
                } else {
                    Some((best_mode, best_score))
                }
            }
        };
    }

    let (candidate, candidate_score) = best?;
    if let Some(current) = current {
        if let Some(current) = modes.iter().copied().find(|mode| *mode == current) {
            if candidate_score - display_score(current, desired) < SWITCH_MARGIN {
                return Some(current);
            }
        }
    }
    Some(candidate)
}

#[cfg(windows)]
mod windows_impl {
    use std::mem::size_of;
    use std::ptr::{null, null_mut};

    use windows_sys::Win32::Graphics::Gdi::{
        ChangeDisplaySettingsExW, EnumDisplaySettingsExW, DEVMODEW, DISP_CHANGE_SUCCESSFUL,
        ENUM_CURRENT_SETTINGS,
    };

    use super::{best_mode, DisplaySize, MAX_HEIGHT, MAX_WIDTH, MIN_HEIGHT, MIN_WIDTH};

    pub struct DisplayControl {
        device: String,
        original: Option<DEVMODEW>,
        changed: bool,
        closed: bool,
    }

    impl DisplayControl {
        pub fn new(device: &str) -> Self {
            Self {
                device: device.to_string(),
                original: None,
                changed: false,
                closed: false,
            }
        }

        /// Switches the display to the best mode for `desired`. Returns the mode
        /// that is in effect afterwards, which may be the current one.
        pub fn fit(&mut self, desired: DisplaySize) -> Result<DisplaySize, String> {
            if self.closed {
                return Err("The remote session has ended".to_string());
            }
            let modes = self.modes();
            if modes.is_empty() {
                return Err("The host reported no usable display modes".to_string());
            }
            let sizes: Vec<DisplaySize> = modes.iter().map(|(_, size)| *size).collect();
            let current = self.current_mode().map(|mode| DisplaySize {
                width: mode.dmPelsWidth,
                height: mode.dmPelsHeight,
            });
            let chosen = best_mode(&sizes, desired, current)
                .ok_or_else(|| "No display mode fits the viewer".to_string())?;

            if current == Some(chosen) {
                return Ok(chosen);
            }

            let (mode, _) = modes
                .iter()
                .filter(|(_, size)| *size == chosen)
                .max_by_key(|(mode, _)| mode.dmDisplayFrequency)
                .ok_or_else(|| "The selected display mode is no longer available".to_string())?;

            if self.original.is_none() {
                self.original = self.current_mode();
            }
            apply(&self.device, mode)?;
            self.changed = true;
            Ok(chosen)
        }

        /// Marks the controller closed and restores the pre-session mode. A
        /// change that is still queued is refused instead of applying after
        /// the restore.
        pub fn close(&mut self) {
            self.closed = true;
            if let Err(err) = self.restore() {
                eprintln!("display restore warning: {err}");
            }
        }

        fn restore(&mut self) -> Result<(), String> {
            if !self.changed {
                return Ok(());
            }
            let wide = wide(&self.device);
            let original = self.original.take();
            let pointer = match original.as_ref() {
                Some(mode) => mode as *const DEVMODEW,
                None => null(),
            };
            let code =
                unsafe { ChangeDisplaySettingsExW(wide.as_ptr(), pointer, null_mut(), 0, null()) };
            self.changed = false;
            if code == DISP_CHANGE_SUCCESSFUL {
                Ok(())
            } else {
                Err(describe_change(code))
            }
        }

        fn current_mode(&self) -> Option<DEVMODEW> {
            let wide = wide(&self.device);
            let mut mode = empty_mode();
            let ok =
                unsafe { EnumDisplaySettingsExW(wide.as_ptr(), ENUM_CURRENT_SETTINGS, &mut mode, 0) };
            (ok != 0).then_some(mode)
        }

        fn modes(&self) -> Vec<(DEVMODEW, DisplaySize)> {
            let wide = wide(&self.device);
            let mut modes: Vec<(DEVMODEW, DisplaySize)> = Vec::new();
            for index in 0..1024 {
                let mut mode = empty_mode();
                let ok = unsafe { EnumDisplaySettingsExW(wide.as_ptr(), index, &mut mode, 0) };
                if ok == 0 {
                    break;
                }
                // Very low color depths make the desktop look wrong and are not
                // worth offering just because they match the size better.
                if mode.dmBitsPerPel < 24 {
                    continue;
                }
                let size = DisplaySize {
                    width: mode.dmPelsWidth,
                    height: mode.dmPelsHeight,
                };
                if size.width < MIN_WIDTH
                    || size.height < MIN_HEIGHT
                    || size.width > MAX_WIDTH
                    || size.height > MAX_HEIGHT
                {
                    continue;
                }
                match modes.iter_mut().find(|(_, existing)| *existing == size) {
                    Some((existing, _)) if mode.dmDisplayFrequency > existing.dmDisplayFrequency => {
                        *existing = mode;
                    }
                    Some(_) => {}
                    None => modes.push((mode, size)),
                }
            }
            modes
        }
    }

    impl Drop for DisplayControl {
        fn drop(&mut self) {
            self.closed = true;
            if let Err(err) = self.restore() {
                eprintln!("display restore warning: {err}");
            }
        }
    }

    fn empty_mode() -> DEVMODEW {
        DEVMODEW {
            dmSize: size_of::<DEVMODEW>() as u16,
            ..Default::default()
        }
    }

    fn wide(value: &str) -> Vec<u16> {
        value.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn apply(device: &str, mode: &DEVMODEW) -> Result<(), String> {
        let wide = wide(device);
        let code = unsafe { ChangeDisplaySettingsExW(wide.as_ptr(), mode, null_mut(), 0, null()) };
        if code == DISP_CHANGE_SUCCESSFUL {
            Ok(())
        } else {
            Err(describe_change(code))
        }
    }

    fn describe_change(code: i32) -> String {
        let reason = match code {
            -1 => "the graphics driver rejected the mode",
            -2 => "the mode is not supported by the display",
            -3 => "the mode could not be written to the registry",
            -4 => "the request flags were invalid",
            -5 => "a parameter was invalid",
            -6 => "dual-view displays do not support this change",
            1 => "the change needs a restart",
            _ => "an unknown error was returned",
        };
        format!("Could not resize the shared display: {reason} (code {code})")
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use windows_sys::Win32::Graphics::Gdi::{CDS_TEST, DISP_CHANGE_SUCCESSFUL};

        #[test]
        fn enumerates_the_available_modes() {
            let monitor = crate::capture::list_monitors()
                .expect("monitors")
                .into_iter()
                .next()
                .expect("a display");
            let control = DisplayControl::new(&monitor.name);
            let modes = control.modes();
            assert!(
                !modes.is_empty(),
                "no modes reported for {}",
                monitor.name
            );
            assert!(modes
                .iter()
                .any(|(_, size)| size.width >= 1024 && size.height >= 768));
        }

        #[test]
        fn the_chosen_mode_is_accepted_by_the_driver() {
            let monitor = crate::capture::list_monitors()
                .expect("monitors")
                .into_iter()
                .next()
                .expect("a display");
            let control = DisplayControl::new(&monitor.name);
            let modes = control.modes();
            let sizes: Vec<DisplaySize> = modes.iter().map(|(_, size)| *size).collect();
            let current = control.current_mode().map(|mode| DisplaySize {
                width: mode.dmPelsWidth,
                height: mode.dmPelsHeight,
            });
            let chosen = best_mode(&sizes, DisplaySize { width: 1280, height: 720 }, current)
                .expect("a mode");
            let (mode, _) = modes
                .iter()
                .find(|(_, size)| *size == chosen)
                .expect("the chosen mode");
            // CDS_TEST validates the mode without changing the display.
            let code = unsafe {
                ChangeDisplaySettingsExW(
                    wide(&monitor.name).as_ptr(),
                    mode,
                    null_mut(),
                    CDS_TEST,
                    null(),
                )
            };
            assert_eq!(code, DISP_CHANGE_SUCCESSFUL, "mode {chosen:?}");
        }
    }
}

#[cfg(not(windows))]
mod other {
    use super::DisplaySize;

    pub struct DisplayControl;

    impl DisplayControl {
        pub fn new(_device: &str) -> Self {
            Self
        }

        pub fn fit(&mut self, _desired: DisplaySize) -> Result<DisplaySize, String> {
            Err("Resizing the shared display is only supported on Windows hosts".to_string())
        }

        pub fn close(&mut self) {}
    }
}

#[cfg(windows)]
pub use windows_impl::DisplayControl;
#[cfg(not(windows))]
pub use other::DisplayControl;

#[cfg(test)]
mod tests {
    use super::*;

    fn size(width: u32, height: u32) -> DisplaySize {
        DisplaySize { width, height }
    }

    fn modes() -> Vec<DisplaySize> {
        [
            (1024, 768),
            (1280, 720),
            (1366, 768),
            (1600, 900),
            (1920, 1080),
            (2560, 1440),
            (3840, 2160),
        ]
        .into_iter()
        .map(|(width, height)| size(width, height))
        .collect()
    }

    #[test]
    fn picks_the_mode_closest_to_the_available_area() {
        assert_eq!(
            best_mode(&modes(), size(1300, 750), None),
            Some(size(1280, 720))
        );
        assert_eq!(
            best_mode(&modes(), size(3900, 2200), None),
            Some(size(3840, 2160))
        );
        assert_eq!(
            best_mode(&modes(), size(2000, 1200), None),
            Some(size(1920, 1080))
        );
    }

    #[test]
    fn prefers_an_exact_match() {
        assert_eq!(
            best_mode(&modes(), size(1600, 900), None),
            Some(size(1600, 900))
        );
    }

    #[test]
    fn picks_a_four_by_three_mode_for_a_square_window() {
        assert_eq!(
            best_mode(&modes(), size(1024, 900), None),
            Some(size(1024, 768))
        );
    }

    #[test]
    fn keeps_the_current_mode_unless_the_gain_is_clear() {
        let current = size(1280, 720);
        assert_eq!(
            best_mode(&modes(), size(1300, 750), Some(current)),
            Some(current)
        );
        assert_eq!(
            best_mode(&modes(), size(1900, 1080), Some(current)),
            Some(size(1920, 1080))
        );
    }

    #[test]
    fn aspect_mismatch_is_worth_a_resize() {
        let current = size(1024, 768);
        assert_eq!(
            best_mode(&modes(), size(1600, 900), Some(current)),
            Some(size(1600, 900))
        );
    }

    #[test]
    fn fit_ratio_ignores_the_mode_size_for_equal_aspects() {
        let desired = size(1600, 900);
        assert!((fill_ratio(size(1280, 720), desired) - 1.0).abs() < 1e-9);
        assert!((fill_ratio(size(1920, 1080), desired) - 1.0).abs() < 1e-9);
        assert!(fill_ratio(size(1024, 768), desired) < 0.8);
    }

    #[test]
    fn logical_viewer_area_follows_the_host_scale() {
        // A 150% viewer on a 100% host sends its CSS size unchanged.
        assert_eq!(
            desired_for_viewer(1640, 1000, true, 1.0),
            size(1640, 1000)
        );
        // Equal scaling on a 150% host needs the physical mode.
        assert_eq!(
            desired_for_viewer(1640, 1000, true, 1.5),
            size(2460, 1500)
        );
        // Older viewers already send physical pixels; never scale them again.
        assert_eq!(
            desired_for_viewer(2460, 1500, false, 1.5),
            size(2460, 1500)
        );
    }

    #[test]
    fn invalid_host_scales_fall_back_to_one() {
        assert_eq!(
            desired_for_viewer(1920, 1080, true, 0.0),
            size(1920, 1080)
        );
        assert_eq!(
            desired_for_viewer(1920, 1080, true, f32::NAN),
            size(1920, 1080)
        );
        assert_eq!(desired_for_viewer(0, 0, true, 1.0), size(1, 1));
    }

    #[test]
    fn mixed_dpi_viewer_does_not_oversize_the_host_display() {
        // The reported case: a 150% viewer attached to a 100% host used to ask
        // for 2460x1500 and get 2560x1440, shrinking the remote UI.
        let desired = desired_for_viewer(1640, 1000, true, 1.0);
        assert_eq!(best_mode(&modes(), desired, None), Some(size(1600, 900)));
    }
}
