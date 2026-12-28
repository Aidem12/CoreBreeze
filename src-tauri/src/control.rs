//! Fan-speed arithmetic, kept free of Tauri so it can be tested on its own:
//! `rustc --edition 2021 --test src/control.rs` (the app's own test binary
//! asks for elevation, like the app).

use std::collections::VecDeque;

/// The BIOS takes fan levels in units of 100 RPM.
pub const RPM_PER_LEVEL: u32 = 100;
/// Highest level the app will send (6000 RPM). The fans top out a little
/// below this (about 5500-5800 RPM on a Victus 16); the BIOS clamps the rest.
pub const MAX_LEVEL: u32 = 60;
/// Lowest level the app sends (1000 RPM): level 0 does not stop the fans,
/// it hands them back to the BIOS (HP_FAN_SPEED_AUTOMATIC in Linux hp-wmi).
pub const MIN_LEVEL: u32 = 10;
/// Fastest the fans go in temperature mode, whatever the user's top RPM is.
pub const FULL_RPM: u32 = 5800;

// Temperature mode, from CoreSense: a slow PI control on filtered readings.
/// Where between the start and the limit the temperature is held (0-1).
const AIM: f64 = 0.65;
/// Degrees below the limit where the learned speed starts to rise. From the aim
/// up to here the curve of CONTAIN is enough.
const CALM_END: f64 = 3.0;
/// Below this many degrees under the limit the fan may be faster than needed,
/// say after a hot moment: it goes down one step and waits for the heatsink to
/// settle before the next one, so it does not swing.
const EASE_BELOW: f64 = 5.0;
/// Warming up by this much [degrees] in the last PEAK_MEMORY seconds, the last
/// step is still being felt.
const EASE_RISING: f64 = 1.0;
const EASE_EVERY: f64 = 60.0; // seconds
/// The first step after a hot moment goes this part of the way back to the
/// speed from before it, if that is more.
const EASE_BACK: f64 = 0.5;
/// Hot again this soon [s] after a step down, twice in a row: the load comes
/// and goes, and the speed is left alone for longer.
const RELAPSE: f64 = 180.0;
const RELAPSES: u32 = 2;
const RELAPSE_WAIT: f64 = 300.0;
const EASE: f64 = 100.0; // RPM per degree
const EASE_MAX: f64 = 400.0; // RPM
/// Between the start and the limit the fan never runs slower than a curve that
/// goes from the lowest speed to the user's top RPM: the speed rises on the way
/// up, not at the limit. The exponent keeps it quiet near the start.
const CONTAIN: f64 = 1.5;
/// How fast that minimum comes down [RPM per second], and how slowly for
/// RELAPSE_WAIT seconds after it had to go back up: the load comes and goes.
const CONTAIN_DOWN: f64 = 20.0;
const CONTAIN_WARY_DOWN: f64 = 4.0;
/// Having come down by this much [RPM] is enough to notice it.
const CONTAIN_DIP: f64 = 100.0;
/// Degrees above the limit over which the speed opens from the user's top RPM
/// to FULL_RPM, instead of jumping there at the limit.
const MARGIN: f64 = 8.0;
/// Highest temperature where that margin may end.
const CEILING_MAX: f64 = 98.0;
/// This hot for CRITICAL_AFTER seconds asks for full speed at once. The CPU
/// sensor only updates every 16 s: one update alone may be a brief spike.
const CRITICAL: i32 = 95;
const CRITICAL_AFTER: f64 = 18.0;
/// Median of the last readings [s]: brief spikes and odd readings are not heard.
const WINDOW: f64 = 15.0;
const SMOOTH: f64 = 4.0;
/// How long a peak is remembered [s]. The fans only slow down when the last
/// peak was cool, not in every dip between bursts of load.
const PEAK_MEMORY: f64 = 60.0;
/// This far below the aim [degrees] for COLD_AFTER seconds the load is over:
/// the old peaks are forgotten and the fans slow down faster.
const COLD: f64 = 12.0;
const COLD_AFTER: f64 = 45.0;
/// Degrees around the aim where the learned speed does not change.
const DEADBAND: f64 = 1.0;
const KP: f64 = 60.0; // RPM per degree
const KI: f64 = 1.2; // RPM per degree and second
/// How much faster it learns while above the limit.
const BOOST: f64 = 3.0;
/// Smaller corrections are not worth hearing [RPM].
const OUT_DEADBAND: f64 = 120.0;
// RPM per second
const UP: f64 = 50.0;
const DOWN: f64 = 30.0;
const COLD_DOWN: f64 = 80.0;
const IDLE_DOWN: f64 = 100.0;
const FULL_UP: f64 = 80.0;
const CRITICAL_UP: f64 = 400.0;
// A laptop that was idle has the fans slow when a game starts, and the slow
// steps above take a minute to catch up.
/// From here on, or from the start if it is higher, the fan does not stay
/// under WARM_RPM.
const WARM: i32 = 60;
const WARM_RPM: f64 = 2000.0;
/// At the limit it goes straight to HOT_RPM and continues from there.
const HOT_RPM: f64 = 3000.0;
/// Readings this long [s] count, one alone does not.
const SURE_AFTER: f64 = 4.0;
const QUICK_UP: f64 = 250.0;
/// Both fans cool the same heatsink: the GPU fan runs at least at this part of
/// the CPU fan's speed.
const HELP: f64 = 0.8;
/// Degrees below the start where the fans go back to the lowest speed.
const RELEASE: f64 = 3.0;
/// Degrees below the end of the margin where full speed ends.
const FULL_RELEASE: f64 = 4.0;
/// Without readings the speed is kept this long [s] before it rises to be safe.
const MISSING_GRACE: f64 = 10.0;
/// Time warm enough before the speed counts as learned [s], and how far below
/// the aim still counts. A load that needs the top RPM stays above the aim.
const LEARN_AFTER: f64 = 60.0;
const LEARN_NEAR: f64 = 3.0;

