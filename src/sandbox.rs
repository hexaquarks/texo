//! Offline compilation of an agent draft. No saved document is modified.
use anyhow::Result;
use std::{
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};

#[cfg(target_os = "macos")]
const POLICY: &str = r#"
(version 1)
(deny default)
(import "dyld-support.sb")
(allow process-exec (literal (param "COMPILER")))
(allow sysctl-read)

(allow file-read-metadata)
(allow file-read* (subpath "/System/Library") (subpath "/usr/lib") (subpath "/usr/share")
    (subpath "/Library/Fonts") (literal "/dev/urandom") (literal "/dev/null")
    (literal (param "COMPILER")) (subpath (param "CACHE"))
    (subpath (param "RESUME")) (subpath (param "BUILD"))
    (regex #"^/opt/homebrew/.*\.dylib$") (regex #"^/usr/local/.*\.dylib$"))
(allow file-write* (subpath (param "BUILD")) (literal "/dev/null"))
(allow mach-lookup (global-name "com.apple.FontObjectsServer")
    (global-name "com.apple.fonts") (global-name "com.apple.system.logger"))
"#;

pub struct CompiledDraft {
    pub pdf_path: PathBuf,
    pub diagnostics: String,
    _directory: tempfile::TempDir,
}

/// Only bundle support files can be downloaded; project inputs are never fetched.
pub fn is_bundle_resource(name: &str) -> bool {
    let safe_name = !name.is_empty()
        && !name.starts_with('-')
        && !name.contains("..")
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte));
    let supported_extension = Path::new(name)
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            matches!(
                extension,
                "sty" | "cls" | "ltx" | "tfm" | "pfb" | "enc" | "map" | "fd" | "def" | "ldf"
            )
        });

    safe_name && supported_extension
}

/// Fetch one support file without executing any document or reading project configuration.
pub fn cache_resource(name: &str, cancelled: &AtomicBool) -> Result<()> {
    use anyhow::ensure;
    use std::{process::Command, time::Duration};

    const RESOURCE_TIMEOUT: Duration = Duration::from_secs(120);
    ensure!(
        is_bundle_resource(name),
        "Not a supported LaTeX bundle resource"
    );
    let directory = tempfile::tempdir()?;
    let output = crate::process::run(
        Command::new("tectonic")
            .current_dir(directory.path())
            .args(["-X", "bundle", "cat", name]),
        RESOURCE_TIMEOUT,
        cancelled,
    )?;

    // Some Tectonic versions return success even when the bundle lookup failed.
    ensure!(
        !output.lines().any(|line| line.starts_with("error:")),
        "Could not download {name}. It may be a custom project file or the bundle may be unavailable."
    );
    Ok(())
}

pub fn compile(source: &str, directory: &Path, cancelled: &AtomicBool) -> Result<String> {
    Ok(build(source, directory, cancelled)?.diagnostics)
}

