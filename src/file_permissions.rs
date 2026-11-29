use std::{
    collections::BTreeSet,
    fs::{self, File, Metadata, OpenOptions},
    io::{ErrorKind, Read, Write},
    path::{Component, Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

const STORE_NAME: &str = "file-permissions.json";
const LOCK_NAME: &str = "file-permissions.lock";
const MAX_STORE_BYTES: u64 = 256 * 1024;

// OpenOptionsExt takes Unix mode bits when creating the lock with owner-only access.
#[cfg(unix)]
const OWNER_READ_WRITE: u32 = 0o600;

#[cfg(unix)]
const GROUP_AND_OTHER_ACCESS: u32 = 0o077;

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FileOperation {
    ReadFile,
    ListDirectory,
}

#[derive(Clone, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(deny_unknown_fields)]
pub struct FilePermission {
    workspace: PathBuf,
    path: PathBuf,
    operation: FileOperation,
}

impl FilePermission {
    pub fn new(workspace: &Path, path: &Path, operation: FileOperation) -> Result<Self> {
        let workspace = workspace
            .canonicalize()
            .context("Could not resolve the workspace folder")?;
        ensure!(workspace.is_dir(), "Workspace must be a folder");

        let path = path
            .canonicalize()
            .context("Could not resolve the requested path")?;
        let metadata = path
            .metadata()
            .context("Could not inspect the requested path")?;
        match operation {
            FileOperation::ReadFile => ensure!(metadata.is_file(), "Choose a regular file"),
            FileOperation::ListDirectory => ensure!(metadata.is_dir(), "Choose a folder"),
        }

        Ok(Self {
            workspace,
            path,
            operation,
        })
    }

    pub fn workspace(&self) -> &Path {
        &self.workspace
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn operation(&self) -> FileOperation {
        self.operation
    }

    /// Recheck the scope after a prompt, since a path can change while the user is deciding.
    pub fn verify(&self) -> Result<()> {
        let current = Self::new(&self.workspace, &self.path, self.operation)?;
        ensure!(&current == self, "The permission path changed");
        Ok(())
    }
}

pub struct FilePermissions {
    path: PathBuf,
}

impl FilePermissions {
    pub fn new(settings_path: &Path) -> Self {
        Self {
            path: settings_path.with_file_name(STORE_NAME),
        }
    }

    pub fn is_remembered(&self, grant: &FilePermission) -> Result<bool> {
        grant.verify()?;
        Ok(self.load()?.contains(grant))
    }

    pub fn remember(&self, grant: &FilePermission) -> Result<()> {
        grant.verify()?;
        self.update(|grants| grants.insert(grant.clone()))
    }

    pub fn list(&self) -> Result<Vec<FilePermission>> {
        Ok(self.load()?.into_iter().collect())
    }

    pub fn revoke(&self, grant: &FilePermission) -> Result<()> {
        self.update(|grants| grants.remove(grant))
    }

    fn load(&self) -> Result<BTreeSet<FilePermission>> {
        match fs::symlink_metadata(&self.path) {
            Ok(metadata) => require_private_file(&metadata)?,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(BTreeSet::new()),
            Err(error) => return Err(error).context("Could not inspect file permissions"),
        }

        let file = File::open(&self.path).context("Could not open file permissions")?;
        require_private_file(&file.metadata()?)?;
        let mut bytes = Vec::new();
        file.take(MAX_STORE_BYTES + 1)
            .read_to_end(&mut bytes)
            .context("Could not read file permissions")?;
        ensure!(
            bytes.len() as u64 <= MAX_STORE_BYTES,
            "File permissions are too large"
        );

        let grants: BTreeSet<FilePermission> = serde_json::from_slice(&bytes)
            .map_err(|_| anyhow::anyhow!("Saved file permissions are invalid"))?;
        ensure!(
            grants.iter().all(|grant| {
                is_absolute_normalized(grant.workspace()) && is_absolute_normalized(grant.path())
            }),
            "Saved file permissions contain an invalid path"
        );
        Ok(grants)
    }

    fn update(&self, change: impl FnOnce(&mut BTreeSet<FilePermission>) -> bool) -> Result<()> {
        let parent = self
            .path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent).context("Could not create the settings folder")?;

        // The store is atomically replaced. Keep the lock on a separate, stable file.
        let lock = open_lock(&parent.join(LOCK_NAME))?;
        lock.try_lock()
            .context("File permissions are busy in another Texo window. Try again.")?;

        let result = self.update_locked(parent, change);
        let _ = lock.unlock();
        result
    }

    fn update_locked(
        &self,
        parent: &Path,
        change: impl FnOnce(&mut BTreeSet<FilePermission>) -> bool,
    ) -> Result<()> {
        let mut grants = self.load()?;
        if !change(&mut grants) {
            return Ok(());
        }

        let bytes = serde_json::to_vec(&grants).context("Could not encode file permissions")?;
        ensure!(
            bytes.len() as u64 <= MAX_STORE_BYTES,
            "File permissions are too large"
        );

        let mut file = tempfile::NamedTempFile::new_in(parent)?;
        file.write_all(&bytes)?;
        file.as_file().sync_all()?;
        file.persist(&self.path)
            .context("Could not save file permissions")?;
        Ok(())
    }
}

fn is_absolute_normalized(path: &Path) -> bool {
    let normalized: PathBuf = path.components().collect();
    path.is_absolute()
        && !path.components().any(|part| part == Component::ParentDir)
        && path.as_os_str() == normalized.as_os_str()
}

fn open_lock(path: &Path) -> Result<File> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => require_private_file(&metadata)?,
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(error).context("Could not inspect the file permissions lock"),
    }

    let mut options = OpenOptions::new();
    options.create(true).truncate(false).read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(OWNER_READ_WRITE);
    }

    let lock = options
        .open(path)
        .context("Could not open the file permissions lock")?;
    require_private_file(&lock.metadata()?)?;
    Ok(lock)
}

fn require_private_file(metadata: &Metadata) -> Result<()> {
    ensure!(
        metadata.is_file(),
        "Saved file permissions require regular files"
    );

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        ensure!(
            metadata.permissions().mode() & GROUP_AND_OTHER_ACCESS == 0,
            "Saved file permissions must be private to the file owner"
        );
    }

    Ok(())
}
