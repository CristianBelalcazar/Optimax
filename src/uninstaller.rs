use crate::process_manager::extract_exe_icon;
use std::collections::HashSet;
use std::env;
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::Command;
use std::thread;
use std::time::Duration;
use sysinfo::{ProcessesToUpdate, System};
use winreg::enums::*;
use winreg::RegKey;

const CREATE_NO_WINDOW: u32 = 0x08000000;

#[derive(Clone, Debug)]
pub struct InstalledApp {
    pub name: String,
    pub publisher: String,
    pub version: String,
    pub uninstall_string: String,
    pub quiet_uninstall_string: Option<String>,
    pub install_location: Option<String>,
    pub icon_exe_path: String,
    pub registry_hive: u8,
    pub registry_subkey: String,
    pub icon_rgba: Option<(usize, usize, Vec<u8>)>,
}

fn clean_icon_path(raw: &str) -> String {
    let trimmed = raw.trim().trim_matches('"');
    if let Some(idx) = trimmed.rfind(',') {
        let suffix = &trimmed[idx + 1..];
        if suffix.trim().trim_start_matches('-').chars().all(|c| c.is_ascii_digit()) {
            return trimmed[..idx].trim().trim_matches('"').to_string();
        }
    }
    trimmed.to_string()
}

fn extract_exe_from_cmd(cmd: &str) -> String {
    let s = cmd.trim();
    if let Some(rest) = s.strip_prefix('"') {
        if let Some(end) = rest.find('"') {
            return rest[..end].to_string();
        }
    }
    if let Some(idx) = s.to_lowercase().find(".exe") {
        return s[..idx + 4].trim_matches('"').to_string();
    }
    String::new()
}

/// Separa el ejecutable y los argumentos de una cadena de comando de Windows sin romper comillas
fn split_exe_and_args(cmd: &str) -> (String, String) {
    let s = cmd.trim();
    if let Some(rest) = s.strip_prefix('"') {
        if let Some(end) = rest.find('"') {
            let exe = rest[..end].trim().to_string();
            let args = rest[end + 1..].trim().to_string();
            return (exe, args);
        }
    }
    if let Some(idx) = s.to_lowercase().find(".exe") {
        let exe = s[..idx + 4].trim().trim_matches('"').to_string();
        let args = s[idx + 4..].trim().to_string();
        return (exe, args);
    }
    match s.split_once(' ') {
        Some((exe, args)) => (exe.trim().to_string(), args.trim().to_string()),
        None => (s.to_string(), String::new()),
    }
}

pub fn load_installed_apps() -> Vec<InstalledApp> {
    let mut apps = Vec::new();
    let mut seen = HashSet::new();

    let sources: [(u8, RegKey, &str); 3] = [
        (
            0,
            RegKey::predef(HKEY_LOCAL_MACHINE),
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
        ),
        (
            1,
            RegKey::predef(HKEY_LOCAL_MACHINE),
            r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall",
        ),
        (
            2,
            RegKey::predef(HKEY_CURRENT_USER),
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
        ),
    ];

    for (hive_id, root, path) in sources {
        let Ok(uninstall_key) = root.open_subkey(path) else {
            continue;
        };

        for subkey_name in uninstall_key.enum_keys().flatten() {
            if subkey_name.eq_ignore_ascii_case("Optimax") {
                continue;
            }
            let Ok(subkey) = uninstall_key.open_subkey(&subkey_name) else {
                continue;
            };

            let sys_comp: u32 = subkey.get_value("SystemComponent").unwrap_or(0);
            if sys_comp == 1 {
                continue;
            }

            let Ok(name) = subkey.get_value::<String, _>("DisplayName") else {
                continue;
            };
            let name = name.trim().to_string();
            if name.is_empty() || seen.contains(&name.to_lowercase()) {
                continue;
            }

            let Ok(uninstall_string) = subkey.get_value::<String, _>("UninstallString") else {
                continue;
            };
            if uninstall_string.trim().is_empty() {
                continue;
            }

            let publisher: String = subkey
                .get_value("Publisher")
                .unwrap_or_else(|_| "Editor desconocido".to_string());
            let version: String = subkey
                .get_value("DisplayVersion")
                .unwrap_or_else(|_| "1.0".to_string());
            let quiet_uninstall_string: Option<String> =
                subkey.get_value("QuietUninstallString").ok();
            let install_location: Option<String> = subkey
                .get_value::<String, _>("InstallLocation")
                .ok()
                .map(|s| s.trim().trim_matches('"').to_string())
                .filter(|s| !s.is_empty());

            let display_icon: Option<String> = subkey.get_value("DisplayIcon").ok();
            let icon_path = display_icon
                .as_deref()
                .map(clean_icon_path)
                .filter(|p| !p.is_empty() && Path::new(p).exists())
                .unwrap_or_else(|| extract_exe_from_cmd(&uninstall_string));

            let icon_rgba = extract_exe_icon(&icon_path);

            seen.insert(name.to_lowercase());
            apps.push(InstalledApp {
                name,
                publisher,
                version,
                uninstall_string,
                quiet_uninstall_string,
                install_location,
                icon_exe_path: icon_path,
                registry_hive: hive_id,
                registry_subkey: subkey_name,
                icon_rgba,
            });
        }
    }

    apps.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    apps
}