/// Lowest start temperature, and the least degrees between start and limit.
pub const START_MIN: i32 = 40;
pub const RANGE_MIN: i32 = 10;

// Protection in Auto: some BIOS curves (Quiet on the Victus 16) keep the fans
// at about 2400 RPM however hot the CPU gets.
/// This hot for GUARD_AFTER seconds, the app takes the fans. The CPU sensor
/// updates every 16 s, so one hot update alone does not count.
const GUARD_HOT: i32 = 78;
const GUARD_AFTER: f64 = 20.0;
/// Fans at this speed or above mean that the BIOS is already reacting.
const GUARD_BIOS_REACTS: u32 = 3000;
/// This cool for GUARD_COOL_AFTER seconds, the BIOS gets the fans back.
const GUARD_COOL: i32 = 66;
const GUARD_COOL_AFTER: f64 = 60.0;
/// Without readings for this long [s] the BIOS gets the fans back too.
const GUARD_BLIND: f64 = 30.0;
/// Range it holds, and its top speed up to the end of that range.
const GUARD_START: i32 = 58;
const GUARD_LIMIT: i32 = 78;
const GUARD_MAX_RPM: u32 = 4000;

#[derive(Clone, Copy, Debug)]
pub struct TempSettings {
    /// The fans leave `min_rpm` from here on.
    pub start_temp: i32,
    pub max_temp: i32,
    pub min_rpm: u32,
    pub max_rpm: u32,
    pub use_gpu_temp: bool,
}

impl TempSettings {
    /// Lowest temperature the control tries to hold.
    fn aim(&self) -> f64 {
        self.start_temp as f64 + AIM * (self.max_temp - self.start_temp) as f64
    }

    /// From here on the learned speed rises too.
    fn calm_end(&self) -> f64 {
        (self.max_temp as f64 - CALM_END).max(self.aim() + DEADBAND)
    }

    /// Below this the fan looks for a lower speed.
    fn ease_to(&self) -> f64 {
        (self.max_temp as f64 - EASE_BELOW).max(self.aim())
    }

    /// Where the margin above the limit ends and the fans run at full speed.
    fn ceiling(&self) -> f64 {
        (self.max_temp as f64 + MARGIN).min(CEILING_MAX)
    }

    /// Lowest speed allowed at this temperature, see CONTAIN.
    fn contain_rpm(&self, temp: f64) -> f64 {
        let (min, max, start) = (self.min_rpm as f64, self.max_rpm as f64, self.start_temp as f64);
        let way = ((temp - start) / (self.max_temp as f64 - start)).clamp(0.0, 1.0);
        min + (max - min).max(0.0) * way.powf(CONTAIN)
    }

    fn full_rpm(&self) -> f64 {
        FULL_RPM.max(self.max_rpm) as f64
    }

    /// Highest speed allowed: the user's top RPM up to the limit, then opening
    /// gradually to full speed at the ceiling.
    fn top_rpm(&self, temp: f64) -> f64 {
        let (max, limit) = (self.max_rpm as f64, self.max_temp as f64);
        let over = ((temp - limit) / (self.ceiling() - limit)).clamp(0.0, 1.0);
        max + (self.full_rpm() - max) * over
    }
}

/// Speed of the GPU fan [RPM] when the CPU fan needs `cpu_rpm`.
pub fn gpu_fan_helping(gpu_rpm: u32, cpu_rpm: u32) -> u32 {
    gpu_rpm.max((cpu_rpm as f64 * HELP) as u32)
}

pub fn rpm_to_level(rpm: u32) -> u8 {
    let level = (rpm + RPM_PER_LEVEL / 2) / RPM_PER_LEVEL;
    level.clamp(MIN_LEVEL, MAX_LEVEL) as u8
}

/// Parses the helper's temperatures; -1 (unknown) and absurd values become None.
pub fn parse_temps(reply: &str) -> Vec<Option<i32>> {
    reply
        .split_whitespace()
        .map(|v| v.parse::<i32>().ok().filter(|t| *t > 0 && *t < 125))
        .collect()
}

