//! Install Breather's Codex command hooks only. No model invocation, trust
//! changes, project configuration, transcript access, or other provider setup.

use crate::hook_install::{
    command_targets_path, command_targets_path_in_any_segment, entry_name,
    load_or_create_auth_token_at, parse_strict_json, recover_interrupted_settings_write,
    replace_settings, shell_quote, write_managed_hook_script, AnchoredDir, AUTH_TOKEN_FILE_NAME,
};
use serde_json::{json, Value};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

#[cfg(unix)]
use std::os::unix::fs::MetadataExt;

const HOOK_SCRIPT: &str = include_str!("../../hook/codex.sh");
const LEGACY_V3_HOOK_SCRIPT: &str = include_str!("../../hook/codex.legacy-v3.sh");
const EVENTS: [&str; 4] = ["UserPromptSubmit", "Stop", "Interrupt", "SessionEnd"];

#[derive(Debug, PartialEq, Eq)]
pub enum InstallOutcome {
    Installed,
    AlreadyInstalled,
    CodexNotFound,
    Error(String),
}

#[derive(Debug, PartialEq, Eq)]
pub enum DisconnectOutcome {
    Disconnected,
    AlreadyDisconnected,
    CodexNotFound,
    Error(String),
}

fn configured_home(home: &Path, override_home: Option<&std::ffi::OsStr>) -> io::Result<PathBuf> {
    let path = override_home
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".codex"));
    if !path.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "CODEX_HOME must be an absolute directory path",
        ));
    }
    Ok(path)
}

pub fn ensure_hook_installed() -> InstallOutcome {
    let Some(home) = dirs::home_dir() else {
        return InstallOutcome::Error("home directory is unavailable".into());
    };
    let codex_home = match configured_home(&home, std::env::var_os("CODEX_HOME").as_deref()) {
        Ok(path) => path,
        Err(error) => return InstallOutcome::Error(error.to_string()),
    };
    ensure_hook_installed_at(&home, &codex_home)
}

