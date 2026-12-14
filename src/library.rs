//! Local video discovery and atomic JSON persistence compatible with Vetra's
//! `$XDG_DATA_HOME/vetra/library.json` schema.

use std::{
    collections::{HashMap, HashSet},
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use chrono::{DateTime, Datelike, Utc};
use serde::{Deserialize, Deserializer, Serialize};
use sha2::{Digest, Sha256};

pub const VIDEO_EXTENSIONS: &[&str] = &[
    "mp4", "mkv", "mov", "webm", "avi", "m4v", "wmv", "flv", "ts", "m2ts", "mts", "mpg", "mpeg",
    "ogv", "vob", "3gp",
];

pub const SUBTITLE_EXTENSIONS: &[&str] = &["srt", "ass", "ssa", "vtt", "sub"];

fn default_volume() -> f64 {
    80.0
}

fn deserialize_null_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    T: Default + Deserialize<'de>,
    D: Deserializer<'de>,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

fn deserialize_null_volume<'de, D>(deserializer: D) -> Result<f64, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(Option::<f64>::deserialize(deserializer)?.unwrap_or_else(default_volume))
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// Accepts RFC 3339 timestamps written by Go or Rust and treats Go's zero
/// `0001-01-01T00:00:00Z` timestamp as `None`.
fn deserialize_optional_time<'de, D>(deserializer: D) -> Result<Option<DateTime<Utc>>, D::Error>
where
    D: Deserializer<'de>,
{
    let raw = Option::<String>::deserialize(deserializer)?;
    let Some(text) = raw else {
        return Ok(None);
    };
    if text.trim().is_empty() {
        return Ok(None);
    }
    let parsed = DateTime::parse_from_rfc3339(&text)
        .map_err(serde::de::Error::custom)?
        .with_timezone(&Utc);
    if parsed.year() <= 1 {
        Ok(None)
    } else {
        Ok(Some(parsed))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Media {
    pub path: String,
    pub title: String,
    pub size: i64,
    pub modified: DateTime<Utc>,
    #[serde(default)]
    pub position: f64,
    #[serde(default)]
    pub duration: f64,
    #[serde(
        rename = "lastPlayed",
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_optional_time"
    )]
    pub last_played: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub favorite: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Library {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub items: Vec<Media>,
    #[serde(default = "default_volume", deserialize_with = "deserialize_null_volume")]
    pub volume: f64,
    #[serde(skip)]
    file: PathBuf,
}

impl Library {
    pub fn load(path: impl Into<PathBuf>) -> Result<Self, String> {
        let path = path.into();
        let data = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self {
                    items: Vec::new(),
                    volume: default_volume(),
                    file: path,
                });
            }
            Err(err) => return Err(format!("读取媒体库失败 ({}): {err}", path.display())),
        };
        let mut lib: Self = serde_json::from_slice(&data)
            .map_err(|err| format!("媒体库无法读取，已保留原文件 {}：{err}", path.display()))?;
        lib.file = path;
        Ok(lib)
    }

    pub fn file_path(&self) -> &Path {
        &self.file
    }

    pub fn merge(&mut self, incoming: Vec<Media>) {
        let mut known: HashMap<String, usize> = self
            .items
            .iter()
            .enumerate()
            .map(|(idx, item)| (item.path.clone(), idx))
            .collect();
        for item in incoming {
            if let Some(&idx) = known.get(&item.path) {
                self.items[idx].size = item.size;
                self.items[idx].modified = item.modified;
            } else {
                known.insert(item.path.clone(), self.items.len());
                self.items.push(item);
            }
        }
    }

    pub fn find(&self, path: &str) -> Option<&Media> {
        self.items.iter().find(|item| item.path == path)
    }

    pub fn find_mut(&mut self, path: &str) -> Option<&mut Media> {
        self.items.iter_mut().find(|item| item.path == path)
    }

    /// Removes every entry whose path is in `paths` and returns the removed items.
    pub fn remove_paths(&mut self, paths: &HashSet<String>) -> Vec<Media> {
        if paths.is_empty() {
            return Vec::new();
        }
        let mut removed = Vec::new();
        let mut kept = Vec::with_capacity(self.items.len());
        for item in self.items.drain(..) {
            if paths.contains(&item.path) {
                removed.push(item);
            } else {
                kept.push(item);
            }
        }
        self.items = kept;
        removed
    }

    /// Removes items located under `folder` unless they are still covered by one
    /// of `kept_folders`, returning the removed items.
    pub fn remove_in_folder(&mut self, folder: &Path, kept_folders: &[PathBuf]) -> Vec<Media> {
        let mut removed = Vec::new();
        let mut kept = Vec::with_capacity(self.items.len());
        for item in self.items.drain(..) {
            let item_path = Path::new(&item.path);
            let in_removed = item_path.starts_with(folder);
            let in_kept = kept_folders.iter().any(|k| item_path.starts_with(k));
            if in_removed && !in_kept {
                removed.push(item);
            } else {
                kept.push(item);
            }
        }
        self.items = kept;
        removed
    }

    /// For items located inside any folder in `scanned_folders`, removes those
    /// missing from `discovered_paths` while leaving standalone items outside
    /// `scanned_folders` untouched. Returns the removed items.
    pub fn prune_missing_in_folders(
        &mut self,
        scanned_folders: &[PathBuf],
        discovered_paths: &HashSet<String>,
    ) -> Vec<Media> {
        if scanned_folders.is_empty() {
            return Vec::new();
        }
        let mut removed = Vec::new();
        let mut kept = Vec::with_capacity(self.items.len());
        for item in self.items.drain(..) {
            let item_path = Path::new(&item.path);
            let in_scanned = scanned_folders.iter().any(|f| item_path.starts_with(f));
            if in_scanned && !discovered_paths.contains(&item.path) {
                removed.push(item);
            } else {
                kept.push(item);
            }
        }
        self.items = kept;
        removed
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
            .ok_or_else(|| format!("无效的媒体库路径：{}", self.file.display()))?;
        create_private_dir(parent).map_err(|e| format!("创建状态目录失败：{e}"))?;

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let tmp_path = parent.join(format!(".library-{}-{nanos}.json", std::process::id()));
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
            return Err(format!("保存媒体库失败：{err}"));
        }
        Ok(())
    }
}