/// Parses load percentages; -1 (unknown) becomes None.
pub fn parse_loads(reply: &str) -> Vec<Option<i32>> {
    reply
        .split_whitespace()
        .map(|v| v.parse::<i32>().ok().filter(|l| (0..=100).contains(l)))
        .collect()
}

/// CPU speed [MHz], the fourth value of a TEMP reply.
pub fn parse_mhz(reply: &str) -> Option<i32> {
    reply.split_whitespace().nth(3)?.parse().ok().filter(|mhz| (100..10_000).contains(mhz))
}

/// HP thermal profiles of the Victus 16-d/16-e (Linux hp-wmi HP_VICTUS_THERMAL_PROFILE_*).
pub fn power_code(name: &str) -> Option<u8> {
    match name {
        // HP's Quiet: the app called it Eco up to version 3.4
        "eco" => Some(0x03),
        // The Eco of OMEN Gaming Hub is Balanced for the BIOS; the rest of it
        // is the 60 Hz limit. Turning the turbo off is this app's (turbo.rs)
        "omen-eco" | "balanced" => Some(0x00),
        "performance" => Some(0x01),
        _ => None,
    }
}

/// Temperature mode of one fan. Instead of following a fixed curve, it learns
/// the speed (`hold`) that keeps the chip at the aim and stays there.
pub struct FanControl {
    /// Seconds of control so far.
    now: f64,
    readings: VecDeque<(f64, i32)>,
    smooth: Option<f64>,
    peaks: VecDeque<(f64, f64)>,
    missing: f64,
    /// Time the readings have been critical.
    critical: f64,
    /// Time the temperature has been far below the aim.
    cold: f64,
    /// Time the readings have been at the limit, and warm.
    at_limit: f64,
    warm: f64,
    /// Whether it hurries at first and looks for lower speeds later; the
    /// protection in Auto does not.
    quick: bool,
    /// The fan does not go under WARM_RPM.
    warm_floor: bool,
    /// Time since the last step down.
    eased: f64,
    /// Lowest speed allowed by the curve of CONTAIN, falling slowly; the last
    /// speed it rose to, and the time since it had to go back up.
    contained: f64,
    contained_top: f64,
    since_dip: f64,
    /// Speed held when the last hot moment began, until the first step down.
    before_heat: Option<f64>,
    /// Hot moments in a row that came soon after a step down.
    relapses: u32,
    /// Warm enough to control; otherwise the fan stays at the lowest speed.
    engaged: bool,
    full: bool,
    rpm: f64,
    hold: Option<f64>,
    learned: Option<f64>,
    /// Time the peaks have been near the aim or above it.
    steady: f64,
}

impl FanControl {
    /// `rpm`: what the fan is doing now, so taking over is not heard.
    /// `learned`: the speed that held the aim last time, if known.
    pub fn new(rpm: u32, learned: Option<u32>) -> Self {
        FanControl {
            now: 0.0,
            readings: VecDeque::new(),
            smooth: None,
            peaks: VecDeque::new(),
            missing: 0.0,
            critical: 0.0,
            cold: 0.0,
            at_limit: 0.0,
            warm: 0.0,
            quick: true,
            warm_floor: false,
            eased: RELAPSE,
            contained: 0.0,
            contained_top: 0.0,
            since_dip: RELAPSE_WAIT,
            before_heat: None,
            relapses: 0,
            engaged: false,
            full: false,
            rpm: rpm as f64,
            hold: None,
            learned: learned.map(f64::from),
            steady: 0.0,
        }
    }

    /// Speed that holds the aim, once a load has lasted for a while.
    pub fn learned(&self) -> Option<u32> {
        self.learned.map(|rpm| (rpm / 100.0).round() as u32 * 100)
    }

