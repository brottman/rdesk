//! Always-on-top connection banner owned by the Windows session agent.
//!
//! The service launches the agent inside the active console session, so it can
//! display this click-through window over the user's desktop even when the
//! rDesk GUI process is not running.

use std::ffi::c_void;
use std::path::Path;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::thread::JoinHandle;

use windows_sys::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreatePen, CreateRoundRectRgn, CreateSolidBrush, DeleteObject,
    DrawTextW, Ellipse, EndPaint, FillRect, GetStockObject, InvalidateRect, RoundRect,
    SelectObject, SetBkMode, SetTextColor, SetWindowRgn, ANTIALIASED_QUALITY, CLIP_DEFAULT_PRECIS,
    DEFAULT_CHARSET, DEFAULT_PITCH, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX,
    DT_SINGLELINE, DT_VCENTER, FF_SWISS, FW_NORMAL, FW_SEMIBOLD, HOLLOW_BRUSH, OUT_DEFAULT_PRECIS,
    PAINTSTRUCT, PS_SOLID, TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
    IsWindowVisible, KillTimer, PostMessageW, PostQuitMessage, RegisterClassExW,
    SetLayeredWindowAttributes, SetTimer, SetWindowPos, ShowWindow, SystemParametersInfoW,
    TranslateMessage, UnregisterClassW, CS_HREDRAW, CS_VREDRAW, HWND_TOPMOST, LWA_ALPHA, MSG,
    SPI_GETWORKAREA, SW_HIDE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW,
    SW_SHOWNOACTIVATE, WM_APP, WM_CLOSE, WM_DESTROY, WM_ERASEBKGND, WM_PAINT, WM_TIMER,
    WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP,
};

const CLASS_NAME: &str = "rDeskConnectionBanner";
const WIDTH: i32 = 360;
const HEIGHT: i32 = 78;
const MARGIN: i32 = 18;
const WM_INDICATOR_SHOW: u32 = WM_APP + 1;
const WM_INDICATOR_REFRESH: u32 = WM_APP + 2;
const WM_INDICATOR_HIDE: u32 = WM_APP + 3;
const TOPMOST_TIMER_ID: usize = 1;
const TOPMOST_INTERVAL_MS: u32 = 1000;

#[derive(Clone, Default)]
struct BannerState {
    peer: Option<String>,
}

static SHARED: OnceLock<Arc<Mutex<BannerState>>> = OnceLock::new();

fn shared_state() -> Arc<Mutex<BannerState>> {
    SHARED
        .get_or_init(|| Arc::new(Mutex::new(BannerState::default())))
        .clone()
}

