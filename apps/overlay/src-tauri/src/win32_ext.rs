use tauri::WebviewWindow;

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
