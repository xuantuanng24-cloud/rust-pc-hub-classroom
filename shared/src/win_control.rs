use crate::ProcessInfo;
use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{ImageBuffer, Rgb};
use std::ffi::OsStr;
use std::io::Cursor;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::os::windows::process::CommandExt;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::Mutex;
use std::thread;
use std::time::Duration;
use windows_sys::Win32::Foundation::{
    CloseHandle, BOOL, FILETIME, HGLOBAL, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateSolidBrush, DeleteDC,
    DeleteObject, DrawTextW, EndPaint, FillRect, GetDC, GetDIBits, ReleaseDC, SelectObject,
    SetBkMode, SetTextColor, UpdateWindow, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
    DT_CENTER, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, PAINTSTRUCT, SRCCOPY, TRANSPARENT,
};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows_sys::Win32::System::Power::{
    SetThreadExecutionState, ES_CONTINUOUS, ES_SYSTEM_REQUIRED,
};
use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcessId, GetCurrentThreadId, GetSystemTimes, OpenProcess,
    QueryFullProcessImageNameW, TerminateProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_TERMINATE,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
    KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, MOUSEEVENTF_HWHEEL, MOUSEEVENTF_LEFTDOWN,
    MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_RIGHTDOWN,
    MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_WHEEL, MOUSEINPUT,
};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, EnumWindows,
    GetCursorInfo, GetCursorPos, GetForegroundWindow, GetGUIThreadInfo, GetMessageW,
    GetSystemMetrics, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible, LoadCursorW,
    MessageBoxW, PostMessageW, PostThreadMessageW, RegisterClassW, SetCursorPos,
    SetProcessDPIAware, SetWindowsHookExW, ShowWindow, TranslateMessage, UnhookWindowsHookEx,
    CURSORINFO, GUI_CARETBLINKING, GUITHREADINFO, IDC_IBEAM, KBDLLHOOKSTRUCT, LLKHF_INJECTED,
    LLMHF_INJECTED, MB_ICONINFORMATION, MB_OK, MB_SETFOREGROUND, MB_TOPMOST, MSG, MSLLHOOKSTRUCT,
    SM_CXSCREEN, SM_CYSCREEN, SW_SHOW, SW_SHOWNOACTIVATE, WH_KEYBOARD_LL, WH_MOUSE_LL, WM_CLOSE,
    WM_DESTROY, WM_PAINT, WM_QUIT, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP, WS_VISIBLE,
};

const CF_UNICODETEXT: u32 = 13;
const CREATE_NO_WINDOW: u32 = 0x08000000;

static LOCK_HWND: AtomicIsize = AtomicIsize::new(0);
static IS_LOCKED: AtomicBool = AtomicBool::new(false);
static LOCK_TEXT: Mutex<Option<String>> = Mutex::new(None);

static IS_FROZEN: AtomicBool = AtomicBool::new(false);
static FREEZE_HWND: AtomicIsize = AtomicIsize::new(0);
static FREEZE_THREAD_ID: AtomicU32 = AtomicU32::new(0);

#[derive(Debug, Clone)]
pub struct CapturedFrame {
    pub screen_w: u32,
    pub screen_h: u32,
    pub cur_x: i32,
    pub cur_y: i32,
    pub img_w: u32,
    pub img_h: u32,
    pub jpeg_bytes: Vec<u8>,
}

pub fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

pub fn enable_dpi_awareness() {
    unsafe {
        SetProcessDPIAware();
    }
}

pub fn prevent_system_sleep() {
    unsafe {
        SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED);
    }
}

pub fn get_screen_size() -> (u32, u32) {
    unsafe {
        let w = GetSystemMetrics(SM_CXSCREEN).max(800) as u32;
        let h = GetSystemMetrics(SM_CYSCREEN).max(600) as u32;
        (w, h)
    }
}

pub fn get_cursor_pos() -> (i32, i32) {
    unsafe {
        let mut pt = POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        (pt.x, pt.y)
    }
}

/// True when the Windows cursor is currently the I-Beam text selection cursor (hovering/pointing at text input).
pub fn is_ibeam_cursor() -> bool {
    unsafe {
        let mut ci: CURSORINFO = std::mem::zeroed();
        ci.cbSize = std::mem::size_of::<CURSORINFO>() as u32;
        if GetCursorInfo(&mut ci) == 0 || ci.hCursor.is_null() {
            return false;
        }
        let ibeam = LoadCursorW(std::ptr::null_mut(), IDC_IBEAM);
        !ibeam.is_null() && ci.hCursor == ibeam
    }
}

