
#![windows_subsystem = "windows"]

mod privileges;
mod process_manager;
mod uninstaller;

use eframe::egui;
use std::collections::HashMap;
use std::env;
use std::ffi::OsStr;
use std::fs;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};
use sysinfo::System;
use tray_icon::menu::{Menu, MenuEvent, MenuItem};
use tray_icon::{Icon, TrayIconBuilder};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, MessageBoxW, PeekMessageW, TranslateMessage, MB_ICONERROR,
    MB_ICONINFORMATION, MB_OK, MESSAGEBOX_STYLE, MSG, PM_REMOVE,
};
use winreg::enums::*;
use winreg::RegKey;

const CREATE_NO_WINDOW: u32 = 0x08000000;
const INSTALL_DIR: &str = r"C:\Program Files\Optimax";
const INSTALL_EXE: &str = r"C:\Program Files\Optimax\optimax.exe";
const INSTALL_ICO: &str = r"C:\Program Files\Optimax\optimax.ico";
const TASK_NAME: &str = "OptimaxGuard";
const UNINSTALL_REG_PATH: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Optimax";

fn show_message(title: &str, msg: &str, icon: MESSAGEBOX_STYLE) {
    let title_w: Vec<u16> = OsStr::new(title)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let text_w: Vec<u16> = OsStr::new(msg)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        MessageBoxW(
            None,
            PCWSTR(text_w.as_ptr()),
            PCWSTR(title_w.as_ptr()),
            MB_OK | icon,
        );
    }
}

fn desktop_shortcut_path() -> Option<String> {
    env::var("USERPROFILE")
        .ok()
        .map(|p| format!(r"{p}\Desktop\Optimax.lnk"))
}

fn create_desktop_shortcut() {
    let Some(lnk_path) = desktop_shortcut_path() else {
        return;
    };
    let icon_line = if Path::new(INSTALL_ICO).exists() {
        format!("$s.IconLocation = '{INSTALL_ICO},0';")
    } else {
        format!("$s.IconLocation = '{INSTALL_EXE},0';")
    };
    let ps_script = format!(
        "$ws = New-Object -ComObject WScript.Shell; $s = $ws.CreateShortcut('{lnk_path}'); $s.TargetPath = '{INSTALL_EXE}'; $s.WorkingDirectory = '{INSTALL_DIR}'; {icon_line} $s.Description = 'Optimax - Control de Rendimiento'; $s.Save()"
    );
    let _ = Command::new("powershell")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", &ps_script])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
}

fn register_windows_uninstaller() {
    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    if let Ok((key, _)) = hklm.create_subkey(UNINSTALL_REG_PATH) {
        let _ = key.set_value("DisplayName", &"Optimax");
        let _ = key.set_value("Publisher", &"Cristian Belalcazar");
        let _ = key.set_value("DisplayVersion", &"2.0.0");
        let _ = key.set_value("InstallLocation", &INSTALL_DIR);
        let _ = key.set_value("DisplayIcon", &INSTALL_EXE);
        let _ = key.set_value("UninstallString", &format!("\"{INSTALL_EXE}\" --uninstall"));
        let _ = key.set_value("NoModify", &1u32);
        let _ = key.set_value("NoRepair", &1u32);
    }
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();

    if args.iter().any(|a| a == "--uninstall") {
        handle_uninstall();
        return;
    }

    let current_exe = match env::current_exe() {
        Ok(p) => p,
        Err(e) => {
            show_message("Optimax - Error", &format!("Ruta inválida: {e}"), MB_ICONERROR);
            return;
        }
    };

    if current_exe.to_string_lossy().to_lowercase() != INSTALL_EXE.to_lowercase() {
        handle_install(&current_exe);
        return;
    }

    if args.iter().any(|a| a == "--background") {
        run_background_service();
    } else {
        run_gui_dashboard();
    }
}

