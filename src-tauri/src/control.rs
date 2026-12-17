//! Fan-speed arithmetic, kept free of Tauri so it can be tested on its own:
//! `rustc --edition 2021 --test src/control.rs` (the app's own test binary
//! asks for elevation, like the app).

/// The BIOS takes fan levels in units of 100 RPM.
pub const RPM_PER_LEVEL: u32 = 100;
/// Highest level the app will send (6000 RPM). The fans top out a little
/// below this (about 5500-5800 RPM on a Victus 16); the BIOS clamps the rest.
pub const MAX_LEVEL: u32 = 60;
/// Lowest level the app sends (1000 RPM): level 0 does not stop the fans,
/// it hands them back to the BIOS (HP_FAN_SPEED_AUTOMATIC in Linux hp-wmi).
pub const MIN_LEVEL: u32 = 10;
/// In temperature mode the fans start rising this many degrees below the limit.
pub const RAMP_DEGREES: i32 = 20;
/// Speed above the limit: full speed, whatever the user's top RPM is.
pub const FULL_RPM: u32 = 5800;
/// Fans slow down at most this much per control step, so they do not pump.
pub const STEP_DOWN_RPM: u32 = 200;

#[derive(Clone, Copy, Debug)]
pub struct TempSettings {
    pub max_temp: i32,
    pub min_rpm: u32,
    pub max_rpm: u32,
    pub use_gpu_temp: bool,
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

/// HP thermal profiles of the Victus 16-d/16-e (Linux hp-wmi HP_VICTUS_THERMAL_PROFILE_*).
pub fn power_code(name: &str) -> Option<u8> {
    match name {
        "eco" => Some(0x03),
        "balanced" => Some(0x00),
        "performance" => Some(0x01),
        _ => None,
    }
}

/// Fan speed for a temperature: the minimum until RAMP_DEGREES below the
/// limit, rising in a straight line to the top speed at the limit, and full
/// speed past it. With no reading the fans run at the top speed to be safe.
pub fn curve_rpm(temp: Option<i32>, s: &TempSettings) -> u32 {
    let Some(t) = temp else { return s.max_rpm };
    let start = s.max_temp - RAMP_DEGREES;
    if t <= start {
        s.min_rpm
    } else if t > s.max_temp {
        FULL_RPM.max(s.max_rpm)
    } else {
        let span = (s.max_rpm - s.min_rpm) as i32;
        s.min_rpm + (span * (t - start) / RAMP_DEGREES) as u32
    }
}

/// Rises at once, falls by at most STEP_DOWN_RPM per step.
pub fn smooth(previous: Option<u32>, wanted: u32) -> u32 {
    match previous {
        Some(prev) if wanted < prev => wanted.max(prev.saturating_sub(STEP_DOWN_RPM)),
        _ => wanted,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: TempSettings = TempSettings { max_temp: 80, min_rpm: 2000, max_rpm: 5000, use_gpu_temp: true };

    #[test]
    fn curve_follows_the_ramp() {
        assert_eq!(curve_rpm(Some(40), &S), 2000);
        assert_eq!(curve_rpm(Some(60), &S), 2000);
        assert_eq!(curve_rpm(Some(70), &S), 3500);
        assert_eq!(curve_rpm(Some(80), &S), 5000);
        assert_eq!(curve_rpm(Some(81), &S), FULL_RPM);
        assert_eq!(curve_rpm(None, &S), 5000);
    }

    #[test]
    fn smoothing_rises_fast_and_falls_slowly() {
        assert_eq!(smooth(Some(2000), 4000), 4000);
        assert_eq!(smooth(Some(4000), 2000), 3800);
        assert_eq!(smooth(None, 2500), 2500);
    }

    #[test]
    fn temperatures_parse_with_unknowns() {
        assert_eq!(parse_temps("54 -1"), vec![Some(54), None]);
        assert_eq!(rpm_to_level(2950), 30);
        assert_eq!(rpm_to_level(9000), MAX_LEVEL as u8);
        assert_eq!(rpm_to_level(0), MIN_LEVEL as u8);
        assert_eq!(parse_loads("54 0 -1"), vec![Some(54), Some(0), None]);
        assert_eq!(power_code("eco"), Some(3));
        assert_eq!(power_code("turbo"), None);
    }
}
