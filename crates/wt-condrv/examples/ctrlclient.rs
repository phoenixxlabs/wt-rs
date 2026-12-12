use windows::core::BOOL;
use windows::Win32::System::Console::*;

unsafe extern "system" fn handler(ev: u32) -> BOOL {
    println!("HANDLER FIRED: ctrl event {ev}");
    BOOL(1)
}

fn main() {
    unsafe {
        let ok = SetConsoleCtrlHandler(Some(handler), true);
        println!("client started, handler registered: {ok:?}");
        let mut mode = CONSOLE_MODE(0);
        let h = GetStdHandle(STD_INPUT_HANDLE).unwrap();
        let _ = GetConsoleMode(h, &mut mode);
        println!("input mode = {:#x}", mode.0);
    }
    if std::env::args().any(|a| a == "self") {
        use windows::core::s;
        use windows::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
        unsafe {
            let k = GetModuleHandleA(s!("kernel32.dll")).unwrap();
            let f: unsafe extern "system" fn(*mut std::ffi::c_void) -> u32 =
                std::mem::transmute(GetProcAddress(k, s!("CtrlRoutine")).unwrap());
            println!("calling CtrlRoutine(0) on a local thread");
            let t = std::thread::spawn(move || {
                let r = f(std::ptr::null_mut());
                println!("CtrlRoutine returned {r}");
            });
            let _ = t.join();
        }
    }
    for i in 0..40 {
        std::thread::sleep(std::time::Duration::from_millis(250));
        if i % 8 == 0 {
            println!("tick {i}");
        }
    }
    println!("client finished normally");
}
