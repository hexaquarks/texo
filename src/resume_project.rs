use std::{
    collections::HashSet,
    fs,
    io::Read,
    path::{Component, Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use texo::sandbox::MAX_PROJECT_MANIFEST_BYTES;
use uuid::Uuid;

use crate::resume_label::ResumeLabel;

pub(crate) mod outputs;
mod transfer;

pub use texo::sandbox::PROJECT_MANIFEST_FILE as MANIFEST_FILE;
pub use transfer::{ImportPlan, duplicate};

pub const TRASH_DIRECTORY: &str = ".texo-trash";

const MAX_NAME_CHARS: usize = 80;
const MAX_DIRECTORY_ATTEMPTS: usize = 10_000;

pub(crate) fn has_tex_extension(path: &Path) -> bool {
    path.extension().is_some_and(|extension| extension == "tex")
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub id: Uuid,
    pub name: String,
    pub entrypoint: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<ResumeLabel>,
}

#[derive(Clone)]
pub struct Project {
    pub root: PathBuf,
    pub manifest: Manifest,
}

#[derive(Default)]
pub struct Catalog {
    pub projects: Vec<Project>,
    pub warnings: Vec<String>,
    pub loose_files: Vec<PathBuf>,
}

impl Project {
    fn containing(directory: &Path) -> Option<Self> {
        directory.ancestors().find_map(|root| Self::load(root).ok())
    }

    pub fn document(&self) -> PathBuf {
        self.root.join(&self.manifest.entrypoint)
    }

    pub fn load(root: &Path) -> Result<Self> {
        let metadata = fs::symlink_metadata(root.join(MANIFEST_FILE))?;
        ensure!(
            metadata.is_file() && !metadata.file_type().is_symlink(),
            "Manifest must be a regular file"
        );
        ensure!(
            metadata.len() <= MAX_PROJECT_MANIFEST_BYTES,
            "Manifest is too large"
        );

        let mut text = String::new();
        fs::File::open(root.join(MANIFEST_FILE))?
            .take(MAX_PROJECT_MANIFEST_BYTES + 1)
            .read_to_string(&mut text)?;
        ensure!(
            text.len() as u64 <= MAX_PROJECT_MANIFEST_BYTES,
            "Manifest is too large"
        );
        let mut manifest: Manifest = toml_edit::de::from_str(&text)
            .map_err(|_| anyhow::anyhow!("Invalid texo.toml manifest"))?;
        validate_name(&manifest.name)?;
        if let Some(label) = &manifest.label {
            manifest.label = Some(ResumeLabel::new(&label.name, label.color)?);
        }
        validate_entrypoint(root, &manifest.entrypoint)?;

        Ok(Self {
            root: root.to_path_buf(),
            manifest,
        })
    }

    pub fn set_label(&mut self, label: Option<ResumeLabel>) -> Result<()> {
        let label = label
            .map(|label| ResumeLabel::new(&label.name, label.color))
            .transpose()?;
        let mut manifest = self.manifest.clone();
        manifest.label = label;

        write_manifest(&self.root, &manifest)?;
        self.manifest = manifest;
        Ok(())
    }

    pub fn rename(&mut self, name: &str) -> Result<()> {
        let name = validate_name(name)?;
        ensure!(
            fs::symlink_metadata(&self.root)?.is_dir(),
            "The resume must be a project folder"
        );

        // A dialog may hold an older project; preserve metadata changed since it opened.
        let mut manifest = Self::load(&self.root)?.manifest;
        ensure!(
            manifest.id == self.manifest.id && manifest.entrypoint == self.manifest.entrypoint,
            "Resume changed on disk. Reopen Manage before renaming"
        );
        manifest.name = name;

        write_manifest(&self.root, &manifest)?;
        self.manifest = manifest;
        Ok(())
    }

    pub fn move_to_trash(&self, workspace: &Path) -> Result<()> {
        ensure!(
            self.root.parent() == Some(workspace) && fs::symlink_metadata(&self.root)?.is_dir(),
            "The resume must be a folder directly inside the workspace"
        );

        let current = Self::load(&self.root)?.manifest;
        ensure!(
            current.id == self.manifest.id
                && current.name == self.manifest.name
                && current.entrypoint == self.manifest.entrypoint,
            "Resume changed on disk. Reopen Manage to review it before deleting"
        );

        let trash = workspace.join(TRASH_DIRECTORY);
        match fs::create_dir(&trash) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error).context("Could not create the workspace trash"),
        }
        ensure!(
            fs::symlink_metadata(&trash)?.is_dir(),
            "Workspace trash must be a directory"
        );

        let folder_name = self.root.file_name().context("Resume folder has no name")?;
        let destination = tempfile::Builder::new()
            .prefix("deleted-")
            .tempdir_in(&trash)
            .context("Could not reserve a workspace trash folder")?;

        // Keep the entire folder recoverable. Renaming on the same filesystem is atomic.
        fs::rename(&self.root, destination.path().join(folder_name))
            .context("Could not move the resume to the workspace trash")?;
        let _ = destination.keep();

        Ok(())
    }
}

