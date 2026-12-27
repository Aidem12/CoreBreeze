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
mod display;
mod limit;
mod turbo;
mod log;
mod sleep;
use control::*;
use limit::FrameLimit;
use turbo::Turbo;
use log::Log;
use sleep::SleepEvent;
use tauri::{
    AppHandle, CustomMenuItem, Manager, SystemTray, SystemTrayEvent, SystemTrayMenu,
    SystemTrayMenuItem, WindowEvent,
};

/// The BIOS drops a manual fan level after a countdown of about 120 s,
/// so the level is sent again well before that while manual mode is on.
const REAPPLY_EVERY: Duration = Duration::from_secs(60);
/// How often temperatures are read and the temperature mode adjusts the fans.
const CONTROL_EVERY: Duration = Duration::from_secs(2);
/// How often an idle GPU is read. Each reading runs nvidia-smi, which wakes the
/// GPU up and makes it draw power; one in use is read at every step.
const GPU_IDLE_EVERY: Duration = Duration::from_secs(20);
/// From this load [%] or temperature on the GPU counts as in use.
const GPU_BUSY_LOAD: i32 = 5;
const GPU_WARM: i32 = 68;
/// A longer gap than this between two steps means Windows paused the app, or
/// was too busy to answer.
const PAUSE_GAP: Duration = Duration::from_secs(15);
/// After waking up the BIOS keeps the fans this long, until the sensors settle.
const WAKE_DELAY: Duration = Duration::from_secs(5);
/// Failed attempts to take the fans back before errors are shown as usual.
const WAKE_TRIES: u32 = 5;
/// Steps still running after a sleep warning before the sleep counts as cancelled.
const SLEEP_CANCELLED_STEPS: u32 = 30;
/// How often a reading goes to the log file.
const RECORD_EVERY: Duration = Duration::from_secs(10);
/// After waking up every step is recorded for this long: it is when the fans
/// may race.
const RECORD_ALL: Duration = Duration::from_secs(120);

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

/// The temperature mode and the control of each fan.
struct TempMode {
    settings: TempSettings,
    cpu: FanControl,
    gpu: FanControl,
}

/// Whether the app drives the fans or leaves them to the BIOS around a sleep.
#[derive(Clone, Copy, Default, PartialEq)]
enum Sleep {
    #[default]
    Awake,
    /// Windows is about to pause the app, or has. Counts the steps run since.
    Asleep { steps: u32 },
    /// Back from sleep: takes the fans again at `at`.
    Waking { at: Instant, tries: u32 },
}

#[derive(Default)]
struct Inner {
    helper: Option<Helper>,
    /// Levels (CPU, GPU) to keep applied in the manual and temperature modes.
    target: Option<(u8, u8)>,
    /// When the levels or the max switch were last sent; None sends them again
    /// at the next step.
    last_applied: Option<Instant>,
    /// Set while the temperature mode drives the fans.
    temp_mode: Option<TempMode>,
    /// Set while Auto needs help: the BIOS leaves the fans slow in the heat.
    guard: Option<Guard>,
    heat: HeatWatch,
    /// The max fan switch was turned on from the app.
    max_on: bool,
    sleep: Sleep,
    temps: Temps,
    /// When the GPU was last read.
    gpu_read: Option<Instant>,
    /// Games and screen at 60 Hz.
    limit: FrameLimit,
    /// The CPU turbo, off unless the user turns it on.
    turbo: Turbo,
    /// Last power mode set from the app ("eco", "omen-eco", "balanced",
    /// "performance").
    /// The BIOS keeps it in an EC register the app cannot read.
    power: Option<String>,
    log: Log,
    /// When the last reading went to the log file.
    recorded: Option<Instant>,
    /// When the laptop last woke up.
    woke: Option<Instant>,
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
    /// Speed of the fastest CPU core in use [MHz].
    cpu_mhz: Option<i32>,
    /// NVIDIA GPU load [%].
    gpu_load: Option<i32>,
}

struct FanState {
    script: PathBuf,
    inner: Arc<Mutex<Inner>>,
}