fn ensure_hook_installed_at(home: &Path, codex_home: &Path) -> InstallOutcome {
    match inspect_directory(codex_home) {
        Ok(true) => {}
        Ok(false) => return InstallOutcome::CodexNotFound,
        Err(error) => return InstallOutcome::Error(error.to_string()),
    }
    let hook_path = home.join(".breather").join("codex.sh");
    let result = (|| {
        // Reject a user-owned custom script instead of silently replacing it.
        match fs::symlink_metadata(&hook_path) {
            Ok(metadata) => validate_owned_file(&metadata)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        let (_, token_created) =
            load_or_create_auth_token_at(&home.join(".breather").join(AUTH_TOKEN_FILE_NAME))?;
        write_managed_hook_script(&hook_path, HOOK_SCRIPT, &[LEGACY_V3_HOOK_SCRIPT])?;
        let changed = update_hooks(&codex_home.join("hooks.json"), &hook_path, true, || Ok(()))?;
        Ok::<bool, io::Error>(changed || token_created)
    })();
    match result {
        Ok(true) => InstallOutcome::Installed,
        Ok(false) => InstallOutcome::AlreadyInstalled,
        Err(error) => InstallOutcome::Error(format!("Codex hook setup: {error}")),
    }
}

/// Keep local history and the installation credential so reconnecting is safe.
/// Removing hooks does not alter Codex's trust decisions or other commands.
pub fn disconnect_codex() -> DisconnectOutcome {
    let Some(home) = dirs::home_dir() else {
        return DisconnectOutcome::Error("home directory is unavailable".into());
    };
    let codex_home = match configured_home(&home, std::env::var_os("CODEX_HOME").as_deref()) {
        Ok(path) => path,
        Err(error) => return DisconnectOutcome::Error(error.to_string()),
    };
    disconnect_codex_at(&home, &codex_home)
}

fn disconnect_codex_at(home: &Path, codex_home: &Path) -> DisconnectOutcome {
    match inspect_directory(codex_home) {
        Ok(true) => {}
        Ok(false) => return DisconnectOutcome::CodexNotFound,
        Err(error) => return DisconnectOutcome::Error(error.to_string()),
    }
    match update_hooks(
        &codex_home.join("hooks.json"),
        &home.join(".breather").join("codex.sh"),
        false,
        || Ok(()),
    ) {
        Ok(true) => DisconnectOutcome::Disconnected,
        Ok(false) => DisconnectOutcome::AlreadyDisconnected,
        Err(error) => DisconnectOutcome::Error(format!("Codex hooks: {error}")),
    }
}

fn inspect_directory(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {
            #[cfg(unix)]
            if metadata.uid() != unsafe { libc::geteuid() } || metadata.mode() & 0o022 != 0 {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Codex directory must be owned by you and not writable by other users",
                ));
            }
            Ok(true)
        }
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Codex directory must be a real directory, not a symbolic link",
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn validate_owned_file(metadata: &fs::Metadata) -> io::Result<()> {
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected a regular file",
        ));
    }
    #[cfg(unix)]
    if metadata.uid() != unsafe { libc::geteuid() } || metadata.mode() & 0o022 != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "file must be owned by you and not writable by other users",
        ));
    }
    Ok(())
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// An exact known command is ours; a wrapper, argument, or compound command
/// involving our executable belongs to the user and must not be rewritten.
fn is_owned_handler(handler: &Value, path: &str) -> io::Result<bool> {
    let object = handler
        .as_object()
        .ok_or_else(|| invalid("invalid Codex hook handler"))?;
    let kind = object
        .get("type")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| invalid("missing Codex hook type"))?;
    if kind != "command" {
        return Ok(false);
    }
    let command = object
        .get("command")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| invalid("missing Codex hook command"))?;
    if command == shell_quote(path) {
        if object
            .keys()
            .any(|key| !matches!(key.as_str(), "type" | "command" | "timeout"))
        {
            return Err(invalid(
                "custom Breather command options were preserved; repair manually",
            ));
        }
        return Ok(true);
    }
    if command_targets_path(command, path) || command_targets_path_in_any_segment(command, path) {
        return Err(invalid(
            "custom Breather hook command was preserved; repair manually",
        ));
    }
    Ok(false)
}

