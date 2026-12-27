//! The two Windows settings behind the 60 Hz limit: the refresh rate of the
//! main screen and the "Max Frame Rate" of the NVIDIA driver (global profile),
//! the same ones as the Eco mode of OMEN Gaming Hub.

use std::ffi::c_void;
use std::mem::{size_of, transmute, zeroed};
use std::ptr::{null, null_mut};

use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::{
    GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32,
};

// ---------- Screen ----------

fn mode(index: u32) -> Option<DEVMODEW> {
    unsafe {
        let mut mode: DEVMODEW = zeroed();
        mode.dmSize = size_of::<DEVMODEW>() as u16;
        (EnumDisplaySettingsW(null(), index, &mut mode) != 0).then_some(mode)
    }
}

/// Refresh rates of the main screen at the resolution in use [Hz].
pub fn screen_rates() -> Vec<u32> {
    let Some(now) = mode(ENUM_CURRENT_SETTINGS) else { return Vec::new() };
    let mut rates: Vec<u32> = (0..)
        .map_while(mode)
        .filter(|m| (m.dmPelsWidth, m.dmPelsHeight) == (now.dmPelsWidth, now.dmPelsHeight))
        .map(|m| m.dmDisplayFrequency)
        .collect();
    rates.sort_unstable();
    rates.dedup();
    rates
}

/// Lowers the main screen to `hz`, without saving it: Windows goes back to the
/// user's own rate when it restarts. Nothing to do on a slower screen.
pub fn lower_screen(hz: u32) -> Result<(), String> {
    let mut now = mode(ENUM_CURRENT_SETTINGS).ok_or("Windows does not tell the screen settings")?;
    if now.dmDisplayFrequency <= hz {
        return Ok(());
    }
    now.dmDisplayFrequency = hz;
    now.dmFields = DM_PELSWIDTH | DM_PELSHEIGHT | DM_BITSPERPEL | DM_DISPLAYFREQUENCY;
    let result = unsafe {
        match ChangeDisplaySettingsExW(null(), &now, 0, CDS_TEST, null()) {
            DISP_CHANGE_SUCCESSFUL => ChangeDisplaySettingsExW(null(), &now, 0, 0, null()),
            error => error,
        }
    };
    check_screen(result, &format!("The screen does not accept {hz} Hz"))
}

/// Back to the rate saved in the Windows settings.
pub fn restore_screen() -> Result<(), String> {
    let result = unsafe { ChangeDisplaySettingsExW(null(), null(), 0, 0, null()) };
    check_screen(result, "The screen did not go back to its own rate")
}

fn check_screen(result: i32, message: &str) -> Result<(), String> {
    match result {
        DISP_CHANGE_SUCCESSFUL => Ok(()),
        code => Err(format!("{message} (code {code})")),
    }
}

// ---------- NVIDIA ----------

// Function numbers and structures of NVIDIA's public NVAPI (nvapi_interface.h,
// nvapi.h, NvApiDriverSettings.h).
const INITIALIZE: u32 = 0x0150_E828;
const CREATE_SESSION: u32 = 0x0694_D52E;
const DESTROY_SESSION: u32 = 0xDAD9_CFF8;
const LOAD_SETTINGS: u32 = 0x375D_BD6B;
const SAVE_SETTINGS: u32 = 0xFCBC_7E14;
const GLOBAL_PROFILE: u32 = 0x617B_FF9F;
const GET_SETTING: u32 = 0x73BF_8338;
const SET_SETTING: u32 = 0x577D_D202;
const DELETE_SETTING: u32 = 0xE4A2_6362;
/// FRL_FPS_ID, "Max Frame Rate" in the NVIDIA Control Panel; 0 is off.
const FRAME_LIMIT: u32 = 0x1083_5002;
const SETTING_NOT_FOUND: i32 = -160;

/// NVDRS_SETTING_V1 with its unions seen as a number and padding.
#[repr(C, packed(4))]
struct Setting {
    version: u32,
    name: [u16; 2048],
    id: u32,
    /// 0: a number
    kind: u32,
    location: u32,
    is_predefined: u32,
    is_predefined_valid: u32,
    predefined: u32,
    predefined_rest: [u8; 4096],
    current: u32,
    current_rest: [u8; 4096],
}
const SETTING_VERSION: u32 = size_of::<Setting>() as u32 | 1 << 16;
const _: () = assert!(size_of::<Setting>() == 12_320);

type Handle = *mut c_void;
type Call0 = unsafe extern "C" fn() -> i32;
type Call1 = unsafe extern "C" fn(Handle) -> i32;
type Call2 = unsafe extern "C" fn(Handle, *mut Handle) -> i32;
type CallId = unsafe extern "C" fn(Handle, Handle, u32) -> i32;
type CallGet = unsafe extern "C" fn(Handle, Handle, u32, *mut Setting) -> i32;
type CallSet = unsafe extern "C" fn(Handle, Handle, *mut Setting) -> i32;