/// True when the foreground Windows thread has an active blinking text caret (input box focused).
pub fn has_active_caret() -> bool {
    unsafe {
        let mut gti: GUITHREADINFO = std::mem::zeroed();
        gti.cbSize = std::mem::size_of::<GUITHREADINFO>() as u32;
        if GetGUIThreadInfo(0, &mut gti) == 0 {
            return false;
        }
        !gti.hwndCaret.is_null() || (gti.flags & GUI_CARETBLINKING) != 0
    }
}

/// True when user clicked/focused a text input box or cursor is I-Beam over an input area.
pub fn is_text_input_focused() -> bool {
    has_active_caret() || is_ibeam_cursor()
}

pub fn get_ram_percent() -> u32 {
    unsafe {
        let mut mem: MEMORYSTATUSEX = std::mem::zeroed();
        mem.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        if GlobalMemoryStatusEx(&mut mem) != 0 {
            return mem.dwMemoryLoad;
        }
    }
    0
}

fn filetime_to_u64(ft: FILETIME) -> u64 {
    ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64)
}

pub struct CpuTracker {
    prev_idle: u64,
    prev_kernel: u64,
    prev_user: u64,
}

impl CpuTracker {
    pub fn new() -> Self {
        let mut t = Self {
            prev_idle: 0,
            prev_kernel: 0,
            prev_user: 0,
        };
        let _ = t.sample();
        t
    }

    pub fn sample(&mut self) -> u32 {
        unsafe {
            let mut idle: FILETIME = std::mem::zeroed();
            let mut kernel: FILETIME = std::mem::zeroed();
            let mut user: FILETIME = std::mem::zeroed();
            if GetSystemTimes(&mut idle, &mut kernel, &mut user) == 0 {
                return 0;
            }
            let i = filetime_to_u64(idle);
            let k = filetime_to_u64(kernel);
            let u = filetime_to_u64(user);

            let di = i.saturating_sub(self.prev_idle);
            let dk = k.saturating_sub(self.prev_kernel);
            let du = u.saturating_sub(self.prev_user);
            self.prev_idle = i;
            self.prev_kernel = k;
            self.prev_user = u;

            let total = dk.saturating_add(du);
            if total == 0 {
                return 0;
            }
            let busy = total.saturating_sub(di);
            ((busy * 100) / total).min(100) as u32
        }
    }
}

impl Default for CpuTracker {
    fn default() -> Self {
        Self::new()
    }
}

pub fn get_active_window_title() -> String {
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_null() {
            return String::new();
        }
        let mut buf = [0u16; 256];
        let len = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
        if len > 0 {
            return String::from_utf16_lossy(&buf[..len as usize]);
        }
    }
    String::new()
}

pub fn capture_screen_jpeg(max_width: u32, quality: u8) -> Option<CapturedFrame> {
    let (sw, sh) = get_screen_size();
    let (cx, cy) = get_cursor_pos();
    let mut rgb_buf: Option<ImageBuffer<Rgb<u8>, Vec<u8>>> = None;

    unsafe {
        let screen_dc = GetDC(std::ptr::null_mut());
        if !screen_dc.is_null() {
            let mem_dc = CreateCompatibleDC(screen_dc);
            let hbm = CreateCompatibleBitmap(screen_dc, sw as i32, sh as i32);
            if !mem_dc.is_null() && !hbm.is_null() {
                let old = SelectObject(mem_dc, hbm as *mut _);
                let ok = BitBlt(
                    mem_dc,
                    0,
                    0,
                    sw as i32,
                    sh as i32,
                    screen_dc,
                    0,
                    0,
                    SRCCOPY,
                );
                if ok != 0 {
                    let mut bmi: BITMAPINFO = std::mem::zeroed();
                    bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
                    bmi.bmiHeader.biWidth = sw as i32;
                    bmi.bmiHeader.biHeight = -(sh as i32);
                    bmi.bmiHeader.biPlanes = 1;
                    bmi.bmiHeader.biBitCount = 32;
                    bmi.bmiHeader.biCompression = BI_RGB;

                    let mut bgra = vec![0u8; (sw as usize) * (sh as usize) * 4];
                    let lines = GetDIBits(
                        mem_dc,
                        hbm,
                        0,
                        sh,
                        bgra.as_mut_ptr() as *mut _,
                        &mut bmi,
                        DIB_RGB_COLORS,
                    );
                    if lines > 0 {
                        let mut rgb = vec![0u8; (sw as usize) * (sh as usize) * 3];
                        for i in 0..((sw as usize) * (sh as usize)) {
                            rgb[i * 3] = bgra[i * 4 + 2];
                            rgb[i * 3 + 1] = bgra[i * 4 + 1];
                            rgb[i * 3 + 2] = bgra[i * 4];
                        }
                        rgb_buf = ImageBuffer::from_raw(sw, sh, rgb);
                    }
                }
                SelectObject(mem_dc, old);
            }
            if !hbm.is_null() {
                DeleteObject(hbm as *mut _);
            }
            if !mem_dc.is_null() {
                DeleteDC(mem_dc);
            }
            ReleaseDC(std::ptr::null_mut(), screen_dc);
        }
    }

    let img = rgb_buf.unwrap_or_else(|| ImageBuffer::from_pixel(480, 270, Rgb([15u8, 23u8, 42u8])));

    let resized = if img.width() > max_width {
        let new_h = ((img.height() as f64) * (max_width as f64) / (img.width() as f64)).round() as u32;
        image::imageops::resize(&img, max_width, new_h.max(1), FilterType::Triangle)
    } else {
        img
    };

    let img_w = resized.width();
    let img_h = resized.height();
    let mut out_jpeg = Cursor::new(Vec::new());
    let mut enc = JpegEncoder::new_with_quality(&mut out_jpeg, quality);
    enc.encode(
        resized.as_raw(),
        img_w,
        img_h,
        image::ExtendedColorType::Rgb8,
    )
    .ok()?;

    Some(CapturedFrame {
        screen_w: sw,
        screen_h: sh,
        cur_x: cx,
        cur_y: cy,
        img_w,
        img_h,
        jpeg_bytes: out_jpeg.into_inner(),
    })
}

