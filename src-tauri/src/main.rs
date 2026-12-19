// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

use serde::Serialize;

mod autostart;
mod control;
use control::*;
use tauri::{
    AppHandle, CustomMenuItem, Manager, SystemTray, SystemTrayEvent, SystemTrayMenu,
    SystemTrayMenuItem, WindowEvent,
};

/// The BIOS drops a manual fan level after a countdown of about 120 s,
/// so the level is sent again well before that while manual mode is on.
const REAPPLY_EVERY: Duration = Duration::from_secs(60);
/// How often temperatures are read and the temperature mode adjusts the fans.
const CONTROL_EVERY: Duration = Duration::from_secs(2);


#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// The PowerShell process running FanService.ps1.
struct Helper {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl Drop for Helper {
    fn drop(&mut self) {
        let _ = writeln!(self.stdin, "QUIT");
        let _ = self.stdin.flush();
        let _ = self.child.wait_timeout_or_kill();
    }
}

trait WaitOrKill {
    fn wait_timeout_or_kill(&mut self) -> std::io::Result<()>;
}

impl WaitOrKill for Child {
    fn wait_timeout_or_kill(&mut self) -> std::io::Result<()> {
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            if self.try_wait()?.is_some() {
                return Ok(());
            }
            thread::sleep(Duration::from_millis(50));
        }
        self.kill()
    }
}

/// Lines from the helper that carry a reply start with this marker; anything
/// else (start-up notices, warnings) is only logged.
const REPLY_MARKER: &str = "@@ ";
/// Oldest log lines are dropped past this many.
const LOG_LIMIT: usize = 300;

#[derive(Default)]
struct Inner {
    helper: Option<Helper>,
    /// Manual levels (CPU, GPU) to keep applied, if manual mode is on.
    target: Option<(u8, u8)>,
    last_applied: Option<Instant>,
    /// Set while the temperature mode drives the fans.
    temp_mode: Option<TempSettings>,
    /// Speeds the temperature mode is holding right now (CPU, GPU) [RPM].
    temp_rpm: Option<(u32, u32)>,
    temps: Temps,
    /// Last power mode set from the app ("eco", "balanced", "performance").
    /// The BIOS keeps it in an EC register the app cannot read.
    power: Option<String>,
    /// Events not yet shown in the window's log.
    log: Vec<String>,
}

#[derive(Clone, Copy, Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct Temps {
    /// Hottest ACPI thermal zone; on the Victus 16 it follows the CPU.
    cpu: Option<i32>,
    /// NVIDIA GPU (nvidia-smi).
    gpu: Option<i32>,
    /// HP BIOS temperature sensor (0x23).
    bios: Option<i32>,
    /// CPU load [%], all cores.
    cpu_load: Option<i32>,
    /// NVIDIA GPU load [%].
    gpu_load: Option<i32>,
}

struct FanState {
    script: PathBuf,
    inner: Arc<Mutex<Inner>>,
}

impl Inner {
    fn log(&mut self, line: impl Into<String>) {
        let line = line.into();
        eprintln!("{line}");
        self.log.push(line);
        if self.log.len() > LOG_LIMIT {
            let extra = self.log.len() - LOG_LIMIT;
            self.log.drain(..extra);
        }
    }

    fn spawn_helper(&mut self, script: &PathBuf) -> Result<Helper, String> {
        self.log(format!("Starting PowerShell helper: {}", script.display()));
        if !script.exists() {
            return Err(format!("Script not found: {}", script.display()));
        }
        let mut command = Command::new("powershell.exe");
        command
            .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(script)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        command.creation_flags(CREATE_NO_WINDOW);

        let mut child = command
            .spawn()
            .map_err(|e| format!("Could not start PowerShell: {e}"))?;
        let stdin = child.stdin.take().ok_or("No stdin for PowerShell")?;
        let stdout = BufReader::new(child.stdout.take().ok_or("No stdout for PowerShell")?);
        let mut helper = Helper { child, stdin, stdout };

        let first = helper.read_reply(&mut self.log)?;
        if first == "READY" {
            self.log("PowerShell helper ready");
            Ok(helper)
        } else {
            Err(first.strip_prefix("ERR ").unwrap_or(&first).to_string())
        }
    }

