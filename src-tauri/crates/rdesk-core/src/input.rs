use std::collections::{HashMap, HashSet};
use std::time::Duration;

use crate::capture::Monitor;
use crate::desktop;
use crate::protocol::{ClientMsg, Mods, MouseButton};
use crate::sas;

const KEY_TAB: u16 = 0x09;
const KEY_ENTER: u16 = 0x0D;
const KEY_CONTROL: u16 = 0x11;
const KEY_A: u16 = 0x41;
const KEY_DELETE: u16 = 0x2E;
/// Caps for viewer-supplied text. Sign-in values are much shorter than the
/// generic text limit; oversized commands are rejected instead of injected.
const MAX_TEXT_BYTES: usize = 4096;
const MAX_CREDENTIAL_BYTES: usize = 256;

fn still_on_secure_desktop() -> bool {
    desktop::input_desktop_name() != "Default"
}

/// Opens the current input desktop and makes it this thread's desktop. The
/// handle is closed after assignment; the thread keeps its reference.
fn reattach_input_desktop() -> bool {
    if let Some((_name, handle)) = desktop::open_input_desktop() {
        let attached = desktop::set_thread_desktop(handle);
        if !attached {
            desktop::close_desktop(handle);
        }
        attached
    } else {
        false
    }
}

/// Diagnostic trail for the lock-screen sign-in. Kept small and separate from
/// the session log so a failed attempt can be inspected after the fact.
fn sign_in_note(message: &str) {
    use std::io::Write;

    let path = std::path::Path::new(r"C:\ProgramData\rDesk\logs\signin.log");
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(file, "{} {message}", crate::util::now_ms());
    }
}

// The fields are read by the Windows and Linux injection code. Platforms with no
// input backend only build the enum, never drain it.
#[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
#[derive(Debug, Clone, Copy)]
enum KeyAction {
    Virtual(u16),
    Unicode(u16),
}

pub struct InputState {
    monitor: Monitor,
    pressed_keys: HashMap<String, KeyAction>,
    pressed_buttons: HashSet<MouseButton>,
    /// The input worker is attached to a Winlogon/UAC desktop.
    secure_desktop: bool,
}

impl InputState {
    pub fn new(monitor: Monitor) -> Self {
        Self {
            monitor,
            pressed_keys: HashMap::new(),
            pressed_buttons: HashSet::new(),
            secure_desktop: false,
        }
    }

    /// Updated by the worker whenever the input desktop changes.
    pub fn set_secure_desktop(&mut self, secure: bool) {
        self.secure_desktop = secure;
    }

    /// Replaces the cached monitor geometry after the shared display changes
    /// resolution, so pointer coordinates keep landing on the right pixels.
    pub fn set_monitor(&mut self, monitor: Monitor) {
        self.monitor = monitor;
    }

    pub fn apply(&mut self, msg: &ClientMsg) -> Result<(), String> {
        match msg {
            ClientMsg::Pointer { x, y } => self.move_abs(*x, *y),
            ClientMsg::Button {
                button,
                down,
                x,
                y,
            } => {
                self.move_abs(*x, *y)?;
                self.send_button(*button, *down)
            }
            ClientMsg::Wheel { dx, dy } => self.send_wheel(*dx, *dy),
            ClientMsg::Key {
                code,
                key,
                down,
                mods,
                ..
            } => self.send_key(code, key, *down, *mods),
            ClientMsg::TypeText { text } => {
                if text.len() > MAX_TEXT_BYTES {
                    return Err("The viewer sent too much text to type".to_string());
                }
                self.type_text(text)
            }
            ClientMsg::Login {
                username,
                password,
                submit,
                sas,
                dismiss_lock,
            } => {
                if username.len() > MAX_CREDENTIAL_BYTES || password.len() > MAX_CREDENTIAL_BYTES {
                    return Err("The viewer sent an oversized sign-in".to_string());
                }
                if *sas {
                    // The SAS desktop switch takes a moment; typing too early
                    // would land on the old desktop.
                    sas::send()?;
                    std::thread::sleep(Duration::from_millis(900));
                } else if *dismiss_lock {
                    // Always dismiss the curtain when the viewer asked for a
                    // lock-screen sign-in. The worker's secure-desktop flag can
                    // lag the actual input desktop, and skipping the swipe
                    // leaves the typing on the curtain.
                    let skip_account = !username.is_empty()
                        && account_is_console_user(username)
                        && (!password.is_empty() || *submit);
                    let focus_password = username.is_empty() || skip_account;
                    let other_user = !username.is_empty() && !skip_account;
                    sign_in_note(&format!(
                        "swipe start: focus_password {focus_password}, other_user {other_user}, skip_account {skip_account}"
                    ));
                    self.dismiss_lock_screen(focus_password, other_user)?;
                    let account = if skip_account { "" } else { username };
                    let mut result = self.login(account, password, *submit);
                    let must_retry = result.is_err() || still_on_secure_desktop();
                    if must_retry {
                        // The first attempt can reach the password prompt but
                        // still miss the field while the sign-in UI settles, or
                        // a transient input error can abort the keystrokes.
                        // Retry once after a pause; the second pass sees a
                        // stable form.
                        sign_in_note(&format!(
                            "first attempt needs a retry (result {result:?}, secure {})",
                            still_on_secure_desktop()
                        ));
                        std::thread::sleep(Duration::from_millis(900));
                        if still_on_secure_desktop() {
                            if !reattach_input_desktop() {
                                sign_in_note("could not reattach before the retry");
                            }
                            std::thread::sleep(Duration::from_millis(150));
                            if focus_password {
                                if let Err(err) = self.click_password_field() {
                                    sign_in_note(&format!("retry password click failed: {err}"));
                                }
                                let _ = self.clear_focused_field();
                            } else if other_user {
                                let _ = self.click_other_user();
                            }
                            result = self.login(account, password, *submit);
                            sign_in_note(&format!("retry result: {result:?}"));
                        }
                    }
                    return result;
                }
                self.login(username, password, *submit)
            }
            ClientMsg::SendSas => sas::send(),
            _ => Ok(()),
        }
    }

