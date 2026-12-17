//! Keep one copy of the app running. A second launch (e.g. from the Start
//! menu while tokenwatch sits in the tray) asks the running copy to show its
//! window, then exits.

#[cfg(windows)]
mod imp {
    use std::sync::OnceLock;
    use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HANDLE};
    use windows_sys::Win32::System::Threading::{
        CreateEventW, CreateMutexW, EVENT_MODIFY_STATE, INFINITE, OpenEventW, SetEvent,
        WaitForSingleObject,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow};

    const MUTEX: &str = "Local\\tokenwatch-single-instance";
    const EVENT: &str = "Local\\tokenwatch-show";

    // HANDLE is a raw pointer; keep it as an integer so it can live in a static.
    static SHOW_EVENT: OnceLock<isize> = OnceLock::new();

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn acquire() -> bool {
        // Handles are intentionally never closed: they live as long as the process.
        let mutex = unsafe { CreateMutexW(std::ptr::null(), 0, wide(MUTEX).as_ptr()) };
        if mutex.is_null() {
            return true; // can't tell; just run
        }
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            unsafe {
                let ev = OpenEventW(EVENT_MODIFY_STATE, 0, wide(EVENT).as_ptr());
                if !ev.is_null() {
                    // Let the running copy take focus when it shows its window.
                    AllowSetForegroundWindow(ASFW_ANY);
                    SetEvent(ev);
                }
            }
            return false;
        }
        let ev = unsafe { CreateEventW(std::ptr::null(), 0, 0, wide(EVENT).as_ptr()) };
        if !ev.is_null() {
            let _ = SHOW_EVENT.set(ev as isize);
        }
        true
    }

    /// Call `on_show` whenever another launch asks this copy to show itself.
    pub fn listen(on_show: impl Fn() + Send + 'static) {
        let Some(&ev) = SHOW_EVENT.get() else { return };
        std::thread::spawn(move || {
            loop {
                if unsafe { WaitForSingleObject(ev as HANDLE, INFINITE) } != 0 {
                    return;
                }
                on_show();
            }
        });
    }
}

#[cfg(not(windows))]
mod imp {
    use std::os::unix::net::UnixDatagram;
    use std::sync::OnceLock;

    static SHOW_SOCKET: OnceLock<UnixDatagram> = OnceLock::new();

    pub fn acquire() -> bool {
        static LOCK: std::sync::OnceLock<std::fs::File> = std::sync::OnceLock::new();
        let Some(dir) = dirs::data_local_dir().map(|p| p.join("tokenwatch")) else {
            return true;
        };
        let _ = std::fs::create_dir_all(&dir);
        let Ok(file) = std::fs::File::options()
            .create(true)
            .append(true)
            .open(dir.join("instance.lock"))
        else {
            return true;
        };
        match file.try_lock() {
            Ok(()) => {
                let _ = LOCK.set(file);
                let path = dir.join("instance.sock");
                // The lock is held, so any socket left by a previous process
                // is stale. Bind before starting the UI to queue early launches.
                let _ = std::fs::remove_file(&path);
                if let Ok(socket) = UnixDatagram::bind(path) {
                    let _ = SHOW_SOCKET.set(socket);
                }
                true
            }
            Err(std::fs::TryLockError::WouldBlock) => {
                if let Ok(socket) = UnixDatagram::unbound() {
                    let _ = socket.send_to(b"show", dir.join("instance.sock"));
                }
                false
            }
            Err(_) => true,
        }
    }
    pub fn listen(on_show: impl Fn() + Send + 'static) {
        let Some(socket) = SHOW_SOCKET.get() else {
            return;
        };
        std::thread::spawn(move || {
            let mut buf = [0; 16];
            while let Ok(len) = socket.recv(&mut buf) {
                if &buf[..len] == b"show" {
                    on_show();
                }
            }
        });
    }
}

pub use imp::{acquire, listen};
