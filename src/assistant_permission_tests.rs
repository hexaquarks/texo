use std::{
    fs,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::Duration,
};

use anyhow::Result;

use crate::assistant_permission::{PermissionDecision, PermissionRequest, permission_channel};
use texo::{
    external_resume::ExternalAccess,
    file_permissions::{FileOperation, FilePermission},
};

const TEST_WAIT: Duration = Duration::from_secs(2);

fn permission_fixture() -> Result<(tempfile::TempDir, FilePermission)> {
    let directory = tempfile::tempdir()?;
    let root = directory.path().canonicalize()?;
    let workspace = root.join("workspace");
    let outside = root.join("resume.tex");
    fs::create_dir(&workspace)?;
    fs::write(&outside, "Fixture resume")?;

    let permission = FilePermission::new(&workspace, &outside, FileOperation::ReadFile)?;
    Ok((directory, permission))
}

#[test]
fn pending_worker_resumes_only_after_a_decision() -> Result<()> {
    let (access, requests) = permission_channel(None);
    let cancelled = AtomicBool::new(false);
    let (_directory, permission) = permission_fixture()?;

    thread::scope(|thread| {
        let cancellation = &cancelled;
        let requested = &permission;
        let worker = thread.spawn(move || access.authorize(requested, cancellation));
        let request = requests.recv_timeout(TEST_WAIT)?;
        assert_eq!(request.permission, permission);
        assert!(!worker.is_finished());

        request.respond(PermissionDecision::AllowOnce);
        worker.join().unwrap()
    })
}

#[test]
fn denial_releases_the_pending_worker() -> Result<()> {
    let (access, requests) = permission_channel(None);
    let cancelled = AtomicBool::new(false);
    let (_directory, permission) = permission_fixture()?;

    thread::scope(|thread| {
        let cancellation = &cancelled;
        let requested = &permission;
        let worker = thread.spawn(move || access.authorize(requested, cancellation));
        requests
            .recv_timeout(TEST_WAIT)?
            .respond(PermissionDecision::Deny);

        let error = worker.join().unwrap().unwrap_err();
        assert!(error.to_string().contains("denied"));
        Ok(())
    })
}

#[test]
fn cancellation_releases_the_worker_even_if_the_request_is_still_open() -> Result<()> {
    let (access, requests) = permission_channel(None);
    let cancelled = AtomicBool::new(false);
    let (_directory, permission) = permission_fixture()?;

    thread::scope(|thread| {
        let cancellation = &cancelled;
        let requested = &permission;
        let worker = thread.spawn(move || access.authorize(requested, cancellation));
        let request: PermissionRequest = requests.recv_timeout(TEST_WAIT)?;
        cancelled.store(true, Ordering::Release);

        let error = worker.join().unwrap().unwrap_err();
        assert!(error.to_string().contains("cancelled"));
        request.respond(PermissionDecision::AllowOnce);
        Ok(())
    })
}

#[test]
fn ending_session_access_disconnects_unanswered_requests() -> Result<()> {
    let (access, requests) = permission_channel(None);
    let cancelled = AtomicBool::new(false);
    let (_directory, permission) = permission_fixture()?;

    thread::scope(|thread| {
        let cancellation = &cancelled;
        let requested = &permission;
        let worker = thread.spawn(move || access.authorize(requested, cancellation));
        let request = requests.recv_timeout(TEST_WAIT)?;
        assert!(!worker.is_finished());

        requests.close();
        request.respond(PermissionDecision::AllowOnce);
        let error = worker.join().unwrap().unwrap_err();
        assert!(error.to_string().contains("session"));
        Ok(())
    })
}

#[test]
fn an_inline_prompt_names_the_scope_and_defaults_to_deny() -> Result<()> {
    use ratatui::{
        Terminal,
        backend::TestBackend,
        crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers},
        layout::Rect,
        widgets::Paragraph,
    };

    use crate::file_permission_prompt::FilePermissionPrompt;

    let (access, requests) = permission_channel(None);
    let cancelled = AtomicBool::new(false);
    let (_directory, permission) = permission_fixture()?;

    thread::scope(|thread| {
        let cancellation = &cancelled;
        let requested = &permission;
        let worker = thread.spawn(move || access.authorize(requested, cancellation));
        let request = requests.recv_timeout(TEST_WAIT)?;
        let mut dialog = FilePermissionPrompt::new(request);
        let mut terminal = Terminal::new(TestBackend::new(100, 36))?;
        let chat = Rect::new(48, 3, 50, 30);
        terminal.draw(|frame| {
            frame.render_widget(
                Paragraph::new("Editor remains visible"),
                Rect::new(0, 5, 40, 1),
            );
            dialog.draw(frame, chat, true);
        })?;

        let buffer = terminal.backend().buffer();
        let view: String = buffer.content.iter().map(|cell| cell.symbol()).collect();
        for text in [
            "Editor remains visible",
            "Workspace",
            "resume.tex",
            "Import .tex file",
            "Allow once",
            "Allow and remember",
            "Deny",
        ] {
            assert!(
                view.contains(text),
                "Missing {text} in the permission dialog"
            );
        }

        let enter = Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        let decision = dialog.handle(enter, chat).unwrap();
        assert_eq!(decision, PermissionDecision::Deny);

        dialog.respond(decision);
        assert!(worker.join().unwrap().is_err());
        Ok(())
    })
}

#[test]
fn remembered_access_resumes_only_for_the_exact_grant_and_revocation_prompts_again() -> Result<()> {
    use texo::file_permissions::FilePermissions;

    let (directory, permission) = permission_fixture()?;
    let settings = directory.path().join("config.toml");
    let store = FilePermissions::new(&settings);

    let (access, requests) = permission_channel(Some(FilePermissions::new(&settings)));
    let cancelled = AtomicBool::new(false);
    thread::scope(|thread| {
        let cancellation = &cancelled;
        let requested = &permission;
        let worker = thread.spawn(move || access.authorize(requested, cancellation));
        requests
            .recv_timeout(TEST_WAIT)?
            .respond(PermissionDecision::Remember);
        worker.join().unwrap()
    })?;

    assert!(store.is_remembered(&permission)?);
    let (access, requests) = permission_channel(Some(FilePermissions::new(&settings)));
    access.authorize(&permission, &cancelled)?;
    assert!(requests.poll().is_none());

    let parent = permission.path().parent().unwrap();
    let directory_permission =
        FilePermission::new(permission.workspace(), parent, FileOperation::ListDirectory)?;
    assert!(!store.is_remembered(&directory_permission)?);

    store.revoke(&permission)?;
    assert!(!store.is_remembered(&permission)?);
    thread::scope(|thread| {
        let cancellation = &cancelled;
        let requested = &permission;
        let worker = thread.spawn(move || access.authorize(requested, cancellation));
        let request = requests.recv_timeout(TEST_WAIT)?;
        assert_eq!(request.permission, permission);
        request.respond(PermissionDecision::Deny);

        assert!(worker.join().unwrap().is_err());
        Ok(())
    })
}