fn update_hooks<F>(
    settings_path: &Path,
    hook_path: &Path,
    install: bool,
    before_replace: F,
) -> io::Result<bool>
where
    F: FnOnce() -> io::Result<()>,
{
    let path = hook_path
        .to_str()
        .ok_or_else(|| invalid("hook path is not valid UTF-8"))?;
    let directory = AnchoredDir::open(
        settings_path
            .parent()
            .ok_or_else(|| invalid("missing hooks directory"))?,
    )?;
    let name = entry_name(settings_path)?;
    recover_interrupted_settings_write(&directory, name)?;
    let (existing, metadata) = match directory.read(name) {
        Ok((bytes, metadata)) => {
            validate_owned_file(&metadata)?;
            (Some(bytes), Some(metadata))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => (None, None),
        Err(error) => return Err(error),
    };
    let mut config = match existing.as_deref() {
        Some(bytes) => parse_strict_json(bytes).map_err(|_| {
            invalid("invalid or ambiguous Codex hooks JSON; original was preserved")
        })?,
        None if !install => return Ok(false),
        None => json!({}),
    };
    let root = config
        .as_object()
        .ok_or_else(|| invalid("Codex hooks JSON must be an object"))?;
    let canonical = json!({"type":"command", "command":shell_quote(path), "timeout":2});
    let mut counts = [0_usize; EVENTS.len()];
    let mut canonical_only = true;
    if let Some(hooks) = root.get("hooks") {
        for (event, groups) in hooks
            .as_object()
            .ok_or_else(|| invalid("Codex hooks must be an object"))?
        {
            for group in groups
                .as_array()
                .ok_or_else(|| invalid("Codex hook event must be an array"))?
            {
                let object = group
                    .as_object()
                    .ok_or_else(|| invalid("invalid Codex hook group"))?;
                let handlers = object
                    .get("hooks")
                    .and_then(Value::as_array)
                    .ok_or_else(|| invalid("Codex hook group needs a hooks array"))?;
                for handler in handlers {
                    if is_owned_handler(handler, path)? {
                        if object
                            .keys()
                            .any(|key| !matches!(key.as_str(), "hooks" | "matcher"))
                            || object
                                .get("matcher")
                                .is_some_and(|value| value.as_str() != Some(""))
                        {
                            return Err(invalid(
                                "custom Breather hook group was preserved; repair manually",
                            ));
                        }
                        if let Some(index) = EVENTS.iter().position(|name| name == event) {
                            counts[index] += 1;
                            canonical_only &=
                                handler == &canonical && handlers.len() == 1 && object.len() == 1;
                        } else {
                            canonical_only = false;
                        }
                    }
                }
            }
        }
    }
    if install && canonical_only && counts == [1; 4] {
        return Ok(false);
    }
    let root = config.as_object_mut().unwrap();
    let hooks = root
        .entry("hooks")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .unwrap();
    let mut removed = false;
    hooks.retain(|_, groups| {
        let groups = groups.as_array_mut().unwrap();
        let original_len = groups.len();
        groups.retain_mut(|group| {
            let handlers = group["hooks"].as_array_mut().unwrap();
            let previous = handlers.len();
            handlers.retain(|handler| !is_owned_handler(handler, path).unwrap());
            let changed = previous != handlers.len();
            removed |= changed;
            !changed || !handlers.is_empty()
        });
        original_len == groups.len() || !groups.is_empty()
    });
    if install {
        for event in EVENTS {
            hooks
                .entry(event)
                .or_insert_with(|| json!([]))
                .as_array_mut()
                .unwrap()
                .push(json!({"hooks":[canonical.clone()]}));
        }
    } else if !removed {
        return Ok(false);
    } else if hooks.is_empty() {
        root.remove("hooks");
    }
    let mut bytes = serde_json::to_vec_pretty(&config).map_err(io::Error::other)?;
    bytes.push(b'\n');
    replace_settings(
        &directory,
        name,
        existing.as_deref(),
        metadata.as_ref(),
        &bytes,
        before_replace,
    )?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{symlink, PermissionsExt};

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "breather-codex-install-{}-{}",
                std::process::id(),
                rand::random::<u64>()
            ));
            fs::create_dir(&path).unwrap();
            fs::create_dir(path.join(".codex")).unwrap();
            Self(path)
        }
        fn codex(&self) -> PathBuf {
            self.0.join(".codex")
        }
        fn config(&self) -> PathBuf {
            self.codex().join("hooks.json")
        }
        fn hook(&self) -> PathBuf {
            self.0.join(".breather/codex.sh")
        }
        fn install(&self) -> InstallOutcome {
            ensure_hook_installed_at(&self.0, &self.codex())
        }
        fn disconnect(&self) -> DisconnectOutcome {
            disconnect_codex_at(&self.0, &self.codex())
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn installs_four_hooks_without_granting_trust_and_is_idempotent() {
        let fixture = Fixture::new();
        assert_eq!(fixture.install(), InstallOutcome::Installed);
        let first = fs::read(fixture.config()).unwrap();
        let config: Value = serde_json::from_slice(&first).unwrap();
        assert_eq!(config.as_object().unwrap().len(), 1);
        assert_eq!(config["hooks"].as_object().unwrap().len(), 4);
        for event in EVENTS {
            assert_eq!(
                config["hooks"][event],
                json!([{"hooks":[{"type":"command","command":shell_quote(fixture.hook().to_str().unwrap()),"timeout":2}]}])
            );
        }
        assert_eq!(fs::read_to_string(fixture.hook()).unwrap(), HOOK_SCRIPT);
        assert_eq!(
            fs::metadata(fixture.hook()).unwrap().permissions().mode() & 0o777,
            0o755
        );
        assert_eq!(fixture.install(), InstallOutcome::AlreadyInstalled);
        assert_eq!(fs::read(fixture.config()).unwrap(), first);
        assert_eq!(
            fs::read_dir(fixture.0.join(".breather")).unwrap().count(),
            2
        );
        assert!(!fixture.codex().join("config.toml").exists());
    }

    #[test]
    fn upgrades_exact_legacy_script_without_changing_settings_or_credentials() {
        let fixture = Fixture::new();
        assert_eq!(fixture.install(), InstallOutcome::Installed);
        let hooks = fs::read(fixture.config()).unwrap();
        let token_path = fixture.0.join(".breather/auth-token");
        let token = fs::read(&token_path).unwrap();
        let user_config = fixture.codex().join("config.toml");
        let user_config_bytes = b"# User-owned configuration must remain unchanged.\n";
        fs::write(&user_config, user_config_bytes).unwrap();
        fs::write(fixture.hook(), LEGACY_V3_HOOK_SCRIPT).unwrap();

        // Registration was already correct; only the recognized script changes.
        assert_eq!(fixture.install(), InstallOutcome::AlreadyInstalled);
        assert_eq!(fs::read_to_string(fixture.hook()).unwrap(), HOOK_SCRIPT);
        assert_eq!(
            fs::metadata(fixture.hook()).unwrap().permissions().mode() & 0o777,
            0o755
        );
        assert!(fs::read_dir(fixture.0.join(".breather"))
            .unwrap()
            .filter_map(Result::ok)
            .any(|entry| entry
                .file_name()
                .to_string_lossy()
                .starts_with("codex.sh.bak.")
                && fs::read(entry.path()).unwrap() == LEGACY_V3_HOOK_SCRIPT.as_bytes()));
        assert_eq!(fs::read(fixture.config()).unwrap(), hooks);
        assert_eq!(fs::read(&token_path).unwrap(), token);
        assert_eq!(fs::read(&user_config).unwrap(), user_config_bytes);
        assert_eq!(fixture.install(), InstallOutcome::AlreadyInstalled);
        assert_eq!(fs::read(fixture.config()).unwrap(), hooks);
    }

    #[test]
    fn preserves_customized_legacy_script_without_changing_registration() {
        let fixture = Fixture::new();
        assert_eq!(fixture.install(), InstallOutcome::Installed);
        let hooks = fs::read(fixture.config()).unwrap();
        let token_path = fixture.0.join(".breather/auth-token");
        let token = fs::read(&token_path).unwrap();
        let customized = format!("{LEGACY_V3_HOOK_SCRIPT}\n");
        fs::write(fixture.hook(), &customized).unwrap();

        assert!(matches!(fixture.install(), InstallOutcome::Error(_)));
        assert_eq!(fs::read_to_string(fixture.hook()).unwrap(), customized);
        assert_eq!(fs::read(fixture.config()).unwrap(), hooks);
        assert_eq!(fs::read(&token_path).unwrap(), token);
        assert!(!fixture.codex().join("config.toml").exists());
    }

    #[test]
    fn never_touches_other_provider_or_project_settings() {
        let fixture = Fixture::new();
        let other = fixture.0.join(".claude");
        fs::create_dir(&other).unwrap();
        let sentinel = other.join("settings.json");
        fs::write(&sentinel, b"private-unchanged-sentinel").unwrap();
        assert_eq!(fixture.install(), InstallOutcome::Installed);
        assert_eq!(fixture.disconnect(), DisconnectOutcome::Disconnected);
        assert_eq!(fs::read(sentinel).unwrap(), b"private-unchanged-sentinel");
        assert!(!fixture.0.join(".breather/hook.sh").exists());
    }

    #[test]
    fn missing_codex_directory_does_not_create_provider_or_breather_files() {
        let fixture = Fixture::new();
        let missing = fixture.0.join("not-installed");
        assert_eq!(
            ensure_hook_installed_at(&fixture.0, &missing),
            InstallOutcome::CodexNotFound
        );
        assert_eq!(
            disconnect_codex_at(&fixture.0, &missing),
            DisconnectOutcome::CodexNotFound
        );
        assert!(!fixture.0.join(".breather").exists());
    }

    #[test]
    fn custom_codex_home_is_explicit_and_default_is_untouched() {
        let fixture = Fixture::new();
        let custom = fixture.0.join("custom codex 'home");
        fs::create_dir(&custom).unwrap();
        let resolved = configured_home(&fixture.0, Some(custom.as_os_str())).unwrap();
        assert_eq!(
            ensure_hook_installed_at(&fixture.0, &resolved),
            InstallOutcome::Installed
        );
        assert!(custom.join("hooks.json").exists());
        assert!(!fixture.config().exists());
        assert!(configured_home(&fixture.0, Some(std::ffi::OsStr::new("relative"))).is_err());
        assert!(configured_home(&fixture.0, Some(std::ffi::OsStr::new(""))).is_err());
    }

    #[test]
    fn preserves_unrelated_hooks_and_original_backup_then_disconnects_only_ours() {
        let fixture = Fixture::new();
        let original = json!({"futureSetting":{"keep":true},"hooks":{"Stop":[{"matcher":"","hooks":[{"type":"command","command":"echo keep-me","timeout":5}]}],"FutureEvent":[{"hooks":[{"type":"future","private":"keep"}]}]}});
        let bytes = serde_json::to_vec(&original).unwrap();
        fs::write(fixture.config(), &bytes).unwrap();
        assert_eq!(fixture.install(), InstallOutcome::Installed);
        assert!(fs::read_dir(fixture.codex())
            .unwrap()
            .filter_map(Result::ok)
            .any(|entry| entry
                .file_name()
                .to_string_lossy()
                .starts_with("hooks.json.bak.")
                && fs::read(entry.path()).unwrap() == bytes));
        let token = fs::read(fixture.0.join(".breather/auth-token")).unwrap();
        assert_eq!(fixture.disconnect(), DisconnectOutcome::Disconnected);
        assert_eq!(
            serde_json::from_slice::<Value>(&fs::read(fixture.config()).unwrap()).unwrap(),
            original
        );
        assert_eq!(fixture.disconnect(), DisconnectOutcome::AlreadyDisconnected);
        assert_eq!(
            fs::read(fixture.0.join(".breather/auth-token")).unwrap(),
            token
        );
        assert!(fixture.hook().exists());
    }

    #[test]
    fn malformed_or_duplicate_json_and_custom_commands_are_not_overwritten() {
        let fixture = Fixture::new();
        let command = shell_quote(fixture.hook().to_str().unwrap());
        let examples = vec![
            "not JSON".to_owned(), "[]".to_owned(), "{\"hooks\":{},\"hooks\":{}}".to_owned(),
            "{\"hooks\":{\"Stop\":null}}".to_owned(),
            json!({"hooks":{"Stop":[{"hooks":[{"type":"command","command":format!("echo x && {command}")}]}]}}).to_string(),
            json!({"hooks":{"Stop":[{"hooks":[{"type":"command","command":format!("{command} --custom")}]}]}}).to_string(),
            json!({"hooks":{"Stop":[{"matcher":"custom","hooks":[{"type":"command","command":command}]}]}}).to_string(),
            json!({"hooks":{"Stop":[{"hooks":[{"type":"command","command":command,"async":true}]}]}}).to_string(),
        ];
        for original in examples {
            fs::write(fixture.config(), original.as_bytes()).unwrap();
            assert!(matches!(fixture.install(), InstallOutcome::Error(_)));
            assert_eq!(fs::read(fixture.config()).unwrap(), original.as_bytes());
            assert!(matches!(fixture.disconnect(), DisconnectOutcome::Error(_)));
            assert_eq!(fs::read(fixture.config()).unwrap(), original.as_bytes());
        }
    }

    #[test]
    fn known_duplicate_handlers_are_collapsed_without_touching_unrelated_commands() {
        let fixture = Fixture::new();
        assert_eq!(fixture.install(), InstallOutcome::Installed);
        let mut config: Value =
            serde_json::from_slice(&fs::read(fixture.config()).unwrap()).unwrap();
        let duplicate = config["hooks"]["Stop"][0].clone();
        config["hooks"]["Stop"]
            .as_array_mut()
            .unwrap()
            .push(duplicate);
        fs::write(fixture.config(), serde_json::to_vec(&config).unwrap()).unwrap();
        assert_eq!(fixture.install(), InstallOutcome::Installed);
        assert_eq!(fixture.install(), InstallOutcome::AlreadyInstalled);
    }

    #[test]
    fn symlinked_settings_directory_file_script_and_unknown_script_fail_safe() {
        for target in ["directory", "settings", "script", "custom-script"] {
            let fixture = Fixture::new();
            let outside = fixture.0.join("outside");
            fs::create_dir(&outside).unwrap();
            let sentinel = outside.join("sentinel");
            fs::write(&sentinel, b"unchanged").unwrap();
            match target {
                "directory" => {
                    fs::remove_dir(fixture.codex()).unwrap();
                    symlink(&outside, fixture.codex()).unwrap();
                }
                "settings" => symlink(&sentinel, fixture.config()).unwrap(),
                _ => {
                    fs::create_dir(fixture.0.join(".breather")).unwrap();
                    if target == "script" {
                        symlink(&sentinel, fixture.hook()).unwrap();
                    } else {
                        fs::write(fixture.hook(), b"my custom hook").unwrap();
                    }
                }
            }
            assert!(
                matches!(fixture.install(), InstallOutcome::Error(_)),
                "{target}"
            );
            assert_eq!(fs::read(sentinel).unwrap(), b"unchanged");
            if target == "custom-script" {
                assert_eq!(fs::read(fixture.hook()).unwrap(), b"my custom hook");
            }
        }
    }

    #[test]
    fn concurrent_settings_edit_is_preserved() {
        let fixture = Fixture::new();
        fs::write(fixture.config(), b"{}").unwrap();
        let result = update_hooks(&fixture.config(), &fixture.hook(), true, || {
            fs::write(fixture.config(), b"{\"newer\":true}")
        });
        assert!(result.is_err());
        assert_eq!(fs::read(fixture.config()).unwrap(), b"{\"newer\":true}");
    }

    #[test]
    fn unsafe_permissions_fail_safe_and_disconnect_missing_file_is_noop() {
        let fixture = Fixture::new();
        assert_eq!(fixture.disconnect(), DisconnectOutcome::AlreadyDisconnected);
        assert!(!fixture.config().exists());
        fs::set_permissions(fixture.codex(), fs::Permissions::from_mode(0o777)).unwrap();
        assert!(matches!(fixture.install(), InstallOutcome::Error(_)));
        fs::set_permissions(fixture.codex(), fs::Permissions::from_mode(0o700)).unwrap();
        fs::write(fixture.config(), b"{}").unwrap();
        fs::set_permissions(fixture.config(), fs::Permissions::from_mode(0o666)).unwrap();
        assert!(matches!(fixture.install(), InstallOutcome::Error(_)));
        assert_eq!(fs::read(fixture.config()).unwrap(), b"{}");
    }
}
