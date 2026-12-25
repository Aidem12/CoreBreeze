//! The app's log: the lines the window has not shown yet, and a copy in a file
//! that is still there after a sleep, a crash or closing the app.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

/// Oldest lines for the window are dropped past this many.
const WINDOW_LINES: usize = 300;
/// Past this size the file becomes `CoreBreeze.old.log` and a new one starts.
const FILE_MAX: u64 = 2 * 1024 * 1024;

#[derive(Default)]
pub struct Log {
    window: Vec<String>,
    file: Option<LogFile>,
}

struct LogFile {
    path: PathBuf,
    file: File,
    size: u64,
}

impl Log {
    /// Starts copying to `CoreBreeze.log` in `folder`.
    pub fn open(&mut self, folder: &Path) -> std::io::Result<()> {
        fs::create_dir_all(folder)?;
        self.file = Some(LogFile::open(folder.join("CoreBreeze.log"))?);
        Ok(())
    }

    pub fn path(&self) -> Option<&Path> {
        self.file.as_ref().map(|f| f.path.as_path())
    }

    /// For the window and the file.
    pub fn push(&mut self, line: impl Into<String>) {
        let line = line.into();
        eprintln!("{line}");
        self.record(&line);
        self.window.push(line);
        if self.window.len() > WINDOW_LINES {
            let extra = self.window.len() - WINDOW_LINES;
            self.window.drain(..extra);
        }
    }

    /// Only for the file.
    pub fn record(&mut self, line: &str) {
        let Some(file) = self.file.as_mut() else { return };
        if let Err(e) = file.write(&format!("{} {line}\n", now())) {
            self.file = None;
            self.window.push(format!("✗ The log file stopped: {e}"));
        }
    }

    /// The lines for the window since the last call.
    pub fn take(&mut self) -> Vec<String> {
        std::mem::take(&mut self.window)
    }
}

impl LogFile {
    fn open(path: PathBuf) -> std::io::Result<Self> {
        let file = OpenOptions::new().create(true).append(true).open(&path)?;
        let size = file.metadata()?.len();
        Ok(LogFile { path, file, size })
    }

    fn write(&mut self, line: &str) -> std::io::Result<()> {
        if self.size >= FILE_MAX {
            fs::rename(&self.path, self.path.with_extension("old.log"))?;
            *self = LogFile::open(self.path.clone())?;
        }
        self.file.write_all(line.as_bytes())?;
        self.size += line.len() as u64;
        Ok(())
    }
}

/// Local date and time, like 2026-12-25 09:05:07.
fn now() -> String {
    let mut t = unsafe { std::mem::zeroed() };
    unsafe { windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut t) };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_adding_and_starts_a_new_file_when_full() {
        let folder = std::env::temp_dir().join(format!("CoreBreeze-log-{}", std::process::id()));
        let read = |name: &str| fs::read_to_string(folder.join(name)).unwrap();

        let mut log = Log::default();
        log.push("before the file");
        log.open(&folder).unwrap();
        log.push("first");
        log.record("only in the file");
        assert_eq!(log.take(), ["before the file", "first"]);

        // A second run of the app adds to the same file
        let mut log = Log::default();
        log.open(&folder).unwrap();
        log.record("second run");
        let text = read("CoreBreeze.log");
        assert_eq!(text.lines().count(), 3);
        assert!(text.lines().next().unwrap().ends_with(" first"));

        log.file.as_mut().unwrap().size = FILE_MAX;
        log.record("after");
        assert_eq!(read("CoreBreeze.old.log"), text);
        assert_eq!(read("CoreBreeze.log").lines().count(), 1);
        drop(log);
        fs::remove_dir_all(&folder).unwrap();
    }
}
