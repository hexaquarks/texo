use std::{fs, path::Path};

use anyhow::Result;

use super::{
    ImportPlan, MANIFEST_FILE, Project, ResumeLabel, create, create_project, discover, duplicate,
    outputs, validate_entrypoint,
};

#[test]
fn labels_survive_reload_rename_duplicate_and_managed_import() -> Result<()> {
    use crate::resume_label::LabelColor;

    let workspace = tempfile::tempdir()?;
    let other_workspace = tempfile::tempdir()?;
    let mut project = create(workspace.path(), "Original")?;
    assert!(project.manifest.label.is_none());
    let source = fs::read_to_string(project.document())?;
    let label = ResumeLabel::new("Systems engineer", LabelColor::Teal)?;
    project.set_label(Some(label.clone()))?;
    project.rename("Renamed")?;
    let project = Project::load(&project.root)?;
    assert_eq!(project.manifest.label, Some(label.clone()));
    assert_eq!(fs::read_to_string(project.document())?, source);

    let copy = duplicate(
        workspace.path(),
        &project,
        "Copy",
        &[(project.manifest.entrypoint.clone(), "unsaved source".into())],
    )?;
    assert_eq!(copy.manifest.label, Some(label.clone()));
    assert_ne!(copy.manifest.id, project.manifest.id);
    assert_eq!(fs::read_to_string(copy.document())?, "unsaved source");

    let plan = ImportPlan::inspect(&project.root)?;
    let imported = plan.import(
        other_workspace.path(),
        "Imported",
        &project.manifest.entrypoint,
    )?;
    assert_eq!(imported.manifest.label, Some(label));
    assert_ne!(imported.manifest.id, project.manifest.id);

    let mut project = project;
    project.set_label(None)?;
    assert!(Project::load(&project.root)?.manifest.label.is_none());
    assert!(!fs::read_to_string(project.root.join(MANIFEST_FILE))?.contains("[label]"));
    Ok(())
}

#[test]
fn invalid_label_changes_preserve_metadata_and_invalid_disk_labels_are_reported() -> Result<()> {
    use crate::resume_label::LabelColor;

    let workspace = tempfile::tempdir()?;
    let mut project = create(workspace.path(), "Original")?;
    let path = project.root.join(MANIFEST_FILE);
    let before = fs::read_to_string(&path)?;
    let invalid = ResumeLabel {
        name: "one two three four".into(),
        color: LabelColor::Blue,
    };
    assert!(project.set_label(Some(invalid)).is_err());
    assert_eq!(fs::read_to_string(&path)?, before);
    assert!(project.manifest.label.is_none());

    fs::write(
        &path,
        format!("{before}\n[label]\nname = 'one two three four'\ncolor = 'blue'\n"),
    )?;
    let catalog = discover(workspace.path())?;
    assert!(catalog.projects.is_empty());
    assert_eq!(catalog.warnings.len(), 1);
    Ok(())
}

#[test]
fn projects_keep_identity_across_rename_and_use_unique_safe_directories() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let mut first = create(directory.path(), "C++ / Systems")?;
    let second = create(directory.path(), "C++ / Systems")?;

    assert_ne!(first.root, second.root);
    assert_ne!(first.manifest.id, second.manifest.id);
    assert_eq!(first.root.parent(), Some(directory.path()));

    let id = first.manifest.id;
    let path = first.document();
    first.rename("AI engineer")?;

    assert_eq!(Project::load(&first.root)?.manifest.id, id);
    assert_eq!(first.document(), path);
    assert_eq!(
        discover(directory.path())?.projects[0].manifest.name,
        "AI engineer"
    );
    Ok(())
}

#[test]
fn stale_project_cannot_rename_or_copy_a_replacement() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let mut stale = create(workspace.path(), "Original")?;
    let replacement = create(workspace.path(), "Replacement")?;
    fs::remove_dir_all(&stale.root)?;
    fs::rename(&replacement.root, &stale.root)?;

    assert!(stale.rename("Invalid rename").is_err());
    assert!(duplicate(workspace.path(), &stale, "Invalid copy", &[]).is_err());

    let catalog = discover(workspace.path())?;
    assert_eq!(catalog.projects.len(), 1);
    assert_eq!(catalog.projects[0].manifest.id, replacement.manifest.id);
    assert_eq!(catalog.projects[0].manifest.name, "Replacement");
    Ok(())
}