    /// Sends one command to the helper, starting it if needed, and returns
    /// whatever followed "OK" in its reply.
    fn request(&mut self, script: &PathBuf, line: &str) -> Result<String, String> {
        // Polls run every 2 s: only their failures are worth logging.
        let quiet = matches!(line, "GET" | "TEMP" | "GPUTEMP");
        if !quiet {
            self.log(format!("→ {line}"));
        }
        if self.helper.is_none() {
            match self.spawn_helper(script) {
                Ok(helper) => self.helper = Some(helper),
                Err(e) => {
                    self.log(format!("✗ Helper failed to start: {e}"));
                    return Err(e);
                }
            }
        }
        let helper = self.helper.as_mut().unwrap();

        let reply = writeln!(helper.stdin, "{line}")
            .and_then(|_| helper.stdin.flush())
            .map_err(|e| format!("PowerShell helper stopped: {e}"))
            .and_then(|_| helper.read_reply(&mut self.log));

        let result = match reply {
            Ok(reply) if reply == "OK" => Ok(String::new()),
            Ok(reply) if reply.starts_with("OK ") => Ok(reply[3..].to_string()),
            Ok(reply) => Err(reply.strip_prefix("ERR ").unwrap_or(&reply).to_string()),
            Err(e) => {
                // The process is gone or out of sync: start a fresh one next time.
                self.helper = None;
                Err(e)
            }
        };
        match &result {
            Ok(text) if !quiet => self.log(format!("← OK {text}")),
            Err(e) => self.log(format!("✗ {line}: {e}")),
            _ => {}
        }
        result
    }

    fn apply_target(&mut self, script: &PathBuf) -> Result<(), String> {
        if let Some((cpu, gpu)) = self.target {
            self.request(script, &format!("SET {cpu} {gpu}"))?;
            self.last_applied = Some(Instant::now());
        }
        Ok(())
    }
}

impl Helper {
    /// Reads lines until one carries the reply marker. Other lines are logged.
    fn read_reply(&mut self, log: &mut Vec<String>) -> Result<String, String> {
        loop {
            // Read raw bytes: text in an unexpected encoding must still show
            // up instead of breaking the connection.
            let mut bytes = Vec::new();
            let read = self
                .stdout
                .read_until(b'\n', &mut bytes)
                .map_err(|e| format!("PowerShell helper stopped: {e}"))?;
            if read == 0 {
                return Err("PowerShell helper exited. Is the app running as administrator?".into());
            }
            let line = String::from_utf8_lossy(&bytes).trim().to_string();
            if let Some(reply) = line.strip_prefix(REPLY_MARKER) {
                return Ok(reply.to_string());
            }
            if !line.is_empty() {
                log.push(format!("PowerShell: {line}"));
            }
        }
    }
}

