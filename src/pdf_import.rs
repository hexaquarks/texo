use std::{
    fs::File,
    io::{Read, Write},
    path::Path,
    process::{Command, Stdio},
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
    let mut command = converter_command()?;
    command.arg(input);

    let output = File::create(entrypoint).context("Could not stage the converted resume")?;
    run_converter(&mut command, &output, cancelled)
}

#[cfg(unix)]
pub(crate) fn convert_approved_file(input: File, cancelled: &AtomicBool) -> Result<String> {
    use std::io::Seek;

    validate_pdf_size(input.metadata()?.len())?;

    // Transfer the approved descriptor so the child never resolves the source path again.
    let mut command = converter_command()?;
    command.stdin(input);
    let mut output = tempfile::tempfile()?;
    run_converter(&mut command, &output, cancelled)?;

    output.rewind()?;
    let mut latex = String::new();
    output.read_to_string(&mut latex)?;
    Ok(latex)
}

fn converter_command() -> Result<Command> {
    let executable = std::env::current_exe().context("Could not locate the PDF converter")?;
    let mut command = Command::new(executable);

    // The child needs neither user credentials nor runtime assets.
    command
        .env_clear()
        .arg(WORKER_ARGUMENT)
        .stdin(Stdio::null());
    Ok(command)
}

fn run_converter(command: &mut Command, output: &File, cancelled: &AtomicBool) -> Result<()> {
    process::run_with_stdout(
        command,
        PDF_CONVERSION_TIMEOUT,
        cancelled,
        Some((output, MAX_DRAFT_BYTES as u64)),
    )?;
    Ok(())
}

pub fn has_pdf_extension(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("pdf"))
}

pub fn write_latex_from_path(path: &Path, output: impl Write) -> Result<()> {
    let input = open_pdf(path)?;
    write_latex(input, output)
}

pub fn write_latex(input: impl Read, mut output: impl Write) -> Result<()> {
    let mut bytes = Vec::new();
    input
        .take(MAX_PDF_INPUT_BYTES + 1)
        .read_to_end(&mut bytes)?;
    validate_pdf_size(bytes.len() as u64)?;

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

fn open_pdf(path: &Path) -> Result<File> {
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
    validate_pdf_size(metadata.len())?;

    Ok(file)
}

fn validate_pdf_size(bytes: u64) -> Result<()> {
    ensure!(
        bytes <= MAX_PDF_INPUT_BYTES,
        "PDF is too large. Choose a file no larger than {} MiB.",
        MAX_PDF_INPUT_BYTES / (1024 * 1024)
    );

    Ok(())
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
