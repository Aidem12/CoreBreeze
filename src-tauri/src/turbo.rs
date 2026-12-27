//! The CPU turbo, switched in the Windows power plan: without it the CPU stays
//! near its base speed and much cooler. What the plan had before is kept in a
//! file, to put it back even if the app was killed.

use std::fs;
use std::path::{Path, PathBuf};
use std::ptr::null_mut;

use windows_sys::core::GUID;
use windows_sys::Win32::System::Memory::LocalFree;
use windows_sys::Win32::System::Power::*;

/// Processor power management.
const PROCESSOR: GUID = GUID::from_u128(0x54533251_82be_4824_96c1_47b60b740d00);
/// Processor performance boost mode: 0 is off.
const BOOST: GUID = GUID::from_u128(0xbe337238_0d82_4146_a960_4f3749d470c7);
const OFF: Boost = Boost { plugged: 0, battery: 0 };

#[derive(Clone, Copy, Debug, PartialEq)]
struct Boost {
    plugged: u32,
    battery: u32,
}

#[derive(Default)]
pub struct Turbo {
    off: bool,
    file: Option<PathBuf>,
    /// The plan the app changed and what it had.
    previous: Option<(u128, Boost)>,
}

impl Turbo {
    pub fn is_off(&self) -> bool {
        self.off
    }

    /// Gives back the turbo if a copy of the app that did not close properly
    /// left it off. True if there was one.
    pub fn open(&mut self, folder: &Path) -> Result<bool, String> {
        let file = folder.join("turbo.txt");
        let left = fs::read_to_string(&file).ok();
        self.file = Some(file);
        let Some(left) = left else { return Ok(false) };
        self.previous = parse(&left);
        if self.previous.is_none() {
            self.forget();
            return Err(format!("Unreadable note: {left:?}"));
        }
        self.turn_on().map(|_| true)
    }

    pub fn turn_off(&mut self) -> Result<(), String> {
        if self.off {
            return Ok(());
        }
        let plan = active_plan()?;
        let before = read_boost(plan)?;
        if before != OFF {
            let file = self.file.as_ref().ok_or("No folder to remember the turbo setting")?;
            fs::write(file, note(plan, before))
                .map_err(|e| format!("Could not remember the turbo setting: {e}"))?;
            self.previous = Some((plan, before));
            if let Err(e) = write_boost(plan, OFF) {
                let _ = self.turn_on(); // it may be half done
                return Err(e);
            }
        }
        self.off = true;
        Ok(())
    }

    pub fn turn_on(&mut self) -> Result<(), String> {
        if let Some((plan, before)) = self.previous {
            let now = read_boost(plan)?;
            // A value the user changed meanwhile is theirs
            write_boost(plan, Boost {
                plugged: if now.plugged == 0 { before.plugged } else { now.plugged },
                battery: if now.battery == 0 { before.battery } else { now.battery },
            })?;
        }
        self.off = false;
        self.forget();
        Ok(())
    }

    fn forget(&mut self) {
        self.previous = None;
        if let Some(file) = &self.file {
            let _ = fs::remove_file(file);
        }
    }
}

fn note(plan: u128, boost: Boost) -> String {
    format!("{plan:032x} {} {}", boost.plugged, boost.battery)
}

fn parse(note: &str) -> Option<(u128, Boost)> {
    let mut parts = note.split_whitespace();
    let plan = u128::from_str_radix(parts.next()?, 16).ok()?;
    let plugged = parts.next()?.parse().ok()?;
    let battery = parts.next()?.parse().ok()?;
    Some((plan, Boost { plugged, battery }))
}

fn check(code: u32, what: &str) -> Result<(), String> {
    if code == 0 { Ok(()) } else { Err(format!("Windows did not {what} (error {code})")) }
}

fn active_plan() -> Result<u128, String> {
    let mut plan: *mut GUID = null_mut();
    unsafe {
        check(PowerGetActiveScheme(0, &mut plan), "tell the power plan")?;
        let g = *plan;
        LocalFree(plan as _);
        Ok((g.data1 as u128) << 96
            | (g.data2 as u128) << 80
            | (g.data3 as u128) << 64
            | u64::from_be_bytes(g.data4) as u128)
    }
}

fn read_boost(plan: u128) -> Result<Boost, String> {
    let plan = GUID::from_u128(plan);
    let mut boost = OFF;
    unsafe {
        check(PowerReadACValueIndex(0, &plan, &PROCESSOR, &BOOST, &mut boost.plugged), "read the turbo setting")?;
        check(PowerReadDCValueIndex(0, &plan, &PROCESSOR, &BOOST, &mut boost.battery), "read the turbo setting")?;
    }
    Ok(boost)
}

fn write_boost(plan: u128, boost: Boost) -> Result<(), String> {
    let guid = GUID::from_u128(plan);
    unsafe {
        check(PowerWriteACValueIndex(0, &guid, &PROCESSOR, &BOOST, boost.plugged), "change the turbo")?;
        check(PowerWriteDCValueIndex(0, &guid, &PROCESSOR, &BOOST, boost.battery), "change the turbo")?;
        // Changes only count once the plan is set again; another plan stays as it is
        if active_plan()? == plan {
            check(PowerSetActiveScheme(0, &guid), "apply the turbo setting")?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_note_keeps_the_plan_and_both_values() {
        let kept = (0x381b4222_f694_41f0_9685_ff5bb260df2e, Boost { plugged: 2, battery: 1 });
        assert_eq!(parse(&note(kept.0, kept.1)), Some(kept));
        assert_eq!(parse("none"), None);
        assert_eq!(parse(""), None);
    }

    #[test]
    fn reads_the_plan_in_use() {
        read_boost(active_plan().unwrap()).unwrap();
    }

    /// Changes the real power plan and puts it back: cargo test -- --ignored
    #[test]
    #[ignore]
    fn turns_the_turbo_off_and_back() {
        let folder = std::env::temp_dir().join("corebreeze-turbo-test");
        fs::create_dir_all(&folder).unwrap();
        let plan = active_plan().unwrap();
        let before = read_boost(plan).unwrap();

        let mut turbo = Turbo::default();
        assert!(!turbo.open(&folder).unwrap());
        turbo.turn_off().unwrap();
        let off = read_boost(plan);
        turbo.turn_on().unwrap();
        assert_eq!(off, Ok(OFF));
        assert_eq!(read_boost(plan), Ok(before));

        // Killed while off: the next start gives it back
        turbo.turn_off().unwrap();
        drop(turbo);
        let mut next = Turbo::default();
        let undone = next.open(&folder);
        assert_eq!(read_boost(plan), Ok(before));
        assert_eq!(undone, Ok(true));
        assert!(!folder.join("turbo.txt").exists());
        let _ = fs::remove_dir(&folder);
    }
}
