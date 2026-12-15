use std::io;
use std::sync::atomic::{AtomicBool, Ordering};

pub static REQUESTED: AtomicBool = AtomicBool::new(false);

#[cfg(windows)]
pub fn install() -> io::Result<()> {
    use windows_sys::Win32::System::Console::{
        SetConsoleCtrlHandler, CTRL_BREAK_EVENT, CTRL_C_EVENT,
    };
    unsafe extern "system" fn on_event(event: u32) -> i32 {
        if matches!(event, CTRL_C_EVENT | CTRL_BREAK_EVENT) {
            REQUESTED.store(true, Ordering::Relaxed);
            return 1;
        }
        0
    }
    // The registered handler and the flag are valid for the life of this CLI process.
    if unsafe { SetConsoleCtrlHandler(Some(on_event), 1) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(unix)]
pub fn install() -> io::Result<()> {
    extern "C" fn on_signal(_: libc::c_int) {
        REQUESTED.store(true, Ordering::Relaxed);
    }
    for signal in [libc::SIGINT, libc::SIGTERM] {
        // The handler only performs an atomic store and owns no stack references.
        if unsafe { libc::signal(signal, on_signal as *const () as libc::sighandler_t) }
            == libc::SIG_ERR
        {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}