    /// Next speed [RPM], `dt` seconds after the previous one.
    pub fn step(&mut self, temp: Option<i32>, s: &TempSettings, dt: f64) -> u32 {
        let dt = dt.clamp(0.5, 8.0);
        self.now += dt;
        let (min, max) = (s.min_rpm as f64, s.max_rpm as f64);

        let Some(reading) = temp else {
            self.missing += dt;
            if self.missing > MISSING_GRACE && self.rpm < max {
                self.rpm = (self.rpm + UP * dt).min(max);
            }
            return self.rpm.round() as u32;
        };
        self.missing = 0.0;
        let (temp, mut peak) = self.filter(reading, dt);

        self.cold = if temp <= s.aim() - COLD { self.cold + dt } else { 0.0 };
        let cold = self.cold >= COLD_AFTER;
        if cold {
            self.peaks.retain(|(t, _)| *t > self.now - COLD_AFTER);
            peak = self.peaks.iter().fold(temp, |max, p| max.max(p.1));
        }

        let critical = CRITICAL.max(s.ceiling() as i32);
        self.critical = if reading >= critical { self.critical + dt } else { 0.0 };
        let urgent = self.critical >= CRITICAL_AFTER;
        if temp >= s.ceiling() || urgent {
            self.full = true;
        } else if temp < s.ceiling() - FULL_RELEASE && reading < critical {
            self.full = false;
        }

        let start = s.start_temp as f64;
        if !self.engaged && temp >= start {
            self.engaged = true;
            self.hold = self.learned.or(self.hold);
        } else if peak < start - RELEASE {
            self.engaged = false;
            self.contained = 0.0;
            self.contained_top = 0.0;
        }

        let warm = WARM.max(s.start_temp);
        self.warm = if reading >= warm { self.warm + dt } else { 0.0 };
        if self.quick && self.warm >= SURE_AFTER {
            self.warm_floor = true;
        } else if peak < warm as f64 - RELEASE {
            self.warm_floor = false;
        }
        self.at_limit = if reading >= s.max_temp { self.at_limit + dt } else { 0.0 };
        let hot = self.quick && self.at_limit >= SURE_AFTER;
        let floor = match (hot, self.warm_floor) {
            (true, _) => HOT_RPM.min(max),
            (_, true) => WARM_RPM.min(max),
            _ => min,
        };
        if hot {
            self.engaged = true;
            self.hold = Some(self.hold.unwrap_or(self.rpm).max(floor));
        }

        let (want, up, down) = if self.full {
            (s.full_rpm(), if urgent { CRITICAL_UP } else { FULL_UP }, DOWN)
        } else if self.engaged {
            (self.wanted(temp, peak, s, dt), UP, if cold { COLD_DOWN } else { DOWN })
        } else {
            (min, UP, IDLE_DOWN)
        };
        let want = want.max(floor).clamp(min, s.full_rpm());
        let up = if self.rpm < floor { up.max(QUICK_UP.min((floor - self.rpm) / dt)) } else { up };
        if (want - self.rpm).abs() > OUT_DEADBAND || self.full || !self.engaged || self.rpm < floor {
            self.rpm += (want - self.rpm).clamp(-down * dt, up * dt);
        }
        self.learn(peak, s, dt);
        self.rpm.round() as u32
    }

    /// Filtered temperature and its peak in the last PEAK_MEMORY seconds.
    fn filter(&mut self, reading: i32, dt: f64) -> (f64, f64) {
        let now = self.now;
        self.readings.push_back((now, reading));
        self.readings.retain(|(t, _)| *t > now - WINDOW);
        let mut sorted: Vec<i32> = self.readings.iter().map(|r| r.1).collect();
        sorted.sort_unstable();
        let median = sorted[sorted.len() / 2] as f64;
        let previous = self.smooth.unwrap_or(median);
        let temp = previous + (median - previous) * (1.0 - (-dt / SMOOTH).exp());
        self.smooth = Some(temp);

        self.peaks.push_back((now, temp));
        self.peaks.retain(|(t, _)| *t > now - PEAK_MEMORY);
        (temp, self.peaks.iter().fold(temp, |max, p| max.max(p.1)))
    }

    /// The speed asked for while engaged; moves the learned speed.
    fn wanted(&mut self, temp: f64, peak: f64, s: &TempSettings, dt: f64) -> f64 {
        let (min, aim, limit) = (s.min_rpm as f64, s.aim(), s.max_temp as f64);
        let mut top = s.top_rpm(temp);
        // Below the aim the last peak counts: a dip does not slow the fans down.
        // From there to the end of the calm part nothing pushes the speed up.
        let error = if temp < aim {
            (peak - aim + DEADBAND).min(0.0)
        } else {
            (temp - s.calm_end()).max(0.0)
        };

        let mut hold = self.hold.unwrap_or(self.rpm).clamp(min, top);
        let mut want = hold + KP * error;
        // No learning past the ends of the range: it would have to be undone later
        let at_end = (want >= top && error > 0.0) || (want <= min && error < 0.0);
        if !at_end {
            hold += KI * error * dt * if temp > limit { BOOST } else { 1.0 };
        }
        // Without this, the speed of a hot moment would stay for good
        if temp > s.calm_end() && self.before_heat.is_none() {
            self.before_heat = Some(hold);
            self.relapses = if self.eased < RELAPSE { self.relapses + 1 } else { 0 };
        }
        if self.quick {
            self.contain(s.contain_rpm(peak), dt);
        }
        self.eased += dt;
        let wait = if self.relapses >= RELAPSES { RELAPSE_WAIT } else { EASE_EVERY };
        let spare = s.ease_to() - peak;
        let rising = self.peaks.front().is_some_and(|(_, first)| temp > first + EASE_RISING);
        if self.quick && spare >= 1.0 && !rising && self.now >= PEAK_MEMORY && self.eased >= wait {
            self.eased = 0.0;
            let back = self.before_heat.take().map_or(0.0, |before| (hold - before) * EASE_BACK);
            hold = (hold - (EASE * spare).min(EASE_MAX).max(back)).max(min);
            want = hold + KP * error;
        }
        self.hold = Some(hold);

        // Near the start there is little to cool: open up on the way to the aim
        let warmest = temp.max(peak);
        if warmest < aim {
            let start = s.start_temp as f64;
            top = min + (top - min) * ((warmest - start) / (aim - start)).max(0.0);
        }
        want = want.min(top);
        if temp > limit && want < top {
            // The hotter, the less it waits for the learned speed
            want += (top - want) * ((temp - limit) / (s.ceiling() - limit)).min(1.0);
        }
        want.max(self.contained)
    }