fn matches_app_process(app: &InstalledApp, proc_name: &str, proc_exe_path: &str) -> bool {
    let p_name_lower = proc_name.to_lowercase();
    let p_path_lower = proc_exe_path.to_lowercase();

    if p_name_lower == "optimax.exe"
        || p_name_lower.contains("unins")
        || p_name_lower == "msiexec.exe"
    {
        return false;
    }

    if let Some(ref loc) = app.install_location {
        let loc_lower = loc.to_lowercase();
        if loc_lower.len() >= 6 && !p_path_lower.is_empty() && p_path_lower.starts_with(&loc_lower) {
            return true;
        }
    }

    if !app.icon_exe_path.is_empty() {
        let icon_lower = app.icon_exe_path.to_lowercase();
        if !icon_lower.contains("unins") && !icon_lower.contains("msiexec") {
            if !p_path_lower.is_empty() && p_path_lower == icon_lower {
                return true;
            }
            if let Some(fname) = Path::new(&icon_lower).file_name().and_then(|s| s.to_str()) {
                if fname.len() >= 5 && p_name_lower == fname {
                    return true;
                }
            }
        }
    }

    let compact_app: String = app
        .name
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect();
    let compact_proc: String = p_name_lower
        .trim_end_matches(".exe")
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect();

    if compact_app.len() >= 5 && compact_proc.len() >= 5 && compact_proc.contains(&compact_app) {
        return true;
    }

    false
}

pub fn is_app_running(app: &InstalledApp) -> bool {
    let mut sys = System::new();
    sys.refresh_processes(ProcessesToUpdate::All, true);
    let my_pid = std::process::id();

    for (pid, proc_info) in sys.processes() {
        if pid.as_u32() <= 4 || pid.as_u32() == my_pid {
            continue;
        }
        let pname = proc_info.name().to_string_lossy().to_string();
        let ppath = proc_info
            .exe()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default();

        if matches_app_process(app, &pname, &ppath) {
            return true;
        }
    }
    false
}

pub fn force_close_app(app: &InstalledApp) {
    let mut sys = System::new();
    sys.refresh_processes(ProcessesToUpdate::All, true);
    let my_pid = std::process::id();

    for (pid, proc_info) in sys.processes() {
        let pid_u32 = pid.as_u32();
        if pid_u32 <= 4 || pid_u32 == my_pid {
            continue;
        }
        let pname = proc_info.name().to_string_lossy().to_string();
        let ppath = proc_info
            .exe()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default();

        if matches_app_process(app, &pname, &ppath) {
            let _ = Command::new("taskkill")
                .args(["/F", "/T", "/PID", &pid_u32.to_string()])
                .creation_flags(CREATE_NO_WINDOW)
                .output();
        }
    }

    for _ in 0..12 {
        if !is_app_running(app) {
            break;
        }
        thread::sleep(Duration::from_millis(200));
    }
}

fn is_safe_to_delete(dir: &Path) -> bool {
    let lower = dir.to_string_lossy().to_lowercase();
    let protected = [
        r"c:\",
        r"c:\windows",
        r"c:\program files",
        r"c:\program files (x86)",
        r"c:\users",
        r"c:\programdata",
    ];
    !protected.iter().any(|&p| lower == p) && dir.components().count() >= 3
}

fn registry_entry_exists(app: &InstalledApp) -> bool {
    let (root, base_path) = match app.registry_hive {
        0 => (
            RegKey::predef(HKEY_LOCAL_MACHINE),
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
        ),
        1 => (
            RegKey::predef(HKEY_LOCAL_MACHINE),
            r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall",
        ),
        _ => (
            RegKey::predef(HKEY_CURRENT_USER),
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
        ),
    };
    root.open_subkey(format!(r"{base_path}\{}", app.registry_subkey))
        .is_ok()
}