fn handle_install(current_exe: &Path) {
    if !privileges::is_elevated() {
        let _ = privileges::relaunch_as_admin(&[]);
        return;
    }

    privileges::enable_debug_privilege();

    let _ = Command::new("taskkill")
        .args([
            "/F",
            "/IM",
            "optimax.exe",
            "/FI",
            &format!("PID ne {}", std::process::id()),
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output();

    if let Err(e) = fs::create_dir_all(INSTALL_DIR) {
        show_message("Optimax - Error", &format!("Error creando carpeta: {e}"), MB_ICONERROR);
        return;
    }

    if let Err(e) = fs::copy(current_exe, INSTALL_EXE) {
        show_message("Optimax - Error", &format!("Error copiando ejecutable: {e}"), MB_ICONERROR);
        return;
    }

    if let Some(parent) = current_exe.parent() {
        let local_ico = parent.join("assets").join("optimax.ico");
        let root_ico = parent
            .parent()
            .and_then(|p| p.parent())
            .map(|p| p.join("assets").join("optimax.ico"));
        if local_ico.exists() {
            let _ = fs::copy(&local_ico, INSTALL_ICO);
        } else if let Some(r) = root_ico {
            if r.exists() {
                let _ = fs::copy(&r, INSTALL_ICO);
            }
        }
    }

    let task_cmd = format!("\"{INSTALL_EXE}\" --background");
    let status = Command::new("schtasks")
        .args([
            "/Create",
            "/TN",
            TASK_NAME,
            "/TR",
            &task_cmd,
            "/SC",
            "ONLOGON",
            "/RL",
            "HIGHEST",
            "/F",
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .status();

    if !matches!(status, Ok(s) if s.success()) {
        show_message(
            "Optimax - Error",
            "No se pudo registrar la tarea de inicio automático.",
            MB_ICONERROR,
        );
        return;
    }

    create_desktop_shortcut();
    register_windows_uninstaller();

    process_manager::optimize_heavy_processes(250);

    let _ = Command::new(INSTALL_EXE)
        .arg("--background")
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();

    let _ = Command::new(INSTALL_EXE)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
}

fn handle_uninstall() {
    if !privileges::is_elevated() {
        let _ = privileges::relaunch_as_admin(&["--uninstall".to_string()]);
        return;
    }

    let _ = Command::new("schtasks")
        .args(["/Delete", "/TN", TASK_NAME, "/F"])
        .creation_flags(CREATE_NO_WINDOW)
        .output();

    if let Some(lnk) = desktop_shortcut_path() {
        let _ = fs::remove_file(lnk);
    }

    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    let _ = hklm.delete_subkey_all(UNINSTALL_REG_PATH);

    let _ = Command::new("taskkill")
        .args([
            "/F",
            "/IM",
            "optimax.exe",
            "/FI",
            &format!("PID ne {}", std::process::id()),
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output();

    let cleanup = format!("timeout /t 2 /nobreak > nul && rmdir /S /Q \"{INSTALL_DIR}\"");
    let _ = Command::new("cmd")
        .args(["/C", &cleanup])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();

    show_message(
        "Optimax",
        "Optimax se desinstaló correctamente del sistema.",
        MB_ICONINFORMATION,
    );
}

fn build_tray_icon() -> Option<Icon> {
    let size = 32usize;
    let mut rgba = vec![0u8; size * size * 4];
    for y in 0..size {
        for x in 0..size {
            let idx = (y * size + x) * 4;
            let dx = (x as f32 - 15.5).abs();
            let dy = (y as f32 - 15.5).abs();
            if dx < 14.0 && dy < 14.0 {
                rgba[idx] = 11;
                rgba[idx + 1] = 19;
                rgba[idx + 2] = 43;
                rgba[idx + 3] = 255;

                if dx > 12.2 || dy > 12.2 {
                    rgba[idx] = 0;
                    rgba[idx + 1] = 229;
                    rgba[idx + 2] = 255;
                }

                let xf = x as f32;
                let yf = y as f32;
                let in_bolt = (yf >= 6.0 && yf <= 16.0 && xf >= 18.0 - yf * 0.5 && xf <= 22.0 - yf * 0.4)
                    || (yf >= 15.0 && yf <= 25.0 && xf >= 23.0 - yf * 0.5 && xf <= 27.0 - yf * 0.4);
                if in_bolt {
                    rgba[idx] = 0;
                    rgba[idx + 1] = 245;
                    rgba[idx + 2] = 212;
                }
            }
        }
    }
    Icon::from_rgba(rgba, size as u32, size as u32).ok()
}

fn run_background_service() {
    let mutex_name: Vec<u16> = OsStr::new("Global\\OptimaxBackgroundMutex")
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    unsafe {
        let Ok(mutex) = CreateMutexW(None, false, PCWSTR(mutex_name.as_ptr())) else {
            return;
        };
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let _ = CloseHandle(mutex);
            return;
        }
    }

    privileges::enable_debug_privilege();

    let auto_enabled = Arc::new(AtomicBool::new(true));
    let threshold_mb = Arc::new(AtomicUsize::new(250));

    let bg_auto = Arc::clone(&auto_enabled);
    let bg_thresh = Arc::clone(&threshold_mb);
    thread::spawn(move || loop {
        if bg_auto.load(Ordering::Relaxed) {
            process_manager::optimize_heavy_processes(bg_thresh.load(Ordering::Relaxed));
        }
        thread::sleep(Duration::from_secs(20));
    });

    let menu = Menu::new();
    let item_open = MenuItem::new("Abrir Optimax", true, None);
    let item_trim = MenuItem::new("Optimizar RAM Ahora", true, None);
    let item_exit = MenuItem::new("Salir", true, None);
    let _ = menu.append(&item_open);
    let _ = menu.append(&item_trim);
    let _ = menu.append(&item_exit);

    let _tray = build_tray_icon().and_then(|icon| {
        TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_tooltip("Optimax - Optimizador activo")
            .with_icon(icon)
            .build()
            .ok()
    });

    let menu_rx = MenuEvent::receiver();

    unsafe {
        let mut msg = MSG::default();
        loop {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

            if let Ok(event) = menu_rx.try_recv() {
                if event.id == item_open.id() {
                    let _ = Command::new(INSTALL_EXE)
                        .creation_flags(CREATE_NO_WINDOW)
                        .spawn();
                } else if event.id == item_trim.id() {
                    process_manager::optimize_heavy_processes(threshold_mb.load(Ordering::Relaxed));
                } else if event.id == item_exit.id() {
                    break;
                }
            }

            thread::sleep(Duration::from_millis(60));
        }
    }
}

/// Estilo visual moderno con botones redondeados, relleno cómodo y bordes pulidos
fn apply_modern_style(ctx: &egui::Context) {
    let mut style = (*ctx.style()).clone();
    style.spacing.button_padding = egui::vec2(14.0, 7.0);
    style.spacing.item_spacing = egui::vec2(10.0, 8.0);
    style.spacing.window_margin = egui::Margin::same(18.0);

    let mut visuals = egui::Visuals::dark();
    visuals.window_fill = egui::Color32::from_rgb(20, 24, 33);
    visuals.panel_fill = egui::Color32::from_rgb(16, 19, 27);
    visuals.extreme_bg_color = egui::Color32::from_rgb(12, 15, 22);
    visuals.faint_bg_color = egui::Color32::from_rgb(24, 29, 40);

    visuals.window_rounding = egui::Rounding::same(12.0);
    visuals.menu_rounding = egui::Rounding::same(10.0);
    visuals.window_stroke = egui::Stroke::new(1.0, egui::Color32::from_rgb(48, 56, 74));

    let btn_round = egui::Rounding::same(8.0);
    visuals.widgets.noninteractive.rounding = btn_round;
    visuals.widgets.inactive.rounding = btn_round;
    visuals.widgets.hovered.rounding = btn_round;
    visuals.widgets.active.rounding = btn_round;
    visuals.widgets.open.rounding = btn_round;

    visuals.widgets.inactive.bg_fill = egui::Color32::from_rgb(31, 37, 50);
    visuals.widgets.inactive.weak_bg_fill = egui::Color32::from_rgb(31, 37, 50);
    visuals.widgets.inactive.bg_stroke =
        egui::Stroke::new(1.0, egui::Color32::from_rgb(52, 61, 80));

    visuals.widgets.hovered.bg_fill = egui::Color32::from_rgb(42, 51, 68);
    visuals.widgets.hovered.weak_bg_fill = egui::Color32::from_rgb(42, 51, 68);
    visuals.widgets.hovered.bg_stroke =
        egui::Stroke::new(1.0, egui::Color32::from_rgb(0, 210, 190));

    visuals.widgets.active.bg_fill = egui::Color32::from_rgb(25, 32, 44);
    visuals.widgets.active.weak_bg_fill = egui::Color32::from_rgb(25, 32, 44);

    visuals.selection.bg_fill = egui::Color32::from_rgb(0, 130, 145);
    visuals.selection.stroke = egui::Stroke::new(1.0, egui::Color32::from_rgb(0, 245, 212));

    style.visuals = visuals;
    ctx.set_style(style);
}

fn pill_button(
    ui: &mut egui::Ui,
    text: &str,
    text_color: egui::Color32,
    fill_color: egui::Color32,
) -> egui::Response {
    let btn = egui::Button::new(
        egui::RichText::new(text)
            .color(text_color)
            .size(13.5)
            .strong(),
    )
    .fill(fill_color)
    .rounding(egui::Rounding::same(8.0))
    .min_size(egui::vec2(104.0, 32.0));
    ui.add(btn)
}

#[derive(PartialEq)]
enum Tab {
    Monitor,
    Uninstaller,
    Settings,
}

enum UninstallWorkerMsg {
    Stage(String, f32),
    Finished(Result<(), String>),
}

struct OptimaxApp {
    tab: Tab,
    sys: System,
    processes: Vec<process_manager::ProcessItem>,
    raw_icon_cache: HashMap<String, Option<(usize, usize, Vec<u8>)>>,
    suspended_pids: HashMap<u32, bool>,
    process_search: String,
    last_refresh: Instant,
    apps: Vec<uninstaller::InstalledApp>,
    textures: HashMap<String, egui::TextureHandle>,
    app_search: String,
    apps_loaded: bool,
    status_banner: String,
    auto_trim: bool,
    threshold_mb: usize,
    confirm_app: Option<uninstaller::InstalledApp>,
    in_use_app: Option<uninstaller::InstalledApp>,
    deleting_app_name: Option<String>,
    delete_stage_text: String,
    delete_progress: f32,
    delete_rx: Option<Receiver<UninstallWorkerMsg>>,
    success_modal_msg: Option<String>,
    error_modal_msg: Option<String>,
}

impl OptimaxApp {
    fn new() -> Self {
        let mut sys = System::new();
        sys.refresh_memory();
        let mut raw_icon_cache = HashMap::new();
        let processes = process_manager::scan_processes(&mut raw_icon_cache);
        Self {
            tab: Tab::Monitor,
            sys,
            processes,
            raw_icon_cache,
            suspended_pids: HashMap::new(),
            process_search: String::new(),
            last_refresh: Instant::now(),
            apps: Vec::new(),
            textures: HashMap::new(),
            app_search: String::new(),
            apps_loaded: false,
            status_banner: "Optimax instalado y optimizando recursos en segundo plano.".to_string(),
            auto_trim: true,
            threshold_mb: 250,
            confirm_app: None,
            in_use_app: None,
            deleting_app_name: None,
            delete_stage_text: String::new(),
            delete_progress: 0.0,
            delete_rx: None,
            success_modal_msg: None,
            error_modal_msg: None,
        }
    }

    fn refresh_processes(&mut self) {
        self.sys.refresh_memory();
        self.processes = process_manager::scan_processes(&mut self.raw_icon_cache);
        self.last_refresh = Instant::now();
    }

    fn start_uninstall_job(&mut self, target: uninstaller::InstalledApp, close_first: bool) {
        self.deleting_app_name = Some(target.name.clone());
        self.delete_stage_text = if close_first {
            format!("Cerrando \"{}\"...", target.name)
        } else {
            format!("Desinstalando \"{}\"...", target.name)
        };
        self.delete_progress = if close_first { 0.15 } else { 0.35 };

        let (tx, rx) = mpsc::channel();
        self.delete_rx = Some(rx);

        thread::spawn(move || {
            if close_first {
                let _ = tx.send(UninstallWorkerMsg::Stage(
                    format!("Cerrando \"{}\"...", target.name),
                    0.25,
                ));
                uninstaller::force_close_app(&target);
            }

            let _ = tx.send(UninstallWorkerMsg::Stage(
                format!("Desinstalando \"{}\" y limpiando residuos...", target.name),
                0.65,
            ));

            let res = uninstaller::uninstall_app_clean(&target);
            let _ = tx.send(UninstallWorkerMsg::Finished(res));
        });
    }
}

impl eframe::App for OptimaxApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if let Some(ref rx) = self.delete_rx {
            let mut disconnected = false;
            loop {
                match rx.try_recv() {
                    Ok(UninstallWorkerMsg::Stage(text, prog)) => {
                        self.delete_stage_text = text;
                        self.delete_progress = prog;
                    }
                    Ok(UninstallWorkerMsg::Finished(result)) => {
                        let finished_name = self.deleting_app_name.take().unwrap_or_default();
                        self.delete_rx = None;
                        self.delete_progress = 1.0;
                        match result {
                            Ok(()) => {
                                self.apps.retain(|a| a.name != finished_name);
                                self.textures.remove(&format!("app_{finished_name}"));
                                self.apps = uninstaller::load_installed_apps();
                                self.refresh_processes();
                                self.status_banner =
                                    format!("{finished_name}: Eliminado exitosamente.");
                                self.success_modal_msg = Some("Eliminado exitosamente".to_string());
                            }
                            Err(e) => {
                                if e == "APP_IN_USE" {
                                    if let Some(app_obj) = self
                                        .apps
                                        .iter()
                                        .find(|a| a.name == finished_name)
                                        .cloned()
                                    {
                                        self.in_use_app = Some(app_obj);
                                    }
                                } else {
                                    self.status_banner =
                                        format!("No se pudo eliminar {finished_name}: {e}");
                                    self.error_modal_msg = Some(e);
                                }
                            }
                        }
                        break;
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
            if disconnected {
                let finished_name = self.deleting_app_name.take().unwrap_or_default();
                self.delete_rx = None;
                self.apps = uninstaller::load_installed_apps();
                self.refresh_processes();
                if !self.apps.iter().any(|a| a.name == finished_name) {
                    self.status_banner = format!("{finished_name}: Eliminado exitosamente.");
                    self.success_modal_msg = Some("Eliminado exitosamente".to_string());
                }
            } else if self.delete_rx.is_some() {
                self.delete_progress = (self.delete_progress + 0.004).min(0.92);
                ctx.request_repaint_after(Duration::from_millis(80));
            }
        }

        if self.tab == Tab::Monitor && self.last_refresh.elapsed() >= Duration::from_secs(6) {
            self.refresh_processes();
        }
        if self.tab == Tab::Uninstaller && !self.apps_loaded {
            self.apps = uninstaller::load_installed_apps();
            self.apps_loaded = true;
        }

        // Modal 1: Confirmación inicial antes de eliminar
        if let Some(target) = self.confirm_app.clone() {
            egui::Window::new("Confirmar eliminación")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.add_space(4.0);
                    ui.label(
                        egui::RichText::new(format!(
                            "¿Estás seguro de que deseas eliminar \"{}\"?",
                            target.name
                        ))
                        .size(14.5)
                        .color(egui::Color32::from_rgb(235, 240, 248)),
                    );
                    ui.add_space(14.0);
                    ui.horizontal(|ui| {
                        if pill_button(
                            ui,
                            "Sí, eliminar",
                            egui::Color32::WHITE,
                            egui::Color32::from_rgb(214, 58, 73),
                        )
                        .clicked()
                        {
                            self.confirm_app = None;
                            if uninstaller::is_app_running(&target) {
                                self.in_use_app = Some(target);
                            } else {
                                self.start_uninstall_job(target, false);
                            }
                        }
                        if pill_button(
                            ui,
                            "Cancelar",
                            egui::Color32::from_rgb(220, 226, 236),
                            egui::Color32::from_rgb(42, 49, 64),
                        )
                        .clicked()
                        {
                            self.confirm_app = None;
                        }
                    });
                });
        }

        // Modal 2: Alerta cuando la aplicación está en uso
        if let Some(target) = self.in_use_app.clone() {
            egui::Window::new("Aplicación en uso")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.add_space(4.0);
                    ui.label(
                        egui::RichText::new(format!(
                            "⚠ La aplicación \"{}\" está abierta en este momento.",
                            target.name
                        ))
                        .color(egui::Color32::from_rgb(255, 209, 102))
                        .size(14.5)
                        .strong(),
                    );
                    ui.add_space(4.0);
                    ui.label(
                        egui::RichText::new(
                            "Para poder desinstalarla correctamente es necesario cerrarla primero.",
                        )
                        .size(13.5)
                        .color(egui::Color32::from_rgb(210, 218, 230)),
                    );
                    ui.add_space(14.0);
                    ui.horizontal(|ui| {
                        if pill_button(
                            ui,
                            "Cerrar y desinstalar",
                            egui::Color32::WHITE,
                            egui::Color32::from_rgb(214, 58, 73),
                        )
                        .clicked()
                        {
                            self.in_use_app = None;
                            self.start_uninstall_job(target.clone(), true);
                        }
                        if pill_button(
                            ui,
                            "Cancelar",
                            egui::Color32::from_rgb(220, 226, 236),
                            egui::Color32::from_rgb(42, 49, 64),
                        )
                        .clicked()
                        {
                            self.in_use_app = None;
                            self.status_banner =
                                format!("Operación cancelada: \"{}\" sigue abierta.", target.name);
                        }
                    });
                });
        }

        // Modal 3: Barra de progreso ("Cerrando..." -> "Desinstalando...")
        if self.deleting_app_name.is_some() {
            egui::Window::new("Procesando solicitud")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.add_space(4.0);
                    ui.label(
                        egui::RichText::new(&self.delete_stage_text)
                            .size(14.0)
                            .color(egui::Color32::from_rgb(235, 240, 248)),
                    );
                    ui.add_space(10.0);
                    ui.add(
                        egui::ProgressBar::new(self.delete_progress)
                            .desired_width(340.0)
                            .animate(true)
                            .rounding(egui::Rounding::same(8.0))
                            .show_percentage(),
                    );
                    ui.add_space(6.0);
                });
        }

        // Modal 4: Confirmación final "Eliminado exitosamente"
        if let Some(msg) = self.success_modal_msg.clone() {
            egui::Window::new("Optimax")
                .collapsible(false)
                .resizable(false)
                .fixed_size([260.0, 125.0])
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.add_space(6.0);
                    ui.vertical_centered(|ui| {
                        ui.label(
                            egui::RichText::new(format!("✔ {msg}"))
                                .color(egui::Color32::from_rgb(0, 245, 212))
                                .size(16.0)
                                .strong(),
                        );
                    });
                    ui.add_space(16.0);
                    ui.horizontal(|ui| {
                        let pad = ((ui.available_width() - 104.0) * 0.5).max(0.0);
                        ui.add_space(pad);
                        if pill_button(
                            ui,
                            "Aceptar",
                            egui::Color32::from_rgb(12, 18, 28),
                            egui::Color32::from_rgb(0, 230, 198),
                        )
                        .clicked()
                        {
                            self.success_modal_msg = None;
                        }
                    });
                });
        }

        // Modal 5: Aviso claro si ocurre otro inconveniente
        if let Some(err_msg) = self.error_modal_msg.clone() {
            egui::Window::new("Aviso de Optimax")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.add_space(4.0);
                    ui.label(
                        egui::RichText::new(&err_msg)
                            .size(14.0)
                            .color(egui::Color32::from_rgb(235, 240, 248)),
                    );
                    ui.add_space(14.0);
                    if pill_button(
                        ui,
                        "Entendido",
                        egui::Color32::from_rgb(225, 232, 242),
                        egui::Color32::from_rgb(45, 53, 70),
                    )
                    .clicked()
                    {
                        self.error_modal_msg = None;
                    }
                });
        }

        egui::TopBottomPanel::top("header").show(ctx, |ui| {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.heading(
                    egui::RichText::new("⚡ OPTIMAX")
                        .color(egui::Color32::from_rgb(0, 245, 212))
                        .strong(),
                );
                ui.separator();
                ui.selectable_value(&mut self.tab, Tab::Monitor, "📊 Monitor y Suspensión");
                ui.selectable_value(&mut self.tab, Tab::Uninstaller, "🗑 Desinstalador");
                ui.selectable_value(&mut self.tab, Tab::Settings, "⚙ Servicio y Ajustes");
            });
            ui.add_space(6.0);
        });

        egui::TopBottomPanel::bottom("footer").show(ctx, |ui| {
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(&self.status_banner)
                        .size(12.5)
                        .color(egui::Color32::from_rgb(185, 195, 210)),
                );
            });
            ui.add_space(2.0);
        });

        egui::CentralPanel::default().show(ctx, |ui| match self.tab {
            Tab::Monitor => {
                let total_gb = self.sys.total_memory() as f64 / 1_073_741_824.0;
                let used_gb = self.sys.used_memory() as f64 / 1_073_741_824.0;
                let ratio = if total_gb > 0.0 {
                    (used_gb / total_gb) as f32
                } else {
                    0.0
                };

                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(format!(
                            "RAM en uso: {:.2} GB / {:.2} GB",
                            used_gb, total_gb
                        ))
                        .size(14.0),
                    );
                    ui.add(
                        egui::ProgressBar::new(ratio)
                            .desired_width(220.0)
                            .rounding(egui::Rounding::same(8.0))
                            .text(format!("{:.0}%", ratio * 100.0)),
                    );
                    if pill_button(
                        ui,
                        "⚡ Optimizar RAM Ahora",
                        egui::Color32::from_rgb(12, 18, 28),
                        egui::Color32::from_rgb(0, 230, 198),
                    )
                    .clicked()
                    {
                        process_manager::optimize_heavy_processes(self.threshold_mb);
                        self.refresh_processes();
                        self.status_banner = "Memoria RAM inactiva liberada.".to_string();
                    }
                    if pill_button(
                        ui,
                        "🔄 Actualizar",
                        egui::Color32::from_rgb(225, 232, 242),
                        egui::Color32::from_rgb(38, 45, 60),
                    )
                    .clicked()
                    {
                        self.refresh_processes();
                    }
                });

                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("Buscar aplicación:").size(13.5));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.process_search)
                            .desired_width(260.0)
                            .hint_text("Escribe el nombre de la app..."),
                    );
                });
                ui.separator();

                let filter = self.process_search.to_lowercase();
                let avail_w = ui.available_width();
                egui::ScrollArea::vertical().show(ui, |ui| {
                    ui.set_min_width(avail_w);
                    egui::Grid::new("proc_grid")
                        .num_columns(5)
                        .striped(true)
                        .min_col_width(110.0)
                        .spacing([28.0, 10.0])
                        .show(ui, |ui| {
                            ui.strong("Aplicación");
                            ui.strong("PID");
                            ui.strong("RAM");
                            ui.strong("Estado");
                            ui.strong("Acción");
                            ui.end_row();

                            for proc in &self.processes {
                                if !filter.is_empty() && !proc.name.to_lowercase().contains(&filter)
                                {
                                    continue;
                                }
                                let is_susp = *self
                                    .suspended_pids
                                    .get(&proc.pid)
                                    .unwrap_or(&proc.is_suspended);

                                ui.horizontal(|ui| {
                                    if let Some((w, h, ref bytes)) = proc.icon_rgba {
                                        let tex = self
                                            .textures
                                            .entry(proc.exe_path.clone())
                                            .or_insert_with(|| {
                                                let img = egui::ColorImage::from_rgba_unmultiplied(
                                                    [w, h], bytes,
                                                );
                                                ctx.load_texture(
                                                    &proc.exe_path,
                                                    img,
                                                    egui::TextureOptions::LINEAR,
                                                )
                                            });
                                        ui.image((tex.id(), egui::vec2(20.0, 20.0)));
                                    } else {
                                        ui.label("🖥");
                                    }
                                    ui.label(&proc.name);
                                });

                                ui.label(proc.pid.to_string());
                                ui.label(format!("{} MB", proc.ram_mb));
                                if is_susp {
                                    ui.label(
                                        egui::RichText::new("❄ Congelada")
                                            .color(egui::Color32::LIGHT_BLUE),
                                    );
                                } else {
                                    ui.label(
                                        egui::RichText::new("● Activa")
                                            .color(egui::Color32::LIGHT_GREEN),
                                    );
                                }

                                let (btn_label, btn_fg, btn_bg) = if is_susp {
                                    (
                                        "▶ Reanudar",
                                        egui::Color32::from_rgb(12, 18, 28),
                                        egui::Color32::from_rgb(0, 220, 190),
                                    )
                                } else {
                                    (
                                        "❄ Congelar",
                                        egui::Color32::from_rgb(220, 232, 248),
                                        egui::Color32::from_rgb(38, 48, 66),
                                    )
                                };
                                if pill_button(ui, btn_label, btn_fg, btn_bg).clicked() {
                                    let target_state = !is_susp;
                                    if process_manager::toggle_suspend_process(proc.pid, target_state)
                                    {
                                        self.suspended_pids.insert(proc.pid, target_state);
                                        self.status_banner = if target_state {
                                            format!("{} congelado para ahorrar recursos.", proc.name)
                                        } else {
                                            format!("{} reanudado.", proc.name)
                                        };
                                    }
                                }
                                ui.end_row();
                            }
                        });
                });
            }

            Tab::Uninstaller => {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("Buscar aplicación:").size(13.5));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.app_search)
                            .desired_width(260.0)
                            .hint_text("Ej. Chrome, Discord, OBS..."),
                    );
                    if pill_button(
                        ui,
                        "🔄 Recargar lista",
                        egui::Color32::from_rgb(225, 232, 242),
                        egui::Color32::from_rgb(38, 45, 60),
                    )
                    .clicked()
                    {
                        self.textures.retain(|k, _| !k.starts_with("app_"));
                        self.apps = uninstaller::load_installed_apps();
                        self.apps_loaded = true;
                        self.status_banner =
                            format!("{} aplicaciones instaladas cargadas.", self.apps.len());
                    }
                    ui.label(
                        egui::RichText::new(format!("({} programas detectados)", self.apps.len()))
                            .color(egui::Color32::from_rgb(165, 175, 192)),
                    );
                });
                ui.separator();

                let filter = self.app_search.to_lowercase();
                let busy = self.deleting_app_name.is_some();

                egui::ScrollArea::vertical().show(ui, |ui| {
                    for app in &self.apps {
                        if !filter.is_empty()
                            && !app.name.to_lowercase().contains(&filter)
                            && !app.publisher.to_lowercase().contains(&filter)
                        {
                            continue;
                        }

                        ui.add_space(2.0);
                        ui.horizontal(|ui| {
                            if let Some((w, h, ref bytes)) = app.icon_rgba {
                                let tex_key = format!("app_{}", app.name);
                                let tex = self.textures.entry(tex_key.clone()).or_insert_with(|| {
                                    let img =
                                        egui::ColorImage::from_rgba_unmultiplied([w, h], bytes);
                                    ctx.load_texture(tex_key, img, egui::TextureOptions::LINEAR)
                                });
                                ui.image((tex.id(), egui::vec2(28.0, 28.0)));
                            } else {
                                ui.label("📦");
                            }

                            ui.vertical(|ui| {
                                ui.label(
                                    egui::RichText::new(&app.name)
                                        .size(14.5)
                                        .strong()
                                        .color(egui::Color32::from_rgb(238, 242, 248)),
                                );
                                ui.label(
                                    egui::RichText::new(format!(
                                        "{}  •  v{}",
                                        app.publisher, app.version
                                    ))
                                    .size(12.0)
                                    .color(egui::Color32::from_rgb(155, 165, 182)),
                                );
                            });

                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.add_enabled_ui(!busy, |ui| {
                                    if pill_button(
                                        ui,
                                        "🗑 Eliminar",
                                        egui::Color32::from_rgb(255, 225, 228),
                                        egui::Color32::from_rgb(165, 42, 56),
                                    )
                                    .clicked()
                                    {
                                        self.confirm_app = Some(app.clone());
                                    }
                                });
                            });
                        });
                        ui.add_space(2.0);
                        ui.separator();
                    }
                });
            }

            Tab::Settings => {
                ui.heading("Configuración del Servicio en Segundo Plano");
                ui.add_space(10.0);
                ui.checkbox(
                    &mut self.auto_trim,
                    "Optimización automática de RAM cada 20 segundos",
                );
                ui.add_space(8.0);
                ui.add(
                    egui::Slider::new(&mut self.threshold_mb, 150..=1024)
                        .text("MB mínimos de RAM para optimizar una aplicación"),
                );
                ui.add_space(14.0);
                ui.small(
                    "Nota: Si deseas desinstalar Optimax en el futuro, puedes hacerlo directamente desde Configuración > Aplicaciones > Aplicaciones instaladas en Windows.",
                );
            }
        });
    }
}

fn run_gui_dashboard() {
    if !privileges::is_elevated() {
        let _ = privileges::relaunch_as_admin(&[]);
        return;
    }

    let mutex_name: Vec<u16> = OsStr::new("Global\\OptimaxGuiMutex")
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    unsafe {
        let Ok(mutex) = CreateMutexW(None, false, PCWSTR(mutex_name.as_ptr())) else {
            return;
        };
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let _ = CloseHandle(mutex);
            return;
        }
    }

    privileges::enable_debug_privilege();

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([880.0, 580.0])
            .with_min_inner_size([720.0, 460.0]),
        vsync: true,
        ..Default::default()
    };

    let _ = eframe::run_native(
        "Optimax - Control de Rendimiento",
        options,
        Box::new(|cc| {
            apply_modern_style(&cc.egui_ctx);
            Ok(Box::new(OptimaxApp::new()))
        }),
    );
}