/// Pack 16-byte S25F little-endian header + JPEG bytes for mobile binary WebSocket streaming.
pub fn pack_s25f_binary_frame(
    screen_w: u32,
    screen_h: u32,
    cur_x: i32,
    cur_y: i32,
    img_w: u32,
    img_h: u32,
    jpeg_bytes: &[u8],
) -> Vec<u8> {
    let mut out = Vec::with_capacity(16 + jpeg_bytes.len());
    out.extend_from_slice(b"S25F");
    out.extend_from_slice(&(screen_w.min(65535) as u16).to_le_bytes());
    out.extend_from_slice(&(screen_h.min(65535) as u16).to_le_bytes());
    out.extend_from_slice(&(cur_x.clamp(-32767, 32767) as i16).to_le_bytes());
    out.extend_from_slice(&(cur_y.clamp(-32767, 32767) as i16).to_le_bytes());
    out.extend_from_slice(&(img_w.min(65535) as u16).to_le_bytes());
    out.extend_from_slice(&(img_h.min(65535) as u16).to_le_bytes());
    out.extend_from_slice(jpeg_bytes);
    out
}

fn send_inputs(inputs: &[INPUT]) {
    if inputs.is_empty() {
        return;
    }
    unsafe {
        SendInput(
            inputs.len() as u32,
            inputs.as_ptr(),
            std::mem::size_of::<INPUT>() as i32,
        );
    }
}

fn make_mouse_input(flags: u32, data: i32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx: 0,
                dy: 0,
                mouseData: data as u32,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

pub fn handle_mouse_abs(action: &str, nx: f64, ny: f64, button: i32, delta: i32) {
    let (sw, sh) = get_screen_size();
    let px = (nx.clamp(0.0, 1.0) * (sw.saturating_sub(1)) as f64).round() as i32;
    let py = (ny.clamp(0.0, 1.0) * (sh.saturating_sub(1)) as f64).round() as i32;
    unsafe {
        SetCursorPos(px, py);
    }
    match action {
        "move" => {}
        "wheel" => handle_mouse_scroll(delta, 0),
        "hwheel" => handle_mouse_scroll(0, delta),
        _ => {
            let btn_name = match button {
                2 => "right",
                1 => "middle",
                _ => "left",
            };
            handle_mouse_button_here(btn_name, action);
        }
    }
}

pub fn handle_mouse_rel(dx: f64, dy: f64) {
    let (cx, cy) = get_cursor_pos();
    let (sw, sh) = get_screen_size();
    let nx = (cx as f64 + dx).round().clamp(0.0, (sw.saturating_sub(1)) as f64) as i32;
    let ny = (cy as f64 + dy).round().clamp(0.0, (sh.saturating_sub(1)) as f64) as i32;
    unsafe {
        SetCursorPos(nx, ny);
    }
}

pub fn handle_mouse_button_here(button: &str, action: &str) {
    let (down_flag, up_flag) = match button.to_ascii_lowercase().as_str() {
        "right" => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP),
        "middle" => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP),
        _ => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP),
    };

    match action {
        "down" => send_inputs(&[make_mouse_input(down_flag, 0)]),
        "up" => send_inputs(&[make_mouse_input(up_flag, 0)]),
        "double" => {
            send_inputs(&[make_mouse_input(down_flag, 0), make_mouse_input(up_flag, 0)]);
            thread::sleep(Duration::from_millis(40));
            send_inputs(&[make_mouse_input(down_flag, 0), make_mouse_input(up_flag, 0)]);
        }
        _ => send_inputs(&[make_mouse_input(down_flag, 0), make_mouse_input(up_flag, 0)]),
    }
}

