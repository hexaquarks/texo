use std::{
    fs::{File, OpenOptions, TryLockError},
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use texo::theme::ThemeName;

const MAX_SETTINGS_BYTES: u64 = 16 * 1024;

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub resume_folder: Option<PathBuf>,
    #[serde(default)]
    pub keybindings: Keybindings,
    #[serde(default)]
    pub editor: EditorPreferences,
    #[serde(default)]
    pub theme: ThemeName,
    #[serde(default)]
    pub file_permission_mode: FilePermissionMode,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FilePermissionMode {
    #[default]
    Ask,
    ApproveSearches,
    FullAccess,
    WorkspaceOnly,
}

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct EditorPreferences {
    pub soft_wrap: bool,
    pub mode: EditingMode,
}

impl Default for EditorPreferences {
    fn default() -> Self {
        Self {
            soft_wrap: true,
            mode: EditingMode::Standard,
        }
    }
}

#[derive(Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum EditingMode {
    #[default]
    Standard,
    Vim,
}

impl EditingMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Standard => "Standard",
            Self::Vim => "Vim",
        }
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Keybindings {
    pub prefix: String,
}

impl Default for Keybindings {
    fn default() -> Self {
        Self {
            prefix: "ctrl+x".into(),
        }
    }
}

impl Settings {
    pub fn path() -> Result<PathBuf> {
        let base =
            directories::BaseDirs::new().context("Could not locate your configuration folder")?;
        Ok(config_path(
            base.home_dir(),
            base.config_dir(),
            std::env::var_os("XDG_CONFIG_HOME").as_deref(),
        ))
    }

    pub fn load(path: &Path) -> Result<Self> {
        match read_settings_text(path)? {
            Some(text) => Self::parse(&text),
            None => Ok(Self::default()),
        }
    }

    fn parse(text: &str) -> Result<Self> {
        let settings: Self = toml_edit::de::from_str(text).map_err(|_| {
            anyhow::anyhow!("Invalid config.toml. Check the setting names and TOML syntax")
        })?;
        crate::keybindings::Prefix::new(&settings.keybindings.prefix)?;
        Ok(settings)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        crate::keybindings::Prefix::new(&self.keybindings.prefix)?;
        let theme = self
            .theme
            .serialize(toml_edit::ser::ValueSerializer::new())?;
        Self::update_document(path, |document| {
            if let Some(folder) = &self.resume_folder {
                replace_config_value(
                    &mut document["resume_folder"],
                    folder.to_string_lossy().as_ref(),
                );
            }
            replace_config_value(&mut document["theme"], theme);
            replace_config_value(
                &mut document["keybindings"]["prefix"],
                self.keybindings.prefix.as_str(),
            );
            replace_config_value(&mut document["editor"]["soft_wrap"], self.editor.soft_wrap);
            replace_config_value(
                &mut document["editor"]["mode"],
                self.editor.mode.label().to_lowercase(),
            );
        })
    }

    pub fn save_file_permission_mode(path: &Path, mode: FilePermissionMode) -> Result<()> {
        let mode = mode.serialize(toml_edit::ser::ValueSerializer::new())?;
        Self::update_document(path, |document| {
            replace_config_value(&mut document["file_permission_mode"], mode);
        })
    }

    fn update_document(
        path: &Path,
        update: impl FnOnce(&mut toml_edit::DocumentMut),
    ) -> Result<()> {
        with_settings_lock(path, |parent| {
            let mut document = match read_settings_text(path)? {
                Some(text) => {
                    Self::parse(&text)?;
                    text.parse::<toml_edit::DocumentMut>()
                        .context("Could not edit config.toml")?
                }
                None => toml_edit::DocumentMut::new(),
            };

            update(&mut document);

            let text = document.to_string();
            ensure!(
                text.len() as u64 <= MAX_SETTINGS_BYTES,
                "Settings file is too large"
            );

            let mut file = tempfile::NamedTempFile::new_in(parent)?;
            file.write_all(text.as_bytes())?;
            file.persist(path).context("Could not save settings")?;
            Ok(())
        })
    }

