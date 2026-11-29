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
    let (access, requests) = permission_channel(None);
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
        assert!(!view.contains("Remembered file permissions"));
        assert!(!first_escape_quit && !second_escape_quit);
        assert!(approval_dismissed && saved_panel_remained_open && saved_panel_dismissed);
        Ok(())
    })
}