    /// Types text using Unicode key events, so the host's layout does not
    /// change the characters the viewer sent.
    fn type_text(&mut self, text: &str) -> Result<(), String> {
        send_steps(&text_steps(text))
    }

    /// Fills the Windows sign-in screen. An empty account skips the account
    /// field and Tab, which matches screens that only show a password field.
    fn login(&mut self, username: &str, password: &str, submit: bool) -> Result<(), String> {
        sign_in_note(&format!(
            "typing {} account and {} password characters, submit {submit}",
            username.len(),
            password.len()
        ));
        let result = send_steps_slow(&login_steps(username, password, submit));
        sign_in_note(&format!("typing done: {result:?}"));
        result
    }

    /// The Winlogon lock screen shows a curtain until it is swiped up. Typing
    /// the password into the curtain loses the first characters. Swipe it away,
    /// then focus and clear the password field before the real login steps.
    fn dismiss_lock_screen(
        &mut self,
        focus_password: bool,
        other_user: bool,
    ) -> Result<(), String> {
        sign_in_note("dismissing the lock screen");
        self.swipe_up()?;
        sign_in_note("swipe complete");
        // Dismissing the curtain can change the active input desktop. Reattach
        // this thread before the field click and keystrokes, otherwise
        // SendInput returns "Access is denied" until the worker's next probe.
        if !reattach_input_desktop() {
            sign_in_note("could not reattach to the input desktop after the swipe");
        }
        std::thread::sleep(Duration::from_millis(150));
        if focus_password {
            match self.click_password_field() {
                Ok(()) => {
                    if let Err(err) = self.clear_focused_field() {
                        sign_in_note(&format!("clear password field failed: {err}"));
                    } else {
                        sign_in_note("password field focused and cleared");
                    }
                }
                Err(err) => {
                    // The field is usually focused by the sign-in screen
                    // itself. A failed click must not abort the typing.
                    sign_in_note(&format!("password field click failed: {err}"));
                }
            }
        } else if other_user {
            if let Err(err) = self.click_other_user() {
                sign_in_note(&format!("other-user link click failed: {err}"));
            } else {
                sign_in_note("other-user link clicked");
            }
        }
        Ok(())
    }

    fn swipe_up(&mut self) -> Result<(), String> {
        self.move_abs(0.5, 0.82)?;
        self.send_button(MouseButton::Left, true)?;
        let mut first_error = None;
        for step in 1..=15 {
            let y = 0.82 - 0.62 * step as f32 / 15.0;
            if let Err(err) = self.move_abs(0.5, y) {
                first_error.get_or_insert(err);
                break;
            }
            std::thread::sleep(Duration::from_millis(18));
        }
        if let Err(err) = self.send_button(MouseButton::Left, false) {
            first_error.get_or_insert(err);
        }
        if let Some(err) = first_error {
            return Err(err);
        }
        std::thread::sleep(Duration::from_millis(900));
        Ok(())
    }

    fn click_password_field(&mut self) -> Result<(), String> {
        self.move_abs(0.5, 0.56)?;
        let down = self.send_button(MouseButton::Left, true);
        let up = self.send_button(MouseButton::Left, false);
        down?;
        up?;
        std::thread::sleep(Duration::from_millis(350));
        Ok(())
    }

