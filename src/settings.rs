//! User preferences and atomic JSON persistence at `<data_dir>/settings.json`.

use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

use nsh_core::platform::Appearance;
use serde::{Deserialize, Serialize};

use crate::library::create_private_dir;

static SAVE_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppTheme {
    System,
    #[default]
    Dark,
    Light,
}

impl AppTheme {
    pub fn as_key(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Dark => "dark",
            Self::Light => "light",
        }
    }

    pub fn from_key(key: &str) -> Self {
        match key.trim() {
            "system" => Self::System,
            "light" => Self::Light,
            _ => Self::Dark,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::System => "跟随系统",
            Self::Dark => "深色",
            Self::Light => "浅色",
        }
    }

    pub fn resolve_appearance(self) -> Appearance {
        match self {
            Self::Dark => Appearance::Dark,
            Self::Light => Appearance::Light,
            Self::System => resolve_system_appearance(),
        }
    }
}

fn resolve_system_appearance() -> Appearance {
    match nsh_omarchy::Theme::load_system() {
        Ok(theme) => match theme.mode() {
            nsh_omarchy::ThemeMode::Light => Appearance::Light,
            nsh_omarchy::ThemeMode::Dark => Appearance::Dark,
            _ => Appearance::System,
        },
        Err(_) => Appearance::System,
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct AppSettings {
    #[serde(default)]
    pub theme: AppTheme,
    #[serde(default)]
    pub library_folders: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screenshot_dir: Option<String>,
    #[serde(default)]
    pub screenshot_ask_every_time: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volume: Option<u8>,
    #[serde(skip)]
    file: PathBuf,
}

impl AppSettings {
    pub fn load(path: impl Into<PathBuf>) -> Result<Self, String> {
        let path = path.into();
        let data = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self {
                    file: path,
                    ..Self::default()
                });
            }
            Err(err) => return Err(format!("读取设置失败 ({}): {err}", path.display())),
        };
        let mut settings: Self = serde_json::from_slice(&data)
            .map_err(|err| format!("设置文件无法读取，已保留原文件 {}：{err}", path.display()))?;
        settings.volume = settings.volume.map(|v| v.min(100));
        settings.file = path;
        Ok(settings)
    }

    /// Saves atomically via a temp file in the target directory + `sync_all` +
    /// `rename`, never truncating the existing file in place.
    pub fn save(&self) -> Result<(), String> {
        if self.file.as_os_str().is_empty() {
            return Ok(());
        }
        let data = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        let parent = self
            .file
            .parent()
            .ok_or_else(|| format!("无效的设置文件路径：{}", self.file.display()))?;
        create_private_dir(parent).map_err(|e| format!("创建状态目录失败：{e}"))?;

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let seq = SAVE_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp_path = parent.join(format!(
            ".settings-{}-{nanos}-{seq}.json",
            std::process::id()
        ));
        let write_result = (|| -> std::io::Result<()> {
            let mut opts = OpenOptions::new();
            opts.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            let mut tmp: File = opts.open(&tmp_path)?;
            tmp.write_all(&data)?;
            tmp.sync_all()?;
            drop(tmp);
            fs::rename(&tmp_path, &self.file)?;
            Ok(())
        })();
        if let Err(err) = write_result {
            let _ = fs::remove_file(&tmp_path);
            return Err(format!("保存设置失败：{err}"));
        }
        Ok(())
    }

    pub fn file_path(&self) -> &Path {
        &self.file
    }

    pub fn effective_screenshot_dir(&self, data_dir: &Path) -> PathBuf {
        if let Some(dir) = self
            .screenshot_dir
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            PathBuf::from(dir)
        } else {
            default_screenshot_dir(data_dir)
        }
    }

    pub fn is_custom_screenshot_dir(&self) -> bool {
        self.screenshot_dir
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
    }

    pub fn add_library_folder(&mut self, path: &Path) -> Result<(String, bool), String> {
        let canonical = fs::canonicalize(path)
            .map_err(|err| format!("无法访问文件夹 {}：{err}", path.display()))?;
        if !canonical.is_dir() {
            return Err(format!("所选路径不是文件夹：{}", canonical.display()));
        }
        let canonical_str = canonical.to_string_lossy().into_owned();
        if self
            .library_folders
            .iter()
            .any(|existing| existing == &canonical_str)
        {
            return Ok((canonical_str, false));
        }
        self.library_folders.push(canonical_str.clone());
        Ok((canonical_str, true))
    }

    pub fn remove_library_folder(&mut self, folder: &str) -> bool {
        let before = self.library_folders.len();
        self.library_folders.retain(|existing| existing != folder);
        self.library_folders.len() != before
    }

    pub fn clamped_volume(&self) -> Option<f64> {
        self.volume.map(|v| f64::from(v.min(100)))
    }

    pub fn set_volume(&mut self, volume: f64) {
        self.volume = Some(volume.round().clamp(0.0, 100.0) as u8);
    }

    pub fn reset_defaults(&mut self) {
        self.theme = AppTheme::Dark;
        self.library_folders.clear();
        self.screenshot_dir = None;
        self.screenshot_ask_every_time = false;
        self.volume = None;
    }
}

