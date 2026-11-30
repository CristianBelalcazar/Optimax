use std::collections::HashMap;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use sysinfo::{ProcessesToUpdate, System};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, HWND};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, GetObjectW, BITMAP, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::System::ProcessStatus::{EmptyWorkingSet, GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_QUERY_INFORMATION, PROCESS_SET_QUOTA, PROCESS_SUSPEND_RESUME,
};
use windows::Win32::UI::Shell::ExtractIconExW;
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, GetForegroundWindow, GetIconInfo, GetWindowThreadProcessId, HICON, ICONINFO,
};

#[derive(Clone, Debug)]
pub struct ProcessItem {
    pub pid: u32,
    pub name: String,
    pub exe_path: String,
    pub ram_mb: usize,
    pub is_suspended: bool,
    pub icon_rgba: Option<(usize, usize, Vec<u8>)>,
}

const SYSTEM_IGNORE: &[&str] = &[
    "system",
    "registry",
    "secure system",
    "memory compression",
    "idle",
    "smss.exe",
    "csrss.exe",
    "wininit.exe",
    "services.exe",
    "lsass.exe",
    "lsaiso.exe",
    "svchost.exe",
    "winlogon.exe",
    "explorer.exe",
    "dwm.exe",
    "audiodg.exe",
    "fontdrvhost.exe",
    "sihost.exe",
    "taskhostw.exe",
    "spoolsv.exe",
    "wudfhost.exe",
    "vmms.exe",
    "vmcompute.exe",
    "unsecapp.exe",
    "wmiprvse.exe",
    "ctfmon.exe",
    "conhost.exe",
    "runtimebroker.exe",
    "searchhost.exe",
    "startmenuexperiencehost.exe",
    "shellexperiencehost.exe",
    "textinputhost.exe",
    "securityhealthservice.exe",
    "msmpeng.exe",
    "optimax.exe",
];

pub fn extract_exe_icon(path: &str) -> Option<(usize, usize, Vec<u8>)> {
    let clean = path.trim().trim_matches('"');
    if clean.is_empty() {
        return None;
    }
    let wide: Vec<u16> = OsStr::new(clean)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    unsafe {
        let mut large_icon = HICON::default();
        let count = ExtractIconExW(PCWSTR(wide.as_ptr()), 0, Some(&mut large_icon), None, 1);
        if count == 0 || large_icon.is_invalid() {
            return None;
        }

        let result = hicon_to_rgba(large_icon);
        let _ = DestroyIcon(large_icon);
        result
    }
}

