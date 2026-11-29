use std::{
    fs::File,
    io::{Read, Write},
    path::Path,
    process::Command,
    sync::atomic::AtomicBool,
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use docling_core::{DoclingDocument, Node};

use crate::{process, resume_tools::MAX_DRAFT_BYTES};

pub const WORKER_ARGUMENT: &str = "--convert-import-pdf";

const MAX_PDF_INPUT_BYTES: u64 = 16 * 1024 * 1024;
const PDF_CONVERSION_TIMEOUT: Duration = Duration::from_secs(10);
const DOCUMENT_START: &str = r"\begin{document}";
const DOCUMENT_END: &str = r"\end{document}";

pub fn prepare(input: &Path, entrypoint: &Path, cancelled: &AtomicBool) -> Result<()> {
    let executable = std::env::current_exe().context("Could not locate the PDF converter")?;
    let mut command = Command::new(executable);

    // The child processes untrusted input and needs neither user credentials nor runtime assets.
    command.env_clear().arg(WORKER_ARGUMENT).arg(input);

    let output = File::create(entrypoint).context("Could not stage the converted resume")?;
    process::run_with_stdout(
        &mut command,
        PDF_CONVERSION_TIMEOUT,
        cancelled,
        Some((&output, MAX_DRAFT_BYTES as u64)),
    )?;
    Ok(())
}

pub fn write_latex(path: &Path, mut output: impl Write) -> Result<()> {
    let bytes = read_pdf(path)?;
    let pdf = docling_pdf::convert_text_layer_pages(&bytes, "resume.pdf", None)
        .map_err(|_| anyhow::anyhow!("Could not read PDF. Choose a valid, unencrypted PDF."))?;

    let mut text = DoclingDocument::new("resume");
    for node in pdf.nodes {
        collect_literal_text(node, &mut text);
    }

    let exported = text.export_to_latex();
    let (_, document) = exported
        .split_once(DOCUMENT_START)
        .context("Could not export the PDF as standalone LaTeX")?;
    let body = document
        .trim_end()
        .strip_suffix(DOCUMENT_END)
        .context("Could not export the PDF as standalone LaTeX")?
        .trim();

    ensure!(
        !body.is_empty(),
        "Could not extract usable PDF text. Choose a text-based PDF."
    );

    // The text layer needs only the standard article class already used by Texo.
    let latex =
        format!("\\documentclass{{article}}\n\n{DOCUMENT_START}\n\n{body}\n\n{DOCUMENT_END}\n");
    ensure!(
        latex.len() <= MAX_DRAFT_BYTES,
        "Converted LaTeX is too large. Choose a shorter PDF."
    );

    output.write_all(latex.as_bytes())?;
    Ok(())
}

fn read_pdf(path: &Path) -> Result<Vec<u8>> {
    #[cfg(unix)]
    let file = {
        use rustix::fs::{Mode, OFlags, open};

        // A selected path can change before the worker opens it. Do not block on a FIFO.
        let flags =
            OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NONBLOCK | OFlags::NOFOLLOW | OFlags::NOCTTY;
        open(path, flags, Mode::empty()).map(File::from)
    };
    #[cfg(not(unix))]
    let file = File::open(path);

    let file = file.context("Could not open the PDF")?;
    let metadata = file.metadata()?;
    ensure!(metadata.is_file(), "Choose a regular PDF file");

    let mut bytes = Vec::new();
    if metadata.len() <= MAX_PDF_INPUT_BYTES {
        file.take(MAX_PDF_INPUT_BYTES + 1).read_to_end(&mut bytes)?;
    }
    ensure!(
        metadata.len() <= MAX_PDF_INPUT_BYTES && bytes.len() as u64 <= MAX_PDF_INPUT_BYTES,
        "PDF is too large. Choose a file no larger than {} MiB.",
        MAX_PDF_INPUT_BYTES / (1024 * 1024)
    );

    Ok(bytes)
}

fn collect_literal_text(node: Node, document: &mut DoclingDocument) {
    let text = match node {
        Node::Located { inner, .. } => return collect_literal_text(*inner, document),
        Node::Group { children, .. } => {
            for child in children {
                collect_literal_text(child, document);
            }
            return;
        }
        Node::Paragraph { text }
        | Node::Heading { text, .. }
        | Node::Caption { text, .. }
        | Node::LabeledText { text, .. }
        | Node::CheckboxItem { text, .. } => text,
        Node::ListItem { text, marker, .. } => match marker {
            Some(marker) => format!("{marker} {text}"),
            None => text,
        },
        _ => return,
    };

    // TextDump uses Docling's literal LaTeX escaping. Paragraph nodes also
    // interpret Markdown spans, which can pass code or formulas through verbatim.
    let text = text.replace(char::is_control, " ");
    if !text.trim().is_empty() {
        document.push(Node::TextDump(text));
    }
}