pub fn discover(root: &Path) -> Result<Catalog> {
    let mut catalog = Catalog::default();

    if !root.exists() {
        return Ok(catalog);
    }

    let mut paths = fs::read_dir(root)?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<std::io::Result<Vec<_>>>()?;
    paths.sort();
    let mut ids = HashSet::new();

    for path in paths {
        if path.file_name().is_some_and(|name| name == TRASH_DIRECTORY) {
            continue;
        }

        let metadata = fs::symlink_metadata(&path)?;
        if metadata.file_type().is_symlink() {
            continue;
        }

        if metadata.is_dir() && path.join(MANIFEST_FILE).exists() {
            match Project::load(&path) {
                Ok(project) if ids.insert(project.manifest.id) => catalog.projects.push(project),
                Ok(_) => catalog
                    .warnings
                    .push(format!("Duplicate project ID in {}", path.display())),
                Err(error) => catalog
                    .warnings
                    .push(format!("{}: {error}", path.display())),
            }
        } else if metadata.is_file() && path.extension().is_some_and(|extension| extension == "tex")
        {
            catalog.loose_files.push(path);
        }
    }

    catalog.projects.sort_by(|left, right| {
        left.manifest
            .name
            .to_lowercase()
            .cmp(&right.manifest.name.to_lowercase())
            .then(left.manifest.id.cmp(&right.manifest.id))
    });
    Ok(catalog)
}

pub fn validate_entrypoint(root: &Path, entrypoint: &Path) -> Result<()> {
    ensure!(
        !entrypoint.to_string_lossy().chars().any(char::is_control),
        "Entrypoint cannot contain control characters"
    );
    ensure!(
        entrypoint
            .extension()
            .is_some_and(|extension| extension == "tex"),
        "Entrypoint must be a .tex file"
    );
    ensure!(
        entrypoint
            .components()
            .all(|part| matches!(part, Component::Normal(_))),
        "Entrypoint must stay inside the project"
    );

    let mut current = root.to_path_buf();
    for component in entrypoint.components() {
        current.push(component);
        match fs::symlink_metadata(&current) {
            Ok(metadata) => ensure!(
                !metadata.file_type().is_symlink(),
                "Entrypoint cannot contain symlinks"
            ),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }

    ensure!(!current.is_dir(), "Entrypoint must be a file");
    Ok(())
}

fn validate_name(name: &str) -> Result<String> {
    let name = name.trim();
    ensure!(
        !name.is_empty() && name.chars().count() <= MAX_NAME_CHARS,
        "Use a name between 1 and {MAX_NAME_CHARS} characters"
    );
    ensure!(
        !name.chars().any(char::is_control),
        "Names cannot contain control characters"
    );
    Ok(name.to_owned())
}

fn write_manifest(root: &Path, manifest: &Manifest) -> Result<()> {
    use std::io::Write;

    let mut temporary = tempfile::NamedTempFile::new_in(root)?;
    temporary.write_all(toml_edit::ser::to_string_pretty(manifest)?.as_bytes())?;
    temporary.persist(root.join(MANIFEST_FILE))?;
    Ok(())
}

fn reserve_directory(workspace: &Path, name: &str) -> Result<PathBuf> {
    fs::create_dir_all(workspace).context("Could not create the resume workspace")?;
    let slug: String = name
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() {
                character.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let slug = slug.trim_matches('-');
    let slug = if slug.is_empty() { "resume" } else { slug };

    for suffix in 0..MAX_DIRECTORY_ATTEMPTS {
        let filename = if suffix == 0 {
            slug.to_owned()
        } else {
            format!("{slug}-{suffix}")
        };
        let path = workspace.join(filename);
        match fs::create_dir(&path) {
            Ok(()) => return Ok(path),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error).context("Could not create the resume directory"),
        }
    }
    anyhow::bail!("Choose another name; too many matching directories")
}

#[cfg(test)]
pub fn create(workspace: &Path, name: &str) -> Result<Project> {
    create_from_source(workspace, name, crate::editor::STARTER_DOCUMENT)
}

pub fn create_from_source(workspace: &Path, name: &str, source: &str) -> Result<Project> {
    let entrypoint = Path::new("main.tex");

    create_project(workspace, name, entrypoint, None, |root| {
        fs::write(root.join(entrypoint), source)?;
        Ok(())
    })
}

fn create_project(
    workspace: &Path,
    name: &str,
    entrypoint: &Path,
    label: Option<ResumeLabel>,
    populate: impl FnOnce(&Path) -> Result<()>,
) -> Result<Project> {
    let name = validate_name(name)?;
    let root = reserve_directory(workspace, &name)?;
    let manifest = Manifest {
        id: Uuid::new_v4(),
        name,
        entrypoint: entrypoint.to_path_buf(),
        label,
    };

    let result = (|| {
        populate(&root)?;
        validate_entrypoint(&root, entrypoint)?;

        // Publish the manifest last: an incomplete copy is never recognized as a project.
        write_manifest(&root, &manifest)?;
        Ok(Project {
            root: root.clone(),
            manifest,
        })
    })();

    if result.is_err() {
        let _ = fs::remove_dir_all(&root);
    }
    result
}

#[cfg(test)]
mod tests;
