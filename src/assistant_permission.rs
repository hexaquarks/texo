use std::{
    cell::RefCell,
    collections::BTreeSet,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    time::Duration,
};

use anyhow::{Context, Result, bail, ensure};
use texo::{
    external_resume::ExternalAccess,
    file_permissions::{FilePermission, FilePermissions},
};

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
    remembered: Option<FilePermissions>,
    denied: RefCell<BTreeSet<FilePermission>>,
}

pub struct PermissionRequests {
    receiver: Receiver<PermissionRequest>,
    active: Arc<AtomicBool>,
}

pub fn permission_channel(remembered: Option<FilePermissions>) -> (FileAccess, PermissionRequests) {
    let (sender, receiver) = mpsc::channel();
    let active = Arc::new(AtomicBool::new(true));

    let access = FileAccess {
        sender,
        active: Arc::clone(&active),
        remembered,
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

    fn authorize(&self, permission: &FilePermission, cancelled: &AtomicBool) -> Result<()> {
        self.check_active(cancelled)?;
        ensure!(
            !self.denied.borrow().contains(permission),
            "File access was denied for this request"
        );

        if let Some(store) = &self.remembered
            && store.is_remembered(permission)?
        {
            return self.check_active(cancelled);
        }

        let decision = self.request_decision(permission, cancelled)?;
        self.check_active(cancelled)?;
        match decision {
            PermissionDecision::AllowOnce => Ok(()),
            PermissionDecision::Remember => self
                .remembered
                .as_ref()
                .context("Remembering file permissions is unavailable")?
                .remember(permission),
            PermissionDecision::Deny => {
                self.denied.borrow_mut().insert(permission.clone());
                bail!("File access was denied");
            }
        }
    }
}

impl FileAccess {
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