pub fn build(source: &str, directory: &Path, cancelled: &AtomicBool) -> Result<CompiledDraft> {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        compile_isolated(source, directory, cancelled)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = (source, directory, cancelled);
        anyhow::bail!("Isolated compilation requires macOS or Linux (including WSL)")
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn compile_isolated(
    source: &str,
    directory: &Path,
    cancelled: &AtomicBool,
) -> Result<CompiledDraft> {
    use anyhow::{Context, ensure};
    use std::{io::Write, time::Duration};

    const COMPILE_TIMEOUT: Duration = Duration::from_secs(120);

    let compiler = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .map(|directory| directory.join("tectonic"))
        .find(|path| path.is_file())
        .context("Install Tectonic to compile resumes")?
        .canonicalize()?;

    let home = directories::BaseDirs::new().context("Cannot locate the local TeX cache")?;
    let cache = tectonic_cache()?;

    let directory = directory.canonicalize()?;
    let project_root = project_root(&directory);
    let build = tempfile::tempdir()?;
    let build_path = build.path().canonicalize()?;

    let input_directory = link_project_assets(&project_root, &directory, &build_path)?;

    let mut input = tempfile::Builder::new()
        .prefix(".texo-agent-")
        .suffix(".tex")
        .tempfile_in(&input_directory)?;
    input.write_all(source.as_bytes())?;

    let mut command = isolated_command(&compiler, &cache, &project_root, &build_path)?;
    command.current_dir(&directory);
    command
        .args([
            "-X",
            "compile",
            "--untrusted",
            "--only-cached",
            "--keep-logs",
            "--outdir",
        ])
        .arg(&input_directory)
        .arg(input.path())
        .env("HOME", home.home_dir())
        .env("TECTONIC_CACHE_DIR", &cache);

    let diagnostics = crate::process::run(&mut command, COMPILE_TIMEOUT, cancelled)?;
    ensure!(
        input.path().with_extension("pdf").is_file(),
        "Compilation produced no PDF"
    );

    Ok(CompiledDraft {
        pdf_path: input.path().with_extension("pdf"),
        diagnostics,
        _directory: build,
    })
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn tectonic_cache() -> Result<PathBuf> {
    use anyhow::Context;

    let project = directories::ProjectDirs::from("", "TectonicProject", "Tectonic")
        .context("Cannot locate the local TeX cache")?;
    let cache = std::env::var_os("TECTONIC_CACHE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| project.cache_dir().to_path_buf());

    cache.canonicalize().context(
        "Local LaTeX resources are missing. Prepare Tectonic's cache before using offline compilation",
    )
}

// Mirror only the directories leading to the entrypoint. Linking a whole parent directory
// would put the draft outside temporary storage; flattening it breaks ../ includes.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn link_project_assets(root: &Path, directory: &Path, build: &Path) -> Result<PathBuf> {
    use std::fs;

    const MAX_ROOT_ENTRIES: usize = 1024;
    let relative = directory.strip_prefix(root)?;
    let mut components = relative.components().peekable();
    let mut original = root.to_path_buf();
    let mut destination = build.to_path_buf();

    loop {
        for (index, entry) in fs::read_dir(&original)?.enumerate() {
            anyhow::ensure!(
                index < MAX_ROOT_ENTRIES,
                "Resume folder contains too many entries"
            );
            let entry = entry?;
            let target = destination.join(entry.file_name());
            let is_ancestor = components
                .peek()
                .is_some_and(|part| part.as_os_str() == entry.file_name());

            if is_ancestor {
                fs::create_dir(&target)?;
            } else {
                // The sandbox checks symlink targets, so external assets remain unreadable.
                std::os::unix::fs::symlink(entry.path(), target)?;
            }
        }

        let Some(component) = components.next() else {
            return Ok(destination);
        };
        original.push(component);
        destination.push(component);
    }
}

pub const PROJECT_MANIFEST_FILE: &str = "texo.toml";
pub const MAX_PROJECT_MANIFEST_BYTES: u64 = 16 * 1024;

/// A nested entrypoint may include assets elsewhere in its own project, never in a sibling project.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn project_root(directory: &Path) -> PathBuf {
    #[derive(serde::Deserialize)]
    struct CompileManifest {
        entrypoint: PathBuf,
    }

    for root in directory.ancestors() {
        let path = root.join(PROJECT_MANIFEST_FILE);
        let Ok(metadata) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if !metadata.is_file() || metadata.len() > MAX_PROJECT_MANIFEST_BYTES {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(path) else {
            continue;
        };
        let Ok(manifest) = toml_edit::de::from_str::<CompileManifest>(&text) else {
            continue;
        };

        if !manifest
            .entrypoint
            .components()
            .all(|part| matches!(part, std::path::Component::Normal(_)))
        {
            continue;
        }
        if root
            .join(manifest.entrypoint)
            .parent()
            .and_then(|path| path.canonicalize().ok())
            .as_deref()
            == Some(directory)
        {
            return root.to_path_buf();
        }
    }
    directory.to_path_buf()
}

// Use Apple's loader rules rather than reproducing platform-specific loader permissions.
// All other access is denied unless explicitly listed in POLICY.
#[cfg(target_os = "macos")]
fn isolated_command(
    compiler: &Path,
    cache: &Path,
    resume: &Path,
    build: &Path,
) -> Result<std::process::Command> {
    let mut command = std::process::Command::new("/usr/bin/sandbox-exec");

    // Parameters are separate argv entries, never interpolated into sandbox syntax.
    for (name, path) in [
        ("COMPILER", compiler),
        ("CACHE", cache),
        ("RESUME", resume),
        ("BUILD", build),
    ] {
        command
            .arg("-D")
            .arg(format!("{name}={}", path.canonicalize()?.display()));
    }

    command
        .args(["-p", POLICY])
        .arg(compiler.canonicalize()?)
        .current_dir(resume)
        .env_clear()
        .env("TMPDIR", build)
        .env("PATH", "/usr/bin:/bin");

    Ok(command)
}

#[cfg(target_os = "linux")]
fn isolated_command(
    compiler: &Path,
    cache: &Path,
    resume: &Path,
    build: &Path,
) -> Result<std::process::Command> {
    use anyhow::Context;

    let sandbox = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .map(|directory| directory.join("bwrap"))
        .find(|path| path.is_file())
        .context("Install Bubblewrap (bwrap) to compile resumes safely")?
        .canonicalize()?;
    let mut command = std::process::Command::new(sandbox);
    command.args([
        "--unshare-all",
        "--die-with-parent",
        "--new-session",
        "--cap-drop",
        "ALL",
    ]);

    // Start with an empty filesystem and share only installed runtimes and fonts.
    // Mounting the host root would expose unrelated documents and credentials.
    for system_path in [
        "/usr/lib",
        "/usr/lib64",
        "/lib",
        "/lib64",
        "/usr/share/fonts",
        "/etc/fonts",
        "/etc/ld.so.cache",
        // Nix installs the compiler's immutable loader/library closure here.
        "/nix/store",
    ] {
        if Path::new(system_path).exists() {
            command.args(["--ro-bind", system_path, system_path]);
        }
    }

    for path in [compiler, cache, resume] {
        let path = path.canonicalize()?;
        command.arg("--ro-bind").arg(&path).arg(&path);
    }

    bind_bibliography_tools(&mut command, std::env::var_os("PATH").as_deref())?;

    let build = build.canonicalize()?;
    command.arg("--bind").arg(&build).arg(&build);
    command.args(["--proc", "/proc", "--dev", "/dev"]);
    command.arg("--chdir").arg(resume.canonicalize()?);
    command
        .env_clear()
        .env("TMPDIR", &build)
        .env("PATH", "/usr/bin:/bin");

    // Tectonic initializes its TLS client even for offline builds. Give it the
    // system trust bundle; the isolated network namespace still blocks network access.
    for bundle in [
        "/etc/ssl/certs/ca-certificates.crt",
        "/etc/pki/tls/certs/ca-bundle.crt",
        "/etc/ssl/cert.pem",
    ] {
        if Path::new(bundle).is_file() {
            command
                .arg("--ro-bind")
                .arg(Path::new(bundle).canonicalize()?)
                .arg(bundle);
            command.env("SSL_CERT_FILE", bundle);
            break;
        }
    }

    command.arg("--").arg(compiler.canonicalize()?);

    Ok(command)
}

#[cfg(target_os = "linux")]
fn bind_bibliography_tools(
    command: &mut std::process::Command,
    search_path: Option<&std::ffi::OsStr>,
) -> Result<()> {
    let current_directory = std::env::current_dir()?;
    let mut found_biber = false;

    for name in ["tectonic-biber", "biber"] {
        let Ok(executable) = which::which_in(name, search_path, &current_directory) else {
            continue;
        };

        // Preserve the command name even when PATH contains a symlink or a custom directory.
        // Only the executable is shared, never its parent directory.
        command
            .arg("--ro-bind")
            .arg(executable.canonicalize()?)
            .arg(Path::new("/usr/bin").join(name));
        found_biber = true;
    }

    if !found_biber {
        return Ok(());
    }

    // Distribution packages install Biber as a Perl script. Its interpreter and
    // shared modules are needed in addition to the libraries already mounted above.
    // Upstream's script uses /usr/bin/env to locate Perl.
    for runtime in [
        "/usr/bin/env",
        "/usr/bin/perl",
        "/usr/share/perl",
        "/usr/share/perl5",
    ] {
        let path = Path::new(runtime);

        if path.exists() {
            command.arg("--ro-bind").arg(path.canonicalize()?).arg(path);
        }
    }

    Ok(())
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod tests {
    use super::*;

    #[test]
    #[cfg(target_os = "linux")]
    fn bibliography_tools_keep_their_names_without_exposing_path_directories() {
        let tools = tempfile::tempdir().unwrap();
        let executable = tools.path().join("installed-biber");
        std::fs::copy("/bin/echo", &executable).unwrap();

        for name in ["tectonic-biber", "biber"] {
            std::os::unix::fs::symlink(&executable, tools.path().join(name)).unwrap();
        }

        let mut command = std::process::Command::new("bwrap");
        bind_bibliography_tools(&mut command, Some(tools.path().as_os_str())).unwrap();
        let arguments: Vec<_> = command.get_args().collect();
        let executable = executable.canonicalize().unwrap();

        for name in ["tectonic-biber", "biber"] {
            let destination = Path::new("/usr/bin").join(name);
            assert!(arguments.windows(3).any(|mount| {
                mount
                    == [
                        "--ro-bind".as_ref(),
                        executable.as_os_str(),
                        destination.as_os_str(),
                    ]
            }));
        }

        assert!(!arguments.contains(&tools.path().as_os_str()));
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn absent_or_nonexecutable_biber_does_not_add_mounts() {
        let tools = tempfile::tempdir().unwrap();
        std::fs::write(tools.path().join("biber"), "not executable").unwrap();
        std::fs::create_dir(tools.path().join("tectonic-biber")).unwrap();

        let mut command = std::process::Command::new("bwrap");
        bind_bibliography_tools(&mut command, Some(tools.path().as_os_str())).unwrap();

        assert_eq!(command.get_args().count(), 0);
    }

    #[test]
    #[cfg(target_os = "linux")]
    #[ignore = "requires Bubblewrap, Tectonic, compatible Biber, and cached biblatex packages"]
    fn offline_compilation_builds_a_biber_bibliography() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(
            folder.path().join("references.bib"),
            include_str!("../tests/fixtures/references.bib"),
        )
        .unwrap();

        let result = build(
            include_str!("../tests/fixtures/bibliography.tex"),
            folder.path(),
            &AtomicBool::new(false),
        )
        .unwrap();

        assert!(result.pdf_path.is_file());
        assert!(result.diagnostics.contains("Running external tool"));

        let pdf = lopdf::Document::load(&result.pdf_path).unwrap();
        let text = pdf.extract_text(&[1]).unwrap();
        assert!(text.contains("Sandbox Bibliography Regression"), "{text}");
    }

    #[test]
    #[ignore = "requires Tectonic and cached LaTeX packages"]
    fn cancellation_stops_a_nonterminating_tex_document() {
        use std::{
            sync::{Arc, atomic::Ordering},
            time::{Duration, Instant},
        };

        let folder = tempfile::tempdir().unwrap();
        let cancelled = Arc::new(AtomicBool::new(false));
        let worker_cancelled = Arc::clone(&cancelled);
        let started = Instant::now();

        let worker = std::thread::spawn(move || {
            compile(
                r"\documentclass{article}\begin{document}\loop\iftrue\repeat\end{document}",
                folder.path(),
                &worker_cancelled,
            )
        });

        std::thread::sleep(Duration::from_millis(200));
        cancelled.store(true, Ordering::Relaxed);

        let error = worker.join().unwrap().unwrap_err();
        assert!(error.to_string().contains("cancelled"));
        assert!(started.elapsed() < Duration::from_secs(3));
    }

    #[test]
    #[ignore = "requires Tectonic and cached LaTeX packages"]
    fn latex_cannot_overwrite_a_resume_asset() {
        let folder = tempfile::tempdir().unwrap();
        let asset = folder.path().join("protected.txt");
        std::fs::write(&asset, "original").unwrap();

        let source = format!(
            concat!(
                r"\documentclass{{article}}\begin{{document}}",
                r"\newwrite\target\immediate\openout\target={} ",
                r"\immediate\write\target{{changed}}\immediate\closeout\target",
                r" Test\end{{document}}",
            ),
            asset.display()
        );
        let _ = compile(&source, folder.path(), &AtomicBool::new(false));

        assert_eq!(std::fs::read_to_string(asset).unwrap(), "original");
    }

    #[test]
    #[ignore = "requires installed Tectonic and cached LaTeX packages"]
    fn offline_compilation_builds_a_pdf() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join("section.tex"), "Hello").unwrap();

        compile(
            r"\documentclass{article}\begin{document}\input{section.tex}\end{document}",
            folder.path(),
            &AtomicBool::new(false),
        )
        .unwrap();
    }

    fn command(program: &str, resume: &Path, build: &Path) -> std::process::Command {
        let executable = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
            .map(|directory| directory.join(program))
            .find(|path| path.is_file())
            .unwrap_or_else(|| panic!("Install {program} to run sandbox tests"));

        isolated_command(&executable, resume, resume, build).unwrap()
    }

    #[test]
    #[cfg_attr(
        target_os = "linux",
        ignore = "requires Bubblewrap and user namespaces"
    )]
    fn sandbox_blocks_outside_reads_symlink_escapes_and_source_writes() {
        let resume = tempfile::tempdir().unwrap();
        let build = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();

        let secret = outside.path().join("private.txt");
        std::fs::write(&secret, "synthetic-private-marker").unwrap();

        let link = resume.path().join("escape.txt");
        std::os::unix::fs::symlink(&secret, &link).unwrap();

        let local = resume.path().join("local.txt");
        std::fs::write(&local, "local asset").unwrap();

        for denied in [&secret, &link] {
            let result = command("cat", resume.path(), build.path())
                .arg(denied)
                .output()
                .unwrap();

            assert!(!result.status.success());
            assert!(!String::from_utf8_lossy(&result.stdout).contains("synthetic-private-marker"));
        }

        let result = command("cat", resume.path(), build.path())
            .arg(&local)
            .output()
            .unwrap();

        assert!(result.status.success());
        assert_eq!(result.stdout, b"local asset");

        let result = command("bash", resume.path(), build.path())
            .args(["-c", "printf changed > \"$1\"", "test"])
            .arg(&local)
            .output()
            .unwrap();

        assert!(!result.status.success());
        assert_eq!(std::fs::read_to_string(local).unwrap(), "local asset");

        let outside_output = outside.path().join("denied.txt");
        let result = command("bash", resume.path(), build.path())
            .args(["-c", "printf changed > \"$1\"", "test"])
            .arg(&outside_output)
            .output()
            .unwrap();

        assert!(!result.status.success());
        assert!(!outside_output.exists());

        let output = build.path().join("allowed.txt");

        let result = command("bash", resume.path(), build.path())
            .args(["-c", "printf allowed > \"$1\"", "test"])
            .arg(&output)
            .output()
            .unwrap();

        assert!(result.status.success(), "{:?}", result);
    }

    #[test]
    #[cfg_attr(
        target_os = "linux",
        ignore = "requires Bubblewrap and user namespaces"
    )]
    fn sandbox_blocks_network() {
        let resume = tempfile::tempdir().unwrap();
        let build = tempfile::tempdir().unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();

        let connect = ["-c", "exec 3<>/dev/tcp/127.0.0.1/$1", "test"];
        let port = listener.local_addr().unwrap().port().to_string();
        let available = std::process::Command::new("bash")
            .args(connect)
            .arg(&port)
            .output()
            .unwrap();
        assert!(available.status.success(), "{available:?}");
        assert!(listener.accept().is_ok());

        let result = command("bash", resume.path(), build.path())
            .args(connect)
            .arg(&port)
            .output()
            .unwrap();

        assert!(!result.status.success());
        assert!(listener.accept().is_err());

        #[cfg(target_os = "macos")]
        {
            let result = command("bash", resume.path(), build.path())
                .args(["-c", "exec /bin/cat /dev/null"])
                .output()
                .unwrap();

            assert!(!result.status.success());
        }
    }

    #[test]
    #[cfg_attr(
        target_os = "linux",
        ignore = "requires Bubblewrap and user namespaces"
    )]
    fn sandbox_does_not_inherit_environment() {
        const PROBE_VARIABLE: &str = "TEXO_SANDBOX_ENV_PROBE";

        // Use a separate process so setting the synthetic secret cannot race other tests.
        if std::env::var_os(PROBE_VARIABLE).is_none() {
            let result = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "sandbox::tests::sandbox_does_not_inherit_environment",
                    "--include-ignored",
                ])
                .env(PROBE_VARIABLE, "synthetic-private-marker")
                .output()
                .unwrap();

            assert!(result.status.success(), "{result:?}");
            return;
        }

        let resume = tempfile::tempdir().unwrap();
        let build = tempfile::tempdir().unwrap();
        let result = command("bash", resume.path(), build.path())
            .args(["-c", "printf '%s' \"${TEXO_SANDBOX_ENV_PROBE-unset}\""])
            .output()
            .unwrap();

        assert!(result.status.success(), "{result:?}");
        assert_eq!(result.stdout, b"unset");
    }

    #[test]
    #[cfg_attr(
        target_os = "linux",
        ignore = "requires Bubblewrap and user namespaces"
    )]
    fn sandbox_keeps_cache_read_only() {
        let resume = tempfile::tempdir().unwrap();
        let cache = tempfile::tempdir().unwrap();
        let build = tempfile::tempdir().unwrap();
        let cached = cache.path().join("resource.txt");
        std::fs::write(&cached, "cached resource").unwrap();
        let shell = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
            .map(|directory| directory.join("bash"))
            .find(|path| path.is_file())
            .expect("Install bash to run sandbox tests");

        let result = isolated_command(&shell, cache.path(), resume.path(), build.path())
            .unwrap()
            .args([
                "-c",
                "read -r line < \"$1\"; printf '%s' \"$line\"; printf changed > \"$1\"",
                "test",
            ])
            .arg(&cached)
            .output()
            .unwrap();

        assert_eq!(result.stdout, b"cached resource");
        assert!(!result.status.success());
        assert_eq!(std::fs::read_to_string(cached).unwrap(), "cached resource");
    }

    #[test]
    #[ignore = "requires installed Tectonic and cached LaTeX packages"]
    fn latex_cannot_read_an_outside_file_through_a_symlink() {
        let resume = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();

        let secret = outside.path().join("private.tex");
        std::fs::write(&secret, r"\typeout{SYNTHETIC_PRIVATE_MARKER}").unwrap();
        std::os::unix::fs::symlink(&secret, resume.path().join("escape.tex")).unwrap();

        let error = compile(
            r"\documentclass{article}\begin{document}\input{escape.tex}\end{document}",
            resume.path(),
            &AtomicBool::new(false),
        )
        .unwrap_err();

        assert!(!error.to_string().contains("SYNTHETIC_PRIVATE_MARKER"));
    }
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod project_compile_tests {
    use super::*;

    #[test]
    #[ignore = "requires Tectonic and cached LaTeX packages"]
    fn nested_entrypoint_can_include_project_assets_but_not_sibling_projects() -> Result<()> {
        let workspace = tempfile::tempdir()?;
        let root = workspace.path().join("resume");
        let nested = root.join("source");
        std::fs::create_dir_all(&nested)?;
        std::fs::write(
            root.join(PROJECT_MANIFEST_FILE),
            r#"entrypoint = "source/main.tex""#,
        )?;
        std::fs::write(root.join("section.tex"), "Local experience")?;
        std::fs::write(workspace.path().join("private.tex"), "Other project")?;

        let cancelled = AtomicBool::new(false);
        let good = r"\documentclass{article}\begin{document}\input{../section.tex}\end{document}";
        build(good, &nested, &cancelled)?;

        let bad = r"\documentclass{article}\begin{document}\input{../../private.tex}\end{document}";
        assert!(build(bad, &nested, &cancelled).is_err());
        Ok(())
    }
}

#[cfg(test)]
mod resource_tests {
    use super::*;

    #[test]
    fn resource_download_rejects_paths_options_and_project_documents() {
        for name in [
            "../fontenc.sty",
            "--help",
            "/tmp/font.sty",
            "resume.tex",
            "photo.png",
            "a..sty",
        ] {
            assert!(!is_bundle_resource(name), "accepted {name}");
            assert!(cache_resource(name, &AtomicBool::new(false)).is_err());
        }
        assert!(is_bundle_resource("fontenc.sty"));
        assert!(is_bundle_resource("lmsy9.pfb"));
    }

    #[test]
    #[ignore = "requires Tectonic and access to its resource bundle"]
    fn resource_fetch_works_without_compiling_a_document() -> Result<()> {
        cache_resource("fontenc.sty", &AtomicBool::new(false))
    }
}
