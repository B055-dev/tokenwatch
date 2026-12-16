//! Optional "start when I sign in" support.
//!
//! - Windows: a value under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`
//! - macOS: a LaunchAgent plist in `~/Library/LaunchAgents`
//! - Linux: an XDG autostart entry in `~/.config/autostart`
//!
//! The launch command always points at the currently running executable and
//! passes `--minimized`, so tokenwatch starts quietly in the background.

pub const MINIMIZED_FLAG: &str = "--minimized";

/// Wording for the settings toggle on this platform.
pub fn label() -> &'static str {
    if cfg!(windows) {
        "Start with Windows"
    } else if cfg!(target_os = "macos") {
        "Open at login"
    } else {
        "Start on login"
    }
}

fn exe() -> Result<String, String> {
    std::env::current_exe()
        .map(|p| p.to_string_lossy().into_owned())
        .map_err(|e| format!("can't locate tokenwatch: {e}"))
}

#[cfg(windows)]
mod imp {
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{
        HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
    };

    const KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const NAME: &str = "tokenwatch";

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn current() -> Option<String> {
        let (key, name) = (wide(KEY), wide(NAME));
        let mut buf = vec![0u16; 1024];
        let mut len = (buf.len() * 2) as u32;
        let rc = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name.as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                buf.as_mut_ptr().cast(),
                &mut len,
            )
        };
        (rc == ERROR_SUCCESS).then(|| {
            let n = (len as usize / 2).saturating_sub(1);
            String::from_utf16_lossy(&buf[..n])
        })
    }

    pub fn is_enabled() -> bool {
        // Only count it as on if it launches *this* copy of tokenwatch.
        match (current(), super::exe()) {
            (Some(cmd), Ok(exe)) => cmd.to_lowercase().contains(&exe.to_lowercase()),
            _ => false,
        }
    }

    pub fn set(on: bool) -> Result<(), String> {
        let (key, name) = (wide(KEY), wide(NAME));
        let rc = if on {
            let cmd = wide(&format!("\"{}\" {}", super::exe()?, super::MINIMIZED_FLAG));
            unsafe {
                RegSetKeyValueW(
                    HKEY_CURRENT_USER,
                    key.as_ptr(),
                    name.as_ptr(),
                    REG_SZ,
                    cmd.as_ptr().cast(),
                    (cmd.len() * 2) as u32,
                )
            }
        } else {
            let rc = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr()) };
            // Already absent is fine.
            if rc == windows_sys::Win32::Foundation::ERROR_FILE_NOT_FOUND {
                ERROR_SUCCESS
            } else {
                rc
            }
        };
        if rc == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(format!("registry error {rc}"))
        }
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use std::path::PathBuf;

    const LABEL: &str = "io.github.tokenwatch";

    fn path() -> Option<PathBuf> {
        dirs::home_dir().map(|h| {
            h.join("Library/LaunchAgents")
                .join(format!("{LABEL}.plist"))
        })
    }

    fn xml_escape(s: &str) -> String {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    }

    pub fn is_enabled() -> bool {
        match (
            path().and_then(|p| std::fs::read_to_string(p).ok()),
            super::exe(),
        ) {
            (Some(text), Ok(exe)) => text.contains(&xml_escape(&exe)),
            _ => false,
        }
    }

    pub fn set(on: bool) -> Result<(), String> {
        let p = path().ok_or("no home directory")?;
        if !on {
            return match std::fs::remove_file(&p) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
                _ => Ok(()),
            };
        }
        let plist = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key><string>{LABEL}</string>
    <key>ProgramArguments</key>
    <array><string>{}</string><string>{}</string></array>
    <key>RunAtLoad</key><true/>
</dict>
</plist>
"#,
            xml_escape(&super::exe()?),
            super::MINIMIZED_FLAG
        );
        if let Some(dir) = p.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        std::fs::write(&p, plist).map_err(|e| e.to_string())
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod imp {
    use std::path::PathBuf;

    fn path() -> Option<PathBuf> {
        dirs::config_dir().map(|d| d.join("autostart").join("tokenwatch.desktop"))
    }

    pub fn is_enabled() -> bool {
        match (
            path().and_then(|p| std::fs::read_to_string(p).ok()),
            super::exe(),
        ) {
            (Some(text), Ok(exe)) => text.contains(&exe),
            _ => false,
        }
    }

    pub fn set(on: bool) -> Result<(), String> {
        let p = path().ok_or("no config directory")?;
        if !on {
            return match std::fs::remove_file(&p) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
                _ => Ok(()),
            };
        }
        // Desktop Entry spec: quote the path so spaces survive.
        let exe = super::exe()?.replace('\\', "\\\\").replace('"', "\\\"");
        let entry = format!(
            "[Desktop Entry]\nType=Application\nName=tokenwatch\n\
             Comment=Live token usage for Claude Code and Codex\n\
             Exec=\"{exe}\" {}\nTerminal=false\nX-GNOME-Autostart-enabled=true\n",
            super::MINIMIZED_FLAG
        );
        if let Some(dir) = p.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        std::fs::write(&p, entry).map_err(|e| e.to_string())
    }
}

pub use imp::{is_enabled, set};
