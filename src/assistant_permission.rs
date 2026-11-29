use std::{
    cell::RefCell,
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::{
        Arc, LazyLock,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    time::Duration,
};

use anyhow::{Context, Result, bail, ensure};
use texo::{
    external_resume::ExternalAccess,
    file_permissions::{FileOperation, FilePermission, FilePermissions},
};

use crate::config::{FilePermissionMode, Settings};

const WORKSPACE_ONLY_DENIAL: &str =
    "Workspace only blocks resume file access outside the workspace";
const CANCELLATION_POLL_INTERVAL: Duration = Duration::from_millis(25);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PermissionDecision {
    Deny,
    AllowOnce,
    Remember,
}

pub struct PermissionRequest {
    pub permission: FilePermission,
    response: Sender<PermissionDecision>,
}

impl PermissionRequest {
    pub fn respond(self, decision: PermissionDecision) {
        let _ = self.response.send(decision);
    }
}

pub struct FileAccess {
    sender: Sender<PermissionRequest>,
    active: Arc<AtomicBool>,
    settings_path: Option<PathBuf>,
    user_message: String,
    denied: RefCell<BTreeSet<FilePermission>>,
}

pub struct PermissionRequests {
    receiver: Receiver<PermissionRequest>,
    active: Arc<AtomicBool>,
}

pub fn permission_channel(
    settings_path: Option<PathBuf>,
    user_message: &str,
) -> (FileAccess, PermissionRequests) {
    let (sender, receiver) = mpsc::channel();
    let active = Arc::new(AtomicBool::new(true));

    let access = FileAccess {
        sender,
        active: Arc::clone(&active),
        settings_path,
        user_message: user_message.to_owned(),
        denied: RefCell::default(),
    };
    let requests = PermissionRequests { receiver, active };

    (access, requests)
}

impl PermissionRequests {
    pub fn poll(&self) -> Option<PermissionRequest> {
        self.receiver.try_recv().ok()
    }

    #[cfg(test)]
    pub fn recv_timeout(&self, timeout: Duration) -> Result<PermissionRequest> {
        Ok(self.receiver.recv_timeout(timeout)?)
    }

    pub fn close(&self) {
        self.active.store(false, Ordering::Release);
        while self.poll().is_some() {}
    }
}

impl ExternalAccess for FileAccess {
    fn check_active(&self, cancelled: &AtomicBool) -> Result<()> {
        ensure!(!cancelled.load(Ordering::Acquire), "Assistant cancelled");
        ensure!(
            self.active.load(Ordering::Acquire),
            "File permission request ended because the resume session changed"
        );
        Ok(())
    }

    fn check_outside_path(&self, cancelled: &AtomicBool) -> Result<()> {
        self.check_active(cancelled)?;
        ensure!(
            self.mode()? != FilePermissionMode::WorkspaceOnly,
            "{WORKSPACE_ONLY_DENIAL}"
        );
        Ok(())
    }

    fn authorize(&self, permission: &FilePermission, cancelled: &AtomicBool) -> Result<()> {
        self.authorize_checked(permission, cancelled, &|| Ok(()))
    }

    fn authorize_checked(
        &self,
        permission: &FilePermission,
        cancelled: &AtomicBool,
        verify_target: &dyn Fn() -> Result<()>,
    ) -> Result<()> {
        self.check_active(cancelled)?;
        let mode = self.mode()?;
        ensure!(
            mode != FilePermissionMode::WorkspaceOnly,
            "{WORKSPACE_ONLY_DENIAL}"
        );

        ensure!(
            !self.denied.borrow().contains(permission),
            "File access was denied for this request"
        );

        let auto_search = mode == FilePermissionMode::ApproveSearches
            && permission.operation() == FileOperation::ListDirectory
            && user_named_folder(&self.user_message, permission.path());
        if mode == FilePermissionMode::FullAccess || auto_search {
            self.check_active(cancelled)?;
            return verify_target();
        }

        let store = self.settings_path.as_deref().map(FilePermissions::new);
        if let Some(store) = &store
            && store.is_remembered(permission)?
        {
            self.check_active(cancelled)?;
            return verify_target();
        }

        let decision = self.request_decision(permission, cancelled)?;
        self.check_active(cancelled)?;
        match decision {
            PermissionDecision::Deny => {
                self.denied.borrow_mut().insert(permission.clone());
                bail!("File access was denied");
            }
            PermissionDecision::AllowOnce | PermissionDecision::Remember => {
                ensure!(
                    self.mode()? == mode,
                    "File permission mode changed. Request access again."
                );
                verify_target()?;
                self.check_active(cancelled)?;

                if decision == PermissionDecision::Remember {
                    store
                        .context("Remembering file permissions is unavailable")?
                        .remember(permission)?;
                }
                Ok(())
            }
        }
    }
}

impl FileAccess {
    fn mode(&self) -> Result<FilePermissionMode> {
        match &self.settings_path {
            Some(path) => Ok(Settings::load(path)?.file_permission_mode),
            None => Ok(FilePermissionMode::Ask),
        }
    }

    fn request_decision(
        &self,
        permission: &FilePermission,
        cancelled: &AtomicBool,
    ) -> Result<PermissionDecision> {
        let (response, decision) = mpsc::channel();
        self.sender
            .send(PermissionRequest {
                permission: permission.clone(),
                response,
            })
            .context("The file permission prompt closed")?;

        loop {
            self.check_active(cancelled)?;
            match decision.recv_timeout(CANCELLATION_POLL_INTERVAL) {
                Ok(decision) => return Ok(decision),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    self.check_active(cancelled)?;
                    bail!("The file permission prompt closed");
                }
            }
        }
    }
}

/// Match a literal path from the latest user message. Spaces require balanced quotes.
pub(super) fn user_named_folder(message: &str, folder: &Path) -> bool {
    let Some(folder) = folder.to_str() else {
        return false;
    };

    // Keep quoted tokens together so a shorter path inside a quoted name cannot match.
    static TOKENS: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r#""[^"\r\n]*"|'[^'\r\n]*'|`[^`\r\n]*`|[^\s]+"#)
            .expect("valid path token pattern")
    });
    TOKENS.find_iter(message).any(|token| {
        let next = message[token.end()..].chars().next();
        if next.is_some_and(|character| !character.is_whitespace()) {
            return false;
        }

        let text = token.as_str();
        let path = ['"', '\'', '`']
            .into_iter()
            .find_map(|quote| text.strip_prefix(quote)?.strip_suffix(quote));

        path.unwrap_or(text) == folder
    })
}