#[test]
fn import_preserves_supporting_paths_and_duplicate_is_independent() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let original = tempfile::tempdir()?;
    fs::create_dir(original.path().join("assets"))?;
    fs::write(original.path().join("assets/photo.dat"), "image")?;
    fs::write(original.path().join("main.tex"), "\\documentclass{article}")?;
    fs::write(
        original.path().join("other.tex"),
        "\\documentclass{article}",
    )?;

    let plan = ImportPlan::inspect(original.path())?;
    assert_eq!(plan.candidates.len(), 2);

    let imported = plan.import(workspace.path(), "General", Path::new("main.tex"))?;
    assert_eq!(
        fs::read_to_string(imported.root.join("assets/photo.dat"))?,
        "image"
    );

    fs::write(imported.document(), "changed copy")?;
    assert_eq!(
        fs::read_to_string(original.path().join("main.tex"))?,
        "\\documentclass{article}"
    );

    let duplicate = duplicate(
        workspace.path(),
        &imported,
        "General",
        &[(
            imported.manifest.entrypoint.clone(),
            "unsaved duplicate".into(),
        )],
    )?;
    assert_ne!(duplicate.manifest.id, imported.manifest.id);
    assert_eq!(
        fs::read_to_string(duplicate.document())?,
        "unsaved duplicate"
    );
    assert_eq!(fs::read_to_string(imported.document())?, "changed copy");
    Ok(())
}

#[test]
fn importing_a_managed_entrypoint_omits_outputs_and_preserves_pdf_assets() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let project = create(workspace.path(), "Original")?;
    let build = project.document().with_extension("pdf");
    fs::write(&build, "compiled PDF")?;

    let exported = project.root.join("application.pdf");
    outputs::publish_export(&build, &exported)?;
    fs::copy(&build, project.root.join("portfolio.pdf"))?;

    let plan = ImportPlan::inspect(&project.document())?;
    let imported = plan.import(workspace.path(), "Imported", &project.manifest.entrypoint)?;
    assert!(!imported.document().with_extension("pdf").exists());
    assert!(!imported.root.join("application.pdf").exists());
    assert_eq!(
        fs::read(imported.root.join("portfolio.pdf"))?,
        fs::read(build)?
    );
    Ok(())
}

#[test]
fn discovery_skips_malformed_metadata_and_loose_files_without_modifying_them() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let broken = directory.path().join("broken");
    fs::create_dir(&broken)?;
    fs::write(broken.join(MANIFEST_FILE), "invalid")?;
    fs::write(directory.path().join("legacy.tex"), "legacy source")?;

    let catalog = discover(directory.path())?;
    assert!(catalog.projects.is_empty());
    assert_eq!(catalog.warnings.len(), 1);
    assert_eq!(catalog.loose_files.len(), 1);
    assert_eq!(fs::read_to_string(broken.join(MANIFEST_FILE))?, "invalid");
    assert!(validate_entrypoint(directory.path(), Path::new("../escape.tex")).is_err());
    assert!(validate_entrypoint(directory.path(), Path::new("/escape.tex")).is_err());
    assert!(ImportPlan::inspect(&directory.path().join("missing")).is_err());
    Ok(())
}

#[test]
fn missing_sources_and_failed_copies_do_not_publish_projects() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let source = tempfile::tempdir()?;
    let input = source.path().join("main.tex");
    fs::write(&input, "source")?;
    let plan = ImportPlan::inspect(&input)?;
    fs::remove_file(&input)?;

    assert!(
        plan.import(workspace.path(), "Missing", Path::new("main.tex"))
            .is_err()
    );
    assert!(discover(workspace.path())?.projects.is_empty());

    let failed = create_project(
        workspace.path(),
        "Incomplete",
        Path::new("main.tex"),
        None,
        |root| {
            fs::write(root.join("asset.txt"), "partial copy")?;
            anyhow::bail!("simulated copy failure")
        },
    );
    assert!(failed.is_err());
    assert_eq!(fs::read_dir(workspace.path())?.count(), 0);
    Ok(())
}

#[test]
fn imports_create_missing_workspaces_and_duplicate_ids_are_reported() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let source = directory.path().join("source");
    fs::create_dir(&source)?;
    fs::write(source.join("main.tex"), "source")?;
    let workspace = directory.path().join("new-workspace");
    let plan = ImportPlan::inspect(&source)?;
    let project = plan.import(&workspace, "General", Path::new("main.tex"))?;

    let invalid_copy = workspace.join("copied-directory");
    fs::create_dir(&invalid_copy)?;
    fs::copy(
        project.root.join(MANIFEST_FILE),
        invalid_copy.join(MANIFEST_FILE),
    )?;

    let catalog = discover(&workspace)?;
    assert_eq!(catalog.projects.len(), 1);
    assert_eq!(catalog.warnings.len(), 1);
    assert!(project.document().exists());
    Ok(())
}

#[cfg(unix)]
#[test]
fn import_and_manifest_reject_symlinks() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let source = tempfile::tempdir()?;
    fs::write(source.path().join("main.tex"), "resume")?;
    std::os::unix::fs::symlink("/etc/passwd", source.path().join("outside.tex"))?;
    let plan = ImportPlan::inspect(&source.path().join("main.tex"))?;
    assert!(
        plan.import(workspace.path(), "General", Path::new("main.tex"))
            .is_err()
    );
    assert!(discover(workspace.path())?.projects.is_empty());
    assert!(validate_entrypoint(source.path(), Path::new("outside.tex")).is_err());
    Ok(())
}