pub fn handle_mouse_scroll(dy: i32, dx: i32) {
    let mut inputs = Vec::new();
    if dy != 0 {
        inputs.push(make_mouse_input(MOUSEEVENTF_WHEEL, dy));
    }
    if dx != 0 {
        inputs.push(make_mouse_input(MOUSEEVENTF_HWHEEL, dx));
    }
    send_inputs(&inputs);
}

fn is_extended_vk(vk: u16) -> bool {
    matches!(
        vk,
        0x21..=0x28 | 0x2D | 0x2E | 0x5B | 0x5C | 0x5D
    )
}

fn make_vk_input(vk: u16, key_up: bool) -> INPUT {
    let mut flags = if is_extended_vk(vk) {
        KEYEVENTF_EXTENDEDKEY
    } else {
        0
    };
    if key_up {
        flags |= KEYEVENTF_KEYUP;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn make_unicode_inputs(code_unit: u16, out: &mut Vec<INPUT>) {
    out.push(INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: 0,
                wScan: code_unit,
                dwFlags: KEYEVENTF_UNICODE,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    });
    out.push(INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: 0,
                wScan: code_unit,
                dwFlags: KEYEVENTF_UNICODE | KEYEVENTF_KEYUP,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    });
}

/// Atomically send Backspaces + UTF-16 Unicode text for live Vietnamese Telex/VNI typing.
pub fn send_replace_text(backspaces: u32, text: &str) {
    let mut inputs = Vec::new();
    for _ in 0..backspaces.min(200) {
        inputs.push(make_vk_input(0x08, false));
        inputs.push(make_vk_input(0x08, true));
    }

    let normalized = text.replace("\r\n", "\n");
    for ch in normalized.chars() {
        if ch == '\n' {
            inputs.push(make_vk_input(0x0D, false));
            inputs.push(make_vk_input(0x0D, true));
        } else if ch == '\t' {
            inputs.push(make_vk_input(0x09, false));
            inputs.push(make_vk_input(0x09, true));
        } else {
            let mut buf = [0u16; 2];
            for &mut unit in ch.encode_utf16(&mut buf) {
                make_unicode_inputs(unit, &mut inputs);
            }
        }
    }
    send_inputs(&inputs);
}

fn map_key_name(name: &str) -> Option<u16> {
    let k = name.trim().to_ascii_lowercase();
    let vk = match k.as_str() {
        "backspace" => 0x08,
        "tab" => 0x09,
        "enter" | "return" => 0x0D,
        "shift" => 0x10,
        "ctrl" | "control" => 0x11,
        "alt" => 0x12,
        "pause" => 0x13,
        "capslock" => 0x14,
        "esc" | "escape" => 0x1B,
        "space" => 0x20,
        "pageup" => 0x21,
        "pagedown" => 0x22,
        "end" => 0x23,
        "home" => 0x24,
        "left" => 0x25,
        "up" => 0x26,
        "right" => 0x27,
        "down" => 0x28,
        "printscreen" => 0x2C,
        "insert" => 0x2D,
        "delete" | "del" => 0x2E,
        "win" | "lwin" => 0x5B,
        "apps" => 0x5D,
        "volume_mute" => 0xAD,
        "volume_down" => 0xAE,
        "volume_up" => 0xAF,
        "media_next" => 0xB0,
        "media_prev" => 0xB1,
        "media_play_pause" => 0xB3,
        ";" => 0xBA,
        "=" => 0xBB,
        "," => 0xBC,
        "-" => 0xBD,
        "." => 0xBE,
        "/" => 0xBF,
        "`" => 0xC0,
        "[" => 0xDB,
        "\\" => 0xDC,
        "]" => 0xDD,
        "'" => 0xDE,
        _ => {
            if k.len() == 1 {
                let b = k.as_bytes()[0];
                if b.is_ascii_digit() {
                    b as u16
                } else if b.is_ascii_lowercase() {
                    (b - 32) as u16
                } else {
                    return None;
                }
            } else if let Some(num_str) = k.strip_prefix('f') {
                if let Ok(n) = num_str.parse::<u16>() {
                    if (1..=12).contains(&n) {
                        0x70 + (n - 1)
                    } else {
                        return None;
                    }
                } else {
                    return None;
                }
            } else {
                return None;
            }
        }
    };
    Some(vk)
}

