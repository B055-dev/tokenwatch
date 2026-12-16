//! Native desktop alerts. The Windows backend otherwise defaults to the
//! PowerShell identity, even though no shell is used to show a toast.
use notify_rust::Notification;

pub const TEST_BODY: &str = "Test notification. Usage alerts will appear here.";

#[cfg(windows)]
const APP_ID: &str = "B055dev.Tokenwatch";

#[cfg(windows)]
fn register() -> Result<(), Box<dyn std::error::Error>> {
    use std::io::Error;
    let dir = dirs::data_local_dir()
        .ok_or_else(|| Error::other("No local data folder"))?
        .join("tokenwatch");
    std::fs::create_dir_all(&dir)?;
    let path = dir.join("notification.png");
    let icon = crate::theme::icon();
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, icon.width, icon.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(&icon.rgba)?;
    writer.finish()?;
    if std::fs::read(&path).ok().as_ref() != Some(&bytes) {
        use std::io::Write;
        let mut tmp = tempfile::NamedTempFile::new_in(&dir)?;
        tmp.write_all(&bytes)?;
        tmp.persist(&path)?;
    }
    let key = windows_registry::CURRENT_USER
        .create(format!(r"Software\Classes\AppUserModelId\{APP_ID}"))?;
    key.set_string("DisplayName", "tokenwatch")?;
    key.set_string("IconBackgroundColor", "0")?;
    key.set_hstring("IconUri", &path.as_path().into())?;
    Ok(())
}

pub fn send(body: &str) -> Result<(), String> {
    let mut notification = Notification::new();
    #[cfg(windows)]
    {
        // Register only on first use. A failure must never fall back to another app's identity.
        static REGISTERED: std::sync::OnceLock<()> = std::sync::OnceLock::new();
        if REGISTERED.get().is_none() {
            register().map_err(|e| format!("Could not register Windows notifications: {e}"))?;
            let _ = REGISTERED.set(());
        }
        notification.app_id(APP_ID);
    }
    notification
        .appname("tokenwatch")
        .summary("tokenwatch")
        .body(body)
        .show()
        .map(|_| ())
        .map_err(|e| e.to_string())
}
