//! Serialize cooperating config editors without blocking a live node's ownership lock.
use std::{
    fs::{File, OpenOptions},
    path::Path,
};
pub struct SettingsLock(File);
impl SettingsLock {
    pub fn acquire(dir: &Path) -> anyhow::Result<Self> {
        std::fs::create_dir_all(dir)?;
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(dir.join("settings.lock"))?;
        file.lock()?;
        Ok(Self(file))
    }
}
impl Drop for SettingsLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}