    pub fn ensure_file(path: &Path) -> Result<()> {
        if path.exists() {
            return Ok(());
        }

        with_settings_lock(path, |parent| {
            if path.exists() {
                return Ok(());
            }

            let mut file = tempfile::NamedTempFile::new_in(parent)?;
            let defaults = concat!(
                "resume_folder = \"~/resumes\"\n\n",
                "[keybindings]\nprefix = \"ctrl+x\"\n\n",
                "[editor]\nsoft_wrap = true\nmode = \"standard\"\n",
            );
            file.write_all(defaults.as_bytes())?;
            file.persist_noclobber(path)
                .context("Could not create config.toml")?;
            Ok(())
        })
    }
}

fn replace_config_value(item: &mut toml_edit::Item, value: impl Into<toml_edit::Value>) {
    let mut value = value.into();
    if let Some(current) = item.as_value() {
        *value.decor_mut() = current.decor().clone();
    }
    *item = toml_edit::Item::Value(value);
}

fn read_settings_text(path: &Path) -> Result<Option<String>> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).context("Could not read settings"),
    };

    let mut bytes = Vec::new();
    file.take(MAX_SETTINGS_BYTES + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= MAX_SETTINGS_BYTES,
        "Settings file is too large"
    );

    let text = String::from_utf8(bytes).context("Config must be UTF-8 text")?;
    Ok(Some(text))
}

fn with_settings_lock(path: &Path, update: impl FnOnce(&Path) -> Result<()>) -> Result<()> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut lock_name = path
        .file_name()
        .context("Settings need a file name")?
        .to_os_string();
    lock_name.push(".lock");
    let lock_path = parent.join(lock_name);

    std::fs::create_dir_all(parent).context("Could not create the settings folder")?;
    // The config file is replaced on save. Keep the lock on a separate file that stays in place.
    match std::fs::symlink_metadata(&lock_path) {
        Ok(metadata) => ensure!(metadata.is_file(), "Settings lock must be a regular file"),
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(error).context("Could not inspect the settings lock"),
    }
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(lock_path)
        .context("Could not open the settings lock")?;
    ensure!(
        lock.metadata()?.is_file(),
        "Settings lock must be a regular file"
    );

    match lock.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => {
            bail!("Settings are busy in another Texo window. Try again.")
        }
        Err(TryLockError::Error(error)) => return Err(error).context("Could not lock settings"),
    }

    let result = update(parent);
    let _ = lock.unlock();
    result
}

/// Ask macOS for a text editor rather than relying on a .toml file association.
pub fn open_editor(path: &Path) -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        let status = text_editor_command(path).status()?;
        ensure!(status.success(), "Could not launch the text editor");
        Ok(())
    }

    #[cfg(not(target_os = "macos"))]
    {
        open::that_detached(path).map_err(Into::into)
    }
}

#[cfg(target_os = "macos")]
fn text_editor_command(path: &Path) -> std::process::Command {
    let mut command = std::process::Command::new("/usr/bin/open");
    command
        .arg("-t")
        .arg(path)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    command
}

fn config_path(home: &Path, windows_config: &Path, xdg: Option<&std::ffi::OsStr>) -> PathBuf {
    if cfg!(windows) {
        return windows_config.join("texo/config.toml");
    }

    let base = xdg
        .map(Path::new)
        .filter(|path| path.is_absolute())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| home.join(".config"));
    base.join("texo/config.toml")
}