pub fn send_hotkey(keys: &[String]) -> bool {
    let mut vks = Vec::new();
    for k in keys {
        if let Some(vk) = map_key_name(k) {
            vks.push(vk);
        } else {
            return false;
        }
    }
    if vks.is_empty() {
        return false;
    }
    let mut inputs = Vec::with_capacity(vks.len() * 2);
    for &vk in &vks {
        inputs.push(make_vk_input(vk, false));
    }
    for &vk in vks.iter().rev() {
        inputs.push(make_vk_input(vk, true));
    }
    send_inputs(&inputs);
    true
}

pub fn handle_key_vk(vk: u16, ctrl: bool, alt: bool, shift: bool) {
    if vk == 0 || vk > 255 || vk == 16 || vk == 17 || vk == 18 {
        return;
    }
    let mut inputs = Vec::new();
    if ctrl {
        inputs.push(make_vk_input(0x11, false));
    }
    if alt {
        inputs.push(make_vk_input(0x12, false));
    }
    if shift {
        inputs.push(make_vk_input(0x10, false));
    }
    inputs.push(make_vk_input(vk, false));
    inputs.push(make_vk_input(vk, true));
    if shift {
        inputs.push(make_vk_input(0x10, true));
    }
    if alt {
        inputs.push(make_vk_input(0x12, true));
    }
    if ctrl {
        inputs.push(make_vk_input(0x11, true));
    }
    send_inputs(&inputs);
}

pub fn send_shortcut(shortcut: &str) {
    let keys: Vec<String> = match shortcut {
        "alt_f4" => vec!["alt".into(), "f4".into()],
        "win_d" => vec!["win".into(), "d".into()],
        "ctrl_w" => vec!["ctrl".into(), "w".into()],
        "alt_tab" => vec!["alt".into(), "tab".into()],
        _ => return,
    };
    let _ = send_hotkey(&keys);
}

pub fn get_clipboard_text() -> String {
    unsafe {
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            return String::new();
        }
        let mut result = String::new();
        let handle = GetClipboardData(CF_UNICODETEXT);
        if !handle.is_null() {
            let ptr = GlobalLock(handle as HGLOBAL) as *const u16;
            if !ptr.is_null() {
                let mut len = 0usize;
                while len < 512 * 1024 && *ptr.add(len) != 0 {
                    len += 1;
                }
                let slice = std::slice::from_raw_parts(ptr, len);
                result = String::from_utf16_lossy(slice);
                GlobalUnlock(handle as HGLOBAL);
            }
        }
        CloseClipboard();
        result
    }
}

pub fn set_clipboard_text(text: &str) -> bool {
    let wide = to_wide(text);
    let byte_len = wide.len() * std::mem::size_of::<u16>();
    unsafe {
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            return false;
        }
        EmptyClipboard();
        let hmem = GlobalAlloc(GMEM_MOVEABLE, byte_len);
        if hmem.is_null() {
            CloseClipboard();
            return false;
        }
        let ptr = GlobalLock(hmem) as *mut u16;
        if ptr.is_null() {
            CloseClipboard();
            return false;
        }
        std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
        GlobalUnlock(hmem);
        let ok = !SetClipboardData(CF_UNICODETEXT, hmem as _).is_null();
        CloseClipboard();
        ok
    }
}

unsafe extern "system" fn enum_windows_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    if IsWindowVisible(hwnd) == 0 {
        return 1;
    }
    let mut title_buf = [0u16; 256];
    let len = GetWindowTextW(hwnd, title_buf.as_mut_ptr(), title_buf.len() as i32);
    if len <= 0 {
        return 1;
    }
    let title = String::from_utf16_lossy(&title_buf[..len as usize]);
    if title.trim().is_empty() {
        return 1;
    }

    let mut pid: u32 = 0;
    GetWindowThreadProcessId(hwnd, &mut pid);
    if pid == 0 || pid == GetCurrentProcessId() {
        return 1;
    }

    let mut name = format!("PID-{}", pid);
    let mut mem_mb = 0.0;
    let hproc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
    if !hproc.is_null() {
        let mut path_buf = [0u16; 260];
        let mut size = path_buf.len() as u32;
        if QueryFullProcessImageNameW(hproc, 0, path_buf.as_mut_ptr(), &mut size) != 0 && size > 0 {
            let full = String::from_utf16_lossy(&path_buf[..size as usize]);
            if let Some(fname) = full.rsplit('\\').next() {
                name = fname.trim_end_matches(".exe").to_string();
            }
        }
        let mut pmc: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
        pmc.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        if K32GetProcessMemoryInfo(hproc, &mut pmc, pmc.cb) != 0 {
            mem_mb = (pmc.WorkingSetSize as f64) / (1024.0 * 1024.0);
        }
        CloseHandle(hproc);
    }

    let list = &mut *(lparam as *mut Vec<ProcessInfo>);
    if !list.iter().any(|p| p.pid == pid) {
        list.push(ProcessInfo {
            pid,
            name,
            title,
            mem_mb: (mem_mb * 10.0).round() / 10.0,
        });
    }
    1
}