    /// The sign-in screen's "Other user" link sits at the bottom left. It is
    /// needed when the requested account is not the console user.
    fn click_other_user(&mut self) -> Result<(), String> {
        self.move_abs(0.035, 0.955)?;
        let down = self.send_button(MouseButton::Left, true);
        let up = self.send_button(MouseButton::Left, false);
        down?;
        up?;
        std::thread::sleep(Duration::from_millis(350));
        Ok(())
    }

    fn clear_focused_field(&mut self) -> Result<(), String> {
        send_key_action(KeyAction::Virtual(KEY_CONTROL), false)?;
        let select_all = send_key_action(KeyAction::Virtual(KEY_A), false)
            .and_then(|_| send_key_action(KeyAction::Virtual(KEY_A), true));
        let _ = send_key_action(KeyAction::Virtual(KEY_CONTROL), true);
        select_all?;
        send_key_action(KeyAction::Virtual(KEY_DELETE), false)?;
        send_key_action(KeyAction::Virtual(KEY_DELETE), true)?;
        std::thread::sleep(Duration::from_millis(150));
        Ok(())
    }

    pub fn release_all(&mut self) {
        let keys: Vec<(String, KeyAction)> = self.pressed_keys.drain().collect();
        for (_, action) in keys {
            let _ = send_key_action(action, true);
        }
        let buttons: Vec<MouseButton> = self.pressed_buttons.drain().collect();
        for button in buttons {
            let _ = self.send_button(button, false);
        }
    }

    fn move_abs(&mut self, nx: f32, ny: f32) -> Result<(), String> {
        let nx = nx.clamp(0.0, 1.0) as f64;
        let ny = ny.clamp(0.0, 1.0) as f64;
        #[cfg(windows)]
        {
            use windows_sys::Win32::UI::WindowsAndMessaging::{
                GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
                SM_YVIRTUALSCREEN,
            };
            let (vx, vy, vw, vh) = unsafe {
                (
                    GetSystemMetrics(SM_XVIRTUALSCREEN),
                    GetSystemMetrics(SM_YVIRTUALSCREEN),
                    GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1),
                    GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1),
                )
            };
            let px = self.monitor.x as f64 + nx * (self.monitor.width.saturating_sub(1)) as f64;
            let py = self.monitor.y as f64 + ny * (self.monitor.height.saturating_sub(1)) as f64;
            let ax = (((px - vx as f64) * 65535.0) / (vw - 1).max(1) as f64).round() as i32;
            let ay = (((py - vy as f64) * 65535.0) / (vh - 1).max(1) as f64).round() as i32;
            send_mouse(flags::MOVE | flags::ABSOLUTE | flags::VIRTUALDESK, ax, ay, 0)
        }
        #[cfg(target_os = "linux")]
        {
            crate::input_linux::move_abs(&self.monitor, nx, ny);
            Ok(())
        }
        #[cfg(not(any(windows, target_os = "linux")))]
        {
            let _ = (nx, ny);
            Ok(())
        }
    }

    fn send_button(&mut self, button: MouseButton, down: bool) -> Result<(), String> {
        if down {
            self.pressed_buttons.insert(button);
        } else {
            self.pressed_buttons.remove(&button);
        }
        #[cfg(windows)]
        {
            let flag = match (button, down) {
                (MouseButton::Left, true) => flags::LEFTDOWN,
                (MouseButton::Left, false) => flags::LEFTUP,
                (MouseButton::Right, true) => flags::RIGHTDOWN,
                (MouseButton::Right, false) => flags::RIGHTUP,
                (MouseButton::Middle, true) => flags::MIDDLEDOWN,
                (MouseButton::Middle, false) => flags::MIDDLEUP,
                (MouseButton::Back, true) => flags::XDOWN,
                (MouseButton::Back, false) => flags::XUP,
                (MouseButton::Forward, true) => flags::XDOWN,
                (MouseButton::Forward, false) => flags::XUP,
            };
            let data = match button {
                MouseButton::Back => 1,
                MouseButton::Forward => 2,
                _ => 0,
            };
            send_mouse(flag, 0, 0, data)
        }
        #[cfg(target_os = "linux")]
        {
            crate::input_linux::button(button, down);
            Ok(())
        }
        #[cfg(not(any(windows, target_os = "linux")))]
        {
            let _ = (button, down);
            Ok(())
        }
    }

    fn send_wheel(&mut self, dx: f32, dy: f32) -> Result<(), String> {
        #[cfg(windows)]
        {
            let vertical = (-dy).round() as i32;
            if vertical != 0 {
                send_mouse(flags::WHEEL, 0, 0, vertical as u32)?;
            }
            let horizontal = dx.round() as i32;
            if horizontal != 0 {
                send_mouse(flags::HWHEEL, 0, 0, horizontal as u32)?;
            }
            Ok(())
        }
        #[cfg(target_os = "linux")]
        {
            crate::input_linux::wheel(dx, dy);
            Ok(())
        }
        #[cfg(not(any(windows, target_os = "linux")))]
        {
            let _ = (dx, dy);
            Ok(())
        }
    }

    fn send_key(
        &mut self,
        code: &str,
        key: &str,
        down: bool,
        mods: Mods,
    ) -> Result<(), String> {
        if down {
            let action = choose_key_action(code, key, mods);
            if let Some(action) = action {
                self.pressed_keys.insert(code.to_string(), action);
                send_key_action(action, false)?;
            }
            Ok(())
        } else {
            let action = self
                .pressed_keys
                .remove(code)
                .or_else(|| choose_key_action(code, key, mods));
            if let Some(action) = action {
                send_key_action(action, true)?;
            }
            Ok(())
        }
    }
}