impl Inner {
    fn log(&mut self, line: impl Into<String>) {
        self.log.push(line);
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

    /// Sends what the app holds: the max switch or the fan levels. In Auto
    /// there is nothing to send.
    fn apply_held(&mut self, script: &PathBuf) -> Result<(), String> {
        self.last_applied = None;
        if self.max_on {
            self.request(script, "MAX 1")?;
        } else if let Some((cpu, gpu)) = self.target {
            self.request(script, &format!("SET {cpu} {gpu}"))?;
        }
        self.last_applied = Some(Instant::now());
        Ok(())
    }

    /// Whether the app is driving the fans instead of the BIOS.
    fn holds_fans(&self) -> bool {
        self.max_on || self.target.is_some()
    }

    /// Sends the performance profile chosen in the app, if any.
    fn apply_power(&mut self, script: &PathBuf) -> Result<(), String> {
        if let Some(code) = self.power.as_deref().and_then(power_code) {
            self.request(script, &format!("POWER {code}"))?;
        }
        Ok(())
    }

    /// Hands the fans to the BIOS: drops the fixed speed, then applies the
    /// performance profile again so its own fan curve is the one in charge.
    fn use_bios_curve(&mut self, script: &PathBuf) -> Result<(), String> {
        self.request(script, "AUTO")?;
        self.apply_power(script)
    }

    /// Current speed of the fans (CPU, GPU) [RPM] and the BIOS max switch.
    fn read_fans(&mut self, script: &PathBuf) -> Result<(u32, u32, bool), String> {
        let reply = self.request(script, "GET")?;
        let values: Vec<u32> = reply
            .split_whitespace()
            .map(|v| v.parse().map_err(|_| format!("Unexpected reply: {reply}")))
            .collect::<Result<_, _>>()?;
        match values[..] {
            [cpu, gpu, max, ..] => Ok((cpu * RPM_PER_LEVEL, gpu * RPM_PER_LEVEL, max == 1)),
            _ => Err(format!("Unexpected reply: {reply}")),
        }
    }
}

impl Helper {
    /// Reads lines until one carries the reply marker. Other lines are logged.
    fn read_reply(&mut self, log: &mut Log) -> Result<String, String> {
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
        if max_fan || self.max_on {
            "max"
        } else if self.temp_mode.is_some() {
            "temp"
        } else if self.guard.is_some() {
            "auto"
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
                self.temps.cpu_mhz = parse_mhz(&reply);
            }
            Err(_) => {
                self.temps.cpu = None;
                self.temps.bios = None;
                self.temps.cpu_load = None;
                self.temps.cpu_mhz = None;
            }
        }
        // Read in every mode, so the window can show it next to the GPU fan.
        let busy = self.temps.gpu_load.map_or(false, |load| load >= GPU_BUSY_LOAD)
            || self.temps.gpu.map_or(false, |temp| temp >= GPU_WARM);
        if !busy && self.gpu_read.map_or(false, |t| t.elapsed() < GPU_IDLE_EVERY) {
            return;
        }
        self.gpu_read = Some(Instant::now());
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

    /// One step of the temperature mode, `dt` after the previous one.
    fn control_step(&mut self, script: &PathBuf, dt: Duration) {
        let cpu_temp = self.temps.cpu.or(self.temps.bios);
        let gpu_temp = self.temps.gpu.or(cpu_temp);
        let Some(mode) = self.temp_mode.as_mut() else { return };
        let settings = mode.settings;
        let gpu_temp = if settings.use_gpu_temp { gpu_temp } else { cpu_temp };
        let cpu_rpm = mode.cpu.step(cpu_temp, &settings, dt.as_secs_f64());
        let gpu_rpm = mode.gpu.step(gpu_temp, &settings, dt.as_secs_f64());
        let levels = (rpm_to_level(cpu_rpm), rpm_to_level(gpu_fan_helping(gpu_rpm, cpu_rpm)));

        if self.target != Some(levels) {
            let show = |t: Option<i32>| t.map_or("?".to_string(), |t| format!("{t} °C"));
            self.log(format!(
                "Temp mode: CPU {} → {} RPM · GPU {} → {} RPM (holding {:.0}-{:.0} °C, limit {} °C)",
                show(cpu_temp),
                levels.0 as u32 * RPM_PER_LEVEL,
                show(gpu_temp),
                levels.1 as u32 * RPM_PER_LEVEL,
                settings.aim(),
                settings.calm_end(),
                settings.max_temp
            ));
            self.target = Some(levels);
            let _ = self.apply_held(script);
        }
    }