    /// Moves the minimum of CONTAIN towards `rpm`: up at once, down slowly.
    fn contain(&mut self, rpm: f64, dt: f64) {
        self.since_dip += dt;
        if rpm > self.contained {
            if self.contained_top - self.contained >= CONTAIN_DIP {
                self.since_dip = 0.0;
            }
            self.contained = rpm;
            self.contained_top = rpm;
            return;
        }
        let down = if self.cold >= COLD_AFTER {
            COLD_DOWN
        } else if self.since_dip < RELAPSE_WAIT {
            CONTAIN_WARY_DOWN
        } else {
            CONTAIN_DOWN
        };
        self.contained = rpm.max(self.contained - down * dt);
    }

    fn learn(&mut self, peak: f64, s: &TempSettings, dt: f64) {
        let warm = self.engaged && peak >= s.aim() - LEARN_NEAR;
        self.steady = if warm { self.steady + dt } else { 0.0 };
        if self.steady >= LEARN_AFTER {
            self.learned = self.hold.map(|rpm| rpm.min(s.max_rpm as f64));
        }
    }
}

/// Tells when Auto needs help: hot for a while.
#[derive(Default)]
pub struct HeatWatch {
    hot: f64,
}

impl HeatWatch {
    /// `cpu` and `gpu` [degrees], `dt` seconds after the previous call.
    pub fn step(&mut self, cpu: Option<i32>, gpu: Option<i32>, dt: f64) -> bool {
        let hot = [cpu, gpu].iter().flatten().any(|t| *t >= GUARD_HOT);
        self.hot = if hot { self.hot + dt.clamp(0.5, 8.0) } else { 0.0 };
        self.hot >= GUARD_AFTER
    }
}

/// Protection in Auto: drives the fans from the speed the BIOS had them at,
/// never slower, until the laptop is cool again.
pub struct Guard {
    fans: [(FanControl, TempSettings); 2],
    cool: f64,
    missing: f64,
}

impl Guard {
    /// Takes the fans over from the BIOS (speeds of the CPU and GPU fans), or
    /// None if the BIOS is already speeding them up.
    pub fn new(cpu_rpm: u32, gpu_rpm: u32) -> Option<Self> {
        if cpu_rpm.max(gpu_rpm) >= GUARD_BIOS_REACTS {
            return None;
        }
        let fan = |rpm: u32| {
            let settings = TempSettings {
                start_temp: GUARD_START,
                max_temp: GUARD_LIMIT,
                min_rpm: rpm.max(MIN_LEVEL * RPM_PER_LEVEL),
                max_rpm: GUARD_MAX_RPM,
                use_gpu_temp: true,
            };
            (FanControl { quick: false, ..FanControl::new(settings.min_rpm, None) }, settings)
        };
        Some(Guard { fans: [fan(cpu_rpm), fan(gpu_rpm)], cool: 0.0, missing: 0.0 })
    }