fn run_uninstaller_process(
    app: &InstalledApp,
    raw_cmd: &str,
    extra_silent_flags: bool,
) -> Result<bool, String> {
    let (exe, existing_args) = split_exe_and_args(raw_cmd);
    if exe.is_empty() {
        return Err("No se encontró la ruta del desinstalador.".to_string());
    }

    let exe_lower = exe.to_lowercase();
    let args_lower = existing_args.to_lowercase();

    let final_args = if !extra_silent_flags {
        existing_args
    } else if exe_lower.contains("msiexec") {
        let fixed = existing_args.replace("/I", "/X").replace("/i", "/X");
        if !args_lower.contains("/qn") && !args_lower.contains("/quiet") {
            format!("{fixed} /qn /norestart")
        } else {
            fixed
        }
    } else if exe_lower.contains("unins0") {
        if !args_lower.contains("/verysilent") && !args_lower.contains("/silent") {
            format!("{existing_args} /VERYSILENT /SUPPRESSMSGBOXES /NORESTART")
        } else {
            existing_args
        }
    } else if !args_lower.contains("/s")
        && !args_lower.contains("--uninstall")
        && !args_lower.contains("/quiet")
    {
        format!("{existing_args} /S")
    } else {
        existing_args
    };

    let exe_escaped = exe.replace('\'', "''");
    let args_trimmed = final_args.trim();

    let ps_cmd = if args_trimmed.is_empty() {
        format!(
            "$p = Start-Process -FilePath '{exe_escaped}' -PassThru; if ($null -ne $p) {{ $p.Id }} else {{ 0 }}"
        )
    } else {
        let args_escaped = args_trimmed.replace('\'', "''");
        format!(
            "$p = Start-Process -FilePath '{exe_escaped}' -ArgumentList '{args_escaped}' -PassThru; if ($null -ne $p) {{ $p.Id }} else {{ 0 }}"
        )
    };

    let output = Command::new("powershell")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", &ps_cmd])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("Error al ejecutar el desinstalador: {e}"))?;

    let pid_str = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let pid: u32 = pid_str.parse().unwrap_or(0);

    // Vigilar hasta 45 segundos: apenas desaparezca del Registro o cierre el proceso, avanzar al instante
    let mut sys = System::new();
    for _ in 0..112 {
        thread::sleep(Duration::from_millis(400));

        if !registry_entry_exists(app) {
            return Ok(true);
        }

        if pid > 0 {
            sys.refresh_processes(ProcessesToUpdate::All, true);
            if sys.process(sysinfo::Pid::from_u32(pid)).is_none() {
                thread::sleep(Duration::from_millis(500));
                return Ok(!registry_entry_exists(app));
            }
        }
    }

    Ok(!registry_entry_exists(app))
}

pub fn uninstall_app_clean(app: &InstalledApp) -> Result<(), String> {
    let mut uninstalled = false;

    // 1. Intentar primero con QuietUninstallString si existe
    if let Some(ref quiet) = app.quiet_uninstall_string {
        if !quiet.trim().is_empty() {
            if run_uninstaller_process(app, quiet, false)? {
                uninstalled = true;
            }
        }
    }

    // 2. Intentar desinstalación silenciosa estándar
    if !uninstalled {
        if run_uninstaller_process(app, &app.uninstall_string, true)? {
            uninstalled = true;
        }
    }

    // 3. Si sigue en el Registro, abrir el asistente nativo del fabricante
    if !uninstalled && registry_entry_exists(app) {
        if run_uninstaller_process(app, &app.uninstall_string, false)? {
            uninstalled = true;
        }
    }

    if !uninstalled && registry_entry_exists(app) {
        if is_app_running(app) {
            return Err("APP_IN_USE".to_string());
        }
        return Err(
            "No se completó la desinstalación. Si se abrió un asistente externo, complétalo o inténtalo de nuevo."
                .to_string(),
        );
    }

    // 4. Limpiar carpeta de instalación residual
    if let Some(ref loc) = app.install_location {
        let p = Path::new(loc);
        if p.exists() && is_safe_to_delete(p) {
            let _ = fs::remove_dir_all(p);
        }
    }

    // 5. Limpiar carpeta del ejecutable si quedó residual
    if !app.icon_exe_path.is_empty() {
        if let Some(parent) = Path::new(&app.icon_exe_path).parent() {
            let parent_lower = parent.to_string_lossy().to_lowercase();
            if (parent_lower.contains("appdata") || parent_lower.contains("program files"))
                && is_safe_to_delete(parent)
            {
                let _ = fs::remove_dir_all(parent);
            }
        }
    }

    // 6. Limpiar carpetas residuales en AppData y ProgramData
    if app.name.len() >= 4 {
        let mut bases = Vec::new();
        if let Ok(local) = env::var("LOCALAPPDATA") {
            bases.push(local);
        }
        if let Ok(roaming) = env::var("APPDATA") {
            bases.push(roaming);
        }
        bases.push(r"C:\ProgramData".to_string());

        for base in bases {
            let candidate = Path::new(&base).join(&app.name);
            if candidate.exists() && is_safe_to_delete(&candidate) {
                let _ = fs::remove_dir_all(&candidate);
            }
        }
    }

    // 7. Eliminar clave residual del Registro si quedó huérfana
    let (root, base_path) = match app.registry_hive {
        0 => (
            RegKey::predef(HKEY_LOCAL_MACHINE),
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
        ),
        1 => (
            RegKey::predef(HKEY_LOCAL_MACHINE),
            r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall",
        ),
        _ => (
            RegKey::predef(HKEY_CURRENT_USER),
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
        ),
    };
    if let Ok(parent) = root.open_subkey_with_flags(base_path, KEY_WRITE) {
        let _ = parent.delete_subkey_all(&app.registry_subkey);
    }

    Ok(())
}