    /// One step of the protection in Auto: if the laptop stays hot and the BIOS
    /// does not speed the fans up, the app does it until things cool down.
    fn guard_step(&mut self, script: &PathBuf, dt: Duration) {
        let (cpu, gpu) = (self.temps.cpu.or(self.temps.bios), self.temps.gpu);
        let show = |t: Option<i32>| t.map_or("?".to_string(), |t| format!("{t} °C"));
        if self.guard.is_none() {
            if self.temp_mode.is_some() || self.holds_fans() {
                self.heat = HeatWatch::default();
                return;
            }
            if !self.heat.step(cpu, gpu, dt.as_secs_f64()) {
                return;
            }
            // Asked again after a while if the BIOS is doing its work
            self.heat = HeatWatch::default();
            let Ok((cpu_rpm, gpu_rpm, max_fan)) = self.read_fans(script) else { return };
            if max_fan {
                return;
            }
            self.guard = Guard::new(cpu_rpm, gpu_rpm);
            if self.guard.is_none() {
                return;
            }
            self.log(format!(
                "Auto protection on: CPU {} · GPU {} and the BIOS keeps the fans at {cpu_rpm} / {gpu_rpm} RPM",
                show(cpu),
                show(gpu)
            ));
        }
        let next = self.guard.as_mut().and_then(|g| g.step(cpu, gpu, dt.as_secs_f64()));
        let Some((cpu_rpm, gpu_rpm)) = next else {
            self.log(format!("Auto protection off: CPU {}, back to the BIOS curve", show(cpu)));
            self.release();
            let _ = self.use_bios_curve(script);
            return;
        };
        let levels = (rpm_to_level(cpu_rpm), rpm_to_level(gpu_rpm));
        if self.target != Some(levels) {
            self.log(format!(
                "Auto protection: CPU {} → {} RPM · GPU {} → {} RPM",
                show(cpu),
                levels.0 as u32 * RPM_PER_LEVEL,
                show(gpu),
                levels.1 as u32 * RPM_PER_LEVEL
            ));
            self.target = Some(levels);
            let _ = self.apply_held(script);
        }
    }

    /// Stops holding any level (the caller tells the BIOS what to do next).
    fn release(&mut self) {
        self.target = None;
        self.temp_mode = None;
        self.guard = None;
        self.heat = HeatWatch::default();
        self.max_on = false;
    }

    /// One turn of the background loop, `gap` after the previous one.
    fn step(&mut self, script: &PathBuf, gap: Duration) {
        if gap >= PAUSE_GAP && !matches!(self.sleep, Sleep::Waking { .. }) {
            self.wake(&format!("No answer for {} s (Windows paused the app or was too busy)", gap.as_secs()));
        }
        match self.sleep {
            Sleep::Awake => {}
            Sleep::Asleep { steps } if steps >= SLEEP_CANCELLED_STEPS => {
                return self.wake("Windows did not go to sleep");
            }
            Sleep::Asleep { steps } => {
                self.sleep = Sleep::Asleep { steps: steps + 1 };
                return;
            }
            Sleep::Waking { at, tries } => {
                if Instant::now() >= at {
                    self.sleep = match self.take_back(script) {
                        Err(_) if tries < WAKE_TRIES => {
                            Sleep::Waking { at: Instant::now() + WAKE_DELAY, tries: tries + 1 }
                        }
                        _ => Sleep::Awake,
                    };
                } else {
                    self.record_reading(script); // what the BIOS does meanwhile
                }
                return;
            }
        }

        self.read_temps(script);
        self.control_step(script, gap);
        self.guard_step(script, gap);
        let due = self.last_applied.map_or(true, |t| t.elapsed() >= REAPPLY_EVERY);
        if self.holds_fans() && due {
            self.log("Sending the fan speed again so the BIOS keeps it");
            let _ = self.apply_held(script);
        }
        let every = match self.woke {
            Some(woke) if woke.elapsed() < RECORD_ALL => Duration::ZERO,
            _ => RECORD_EVERY,
        };
        if self.recorded.map_or(true, |t| t.elapsed() >= every) {
            self.record_reading(script);
        }
    }