pub fn list_visible_processes() -> Vec<ProcessInfo> {
    let mut list: Vec<ProcessInfo> = Vec::new();
    unsafe {
        EnumWindows(
            Some(enum_windows_proc),
            (&mut list as *mut Vec<ProcessInfo>) as LPARAM,
        );
    }
    list.sort_by(|a, b| {
        b.mem_mb
            .partial_cmp(&a.mem_mb)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    list
}

pub fn kill_process_by_pid(pid: u32) {
    unsafe {
        if pid == 0 || pid == GetCurrentProcessId() {
            return;
        }
        let hproc = OpenProcess(PROCESS_TERMINATE, 0, pid);
        if !hproc.is_null() {
            TerminateProcess(hproc, 1);
            CloseHandle(hproc);
        }
    }
}

pub fn open_url_or_app(target: &str) {
    let trimmed = target.trim();
    if trimmed.is_empty() {
        return;
    }
    let normalized = if !trimmed.contains("://")
        && !trimmed.contains('\\')
        && trimmed.contains('.')
        && !trimmed.contains(' ')
    {
        format!("https://{}", trimmed)
    } else {
        trimmed.to_string()
    };

    let op = to_wide("open");
    let file = to_wide(&normalized);
    unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            op.as_ptr(),
            file.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOW,
        );
    }
}

/// Run a pushed installer/script. MSI without args installs silently with /qn /norestart.
pub fn run_installer(path: &Path, args: &str) -> Result<String, String> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let arg_list: Vec<String> = args.split_whitespace().map(|s| s.to_string()).collect();
    let path_str = path.to_string_lossy().to_string();
    let fname = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("tệp")
        .to_string();

    let spawn_res = match ext.as_str() {
        "msi" => {
            let mut a = vec!["/i".to_string(), path_str.clone()];
            if arg_list.is_empty() {
                a.push("/qn".to_string());
                a.push("/norestart".to_string());
            } else {
                a.extend(arg_list);
            }
            Command::new("msiexec").args(&a).spawn()
        }
        "bat" | "cmd" => Command::new("cmd")
            .arg("/C")
            .arg(&path_str)
            .args(&arg_list)
            .creation_flags(CREATE_NO_WINDOW)
            .spawn(),
        "ps1" => Command::new("powershell")
            .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", &path_str])
            .args(&arg_list)
            .creation_flags(CREATE_NO_WINDOW)
            .spawn(),
        "exe" => Command::new(path).args(&arg_list).spawn(),
        _ => {
            open_url_or_app(&path_str);
            return Ok(format!("Đã mở {}", fname));
        }
    };

    spawn_res
        .map(|_| format!("Đã chạy cài đặt {}", fname))
        .map_err(|e| format!("Không chạy được {}: {}", fname, e))
}