pub fn resume_folder(input: &str) -> Result<PathBuf> {
    let input = input.trim();
    ensure!(!input.is_empty(), "Enter a resume folder");
    ensure!(!input.contains(['\r', '\n']), "Enter a single folder path");

    let path = crate::path_completion::PathField::Workspace.resolve(input)?;
    let path = path.canonicalize().context("Choose an existing folder")?;
    ensure!(path.is_dir(), "Choose a folder, not a file");
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn config_opener_requests_a_text_editor_and_keeps_paths_as_one_argument() {
        let path = Path::new("/tmp/folder with spaces/config.toml");
        let command = text_editor_command(path);
        let arguments: Vec<_> = command.get_args().collect();

        assert_eq!(command.get_program(), "/usr/bin/open");
        assert_eq!(arguments, [std::ffi::OsStr::new("-t"), path.as_os_str()]);
    }

    #[test]
    fn config_paths_use_xdg_or_home_on_unix() {
        if cfg!(windows) {
            assert_eq!(
                config_path(Path::new("/home/user"), Path::new("/appdata"), None),
                PathBuf::from("/appdata/texo/config.toml")
            );
            return;
        }

        let home = Path::new("/home/user");
        assert_eq!(
            config_path(home, home, None),
            home.join(".config/texo/config.toml")
        );
        assert_eq!(
            config_path(home, home, Some(std::ffi::OsStr::new("/custom"))),
            PathBuf::from("/custom/texo/config.toml")
        );
        assert_eq!(
            config_path(home, home, Some(std::ffi::OsStr::new("relative"))),
            home.join(".config/texo/config.toml")
        );
    }

    #[test]
    fn config_creation_preserves_existing_files_and_saves_keep_comments_and_prefix() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("config.toml");
        Settings::ensure_file(&path)?;
        assert_eq!(Settings::load(&path)?.keybindings.prefix, "ctrl+x");

        let original = r#"# My preferences
resume_folder = "~/resumes"

# Keyboard shortcuts
[keybindings]
prefix = "ctrl+a"
"#;
        std::fs::write(&path, original)?;
        Settings::ensure_file(&path)?;
        assert_eq!(std::fs::read_to_string(&path)?, original);

        let mut settings = Settings::load(&path)?;
        settings.resume_folder = Some(directory.path().to_path_buf());
        settings.save(&path)?;
        let saved = std::fs::read_to_string(&path)?;
        assert!(saved.contains("# My preferences") && saved.contains("# Keyboard shortcuts"));
        assert_eq!(Settings::load(&path)?.keybindings.prefix, "ctrl+a");
        Ok(())
    }

    #[test]
    fn invalid_keys_and_unknown_fields_are_rejected_without_echoing_contents() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("config.toml");
        for content in [
            "[keybindings]\nprefix = \"typo-value\"",
            "api_key = \"secret-value\"",
            "[keybindings]\nunknown = true",
        ] {
            std::fs::write(&path, content)?;
            let error = Settings::load(&path)
                .err()
                .expect("invalid config")
                .to_string();
            assert!(!error.contains("secret-value") && !error.contains("typo-value"));
        }
        Ok(())
    }

    #[test]
    fn theme_setting_round_trips_without_replacing_existing_comments() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("config.toml");
        assert_eq!(Settings::load(&path)?.theme, ThemeName::Texo);
        std::fs::write(
            &path,
            "# Appearance\ntheme = \"nord\" # Keep this comment\n",
        )?;

        let settings = Settings::load(&path)?;
        assert_eq!(settings.theme, ThemeName::Nord);
        settings.save(&path)?;

        let saved = std::fs::read_to_string(&path)?;
        assert!(saved.contains("theme = \"nord\" # Keep this comment"));
        assert!(saved.contains("# Appearance"));
        Ok(())
    }

    #[test]
    fn settings_round_trip_without_authentication_fields() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let file = directory.path().join("config/config.toml");
        assert!(Settings::load(&file)?.resume_folder.is_none());
        let root = directory.path().canonicalize()?;
        Settings {
            resume_folder: Some(root.clone()),
            ..Settings::default()
        }
        .save(&file)?;
        assert_eq!(Settings::load(&file)?.resume_folder, Some(root));
        let contents = std::fs::read_to_string(file)?;
        assert!(!contents.contains("api_key"));
        Ok(())
    }

    #[test]
    fn invalid_oversized_and_unwritable_settings_fail() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let file = directory.path().join("config.toml");
        for contents in [
            "invalid".to_owned(),
            "x".repeat(MAX_SETTINGS_BYTES as usize + 1),
        ] {
            std::fs::write(&file, contents)?;
            assert!(Settings::load(&file).is_err());
        }
        assert!(Settings::default().save(&file.join("config.toml")).is_err());
        Ok(())
    }

    #[test]
    fn folder_paths_accept_spaces_and_reject_missing_paths_and_files() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let folder = directory.path().join("My resumes");
        std::fs::create_dir(&folder)?;
        assert_eq!(
            resume_folder(folder.to_str().unwrap())?,
            folder.canonicalize()?
        );
        let file = directory.path().join("main.tex");
        std::fs::write(&file, "source")?;
        assert!(resume_folder(file.to_str().unwrap()).is_err());
        assert!(resume_folder(directory.path().join("missing").to_str().unwrap()).is_err());
        assert!(resume_folder("  ").is_err());
        assert_eq!(
            resume_folder("~")?,
            directories::BaseDirs::new()
                .unwrap()
                .home_dir()
                .canonicalize()?
        );
        Ok(())
    }
}

