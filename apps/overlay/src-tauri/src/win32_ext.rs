use tauri::WebviewWindow;

/// 屏幕/窗口物理像素矩形（用于选人 HUD 贴靠 LCU 客户端外缘计算）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

#[cfg(windows)]
fn window_title(hwnd: windows_sys::Win32::Foundation::HWND) -> String {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowTextW;
    let mut buffer = [0u16; 512];
    let len = unsafe { GetWindowTextW(hwnd, buffer.as_mut_ptr(), buffer.len() as i32) };
    if len <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buffer[..len as usize])
}

#[cfg(windows)]
fn window_class(hwnd: windows_sys::Win32::Foundation::HWND) -> String {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetClassNameW;
    let mut buffer = [0u16; 256];
    let len = unsafe { GetClassNameW(hwnd, buffer.as_mut_ptr(), buffer.len() as i32) };
    if len <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buffer[..len as usize])
}

/// 查找 LeagueClientUx 客户端窗口（标题为 League of Legends，排除游戏内 (TM) Client 与 Riot Client）。
#[cfg(windows)]
pub fn find_lcu_client_window_rect() -> Option<WindowRect> {
    use windows_sys::Win32::Foundation::{HWND, LPARAM, RECT};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowRect, IsWindowVisible,
    };

    struct SearchState {
        best_score: i32,
        best: Option<WindowRect>,
    }

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> i32 {
        unsafe {
            if IsWindowVisible(hwnd) == 0 {
                return 1;
            }
            let state = &mut *(lparam as *mut SearchState);
            let title = window_title(hwnd);
            let class = window_class(hwnd);
            let title_trimmed = title.trim();
            if title_trimmed.is_empty()
                || !title_trimmed.contains("League of Legends")
                || title_trimmed.contains("Riot Client")
                || title_trimmed.contains("(TM) Client")
            {
                return 1;
            }
            let score = if title_trimmed == "League of Legends" && class == "RiotWindowClass" {
                3
            } else if title_trimmed == "League of Legends" {
                2
            } else if class == "RiotWindowClass" {
                1
            } else {
                0
            };
            if score <= state.best_score {
                return 1;
            }
            let mut rect = RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            if GetWindowRect(hwnd, &mut rect) == 0 {
                return 1;
            }
            let width = (rect.right - rect.left).max(0) as u32;
            let height = (rect.bottom - rect.top).max(0) as u32;
            if width == 0 || height == 0 {
                return 1;
            }
            state.best_score = score;
            state.best = Some(WindowRect {
                x: rect.left,
                y: rect.top,
                width,
                height,
            });
            1
        }
    }

    let mut state = SearchState {
        best_score: 0,
        best: None,
    };
    unsafe {
        EnumWindows(
            Some(enum_proc),
            (&mut state as *mut SearchState) as LPARAM,
        );
    }
    state.best
}

#[cfg(not(windows))]
pub fn find_lcu_client_window_rect() -> Option<WindowRect> {
    None
}

/// Windows 单实例命名互斥锁：防重复启动，二次双击时唤醒托盘里的旧主控窗。
#[cfg(windows)]
pub struct SingleInstanceGuard {
    handle: windows_sys::Win32::Foundation::HANDLE,
}

#[cfg(windows)]
impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe {
                windows_sys::Win32::Foundation::CloseHandle(self.handle);
            }
        }
    }
}

#[cfg(windows)]
pub fn acquire_single_instance() -> Option<SingleInstanceGuard> {
    use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
    use windows_sys::Win32::System::Threading::CreateMutexW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        FindWindowW, SetForegroundWindow, ShowWindow, SW_RESTORE, SW_SHOW,
    };

    let name: Vec<u16> = "Local\\HexHelper_SingleInstance_v2\0"
        .encode_utf16()
        .collect();
    let handle = unsafe { CreateMutexW(std::ptr::null(), 1, name.as_ptr()) };
    if handle.is_null() {
        return Some(SingleInstanceGuard { handle });
    }
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(handle);
            let title: Vec<u16> = "HexHelper\0".encode_utf16().collect();
            let existing = FindWindowW(std::ptr::null(), title.as_ptr());
            if !existing.is_null() {
                ShowWindow(existing, SW_SHOW);
                ShowWindow(existing, SW_RESTORE);
                SetForegroundWindow(existing);
            }
        }
        return None;
    }
    Some(SingleInstanceGuard { handle })
}

#[cfg(not(windows))]
pub struct SingleInstanceGuard;

#[cfg(not(windows))]
pub fn acquire_single_instance() -> Option<SingleInstanceGuard> {
    Some(SingleInstanceGuard)
}

/// 将局内 HUD 窗口设为永久鼠标穿透、永不抢焦点且不进任务栏/Alt+Tab。
pub fn configure_hud_window_no_activate(window: &WebviewWindow) {
    let _ = window.set_ignore_cursor_events(true);
    let _ = window.set_always_on_top(true);
    #[cfg(windows)]
    if let Ok(hwnd) = window.hwnd() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetWindowLongPtrW, SetWindowLongPtrW, GWL_EXSTYLE, WS_EX_LAYERED, WS_EX_NOACTIVATE,
            WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
        };
        let raw = hwnd.0;
        unsafe {
            let ex_style = GetWindowLongPtrW(raw, GWL_EXSTYLE);
            let next = ex_style
                | (WS_EX_NOACTIVATE as isize)
                | (WS_EX_TOOLWINDOW as isize)
                | (WS_EX_LAYERED as isize)
                | (WS_EX_TRANSPARENT as isize);
            SetWindowLongPtrW(raw, GWL_EXSTYLE, next);
        }
    }
}

/// 在不抢占前台游戏焦点的前提下显示 HUD 窗口。
pub fn show_hud_no_activate(window: &WebviewWindow) {
    configure_hud_window_no_activate(window);
    #[cfg(windows)]
    if let Ok(hwnd) = window.hwnd() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            SetWindowPos, ShowWindow, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
            SWP_SHOWWINDOW, SW_SHOWNOACTIVATE,
        };
        let raw = hwnd.0;
        unsafe {
            ShowWindow(raw, SW_SHOWNOACTIVATE);
            SetWindowPos(
                raw,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
        return;
    }
    let _ = window.show();
}

/// 隐藏 HUD 窗口：必须与 show_hud_no_activate 一样走原生 ShowWindow，
/// 否则 Tauri/tao 内部记录的可见状态与真实窗口不一致，hide() 会变成空操作。
pub fn hide_hud_window(window: &WebviewWindow) {
    #[cfg(windows)]
    if let Ok(hwnd) = window.hwnd() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_HIDE};
        unsafe {
            ShowWindow(hwnd.0, SW_HIDE);
        }
        return;
    }
    let _ = window.hide();
}

pub fn is_hud_window_visible(window: &WebviewWindow) -> bool {
    #[cfg(windows)]
    if let Ok(hwnd) = window.hwnd() {
        use windows_sys::Win32::UI::WindowsAndMessaging::IsWindowVisible;
        return unsafe { IsWindowVisible(hwnd.0) != 0 };
    }
    window.is_visible().unwrap_or(false)
}

/// 降低当前阻塞线程优先级，避免 OCR 推理抢占前台游戏线程。
#[cfg(windows)]
pub fn lower_current_thread_priority() {
    use windows_sys::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
    };
    unsafe {
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
}

#[cfg(not(windows))]
pub fn lower_current_thread_priority() {}