pub fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
    }
    #[cfg(not(unix))]
    {
        fs::create_dir_all(dir)
    }
}

pub fn is_video(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            VIDEO_EXTENSIONS
                .iter()
                .any(|known| known.eq_ignore_ascii_case(ext))
        })
}

pub fn is_subtitle(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            SUBTITLE_EXTENSIONS
                .iter()
                .any(|known| known.eq_ignore_ascii_case(ext))
        })
}

/// Follows explicit input paths, but never follows symlinks inside walked
/// directories so cyclic links cannot hang discovery.
pub fn discover<P: AsRef<Path>>(paths: &[P]) -> Result<Vec<Media>, String> {
    let mut items = Vec::new();
    let mut seen = HashSet::new();

    let mut add = |path: &Path, meta: &fs::Metadata| {
        if !meta.is_file() || !is_video(path) {
            return;
        }
        let path_str = path.to_string_lossy().into_owned();
        if !seen.insert(path_str.clone()) {
            return;
        }
        let title = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| path_str.clone());
        let modified = meta
            .modified()
            .map(DateTime::<Utc>::from)
            .unwrap_or_else(|_| Utc::now());
        items.push(Media {
            path: path_str,
            title,
            size: meta.len() as i64,
            modified,
            position: 0.0,
            duration: 0.0,
            last_played: None,
            favorite: false,
        });
    };

    for raw in paths {
        let canonical = fs::canonicalize(raw.as_ref())
            .map_err(|err| format!("无法访问路径 {}：{err}", raw.as_ref().display()))?;
        let meta = fs::metadata(&canonical)
            .map_err(|err| format!("无法读取文件信息 {}：{err}", canonical.display()))?;
        if !meta.is_dir() {
            add(&canonical, &meta);
            continue;
        }
        walk_dir_no_symlinks(&canonical, &mut add)?;
    }

    Ok(items)
}

