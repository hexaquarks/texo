use std::{fs, sync::atomic::AtomicBool};

use anyhow::Result;
use serde_json::json;
use texo::{llm::AssistantReply, preview::Preview, resume_tools::ResumeTools, tools::ToolSet};

use super::App;
use crate::{
    assistant::ProposedEdit,
    editor::Editor,
    proposal::ProposalReview,
    resume_project::{self, Project},
    workspace::Workspace,
};

fn document_tools(app: &App) -> Result<ResumeTools> {
    let name = app
        .session
        .editor
        .path
        .file_name()
        .unwrap()
        .to_string_lossy();
    let workspace = app.assistant_workspace()?;
    Ok(ResumeTools::new(name.into_owned(), app.assistant_source())
        .in_workspace(Box::new(workspace)))
}

#[test]
fn shortcuts_defer_creation_review_until_the_dialog_closes() -> Result<()> {
    use crate::assistant_job::CompletedTask;

    let workspace = tempfile::tempdir()?;
    let root = workspace.path().canonicalize()?;
    let editor = Editor::placeholder(Workspace::placeholder_path(&root))?;
    let mut app = App::with_workspace(editor, Preview::default(), root)?;
    app.session.empty_workspace = true;
    app.shortcuts_open = true;

    let mut tools = document_tools(&app)?;
    let request = json!({
        "name": "Deferred resume",
        "tex": crate::editor::STARTER_DOCUMENT,
    });
    tools.execute("create_resume", &request, &AtomicBool::new(false))?;

    let sender = app.session.assistant.pending_request(String::new());
    sender.send(CompletedTask {
        created_for_review: tools.created_for_review,
        reply: Ok(AssistantReply {
            reply: "Created the resume.".into(),
            proposed_tex: None,
        }),
        build: None,
    })?;

    app.receive_assistant();
    assert!(app.session.empty_workspace);
    assert!(app.session.pending_created_review.is_some());
    assert!(app.session.job.is_none());

    app.shortcuts_open = false;
    app.receive_assistant();
    assert!(!app.session.empty_workspace);
    assert!(app.session.pending_created_review.is_none());
    assert!(app.session.job.is_some());
    Ok(())
}

#[test]
fn list_read_and_copy_use_the_catalog_and_preserve_the_live_editor() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let root = workspace.path().canonicalize()?;
    let original = resume_project::create_from_source(&root, "Original", "Saved source")?;
    let other = resume_project::create_from_source(&root, "Other", "Other source")?;
    fs::write(original.root.join("asset.txt"), "Supporting asset")?;
    fs::write(root.join("loose.tex"), "Unmanaged source")?;

    let editor = Editor::open(original.document())?;
    let mut app = App::with_workspace(editor, Preview::default(), root)?;
    app.session.editor.replace_source("Unsaved editor source");
    app.session.proposal_review = Some(ProposalReview::new(&ProposedEdit {
        source_before: app.session.editor.source(),
        source_after: "Pending proposal".into(),
    }));
    let mut tools = document_tools(&app)?;
    let cancelled = AtomicBool::new(false);
    let original_id = original.manifest.id.to_string();
    let other_id = other.manifest.id.to_string();

    let list = tools.execute("list_resumes", &json!({}), &cancelled)?;
    assert_eq!(list["documents"].as_array().unwrap().len(), 2);
    assert_eq!(list["documents"][0]["id"], original_id);
    assert_eq!(list["documents"][0]["current"], true);
    assert_eq!(list["documents"][1]["id"], other_id);

    let read_current = json!({"document_id": original_id});
    let read_other = json!({"document_id": other_id});
    let current = tools.execute("read_resume", &read_current, &cancelled)?;
    assert_eq!(current["tex"], "Pending proposal");
    assert_eq!(current["has_proposal"], true);

    let other_draft = tools.execute("read_resume", &read_other, &cancelled)?;
    assert_eq!(other_draft["tex"], "Other source");
    assert_eq!(other_draft["has_proposal"], false);

    let reply = tools.finish(AssistantReply {
        reply: "Read the pending draft".into(),
        proposed_tex: None,
    })?;
    assert!(reply.proposed_tex.is_none());

    // Same display names retain independent IDs, directories, and source files.
    let copy = json!({"name": "Other", "source_document_id": original_id});
    let result = tools.execute("create_resume", &copy, &cancelled)?;
    let copy_id = result["created"]["id"].as_str().unwrap();
    assert_ne!(copy_id, other_id);
    assert_eq!(result["saved"], true);
    assert_eq!(
        tools.execute("read_resume", &json!({"document_id": copy_id}), &cancelled)?["tex"],
        "Unsaved editor source"
    );

    app.receive_assistant();
    let copy = app
        .projects
        .catalog
        .projects
        .iter()
        .find(|project| project.manifest.id.to_string() == copy_id)
        .unwrap();
    assert_ne!(copy.root, other.root);
    assert_eq!(
        fs::read_to_string(copy.root.join("asset.txt"))?,
        "Supporting asset"
    );
    assert_eq!(app.session.editor.path, original.document());
    assert_eq!(app.session.editor.source(), "Unsaved editor source");
    assert_eq!(fs::read_to_string(original.document())?, "Saved source");
    assert_eq!(fs::read_to_string(other.document())?, "Other source");

    tools.execute("propose_edit", &json!({"tex": "Updated draft"}), &cancelled)?;
    assert!(
        tools
            .finish(AssistantReply {
                reply: "Edited".into(),
                proposed_tex: None,
            })
            .is_err()
    );
    assert_eq!(
        tools.execute("read_resume", &read_current, &cancelled)?["tex"],
        "Updated draft"
    );
    assert_eq!(app.session.editor.source(), "Unsaved editor source");
    assert_eq!(fs::read_to_string(original.document())?, "Saved source");
    assert_eq!(
        fs::read_to_string(copy.document())?,
        "Unsaved editor source"
    );

    Ok(())
}