#[cfg(windows)]
mod worker {
    use std::ptr::null_mut;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
    use std::sync::Arc;
    use std::thread::JoinHandle;
    use std::time::{Duration, Instant};

    use crate::capture::list_monitors;
    use crate::desktop;

    use super::{ClientMsg, InputState, Monitor};

    enum InputCommand {
        Apply(ClientMsg),
        ReleaseAll,
        SetMonitor(Monitor),
        Stop,
    }

    /// Dedicated input thread. It attaches to the current input desktop, which
    /// is what lets `SendInput` work on the Winlogon/UAC desktops. Input must
    /// not be injected from a thread that has done other desktop work.
    pub struct InputWorker {
        tx: Sender<InputCommand>,
        thread: Option<JoinHandle<()>>,
        secure: Arc<AtomicBool>,
    }

    impl InputWorker {
        pub fn start(monitor: Monitor) -> Self {
            let (tx, rx) = mpsc::channel();
            let secure = Arc::new(AtomicBool::new(false));
            let secure_thread = secure.clone();
            let thread = std::thread::Builder::new()
                .name("rdesk-input".to_string())
                .spawn(move || worker_loop(monitor, rx, secure_thread))
                .ok();
            Self {
                tx,
                thread,
                secure,
            }
        }

        pub fn secure_desktop(&self) -> bool {
            self.secure.load(Ordering::Relaxed)
        }

        pub fn apply(&self, message: ClientMsg) {
            let _ = self.tx.send(InputCommand::Apply(message));
        }

        pub fn release_all(&self) {
            let _ = self.tx.send(InputCommand::ReleaseAll);
        }

        pub fn set_monitor(&self, monitor: Monitor) {
            let _ = self.tx.send(InputCommand::SetMonitor(monitor));
        }

        pub fn stop(&mut self) {
            let _ = self.tx.send(InputCommand::Stop);
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }

    impl Drop for InputWorker {
        fn drop(&mut self) {
            self.stop();
        }
    }

    fn worker_loop(monitor: Monitor, rx: Receiver<InputCommand>, secure: Arc<AtomicBool>) {
        let mut state = InputState::new(monitor.clone());
        let mut configured = monitor;
        let mut current_name: Option<String> = None;
        let mut current_desktop: desktop::HDESK = null_mut();
        let mut last_probe = Instant::now() - Duration::from_secs(1);

        loop {
            if last_probe.elapsed() >= Duration::from_millis(250) {
                last_probe = Instant::now();
                if let Some((name, handle)) = desktop::open_input_desktop() {
                    if current_name.as_deref() != Some(name.as_str()) {
                        // Do not leave buttons or keys held on the desktop we
                        // are leaving.
                        state.release_all();
                        if desktop::set_thread_desktop(handle) {
                            if !current_desktop.is_null() {
                                desktop::close_desktop(current_desktop);
                            }
                            current_desktop = handle;
                            current_name = Some(name.clone());
                            let is_secure = name != "Default";
                            state.set_secure_desktop(is_secure);
                            secure.store(is_secure, Ordering::Relaxed);
                            configured = select_monitor(configured.index, &configured);
                            state.set_monitor(configured.clone());
                            eprintln!("input desktop: {name}");
                        } else {
                            desktop::close_desktop(handle);
                        }
                    } else {
                        desktop::close_desktop(handle);
                    }
                }
            }

            match rx.recv_timeout(Duration::from_millis(50)) {
                Ok(InputCommand::Apply(message)) => {
                    // A lock-screen sign-in can arrive just after the desktop
                    // changes; use the live desktop name rather than waiting
                    // for the next 250 ms probe.
                    if matches!(&message, ClientMsg::Login { dismiss_lock: true, .. }) {
                        let is_secure = desktop::input_desktop_name() != "Default";
                        state.set_secure_desktop(is_secure);
                        secure.store(is_secure, Ordering::Relaxed);
                    }
                    if let Err(err) = state.apply(&message) {
                        eprintln!("input injection warning: {err}");
                    }
                }
                Ok(InputCommand::ReleaseAll) => state.release_all(),
                Ok(InputCommand::SetMonitor(monitor)) => {
                    configured = monitor;
                    state.set_monitor(configured.clone());
                }
                Ok(InputCommand::Stop) | Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => {}
            }
        }

        state.release_all();
        desktop::close_desktop(current_desktop);
    }