/// Turns `\\?\C:\...` into `C:\...`, the form every PowerShell version accepts.
fn strip_verbatim_prefix(path: PathBuf) -> PathBuf {
    match path.to_str().and_then(|p| p.strip_prefix(r"\\?\")) {
        Some(rest) if !rest.starts_with("UNC") => PathBuf::from(rest),
        _ => path,
    }
}

impl Inner {
    fn mode_name(&self, max_fan: bool) -> &'static str {
        if max_fan {
            "max"
        } else if self.temp_mode.is_some() {
            "temp"
        } else if self.target.is_some() {
            "manual"
        } else {
            "auto"
        }
    }

    fn read_temps(&mut self, script: &PathBuf) {
        match self.request(script, "TEMP") {
            Ok(reply) => {
                let values = parse_temps(&reply);
                self.temps.cpu = values.first().copied().flatten();
                self.temps.bios = values.get(1).copied().flatten();
                self.temps.cpu_load = parse_loads(&reply).get(2).copied().flatten();
            }
            Err(_) => {
                self.temps.cpu = None;
                self.temps.bios = None;
                self.temps.cpu_load = None;
            }
        }
        // Always read, so the window can show it next to the GPU fan.
        match self.request(script, "GPUTEMP") {
            Ok(reply) => {
                self.temps.gpu = parse_temps(&reply).first().copied().flatten();
                self.temps.gpu_load = parse_loads(&reply).get(1).copied().flatten();
            }
            Err(_) => {
                self.temps.gpu = None;
                self.temps.gpu_load = None;
            }
        }
    }

    /// One step of the temperature mode.
    fn control_step(&mut self, script: &PathBuf) {
        let Some(settings) = self.temp_mode else { return };
        let cpu_temp = self.temps.cpu.or(self.temps.bios);
        let gpu_temp = if settings.use_gpu_temp {
            self.temps.gpu.or(cpu_temp)
        } else {
            cpu_temp
        };

        let previous = self.temp_rpm;
        let cpu_rpm = smooth(previous.map(|p| p.0), curve_rpm(cpu_temp, &settings));
        let gpu_rpm = smooth(previous.map(|p| p.1), curve_rpm(gpu_temp, &settings));
        let levels = (rpm_to_level(cpu_rpm), rpm_to_level(gpu_rpm));
        self.temp_rpm = Some((cpu_rpm, gpu_rpm));

        if self.target != Some(levels) {
            let show = |t: Option<i32>| t.map_or("?".to_string(), |t| format!("{t} °C"));
            self.log(format!(
                "Temp mode: CPU {} → {} RPM · GPU {} → {} RPM (limit {} °C)",
                show(cpu_temp),
                levels.0 as u32 * RPM_PER_LEVEL,
                show(gpu_temp),
                levels.1 as u32 * RPM_PER_LEVEL,
                settings.max_temp
            ));
            self.target = Some(levels);
            let _ = self.apply_target(script);
        }
    }

    /// Stops holding any level (the caller tells the BIOS what to do next).
    fn release(&mut self) {
        self.target = None;
        self.temp_mode = None;
        self.temp_rpm = None;
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FanStatus {
    cpu_rpm: u32,
    gpu_rpm: u32,
    max_fan: bool,
    /// "auto", "manual", "temp" or "max"
    mode: &'static str,
    target_cpu_rpm: Option<u32>,
    target_gpu_rpm: Option<u32>,
    temps: Temps,
    power: Option<String>,
}

#[tauri::command]
async fn get_status(state: tauri::State<'_, FanState>) -> Result<FanStatus, String> {
    let mut inner = state.inner.lock().unwrap();
    let reply = inner.request(&state.script, "GET")?;
    let values: Vec<u32> = reply
        .split_whitespace()
        .map(|v| v.parse().map_err(|_| format!("Unexpected reply: {reply}")))
        .collect::<Result<_, _>>()?;
    if values.len() < 3 {
        return Err(format!("Unexpected reply: {reply}"));
    }
    let max_fan = values[2] == 1;
    Ok(FanStatus {
        cpu_rpm: values[0] * RPM_PER_LEVEL,
        gpu_rpm: values[1] * RPM_PER_LEVEL,
        max_fan,
        mode: inner.mode_name(max_fan),
        target_cpu_rpm: inner.target.map(|(c, _)| c as u32 * RPM_PER_LEVEL),
        target_gpu_rpm: inner.target.map(|(_, g)| g as u32 * RPM_PER_LEVEL),
        temps: inner.temps,
        power: inner.power.clone(),
    })
}

/// Sets each fan to its own speed and keeps it there until another mode is chosen.
#[tauri::command]
async fn set_fan_speeds(
    state: tauri::State<'_, FanState>,
    cpu_rpm: u32,
    gpu_rpm: u32,
) -> Result<(), String> {
    let mut inner = state.inner.lock().unwrap();
    // The max switch overrides manual levels, so turn it off first.
    inner.request(&state.script, "MAX 0")?;
    inner.release();
    inner.target = Some((rpm_to_level(cpu_rpm), rpm_to_level(gpu_rpm)));
    let result = inner.apply_target(&state.script);
    if result.is_err() {
        inner.target = None;
    }
    result
}

/// Keeps each fan's temperature under `max_temp` [°C], between `min_rpm`
/// and `max_rpm` (and full speed above the limit).
#[tauri::command]
async fn set_temp_mode(
    state: tauri::State<'_, FanState>,
    max_temp: i32,
    min_rpm: u32,
    max_rpm: u32,
    use_gpu_temp: bool,
) -> Result<(), String> {
    if !(50..=95).contains(&max_temp) {
        return Err("The temperature limit must be between 50 and 95 °C".into());
    }
    let max_rpm = max_rpm.min(MAX_LEVEL * RPM_PER_LEVEL);
    if min_rpm > max_rpm {
        return Err("The minimum speed must not be above the top speed".into());
    }
    let mut inner = state.inner.lock().unwrap();
    inner.request(&state.script, "MAX 0")?;
    inner.release();
    inner.temp_mode = Some(TempSettings { max_temp, min_rpm, max_rpm, use_gpu_temp });
    inner.log(format!(
        "Temp mode on: limit {max_temp} °C, {min_rpm}-{max_rpm} RPM, ramp from {} °C, GPU fan follows {}",
        max_temp - RAMP_DEGREES,
        if use_gpu_temp { "the GPU temperature" } else { "the CPU temperature" }
    ));
    inner.read_temps(&state.script);
    inner.control_step(&state.script);
    if inner.temps.cpu.is_none() && inner.temps.bios.is_none() {
        inner.log("Warning: no CPU temperature reading, fans held at the top speed");
    }
    Ok(())
}

/// Stops holding any speed so the BIOS curve takes over again.
#[tauri::command]
async fn set_auto(state: tauri::State<'_, FanState>) -> Result<(), String> {
    let mut inner = state.inner.lock().unwrap();
    inner.release();
    inner.request(&state.script, "AUTO").map(|_| ())
}

/// HP thermal profile: "eco", "balanced" or "performance".
#[tauri::command]
async fn set_power_mode(state: tauri::State<'_, FanState>, mode: String) -> Result<(), String> {
    let code = power_code(&mode).ok_or_else(|| format!("Unknown power mode: {mode}"))?;
    let mut inner = state.inner.lock().unwrap();
    inner.request(&state.script, &format!("POWER {code}"))?;
    inner.power = Some(mode);
    Ok(())
}

#[tauri::command]
async fn set_max_fan(state: tauri::State<'_, FanState>, on: bool) -> Result<(), String> {
    let mut inner = state.inner.lock().unwrap();
    inner.release();
    // Turning max off goes back to the BIOS curve.
    inner
        .request(&state.script, if on { "MAX 1" } else { "AUTO" })
        .map(|_| ())
}

/// Returns the events logged since the last call.
#[tauri::command]
async fn take_log(state: tauri::State<'_, FanState>) -> Result<Vec<String>, String> {
    let mut inner = state.inner.lock().unwrap();
    Ok(std::mem::take(&mut inner.log))
}

/// Reads temperatures, runs the temperature mode, and re-sends held levels
/// before the BIOS countdown hands control back.
fn start_controller(script: PathBuf, inner: Arc<Mutex<Inner>>) {
    thread::spawn(move || loop {
        thread::sleep(CONTROL_EVERY);
        let mut inner = inner.lock().unwrap();
        inner.read_temps(&script);
        inner.control_step(&script);
        let due = inner
            .last_applied
            .map_or(true, |t| t.elapsed() >= REAPPLY_EVERY);
        if inner.target.is_some() && due {
            inner.log("Re-applying fan levels (BIOS countdown)");
            let _ = inner.apply_target(&script);
        }
    });
}

/// A second copy of the app asks the running one to show its window here.
const INSTANCE_PORT: u16 = 47913;
const INSTANCE_HELLO: &[u8] = b"fanControl:show";
const INSTANCE_REPLY: &[u8] = b"fanControl:ok";

/// Tells the copy already running (if any) to show its window. True if one answered.
fn wake_running_instance() -> bool {
    let Ok(mut stream) = TcpStream::connect_timeout(
        &(std::net::Ipv4Addr::LOCALHOST, INSTANCE_PORT).into(),
        Duration::from_millis(500),
    ) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
    let mut reply = [0u8; INSTANCE_REPLY.len()];
    stream.write_all(INSTANCE_HELLO).is_ok()
        && stream.read_exact(&mut reply).is_ok()
        && reply == INSTANCE_REPLY
}

fn listen_for_other_instances(listener: TcpListener, app: AppHandle) {
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut stream = stream;
            let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
            let mut hello = [0u8; INSTANCE_HELLO.len()];
            if stream.read_exact(&mut hello).is_ok() && hello == INSTANCE_HELLO {
                let _ = stream.write_all(INSTANCE_REPLY);
                show_window(&app);
            }
        }
    });
}