/// Install a package from the Windows Package Manager repository silently.
pub fn install_winget(package_id: &str) -> Result<String, String> {
    let id = package_id.trim();
    if id.is_empty() || id.contains([' ', '&', '|', ';', '"', '<', '>', '^']) {
        return Err("Mã gói Winget không hợp lệ (VD: Google.Chrome).".to_string());
    }
    Command::new("winget")
        .args([
            "install",
            "-e",
            "--id",
            id,
            "--silent",
            "--accept-package-agreements",
            "--accept-source-agreements",
            "--disable-interactivity",
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map(|_| format!("Đang cài {} qua Winget", id))
        .map_err(|e| format!("Không chạy được Winget: {}", e))
}

pub fn execute_power_action(action: &str) -> Result<String, String> {
    match action.trim().to_ascii_lowercase().as_str() {
        "lock_windows" => {
            let _ = Command::new("rundll32.exe")
                .args(["user32.dll,LockWorkStation"])
                .creation_flags(CREATE_NO_WINDOW)
                .spawn();
            Ok("Đã khóa màn hình Windows (Win+L).".to_string())
        }
        "monitor_off" => {
            unsafe {
                PostMessageW(0xFFFFisize as HWND, 0x0112, 0xF170, 2);
            }
            Ok("Đã tắt đèn màn hình vật lý tại bàn.".to_string())
        }
        "monitor_on" => {
            handle_mouse_rel(1.0, 0.0);
            handle_mouse_rel(-1.0, 0.0);
            Ok("Đã đánh thức màn hình máy tính.".to_string())
        }
        "sleep" => {
            let _ = Command::new("rundll32.exe")
                .args(["powrprof.dll,SetSuspendState", "0,1,0"])
                .creation_flags(CREATE_NO_WINDOW)
                .spawn();
            Ok("Đã gửi lệnh đưa máy tính vào chế độ Ngủ (Sleep).".to_string())
        }
        "restart" => {
            let _ = Command::new("shutdown")
                .args(["/r", "/t", "10", "/c", "Khởi động lại từ Rust PC Hub"])
                .creation_flags(CREATE_NO_WINDOW)
                .spawn();
            Ok("Máy tính sẽ khởi động lại sau 10 giây.".to_string())
        }
        "shutdown" => {
            let _ = Command::new("shutdown")
                .args(["/s", "/t", "15", "/c", "Tắt nguồn từ Rust PC Hub"])
                .creation_flags(CREATE_NO_WINDOW)
                .spawn();
            Ok("Máy tính sẽ tắt nguồn sau 15 giây.".to_string())
        }
        "cancel_shutdown" => {
            let _ = Command::new("shutdown")
                .args(["/a"])
                .creation_flags(CREATE_NO_WINDOW)
                .spawn();
            Ok("Đã hủy lệnh tắt/khởi động lại máy tính.".to_string())
        }
        other => Err(format!("Lệnh nguồn không hợp lệ: {}", other)),
    }
}

unsafe extern "system" fn lock_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            let brush = CreateSolidBrush(0x002A170F);
            FillRect(hdc, &ps.rcPaint, brush);
            DeleteObject(brush as *mut _);

            SetBkMode(hdc, TRANSPARENT as i32);
            SetTextColor(hdc, 0x0036BFFA);
            let msg_text = LOCK_TEXT
                .lock()
                .ok()
                .and_then(|g| g.clone())
                .unwrap_or_else(|| "Vui lòng chờ Quản trị viên mở khóa.".to_string());
            let full_txt = format!(
                "MÁY TÍNH ĐANG ĐƯỢC QUẢN TRỊ VIÊN TẠM KHÓA\r\n\r\n{}",
                msg_text
            );
            let wide = to_wide(&full_txt);
            let mut rc: RECT = ps.rcPaint;
            DrawTextW(
                hdc,
                wide.as_ptr(),
                -1,
                &mut rc,
                DT_CENTER | DT_VCENTER | DT_WORDBREAK,
            );
            EndPaint(hwnd, &ps);
            0
        }
        WM_CLOSE => {
            if IS_LOCKED.load(Ordering::SeqCst) {
                return 0;
            }
            DestroyWindow(hwnd);
            0
        }
        WM_DESTROY => {
            LOCK_HWND.store(0, Ordering::SeqCst);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

pub fn is_locked() -> bool {
    IS_LOCKED.load(Ordering::SeqCst)
}

pub fn show_lock_overlay(reason: String) {
    IS_LOCKED.store(true, Ordering::SeqCst);
    if let Ok(mut g) = LOCK_TEXT.lock() {
        *g = Some(if reason.trim().is_empty() {
            "Vui lòng chờ Quản trị viên mở khóa.".to_string()
        } else {
            reason
        });
    }
    if LOCK_HWND.load(Ordering::SeqCst) != 0 {
        return;
    }

    thread::spawn(move || unsafe {
        let hinst = GetModuleHandleW(std::ptr::null());
        let cls_name = to_wide("RustLabLockOverlayClass");
        let wc = WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(lock_wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinst,
            hIcon: std::ptr::null_mut(),
            hCursor: std::ptr::null_mut(),
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: cls_name.as_ptr(),
        };
        RegisterClassW(&wc);

        let (sw, sh) = get_screen_size();
        let title = to_wide("LabControl Lock");
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            cls_name.as_ptr(),
            title.as_ptr(),
            WS_POPUP | WS_VISIBLE,
            0,
            0,
            sw as i32,
            sh as i32,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinst,
            std::ptr::null(),
        );
        if hwnd.is_null() {
            return;
        }
        LOCK_HWND.store(hwnd as isize, Ordering::SeqCst);
        ShowWindow(hwnd, SW_SHOW);
        UpdateWindow(hwnd);

        let mut msg: MSG = std::mem::zeroed();
        while IS_LOCKED.load(Ordering::SeqCst) && GetMessageW(&mut msg, hwnd, 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        if LOCK_HWND.load(Ordering::SeqCst) != 0 {
            DestroyWindow(hwnd);
            LOCK_HWND.store(0, Ordering::SeqCst);
        }
    });
}

pub fn hide_lock_overlay() {
    IS_LOCKED.store(false, Ordering::SeqCst);
    let h = LOCK_HWND.load(Ordering::SeqCst);
    if h != 0 {
        unsafe {
            PostMessageW(h as HWND, WM_CLOSE, 0, 0);
        }
    }
}

pub fn show_alert_box(message: String) {
    thread::spawn(move || {
        let txt = to_wide(&message);
        let cap = to_wide("Thông báo từ Quản trị viên Phòng máy");
        unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                txt.as_ptr(),
                cap.as_ptr(),
                MB_OK | MB_ICONINFORMATION | MB_TOPMOST | MB_SETFOREGROUND,
            );
        }
    });
}

