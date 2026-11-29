use std::{
    fs,
    path::Path,
    sync::{atomic::AtomicBool, mpsc::Sender},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Result, bail};
use ratatui::{
    crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers},
    layout::Rect,
};
use texo::{
    external_resume::ExternalAccess,
    file_permissions::{FileOperation, FilePermission},
};

use super::{App, test_support::application};
use crate::{
    assistant_job::CompletedTask,
    assistant_permission::{FileAccess, permission_channel},
    config::Settings,
};

const WAIT_LIMIT: Duration = Duration::from_secs(2);
const POLL_INTERVAL: Duration = Duration::from_millis(5);

fn begin_permission(
    app: &mut App,
    directory: &Path,
) -> Result<(FileAccess, FilePermission, Sender<CompletedTask>)> {
    let path = directory.join("outside.tex");
    fs::write(&path, "Fixture resume")?;
    let permission = FilePermission::new(
        &app.canonical_workspace_root,
        &path,
        FileOperation::ReadFile,
    )?;
    let (access, requests) = permission_channel(None, "");
    let result = app.session.assistant.pending_file_request(requests);

    Ok((access, permission, result))
}

fn wait_for_prompt(app: &mut App) -> Result<()> {
    let deadline = Instant::now() + WAIT_LIMIT;
    while !app.session.assistant.permission_pending() {
        app.receive_assistant();
        if Instant::now() >= deadline {
            app.session.assistant.cancel();
            bail!("Permission dialog did not open");
        }
        thread::sleep(POLL_INTERVAL);
    }

    Ok(())
}

#[test]
fn switching_resumes_ends_the_pending_file_request() -> Result<()> {
    let (directory, mut app) = application()?;
    let other = directory.path().join("other.tex");
    fs::write(&other, "Other source")?;
    let external = tempfile::tempdir()?;
    let (access, permission, _result) = begin_permission(&mut app, external.path())?;

    thread::scope(|thread| {
        let worker = thread.spawn(move || access.authorize(&permission, &AtomicBool::new(false)));
        wait_for_prompt(&mut app)?;
        let worker_was_waiting = !worker.is_finished();
        let overlay_was_open = app.overlay_open();

        let edit = Event::Key(KeyEvent::new(KeyCode::Char('!'), KeyModifiers::NONE));
        let quit = app.handle_event(edit, Rect::new(0, 0, 120, 40));
        let editor_changed = app.session.editor.source().contains('!');
        let permission_waited_for_decision = app.session.assistant.permission_pending();

        app.open_document(other.clone());
        assert_eq!(app.session.editor.path, other);
        assert!(!app.session.assistant.permission_pending());

        let error = worker.join().unwrap().unwrap_err();
        assert!(worker_was_waiting);
        assert!(!overlay_was_open);
        assert!(!quit && editor_changed && permission_waited_for_decision);
        assert!(error.to_string().contains("session changed"));
        Ok(())
    })
}

#[test]
fn switching_workspaces_ends_the_pending_file_request() -> Result<()> {
    let (_directory, mut app) = application()?;
    let destination = tempfile::tempdir()?;
    let root = destination.path().canonicalize()?;
    let (access, permission, _result) = begin_permission(&mut app, &root)?;

    thread::scope(|thread| {
        let worker = thread.spawn(move || access.authorize(&permission, &AtomicBool::new(false)));
        wait_for_prompt(&mut app)?;
        assert!(!worker.is_finished());

        app.replace_workspace(root.clone(), Settings::default(), false)?;
        assert_eq!(app.projects.root(), root);
        assert!(!app.session.assistant.permission_pending());

        let error = worker.join().unwrap().unwrap_err();
        assert!(error.to_string().contains("session changed"));
        Ok(())
    })
}

#[test]
fn pending_approval_takes_priority_over_the_saved_permissions_panel() -> Result<()> {
    use ratatui::{Terminal, backend::TestBackend};

    let (_directory, mut app) = application()?;
    let external = tempfile::tempdir()?;
    let (access, permission, _result) = begin_permission(&mut app, external.path())?;
    app.focus = super::Focus::Assistant;
    app.session
        .assistant
        .open_permissions_panel(&external.path().join("config.toml"));

    thread::scope(|thread| {
        let worker = thread.spawn(move || access.authorize(&permission, &AtomicBool::new(false)));
        wait_for_prompt(&mut app)?;

        let mut terminal = Terminal::new(TestBackend::new(120, 35))?;
        terminal.draw(|frame| app.draw(frame))?;
        let buffer = terminal.backend().buffer();
        let view: String = buffer.content.iter().map(|cell| cell.symbol()).collect();
        let escape = Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        let first_escape_quit = app.handle_event(escape.clone(), buffer.area);
        let approval_dismissed = !app.session.assistant.permission_pending();
        let saved_panel_remained_open = app.session.assistant.permissions_panel_open();
        let second_escape_quit = app.handle_event(escape, buffer.area);
        let saved_panel_dismissed = !app.session.assistant.permissions_panel_open();

        app.session.assistant.cancel();
        assert!(worker.join().unwrap().is_err());
        assert!(view.contains("Import .tex file"));
        assert!(view.contains("outside.tex"));
        assert!(view.contains("Workspace"));
        assert!(view.contains("Imported text") && view.contains("provider"));
        assert!(!view.contains("Resume file permissions"));
        assert!(!first_escape_quit && !second_escape_quit);
        assert!(approval_dismissed && saved_panel_remained_open && saved_panel_dismissed);
        Ok(())
    })
}

