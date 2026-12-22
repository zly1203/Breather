//! A user-initiated way out of Codex's empty Hooks settings screen.
//! Open a chosen local project with the installed app's official CLI command.
//! This does not send a prompt, grant hook trust, or change provider settings.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use tauri::AppHandle;
use tauri_plugin_dialog::{DialogExt, FilePath};

const CHOOSE_LOCAL_PROJECT: &str = "Choose an existing local project folder.";
const CODEX_NOT_FOUND: &str =
    "The Codex desktop app was not found. Open your project in Codex, then return here.";
const OPEN_FAILED: &str =
    "The project could not be opened in Codex. Open it from Codex, then return here.";
const OPEN_TIMED_OUT: &str =
    "Codex took too long to respond. Check whether your project opened before trying again.";
const OPEN_TIMEOUT: Duration = Duration::from_secs(8);
const IDENTITY_TIMEOUT: Duration = Duration::from_millis(500);
const POLL_INTERVAL: Duration = Duration::from_millis(25);
// Newer desktop builds embed CodexCLI.app. Older ones ship a single binary.
const EMBEDDED_CLI: &str = "codex-cli/CodexCLI.app/Contents/MacOS/codex";

#[tauri::command]
pub async fn open_codex_project(app_handle: AppHandle) -> Result<bool, String> {
    // Native folder selection and process waiting must not block the WebView.
    tokio::task::spawn_blocking(move || {
        let selected = app_handle
            .dialog()
            .file()
            .set_title("Choose your Codex project")
            .blocking_pick_folder();
        open_selected_project(
            selected,
            &app_candidates(dirs::home_dir().as_deref()),
            |cli, project| wait_for_launcher(project_command(cli, project), OPEN_TIMEOUT),
        )
    })
    .await
    .map_err(|_| OPEN_FAILED.to_owned())?
}

fn app_candidates(home: Option<&Path>) -> Vec<PathBuf> {
    let mut candidates = vec![
        PathBuf::from("/Applications/ChatGPT.app"),
        PathBuf::from("/Applications/Codex.app"),
    ];
    if let Some(home) = home {
        candidates.push(home.join("Applications/ChatGPT.app"));
        candidates.push(home.join("Applications/Codex.app"));
    }
    candidates
}

fn local_project(selected: Option<FilePath>) -> Result<Option<PathBuf>, String> {
    let Some(selected) = selected else {
        return Ok(None);
    };
    let path = match selected {
        FilePath::Path(path) => path,
        // Native macOS folder selection returns a filesystem path. Do not turn
        // remote URLs or other schemes into a launcher argument.
        FilePath::Url(_) => return Err(CHOOSE_LOCAL_PROJECT.to_owned()),
    };
    if !path.is_absolute() {
        return Err(CHOOSE_LOCAL_PROJECT.to_owned());
    }
    let path = fs::canonicalize(path).map_err(|_| CHOOSE_LOCAL_PROJECT.to_owned())?;
    if !path.is_dir() {
        return Err(CHOOSE_LOCAL_PROJECT.to_owned());
    }
    Ok(Some(path))
}

fn bundled_cli(candidates: &[PathBuf]) -> Option<PathBuf> {
    candidates.iter().find_map(|bundle| {
        let metadata = fs::symlink_metadata(bundle).ok()?;
        if !metadata.is_dir() || metadata.file_type().is_symlink() {
            return None;
        }
        // Require an installed app bundle, not just an arbitrary executable
        // named codex. Never search PATH or invoke a download/install fallback.
        let bundle = fs::canonicalize(bundle).ok()?;
        if !is_codex_app(&bundle) {
            return None;
        }
        let resources = fs::canonicalize(bundle.join("Contents/Resources")).ok()?;
        if !resources.starts_with(&bundle) {
            return None;
        }
        [EMBEDDED_CLI, "codex"].into_iter().find_map(|relative| {
            let cli = fs::canonicalize(resources.join(relative)).ok()?;
            if !cli.starts_with(&resources) {
                return None;
            }
            let metadata = fs::metadata(&cli).ok()?;
            if !metadata.is_file() {
                return None;
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if metadata.permissions().mode() & 0o111 == 0 {
                    return None;
                }
            }
            Some(cli)
        })
    })
}

