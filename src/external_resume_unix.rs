use std::{
    fs::File,
    io::Read,
    os::fd::OwnedFd,
    path::{Component, Path, PathBuf},
    sync::atomic::AtomicBool,
};

use anyhow::{Context, Result, ensure};
use rustix::{
    fs::{self, AtFlags, Dir, FileType, Mode, OFlags, Stat},
    io::Errno,
};
use serde::Serialize;
use serde_json::{Value, json};

use crate::{
    file_permissions::{FileOperation, FilePermission},
    pdf_import,
    resume_tools::MAX_DRAFT_BYTES,
};

use super::{ExternalAccess, MAX_FILTER_BYTES, MAX_MATCHES, MAX_PATH_BYTES};

const MAX_DIRECTORY_ENTRIES: usize = 1_000;
const DIRECTORY_FLAGS: OFlags = OFlags::RDONLY
    .union(OFlags::CLOEXEC)
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW);
const SOURCE_FLAGS: OFlags = OFlags::RDONLY
    .union(OFlags::CLOEXEC)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::NONBLOCK)
    .union(OFlags::NOCTTY);

#[derive(Serialize)]
struct SearchMatch {
    name: String,
    size_bytes: u64,
}

pub fn search(
    workspace: &Path,
    directory: &str,
    name_contains: &str,
    access: &dyn ExternalAccess,
    cancelled: &AtomicBool,
) -> Result<Value> {
    ensure!(
        name_contains.len() <= MAX_FILTER_BYTES
            && displayable(name_contains)
            && !name_contains.contains(['/', '\\']),
        "Search by a short filename fragment"
    );

    let path = requested_directory(directory)?;
    let directory = authorize_target(
        workspace,
        &path,
        FileOperation::ListDirectory,
        access,
        cancelled,
    )?;
    let filter = name_contains.to_lowercase();
    let mut matches = Vec::new();
    let mut truncated = false;

    for (index, entry) in Dir::read_from(&directory)?.enumerate() {
        access.check_active(cancelled)?;
        if index == MAX_DIRECTORY_ENTRIES || matches.len() == MAX_MATCHES {
            truncated = true;
            break;
        }

        if let Some(found) = search_match(&directory, entry?.file_name(), &filter)? {
            matches.push(found);
        }
    }

    access.check_active(cancelled)?;
    matches.sort_by(|left, right| left.name.cmp(&right.name));

    Ok(json!({"directory": path, "matches": matches, "truncated": truncated}))
}

pub fn read_source(
    workspace: &Path,
    source: &str,
    access: &dyn ExternalAccess,
    cancelled: &AtomicBool,
) -> Result<String> {
    let path = requested_path(source)?;
    let is_pdf = pdf_import::has_pdf_extension(path);
    ensure!(is_tex(path) || is_pdf, "Choose one .tex or .pdf file");

    let descriptor = authorize_target(workspace, path, FileOperation::ReadFile, access, cancelled)?;
    if is_pdf {
        access.check_active(cancelled)?;
        let tex = pdf_import::convert_approved_file(File::from(descriptor), cancelled)?;
        access.check_active(cancelled)?;
        return Ok(tex);
    }

    let metadata = fs::fstat(&descriptor)?;
    let size = u64::try_from(metadata.st_size).context("Invalid file size")?;
    ensure!(size <= MAX_DRAFT_BYTES as u64, "Resume TeX is too large");

    access.check_active(cancelled)?;
    let mut tex = String::new();
    File::from(descriptor)
        .take(MAX_DRAFT_BYTES as u64 + 1)
        .read_to_string(&mut tex)
        .context("Could not read UTF-8 from the selected .tex file")?;
    access.check_active(cancelled)?;
    ensure!(tex.len() <= MAX_DRAFT_BYTES, "Resume TeX is too large");

    Ok(tex)
}

fn authorize_target(
    workspace: &Path,
    path: &Path,
    operation: FileOperation,
    access: &dyn ExternalAccess,
    cancelled: &AtomicBool,
) -> Result<OwnedFd> {
    access.check_active(cancelled)?;

    let outside = !path.starts_with(workspace);
    if outside {
        access.check_outside_path(cancelled)?;
    }

    // Keep the original object open while waiting so even an unlinked inode cannot be reused.
    let descriptor = match operation {
        FileOperation::ListDirectory => open_directory(path)?,
        FileOperation::ReadFile => open_source(path)?,
    };
    let original = fs::fstat(&descriptor)?;

    if outside {
        let permission = FilePermission::new(workspace, path, operation)?;
        ensure!(
            permission.path() == path && permission.workspace() == workspace,
            "Use the canonical path without symlinks"
        );

        access.authorize_checked(&permission, cancelled, &|| {
            access.check_outside_path(cancelled)?;
            permission.verify()?;
            verify_pinned_target(path, operation, &original)
        })?;
    } else {
        access.check_active(cancelled)?;
        verify_pinned_target(path, operation, &original)?;
    }

    Ok(descriptor)
}

