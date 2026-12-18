use serde::{Deserialize, Serialize};

use crate::error::CaptureError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientArea {
    pub screen_x: i32,
    pub screen_y: i32,
    pub width: u32,
    pub height: u32,
    pub window_x: i32,
    pub window_y: i32,
    pub window_width: u32,
    pub window_height: u32,
}

impl ClientArea {
    pub fn client_offset(&self) -> (i32, i32) {
        (
            self.screen_x - self.window_x,
            self.screen_y - self.window_y,
        )
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
    use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetClassNameW, GetClientRect, GetCursorPos, GetForegroundWindow,
        GetWindowRect, GetWindowTextW, IsWindowVisible,
    };

    struct SearchState {
        best: Option<(i32, isize)>,
    }

    fn window_title(hwnd: HWND) -> String {
        let mut buffer = [0u16; 512];
        let len = unsafe { GetWindowTextW(hwnd, buffer.as_mut_ptr(), buffer.len() as i32) };
        if len <= 0 {
            return String::new();
        }
        String::from_utf16_lossy(&buffer[..len as usize])
    }

    fn window_class(hwnd: HWND) -> String {
        let mut buffer = [0u16; 256];
        let len = unsafe { GetClassNameW(hwnd, buffer.as_mut_ptr(), buffer.len() as i32) };
        if len <= 0 {
            return String::new();
        }
        String::from_utf16_lossy(&buffer[..len as usize])
    }

    fn score_window(title: &str, class: &str) -> i32 {
        if title.contains("Riot Client") {
            return 0;
        }
        if title.contains("League of Legends") {
            if title.contains("(TM) Client") || class == "RiotWindowClass" {
                return 3;
            }
            if title.contains("Client") {
                return 2;
            }
            return 1;
        }
        0
    }

    unsafe extern "system" fn enum_windows_proc(hwnd: HWND, lparam: LPARAM) -> i32 {
        unsafe {
            if IsWindowVisible(hwnd) == 0 {
                return 1;
            }
            let state = &mut *(lparam as *mut SearchState);
            let title = window_title(hwnd);
            let class = window_class(hwnd);
            let score = score_window(&title, &class);
            if score > 0 && state.best.is_none_or(|(best_score, _)| score > best_score) {
                state.best = Some((score, hwnd as isize));
            }
            1
        }
    }

    pub fn find_lol_window() -> Result<isize, CaptureError> {
        let mut state = SearchState { best: None };
        unsafe {
            EnumWindows(
                Some(enum_windows_proc),
                (&mut state as *mut SearchState) as LPARAM,
            );
        }
        state.best.map(|(_, hwnd)| hwnd).ok_or_else(|| {
            CaptureError::Window(
                "未找到英雄联盟游戏窗口（标题需包含 League of Legends）".to_string(),
            )
        })
    }

    pub fn client_area_from_hwnd(hwnd: isize) -> Result<ClientArea, CaptureError> {
        let hwnd = hwnd as HWND;
        let mut client = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        let mut window_rect = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        let mut origin = POINT { x: 0, y: 0 };
        unsafe {
            if GetClientRect(hwnd, &mut client) == 0 {
                return Err(CaptureError::Window(
                    "GetClientRect 获取客户区失败".to_string(),
                ));
            }
            if GetWindowRect(hwnd, &mut window_rect) == 0 {
                return Err(CaptureError::Window(
                    "GetWindowRect 获取窗口矩形失败".to_string(),
                ));
            }
            if ClientToScreen(hwnd, &mut origin) == 0 {
                return Err(CaptureError::Window(
                    "ClientToScreen 获取客户区屏幕坐标失败".to_string(),
                ));
            }
        }
        let width = (client.right - client.left).max(0) as u32;
        let height = (client.bottom - client.top).max(0) as u32;
        let window_width = (window_rect.right - window_rect.left).max(0) as u32;
        let window_height = (window_rect.bottom - window_rect.top).max(0) as u32;
        if width == 0 || height == 0 {
            return Err(CaptureError::Window(format!(
                "游戏窗口客户区尺寸为空 ({width}x{height})，窗口可能已最小化"
            )));
        }
        Ok(ClientArea {
            screen_x: origin.x,
            screen_y: origin.y,
            width,
            height,
            window_x: window_rect.left,
            window_y: window_rect.top,
            window_width,
            window_height,
        })
    }

    /// 仅当英雄联盟游戏窗口处于前台时返回 true，防止切出游戏后 HUD 挡桌面。
    pub fn is_lol_foreground() -> bool {
        let fg = unsafe { GetForegroundWindow() };
        if fg.is_null() {
            return false;
        }
        let title = window_title(fg);
        let class = window_class(fg);
        score_window(&title, &class) > 0
    }

    /// 只读获取当前鼠标屏幕物理坐标，用于选卡界面消失瞬间无感推断已拿海克斯。
    pub fn cursor_screen_pos() -> Option<(i32, i32)> {
        let mut pt = POINT { x: 0, y: 0 };
        let ok = unsafe { GetCursorPos(&mut pt) };
        if ok == 0 {
            None
        } else {
            Some((pt.x, pt.y))
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    pub fn find_lol_window() -> Result<isize, CaptureError> {
        Err(CaptureError::Window(
            "仅支持 Windows 平台的外部窗口截屏".to_string(),
        ))
    }

    pub fn client_area_from_hwnd(_hwnd: isize) -> Result<ClientArea, CaptureError> {
        Err(CaptureError::Window(
            "仅支持 Windows 平台的外部窗口截屏".to_string(),
        ))
    }

    pub fn is_lol_foreground() -> bool {
        false
    }

    pub fn cursor_screen_pos() -> Option<(i32, i32)> {
        None
    }
}

pub use imp::{client_area_from_hwnd, cursor_screen_pos, find_lol_window, is_lol_foreground};