#[tauri::command]
fn get_autostart() -> bool {
    autostart::is_enabled()
}

/// Start with Windows: a scheduled task that opens the app in the tray at logon.
#[tauri::command]
fn set_autostart(on: bool, state: tauri::State<'_, FanState>) -> Result<bool, String> {
    let result = if on {
        std::env::current_exe()
            .map_err(|e| e.to_string())
            .and_then(|exe| autostart::enable(&strip_verbatim_prefix(exe)))
    } else {
        autostart::disable()
    };
    let mut inner = state.inner.lock().unwrap();
    match &result {
        Ok(()) if on => {
            let exe = std::env::current_exe().unwrap_or_default();
            inner.log(format!("Start with Windows on: {}", exe.display()));
            if exe.components().any(|c| c.as_os_str() == "debug") {
                inner.log("Note: this is the development build; install the app and turn it on there");
            }
        }
        Ok(()) => inner.log("Start with Windows off"),
        Err(e) => inner.log(format!("✗ Start with Windows: {e}")),
    }
    result.map(|_| autostart::is_enabled())
}

/// Tray icon tooltip: the frontend sends the selected profile.
#[tauri::command]
fn set_tray_tooltip(app: AppHandle, text: String) -> Result<(), String> {
    // Windows cuts tray tooltips at 127 characters
    let text: String = text.chars().take(120).collect();
    app.tray_handle().set_tooltip(&text).map_err(|e| e.to_string())
}

