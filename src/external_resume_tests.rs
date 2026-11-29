use std::{
    fs,
    path::Path,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
};

use anyhow::{Result, ensure};

use crate::file_permissions::FilePermission;

use super::{ExternalAccess, MAX_MATCHES, read_source, search};

struct TestAccess<F> {
    authorize: F,
}

impl<F> ExternalAccess for TestAccess<F>
where
    F: Fn(&FilePermission) -> Result<()> + Send,
{
    fn authorize(&self, scope: &FilePermission, cancelled: &AtomicBool) -> Result<()> {
        self.check_active(cancelled)?;
        (self.authorize)(scope)
    }

    fn check_active(&self, cancelled: &AtomicBool) -> Result<()> {
        ensure!(!cancelled.load(Ordering::Acquire), "Cancelled");
        Ok(())
    }
}

fn path_text(path: &Path) -> &str {
    path.to_str().unwrap()
}

#[test]
fn source_replaced_during_approval_is_never_imported() -> Result<()> {
    let fixture = tempfile::tempdir()?;
    let root = fixture.path().canonicalize()?;
    let workspace = root.join("workspace");
    fs::create_dir(&workspace)?;

    let selected = root.join("selected.tex");
    let secret = root.join("private.tex");
    fs::write(&selected, "Original file")?;
    fs::write(&secret, "Other file")?;

    let access = TestAccess {
        authorize: |scope: &FilePermission| {
            assert_eq!(scope.path(), selected);
            fs::rename(&selected, root.join("original.tex"))?;
            std::os::unix::fs::symlink(&secret, &selected)?;
            Ok(())
        },
    };
    let cancelled = AtomicBool::new(false);
    assert!(read_source(&workspace, path_text(&selected), &access, &cancelled).is_err());

    fs::remove_file(&selected)?;
    fs::rename(root.join("original.tex"), &selected)?;
    let access = TestAccess {
        authorize: |_: &FilePermission| {
            fs::rename(&selected, root.join("original.tex"))?;
            fs::write(&selected, "Replacement file at the same path")?;
            Ok(())
        },
    };
    assert!(read_source(&workspace, path_text(&selected), &access, &cancelled).is_err());
    Ok(())
}

#[test]
fn replacing_a_directory_during_approval_cannot_redirect_search() -> Result<()> {
    let fixture = tempfile::tempdir()?;
    let root = fixture.path().canonicalize()?;
    let workspace = root.join("workspace");
    let directory = root.join("selected");
    fs::create_dir(&workspace)?;
    fs::create_dir(&directory)?;

    let access = TestAccess {
        authorize: |_: &FilePermission| {
            fs::rename(&directory, root.join("original"))?;
            fs::create_dir(&directory)?;
            fs::write(
                directory.join("private.tex"),
                "Do not disclose the new folder",
            )?;
            Ok(())
        },
    };
    let cancelled = AtomicBool::new(false);
    assert!(search(&workspace, path_text(&directory), "", &access, &cancelled).is_err());
    Ok(())
}

#[test]
fn rejects_path_traversal_and_only_prompts_outside_the_workspace() -> Result<()> {
    let fixture = tempfile::tempdir()?;
    let root = fixture.path().canonicalize()?;
    let workspace = root.join("workspace");
    fs::create_dir(&workspace)?;

    let selected = workspace.join("project.tex");
    fs::write(&selected, "Original file")?;
    fs::write(root.join("other.tex"), "Outside file")?;
    std::os::unix::fs::symlink(root.join("other.tex"), workspace.join("alias.tex"))?;

    let prompts = AtomicUsize::new(0);
    let access = TestAccess {
        authorize: |_: &FilePermission| {
            prompts.fetch_add(1, Ordering::Relaxed);
            Ok(())
        },
    };

    let cancelled = AtomicBool::new(false);
    assert_eq!(
        read_source(&workspace, path_text(&selected), &access, &cancelled)?,
        "Original file"
    );
    assert!(
        read_source(
            &workspace,
            path_text(&workspace.join("alias.tex")),
            &access,
            &cancelled
        )
        .is_err()
    );
    assert!(
        read_source(
            &workspace,
            path_text(&workspace.join("../other.tex")),
            &access,
            &cancelled
        )
        .is_err()
    );
    assert!(read_source(&workspace, "project.tex", &access, &cancelled).is_err());
    assert!(search(&workspace, path_text(&root), "../", &access, &cancelled).is_err());
    for directory in ["~//Downloads", "~/../Downloads", "~/Downloads//other"] {
        assert!(search(&workspace, directory, "", &access, &cancelled).is_err());
    }
    assert_eq!(prompts.load(Ordering::Relaxed), 0);
    Ok(())
}

