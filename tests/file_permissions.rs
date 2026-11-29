use std::{fs, path::PathBuf};

use anyhow::Result;
use texo::file_permissions::{FileOperation, FilePermission, FilePermissions};

struct Fixture {
    _directory: tempfile::TempDir,
    settings: PathBuf,
    workspace: PathBuf,
    external: PathBuf,
    resume: PathBuf,
}

impl Fixture {
    fn new() -> Result<Self> {
        let directory = tempfile::tempdir()?;
        let settings = directory.path().join("config/config.toml");
        let workspace = directory.path().join("workspace");
        let external = directory.path().join("external");
        fs::create_dir(&workspace)?;
        fs::create_dir(&external)?;
        let resume = external.join("example.tex");
        fs::write(&resume, "Synthetic resume")?;

        Ok(Self {
            _directory: directory,
            settings,
            workspace,
            external,
            resume,
        })
    }
}

#[test]
fn grants_default_to_denied_and_revocation_survives_restart() -> Result<()> {
    let fixture = Fixture::new()?;
    let grant = FilePermission::new(&fixture.workspace, &fixture.resume, FileOperation::ReadFile)?;
    let store = FilePermissions::new(&fixture.settings);
    assert!(!store.is_remembered(&grant)?);
    assert!(store.list()?.is_empty());
    assert!(!fixture.settings.parent().unwrap().exists());

    store.remember(&grant)?;
    store.remember(&grant)?;

    let restarted = FilePermissions::new(&fixture.settings);
    assert!(restarted.is_remembered(&grant)?);
    assert_eq!(restarted.list()?, std::slice::from_ref(&grant));
    restarted.revoke(&grant)?;

    let restarted = FilePermissions::new(&fixture.settings);
    assert!(!restarted.is_remembered(&grant)?);
    assert!(restarted.list()?.is_empty());
    Ok(())
}

#[test]
fn grants_are_specific_to_workspace_operation_and_exact_path() -> Result<()> {
    let fixture = Fixture::new()?;
    let store = FilePermissions::new(&fixture.settings);
    let list = FilePermission::new(
        &fixture.workspace,
        &fixture.external,
        FileOperation::ListDirectory,
    )?;
    let read = FilePermission::new(&fixture.workspace, &fixture.resume, FileOperation::ReadFile)?;
    let other_resume = fixture.external.join("other.tex");
    fs::write(&other_resume, "Another synthetic resume")?;
    let other_read =
        FilePermission::new(&fixture.workspace, &other_resume, FileOperation::ReadFile)?;
    let child = fixture.external.join("child");
    fs::create_dir(&child)?;
    let child_list = FilePermission::new(&fixture.workspace, &child, FileOperation::ListDirectory)?;
    let other_workspace = fixture.workspace.join("other");
    fs::create_dir(&other_workspace)?;
    let other_workspace_read =
        FilePermission::new(&other_workspace, &fixture.resume, FileOperation::ReadFile)?;

    store.remember(&list)?;
    assert!(store.is_remembered(&list)?);
    assert!(!store.is_remembered(&child_list)?);
    assert!(!store.is_remembered(&read)?);

    store.remember(&read)?;
    assert!(!store.is_remembered(&other_read)?);
    assert!(!store.is_remembered(&other_workspace_read)?);
    assert!(
        FilePermission::new(
            &fixture.workspace,
            &fixture.resume,
            FileOperation::ListDirectory
        )
        .is_err()
    );
    assert!(
        FilePermission::new(
            &fixture.workspace,
            &fixture.external,
            FileOperation::ReadFile
        )
        .is_err()
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn aliases_resolve_to_the_confirmed_path_and_cannot_retarget_a_grant() -> Result<()> {
    use std::os::unix::fs::symlink;

    let fixture = Fixture::new()?;
    let store = FilePermissions::new(&fixture.settings);
    let alias = fixture.external.join("alias.tex");
    symlink(&fixture.resume, &alias)?;
    let grant = FilePermission::new(&fixture.workspace, &alias, FileOperation::ReadFile)?;
    assert_eq!(grant.workspace(), fixture.workspace.canonicalize()?);
    assert_eq!(grant.path(), fixture.resume.canonicalize()?);
    assert_eq!(grant.operation(), FileOperation::ReadFile);
    store.remember(&grant)?;

    let replacement = fixture.external.join("replacement.tex");
    fs::write(&replacement, "Another synthetic resume")?;
    fs::remove_file(&fixture.resume)?;
    symlink(&replacement, &fixture.resume)?;

    let retargeted = FilePermission::new(&fixture.workspace, &alias, FileOperation::ReadFile)?;
    assert!(!store.is_remembered(&retargeted)?);
    assert!(store.is_remembered(&grant).is_err());
    assert!(store.remember(&grant).is_err());
    store.revoke(&grant)?;
    assert!(store.list()?.is_empty());
    Ok(())
}

#[cfg(unix)]
#[test]
fn corrupt_insecure_or_symlinked_store_fails_closed() -> Result<()> {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let fixture = Fixture::new()?;
    let store = FilePermissions::new(&fixture.settings);
    let grant = FilePermission::new(&fixture.workspace, &fixture.resume, FileOperation::ReadFile)?;
    store.remember(&grant)?;

    let path = fixture.settings.with_file_name("file-permissions.json");
    let private_mode = fs::metadata(&path)?.permissions().mode();
    let readable_by_everyone = fs::Permissions::from_mode(0o644);
    fs::set_permissions(&path, readable_by_everyone)?;
    assert!(store.is_remembered(&grant).is_err());
    fs::set_permissions(&path, fs::Permissions::from_mode(private_mode))?;
    assert!(store.is_remembered(&grant)?);

    let moved = path.with_extension("bak");
    fs::rename(&path, &moved)?;
    symlink(&moved, &path)?;
    assert!(store.is_remembered(&grant).is_err());
    fs::remove_file(&path)?;
    fs::rename(&moved, &path)?;

    let invalid = b"{broken";
    fs::write(&path, invalid)?;
    assert!(store.is_remembered(&grant).is_err());
    assert!(store.remember(&grant).is_err());
    assert!(store.revoke(&grant).is_err());
    assert_eq!(fs::read(&path)?, invalid);
    Ok(())
}

#[test]
fn lock_contention_preserves_grants_across_instances() -> Result<()> {
    let fixture = Fixture::new()?;
    let store = FilePermissions::new(&fixture.settings);
    let second_store = FilePermissions::new(&fixture.settings);
    let read = FilePermission::new(&fixture.workspace, &fixture.resume, FileOperation::ReadFile)?;
    let list = FilePermission::new(
        &fixture.workspace,
        &fixture.external,
        FileOperation::ListDirectory,
    )?;
    store.remember(&read)?;

    let lock_path = fixture.settings.with_file_name("file-permissions.lock");
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(lock_path)?;
    lock.try_lock()?;

    assert!(second_store.remember(&list).is_err());
    assert!(second_store.revoke(&read).is_err());
    assert_eq!(second_store.list()?, std::slice::from_ref(&read));

    lock.unlock()?;
    second_store.remember(&list)?;
    assert!(store.is_remembered(&read)?);
    assert!(store.is_remembered(&list)?);

    store.revoke(&list)?;
    assert_eq!(second_store.list()?, [read]);
    Ok(())
}