#[test]
fn empty_workspace_supports_creation_and_disables_draft_edits() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let root = workspace.path().canonicalize()?;
    let editor = Editor::placeholder(Workspace::placeholder_path(&root))?;
    let mut app = App::with_workspace(editor, Preview::default(), root)?;
    app.session.empty_workspace = true;
    let mut tools = document_tools(&app)?;
    let cancelled = AtomicBool::new(false);

    assert_eq!(
        tools.execute("list_resumes", &json!({}), &cancelled)?["documents"],
        json!([])
    );
    assert!(
        tools
            .execute("read_resume", &json!({}), &cancelled)
            .is_err()
    );
    assert!(
        !tools
            .definitions()
            .iter()
            .any(|tool| tool.name == "propose_edit")
    );

    let create = json!({"name": "First resume", "tex": "First source"});
    let result = tools.execute("create_resume", &create, &cancelled)?;
    let read = json!({"document_id": result["created"]["id"]});
    assert_eq!(
        tools.execute("read_resume", &read, &cancelled)?["tex"],
        "First source"
    );

    app.receive_assistant();
    let project = &app.projects.catalog.projects[0];
    assert_eq!(fs::read_to_string(project.document())?, "First source");
    assert_ne!(app.session.editor.path, project.document());
    assert!(app.session.empty_workspace);

    Ok(())
}

#[test]
fn current_copy_can_recover_a_missing_entrypoint_from_the_editor() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let root = workspace.path().canonicalize()?;
    let original = resume_project::create_from_source(&root, "Original", "Saved source")?;
    let editor = Editor::open(original.document())?;
    let mut app = App::with_workspace(editor, Preview::default(), root)?;
    app.session.editor.replace_source("Unsaved editor source");
    fs::remove_file(original.document())?;

    let mut tools = document_tools(&app)?;
    let cancelled = AtomicBool::new(false);
    let copy = json!({"name": "Recovered copy", "source_document_id": "current"});
    let result = tools.execute("create_resume", &copy, &cancelled)?;
    let read = json!({"document_id": result["created"]["id"]});

    assert_eq!(
        tools.execute("read_resume", &read, &cancelled)?["tex"],
        "Unsaved editor source"
    );
    assert!(!original.document().exists());
    Ok(())
}

