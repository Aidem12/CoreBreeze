//! Tells the app when Windows is about to pause it and when it is back.
//!
//! The Victus 16 has no S3 sleep, only Modern Standby: Windows pauses desktop
//! apps while the laptop sleeps, and warns only those that ask for it here.

use std::ffi::c_void;

use windows_sys::Win32::System::Power::{
    PowerRegisterSuspendResumeNotification, DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DEVICE_NOTIFY_CALLBACK, PBT_APMRESUMEAUTOMATIC, PBT_APMRESUMECRITICAL, PBT_APMRESUMESUSPEND,
    PBT_APMSUSPEND,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SleepEvent {
    /// The app is paused about two seconds after this.
    Suspend,
    Resume,
}

type Listener = Box<dyn Fn(SleepEvent) + Send + Sync>;

unsafe extern "system" fn callback(context: *const c_void, kind: u32, _: *const c_void) -> u32 {
    let listener = &*(context as *const Listener);
    match kind {
        PBT_APMSUSPEND => listener(SleepEvent::Suspend),
        PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND | PBT_APMRESUMECRITICAL => {
            listener(SleepEvent::Resume)
        }
        _ => {}
    }
    0
}

/// Calls `listener` from a Windows thread for as long as the app runs.
pub fn watch(listener: impl Fn(SleepEvent) + Send + Sync + 'static) -> Result<(), String> {
    // Never freed: Windows keeps both pointers until the process ends
    let listener: Listener = Box::new(listener);
    let listener = Box::into_raw(Box::new(listener));
    let parameters = Box::into_raw(Box::new(DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS {
        Callback: Some(callback),
        Context: listener as _,
    }));
    let mut handle = std::ptr::null_mut();
    let error = unsafe {
        PowerRegisterSuspendResumeNotification(DEVICE_NOTIFY_CALLBACK, parameters as _, &mut handle)
    };
    match error {
        0 => Ok(()),
        code => Err(std::io::Error::from_raw_os_error(code as i32).to_string()),
    }
}