fn default_screenshot_dir_from(
    xdg_pictures: Option<std::ffi::OsString>,
    home: Option<std::ffi::OsString>,
    data_dir: &Path,
) -> PathBuf {
    if let Some(xdg) = xdg_pictures.filter(|v| !v.is_empty()) {
        return PathBuf::from(xdg).join("Vetra");
    }
    if let Some(home) = home.filter(|v| !v.is_empty()) {
        return PathBuf::from(home).join("Pictures").join("Vetra");
    }
    data_dir.join("screenshots")
}

pub fn default_screenshot_dir(data_dir: &Path) -> PathBuf {
    default_screenshot_dir_from(
        std::env::var_os("XDG_PICTURES_DIR"),
        std::env::var_os("HOME"),
        data_dir,
    )
}

pub fn next_screenshot_path(dir: &Path, now_stamp: &str) -> PathBuf {
    let base = dir.join(format!("Vetra-{now_stamp}.png"));
    if !base.exists() {
        return base;
    }
    let mut suffix = 1u32;
    loop {
        let candidate = dir.join(format!("Vetra-{now_stamp}-{suffix}.png"));
        if !candidate.exists() {
            return candidate;
        }
        suffix += 1;
    }
}

pub fn is_path_in_folder(file: &Path, folder: &Path) -> bool {
    file.starts_with(folder)
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;

    use super::*;

    #[test]
    fn app_theme_keys_labels_and_appearance() {
        assert_eq!(AppTheme::default(), AppTheme::Dark);
        assert_eq!(AppTheme::System.as_key(), "system");
        assert_eq!(AppTheme::Dark.as_key(), "dark");
        assert_eq!(AppTheme::Light.as_key(), "light");

        assert_eq!(AppTheme::from_key("system"), AppTheme::System);
        assert_eq!(AppTheme::from_key("light"), AppTheme::Light);
        assert_eq!(AppTheme::from_key("dark"), AppTheme::Dark);
        assert_eq!(AppTheme::from_key("unknown"), AppTheme::Dark);

        assert_eq!(AppTheme::System.label(), "跟随系统");
        assert_eq!(AppTheme::Dark.label(), "深色");
        assert_eq!(AppTheme::Light.label(), "浅色");

        assert_eq!(AppTheme::Dark.resolve_appearance(), Appearance::Dark);
        assert_eq!(AppTheme::Light.resolve_appearance(), Appearance::Light);
    }

    #[test]
    fn settings_defaults_roundtrip_and_corrupt_preservation() {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = dir.path().join("settings.json");

        // Missing file loads defaults without creating the file yet.
        let mut settings = AppSettings::load(&file).expect("load missing");
        assert_eq!(settings.theme, AppTheme::Dark);
        assert!(settings.library_folders.is_empty());
        assert_eq!(settings.screenshot_dir, None);
        assert!(!settings.screenshot_ask_every_time);
        assert_eq!(settings.file_path(), file.as_path());
        assert!(!file.exists());

        settings.theme = AppTheme::Light;
        settings.library_folders.push("/tmp/movies".to_owned());
        settings.screenshot_dir = Some("/tmp/shots".to_owned());
        settings.screenshot_ask_every_time = true;
        settings.save().expect("save settings");

        let raw = fs::read_to_string(&file).expect("read json");
        assert!(raw.contains(r#""theme": "light""#));
        assert!(raw.contains(r#""screenshot_ask_every_time": true"#));

        let reloaded = AppSettings::load(&file).expect("reload");
        assert_eq!(reloaded, settings);

        // Corrupt JSON must fail and preserve original content untouched.
        fs::write(&file, "{broken json").expect("write corrupt");
        assert!(AppSettings::load(&file).is_err());
        assert_eq!(fs::read_to_string(&file).expect("read corrupt"), "{broken json");

        // Unbacked default settings save is a no-op.
        let unbacked = AppSettings::default();
        assert!(unbacked.file_path().as_os_str().is_empty());
        unbacked.save().expect("unbacked save no-op");
    }

    #[test]
    fn add_and_remove_library_folder_validation_and_dedup() {
        let dir = tempfile::tempdir().expect("tempdir");
        let media_dir = dir.path().join("videos");
        fs::create_dir_all(&media_dir).expect("create media dir");
        let regular_file = dir.path().join("clip.mp4");
        fs::write(&regular_file, b"data").expect("write file");

        let mut settings = AppSettings::default();

        let (canon, added) = settings
            .add_library_folder(&media_dir)
            .expect("add valid dir");
        assert!(added);
        assert_eq!(
            PathBuf::from(&canon),
            fs::canonicalize(&media_dir).expect("canonical")
        );
        assert_eq!(settings.library_folders, vec![canon.clone()]);

        // Duplicate addition returns was_added = false without duplicating.
        let (canon2, added2) = settings
            .add_library_folder(&media_dir)
            .expect("dedup dir");
        assert!(!added2);
        assert_eq!(canon2, canon);
        assert_eq!(settings.library_folders.len(), 1);

        // Non-directory and missing paths fail cleanly.
        assert!(settings.add_library_folder(&regular_file).is_err());
        assert!(
            settings
                .add_library_folder(&dir.path().join("missing-folder"))
                .is_err()
        );

        // Removal returns true once, false when absent.
        assert!(settings.remove_library_folder(&canon));
        assert!(!settings.remove_library_folder(&canon));
        assert!(settings.library_folders.is_empty());
    }

    #[test]
    fn next_screenshot_path_avoids_collisions() {
        let dir = tempfile::tempdir().expect("tempdir");
        let p0 = next_screenshot_path(dir.path(), "20261212-102030");
        assert_eq!(p0, dir.path().join("Vetra-20261212-102030.png"));

        fs::write(&p0, b"png0").expect("write p0");
        let p1 = next_screenshot_path(dir.path(), "20261212-102030");
        assert_eq!(p1, dir.path().join("Vetra-20261212-102030-1.png"));

        fs::write(&p1, b"png1").expect("write p1");
        let p2 = next_screenshot_path(dir.path(), "20261212-102030");
        assert_eq!(p2, dir.path().join("Vetra-20261212-102030-2.png"));
    }

    #[test]
    fn reset_defaults_preserves_file_path() {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = dir.path().join("settings.json");
        let mut settings = AppSettings::load(&file).expect("load");
        settings.theme = AppTheme::System;
        settings.library_folders.push("/tmp/a".to_owned());
        settings.screenshot_dir = Some("/tmp/shots".to_owned());
        settings.screenshot_ask_every_time = true;

        settings.reset_defaults();
        assert_eq!(settings.theme, AppTheme::Dark);
        assert!(settings.library_folders.is_empty());
        assert_eq!(settings.screenshot_dir, None);
        assert!(!settings.screenshot_ask_every_time);
        assert_eq!(settings.file_path(), file.as_path());

        settings.save().expect("save after reset");
        let reloaded = AppSettings::load(&file).expect("reload after reset");
        assert_eq!(reloaded, settings);
    }

    #[test]
    fn effective_screenshot_dir_and_path_membership() {
        let data_dir = Path::new("/data/vetra");
        assert_eq!(
            default_screenshot_dir_from(
                Some(OsString::from("/pics")),
                Some(OsString::from("/home/u")),
                data_dir
            ),
            PathBuf::from("/pics/Vetra")
        );
        assert_eq!(
            default_screenshot_dir_from(
                Some(OsString::from("")),
                Some(OsString::from("/home/u")),
                data_dir
            ),
            PathBuf::from("/home/u/Pictures/Vetra")
        );
        assert_eq!(
            default_screenshot_dir_from(None, None, data_dir),
            PathBuf::from("/data/vetra/screenshots")
        );

        let mut settings = AppSettings::default();
        assert!(!settings.is_custom_screenshot_dir());
        assert_eq!(
            settings.effective_screenshot_dir(data_dir),
            default_screenshot_dir(data_dir)
        );

        settings.screenshot_dir = Some("   ".to_owned());
        assert!(!settings.is_custom_screenshot_dir());
        assert_eq!(
            settings.effective_screenshot_dir(data_dir),
            default_screenshot_dir(data_dir)
        );

        settings.screenshot_dir = Some("/custom/shots".to_owned());
        assert!(settings.is_custom_screenshot_dir());
        assert_eq!(
            settings.effective_screenshot_dir(data_dir),
            PathBuf::from("/custom/shots")
        );

        assert!(is_path_in_folder(
            Path::new("/media/movies/a.mp4"),
            Path::new("/media/movies")
        ));
        assert!(!is_path_in_folder(
            Path::new("/media/movies2/a.mp4"),
            Path::new("/media/movies")
        ));
    }

    #[test]
    fn volume_roundtrip_clamping_and_default_omission() {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = dir.path().join("settings.json");

        let mut settings = AppSettings::load(&file).expect("load missing");
        assert_eq!(settings.volume, None);
        assert_eq!(settings.clamped_volume(), None);
        settings.save().expect("save default");
        let default_raw = fs::read_to_string(&file).expect("read default json");
        assert!(
            !default_raw.contains("\"volume\""),
            "None volume must be omitted from JSON, got: {default_raw}"
        );

        settings.set_volume(73.4);
        assert_eq!(settings.volume, Some(73));
        assert_eq!(settings.clamped_volume(), Some(73.0));
        settings.save().expect("save with volume");
        let reloaded = AppSettings::load(&file).expect("reload volume");
        assert_eq!(reloaded.volume, Some(73));

        settings.set_volume(150.0);
        assert_eq!(settings.volume, Some(100));
        settings.set_volume(-12.0);
        assert_eq!(settings.volume, Some(0));

        fs::write(&file, r#"{"theme":"dark","volume":200}"#).expect("write high volume");
        let clamped = AppSettings::load(&file).expect("load high volume");
        assert_eq!(clamped.volume, Some(100));
        assert_eq!(clamped.clamped_volume(), Some(100.0));

        let mut resettable = clamped;
        resettable.reset_defaults();
        assert_eq!(resettable.volume, None);
        resettable.save().expect("save reset");
        let after_reset = fs::read_to_string(&file).expect("read after reset");
        assert!(!after_reset.contains("\"volume\""));
    }
}