    /// Next speeds (CPU, GPU) [RPM]; None hands the fans back to the BIOS.
    pub fn step(&mut self, cpu: Option<i32>, gpu: Option<i32>, dt: f64) -> Option<(u32, u32)> {
        let dt = dt.clamp(0.5, 8.0);
        self.missing = if cpu.is_none() { self.missing + dt } else { 0.0 };
        let cool = [cpu, gpu].iter().flatten().all(|t| *t <= GUARD_COOL);
        self.cool = if cool && cpu.is_some() { self.cool + dt } else { 0.0 };
        if self.missing >= GUARD_BLIND || self.cool >= GUARD_COOL_AFTER {
            return None;
        }
        // Without an NVIDIA reading the GPU fan follows the CPU
        let temps = [cpu, gpu.or(cpu)];
        let [cpu_rpm, gpu_rpm] = std::array::from_fn(|i| {
            let (control, settings) = &mut self.fans[i];
            control.step(temps[i], settings, dt)
        });
        Some((cpu_rpm, gpu_rpm))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: TempSettings =
        TempSettings { start_temp: 60, max_temp: 80, min_rpm: 2000, max_rpm: 5000, use_gpu_temp: true };
    const DT: f64 = 2.5;

    /// Simple laptop: chip and heatsink, a fan that takes a few seconds, and a
    /// sensor that updates every 16 s like the one of the Victus 16.
    struct Plant { chip: f64, sink: f64, rpm: f64, sensor: i32, time: f64 }

    impl Plant {
        fn new() -> Self {
            Plant { chip: 45.0, sink: 45.0, rpm: 2000.0, sensor: 45, time: 0.0 }
        }

        fn run(&mut self, watts: f64, rpm: u32) -> i32 {
            for _ in 0..25 {
                let to_air = 0.12 + 164.0 * self.rpm.max(800.0).powf(-0.8);
                let flow = (self.chip - self.sink) / 0.35;
                self.chip += (watts - flow) / 12.0 * 0.1;
                self.sink += (flow - (self.sink - 27.0) / to_air) / 200.0 * 0.1;
                self.rpm += (rpm as f64 - self.rpm) / 3.0 * 0.1;
                self.time += 0.1;
                if self.time >= 16.0 {
                    self.time = 0.0;
                    self.sensor = self.chip.round() as i32;
                }
            }
            self.sensor
        }
    }

    /// Runs a load and returns (chip temperature, speed) of every step.
    fn play(control: &mut FanControl, seconds: u32, watts: impl Fn(f64) -> f64) -> Vec<(f64, u32)> {
        let mut plant = Plant::new();
        let mut rpm = 2000;
        (0..(seconds as f64 / DT) as u32)
            .map(|i| {
                let sensor = plant.run(watts(i as f64 * DT), rpm);
                rpm = control.step(Some(sensor), &S, DT);
                (plant.chip, rpm)
            })
            .collect()
    }

    fn hold(control: &mut FanControl, temp: Option<i32>, seconds: u32) -> u32 {
        (0..(seconds as f64 / DT) as u32).map(|_| control.step(temp, &S, DT)).last().unwrap()
    }

    fn spread(run: &[(f64, u32)]) -> u32 {
        run.iter().map(|r| r.1).max().unwrap() - run.iter().map(|r| r.1).min().unwrap()
    }

    #[test]
    fn steady_load_settles_inside_the_range() {
        let run = play(&mut FanControl::new(2000, None), 1500, |_| 65.0);
        let last = &run[400..];
        assert!(last.iter().all(|r| r.0 > 60.0 && r.0 < 80.0), "{last:?}");
        assert!(spread(last) <= 300, "spread {}", spread(last));
    }

    #[test]
    fn bursts_of_load_do_not_swing_the_fans() {
        let run = play(&mut FanControl::new(2000, None), 1800, |t| if t % 70.0 < 30.0 { 90.0 } else { 25.0 });
        assert!(spread(&run[320..]) < 1000, "spread {}", spread(&run[320..]));
        assert!(run[320..].iter().all(|r| r.1 < 5400));
    }

    #[test]
    fn passing_the_limit_opens_gradually() {
        assert_eq!(S.top_rpm(80.0), 5000.0);
        assert_eq!(S.top_rpm(84.0), 5400.0);
        assert_eq!(S.top_rpm(88.0), FULL_RPM as f64);
        // One step at the old trigger point (1 degree over) is a small one
        let mut control = FanControl::new(3000, None);
        assert!(control.step(Some(81), &S, DT) <= 3000 + (UP * DT) as u32);
    }

    #[test]
    fn a_single_odd_reading_is_ignored() {
        let mut control = FanControl::new(2000, None);
        hold(&mut control, Some(55), 60);
        assert_eq!(control.step(Some(97), &S, DT), 2000);
        assert_eq!(hold(&mut control, Some(55), 30), 2000);
    }

    #[test]
    fn lasting_heat_reaches_full_speed() {
        assert_eq!(hold(&mut FanControl::new(2000, None), Some(97), 40), FULL_RPM);
        assert_eq!(hold(&mut FanControl::new(2000, None), Some(89), 120), FULL_RPM);
        // With the limit at its highest, too
        let high = TempSettings { start_temp: 75, max_temp: 95, ..S };
        let mut control = FanControl::new(2000, None);
        let rpm = (0..60).map(|_| control.step(Some(99), &high, DT)).last();
        assert_eq!(rpm, Some(FULL_RPM));
    }

    #[test]
    fn missing_readings_keep_the_speed_then_rise() {
        let mut control = FanControl::new(3000, None);
        assert_eq!(hold(&mut control, None, 10), 3000);
        assert_eq!(hold(&mut control, None, 60), S.max_rpm);
    }

    #[test]
    fn starts_from_the_real_speed_and_calms_down_when_cool() {
        let mut control = FanControl::new(5800, None);
        assert_eq!(control.step(Some(45), &S, DT), 5550);
        assert_eq!(hold(&mut control, Some(45), 60), S.min_rpm);
    }

    #[test]
    fn the_learned_speed_avoids_the_first_overshoot() {
        let game = |t: f64| if t < 200.0 { 14.0 } else { 78.0 };
        let hottest = |run: &[(f64, u32)]| run.iter().map(|r| r.0).fold(0.0, f64::max);
        let mut first = FanControl::new(2000, None);
        let cold = hottest(&play(&mut first, 1500, game));
        let learned = first.learned().expect("a steady game is learned");
        let warm = hottest(&play(&mut FanControl::new(2000, Some(learned)), 1500, game));
        // The curve already keeps the first game under the limit
        assert!(cold < 79.0 && warm < cold + 0.1, "{warm} vs {cold}");
    }

    #[test]
    fn below_the_limit_the_speed_does_not_run_away() {
        // 2026-12-27, range 55-75: at 72 degrees it went from 3500 to 4700 RPM.
        // Now it stops at the curve, however long it lasts
        let s = TempSettings { start_temp: 55, max_temp: 75, min_rpm: 1000, max_rpm: 5000, use_gpu_temp: true };
        let mut control = FanControl::new(3500, None);
        let rpm = (0..400).map(|_| control.step(Some(72), &s, DT)).last();
        assert!((3900..=4200).contains(&rpm.unwrap()), "{rpm:?}");
        let rpm = (0..100).map(|_| control.step(Some(76), &s, DT)).last();
        assert!(rpm > Some(4000), "{rpm:?}");
    }

    #[test]
    fn a_game_starting_does_not_find_the_fans_slow() {
        // 2026-12-27 04:52, range 55-80: 1100 RPM at 71 degrees, then 88 and 96.
        // 30 s after the first hot reading it was still at 2500 RPM.
        let s = TempSettings { start_temp: 55, max_temp: 80, min_rpm: 1000, max_rpm: 5000, use_gpu_temp: true };
        let mut control = FanControl::new(1100, None);
        for _ in 0..60 { control.step(Some(58), &s, DT); }
        assert!(control.step(Some(58), &s, DT) <= 1100); // still silent when idle
        for _ in 0..8 { control.step(Some(71), &s, DT); }
        assert!(control.rpm >= 2000.0, "{}", control.rpm);
        let run: Vec<u32> = (0..15).map(|i| control.step(Some(if i < 8 { 88 } else { 96 }), &s, DT)).collect();
        assert!(run[5] >= 3000 && run[14] > 4000, "{run:?}");
        // One odd reading is still ignored
        let mut control = FanControl::new(1000, None);
        for _ in 0..30 { control.step(Some(50), &s, DT); }
        assert_eq!(control.step(Some(90), &s, DT), 1000);
        assert_eq!((0..5).map(|_| control.step(Some(50), &s, DT)).max(), Some(1000));
    }

    #[test]
    fn the_gpu_fan_helps_the_cpu_fan() {
        assert_eq!(gpu_fan_helping(1000, 5000), 4000);
        assert_eq!(gpu_fan_helping(3000, 2000), 3000);
        assert_eq!(rpm_to_level(gpu_fan_helping(1000, 1000)), 10);
    }

    #[test]
    fn slows_down_soon_when_the_load_is_over() {
        // 2026-12-27, range 55-80: 4900 RPM for a minute at 53-59 degrees
        let s = TempSettings { start_temp: 55, max_temp: 80, min_rpm: 1000, max_rpm: 5000, use_gpu_temp: true };
        let mut control = FanControl::new(4900, None);
        for _ in 0..60 { control.step(Some(74), &s, DT); }
        let run: Vec<u32> = (0..36).map(|_| control.step(Some(58), &s, DT)).collect();
        assert!(run[35] <= 2600, "{run:?}"); // after 90 s
    }

    /// The user's range on 2026-12-27.
    const U: TempSettings =
        TempSettings { start_temp: 55, max_temp: 80, min_rpm: 1000, max_rpm: 5000, use_gpu_temp: true };

    fn simulate(rpm: u32, seconds: u32, watts: impl Fn(f64) -> f64) -> Vec<(f64, u32)> {
        let (mut control, mut plant, mut rpm) = (FanControl::new(rpm, None), Plant::new(), rpm);
        (0..(seconds as f64 / DT) as u32)
            .map(|i| {
                let sensor = plant.run(watts(i as f64 * DT), rpm);
                rpm = control.step(Some(sensor), &U, DT);
                (plant.chip, rpm)
            })
            .collect()
    }

    #[test]
    fn the_speed_of_a_hot_moment_does_not_stay() {
        // 2026-12-27 11:03: 5100 RPM at 83 degrees, and still 5000 RPM two
        // minutes after it was at 66-74 again
        let mut control = FanControl::new(3300, Some(3300));
        let mut after = |temp, seconds| {
            (0..(seconds as f64 / DT) as u32).map(|_| control.step(Some(temp), &U, DT)).last().unwrap()
        };
        for (temp, seconds) in [(71, 60), (75, 32), (78, 10), (82, 16), (83, 34)] { after(temp, seconds); }
        assert!(after(82, 60) > 5000);
        for (temp, seconds) in [(80, 32), (74, 32), (72, 32), (66, 10)] { after(temp, seconds); }
        assert!(after(68, 60) < 4000);
        assert!(after(68, 60) < 3500);
    }

    #[test]
    fn after_the_heat_it_settles_on_a_lower_speed() {
        let run = simulate(3300, 2400, |t| if (600.0..900.0).contains(&t) { 92.0 } else { 62.0 });
        let last = &run[600..];
        assert!(last.iter().all(|r| r.0 < 74.0 && r.1 < 3300), "{last:?}");
        assert!(spread(last) <= 150, "spread {}", spread(last));
    }

    #[test]
    fn a_game_that_warms_up_slowly_is_contained_before_the_limit() {
        // 2026-12-27 23:09-23:53: 2000 RPM all the way from 71 to 79 degrees,
        // then 85 degrees and 4600 RPM
        assert!((2800..3100).contains(&(U.contain_rpm(71.0) as u32)));
        let game = |t: f64| if t < 120.0 { 15.0 } else { (50.0 + (t - 120.0) / 107.0).min(64.0) };
        let run = simulate(1100, 3000, game);
        assert!(run.iter().all(|r| r.0 < 75.0 && r.1 < 3700), "{run:?}");
        // The speed goes up with the temperature, without sudden jumps
        assert!(run[80..].windows(2).all(|r| r[1].1.abs_diff(r[0].1) <= 130), "{run:?}");
    }

    #[test]
    fn a_load_that_comes_and_goes_does_not_swing_the_fans() {
        let run = simulate(2000, 2400, |t| if t % 120.0 < 60.0 { 85.0 } else { 35.0 });
        assert!(spread(&run[480..]) <= 600, "spread {}", spread(&run[480..]));
        assert!(run[480..].iter().all(|r| r.0 < 82.0));
    }

    /// Auto with a BIOS that leaves the fans at 2350 RPM. Returns the hottest
    /// chip and the speed at the end, and how often the app took the fans.
    fn auto(seconds: u32, watts: impl Fn(f64) -> f64) -> (f64, u32, u32) {
        let (mut plant, mut watch) = (Plant::new(), HeatWatch::default());
        let mut guard: Option<Guard> = None;
        let (mut rpm, mut times, mut hottest) = (2350, 0, 0.0);
        let steps = (seconds as f64 / DT) as u32;
        for i in 0..steps {
            let sensor = Some(plant.run(watts(i as f64 * DT), rpm));
            if guard.is_none() && watch.step(sensor, Some(57), DT) {
                guard = Guard::new(rpm, 2500);
                watch = HeatWatch::default();
                times += 1;
            }
            rpm = match guard.as_mut().map(|g| g.step(sensor, Some(57), DT)) {
                Some(Some((cpu, _))) => cpu,
                _ => { guard = None; 2350 }
            };
            assert!(rpm >= 2350);
            if i > steps / 2 { hottest = f64::max(hottest, plant.chip); }
        }
        (hottest, rpm, times)
    }

    #[test]
    fn auto_gets_help_when_the_bios_does_not_react() {
        // Would stay at 83 degrees with the BIOS speed
        let (hottest, rpm, times) = auto(1800, |_| 70.0);
        assert!(hottest < 79.0, "{hottest} at {rpm} RPM");
        assert_eq!(times, 1);
        assert!(rpm < 4000, "{rpm}");
        // Cool again: the BIOS gets the fans back
        assert_eq!(auto(1800, |t| if t < 900.0 { 70.0 } else { 25.0 }).1, 2350);
        // Light work never needs it
        assert_eq!(auto(1800, |_| 50.0).2, 0);
    }

    #[test]
    fn auto_is_left_alone_when_the_bios_reacts_or_the_sensor_is_lost() {
        assert!(Guard::new(3200, 2500).is_none());
        let mut watch = HeatWatch::default();
        assert!(!(0..100).any(|_| watch.step(None, None, DT)));
        assert!(!(0..6).any(|_| watch.step(Some(85), None, DT))); // one sensor update
        let mut guard = Guard::new(2400, 2600).unwrap();
        assert!(guard.step(None, Some(57), DT).is_some());
        assert!((0..20).any(|_| guard.step(None, Some(57), DT).is_none()));
    }

    #[test]
    fn replies_parse_with_unknowns() {
        assert_eq!(parse_temps("54 -1"), vec![Some(54), None]);
        assert_eq!(rpm_to_level(2950), 30);
        assert_eq!(rpm_to_level(9000), MAX_LEVEL as u8);
        assert_eq!(rpm_to_level(0), MIN_LEVEL as u8);
        assert_eq!(parse_loads("54 0 -1"), vec![Some(54), Some(0), None]);
        assert_eq!(parse_mhz("54 50 20 3415"), Some(3415));
        assert_eq!(parse_mhz("54 50 20 -1"), None);
        assert_eq!(parse_mhz("54 50 20"), None);
        assert_eq!(power_code("eco"), Some(3));
        assert_eq!(power_code("omen-eco"), power_code("balanced"));
        assert_eq!(power_code("turbo"), None);
    }
}
