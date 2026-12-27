//! The 60 Hz limit: games at 60 FPS and the screen at 60 Hz, so the CPU and the
//! GPU have less to do. What the NVIDIA driver had before is kept in a file, to
//! put it back even if the app was killed meanwhile.

use std::fs;
use std::path::{Path, PathBuf};

use crate::display::*;

const LIMIT: u32 = 60;

#[derive(Default)]
pub struct FrameLimit {
    on: bool,
    file: Option<PathBuf>,
    /// The driver's limit before the app changed it (None inside: not set).
    previous: Option<Option<u32>>,
}

impl FrameLimit {
    pub fn is_on(&self) -> bool {
        self.on
    }

    /// Undoes a limit left behind by a copy of the app that did not close
    /// properly. True if there was one.
    pub fn open(&mut self, folder: &Path) -> Result<bool, String> {
        let file = folder.join("frame-limit.txt");
        let left = fs::read_to_string(&file).ok();
        self.file = Some(file);
        let Some(left) = left else { return Ok(false) };
        self.previous = Some(left.trim().parse().ok());
        self.turn_off().map(|_| true)
    }

    /// Returns a warning when only the screen could be limited.
    pub fn turn_on(&mut self) -> Result<Option<String>, String> {
        let games = self.limit_games();
        let screen = lower_screen(LIMIT);
        self.on = games.is_ok() || screen.is_ok();
        match (games, screen) {
            (Err(games), Err(screen)) => Err(format!("{games}. {screen}")),
            (games, screen) => Ok(games.and(screen).err()),
        }
    }

    pub fn turn_off(&mut self) -> Result<(), String> {
        self.on = false;
        let games = self.free_games();
        restore_screen().and(games)
    }

    /// Windows may forget the lower rate in a sleep.
    pub fn after_sleep(&self) -> Result<(), String> {
        if self.on { lower_screen(LIMIT) } else { Ok(()) }
    }

    fn limit_games(&mut self) -> Result<(), String> {
        if self.previous.is_some() {
            return Ok(()); // already on
        }
        let previous = nvidia_limit()?;
        if matches!(previous, Some(1..=LIMIT)) {
            return Ok(()); // the user's own limit is lower
        }
        let file = self.file.as_ref().ok_or("No folder to remember the NVIDIA setting")?;
        let text = previous.map_or("none".to_string(), |fps| fps.to_string());
        fs::write(file, text).map_err(|e| format!("Could not remember the NVIDIA setting: {e}"))?;
        self.previous = Some(previous);
        let result = set_nvidia_limit(Some(LIMIT));
        if result.is_err() {
            self.forget();
        }
        result
    }

    fn free_games(&mut self) -> Result<(), String> {
        let Some(previous) = self.previous else { return Ok(()) };
        // Changed by the user meanwhile: it is theirs
        if nvidia_limit()? == Some(LIMIT) {
            set_nvidia_limit(previous)?;
        }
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