pub struct Indicator {
    shared: Arc<Mutex<BannerState>>,
    hwnd: Arc<AtomicIsize>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl Indicator {
    pub fn new(log_path: &Path) -> Self {
        let shared = shared_state();
        let hwnd = Arc::new(AtomicIsize::new(0));
        let thread_hwnd = hwnd.clone();
        let thread_log = log_path.to_path_buf();
        let (ready_tx, ready_rx) = mpsc::channel::<isize>();
        let handle = std::thread::Builder::new()
            .name("rdesk-agent-banner".to_string())
            .spawn(move || run_banner_thread(thread_hwnd, ready_tx, thread_log));
        let handle = match handle {
            Ok(handle) => handle,
            Err(err) => {
                crate::log(
                    log_path,
                    format!("could not start host banner thread: {err}"),
                );
                return Self {
                    shared,
                    hwnd,
                    thread: Mutex::new(None),
                };
            }
        };
        match ready_rx.recv() {
            Ok(value) if value != 0 => {
                hwnd.store(value, Ordering::Release);
            }
            _ => {
                crate::log(log_path, "host banner window could not be created");
            }
        }
        Self {
            shared,
            hwnd,
            thread: Mutex::new(Some(handle)),
        }
    }

    pub fn show(&self, peer: Option<String>) {
        if let Ok(mut state) = self.shared.lock() {
            state.peer = peer;
        }
        self.post(WM_INDICATOR_SHOW);
    }

    pub fn set_peer(&self, peer: String) {
        if let Ok(mut state) = self.shared.lock() {
            state.peer = Some(peer);
        }
        self.post(WM_INDICATOR_REFRESH);
    }

    pub fn hide(&self) {
        self.post(WM_INDICATOR_HIDE);
    }

    fn post(&self, message: u32) {
        let hwnd = self.hwnd.load(Ordering::Acquire);
        if hwnd != 0 {
            unsafe {
                let _ = PostMessageW(hwnd as HWND, message, 0, 0);
            }
        }
    }
}

impl Drop for Indicator {
    fn drop(&mut self) {
        let hwnd = self.hwnd.load(Ordering::Acquire);
        if hwnd != 0 {
            unsafe {
                let _ = PostMessageW(hwnd as HWND, WM_CLOSE, 0, 0);
            }
        }
        if let Ok(mut guard) = self.thread.lock() {
            if let Some(handle) = guard.take() {
                let _ = handle.join();
            }
        }
    }
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().collect()
}

fn rgb(red: u8, green: u8, blue: u8) -> COLORREF {
    red as u32 | ((green as u32) << 8) | ((blue as u32) << 16)
}

fn run_banner_thread(
    hwnd_slot: Arc<AtomicIsize>,
    ready_tx: mpsc::Sender<isize>,
    log_path: std::path::PathBuf,
) {
    unsafe {
        let instance = GetModuleHandleW(null());
        let class_name = wide(CLASS_NAME);
        let class = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(banner_wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: instance,
            hIcon: null_mut(),
            hCursor: null_mut(),
            hbrBackground: null_mut(),
            lpszMenuName: null(),
            lpszClassName: class_name.as_ptr(),
            hIconSm: null_mut(),
        };
        if RegisterClassExW(&class) == 0 {
            crate::log(
                &log_path,
                format!(
                    "could not register host banner window: {}",
                    std::io::Error::last_os_error()
                ),
            );
            let _ = ready_tx.send(0);
            return;
        }
        let title = wide("rDesk connection");
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_LAYERED,
            class_name.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            0,
            0,
            WIDTH,
            HEIGHT,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        if hwnd.is_null() {
            crate::log(
                &log_path,
                format!(
                    "could not create host banner window: {}",
                    std::io::Error::last_os_error()
                ),
            );
            let _ = UnregisterClassW(class_name.as_ptr(), instance);
            let _ = ready_tx.send(0);
            return;
        }
        hwnd_slot.store(hwnd as isize, Ordering::Release);

        let region = CreateRoundRectRgn(0, 0, WIDTH + 1, HEIGHT + 1, 28, 28);
        if !region.is_null() && SetWindowRgn(hwnd, region, 1) == 0 {
            let _ = DeleteObject(region as _);
        }
        let _ = SetLayeredWindowAttributes(hwnd, 0, 244, LWA_ALPHA);
        let _ = ready_tx.send(hwnd as isize);

        let mut message: MSG = std::mem::zeroed();
        while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
            let _ = TranslateMessage(&message);
            let _ = DispatchMessageW(&message);
        }
        let _ = UnregisterClassW(class_name.as_ptr(), instance);
    }
}

unsafe extern "system" fn banner_wnd_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            paint_banner(hwnd);
            0
        }
        WM_INDICATOR_SHOW => {
            show_banner(hwnd);
            let _ = SetTimer(hwnd, TOPMOST_TIMER_ID, TOPMOST_INTERVAL_MS, None);
            0
        }
        WM_INDICATOR_REFRESH => {
            InvalidateRect(hwnd, null(), 1);
            0
        }
        WM_INDICATOR_HIDE => {
            let _ = KillTimer(hwnd, TOPMOST_TIMER_ID);
            ShowWindow(hwnd, SW_HIDE);
            0
        }
        WM_TIMER if wparam == TOPMOST_TIMER_ID => {
            if IsWindowVisible(hwnd) != 0 {
                enforce_banner_topmost(hwnd, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
            }
            0
        }
        WM_CLOSE => {
            DestroyWindow(hwnd);
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, message, wparam, lparam),
    }
}