    /// One line in the log file with what the sensors, the fans and the app
    /// are doing, to look into a sleep or tune the temperature mode later.
    fn record_reading(&mut self, script: &PathBuf) {
        self.recorded = Some(Instant::now());
        let Ok((cpu_rpm, gpu_rpm, max_fan)) = self.read_fans(script) else { return };
        let show = |value: Option<i32>| value.map_or("?".to_string(), |v| v.to_string());
        let t = self.temps;
        let mode = match self.sleep {
            Sleep::Awake => self.mode_name(max_fan),
            _ => "waking",
        };
        let mode = if self.guard.is_some() { "protection" } else { mode };
        let target = self.target.map_or("-".to_string(), |(cpu, gpu)| {
            format!("{}/{} RPM", cpu as u32 * RPM_PER_LEVEL, gpu as u32 * RPM_PER_LEVEL)
        });
        let line = format!(
            "READ cpu {} °C {} % {} MHz {cpu_rpm} RPM | gpu {} °C {} % {gpu_rpm} RPM | bios {} °C | {mode} target {target}",
            show(t.cpu), show(t.cpu_load), show(t.cpu_mhz), show(t.gpu), show(t.gpu_load), show(t.bios)
        );
        self.log.record(&line);
    }

    /// Windows is about to pause the app: the BIOS gets the fans, because a
    /// paused app cannot react to the temperature. The mode is kept for later.
    fn fall_asleep(&mut self, script: &PathBuf) {
        if matches!(self.sleep, Sleep::Asleep { .. }) {
            return;
        }
        self.sleep = Sleep::Asleep { steps: 0 };
        self.log("Going to sleep: the BIOS controls the fans");
        if self.holds_fans() {
            let _ = self.use_bios_curve(script);
        }
        if self.guard.is_some() {
            self.release();
        }
    }

    fn wake(&mut self, reason: &str) {
        self.log(format!("{reason}: taking the fans back in {} s", WAKE_DELAY.as_secs()));
        self.sleep = Sleep::Waking { at: Instant::now() + WAKE_DELAY, tries: 0 };
        self.woke = Some(Instant::now());
        self.temps = Temps::default(); // from before the sleep
        self.gpu_read = None;
    }

    /// After a sleep: the performance profile and the fan mode, as they were.
    /// The temperature mode starts from the speed the fans have now, with new
    /// readings and the speed it had learned.
    fn take_back(&mut self, script: &PathBuf) -> Result<(), String> {
        if self.guard.is_some() {
            // Auto starts over with new readings
            self.use_bios_curve(script)?;
            self.release();
        } else {
            self.apply_power(script)?;
        }
        if self.temp_mode.is_some() {
            let (cpu, gpu, _) = self.read_fans(script)?;
            if let Some(mode) = self.temp_mode.as_mut() {
                mode.cpu = FanControl::new(cpu, mode.cpu.learned());
                mode.gpu = FanControl::new(gpu, mode.gpu.learned());
            }
            self.target = None; // the next step sends the speed
        } else {
            self.apply_held(script)?;
        }
        if let Err(e) = self.limit.after_sleep() {
            self.log(format!("✗ 60 Hz limit after the sleep: {e}"));
        }
        self.log(format!("Awake: back to {}", self.mode_name(false)));
        Ok(())
    }

