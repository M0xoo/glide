//! Test doubles shared by the engine's tests.

/// A desktop with nothing on it: every read fails, nothing can be done.
pub struct NoScreen;

impl glide_desktop::Desktop for NoScreen {
    fn permissions(&self) -> glide_core::Permissions {
        Default::default()
    }
    fn request_permissions(&self) {}
    fn observe(&self, _: &glide_desktop::ObserveOptions) -> Result<glide_desktop::Observation, glide_desktop::DesktopError> {
        Err(glide_desktop::DesktopError::Failed("no".into()))
    }
    fn screenshot(&self, _: u32) -> Result<glide_desktop::Screenshot, glide_desktop::DesktopError> {
        Err(glide_desktop::DesktopError::Failed("no".into()))
    }
    fn element_frame(&self, _: glide_desktop::ElementId) -> Option<glide_core::Rect> {
        None
    }
    fn perform(&self, _: &glide_desktop::Action) -> Result<String, glide_desktop::DesktopError> {
        Err(glide_desktop::DesktopError::Failed("no".into()))
    }
    fn pointer(&self) -> glide_core::Point {
        Default::default()
    }
    fn screen(&self) -> glide_core::Rect {
        Default::default()
    }
    fn watch_user(&self, _: Box<dyn Fn(glide_desktop::UserSignal) + Send + Sync>) -> Result<(), glide_desktop::DesktopError> {
        Ok(())
    }
}

/// [`NoScreen`], with these apps installed.
pub struct Apps(pub &'static [&'static str]);

impl glide_desktop::Desktop for Apps {
    fn permissions(&self) -> glide_core::Permissions {
        Default::default()
    }
    fn request_permissions(&self) {}
    fn observe(&self, _: &glide_desktop::ObserveOptions) -> Result<glide_desktop::Observation, glide_desktop::DesktopError> {
        Err(glide_desktop::DesktopError::Failed("no".into()))
    }
    fn screenshot(&self, _: u32) -> Result<glide_desktop::Screenshot, glide_desktop::DesktopError> {
        Err(glide_desktop::DesktopError::Failed("no".into()))
    }
    fn element_frame(&self, _: glide_desktop::ElementId) -> Option<glide_core::Rect> {
        None
    }
    fn perform(&self, _: &glide_desktop::Action) -> Result<String, glide_desktop::DesktopError> {
        Err(glide_desktop::DesktopError::Failed("no".into()))
    }
    fn pointer(&self) -> glide_core::Point {
        Default::default()
    }
    fn screen(&self) -> glide_core::Rect {
        Default::default()
    }
    fn watch_user(&self, _: Box<dyn Fn(glide_desktop::UserSignal) + Send + Sync>) -> Result<(), glide_desktop::DesktopError> {
        Ok(())
    }
    fn app_names(&self) -> Vec<String> {
        self.0.iter().map(|a| a.to_string()).collect()
    }
}

/// A session that keeps what it was sent.
#[derive(Default)]
pub struct Recorded(pub std::sync::Mutex<Vec<String>>);

impl glide_provider::Session for Recorded {
    fn send(&self, text: &str) {
        self.0.lock().unwrap().push(text.into());
    }
    fn interrupt(&self) {}
    fn kill(&self) {}
    fn is_alive(&self) -> bool {
        true
    }
}

/// A support folder of this test's own: what one keeps isn't there for the next.
pub fn own_dir() -> std::path::PathBuf {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    std::env::temp_dir().join(format!("glide-test-{}-{}", std::process::id(), NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)))
}