unsafe fn enforce_banner_topmost(
    hwnd: HWND,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    extra_flags: u32,
) {
    let _ = SetWindowPos(
        hwnd,
        HWND_TOPMOST,
        x,
        y,
        width,
        height,
        SWP_NOACTIVATE | SWP_SHOWWINDOW | extra_flags,
    );
}

unsafe fn show_banner(hwnd: HWND) {
    let mut work = RECT {
        left: 0,
        top: 0,
        right: WIDTH,
        bottom: HEIGHT,
    };
    let _ = SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut work as *mut RECT as *mut c_void, 0);
    let x = (work.right - WIDTH - MARGIN).max(work.left);
    let y = (work.bottom - HEIGHT - MARGIN).max(work.top);
    // Show first, then place explicitly as topmost. Some Windows shells leave a
    // newly shown SW_SHOWNOACTIVATE window at the bottom of the normal z-order
    // even when WS_EX_TOPMOST was present at creation.
    let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    enforce_banner_topmost(hwnd, x, y, WIDTH, HEIGHT, 0);
    enforce_banner_topmost(hwnd, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
    let _ = InvalidateRect(hwnd, null(), 1);
}

unsafe fn paint_banner(hwnd: HWND) {
    let mut paint: PAINTSTRUCT = std::mem::zeroed();
    let hdc = BeginPaint(hwnd, &mut paint);
    let full = RECT {
        left: 0,
        top: 0,
        right: WIDTH,
        bottom: HEIGHT,
    };
    let background = CreateSolidBrush(rgb(18, 22, 29));
    let _ = FillRect(hdc, &full, background);
    let _ = DeleteObject(background as _);

    // Card border.
    let border_pen = CreatePen(PS_SOLID, 1, rgb(69, 212, 131));
    let old_pen = SelectObject(hdc, border_pen as _);
    let old_brush = SelectObject(hdc, GetStockObject(HOLLOW_BRUSH));
    let _ = RoundRect(hdc, 1, 1, WIDTH - 1, HEIGHT - 1, 26, 26);
    let _ = SelectObject(hdc, old_pen);
    let _ = SelectObject(hdc, old_brush);
    let _ = DeleteObject(border_pen as _);

    // Logo tile.
    let logo_brush = CreateSolidBrush(rgb(18, 124, 255));
    let logo_pen = CreatePen(PS_SOLID, 1, rgb(18, 124, 255));
    let old_pen = SelectObject(hdc, logo_pen as _);
    let old_brush = SelectObject(hdc, logo_brush as _);
    let _ = RoundRect(hdc, 14, 24, 44, 54, 14, 14);
    let _ = SelectObject(hdc, old_pen);
    let _ = SelectObject(hdc, old_brush);
    let _ = DeleteObject(logo_pen as _);
    let _ = DeleteObject(logo_brush as _);

    // Monitor glyph inside the logo.
    let white_pen = CreatePen(PS_SOLID, 2, rgb(255, 255, 255));
    let old_pen = SelectObject(hdc, white_pen as _);
    let old_brush = SelectObject(hdc, GetStockObject(HOLLOW_BRUSH));
    let _ = RoundRect(hdc, 22, 31, 37, 41, 4, 4);
    let _ = SelectObject(hdc, old_pen);
    let _ = SelectObject(hdc, old_brush);
    let _ = DeleteObject(white_pen as _);
    let white_brush = CreateSolidBrush(rgb(255, 255, 255));
    let stand = RECT {
        left: 27,
        top: 42,
        right: 32,
        bottom: 44,
    };
    let _ = FillRect(hdc, &stand, white_brush);
    let base = RECT {
        left: 24,
        top: 44,
        right: 35,
        bottom: 46,
    };
    let _ = FillRect(hdc, &base, white_brush);
    let _ = DeleteObject(white_brush as _);

    // Green status dot with a dark ring.
    let dot_brush = CreateSolidBrush(rgb(18, 22, 29));
    let old_brush = SelectObject(hdc, dot_brush as _);
    let old_pen = SelectObject(hdc, GetStockObject(HOLLOW_BRUSH));
    let _ = Ellipse(hdc, 34, 44, 46, 56);
    let _ = SelectObject(hdc, old_brush);
    let _ = DeleteObject(dot_brush as _);
    let green_brush = CreateSolidBrush(rgb(69, 212, 131));
    let old_brush = SelectObject(hdc, green_brush as _);
    let _ = Ellipse(hdc, 36, 46, 43, 53);
    let _ = SelectObject(hdc, old_brush);
    let _ = SelectObject(hdc, old_pen);
    let _ = DeleteObject(green_brush as _);

    let state = shared_state()
        .lock()
        .map(|state| state.clone())
        .unwrap_or_default();
    let subtitle = match state.peer.as_deref() {
        Some(peer) => format!("{peer} · Full control"),
        None => "A remote viewer is connected with full control".to_string(),
    };

    let face = wide("Segoe UI");
    let title_font = CreateFontW(
        -15,
        0,
        0,
        0,
        FW_SEMIBOLD as i32,
        0,
        0,
        0,
        DEFAULT_CHARSET as u32,
        OUT_DEFAULT_PRECIS as u32,
        CLIP_DEFAULT_PRECIS as u32,
        ANTIALIASED_QUALITY as u32,
        (DEFAULT_PITCH | FF_SWISS) as u32,
        face.as_ptr(),
    );
    let subtitle_font = CreateFontW(
        -12,
        0,
        0,
        0,
        FW_NORMAL as i32,
        0,
        0,
        0,
        DEFAULT_CHARSET as u32,
        OUT_DEFAULT_PRECIS as u32,
        CLIP_DEFAULT_PRECIS as u32,
        ANTIALIASED_QUALITY as u32,
        (DEFAULT_PITCH | FF_SWISS) as u32,
        face.as_ptr(),
    );
    let _ = SetBkMode(hdc, TRANSPARENT as i32);

    let mut title_text = wide("Remote control active");
    let mut title_rect = RECT {
        left: 55,
        top: 18,
        right: WIDTH - 72,
        bottom: 37,
    };
    let _ = SetTextColor(hdc, rgb(241, 243, 248));
    let old_title_font = SelectObject(hdc, title_font as _);
    let _ = DrawTextW(
        hdc,
        title_text.as_mut_ptr(),
        title_text.len() as i32,
        &mut title_rect,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
    );
    let _ = SelectObject(hdc, old_title_font);

    let mut subtitle_text = wide(&subtitle);
    let mut subtitle_rect = RECT {
        left: 55,
        top: 37,
        right: WIDTH - 14,
        bottom: 57,
    };
    let _ = SetTextColor(hdc, rgb(169, 180, 196));
    let old_subtitle_font = SelectObject(hdc, subtitle_font as _);
    let _ = DrawTextW(
        hdc,
        subtitle_text.as_mut_ptr(),
        subtitle_text.len() as i32,
        &mut subtitle_rect,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
    );
    let _ = SelectObject(hdc, old_subtitle_font);

    // Small rDesk pill in the upper-right corner.
    let pill_brush = CreateSolidBrush(rgb(38, 43, 52));
    let pill_pen = CreatePen(PS_SOLID, 1, rgb(66, 72, 85));
    let old_pen = SelectObject(hdc, pill_pen as _);
    let old_brush = SelectObject(hdc, pill_brush as _);
    let _ = RoundRect(hdc, WIDTH - 56, 12, WIDTH - 14, 28, 16, 16);
    let _ = SelectObject(hdc, old_pen);
    let _ = SelectObject(hdc, old_brush);
    let _ = DeleteObject(pill_pen as _);
    let _ = DeleteObject(pill_brush as _);

    let mut brand_text = wide("rDesk");
    let mut brand_rect = RECT {
        left: WIDTH - 56,
        top: 12,
        right: WIDTH - 14,
        bottom: 28,
    };
    let _ = SetTextColor(hdc, rgb(198, 207, 219));
    let old_brand_font = SelectObject(hdc, subtitle_font as _);
    let _ = DrawTextW(
        hdc,
        brand_text.as_mut_ptr(),
        brand_text.len() as i32,
        &mut brand_rect,
        DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
    );
    let _ = SelectObject(hdc, old_brand_font);

    let _ = DeleteObject(title_font as _);
    let _ = DeleteObject(subtitle_font as _);
    let _ = EndPaint(hwnd, &paint);
}
