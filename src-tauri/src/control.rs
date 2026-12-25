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
const IDLE_DOWN: f64 = 100.0;
const FULL_UP: f64 = 80.0;
const CRITICAL_UP: f64 = 400.0;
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
    /// Temperature the control tries to hold.
    pub fn aim(&self) -> f64 {
        self.start_temp as f64 + AIM * (self.max_temp - self.start_temp) as f64
    }

    /// Where the margin above the limit ends and the fans run at full speed.
    fn ceiling(&self) -> f64 {
        (self.max_temp as f64 + MARGIN).min(CEILING_MAX)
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
        "eco" => Some(0x03),
        "balanced" => Some(0x00),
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
        let (temp, peak) = self.filter(reading, dt);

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
        }

        let (want, up, down) = if self.full {
            (s.full_rpm(), if urgent { CRITICAL_UP } else { FULL_UP }, DOWN)
        } else if self.engaged {
            (self.wanted(temp, peak, s, dt), UP, DOWN)
        } else {
            (min, UP, IDLE_DOWN)
        };
        let want = want.clamp(min, s.full_rpm());
        if (want - self.rpm).abs() > OUT_DEADBAND || self.full || !self.engaged {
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
        let error = if temp < aim { (peak - aim).min(0.0) } else { temp - aim };
        let error = error.signum() * (error.abs() - DEADBAND).max(0.0);

        let mut hold = self.hold.unwrap_or(self.rpm).clamp(min, top);
        let mut want = hold + KP * error;
        // No learning past the ends of the range: it would have to be undone later
        let at_end = (want >= top && error > 0.0) || (want <= min && error < 0.0);
        if !at_end {
            hold += KI * error * dt * if temp > limit { BOOST } else { 1.0 };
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
        want
    }

    fn learn(&mut self, peak: f64, s: &TempSettings, dt: f64) {
        let warm = self.engaged && peak >= s.aim() - LEARN_NEAR;
        self.steady = if warm { self.steady + dt } else { 0.0 };
        if self.steady >= LEARN_AFTER {
            self.learned = self.hold.map(|rpm| rpm.min(s.max_rpm as f64));
        }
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
        assert!(warm < cold - 2.0, "{warm} vs {cold}");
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
        assert_eq!(power_code("turbo"), None);
    }
}