fn is_codex_app(bundle: &Path) -> bool {
    let Ok(plist) = fs::canonicalize(bundle.join("Contents/Info.plist")) else {
        return false;
    };
    if !plist.starts_with(bundle) {
        return false;
    }
    let Ok(metadata) = fs::metadata(&plist) else {
        return false;
    };
    if !metadata.is_file() || metadata.len() > 1024 * 1024 {
        return false;
    }
    // Match the installed desktop identity the official launcher discovers.
    // A similarly named bundle must not send `codex app` into its installer.
    let Ok(mut child) = Command::new("/usr/bin/plutil")
        .args([
            "-extract",
            "CFBundleIdentifier",
            "raw",
            "-expect",
            "string",
            "-n",
            "-o",
            "-",
        ])
        .arg(plist)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    let output = child.stdout.take();
    if wait_for_child(child, IDENTITY_TIMEOUT).is_err() {
        return false;
    }
    let Some(output) = output else {
        return false;
    };
    let mut identifier = Vec::new();
    output.take(128).read_to_end(&mut identifier).is_ok() && identifier == b"com.openai.codex"
}

fn open_selected_project<F>(
    selected: Option<FilePath>,
    candidates: &[PathBuf],
    launch: F,
) -> Result<bool, String>
where
    F: FnOnce(&Path, &Path) -> Result<(), String>,
{
    let Some(project) = local_project(selected)? else {
        return Ok(false);
    };
    let cli = bundled_cli(candidates).ok_or_else(|| CODEX_NOT_FOUND.to_owned())?;
    launch(&cli, &project)?;
    Ok(true)
}

fn project_command(cli: &Path, project: &Path) -> Command {
    let mut command = Command::new(cli);
    command
        .arg("app")
        .arg(project)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command
}

fn stop_launcher(child: &mut Child) {
    // Only our short-lived launcher child is terminated. Never kill the
    // desktop app, its process group, or any running coding task.
    let _ = child.kill();
    let _ = child.wait();
}

fn wait_for_launcher(mut command: Command, timeout: Duration) -> Result<(), String> {
    let child = command.spawn().map_err(|_| OPEN_FAILED.to_owned())?;
    wait_for_child(child, timeout)
}