#[cfg(unix)]
#[test]
fn assistant_documents_reject_paths_and_symlinked_sources() -> Result<()> {
    use std::os::unix::fs::symlink;

    let workspace = tempfile::tempdir()?;
    let outside = tempfile::tempdir()?;
    let root = workspace.path().canonicalize()?;
    let original = resume_project::create_from_source(&root, "Original", "Original source")?;
    let linked = resume_project::create_from_source(&root, "Linked", "Old source")?;
    let external =
        resume_project::create_from_source(outside.path(), "External", "Private source")?;
    let editor = Editor::open(original.document())?;
    let app = App::with_workspace(editor, Preview::default(), root.clone())?;
    let mut tools = document_tools(&app)?;
    let cancelled = AtomicBool::new(false);

    fs::remove_file(linked.document())?;
    symlink(external.document(), linked.document())?;
    symlink(&external.root, root.join("external"))?;
    symlink(external.document(), original.root.join("asset.tex"))?;

    let selectors = [
        json!("../external/main.tex"),
        json!(external.document()),
        json!(external.manifest.id),
        json!(linked.manifest.id),
    ];
    for selector in selectors {
        let read = json!({"document_id": selector});
        let copy = json!({"name": "Invalid copy", "source_document_id": selector});
        assert!(tools.execute("read_resume", &read, &cancelled).is_err());
        assert!(tools.execute("create_resume", &copy, &cancelled).is_err());
    }

    let copy = json!({"name": "Invalid asset copy", "source_document_id": "current"});
    assert!(tools.execute("create_resume", &copy, &cancelled).is_err());
    let documents = tools.execute("list_resumes", &json!({}), &cancelled)?;
    assert_eq!(documents["documents"].as_array().unwrap().len(), 1);
    assert_eq!(fs::read_to_string(external.document())?, "Private source");

    // A replacement project in the original folder must not inherit the request's unsaved copy.
    let replacement =
        resume_project::create_from_source(&root, "Replacement", "Replacement source")?;
    fs::remove_dir_all(&original.root)?;
    fs::rename(&replacement.root, &original.root)?;
    assert!(tools.execute("create_resume", &copy, &cancelled).is_err());
    let compile = tools.execute("compile_resume", &json!({}), &cancelled);
    assert!(
        compile
            .unwrap_err()
            .to_string()
            .contains("The open resume changed on disk")
    );
    assert_eq!(
        Project::load(&original.root)?.manifest.id,
        replacement.manifest.id
    );

    Ok(())
}

#[cfg(unix)]
#[test]
fn assistant_rejects_a_replaced_workspace_at_submission_and_execution() -> Result<()> {
    use std::os::unix::fs::symlink;

    let directory = tempfile::tempdir()?;
    let parent = directory.path().canonicalize()?;
    let active = parent.join("active");
    let root = active.join("workspace");
    let project = resume_project::create_from_source(&root, "Original", "Original contents")?;
    let outside = parent.join("outside");
    let outside_workspace = outside.join("workspace");
    let private =
        resume_project::create_from_source(&outside_workspace, "Private", "Outside contents")?;
    let editor = Editor::open(project.document())?;
    let app = App::with_workspace(editor, Preview::default(), root.clone())?;
    let mut tools = document_tools(&app)?;

    fs::rename(&active, parent.join("moved"))?;
    symlink(&outside, &active)?;

    assert!(app.assistant_workspace().is_err());

    let cancelled = AtomicBool::new(false);
    let list = tools.execute("list_resumes", &json!({}), &cancelled);
    let create = tools.execute("create_resume", &json!({"name": "Invalid"}), &cancelled);
    let compile = tools.execute("compile_resume", &json!({}), &cancelled);
    for error in [list, create, compile] {
        assert_eq!(error.unwrap_err().to_string(), "The resume workspace moved");
    }
    assert_eq!(fs::read_to_string(private.document())?, "Outside contents");
    assert_eq!(
        resume_project::discover(&outside_workspace)?.projects.len(),
        1
    );

    Ok(())
}

#[cfg(unix)]
mod external_import {
    use std::{
        path::Path,
        sync::{Arc, Mutex},
    };

    use texo::{
        external_resume::ExternalAccess,
        file_permissions::{FileOperation, FilePermission},
    };

    use super::*;

    struct Access {
        allow: bool,
        seen: Arc<Mutex<Vec<FilePermission>>>,
    }

    impl ExternalAccess for Access {
        fn authorize(&self, scope: &FilePermission, cancelled: &AtomicBool) -> Result<()> {
            self.check_active(cancelled)?;
            self.seen.lock().unwrap().push(scope.clone());
            anyhow::ensure!(self.allow, "File access was denied");
            Ok(())
        }