#[cfg(test)]
mod editor_preference_tests {
    use super::*;

    #[test]
    fn editing_mode_defaults_to_standard_and_vim_round_trips() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("config.toml");
        let mut settings = Settings::load(&path)?;
        assert!(settings.editor.mode == EditingMode::Standard);
        settings.editor.mode = EditingMode::Vim;
        settings.save(&path)?;
        assert!(Settings::load(&path)?.editor.mode == EditingMode::Vim);
        std::fs::write(&path, "[editor]\nmode = \"invalid\"\n")?;
        assert!(Settings::load(&path).is_err());
        Ok(())
    }
}

#[cfg(test)]
mod file_permission_mode_tests {
    use super::*;

    #[test]
    fn config_writers_share_a_nonblocking_lock() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("config.toml");
        let lock = std::fs::File::create(directory.path().join("config.toml.lock"))?;
        lock.try_lock()?;

        let original = "# Keep this comment\n[keybindings]\nprefix = \"ctrl+a\" # Keep this too\n";
        std::fs::write(&path, original)?;
        let mut stale_settings = Settings::load(&path)?;
        stale_settings.editor.mode = EditingMode::Vim;

        assert!(
            stale_settings
                .save(&path)
                .unwrap_err()
                .to_string()
                .contains("busy")
        );
        assert!(
            Settings::save_file_permission_mode(&path, FilePermissionMode::WorkspaceOnly)
                .unwrap_err()
                .to_string()
                .contains("busy")
        );
        assert_eq!(std::fs::read_to_string(&path)?, original);

        let missing = directory.path().join("other").join("config.toml");
        std::fs::create_dir(missing.parent().unwrap())?;
        let other_lock = std::fs::File::create(missing.with_file_name("config.toml.lock"))?;
        other_lock.try_lock()?;
        assert!(
            Settings::ensure_file(&missing)
                .unwrap_err()
                .to_string()
                .contains("busy")
        );
        assert!(!missing.exists());

        lock.unlock()?;
        Settings::save_file_permission_mode(&path, FilePermissionMode::WorkspaceOnly)?;
        stale_settings.save(&path)?;

        let saved = Settings::load(&path)?;
        assert_eq!(
            saved.file_permission_mode,
            FilePermissionMode::WorkspaceOnly
        );
        assert!(saved.editor.mode == EditingMode::Vim);
        assert_eq!(saved.keybindings.prefix, "ctrl+a");
        let text = std::fs::read_to_string(path)?;
        assert!(text.contains("# Keep this comment"));
        assert!(text.contains("# Keep this too"));
        Ok(())
    }

    #[test]
    fn mode_defaults_to_ask_and_saving_preserves_other_config() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("config.toml");
        let original = "# My keyboard shortcut\n[keybindings]\nprefix = \"ctrl+a\"\n";
        std::fs::write(&path, original)?;
        assert_eq!(
            Settings::load(&path)?.file_permission_mode,
            FilePermissionMode::Ask
        );

        Settings::save_file_permission_mode(&path, FilePermissionMode::WorkspaceOnly)?;
        assert_eq!(
            Settings::load(&path)?.file_permission_mode,
            FilePermissionMode::WorkspaceOnly
        );
        assert!(std::fs::read_to_string(&path)?.contains(original));

        Settings::default().save(&path)?;
        assert_eq!(
            Settings::load(&path)?.file_permission_mode,
            FilePermissionMode::WorkspaceOnly
        );
        Ok(())
    }
}
