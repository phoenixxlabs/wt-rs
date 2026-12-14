//! Track idle time for cursor blinking and dormant graphics resources.
//! Windows manages paging. Forcing working sets out after a short pause
//! stalls interactive tools when their pages have to be read back.

use std::cell::Cell;
use windows::Win32::System::SystemInformation::GetTickCount64;

/// How long without input or output before the cursor stops blinking and memory is released.
pub const IDLE_BLINK_MS: u64 = 6000;
pub const IDLE_TRIM_MS: u64 = 7000;

thread_local! {
    static LAST_ACTIVITY: Cell<u64> = const { Cell::new(0) };
}

fn now() -> u64 {
    unsafe { GetTickCount64() }
}

/// Something happened (a key, the mouse, shell output): the idle clock restarts.
pub fn touch() {
    LAST_ACTIVITY.with(|a| a.set(now()));
}

pub fn idle_ms() -> u64 {
    let last = LAST_ACTIVITY.with(|a| a.get());
    if last == 0 {
        0
    } else {
        now().saturating_sub(last)
    }
}