#[cfg(unix)]
#[test]
fn workspace_only_denies_before_probing_outside_paths() -> Result<()> {
    use serde_json::json;
    use texo::{resume_tools::ResumeTools, tools::ToolSet};

    use crate::config::FilePermissionMode;

    let (workspace, app) = application()?;
    let outside = tempfile::tempdir()?;
    let directory = outside.path().canonicalize()?;
    let file = directory.join("existing.tex");
    fs::write(&file, "External fixture")?;

    let settings = workspace.path().join("config.toml");
    Settings::save_file_permission_mode(&settings, FilePermissionMode::WorkspaceOnly)?;
    let store = texo::file_permissions::FilePermissions::new(&settings);
    let workspace_root = workspace.path().canonicalize()?;
    store.remember(&FilePermission::new(
        &workspace_root,
        &directory,
        FileOperation::ListDirectory,
    )?)?;
    store.remember(&FilePermission::new(
        &workspace_root,
        &file,
        FileOperation::ReadFile,
    )?)?;

    let message = format!("Find resumes in {directory:?}");
    let (access, requests) = permission_channel(Some(settings.clone()), &message);
    let mut tools = ResumeTools::new("resume.tex".into(), String::new())
        .in_workspace(Box::new(app.assistant_workspace()?))
        .with_external_access(Box::new(access));
    let cancelled = AtomicBool::new(false);

    for path in [&directory, &directory.join("missing-folder")] {
        let args = json!({"directory": path, "name_contains": ""});
        let error = tools
            .execute("search_resume_files", &args, &cancelled)
            .unwrap_err();
        assert!(error.to_string().starts_with("Workspace only blocks"));
    }
    for path in [&file, &directory.join("missing.tex")] {
        let args = json!({"path": path, "name": "External fixture"});
        let error = tools
            .execute("import_resume_file", &args, &cancelled)
            .unwrap_err();
        assert!(error.to_string().starts_with("Workspace only blocks"));
    }

    let args = json!({"directory": workspace.path().canonicalize()?, "name_contains": ""});
    let found = tools.execute("search_resume_files", &args, &cancelled)?;
    assert_eq!(found["matches"][0]["name"], "resume.tex");

    let alias = workspace.path().canonicalize()?.join("outside");
    std::os::unix::fs::symlink(&directory, &alias)?;
    let args = json!({"directory": alias, "name_contains": ""});
    assert!(
        tools
            .execute("search_resume_files", &args, &cancelled)
            .is_err()
    );

    store.revoke(&FilePermission::new(
        &workspace_root,
        &directory,
        FileOperation::ListDirectory,
    )?)?;
    Settings::save_file_permission_mode(&settings, FilePermissionMode::ApproveSearches)?;
    let args = json!({"directory": directory, "name_contains": ""});
    let found = tools.execute("search_resume_files", &args, &cancelled)?;
    assert_eq!(found["matches"][0]["name"], "existing.tex");

    store.revoke(&FilePermission::new(
        &workspace_root,
        &file,
        FileOperation::ReadFile,
    )?)?;
    Settings::save_file_permission_mode(&settings, FilePermissionMode::FullAccess)?;
    let args = json!({"path": file, "name": "External fixture"});
    let imported = tools.execute("import_resume_file", &args, &cancelled)?;
    assert_eq!(imported["saved"], true);
    assert!(requests.poll().is_none());
    Ok(())
}

#[cfg(unix)]
#[test]
fn remembering_a_replaced_import_target_leaves_no_grant() -> Result<()> {
    use serde_json::json;
    use texo::{file_permissions::FilePermissions, resume_tools::ResumeTools, tools::ToolSet};

    use crate::assistant_permission::PermissionDecision;

    let (workspace, app) = application()?;
    let external = tempfile::tempdir()?;
    let root = external.path().canonicalize()?;
    let source = root.join("selected.tex");
    let replacement = root.join("replacement.tex");
    fs::write(&source, "Synthetic original")?;
    fs::write(&replacement, "Synthetic replacement")?;

    let settings = workspace.path().join("config.toml");
    let store = FilePermissions::new(&settings);
    let (access, requests) = permission_channel(Some(settings), "");
    let mut tools = ResumeTools::new("resume.tex".into(), String::new())
        .in_workspace(Box::new(app.assistant_workspace()?))
        .with_external_access(Box::new(access));
    let args = json!({"path": source, "name": "Synthetic import"});

    thread::scope(|thread| {
        let worker = thread
            .spawn(move || tools.execute("import_resume_file", &args, &AtomicBool::new(false)));
        let request = requests.recv_timeout(WAIT_LIMIT)?;
        let changed = fs::rename(replacement, &source);
        request.respond(PermissionDecision::Remember);
        let error = worker.join().unwrap().unwrap_err();

        changed?;
        assert!(error.to_string().contains("path changed during approval"));
        assert!(
            store.list()?.is_empty(),
            "A replacement must never receive a grant"
        );
        Ok(())
    })
}
