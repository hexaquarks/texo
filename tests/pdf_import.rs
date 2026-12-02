use std::{fs, path::Path, process::Command};

use anyhow::Result;

fn convert(path: &Path) -> std::io::Result<std::process::Output> {
    Command::new(env!("CARGO_BIN_EXE_texo"))
        .arg("--convert-import-pdf")
        .arg(path)
        .env_clear()
        .output()
}

#[test]
fn pdf_worker_exports_standalone_latex_with_literal_text() -> Result<()> {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/import-single-column.pdf");
    let output = convert(&path)?;

    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let latex = String::from_utf8(output.stdout)?;

    assert!(latex.starts_with(r"\documentclass{article}"));
    assert!(latex.trim_end().ends_with(r"\end{document}"));
    assert!(!latex.contains(r"\usepackage"));
    assert!(latex.contains("Montréal"));
    assert!(latex.contains(r"25\%"));
    assert!(latex.contains(r"research \& reporting"));
    assert!(
        latex.contains(r"\$\textbackslash{}input\{private\}\$"),
        "{latex}"
    );

    Ok(())
}

#[test]
fn pdf_worker_rejects_bad_input_without_writing_latex() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let invalid = folder.path().join("invalid.PDF");
    fs::write(&invalid, "%PDF-1.7\ninvalid data")?;
    let scan = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/import-image-only.pdf");

    for (path, message) in [
        (invalid.as_path(), "Could not read PDF"),
        (scan.as_path(), "Could not extract usable PDF text"),
    ] {
        let output = convert(path)?;

        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        let diagnostic = String::from_utf8(output.stderr)?;
        assert!(diagnostic.contains(message), "{diagnostic}");
    }

    Ok(())
}

#[test]
fn pdf_worker_rejects_files_over_the_input_limit() -> Result<()> {
    const OVERSIZED_PDF_BYTES: u64 = 17 * 1024 * 1024;

    let folder = tempfile::tempdir()?;
    let path = folder.path().join("oversized.pdf");
    fs::File::create(&path)?.set_len(OVERSIZED_PDF_BYTES)?;

    let output = convert(&path)?;
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8(output.stderr)?.contains("PDF is too large"));

    Ok(())
}
