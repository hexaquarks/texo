use std::{
    fs,
    io::Read,
    path::{Component, Path, PathBuf},
    sync::atomic::AtomicBool,
};

use anyhow::{Context, Result, ensure};
use ignore::WalkBuilder;

use super::{MANIFEST_FILE, Project, create_project, outputs::ProjectOutputs, validate_entrypoint};
use crate::resume_label::ResumeLabel;

const MAX_IMPORT_BYTES: u64 = 256 * 1024 * 1024;
const MAX_IMPORT_FILES: usize = 10_000;

pub struct ImportPlan {
    source: PathBuf,
    pub candidates: Vec<PathBuf>,
    outputs: Option<ProjectOutputs>,
    label: Option<ResumeLabel>,
    pdf_staging: Option<tempfile::TempDir>,
}

impl ImportPlan {
    pub fn prepare_pdf(path: &Path, cancelled: &AtomicBool) -> Result<Self> {
        let staging = tempfile::tempdir().context("Could not stage the converted resume")?;
        texo::pdf_import::prepare(path, &staging.path().join("main.tex"), cancelled)?;

        let mut plan = Self::inspect(staging.path())?;
        plan.pdf_staging = Some(staging);
        Ok(plan)
    }

    pub fn is_converted_pdf(&self) -> bool {
        self.pdf_staging.is_some()
    }

    pub fn inspect(path: &Path) -> Result<Self> {
        let path = path
            .canonicalize()
            .context("Choose an existing TeX file, PDF file, or project folder")?;

        if path.is_file() {
            ensure!(
                super::has_tex_extension(&path),
                "Choose a .tex file, .pdf file, or project folder"
            );

            let directory = path.parent().context("Source needs a parent folder")?;
            let outputs =
                Project::containing(directory).map(|project| ProjectOutputs::new(&project));

            return Ok(Self {
                source: directory.to_path_buf(),
                outputs,
                candidates: vec![PathBuf::from(path.file_name().unwrap())],
                label: None,
                pdf_staging: None,
            });
        }

        if path.join(MANIFEST_FILE).exists() {
            let project = Project::load(&path)?;
            return Ok(Self::from_project(project));
        }

        let mut candidates = Vec::new();
        let mut fallback = Vec::new();

        for entry in source_files(&path, None)? {
            if entry
                .extension()
                .is_some_and(|extension| extension == "tex")
            {
                let mut source = String::new();
                fs::File::open(path.join(&entry))?
                    .take(texo::resume_tools::MAX_DRAFT_BYTES as u64)
                    .read_to_string(&mut source)?;

                if source.contains("\\documentclass") || source.contains("\\begin{document}") {
                    candidates.push(entry.clone());
                }
                fallback.push(entry);
            }
        }

        if candidates.is_empty() {
            candidates = fallback;
        }
        ensure!(
            !candidates.is_empty(),
            "No TeX entrypoint found in this folder"
        );
        candidates.sort();

        Ok(Self {
            source: path,
            candidates,
            outputs: None,
            label: None,
            pdf_staging: None,
        })
    }

    fn from_project(project: Project) -> Self {
        let outputs = ProjectOutputs::new(&project);
        Self {
            source: project.root,
            candidates: vec![project.manifest.entrypoint],
            outputs: Some(outputs),
            label: project.manifest.label,
            pdf_staging: None,
        }
    }

    pub fn import(&self, workspace: &Path, name: &str, entrypoint: &Path) -> Result<Project> {
        self.copy_project(workspace, name, entrypoint, &[])
    }