fn walk_dir_no_symlinks(
    dir: &Path,
    add: &mut impl FnMut(&Path, &fs::Metadata),
) -> Result<(), String> {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .map_err(|err| format!("无法读取目录 {}：{err}", dir.display()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|err| format!("读取目录项失败 {}：{err}", dir.display()))?;
    entries.sort_by_key(|entry| entry.file_name());

    for entry in entries {
        let ft = entry
            .file_type()
            .map_err(|err| format!("读取文件类型失败 {}：{err}", entry.path().display()))?;
        if ft.is_symlink() {
            continue;
        }
        let path = entry.path();
        if ft.is_dir() {
            walk_dir_no_symlinks(&path, add)?;
        } else if ft.is_file() && is_video(&path) {
            let meta = entry
                .metadata()
                .map_err(|err| format!("读取元数据失败 {}：{err}", path.display()))?;
            add(&path, &meta);
        }
    }
    Ok(())
}

pub const THUMBNAIL_CACHE_PREFIX: &str = "v2-";

pub fn thumbnail_key(item: &Media) -> String {
    let mut hasher = Sha256::new();
    hasher.update(THUMBNAIL_CACHE_PREFIX.as_bytes());
    hasher.update(item.path.as_bytes());
    hasher.update(item.modified.to_rfc3339().as_bytes());
    format!("{THUMBNAIL_CACHE_PREFIX}{:x}", hasher.finalize())
}

pub fn clock(seconds: f64) -> String {
    let total = if seconds.is_finite() && seconds > 0.0 {
        seconds as u64
    } else {
        0
    };
    if total >= 3600 {
        format!(
            "{}:{:02}:{:02}",
            total / 3600,
            (total / 60) % 60,
            total % 60
        )
    } else {
        format!("{:02}:{:02}", total / 60, total % 60)
    }
}

pub fn default_data_dir() -> PathBuf {
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(xdg).join("vetra");
    }
    if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(home).join(".local/share/vetra");
    }
    std::env::temp_dir().join("vetra")
}