/// Brings the window back from the tray.
fn show_window(app: &AppHandle) {
    if let Some(window) = app.get_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

/// Leaves the fans on the BIOS curve rather than at a fixed speed.
fn release_fans(app: &AppHandle) {
    let state = app.state::<FanState>();
    let mut inner = state.inner.lock().unwrap();
    if inner.target.is_some() {
        let _ = inner.request(&state.script, "AUTO");
    }
    inner.release();
    inner.helper = None;
}

fn tray() -> SystemTray {
    let menu = SystemTrayMenu::new()
        .add_item(CustomMenuItem::new("open", "Open fanControl"))
        .add_native_item(SystemTrayMenuItem::Separator)
        .add_item(CustomMenuItem::new("quit", "Quit"));
    SystemTray::new().with_tooltip("fanControl").with_menu(menu)
}

fn main() {
    // Only one copy runs: a second one shows the first one's window and quits
    let instance = match TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, INSTANCE_PORT)) {
        Ok(listener) => Some(listener),
        Err(_) if wake_running_instance() => return,
        Err(_) => None, // the port belongs to something else: run anyway
    };
    let start_hidden = std::env::args().any(|a| a == autostart::MINIMIZED_ARG);

    let app = tauri::Builder::default()
        .system_tray(tray())
        .on_system_tray_event(|app, event| match event {
            SystemTrayEvent::LeftClick { .. } | SystemTrayEvent::DoubleClick { .. } => {
                show_window(app)
            }
            SystemTrayEvent::MenuItemClick { id, .. } => match id.as_str() {
                "open" => show_window(app),
                "quit" => {
                    // exit() skips RunEvent::Exit, so release the fans here
                    release_fans(app);
                    app.exit(0);
                }
                _ => {}
            },
            _ => {}
        })
        // Minimizing hides the window: only the tray icon stays
        .on_window_event(|event| {
            if let WindowEvent::Resized(_) = event.event() {
                let window = event.window();
                if window.is_minimized().unwrap_or(false) {
                    let _ = window.hide();
                }
            }
        })
        .setup(move |app| {
            // The window starts hidden; started with Windows, it stays in the tray
            if !start_hidden {
                show_window(&app.handle());
            }
            if let Some(listener) = instance {
                listen_for_other_instances(listener, app.handle());
            }
            // Installed app: next to the executable. `tauri dev` does not
            // always copy resources there, so fall back to the project folder.
            let bundled = app
                .path_resolver()
                .resolve_resource("omen-hub-but-better/FanService.ps1");
            let source = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("omen-hub-but-better")
                .join("FanService.ps1");
            let script = bundled
                .clone()
                .filter(|p| p.exists())
                .or_else(|| source.exists().then_some(source))
                .ok_or_else(|| format!("FanService.ps1 not found (looked in {bundled:?})"))?;
            let script = strip_verbatim_prefix(script);
            let mut inner = Inner::default();
            inner.log(format!("Using {}", script.display()));
            let inner = Arc::new(Mutex::new(inner));
            start_controller(script.clone(), inner.clone());
            app.manage(FanState { script, inner });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_status,
            set_fan_speeds,
            set_temp_mode,
            set_auto,
            set_power_mode,
            set_max_fan,
            take_log,
            set_tray_tooltip,
            get_autostart,
            set_autostart
        ])
        .build(tauri::generate_context!())
        .expect("error while building application");

    app.run(|handle, event| {
        if let tauri::RunEvent::Exit = event {
            release_fans(handle);
        }
    });
}
