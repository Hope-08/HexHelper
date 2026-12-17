use crate::error::CaptureError;

/// 启用 PerMonitorV2 DPI 感知，确保获取与截屏均使用物理像素坐标。
#[cfg(windows)]
pub fn enable_per_monitor_v2() -> Result<(), CaptureError> {
    use windows_sys::Win32::Foundation::{GetLastError, ERROR_ACCESS_DENIED};
    use windows_sys::Win32::UI::HiDpi::{
        SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    };

    unsafe {
        let result = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        if result != 0 {
            return Ok(());
        }
        let error = GetLastError();
        if error == ERROR_ACCESS_DENIED {
            // 进程已设置过 DPI 感知（例如 manifest 或先前调用），视为成功。
            Ok(())
        } else {
            Err(CaptureError::Window(format!(
                "设置 PerMonitorV2 DPI 感知失败 (Win32 error {error})"
            )))
        }
    }
}

#[cfg(not(windows))]
pub fn enable_per_monitor_v2() -> Result<(), CaptureError> {
    Ok(())
}
