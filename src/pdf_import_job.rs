use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
    thread::{self, JoinHandle},
};

use anyhow::{Result, anyhow};

use crate::resume_project::ImportPlan;

pub struct PdfImportJob {
    result: Receiver<Result<ImportPlan>>,
    cancelled: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl PdfImportJob {
    pub fn start(path: PathBuf) -> Result<Self> {
        let (sender, result) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let worker_cancelled = Arc::clone(&cancelled);

        let worker = thread::Builder::new()
            .name("texo-pdf-import".into())
            .spawn(move || {
                let plan = ImportPlan::prepare_pdf(&path, &worker_cancelled);
                let _ = sender.send(plan);
            })?;

        Ok(Self {
            result,
            cancelled,
            worker: Some(worker),
        })
    }

    pub fn poll(&self) -> Option<Result<ImportPlan>> {
        match self.result.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                Some(Err(anyhow!("The PDF converter stopped unexpectedly")))
            }
        }
    }
}

impl Drop for PdfImportJob {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