fn verify_pinned_target(path: &Path, operation: FileOperation, original: &Stat) -> Result<()> {
    let current = match operation {
        FileOperation::ListDirectory => fs::fstat(open_directory(path)?)?,
        FileOperation::ReadFile => {
            let (parent, name) = open_parent(path)?;
            fs::statat(parent, name, AtFlags::SYMLINK_NOFOLLOW)?
        }
    };
    validate_type(&current, operation)?;
    require_same_object(original, &current)
}

fn open_source(path: &Path) -> Result<OwnedFd> {
    let (parent, name) = open_parent(path)?;
    let initial = fs::statat(&parent, name, AtFlags::SYMLINK_NOFOLLOW)?;
    validate_type(&initial, FileOperation::ReadFile)?;

    // A FIFO substituted between stat and open must never block the worker.
    let descriptor = fs::openat(&parent, name, SOURCE_FLAGS, Mode::empty())
        .context("Could not open the selected resume file")?;
    let metadata = fs::fstat(&descriptor)?;
    validate_type(&metadata, FileOperation::ReadFile)?;
    require_same_object(&initial, &metadata)?;

    Ok(descriptor)
}

fn require_same_object(original: &Stat, current: &Stat) -> Result<()> {
    ensure!(
        current.st_dev == original.st_dev && current.st_ino == original.st_ino,
        "The requested path changed during approval. Request it again."
    );
    Ok(())
}

fn validate_type(metadata: &Stat, operation: FileOperation) -> Result<()> {
    let file_type = FileType::from_raw_mode(metadata.st_mode);
    match operation {
        FileOperation::ListDirectory => {
            ensure!(file_type == FileType::Directory, "Choose a folder")
        }
        FileOperation::ReadFile => ensure!(
            file_type == FileType::RegularFile && metadata.st_nlink == 1,
            "Choose a regular resume file without hard links"
        ),
    }
    Ok(())
}

fn open_directory(path: &Path) -> Result<OwnedFd> {
    let mut directory = fs::open("/", DIRECTORY_FLAGS, Mode::empty())?;

    // Open each component relative to a pinned directory, with symlinks disabled at every step.
    for component in path.components() {
        if let Component::Normal(name) = component {
            directory = fs::openat(&directory, name, DIRECTORY_FLAGS, Mode::empty())
                .context("Could not open the requested directory without following symlinks")?;
        }
    }

    Ok(directory)
}

fn open_parent(path: &Path) -> Result<(OwnedFd, &std::ffi::OsStr)> {
    let name = path.file_name().context("Choose a resume filename")?;
    let parent = path
        .parent()
        .context("The resume file needs a parent folder")?;

    Ok((open_directory(parent)?, name))
}

fn search_match(
    directory: &OwnedFd,
    name: &std::ffi::CStr,
    filter: &str,
) -> Result<Option<SearchMatch>> {
    let Ok(filename) = name.to_str() else {
        return Ok(None);
    };
    let path = Path::new(filename);
    if !(is_tex(path) || pdf_import::has_pdf_extension(path))
        || !displayable(filename)
        || filename.contains('\\')
        || !filename.to_lowercase().contains(filter)
    {
        return Ok(None);
    }

    let metadata = match fs::statat(directory, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(metadata) => metadata,
        Err(Errno::NOENT) => return Ok(None),
        Err(error) => return Err(error).context("Could not inspect a matching resume file"),
    };
    if validate_type(&metadata, FileOperation::ReadFile).is_err() {
        return Ok(None);
    }

    Ok(Some(SearchMatch {
        name: filename.into(),
        size_bytes: metadata.st_size.try_into().context("Invalid file size")?,
    }))
}

fn is_tex(path: &Path) -> bool {
    path.extension().is_some_and(|extension| extension == "tex")
}

fn requested_directory(value: &str) -> Result<PathBuf> {
    let Some(relative) = value.strip_prefix("~/") else {
        return Ok(requested_path(value)?.to_path_buf());
    };
    ensure!(
        !relative.is_empty() && !relative.starts_with('/'),
        "Use a folder path such as ~/Downloads"
    );

    let home = directories::BaseDirs::new().context("Could not locate the home directory")?;
    let expanded = home.home_dir().join(relative);
    let expanded = expanded.to_str().context("Use a UTF-8 directory path")?;
    Ok(requested_path(expanded)?.to_path_buf())
}

fn requested_path(value: &str) -> Result<&Path> {
    ensure!(
        value.len() <= MAX_PATH_BYTES && displayable(value) && !value.contains('\\'),
        "Use an absolute path with ordinary filename characters"
    );
    let path = Path::new(value);
    ensure!(path.is_absolute(), "Use an absolute path");
    ensure!(
        path.components()
            .all(|part| matches!(part, Component::RootDir | Component::Normal(_)))
            && path.components().collect::<PathBuf>().as_os_str() == path.as_os_str(),
        "Use an absolute path without '.', '..', or extra separators"
    );
    Ok(path)
}

fn displayable(value: &str) -> bool {
    value.chars().all(|character| {
        // Rust's debug escaping also recognizes invisible formatting marks such as bidi overrides.
        let mut escaped = character.escape_debug();
        !character.is_control()
            && !matches!((escaped.next(), escaped.next()), (Some('\\'), Some('u')))
    })
}