/// Migrates a sibling legacy `gobox` state directory into `target` (`.../vetra`)
/// when `target` does not yet contain user data.
///
/// Returns `Ok(true)` if migration occurred, `Ok(false)` if no migration was needed,
/// or `Err(...)` if the legacy directory could not be moved (leaving legacy data intact).
pub fn migrate_legacy_data_dir(target: &Path) -> Result<bool, String> {
    if target.file_name().and_then(|n| n.to_str()) != Some("vetra") {
        return Ok(false);
    }
    let Some(parent) = target.parent() else {
        return Ok(false);
    };
    let legacy = parent.join("gobox");
    if !legacy.is_dir() {
        return Ok(false);
    }

    if target.exists() {
        if !target.is_dir() {
            return Ok(false);
        }
        let mut entries = fs::read_dir(target)
            .map_err(|e| format!("检查状态目录 {} 失败: {e}", target.display()))?;
        if entries.next().is_some() {
            return Ok(false);
        }
        fs::remove_dir(target)
            .map_err(|e| format!("清理空状态目录 {} 失败: {e}", target.display()))?;
    }

    fs::rename(&legacy, target).map_err(|e| {
        format!(
            "迁移旧 GoBox 状态目录 {} -> {} 失败: {e}",
            legacy.display(),
            target.display()
        )
    })?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn library_persistence_and_discovery() {
        let dir = tempfile::tempdir().expect("tempdir");
        let video = dir.path().join("电影.MKV");
        fs::write(&video, b"fixture").expect("write video");
        fs::write(dir.path().join("ignore.txt"), b"").expect("write txt");
        #[cfg(unix)]
        std::os::unix::fs::symlink(dir.path(), dir.path().join("loop")).expect("symlink");

        let items = discover(&[dir.path().to_path_buf(), video.clone()]).expect("discover");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "电影");

        let state_dir = tempfile::tempdir().expect("state tempdir");
        let state_file = state_dir.path().join("library.json");
        let mut lib = Library::load(&state_file).expect("load empty");
        assert_eq!(lib.volume, 80.0);

        lib.merge(items.clone());
        lib.merge(items);
        assert_eq!(lib.items.len(), 1, "duplicate import must merge");

        lib.items[0].position = 32.0;
        lib.items[0].duration = 120.0;
        lib.items[0].favorite = true;
        lib.save().expect("save");

        let reloaded = Library::load(&state_file).expect("reload");
        assert_eq!(reloaded.items.len(), 1);
        assert_eq!(reloaded.items[0].position, 32.0);
        assert_eq!(reloaded.items[0].duration, 120.0);
        assert!(reloaded.items[0].favorite);

        fs::write(&state_file, b"broken").expect("corrupt");
        assert!(
            Library::load(&state_file).is_err(),
            "corrupt JSON must not be silently accepted"
        );
        assert_eq!(
            fs::read_to_string(&state_file).expect("read corrupt"),
            "broken",
            "corrupt state file must be preserved"
        );

        assert!(
            discover(&[dir.path().join("missing.mkv")]).is_err(),
            "missing path must error"
        );
    }

    #[test]
    fn library_accepts_null_items_from_go_schema() {
        let dir = tempfile::tempdir().expect("tempdir");
        let state_file = dir.path().join("library.json");
        fs::write(&state_file, "{\n  \"items\": null,\n  \"volume\": 80\n}").expect("write");

        let lib = Library::load(&state_file).expect("load null items");
        assert!(lib.items.is_empty());
        assert_eq!(lib.volume, 80.0);

        let null_vol_file = dir.path().join("library-null-vol.json");
        fs::write(&null_vol_file, r#"{"items": null, "volume": null}"#).expect("write");
        let lib2 = Library::load(&null_vol_file).expect("load null volume");
        assert!(lib2.items.is_empty());
        assert_eq!(lib2.volume, 80.0);

        let broken_file = dir.path().join("broken.json");
        fs::write(&broken_file, b"broken").expect("write broken");
        assert!(Library::load(&broken_file).is_err());
        assert_eq!(fs::read_to_string(&broken_file).expect("read"), "broken");
    }

    #[test]
    fn clock_formats_mm_ss_and_h_mm_ss() {
        assert_eq!(clock(-5.0), "00:00");
        assert_eq!(clock(65.9), "01:05");
        assert_eq!(clock(3661.0), "1:01:01");
    }

    #[test]
    fn migrate_legacy_data_dir_moves_gobox_into_missing_or_empty_vetra() {
        let root = tempfile::tempdir().expect("tempdir");
        let legacy = root.path().join("gobox");
        let target = root.path().join("vetra");
        fs::create_dir_all(legacy.join("thumbnails")).expect("legacy dir");
        fs::write(legacy.join("library.json"), r#"{"items":[],"volume":65}"#).expect("legacy lib");
        fs::write(legacy.join("thumbnails/a.jpg"), b"thumb").expect("legacy thumb");

        assert!(migrate_legacy_data_dir(&target).expect("migrate"));
        assert!(!legacy.exists(), "legacy dir should be moved");
        assert_eq!(
            fs::read_to_string(target.join("library.json")).expect("read migrated"),
            r#"{"items":[],"volume":65}"#
        );
        assert_eq!(
            fs::read(target.join("thumbnails/a.jpg")).expect("read migrated thumb"),
            b"thumb"
        );

        // Empty target directory is also replaced cleanly.
        let root2 = tempfile::tempdir().expect("tempdir 2");
        let legacy2 = root2.path().join("gobox");
        let target2 = root2.path().join("vetra");
        fs::create_dir_all(&legacy2).expect("legacy2");
        fs::create_dir_all(&target2).expect("empty target2");
        fs::write(legacy2.join("library.json"), r#"{"items":[],"volume":70}"#).expect("lib2");

        assert!(migrate_legacy_data_dir(&target2).expect("migrate over empty"));
        assert!(!legacy2.exists());
        assert_eq!(
            fs::read_to_string(target2.join("library.json")).expect("read migrated 2"),
            r#"{"items":[],"volume":70}"#
        );
    }

    #[test]
    fn migrate_legacy_data_dir_never_overwrites_existing_vetra_or_custom_dir() {
        let root = tempfile::tempdir().expect("tempdir");
        let legacy = root.path().join("gobox");
        let target = root.path().join("vetra");
        fs::create_dir_all(&legacy).expect("legacy");
        fs::create_dir_all(&target).expect("target");
        fs::write(legacy.join("library.json"), r#"{"items":[],"volume":40}"#).expect("legacy lib");
        fs::write(target.join("library.json"), r#"{"items":[],"volume":90}"#).expect("target lib");

        assert!(!migrate_legacy_data_dir(&target).expect("no-op when populated"));
        assert!(legacy.exists(), "legacy dir must remain untouched");
        assert_eq!(
            fs::read_to_string(target.join("library.json")).expect("read target"),
            r#"{"items":[],"volume":90}"#
        );

        let custom = root.path().join("custom-state");
        assert!(!migrate_legacy_data_dir(&custom).expect("no-op for custom dir"));
    }

    #[test]
    fn remove_paths_removes_only_matching_entries_and_persists() {
        let dir = tempfile::tempdir().expect("tempdir");
        let lib_path = dir.path().join("library.json");
        let mut lib = Library::load(&lib_path).expect("load empty");
        let now = Utc::now();
        lib.items = vec![
            Media {
                path: "/tmp/a.mp4".into(),
                title: "A".into(),
                size: 100,
                modified: now,
                position: 0.0,
                duration: 60.0,
                last_played: None,
                favorite: false,
            },
            Media {
                path: "/tmp/b.mp4".into(),
                title: "B".into(),
                size: 200,
                modified: now,
                position: 10.0,
                duration: 120.0,
                last_played: Some(now),
                favorite: true,
            },
            Media {
                path: "/tmp/c.mp4".into(),
                title: "C".into(),
                size: 300,
                modified: now,
                position: 0.0,
                duration: 180.0,
                last_played: None,
                favorite: false,
            },
        ];

        let targets: HashSet<String> = ["/tmp/a.mp4".to_owned(), "/tmp/c.mp4".to_owned()].into();
        let removed = lib.remove_paths(&targets);
        assert_eq!(removed.len(), 2);
        assert_eq!(lib.items.len(), 1);
        assert_eq!(lib.items[0].path, "/tmp/b.mp4");

        lib.save().expect("save after remove");
        let reloaded = Library::load(&lib_path).expect("reload");
        assert_eq!(reloaded.items.len(), 1);
        assert_eq!(reloaded.items[0].path, "/tmp/b.mp4");
    }

    fn test_media(path: &str) -> Media {
        Media {
            path: path.into(),
            title: path.into(),
            size: 100,
            modified: Utc::now(),
            position: 0.0,
            duration: 60.0,
            last_played: None,
            favorite: false,
        }
    }

    #[test]
    fn remove_in_folder_handles_nested_and_overlapping_kept_folders() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut lib = Library::load(dir.path().join("library.json")).expect("load");
        lib.items = vec![
            test_media("/media/videos/root.mp4"),
            test_media("/media/videos/fav/keep.mp4"),
            test_media("/media/videos/other/drop.mp4"),
            test_media("/media/videos2/sibling.mp4"),
            test_media("/downloads/standalone.mp4"),
        ];

        // Removing `/media/videos` while `/media/videos/fav` remains configured
        // must keep nested `/media/videos/fav/keep.mp4`, sibling `/media/videos2`,
        // and standalone files.
        let removed = lib.remove_in_folder(
            Path::new("/media/videos"),
            &[PathBuf::from("/media/videos/fav")],
        );
        let removed_paths: HashSet<String> = removed.into_iter().map(|m| m.path).collect();
        assert_eq!(
            removed_paths,
            HashSet::from([
                "/media/videos/root.mp4".to_owned(),
                "/media/videos/other/drop.mp4".to_owned(),
            ])
        );
        let remaining: Vec<&str> = lib.items.iter().map(|m| m.path.as_str()).collect();
        assert_eq!(
            remaining,
            vec![
                "/media/videos/fav/keep.mp4",
                "/media/videos2/sibling.mp4",
                "/downloads/standalone.mp4",
            ]
        );

        // Removing a child folder while its parent is still kept removes nothing.
        let removed_child = lib.remove_in_folder(
            Path::new("/media/videos/fav"),
            &[PathBuf::from("/media/videos")],
        );
        assert!(removed_child.is_empty());
        assert_eq!(lib.items.len(), 3);
    }

    #[test]
    fn prune_missing_in_folders_preserves_standalone_and_unscanned_items() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut lib = Library::load(dir.path().join("library.json")).expect("load");
        lib.items = vec![
            test_media("/media/movies/alive.mp4"),
            test_media("/media/movies/deleted.mp4"),
            test_media("/media/movies/sub/gone.mkv"),
            test_media("/media/movies2/unrelated.mp4"),
            test_media("/media/offline_drive/missing_folder.mp4"),
            test_media("/downloads/manual.mp4"),
        ];

        let scanned = vec![PathBuf::from("/media/movies")];
        let discovered = HashSet::from(["/media/movies/alive.mp4".to_owned()]);
        let pruned = lib.prune_missing_in_folders(&scanned, &discovered);
        let pruned_paths: HashSet<String> = pruned.into_iter().map(|m| m.path).collect();
        assert_eq!(
            pruned_paths,
            HashSet::from([
                "/media/movies/deleted.mp4".to_owned(),
                "/media/movies/sub/gone.mkv".to_owned(),
            ])
        );

        let remaining: Vec<&str> = lib.items.iter().map(|m| m.path.as_str()).collect();
        assert_eq!(
            remaining,
            vec![
                "/media/movies/alive.mp4",
                "/media/movies2/unrelated.mp4",
                "/media/offline_drive/missing_folder.mp4",
                "/downloads/manual.mp4",
            ]
        );
    }

    #[test]
    fn thumbnail_key_is_versioned_and_sensitive_to_path_and_mtime() {
        let mut a = test_media("/media/a.mp4");
        let b = test_media("/media/b.mp4");
        let key_a = thumbnail_key(&a);
        assert!(key_a.starts_with(THUMBNAIL_CACHE_PREFIX));
        assert_ne!(key_a, thumbnail_key(&b));

        a.modified += chrono::Duration::seconds(1);
        assert_ne!(key_a, thumbnail_key(&a));
    }
}