    fn select_monitor(index: usize, fallback: &Monitor) -> Monitor {
        list_monitors()
            .ok()
            .and_then(|monitors| {
                monitors
                    .get(index)
                    .cloned()
                    .or_else(|| monitors.first().cloned())
            })
            .unwrap_or_else(|| fallback.clone())
    }
}

#[cfg(windows)]
pub use worker::InputWorker;

#[cfg(target_os = "linux")]
mod linux_worker {
    use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
    use std::thread::JoinHandle;
    use std::time::Duration;

    use super::{ClientMsg, InputState, Monitor};

    enum InputCommand {
        Apply(ClientMsg),
        ReleaseAll,
        SetMonitor(Monitor),
        Stop,
    }

    /// Input thread for the uinput backend. The virtual devices are created in
    /// this thread because they live in thread-local storage.
    pub struct InputWorker {
        tx: Sender<InputCommand>,
        thread: Option<JoinHandle<()>>,
    }

    impl InputWorker {
        pub fn start(monitor: Monitor) -> Self {
            let (tx, rx) = mpsc::channel();
            let thread = std::thread::Builder::new()
                .name("rdesk-input".to_string())
                .spawn(move || worker_loop(monitor, rx))
                .ok();
            Self { tx, thread }
        }

        pub fn secure_desktop(&self) -> bool {
            false
        }

        pub fn apply(&self, message: ClientMsg) {
            let _ = self.tx.send(InputCommand::Apply(message));
        }

        pub fn release_all(&self) {
            let _ = self.tx.send(InputCommand::ReleaseAll);
        }

        pub fn set_monitor(&self, monitor: Monitor) {
            let _ = self.tx.send(InputCommand::SetMonitor(monitor));
        }

        pub fn stop(&mut self) {
            let _ = self.tx.send(InputCommand::Stop);
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }

    impl Drop for InputWorker {
        fn drop(&mut self) {
            self.stop();
        }
    }