/// A copy of the driver settings, open until dropped.
struct Nvidia {
    query: unsafe extern "C" fn(u32) -> *mut c_void,
    session: Handle,
    profile: Handle,
}

impl Nvidia {
    fn open() -> Result<Self, String> {
        let name: Vec<u16> = "nvapi64.dll\0".encode_utf16().collect();
        unsafe {
            let library = LoadLibraryExW(name.as_ptr(), 0, LOAD_LIBRARY_SEARCH_SYSTEM32);
            if library == 0 {
                return Err("There is no NVIDIA driver".into());
            }
            let query = GetProcAddress(library, b"nvapi_QueryInterface\0".as_ptr())
                .ok_or("The NVIDIA driver is not a known one")?;
            let mut nvidia =
                Nvidia { query: transmute(query), session: null_mut(), profile: null_mut() };
            check(transmute::<_, Call0>(nvidia.function(INITIALIZE)?)())?;
            let create: unsafe extern "C" fn(*mut Handle) -> i32 =
                transmute(nvidia.function(CREATE_SESSION)?);
            check(create(&mut nvidia.session))?;
            check(transmute::<_, Call1>(nvidia.function(LOAD_SETTINGS)?)(nvidia.session))?;
            let global: Call2 = transmute(nvidia.function(GLOBAL_PROFILE)?);
            check(global(nvidia.session, &mut nvidia.profile))?;
            Ok(nvidia)
        }
    }

    fn function(&self, id: u32) -> Result<*mut c_void, String> {
        let found = unsafe { (self.query)(id) };
        if found.is_null() {
            return Err(format!("The NVIDIA driver lacks the function {id:#x}"));
        }
        Ok(found)
    }

    fn limit(&self) -> Result<Option<u32>, String> {
        unsafe {
            let get: CallGet = transmute(self.function(GET_SETTING)?);
            let mut setting: Box<Setting> = Box::new(zeroed());
            setting.version = SETTING_VERSION;
            match get(self.session, self.profile, FRAME_LIMIT, &mut *setting) {
                SETTING_NOT_FOUND => Ok(None),
                code => check(code).map(|_| Some(setting.current)),
            }
        }
    }

    /// Changes this copy only; `save` sends it to the driver.
    fn change(&self, fps: Option<u32>) -> Result<(), String> {
        unsafe {
            let Some(fps) = fps else {
                let delete: CallId = transmute(self.function(DELETE_SETTING)?);
                return match delete(self.session, self.profile, FRAME_LIMIT) {
                    SETTING_NOT_FOUND => Ok(()),
                    code => check(code),
                };
            };
            let set: CallSet = transmute(self.function(SET_SETTING)?);
            let mut setting: Box<Setting> = Box::new(zeroed());
            setting.version = SETTING_VERSION;
            setting.id = FRAME_LIMIT;
            setting.current = fps;
            check(set(self.session, self.profile, &mut *setting))
        }
    }

    fn save(&self) -> Result<(), String> {
        unsafe { check(transmute::<_, Call1>(self.function(SAVE_SETTINGS)?)(self.session)) }
    }
}

impl Drop for Nvidia {
    fn drop(&mut self) {
        if let (false, Ok(destroy)) = (self.session.is_null(), self.function(DESTROY_SESSION)) {
            unsafe { transmute::<_, Call1>(destroy)(self.session) };
        }
    }
}

fn check(code: i32) -> Result<(), String> {
    if code == 0 { Ok(()) } else { Err(format!("The NVIDIA driver answered error {code}")) }
}

/// Frame limit of every game [FPS]; None if it was never set.
pub fn nvidia_limit() -> Result<Option<u32>, String> {
    Nvidia::open()?.limit()
}

pub fn set_nvidia_limit(fps: Option<u32>) -> Result<(), String> {
    let nvidia = Nvidia::open()?;
    nvidia.change(fps)?;
    nvidia.save()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With the real driver, but never saved: nothing changes in the computer.
    #[test]
    fn the_driver_understands_the_limit() {
        let Ok(nvidia) = Nvidia::open() else { return };
        let before = nvidia_limit().unwrap();
        nvidia.change(Some(60)).unwrap();
        assert_eq!(nvidia.limit().unwrap(), Some(60));
        nvidia.change(None).unwrap();
        assert!(matches!(nvidia.limit().unwrap(), None | Some(0)));
        nvidia.change(None).unwrap(); // twice is fine
        drop(nvidia);
        assert_eq!(nvidia_limit().unwrap(), before);
    }

    #[test]
    fn the_screen_tells_its_rates() {
        let rates = screen_rates();
        println!("{rates:?}");
        assert!(rates.windows(2).all(|r| r[0] < r[1]));
    }
}