        fn check_active(&self, cancelled: &AtomicBool) -> Result<()> {
            anyhow::ensure!(
                !cancelled.load(std::sync::atomic::Ordering::Acquire),
                "Cancelled"
            );
            Ok(())
        }
    }

    fn import_request(path: &Path) -> serde_json::Value {
        json!({"path": path, "name": "Imported resume"})
    }

    #[test]
    fn external_tools_gate_listing_and_reading_and_import_only_the_selected_tex() -> Result<()> {
        let fixture = tempfile::tempdir()?;
        let root = fixture.path().canonicalize()?;
        let workspace = root.join("workspace");
        let outside = root.join("outside");
        fs::create_dir(&workspace)?;
        fs::create_dir(&outside)?;

        let path = outside.join("selected.tex");
        let source = crate::editor::STARTER_DOCUMENT;
        fs::write(&path, source)?;
        fs::write(outside.join("notes.txt"), "Unrelated sibling")?;
        fs::create_dir(outside.join("nested.tex"))?;
        std::os::unix::fs::symlink(&path, outside.join("link.tex"))?;

        let app = App::with_workspace(
            Editor::placeholder(Workspace::placeholder_path(&workspace))?,
            Preview::default(),
            workspace.clone(),
        )?;
        let seen = Arc::new(Mutex::new(Vec::new()));
        let mut denied = document_tools(&app)?.with_external_access(Box::new(Access {
            allow: false,
            seen: Arc::clone(&seen),
        }));

        let cancelled = AtomicBool::new(false);
        let search = json!({"directory": outside, "name_contains": ""});
        let import = import_request(&path);
        assert!(
            denied
                .execute("search_resume_files", &search, &cancelled)
                .is_err()
        );
        assert!(
            denied
                .execute("import_resume_file", &import, &cancelled)
                .is_err()
        );
        assert_eq!(fs::read_dir(&workspace)?.count(), 0);
        assert_eq!(
            *seen.lock().unwrap(),
            [
                FilePermission::new(&workspace, &outside, FileOperation::ListDirectory)?,
                FilePermission::new(&workspace, &path, FileOperation::ReadFile)?,
            ]
        );

        let mut allowed = document_tools(&app)?
            .in_directory(workspace.clone())
            .with_external_access(Box::new(Access {
                allow: true,
                seen: Arc::clone(&seen),
            }));
        let found = allowed.execute("search_resume_files", &search, &cancelled)?;
        assert_eq!(
            found["matches"],
            json!([{"name": "selected.tex", "size_bytes": source.len()}])
        );

        let imported = allowed.execute("import_resume_file", &import, &cancelled)?;
        assert_eq!(imported["saved"], true);
        assert_eq!(imported["preview_on_completion"], true);
        assert!(imported.get("tex").is_none());

        let id = imported["created"]["id"].as_str().unwrap();
        for alias in [id.to_owned(), id.to_ascii_uppercase(), id.replace('-', "")] {
            let read = json!({"document_id": alias});
            let error = allowed
                .execute("read_resume", &read, &cancelled)
                .unwrap_err();
            assert!(error.to_string().contains("next chat request"));
        }

        let copy = json!({"name": "Copy of import", "source_document_id": id});
        assert!(allowed.execute("create_resume", &copy, &cancelled).is_err());

        #[cfg(any(target_os = "macos", target_os = "linux"))]
        {
            // A loose resume can otherwise read assets from the entire workspace during compilation.
            let error = allowed
                .execute("compile_resume", &json!({}), &cancelled)
                .unwrap_err();
            assert!(error.to_string().contains("next chat request"));
        }

        let read = json!({"document_id": id});
        let result = document_tools(&app)?.execute("read_resume", &read, &cancelled)?;
        assert_eq!(result["tex"], source);

        let catalog = resume_project::discover(&workspace)?;
        let [project] = catalog.projects.as_slice() else {
            anyhow::bail!("Expected exactly one managed project");
        };
        assert_eq!(fs::read_to_string(project.document())?, source);
        assert_eq!(fs::read_dir(&project.root)?.count(), 2);
        assert_eq!(fs::read_to_string(path)?, source);
        Ok(())
    }
}