    fn worker_loop(monitor: Monitor, rx: Receiver<InputCommand>) {
        if let Err(err) = crate::input_linux::init() {
            eprintln!("input injection is unavailable: {err}");
        }
        let mut state = InputState::new(monitor);
        loop {
            match rx.recv_timeout(Duration::from_millis(50)) {
                Ok(InputCommand::Apply(message)) => {
                    if let Err(err) = state.apply(&message) {
                        eprintln!("input injection warning: {err}");
                    }
                }
                Ok(InputCommand::ReleaseAll) => state.release_all(),
                Ok(InputCommand::SetMonitor(monitor)) => {
                    state.set_monitor(monitor);
                    crate::input_linux::refresh_bounds();
                }
                Ok(InputCommand::Stop) | Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
        state.release_all();
    }
}

#[cfg(target_os = "linux")]
pub use linux_worker::InputWorker;

#[cfg(not(any(windows, target_os = "linux")))]
pub struct InputWorker;

#[cfg(not(any(windows, target_os = "linux")))]
impl InputWorker {
    pub fn start(_monitor: Monitor) -> Self {
        Self
    }
    pub fn apply(&self, _message: ClientMsg) {}
    pub fn release_all(&self) {}
    pub fn set_monitor(&self, _monitor: Monitor) {}
    pub fn secure_desktop(&self) -> bool {
        false
    }
    pub fn stop(&mut self) {}
}

/// One key press/release pair for text or a virtual key.
fn text_steps(text: &str) -> Vec<KeyAction> {
    text.encode_utf16().map(KeyAction::Unicode).collect()
}

fn login_steps(username: &str, password: &str, submit: bool) -> Vec<KeyAction> {
    let mut steps = Vec::new();
    if !username.is_empty() {
        steps.extend(text_steps(username));
        steps.push(KeyAction::Virtual(KEY_TAB));
    }
    steps.extend(text_steps(password));
    if submit {
        steps.push(KeyAction::Virtual(KEY_ENTER));
    }
    steps
}

/// The lock screen already has the console user selected, so typing that
/// account name into the focused password field corrupts the password. Compare
/// the requested account with the active console user before deciding.
#[cfg(windows)]
fn account_is_console_user(username: &str) -> bool {
    use windows::Win32::System::RemoteDesktop::{
        WTSFreeMemory, WTSGetActiveConsoleSessionId, WTSQuerySessionInformationW, WTSUserName,
    };
    use windows::core::PWSTR;

    let normalize = |name: &str| {
        let name = name.trim();
        let name = name.rsplit('\\').next().unwrap_or(name);
        let name = name.split('@').next().unwrap_or(name);
        name.to_lowercase()
    };
    let wanted = normalize(username);
    if wanted.is_empty() {
        return false;
    }

    unsafe {
        let session = WTSGetActiveConsoleSessionId();
        if session == u32::MAX {
            return false;
        }
        let mut buffer = PWSTR(std::ptr::null_mut());
        let mut bytes = 0u32;
        if WTSQuerySessionInformationW(
            None,
            session,
            WTSUserName,
            &mut buffer,
            &mut bytes,
        )
        .is_err()
            || buffer.0.is_null()
        {
            return false;
        }
        let units = (bytes as usize / 2).saturating_sub(1);
        let current = if units == 0 {
            String::new()
        } else {
            String::from_utf16_lossy(std::slice::from_raw_parts(buffer.0, units))
        };
        WTSFreeMemory(buffer.0 as *mut _);
        normalize(&current) == wanted
    }
}

#[cfg(not(windows))]
fn account_is_console_user(_username: &str) -> bool {
    false
}

fn send_steps(steps: &[KeyAction]) -> Result<(), String> {
    let mut first_error = None;
    for step in steps {
        // Always send the release even if the press failed, so a partial
        // injection cannot leave a key held down.
        if let Err(err) = send_key_action(*step, false) {
            first_error.get_or_insert(err);
        }
        if let Err(err) = send_key_action(*step, true) {
            first_error.get_or_insert(err);
        }
    }
    match first_error {
        Some(err) => Err(err),
        None => Ok(()),
    }
}

/// Like [`send_steps`], but paced for the Windows sign-in screen, which drops
/// characters when a password is injected faster than it repaints.
fn send_steps_slow(steps: &[KeyAction]) -> Result<(), String> {
    let mut first_error = None;
    for step in steps {
        if let Err(err) = send_key_action(*step, false) {
            first_error.get_or_insert(err);
        }
        if let Err(err) = send_key_action(*step, true) {
            first_error.get_or_insert(err);
        }
        std::thread::sleep(Duration::from_millis(3));
    }
    match first_error {
        Some(err) => Err(err),
        None => Ok(()),
    }
}

fn choose_key_action(code: &str, key: &str, mods: Mods) -> Option<KeyAction> {
    if let Some(vk) = vk_for_code(code) {
        // Modifier and control keys always use virtual keys. Printable text without
        // Ctrl/Alt/Meta uses Unicode so the viewer's layout types the expected character.
        if vk_is_modifier(vk) {
            return Some(KeyAction::Virtual(vk));
        }
        if !mods.ctrl && !mods.alt && !mods.meta {
            if let Some(unit) = single_utf16_unit(key) {
                if !key.chars().all(|c| c.is_control()) && key != "\r" && key != "\n" {
                    return Some(KeyAction::Unicode(unit));
                }
            }
        }
        return Some(KeyAction::Virtual(vk));
    }
    single_utf16_unit(key).map(KeyAction::Unicode)
}

fn single_utf16_unit(key: &str) -> Option<u16> {
    let mut chars = key.chars();
    let first = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    let value = first as u32;
    if value <= 0xFFFF {
        Some(value as u16)
    } else {
        None
    }
}

fn vk_is_modifier(vk: u16) -> bool {
    matches!(
        vk,
        0x10 | 0x11 | 0x12 | 0x5B | 0x5C | 0xA0 | 0xA1 | 0xA2 | 0xA3 | 0xA4 | 0xA5
    )
}

fn vk_for_code(code: &str) -> Option<u16> {
    let vk = match code {
        "Escape" => 0x1B,
        "Tab" => 0x09,
        "CapsLock" => 0x14,
        "Space" => 0x20,
        "Backspace" => 0x08,
        "Enter" | "NumpadEnter" => 0x0D,
        "Insert" => 0x2D,
        "Delete" => 0x2E,
        "Home" => 0x24,
        "End" => 0x23,
        "PageUp" => 0x21,
        "PageDown" => 0x22,
        "ArrowLeft" => 0x25,
        "ArrowUp" => 0x26,
        "ArrowRight" => 0x27,
        "ArrowDown" => 0x28,
        "PrintScreen" => 0x2C,
        "ScrollLock" => 0x91,
        "Pause" => 0x13,
        "NumLock" => 0x90,
        "ShiftLeft" => 0xA0,
        "ShiftRight" => 0xA1,
        "ControlLeft" => 0xA2,
        "ControlRight" => 0xA3,
        "AltLeft" => 0xA4,
        "AltRight" => 0xA5,
        "MetaLeft" => 0x5B,
        "MetaRight" => 0x5C,
        "ContextMenu" => 0x5D,
        "Semicolon" => 0xBA,
        "Equal" => 0xBB,
        "Comma" => 0xBC,
        "Minus" => 0xBD,
        "Period" => 0xBE,
        "Slash" => 0xBF,
        "Backquote" => 0xC0,
        "BracketLeft" => 0xDB,
        "Backslash" => 0xDC,
        "BracketRight" => 0xDD,
        "Quote" => 0xDE,
        "IntlBackslash" => 0xE2,
        "Numpad0" => 0x60,
        "Numpad1" => 0x61,
        "Numpad2" => 0x62,
        "Numpad3" => 0x63,
        "Numpad4" => 0x64,
        "Numpad5" => 0x65,
        "Numpad6" => 0x66,
        "Numpad7" => 0x67,
        "Numpad8" => 0x68,
        "Numpad9" => 0x69,
        "NumpadMultiply" => 0x6A,
        "NumpadAdd" => 0x6B,
        "NumpadSubtract" => 0x6D,
        "NumpadDecimal" => 0x6E,
        "NumpadDivide" => 0x6F,
        other => {
            if let Some(letter) = other.strip_prefix("Key").and_then(|s| s.chars().next()) {
                if letter.is_ascii_uppercase() && other.len() == 4 {
                    return Some(letter as u16);
                }
            }
            if let Some(digit) = other.strip_prefix("Digit").and_then(|s| s.chars().next()) {
                if digit.is_ascii_digit() && other.len() == 6 {
                    return Some(0x30 + digit as u16 - '0' as u16);
                }
            }
            if let Some(n) = other.strip_prefix('F').and_then(|s| s.parse::<u16>().ok()) {
                if (1..=24).contains(&n) {
                    return Some(0x70 + n - 1);
                }
            }
            return None;
        }
    };
    Some(vk)
}

#[cfg(windows)]
mod flags {
    pub const MOVE: u32 = windows_sys::Win32::UI::Input::KeyboardAndMouse::MOUSEEVENTF_MOVE;
    pub const ABSOLUTE: u32 =
        windows_sys::Win32::UI::Input::KeyboardAndMouse::MOUSEEVENTF_ABSOLUTE;
    pub const VIRTUALDESK: u32 =
        windows_sys::Win32::UI::Input::KeyboardAndMouse::MOUSEEVENTF_VIRTUALDESK;
    pub const LEFTDOWN: u32 =
        windows_sys::Win32::UI::Input::KeyboardAndMouse::MOUSEEVENTF_LEFTDOWN;
    pub const LEFTUP: u32 = windows_sys::Win32::UI::Input::KeyboardAndMouse::MOUSEEVENTF_LEFTUP;
    pub const RIGHTDOWN: u32 =
        windows_sys::Win32::UI::Input::KeyboardAndMouse::MOUSEEVENTF_RIGHTDOWN;
    pub const RIGHTUP: u32 = windows_sys::Win32::UI::Input::KeyboardAndMouse::MOUSEEVENTF_RIGHTUP;
    pub const MIDDLEDOWN: u32 =
        windows_sys::Win32::UI::Input::KeyboardAndMouse::MOUSEEVENTF_MIDDLEDOWN;
    pub const MIDDLEUP: u32 =
        windows_sys::Win32::UI::Input::KeyboardAndMouse::MOUSEEVENTF_MIDDLEUP;
    pub const XDOWN: u32 = windows_sys::Win32::UI::Input::KeyboardAndMouse::MOUSEEVENTF_XDOWN;
    pub const XUP: u32 = windows_sys::Win32::UI::Input::KeyboardAndMouse::MOUSEEVENTF_XUP;
    pub const WHEEL: u32 = windows_sys::Win32::UI::Input::KeyboardAndMouse::MOUSEEVENTF_WHEEL;
    pub const HWHEEL: u32 = windows_sys::Win32::UI::Input::KeyboardAndMouse::MOUSEEVENTF_HWHEEL;
}

#[cfg(windows)]
fn send_mouse(flags: u32, dx: i32, dy: i32, data: u32) -> Result<(), String> {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_MOUSE, MOUSEINPUT,
    };
    unsafe {
        let mut input: INPUT = std::mem::zeroed();
        input.r#type = INPUT_MOUSE;
        input.Anonymous = INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: data,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        };
        let sent = SendInput(1, &input, std::mem::size_of::<INPUT>() as i32);
        if sent != 1 {
            return Err(format!(
                "SendInput (mouse) failed: {}",
                std::io::Error::last_os_error()
            ));
        }
    }
    Ok(())
}

/// No input backend on this platform, so nothing can call it. Kept so the
/// callers above stay free of platform branches.
#[cfg(not(any(windows, target_os = "linux")))]
#[allow(dead_code)]
fn send_mouse(_flags: u32, _dx: i32, _dy: i32, _data: u32) -> Result<(), String> {
    Ok(())
}

#[cfg(windows)]
fn send_key_action(action: KeyAction, up: bool) -> Result<(), String> {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
        KEYEVENTF_UNICODE,
    };
    unsafe {
        let mut input: INPUT = std::mem::zeroed();
        input.r#type = INPUT_KEYBOARD;
        match action {
            KeyAction::Virtual(vk) => {
                input.Anonymous = INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: vk,
                        wScan: 0,
                        dwFlags: if up { KEYEVENTF_KEYUP } else { 0 },
                        time: 0,
                        dwExtraInfo: 0,
                    },
                };
            }
            KeyAction::Unicode(unit) => {
                input.Anonymous = INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: 0,
                        wScan: unit,
                        dwFlags: KEYEVENTF_UNICODE | if up { KEYEVENTF_KEYUP } else { 0 },
                        time: 0,
                        dwExtraInfo: 0,
                    },
                };
            }
        }
        let sent = SendInput(1, &input, std::mem::size_of::<INPUT>() as i32);
        if sent != 1 {
            return Err(format!(
                "SendInput (keyboard) failed: {}",
                std::io::Error::last_os_error()
            ));
        }
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn send_key_action(action: KeyAction, up: bool) -> Result<(), String> {
    match action {
        KeyAction::Virtual(vk) => crate::input_linux::key_vk(vk, up),
        KeyAction::Unicode(unit) => crate::input_linux::key_unicode(unit, up),
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
fn send_key_action(_action: KeyAction, _up: bool) -> Result<(), String> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_common_codes() {
        assert_eq!(vk_for_code("KeyA"), Some(0x41));
        assert_eq!(vk_for_code("Digit7"), Some(0x37));
        assert_eq!(vk_for_code("F12"), Some(0x7B));
        assert_eq!(vk_for_code("ArrowLeft"), Some(0x25));
        assert_eq!(vk_for_code("Numpad5"), Some(0x65));
        assert_eq!(vk_for_code("UnknownKey"), None);
    }

    #[test]
    fn printable_keys_prefer_unicode_without_modifiers() {
        let action = choose_key_action("KeyA", "a", Mods::default()).unwrap();
        assert!(matches!(action, KeyAction::Unicode(0x61)));
        let action = choose_key_action("KeyA", "a", Mods { ctrl: true, ..Default::default() })
            .unwrap();
        assert!(matches!(action, KeyAction::Virtual(0x41)));
        let action = choose_key_action("ShiftLeft", "Shift", Mods::default()).unwrap();
        assert!(matches!(action, KeyAction::Virtual(0xA0)));
    }

    #[test]
    fn sign_in_types_account_then_tab_then_password_then_enter() {
        let steps = login_steps("alice", "pw", true);
        let units: Vec<u16> = steps
            .iter()
            .map(|step| match step {
                KeyAction::Unicode(unit) => *unit,
                KeyAction::Virtual(vk) => *vk,
            })
            .collect();
        assert_eq!(
            units,
            vec![
                b'a' as u16,
                b'l' as u16,
                b'i' as u16,
                b'c' as u16,
                b'e' as u16,
                KEY_TAB,
                b'p' as u16,
                b'w' as u16,
                KEY_ENTER,
            ]
        );
    }

    #[test]
    fn an_empty_account_skips_the_account_field() {
        let steps = login_steps("", "pw", false);
        assert_eq!(steps.len(), 2);
        assert!(matches!(steps[0], KeyAction::Unicode(u) if u == b'p' as u16));
        assert!(matches!(steps[1], KeyAction::Unicode(u) if u == b'w' as u16));
    }

    #[test]
    fn text_uses_utf16_units() {
        let steps = text_steps("a\u{1F600}");
        assert_eq!(steps.len(), 3);
    }
}