fn wait_for_child(mut child: Child, timeout: Duration) -> Result<(), String> {
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                return if status.success() {
                    Ok(())
                } else {
                    Err(OPEN_FAILED.to_owned())
                };
            }
            Ok(None) => {}
            Err(_) => {
                stop_launcher(&mut child);
                return Err(OPEN_FAILED.to_owned());
            }
        }
        if started.elapsed() >= timeout {
            stop_launcher(&mut child);
            return Err(OPEN_TIMED_OUT.to_owned());
        }
        std::thread::sleep(POLL_INTERVAL.min(timeout.saturating_sub(started.elapsed())));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{symlink, PermissionsExt};

    const CODEX_PLIST: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict><key>CFBundleIdentifier</key><string>com.openai.codex</string></dict></plist>"#;

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "breather-codex-connection-{}-{}",
                std::process::id(),
                rand::random::<u64>()
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn bundle(&self) -> PathBuf {
            self.0.join("Fake App.app")
        }

        fn install_fake_app(&self, script: &str) -> PathBuf {
            let bundle = self.bundle();
            let resources = bundle.join("Contents/Resources");
            fs::create_dir_all(&resources).unwrap();
            fs::write(bundle.join("Contents/Info.plist"), CODEX_PLIST).unwrap();
            let cli = resources.join("codex");
            fs::write(&cli, script).unwrap();
            fs::set_permissions(&cli, fs::Permissions::from_mode(0o755)).unwrap();
            cli
        }

        fn project(&self) -> PathBuf {
            let path = self.0.join("project with spaces 'quotes' ; $literal");
            fs::create_dir(&path).unwrap();
            path
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn cancel_does_not_look_for_or_run_a_launcher() {
        assert_eq!(
            open_selected_project(None, &[], |_, _| panic!("must not launch")),
            Ok(false)
        );
    }

    #[test]
    fn candidates_are_only_fixed_installed_app_locations() {
        let home = Path::new("/Users/example");
        assert_eq!(
            app_candidates(Some(home)),
            vec![
                PathBuf::from("/Applications/ChatGPT.app"),
                PathBuf::from("/Applications/Codex.app"),
                home.join("Applications/ChatGPT.app"),
                home.join("Applications/Codex.app"),
            ]
        );
        assert_eq!(app_candidates(None).len(), 2);
    }

    #[test]
    fn missing_app_returns_a_helpful_error_without_launching_or_downloading() {
        let fixture = Fixture::new();
        assert_eq!(
            open_selected_project(
                Some(FilePath::Path(fixture.project())),
                &[fixture.bundle()],
                |_, _| panic!("must not launch"),
            ),
            Err(CODEX_NOT_FOUND.to_owned())
        );
    }

    #[test]
    fn invalid_or_nonlocal_project_paths_are_rejected_before_launch() {
        let fixture = Fixture::new();
        let file = fixture.0.join("not-a-directory");
        fs::write(&file, b"fixture").unwrap();
        for path in [
            FilePath::Path(PathBuf::from("relative-project")),
            FilePath::Path(fixture.0.join("does-not-exist")),
            FilePath::Path(file),
            FilePath::Url("https://example.invalid/project".parse().unwrap()),
        ] {
            assert_eq!(
                open_selected_project(Some(path), &[], |_, _| panic!("must not launch")),
                Err(CHOOSE_LOCAL_PROJECT.to_owned())
            );
        }
    }

    #[test]
    fn a_real_directory_with_spaces_and_quotes_is_one_literal_argument() {
        let fixture = Fixture::new();
        let cli = fixture.install_fake_app("#!/bin/sh\nexit 0\n");
        let project = fixture.project();
        let expected_cli = fs::canonicalize(cli).unwrap();
        let expected_project = fs::canonicalize(&project).unwrap();
        assert_eq!(
            open_selected_project(
                Some(FilePath::Path(project)),
                &[fixture.bundle()],
                |cli, project| {
                    assert_eq!(cli, expected_cli);
                    assert_eq!(project, expected_project);
                    let command = project_command(cli, project);
                    assert_eq!(command.get_program(), expected_cli.as_os_str());
                    assert_eq!(
                        command.get_args().collect::<Vec<_>>(),
                        vec![std::ffi::OsStr::new("app"), expected_project.as_os_str()]
                    );
                    Ok(())
                }
            ),
            Ok(true)
        );
    }

    #[test]
    fn bundle_and_executable_must_exist_without_escaping_the_app() {
        let fixture = Fixture::new();
        let cli = fixture.install_fake_app("#!/bin/sh\nexit 0\n");
        assert!(bundled_cli(&[fixture.bundle()]).is_some());
        fs::set_permissions(&cli, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(bundled_cli(&[fixture.bundle()]).is_none());
        fs::remove_file(&cli).unwrap();
        let outside = fixture.0.join("outside-cli");
        fs::write(&outside, b"#!/bin/sh\nexit 0\n").unwrap();
        fs::set_permissions(&outside, fs::Permissions::from_mode(0o755)).unwrap();
        symlink(outside, &cli).unwrap();
        assert!(bundled_cli(&[fixture.bundle()]).is_none());
        let linked_app = fixture.0.join("Linked.app");
        symlink(fixture.bundle(), &linked_app).unwrap();
        assert!(bundled_cli(&[linked_app]).is_none());
    }

    #[test]
    fn embedded_desktop_cli_is_preferred_and_works_without_a_flat_binary() {
        let fixture = Fixture::new();
        let flat = fixture.install_fake_app("#!/bin/sh\nexit 0\n");
        let nested = fixture
            .bundle()
            .join("Contents/Resources/codex-cli/CodexCLI.app/Contents/MacOS/codex");
        fs::create_dir_all(nested.parent().unwrap()).unwrap();
        fs::copy(&flat, &nested).unwrap();
        let expected = fs::canonicalize(nested).unwrap();
        assert_eq!(bundled_cli(&[fixture.bundle()]), Some(expected.clone()));
        fs::remove_file(flat).unwrap();
        assert_eq!(bundled_cli(&[fixture.bundle()]), Some(expected));
    }

    #[test]
    fn embedded_cli_cannot_escape_the_desktop_bundle() {
        let fixture = Fixture::new();
        let flat = fixture.install_fake_app("#!/bin/sh\nexit 0\n");
        let nested = fixture
            .bundle()
            .join("Contents/Resources")
            .join(EMBEDDED_CLI);
        fs::create_dir_all(nested.parent().unwrap()).unwrap();
        let outside = fixture.0.join("external-cli");
        fs::rename(flat, &outside).unwrap();
        symlink(outside, nested).unwrap();
        assert!(bundled_cli(&[fixture.bundle()]).is_none());
    }

    #[test]
    fn a_standalone_cli_is_not_treated_as_an_installed_app() {
        let fixture = Fixture::new();
        fixture.install_fake_app("#!/bin/sh\nexit 0\n");
        fs::remove_file(fixture.bundle().join("Contents/Info.plist")).unwrap();
        assert!(bundled_cli(&[fixture.bundle()]).is_none());
    }

    #[test]
    fn malformed_or_wrong_bundle_identity_never_launches_the_cli() {
        let fixture = Fixture::new();
        fixture.install_fake_app("#!/bin/sh\nexit 0\n");
        let project = fixture.project();
        for plist in [
            "not a property list".to_owned(),
            CODEX_PLIST.replace("com.openai.codex", "com.openai.chat"),
            CODEX_PLIST.replace("com.openai.codex", "com.openai.codex "),
            CODEX_PLIST.replace("CFBundleIdentifier", "OtherIdentifier"),
        ] {
            fs::write(fixture.bundle().join("Contents/Info.plist"), plist).unwrap();
            assert_eq!(
                open_selected_project(
                    Some(FilePath::Path(project.clone())),
                    &[fixture.bundle()],
                    |_, _| panic!("must not launch an installer"),
                ),
                Err(CODEX_NOT_FOUND.to_owned())
            );
        }
    }

    #[test]
    fn a_wrong_identity_does_not_hide_a_later_valid_installed_app() {
        let wrong = Fixture::new();
        wrong.install_fake_app("#!/bin/sh\nexit 0\n");
        fs::write(
            wrong.bundle().join("Contents/Info.plist"),
            CODEX_PLIST.replace("com.openai.codex", "other.application"),
        )
        .unwrap();
        let valid = Fixture::new();
        let cli = valid.install_fake_app("#!/bin/sh\nexit 0\n");
        assert_eq!(
            bundled_cli(&[wrong.bundle(), valid.bundle()]),
            Some(fs::canonicalize(cli).unwrap())
        );
    }

    #[test]
    fn isolated_launcher_success_failure_and_spawn_error_are_bounded() {
        let fixture = Fixture::new();
        let cli = fixture.install_fake_app(
            "#!/bin/sh\nprintf 'private stdout'\nprintf 'private stderr' >&2\nexit 0\n",
        );
        let project = fixture.project();
        assert_eq!(
            wait_for_launcher(project_command(&cli, &project), OPEN_TIMEOUT),
            Ok(())
        );
        fs::write(&cli, "#!/bin/sh\nexit 7\n").unwrap();
        assert_eq!(
            wait_for_launcher(project_command(&cli, &project), OPEN_TIMEOUT),
            Err(OPEN_FAILED.to_owned())
        );
        fs::remove_file(&cli).unwrap();
        assert_eq!(
            wait_for_launcher(project_command(&cli, &project), OPEN_TIMEOUT),
            Err(OPEN_FAILED.to_owned())
        );
    }

    #[test]
    fn timeout_kills_and_reaps_only_the_isolated_launcher_child() {
        let fixture = Fixture::new();
        let cli = fixture.install_fake_app("#!/bin/sh\nexec /bin/sleep 30\n");
        let project = fixture.project();
        let child = project_command(&cli, &project).spawn().unwrap();
        let pid = child.id() as libc::pid_t;
        let started = Instant::now();
        assert_eq!(
            wait_for_child(child, Duration::from_millis(100)),
            Err(OPEN_TIMED_OUT.to_owned())
        );
        assert!(started.elapsed() < Duration::from_secs(2));
        assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
        assert_eq!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::ESRCH)
        );
    }

    #[test]
    fn user_errors_do_not_include_paths_or_raw_process_output() {
        for message in [
            CHOOSE_LOCAL_PROJECT,
            CODEX_NOT_FOUND,
            OPEN_FAILED,
            OPEN_TIMED_OUT,
        ] {
            assert!(!message.contains('/'));
            assert!(!message.contains("private stdout"));
            assert!(!message.contains("private stderr"));
        }
        assert!(OPEN_TIMEOUT < Duration::from_secs(10));
    }
}