unsafe fn hicon_to_rgba(hicon: HICON) -> Option<(usize, usize, Vec<u8>)> {
    let mut icon_info = ICONINFO::default();
    if GetIconInfo(hicon, &mut icon_info).is_err() {
        return None;
    }

    let hbm = if !icon_info.hbmColor.is_invalid() {
        icon_info.hbmColor
    } else {
        icon_info.hbmMask
    };

    let mut bmp = BITMAP::default();
    if GetObjectW(
        hbm,
        std::mem::size_of::<BITMAP>() as i32,
        Some(&mut bmp as *mut _ as *mut _),
    ) == 0
    {
        if !icon_info.hbmColor.is_invalid() {
            let _ = DeleteObject(icon_info.hbmColor);
        }
        if !icon_info.hbmMask.is_invalid() {
            let _ = DeleteObject(icon_info.hbmMask);
        }
        return None;
    }

    let width = bmp.bmWidth as usize;
    let height = bmp.bmHeight as usize;
    if width == 0 || height == 0 {
        if !icon_info.hbmColor.is_invalid() {
            let _ = DeleteObject(icon_info.hbmColor);
        }
        if !icon_info.hbmMask.is_invalid() {
            let _ = DeleteObject(icon_info.hbmMask);
        }
        return None;
    }

    let hdc = CreateCompatibleDC(None);
    let mut bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width as i32,
            biHeight: -(height as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    let mut pixels = vec![0u8; width * height * 4];
    let lines = GetDIBits(
        hdc,
        hbm,
        0,
        height as u32,
        Some(pixels.as_mut_ptr() as *mut _),
        &mut bmi,
        DIB_RGB_COLORS,
    );

    let _ = DeleteDC(hdc);
    if !icon_info.hbmColor.is_invalid() {
        let _ = DeleteObject(icon_info.hbmColor);
    }
    if !icon_info.hbmMask.is_invalid() {
        let _ = DeleteObject(icon_info.hbmMask);
    }

    if lines == 0 {
        return None;
    }

    // Convertir BGRA a RGBA
    for chunk in pixels.chunks_exact_mut(4) {
        chunk.swap(0, 2);
    }

    Some((width, height, pixels))
}

pub fn scan_processes(icon_cache: &mut HashMap<String, Option<(usize, usize, Vec<u8>)>>) -> Vec<ProcessItem> {
    let mut sys = System::new();
    sys.refresh_processes(ProcessesToUpdate::All, true);
    let my_pid = std::process::id();

    let mut grouped: HashMap<String, ProcessItem> = HashMap::new();

    for (pid, proc_info) in sys.processes() {
        let pid_u32 = pid.as_u32();
        if pid_u32 <= 4 || pid_u32 == my_pid {
            continue;
        }

        let raw_name = proc_info.name().to_string_lossy().to_string();
        let lower = raw_name.to_lowercase();
        if SYSTEM_IGNORE.contains(&lower.as_str()) {
            continue;
        }

        let exe_path = proc_info
            .exe()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default();

        // Filtrar servicios internos sin ruta o dentro de System32
        let path_lower = exe_path.to_lowercase();
        if path_lower.is_empty() || path_lower.contains(r"\windows\system32\") || path_lower.contains(r"\windows\servicing\") {
            continue;
        }

        let ram_mb = (proc_info.memory() / (1024 * 1024)) as usize;
        if ram_mb == 0 {
            continue;
        }

        let icon = icon_cache
            .entry(exe_path.clone())
            .or_insert_with(|| extract_exe_icon(&exe_path))
            .clone();

        // Agrupar procesos hijo (ej. pestaÃ±as de navegador o VS Code) bajo la app principal
        grouped
            .entry(lower)
            .and_modify(|existing| {
                existing.ram_mb += ram_mb;
            })
            .or_insert(ProcessItem {
                pid: pid_u32,
                name: raw_name,
                exe_path,
                ram_mb,
                is_suspended: false,
                icon_rgba: icon,
            });
    }

    let mut list: Vec<ProcessItem> = grouped.into_values().collect();
    list.sort_by(|a, b| b.ram_mb.cmp(&a.ram_mb));
    list
}

fn get_foreground_pid() -> u32 {
    unsafe {
        let hwnd: HWND = GetForegroundWindow();
        if hwnd.0.is_null() {
            return 0;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        pid
    }
}

pub fn optimize_heavy_processes(threshold_mb: usize) {
    let mut sys = System::new();
    sys.refresh_processes(ProcessesToUpdate::All, true);
    let my_pid = std::process::id();
    let fg_pid = get_foreground_pid();
    let threshold_bytes = threshold_mb * 1024 * 1024;

    for (pid, proc_info) in sys.processes() {
        let pid_u32 = pid.as_u32();
        if pid_u32 <= 4 || pid_u32 == my_pid || pid_u32 == fg_pid {
            continue;
        }
        let lower = proc_info.name().to_string_lossy().to_lowercase();
        if SYSTEM_IGNORE.contains(&lower.as_str()) {
            continue;
        }

        unsafe {
            if let Ok(handle) = OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_SET_QUOTA, false, pid_u32) {
                let mut counters = PROCESS_MEMORY_COUNTERS::default();
                if GetProcessMemoryInfo(
                    handle,
                    &mut counters,
                    std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
                )
                .is_ok()
                    && counters.WorkingSetSize > threshold_bytes
                {
                    let _ = EmptyWorkingSet(handle);
                }
                let _ = CloseHandle(handle);
            }
        }
    }
}

pub fn toggle_suspend_process(pid: u32, suspend: bool) -> bool {
    type NtSuspendResumeFn = unsafe extern "system" fn(windows::Win32::Foundation::HANDLE) -> i32;

    unsafe {
        let ntdll_name: Vec<u16> = OsStr::new("ntdll.dll")
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let Ok(ntdll) = GetModuleHandleW(PCWSTR(ntdll_name.as_ptr())) else {
            return false;
        };

        let fn_name = if suspend {
            b"NtSuspendProcess\0".as_ptr()
        } else {
            b"NtResumeProcess\0".as_ptr()
        };

        let Some(proc_addr) = GetProcAddress(ntdll, windows::core::PCSTR(fn_name)) else {
            return false;
        };
        let func: NtSuspendResumeFn = std::mem::transmute(proc_addr);

        let Ok(handle) = OpenProcess(PROCESS_SUSPEND_RESUME, false, pid) else {
            return false;
        };
        let status = func(handle);
        let _ = CloseHandle(handle);
        status == 0
    }
}