    /// A click means the user is here, even if Windows never said it woke up.
    fn user_is_here(&mut self) {
        if matches!(self.sleep, Sleep::Asleep { .. }) {
            self.wake("In use again");
        }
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
    /// In Auto, the app is helping the BIOS with the heat.
    guard: bool,
    target_cpu_rpm: Option<u32>,
    target_gpu_rpm: Option<u32>,
    /// Start and limit of the temperature mode in use [°C].
    temp_range: Option<(i32, i32)>,
    temps: Temps,
    power: Option<String>,
    /// The 60 Hz limit is on.
    limited: bool,
    /// The CPU turbo is off now.
    turbo_off: bool,
    /// Speeds the temperature mode found for the load in use, to start from
    /// them next time.
    learned_cpu_rpm: Option<u32>,
    learned_gpu_rpm: Option<u32>,
}

/// None around a sleep, while the BIOS has the fans.
#[tauri::command]
async fn get_status(state: tauri::State<'_, FanState>) -> Result<Option<FanStatus>, String> {
    let mut inner = state.inner.lock().unwrap();
    if inner.sleep != Sleep::Awake {
        return Ok(None);
    }
    let (cpu_rpm, gpu_rpm, max_fan) = inner.read_fans(&state.script)?;
    Ok(Some(FanStatus {
        cpu_rpm,
        gpu_rpm,
        max_fan,
        mode: inner.mode_name(max_fan),
        guard: inner.guard.is_some(),
        target_cpu_rpm: inner.target.map(|(c, _)| c as u32 * RPM_PER_LEVEL),
        target_gpu_rpm: inner.target.map(|(_, g)| g as u32 * RPM_PER_LEVEL),
        temp_range: inner.temp_mode.as_ref().map(|m| (m.settings.start_temp, m.settings.max_temp)),
        temps: inner.temps,
        power: inner.power.clone(),
        limited: inner.limit.is_on(),
        turbo_off: inner.turbo.is_off(),
        learned_cpu_rpm: inner.temp_mode.as_ref().and_then(|m| m.cpu.learned()),
        learned_gpu_rpm: inner.temp_mode.as_ref().and_then(|m| m.gpu.learned()),
    }))
}

/// Sets each fan to its own speed and keeps it there until another mode is chosen.
#[tauri::command]
async fn set_fan_speeds(
    state: tauri::State<'_, FanState>,
    cpu_rpm: u32,
    gpu_rpm: u32,
) -> Result<(), String> {
    let mut inner = state.inner.lock().unwrap();
    inner.user_is_here();
    // The max switch overrides manual levels, so turn it off first.
    inner.request(&state.script, "MAX 0")?;
    inner.release();
    inner.target = Some((rpm_to_level(cpu_rpm), rpm_to_level(gpu_rpm)));
    let result = inner.apply_held(&state.script);
    if result.is_err() {
        inner.target = None;
    }
    result
}

/// Holds each fan's temperature between `start_temp` and `max_temp` [°C] with
/// speeds from `min_rpm` to `max_rpm`, opening gradually to full speed above.
#[tauri::command]
async fn set_temp_mode(
    state: tauri::State<'_, FanState>,
    start_temp: i32,
    max_temp: i32,
    min_rpm: u32,
    max_rpm: u32,
    use_gpu_temp: bool,
    learned_cpu_rpm: Option<u32>,
    learned_gpu_rpm: Option<u32>,
) -> Result<(), String> {
    if !(50..=95).contains(&max_temp) {
        return Err("The temperature limit must be between 50 and 95 °C".into());
    }
    if !(START_MIN..=max_temp - RANGE_MIN).contains(&start_temp) {
        return Err(format!(
            "The start must be from {START_MIN} °C to {RANGE_MIN} °C below the limit"
        ));
    }
    let max_rpm = max_rpm.min(MAX_LEVEL * RPM_PER_LEVEL);
    if min_rpm > max_rpm {
        return Err("The minimum speed must not be above the top speed".into());
    }
    let mut inner = state.inner.lock().unwrap();
    inner.user_is_here();
    // From the speed the fans have now, so the change is not heard
    let (cpu_rpm, gpu_rpm, _) = inner.read_fans(&state.script)?;
    inner.request(&state.script, "MAX 0")?;
    inner.release();
    let settings = TempSettings { start_temp, max_temp, min_rpm, max_rpm, use_gpu_temp };
    inner.temp_mode = Some(TempMode {
        settings,
        cpu: FanControl::new(cpu_rpm, learned_cpu_rpm),
        gpu: FanControl::new(gpu_rpm, learned_gpu_rpm),
    });
    inner.log(format!(
        "Temp mode on: {start_temp}-{max_temp} °C, {min_rpm}-{max_rpm} RPM, holding {:.0}-{:.0} °C, GPU fan follows {}",
        settings.aim(),
        settings.calm_end(),
        if use_gpu_temp { "the GPU temperature" } else { "the CPU temperature" }
    ));
    inner.read_temps(&state.script);
    inner.control_step(&state.script, CONTROL_EVERY);
    if inner.temps.cpu.is_none() && inner.temps.bios.is_none() {
        inner.log("Warning: no CPU temperature reading, the fans will rise to the top speed");
    }
    Ok(())
}

/// Stops holding any speed so the BIOS curve takes over again.
#[tauri::command]
async fn set_auto(state: tauri::State<'_, FanState>) -> Result<(), String> {
    let mut inner = state.inner.lock().unwrap();
    inner.user_is_here();
    inner.release();
    inner.use_bios_curve(&state.script)
}

/// Games at 60 FPS and the screen at 60 Hz, or both as the user had them.
#[tauri::command]
async fn set_frame_limit(state: tauri::State<'_, FanState>, on: bool) -> Result<(), String> {
    let mut inner = state.inner.lock().unwrap();
    if on == inner.limit.is_on() {
        return Ok(());
    }
    if !on {
        inner.log("60 Hz limit off");
        return inner.limit.turn_off();
    }
    let warning = inner.limit.turn_on()?;
    inner.log("60 Hz limit on: games up to 60 FPS, screen at 60 Hz");
    if let Some(warning) = warning {
        inner.log(format!("Warning: only part of the 60 Hz limit is on. {warning}"));
    }
    Ok(())
}

/// The CPU turbo is off with every performance profile unless the user turns it on.
#[tauri::command]
async fn set_turbo(state: tauri::State<'_, FanState>, on: bool) -> Result<(), String> {
    let mut inner = state.inner.lock().unwrap();
    if on != inner.turbo.is_off() {
        return Ok(());
    }
    if on { inner.turbo.turn_on()? } else { inner.turbo.turn_off()? }
    inner.log(if on { "CPU turbo as Windows had it" } else { "CPU turbo off" });
    Ok(())
}

/// Refresh rates of the main screen [Hz].
#[tauri::command]
fn screen_rates() -> Vec<u32> {
    display::screen_rates()
}

/// HP thermal profile: "eco" (Quiet), "omen-eco", "balanced" or "performance". The fan mode in use
/// stays: the BIOS may drop the held speed when the profile changes, so it is
/// sent again now and at the next step.
#[tauri::command]
async fn set_power_mode(state: tauri::State<'_, FanState>, mode: String) -> Result<(), String> {
    let code = power_code(&mode).ok_or_else(|| format!("Unknown power mode: {mode}"))?;
    let mut inner = state.inner.lock().unwrap();
    inner.user_is_here();
    inner.request(&state.script, &format!("POWER {code}"))?;
    inner.power = Some(mode);
    if inner.guard.is_some() {
        // The new profile's own curve gets its chance
        inner.release();
        return inner.use_bios_curve(&state.script);
    }
    if inner.holds_fans() {
        let _ = inner.apply_held(&state.script);
        inner.last_applied = None;
    }
    Ok(())
}

#[tauri::command]
async fn set_max_fan(state: tauri::State<'_, FanState>, on: bool) -> Result<(), String> {
    let mut inner = state.inner.lock().unwrap();
    inner.user_is_here();
    inner.release();
    if !on {
        // Turning max off goes back to the BIOS curve
        return inner.use_bios_curve(&state.script);
    }
    inner.max_on = true;
    let result = inner.apply_held(&state.script);
    inner.max_on = result.is_ok();
    result
}

/// Returns the events logged since the last call.
#[tauri::command]
async fn take_log(state: tauri::State<'_, FanState>) -> Result<Vec<String>, String> {
    let mut inner = state.inner.lock().unwrap();
    Ok(inner.log.take())
}

/// Shows the log file in its folder.
#[tauri::command]
fn show_log_file(state: tauri::State<'_, FanState>) -> Result<(), String> {
    let inner = state.inner.lock().unwrap();
    let path = inner.log.path().ok_or("There is no log file")?;
    let mut command = Command::new("explorer.exe");
    #[cfg(windows)]
    command.raw_arg(format!("/select,\"{}\"", path.display()));
    command.spawn().map(|_| ()).map_err(|e| e.to_string())
}

/// Reads temperatures, runs the temperature mode, and re-sends held levels
/// before the BIOS countdown hands control back.
fn start_controller(script: PathBuf, inner: Arc<Mutex<Inner>>) {
    thread::spawn(move || {
        let mut last = Instant::now();
        loop {
            thread::sleep(CONTROL_EVERY);
            let mut inner = inner.lock().unwrap();
            // Instant keeps counting while the laptop sleeps
            let gap = last.elapsed();
            last = Instant::now();
            inner.step(&script, gap);
        }
    });
}

/// Hands the fans to the BIOS before a sleep and takes them back afterwards.
fn watch_sleep(script: PathBuf, inner: Arc<Mutex<Inner>>) {
    let state = inner.clone();
    let result = sleep::watch(move |event| {
        let mut inner = state.lock().unwrap();
        match event {
            SleepEvent::Suspend => inner.fall_asleep(&script),
            SleepEvent::Resume => inner.wake("Awake"),
        }
    });
    if let Err(e) = result {
        inner.lock().unwrap().log(format!("✗ No sleep warnings from Windows: {e}"));
    }
}

/// A second copy of the app asks the running one to show its window here. The
/// port and the words are still those of fanControl, the old name, so the two
/// never drive the fans at the same time.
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
    if inner.holds_fans() {
        let _ = inner.use_bios_curve(&state.script);
    }
    inner.release();
    if inner.limit.is_on() {
        if let Err(e) = inner.limit.turn_off() {
            inner.log(format!("✗ 60 Hz limit: {e}"));
        }
    }
    if let Err(e) = inner.turbo.turn_on() {
        inner.log(format!("✗ CPU turbo: {e}"));
    }
    inner.helper = None;
    inner.log.record("Closed");
}

fn tray() -> SystemTray {
    let menu = SystemTrayMenu::new()
        .add_item(CustomMenuItem::new("open", "Open CoreBreeze"))
        .add_native_item(SystemTrayMenuItem::Separator)
        .add_item(CustomMenuItem::new("quit", "Quit"));
    SystemTray::new().with_tooltip("CoreBreeze").with_menu(menu)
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
            let found = bundled.clone().filter(|p| p.exists());
            #[cfg(debug_assertions)]
            let found = found.or_else(|| {
                let source = concat!(env!("CARGO_MANIFEST_DIR"), "/omen-hub-but-better/FanService.ps1");
                Some(PathBuf::from(source)).filter(|p| p.exists())
            });
            let script =
                found.ok_or_else(|| format!("FanService.ps1 not found (looked in {bundled:?})"))?;
            let script = strip_verbatim_prefix(script);
            let mut inner = Inner::default();
            let folder = app.path_resolver().app_log_dir().ok_or("No folder for the log")?;
            match inner.log.open(&folder) {
                Ok(()) => {
                    inner.log.record(concat!("CoreBreeze ", env!("CARGO_PKG_VERSION"), " started"));
                    inner.log(format!("Log file: {}", folder.join("CoreBreeze.log").display()));
                }
                Err(e) => inner.log(format!("✗ No log file in {}: {e}", folder.display())),
            }
            match inner.limit.open(&folder) {
                Ok(true) => inner.log("60 Hz limit of the last session undone"),
                Ok(false) => {}
                Err(e) => inner.log(format!("✗ 60 Hz limit of the last session: {e}")),
            }
            match inner.turbo.open(&folder) {
                Ok(true) => inner.log("CPU turbo given back: the last session left it off"),
                Ok(false) => {}
                Err(e) => inner.log(format!("✗ CPU turbo of the last session: {e}")),
            }
            inner.log(format!("Using {}", script.display()));
            if !cfg!(debug_assertions) {
                let moved = std::env::current_exe()
                    .map_err(|e| e.to_string())
                    .and_then(|exe| autostart::take_over(&strip_verbatim_prefix(exe)));
                match moved {
                    Ok(true) => inner.log("Start with Windows: now opens CoreBreeze instead of fanControl"),
                    Ok(false) => {}
                    Err(e) => inner.log(format!("✗ Start with Windows is still fanControl's: {e}")),
                }
            }
            let inner = Arc::new(Mutex::new(inner));
            start_controller(script.clone(), inner.clone());
            watch_sleep(script.clone(), inner.clone());
            app.manage(FanState { script, inner });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_status,
            set_fan_speeds,
            set_temp_mode,
            set_auto,
            set_power_mode,
            set_frame_limit,
            set_turbo,
            screen_rates,
            set_max_fan,
            take_log,
            show_log_file,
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