// ---------------- Classroom Freeze Mode (Blocks Physical Input, Keeps Screen Visible) ----------------

unsafe extern "system" fn freeze_kbd_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 && IS_FROZEN.load(Ordering::Relaxed) && lparam != 0 {
        let kb = &*(lparam as *const KBDLLHOOKSTRUCT);
        // Allow remote Admin SendInput (LLKHF_INJECTED), block physical student keyboard
        if (kb.flags & LLKHF_INJECTED) == 0 {
            return 1;
        }
    }
    CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam)
}

unsafe extern "system" fn freeze_mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 && IS_FROZEN.load(Ordering::Relaxed) && lparam != 0 {
        let ms = &*(lparam as *const MSLLHOOKSTRUCT);
        // Allow remote Admin SendInput (LLMHF_INJECTED), block physical student mouse
        if (ms.flags & LLMHF_INJECTED) == 0 {
            return 1;
        }
    }
    CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam)
}

unsafe extern "system" fn freeze_banner_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            let brush = CreateSolidBrush(0x006E4A0C); // icy deep blue BGR
            FillRect(hdc, &ps.rcPaint, brush);
            DeleteObject(brush as *mut _);

            SetBkMode(hdc, TRANSPARENT as i32);
            SetTextColor(hdc, 0x00FFF8E0); // crisp ice-white BGR
            let wide = to_wide("❄ MÁY ĐANG ĐÓNG BĂNG — Vui lòng chú ý nghe giảng");
            let mut rc: RECT = ps.rcPaint;
            DrawTextW(
                hdc,
                wide.as_ptr(),
                -1,
                &mut rc,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );
            EndPaint(hwnd, &ps);
            0
        }
        WM_CLOSE => {
            DestroyWindow(hwnd);
            0
        }
        WM_DESTROY => {
            FREEZE_HWND.store(0, Ordering::SeqCst);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

pub fn is_frozen() -> bool {
    IS_FROZEN.load(Ordering::SeqCst)
}

pub fn freeze_input() {
    IS_FROZEN.store(true, Ordering::SeqCst);
    if FREEZE_THREAD_ID.load(Ordering::SeqCst) != 0 {
        return;
    }

    thread::spawn(|| unsafe {
        let tid = GetCurrentThreadId();
        FREEZE_THREAD_ID.store(tid, Ordering::SeqCst);
        let hinst = GetModuleHandleW(std::ptr::null());

        let kbd_hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(freeze_kbd_proc), hinst, 0);
        let mouse_hook = SetWindowsHookExW(WH_MOUSE_LL, Some(freeze_mouse_proc), hinst, 0);

        let cls_name = to_wide("RustLabFreezeBannerClass");
        let wc = WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(freeze_banner_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinst,
            hIcon: std::ptr::null_mut(),
            hCursor: std::ptr::null_mut(),
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: cls_name.as_ptr(),
        };
        RegisterClassW(&wc);

        let (sw, _sh) = get_screen_size();
        let banner_w = 500i32.min(sw as i32);
        let banner_x = ((sw as i32) - banner_w) / 2;
        let title = to_wide("LabControl Freeze");
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE,
            cls_name.as_ptr(),
            title.as_ptr(),
            WS_POPUP | WS_VISIBLE,
            banner_x,
            6,
            banner_w,
            34,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinst,
            std::ptr::null(),
        );
        if !hwnd.is_null() {
            FREEZE_HWND.store(hwnd as isize, Ordering::SeqCst);
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            UpdateWindow(hwnd);
        }

        let mut msg: MSG = std::mem::zeroed();
        while IS_FROZEN.load(Ordering::SeqCst) && GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        if !kbd_hook.is_null() {
            UnhookWindowsHookEx(kbd_hook);
        }
        if !mouse_hook.is_null() {
            UnhookWindowsHookEx(mouse_hook);
        }
        let h = FREEZE_HWND.swap(0, Ordering::SeqCst);
        if h != 0 {
            DestroyWindow(h as HWND);
        }
        FREEZE_THREAD_ID.store(0, Ordering::SeqCst);
    });
}

pub fn unfreeze_input() {
    IS_FROZEN.store(false, Ordering::SeqCst);
    let h = FREEZE_HWND.load(Ordering::SeqCst);
    if h != 0 {
        unsafe {
            PostMessageW(h as HWND, WM_CLOSE, 0, 0);
        }
    }
    let tid = FREEZE_THREAD_ID.load(Ordering::SeqCst);
    if tid != 0 {
        unsafe {
            PostThreadMessageW(tid, WM_QUIT, 0, 0);
        }
    }
}