    fn copy_project(
        &self,
        workspace: &Path,
        name: &str,
        entrypoint: &Path,
        working_copies: &[(PathBuf, String)],
    ) -> Result<Project> {
        ensure!(
            self.candidates
                .iter()
                .any(|candidate| candidate == entrypoint),
            "Choose one of the discovered entrypoints"
        );
        validate_entrypoint(&self.source, entrypoint)?;

        let has_working_entrypoint = working_copies.iter().any(|(path, _)| path == entrypoint);
        ensure!(
            has_working_entrypoint || self.source.join(entrypoint).is_file(),
            "The selected source is missing"
        );

        fs::create_dir_all(workspace)?;
        let workspace = workspace.canonicalize()?;
        ensure!(
            workspace == self.source || !workspace.starts_with(&self.source),
            "Choose a project folder, not a parent of the workspace"
        );

        let files = source_files(&self.source, self.outputs.as_ref())?;
        create_project(
            &workspace,
            name,
            entrypoint,
            self.label.clone(),
            |destination| {
                for relative in &files {
                    let target = destination.join(relative);
                    fs::create_dir_all(target.parent().unwrap())?;
                    fs::copy(self.source.join(relative), target)?;
                }

                write_working_copies(destination, working_copies)
            },
        )
    }
}

fn write_working_copies(destination: &Path, working_copies: &[(PathBuf, String)]) -> Result<()> {
    for (relative, source) in working_copies {
        ensure!(
            relative
                .components()
                .all(|part| matches!(part, Component::Normal(_)))
                && relative
                    .extension()
                    .is_some_and(|extension| extension == "tex"),
            "Working copies must be TeX files inside the resume"
        );

        let target = destination.join(relative);
        fs::create_dir_all(target.parent().unwrap())?;
        fs::write(target, source)?;
    }

    Ok(())
}

fn source_files(root: &Path, outputs: Option<&ProjectOutputs>) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    let mut total_bytes = 0;

    for entry in WalkBuilder::new(root)
        .standard_filters(false)
        .follow_links(false)
        .filter_entry(include_import_entry)
        .build()
        .skip(1)
    {
        let entry = entry.context("Could not read import source")?;
        let metadata = fs::symlink_metadata(entry.path())?;

        ensure!(
            !metadata.file_type().is_symlink(),
            "Import contains a symlink; copy its target into the project first"
        );
        if metadata.is_dir() {
            continue;
        }
        ensure!(metadata.is_file(), "Import contains a non-regular file");

        if let Some(outputs) = outputs
            && outputs.contains(entry.path())?
        {
            continue;
        }

        total_bytes += metadata.len();
        ensure!(
            total_bytes <= MAX_IMPORT_BYTES && files.len() < MAX_IMPORT_FILES,
            "Import is too large; choose a dedicated resume project folder"
        );
        files.push(entry.path().strip_prefix(root)?.to_path_buf());
    }

    files.sort();
    Ok(files)
}

fn include_import_entry(entry: &ignore::DirEntry) -> bool {
    if entry.depth() == 0 {
        return true;
    }

    let name = entry.file_name().to_string_lossy();
    let excluded = matches!(
        name.as_ref(),
        ".git" | "node_modules" | "target" | MANIFEST_FILE
    ) || name.starts_with(".env")
        || name.starts_with(".texo-");
    let another_project = entry.path().is_dir() && entry.path().join(MANIFEST_FILE).exists();

    !excluded && !another_project
}

pub fn duplicate(
    workspace: &Path,
    project: &Project,
    name: &str,
    working_copies: &[(PathBuf, String)],
) -> Result<Project> {
    let workspace = workspace.canonicalize()?;
    ensure!(
        fs::symlink_metadata(&project.root)?.is_dir(),
        "The resume must be a project folder"
    );

    let root = project.root.canonicalize()?;
    ensure!(
        root.parent() == Some(workspace.as_path()),
        "The resume must be directly inside the workspace"
    );

    let current = Project::load(&root)?;
    ensure!(
        current.manifest.id == project.manifest.id
            && current.manifest.entrypoint == project.manifest.entrypoint,
        "Resume changed on disk. Reopen it before copying"
    );

    let plan = ImportPlan::from_project(current);
    plan.copy_project(
        &workspace,
        name,
        &project.manifest.entrypoint,
        working_copies,
    )
}