#[test]
fn search_filters_nonregular_files_and_caps_filename_metadata() -> Result<()> {
    use std::os::unix::{fs::symlink, net::UnixListener};

    let fixture = tempfile::tempdir()?;
    let root = fixture.path().canonicalize()?;
    let workspace = root.join("workspace");
    let directory = root.join("outside");
    fs::create_dir(&workspace)?;
    fs::create_dir(&directory)?;

    let selected = directory.join("selected.tex");
    let source = "Short TeX";
    fs::write(&selected, source)?;
    symlink(&selected, directory.join("link.tex"))?;
    fs::hard_link(&selected, directory.join("hard-link.tex"))?;
    fs::create_dir(directory.join("nested.tex"))?;

    // Unix socket path lengths are small, so place the fixture socket directly in the temp folder.
    let socket_path = fixture.path().join("socket.tex");
    let _socket = UnixListener::bind(&socket_path)?;
    fs::rename(socket_path, directory.join("socket.tex"))?;

    let access = TestAccess {
        authorize: |_: &FilePermission| Ok(()),
    };
    let cancelled = AtomicBool::new(false);

    let found = search(&workspace, path_text(&directory), "", &access, &cancelled)?;
    assert_eq!(found["matches"], serde_json::json!([]));
    assert!(
        read_source(
            &workspace,
            path_text(&directory.join("socket.tex")),
            &access,
            &cancelled
        )
        .is_err()
    );

    fs::remove_file(directory.join("hard-link.tex"))?;
    fs::write(directory.join("line\nbreak.tex"), "Do not display")?;
    fs::write(directory.join("notes.txt"), "Unrelated notes")?;
    fs::write(
        directory.join("nested.tex").join("inside.tex"),
        "Nested source",
    )?;

    for index in 0..MAX_MATCHES {
        fs::write(directory.join(format!("match-{index}.tex")), "TeX")?;
    }

    let found = search(
        &workspace,
        path_text(&directory),
        "match",
        &access,
        &cancelled,
    )?;
    assert_eq!(found["matches"].as_array().unwrap().len(), MAX_MATCHES);
    let found = search(&workspace, path_text(&directory), "", &access, &cancelled)?;
    assert_eq!(found["matches"].as_array().unwrap().len(), MAX_MATCHES);
    assert_eq!(found["truncated"], true);

    let found = search(
        &workspace,
        path_text(&directory),
        "SELECTED",
        &access,
        &cancelled,
    )?;
    assert_eq!(
        found["matches"],
        serde_json::json!([{"name": "selected.tex", "size_bytes": source.len()}])
    );
    Ok(())
}

#[test]
fn pdf_search_returns_metadata_and_approval_rejects_a_replaced_pdf() -> Result<()> {
    use crate::file_permissions::FileOperation;
    use serde_json::json;

    let fixture = tempfile::tempdir()?;
    let root = fixture.path().canonicalize()?;
    let workspace = root.join("workspace");
    fs::create_dir(&workspace)?;

    let source = root.join("Avery Morgan.PDF");
    let bytes = include_bytes!("../tests/fixtures/import-single-column.pdf");
    fs::write(&source, bytes)?;

    let access = TestAccess {
        authorize: |scope: &FilePermission| {
            if scope.operation() == FileOperation::ReadFile {
                assert_eq!(scope.path(), source);
                fs::rename(&source, root.join("original.PDF"))?;
                fs::write(&source, "Replacement file")?;
            }
            Ok(())
        },
    };
    let cancelled = AtomicBool::new(false);

    let found = search(&workspace, path_text(&root), "avery", &access, &cancelled)?;
    assert_eq!(
        found["matches"],
        json!([{"name": "Avery Morgan.PDF", "size_bytes": bytes.len()}])
    );

    let error = read_source(&workspace, path_text(&source), &access, &cancelled).unwrap_err();
    assert!(
        error.to_string().contains("changed during approval"),
        "{error:#}"
    );
    Ok(())
}
