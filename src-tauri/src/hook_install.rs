//! Installs (or keeps up to date) the Claude Code hook so Breather
//! receives prompt-submit and response-complete events. Called on every app
//! startup. Idempotent.
//!
//! Flow:
//!   1. If ~/.claude/ doesn't exist, Claude Code isn't installed. Skip.
//!   2. Safely install the current hook.sh into ~/.breather/hook.sh.
//!   3. Ensure ~/.claude/settings.json has one hook for UserPromptSubmit and
//!      one for Stop.
//!      Back up the file before modifying.

use rand::RngCore;
use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs;
use std::io::{self, Write};
use std::path::Path;
#[cfg(test)]
use std::path::PathBuf;

#[cfg(unix)]
use std::ffi::{CStr, CString, OsStr};
#[cfg(unix)]
use std::os::fd::{AsRawFd, FromRawFd};
#[cfg(unix)]
use std::os::unix::ffi::{OsStrExt, OsStringExt};
#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};

/// The hook script content, embedded at compile time.
const HOOK_SCRIPT: &str = include_str!("../../hook/hook.sh");
const LEGACY_HOOK_SCRIPT: &str = include_str!("../../hook/hook.legacy.sh");
const LEGACY_P0_HOOK_SCRIPT: &str = include_str!("../../hook/hook.legacy-p0.sh");
const LEGACY_PRE_AUTH_HOOK_SCRIPT: &str = include_str!("../../hook/hook.legacy-pre-auth.sh");
const LEGACY_AUTH_V1_HOOK_SCRIPT: &str = include_str!("../../hook/hook.legacy-auth-v1.sh");
const LEGACY_AUTH_V2_HOOK_SCRIPT: &str = include_str!("../../hook/hook.legacy-auth-v2.sh");
const CANONICAL_EVENTS: [&str; 2] = ["UserPromptSubmit", "Stop"];
pub(crate) const AUTH_TOKEN_FILE_NAME: &str = "auth-token";
const AUTH_TOKEN_BYTES: usize = 32;
const AUTH_TOKEN_HEX_LEN: usize = AUTH_TOKEN_BYTES * 2;

/// Process-local representation deliberately has no Debug or Display impl so
/// routine diagnostics cannot accidentally print the credential.
#[derive(Clone)]
pub(crate) struct AuthToken([u8; AUTH_TOKEN_BYTES]);

impl AuthToken {
    pub(crate) fn verify_hmac_sha256(&self, message: &[u8], encoded_signature: &str) -> bool {
        let Some(candidate) = decode_auth_token(encoded_signature.as_bytes()) else {
            return false;
        };
        let expected = self.hmac_sha256(message);
        let mut difference = 0_u8;
        for (expected, provided) in expected.iter().zip(candidate) {
            difference |= *expected ^ provided;
        }
        difference == 0
    }

    fn hmac_sha256(&self, message: &[u8]) -> [u8; 32] {
        const SHA256_BLOCK_BYTES: usize = 64;
        let mut inner_pad = [0x36_u8; SHA256_BLOCK_BYTES];
        let mut outer_pad = [0x5c_u8; SHA256_BLOCK_BYTES];
        for (index, byte) in self.0.iter().copied().enumerate() {
            inner_pad[index] ^= byte;
            outer_pad[index] ^= byte;
        }

        let mut inner = Sha256::new();
        inner.update(inner_pad);
        inner.update(message);
        let inner_digest = inner.finalize();

        let mut outer = Sha256::new();
        outer.update(outer_pad);
        outer.update(inner_digest);
        outer.finalize().into()
    }

    #[cfg(test)]
    pub(crate) fn sign_hmac_hex_for_test(&self, message: &[u8]) -> String {
        self.hmac_sha256(message)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    #[cfg(test)]
    pub(crate) fn matches_encoded(&self, encoded: &str) -> bool {
        let Some(candidate) = decode_auth_token(encoded.as_bytes()) else {
            return false;
        };
        let mut difference = 0_u8;
        for (expected, provided) in self.0.iter().zip(candidate) {
            difference |= *expected ^ provided;
        }
        difference == 0
    }
}

fn decode_auth_token(encoded: &[u8]) -> Option<[u8; AUTH_TOKEN_BYTES]> {
    if encoded.len() != AUTH_TOKEN_HEX_LEN {
        return None;
    }
    let mut decoded = [0_u8; AUTH_TOKEN_BYTES];
    for (index, output) in decoded.iter_mut().enumerate() {
        let high = decode_hex_nibble(encoded[index * 2])?;
        let low = decode_hex_nibble(encoded[index * 2 + 1])?;
        *output = (high << 4) | low;
    }
    Some(decoded)
}

fn decode_hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        _ => None,
    }
}

struct StrictJson(Value);

impl<'de> Deserialize<'de> for StrictJson {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        deserializer.deserialize_any(StrictJsonVisitor)
    }
}

struct StrictJsonVisitor;

impl<'de> Visitor<'de> for StrictJsonVisitor {
    type Value = StrictJson;

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("a JSON value without duplicate object keys")
    }

    fn visit_bool<E>(self, value: bool) -> Result<Self::Value, E> {
        Ok(StrictJson(Value::Bool(value)))
    }
    fn visit_i64<E>(self, value: i64) -> Result<Self::Value, E> {
        Ok(StrictJson(Value::Number(value.into())))
    }
    fn visit_u64<E>(self, value: u64) -> Result<Self::Value, E> {
        Ok(StrictJson(Value::Number(value.into())))
    }
    fn visit_f64<E: de::Error>(self, value: f64) -> Result<Self::Value, E> {
        serde_json::Number::from_f64(value)
            .map(Value::Number)
            .map(StrictJson)
            .ok_or_else(|| E::custom("non-finite JSON number"))
    }
    fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
        Ok(StrictJson(Value::String(value.to_owned())))
    }
    fn visit_string<E>(self, value: String) -> Result<Self::Value, E> {
        Ok(StrictJson(Value::String(value)))
    }
    fn visit_none<E>(self) -> Result<Self::Value, E> {
        Ok(StrictJson(Value::Null))
    }
    fn visit_unit<E>(self) -> Result<Self::Value, E> {
        Ok(StrictJson(Value::Null))
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut sequence: A) -> Result<Self::Value, A::Error> {
        let mut values = Vec::new();
        while let Some(StrictJson(value)) = sequence.next_element()? {
            values.push(value);
        }
        Ok(StrictJson(Value::Array(values)))
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut keys = HashSet::new();
        let mut values = serde_json::Map::new();
        while let Some(key) = map.next_key::<String>()? {
            if !keys.insert(key.clone()) {
                return Err(de::Error::custom(format!("duplicate object key {key:?}")));
            }
            let StrictJson(value) = map.next_value()?;
            values.insert(key, value);
        }
        Ok(StrictJson(Value::Object(values)))
    }
}

pub(crate) fn parse_strict_json(bytes: &[u8]) -> Result<Value, serde_json::Error> {
    validate_json_numbers_losslessly(bytes)?;
    let mut deserializer = serde_json::Deserializer::from_slice(bytes);
    let StrictJson(value) = StrictJson::deserialize(&mut deserializer)?;
    deserializer.end()?;
    Ok(value)
}

fn validate_json_numbers_losslessly(bytes: &[u8]) -> Result<(), serde_json::Error> {
    let mut index = 0;
    let mut in_string = false;
    let mut escaped = false;
    while index < bytes.len() {
        let byte = bytes[index];
        if in_string {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                in_string = false;
            }
            index += 1;
            continue;
        }
        if byte == b'"' {
            in_string = true;
            index += 1;
            continue;
        }
        if byte == b'-' || byte.is_ascii_digit() {
            let start = index;
            index += 1;
            while index < bytes.len()
                && matches!(bytes[index], b'0'..=b'9' | b'.' | b'e' | b'E' | b'+' | b'-')
            {
                index += 1;
            }
            let token = std::str::from_utf8(&bytes[start..index])
                .map_err(|error| <serde_json::Error as de::Error>::custom(error.to_string()))?;
            let number: serde_json::Number = serde_json::from_str(token)?;
            if number.to_string() != token {
                return Err(<serde_json::Error as de::Error>::custom(format!(
                    "number {token} cannot be preserved exactly"
                )));
            }
            continue;
        }
        index += 1;
    }
    Ok(())
}

#[cfg(unix)]
pub(crate) struct AnchoredDir {
    file: fs::File,
}

#[cfg(unix)]
impl AnchoredDir {
    pub(crate) fn open(path: &Path) -> io::Result<Self> {
        let file = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(path)?;
        Ok(Self { file })
    }

    fn open_or_create(path: &Path) -> io::Result<Self> {
        match Self::open(path) {
            Ok(directory) => Ok(directory),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let parent_path = path.parent().unwrap_or_else(|| Path::new("."));
                let parent = Self::open(parent_path)?;
                let name = entry_name(path)?;
                let name = c_name(name)?;
                let result =
                    unsafe { libc::mkdirat(parent.file.as_raw_fd(), name.as_ptr(), 0o700) };
                if result != 0 {
                    let create_error = io::Error::last_os_error();
                    if create_error.kind() != io::ErrorKind::AlreadyExists {
                        return Err(create_error);
                    }
                }
                let directory = parent.open_dir(name.as_c_str())?;
                parent.sync()?;
                Ok(directory)
            }
            Err(error) => Err(error),
        }
    }

    fn open_dir(&self, name: &CStr) -> io::Result<Self> {
        let fd = unsafe {
            libc::openat(
                self.file.as_raw_fd(),
                name.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            file: unsafe { fs::File::from_raw_fd(fd) },
        })
    }

    fn open_file(&self, name: &OsStr) -> io::Result<fs::File> {
        self.open_file_flags(name, libc::O_RDONLY | libc::O_NONBLOCK, 0)
    }

    fn create_new_file(&self, name: &OsStr, mode: u32) -> io::Result<fs::File> {
        self.open_file_flags(name, libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL, mode)
    }

    fn open_file_flags(&self, name: &OsStr, flags: i32, mode: u32) -> io::Result<fs::File> {
        let name = c_name(name)?;
        let fd = unsafe {
            libc::openat(
                self.file.as_raw_fd(),
                name.as_ptr(),
                flags | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                mode as libc::mode_t as libc::c_uint,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(unsafe { fs::File::from_raw_fd(fd) })
    }

    pub(crate) fn read(&self, name: &OsStr) -> io::Result<(Vec<u8>, fs::Metadata)> {
        use std::io::Read;
        let mut file = self.open_file(name)?;
        let metadata = file.metadata()?;
        if !metadata.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "entry is not a regular file",
            ));
        }
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        Ok((bytes, metadata))
    }

    fn hard_link(&self, source: &OsStr, destination: &OsStr) -> io::Result<()> {
        let source = c_name(source)?;
        let destination = c_name(destination)?;
        let result = unsafe {
            libc::linkat(
                self.file.as_raw_fd(),
                source.as_ptr(),
                self.file.as_raw_fd(),
                destination.as_ptr(),
                0,
            )
        };
        if result == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }

    fn rename_no_replace(&self, source: &OsStr, destination: &OsStr) -> io::Result<()> {
        let source = c_name(source)?;
        let destination = c_name(destination)?;
        #[cfg(target_os = "macos")]
        let result = unsafe {
            libc::renameatx_np(
                self.file.as_raw_fd(),
                source.as_ptr(),
                self.file.as_raw_fd(),
                destination.as_ptr(),
                libc::RENAME_EXCL,
            )
        };
        #[cfg(not(target_os = "macos"))]
        let result = {
            let source_name = OsStr::from_bytes(source.to_bytes());
            let destination_name = OsStr::from_bytes(destination.to_bytes());
            self.hard_link(source_name, destination_name)?;
            self.unlink(source_name)?;
            0
        };
        if result == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }

    fn unlink(&self, name: &OsStr) -> io::Result<()> {
        let name = c_name(name)?;
        let result = unsafe { libc::unlinkat(self.file.as_raw_fd(), name.as_ptr(), 0) };
        if result == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }

    fn names_with_prefix(&self, prefix: &[u8]) -> io::Result<Vec<std::ffi::OsString>> {
        let duplicate = unsafe { libc::dup(self.file.as_raw_fd()) };
        if duplicate < 0 {
            return Err(io::Error::last_os_error());
        }
        let directory = unsafe { libc::fdopendir(duplicate) };
        if directory.is_null() {
            unsafe { libc::close(duplicate) };
            return Err(io::Error::last_os_error());
        }
        let mut names = Vec::new();
        loop {
            unsafe { *errno_location() = 0 };
            let entry = unsafe { libc::readdir(directory) };
            if entry.is_null() {
                let errno = unsafe { *errno_location() };
                if errno != 0 {
                    unsafe { libc::closedir(directory) };
                    return Err(io::Error::from_raw_os_error(errno));
                }
                break;
            }
            let name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) }.to_bytes();
            if name.starts_with(prefix) {
                names.push(std::ffi::OsString::from_vec(name.to_vec()));
            }
        }
        unsafe { libc::closedir(directory) };
        Ok(names)
    }

    fn sync(&self) -> io::Result<()> {
        self.file.sync_all()
    }
}

#[cfg(target_os = "macos")]
unsafe fn errno_location() -> *mut libc::c_int {
    unsafe { libc::__error() }
}

#[cfg(all(unix, not(target_os = "macos")))]
unsafe fn errno_location() -> *mut libc::c_int {
    unsafe { libc::__errno_location() }
}

#[cfg(unix)]
pub(crate) fn entry_name(path: &Path) -> io::Result<&OsStr> {
    path.file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no file name"))
}

#[cfg(unix)]
fn c_name(name: &OsStr) -> io::Result<CString> {
    if name.as_bytes().contains(&b'/') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "entry name contains a path separator",
        ));
    }
    CString::new(name.as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "entry name contains NUL"))
}

#[cfg(unix)]
fn unique_entry_name(base: &OsStr, kind: &str) -> io::Result<std::ffi::OsString> {
    let mut name = base.to_os_string();
    name.push(format!(
        ".{kind}-{}-{}-{}",
        std::process::id(),
        unique_nonce(),
        rand::random::<u64>()
    ));
    c_name(&name)?;
    Ok(name)
}

pub(crate) fn load_or_create_auth_token() -> io::Result<AuthToken> {
    let home = dirs::home_dir()
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "home directory is unavailable"))?;
    load_or_create_auth_token_at(&home.join(".breather").join(AUTH_TOKEN_FILE_NAME))
        .map(|(token, _)| token)
}

/// Atomically load or publish the local HTTP credential. The boolean is true
/// only for the process that created the final file; concurrent starters all
/// converge on the same winner without ever observing a partial token.
pub(crate) fn load_or_create_auth_token_at(token_path: &Path) -> io::Result<(AuthToken, bool)> {
    #[cfg(not(unix))]
    return Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "safe authentication token storage requires Unix openat support",
    ));

    #[cfg(unix)]
    {
        let parent_path = token_path.parent().unwrap_or_else(|| Path::new("."));
        let directory = AnchoredDir::open_or_create(parent_path)?;
        let token_name = entry_name(token_path)?;
        match read_auth_token(&directory, token_name) {
            Ok(token) => return Ok((token, false)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }

        let mut secret = [0_u8; AUTH_TOKEN_BYTES];
        rand::rngs::OsRng
            .try_fill_bytes(&mut secret)
            .map_err(|_| io::Error::other("secure random number generator is unavailable"))?;
        let token = AuthToken(secret);
        let contents = encode_auth_token(&secret);
        let temporary_name = unique_entry_name(token_name, "tmp")?;
        let mut temporary = directory.create_new_file(&temporary_name, 0o600)?;
        let result = (|| {
            temporary.write_all(&contents)?;
            temporary.set_permissions(fs::Permissions::from_mode(0o600))?;
            temporary.sync_all()?;
            drop(temporary);

            match directory.rename_no_replace(&temporary_name, token_name) {
                Ok(()) => {
                    directory.sync()?;
                    Ok((token, true))
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    directory.unlink(&temporary_name)?;
                    directory.sync()?;
                    Ok((read_auth_token(&directory, token_name)?, false))
                }
                Err(error) => Err(error),
            }
        })();
        if result.is_err() {
            let _ = directory.unlink(&temporary_name);
        }
        result
    }
}

#[cfg(unix)]
fn read_auth_token(directory: &AnchoredDir, token_name: &OsStr) -> io::Result<AuthToken> {
    use std::io::Read;

    let mut file = directory.open_file(token_name)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "authentication token is not a regular file",
        ));
    }
    if metadata.mode() & 0o7777 != 0o600 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "authentication token must have private 0600 permissions",
        ));
    }
    if metadata.uid() != unsafe { libc::geteuid() } {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "authentication token is not owned by the current user",
        ));
    }
    if metadata.len() != (AUTH_TOKEN_HEX_LEN + 1) as u64 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "authentication token has an invalid format",
        ));
    }

    let mut contents = [0_u8; AUTH_TOKEN_HEX_LEN + 1];
    file.read_exact(&mut contents)?;
    if contents[AUTH_TOKEN_HEX_LEN] != b'\n' {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "authentication token has an invalid format",
        ));
    }
    decode_auth_token(&contents[..AUTH_TOKEN_HEX_LEN])
        .map(AuthToken)
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "authentication token has an invalid format",
            )
        })
}

fn encode_auth_token(secret: &[u8; AUTH_TOKEN_BYTES]) -> [u8; AUTH_TOKEN_HEX_LEN + 1] {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut encoded = [0_u8; AUTH_TOKEN_HEX_LEN + 1];
    for (index, byte) in secret.iter().copied().enumerate() {
        encoded[index * 2] = HEX[usize::from(byte >> 4)];
        encoded[index * 2 + 1] = HEX[usize::from(byte & 0x0f)];
    }
    encoded[AUTH_TOKEN_HEX_LEN] = b'\n';
    encoded
}

#[derive(Debug, PartialEq)]
pub enum InstallOutcome {
    /// Claude Code isn't installed; nothing to do.
    ClaudeNotFound,
    /// Hook was already registered correctly.
    AlreadyInstalled,
    /// We just installed or updated the hook.
    Installed,
    /// Something went wrong; don't block app startup.
    Error(String),
}

#[derive(Debug, PartialEq, Eq)]
pub enum DisconnectOutcome {
    /// One or more Breather handlers were removed from Claude settings.
    Disconnected,
    /// Claude settings exist, but no Breather handler is registered.
    AlreadyDisconnected,
    /// Claude Code's user settings directory is not present.
    ClaudeNotFound,
    /// Settings were unsafe, invalid, ambiguous, or could not be updated.
    Error(String),
}

pub fn ensure_hook_installed() -> InstallOutcome {
    let home = match dirs::home_dir() {
        Some(h) => h,
        None => return InstallOutcome::Error("no home dir".into()),
    };

    let token_created =
        match load_or_create_auth_token_at(&home.join(".breather").join(AUTH_TOKEN_FILE_NAME)) {
            Ok((_, created)) => created,
            Err(error) => {
                return InstallOutcome::Error(format!("local authentication unavailable: {error}"))
            }
        };

    let claude_dir = home.join(".claude");
    if !claude_dir.exists() {
        return InstallOutcome::ClaudeNotFound;
    }

    let hook_path = home.join(".breather").join("hook.sh");
    if let Err(e) = write_hook_script(&hook_path) {
        return InstallOutcome::Error(format!("write hook: {e}"));
    }

    let settings_path = claude_dir.join("settings.json");
    match register_in_settings(&settings_path, &hook_path) {
        Ok(true) => InstallOutcome::Installed,
        Ok(false) if token_created => InstallOutcome::Installed,
        Ok(false) => InstallOutcome::AlreadyInstalled,
        Err(e) => InstallOutcome::Error(format!("settings: {e}")),
    }
}

/// Remove only Breather's Claude handlers. The installed script, local
/// authentication token, preferences, and history are intentionally retained
/// so reconnecting does not reset the product or its security identity.
pub fn disconnect_claude() -> DisconnectOutcome {
    let home = match dirs::home_dir() {
        Some(home) => home,
        None => return DisconnectOutcome::Error("no home dir".into()),
    };
    disconnect_claude_at(&home)
}

fn disconnect_claude_at(home: &Path) -> DisconnectOutcome {
    let claude_dir = home.join(".claude");
    match fs::symlink_metadata(&claude_dir) {
        Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {}
        Ok(_) => {
            return DisconnectOutcome::Error(
                "Claude settings directory is not a real directory".into(),
            )
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return DisconnectOutcome::ClaudeNotFound
        }
        Err(error) => {
            return DisconnectOutcome::Error(format!("inspect Claude settings directory: {error}"))
        }
    }

    let settings_path = claude_dir.join("settings.json");
    let hook_path = home.join(".breather").join("hook.sh");
    match unregister_from_settings(&settings_path, &hook_path) {
        Ok(true) => DisconnectOutcome::Disconnected,
        Ok(false) => DisconnectOutcome::AlreadyDisconnected,
        Err(error) => DisconnectOutcome::Error(format!("settings: {error}")),
    }
}

fn write_hook_script(hook_path: &Path) -> std::io::Result<()> {
    write_hook_script_with_after_open(hook_path, || Ok(()))
}

fn write_hook_script_with_after_open<F>(hook_path: &Path, after_open: F) -> std::io::Result<()>
where
    F: FnOnce() -> io::Result<()>,
{
    write_managed_hook_script_with_after_open(
        hook_path,
        HOOK_SCRIPT,
        &[
            LEGACY_HOOK_SCRIPT,
            LEGACY_P0_HOOK_SCRIPT,
            LEGACY_PRE_AUTH_HOOK_SCRIPT,
            LEGACY_AUTH_V1_HOOK_SCRIPT,
            LEGACY_AUTH_V2_HOOK_SCRIPT,
        ],
        after_open,
    )
}

/// Share the audited file-replacement path without sharing provider settings.
pub(crate) fn write_managed_hook_script(
    hook_path: &Path,
    script: &str,
    legacy_scripts: &[&str],
) -> io::Result<()> {
    #[cfg(unix)]
    {
        let directory =
            AnchoredDir::open_or_create(hook_path.parent().unwrap_or_else(|| Path::new(".")))?;
        if let Ok((bytes, metadata)) = directory.read(entry_name(hook_path)?) {
            if bytes == script.as_bytes()
                && metadata.mode() & 0o7777 == 0o755
                && metadata.uid() == unsafe { libc::geteuid() }
            {
                return Ok(());
            }
        }
    }
    write_managed_hook_script_with_after_open(hook_path, script, legacy_scripts, || Ok(()))
}

fn write_managed_hook_script_with_after_open<F>(
    hook_path: &Path,
    script: &str,
    legacy_scripts: &[&str],
    after_open: F,
) -> io::Result<()>
where
    F: FnOnce() -> io::Result<()>,
{
    #[cfg(not(unix))]
    return Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "safe hook installation requires Unix openat support",
    ));

    #[cfg(unix)]
    {
        let parent_path = hook_path.parent().unwrap_or_else(|| Path::new("."));
        let directory = AnchoredDir::open_or_create(parent_path)?;
        after_open()?;
        let hook_name = entry_name(hook_path)?;
        let existing = match directory.read(hook_name) {
            Ok((bytes, metadata)) => {
                if bytes != script.as_bytes()
                    && !legacy_scripts
                        .iter()
                        .any(|legacy| bytes == legacy.as_bytes())
                {
                    return Err(io::Error::new(
                        io::ErrorKind::AlreadyExists,
                        "refusing to overwrite a hook script not owned by Breather",
                    ));
                }
                Some((bytes, metadata))
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };

        let temp_name = unique_entry_name(hook_name, "tmp")?;
        let mut temp = directory.create_new_file(&temp_name, 0o755)?;
        let result = (|| {
            temp.write_all(script.as_bytes())?;
            #[cfg(unix)]
            temp.set_permissions({
                use std::os::unix::fs::PermissionsExt;
                fs::Permissions::from_mode(0o755)
            })?;
            temp.sync_all()?;
            drop(temp);

            let mut recovery_name = None;
            if let Some((expected_bytes, expected_metadata)) = existing.as_ref() {
                let name = unique_entry_name(hook_name, "recovery")?;
                directory.rename_no_replace(hook_name, &name)?;
                directory.sync()?;
                recovery_name = Some(name.clone());
                let (moved_bytes, moved_metadata) = directory.read(&name)?;
                if moved_bytes != *expected_bytes
                    || !same_settings_metadata(expected_metadata, &moved_metadata)
                {
                    let _ = directory.hard_link(&name, hook_name);
                    return Err(io::Error::new(
                        io::ErrorKind::WouldBlock,
                        "hook changed while installing; changed file was preserved",
                    ));
                }
            }

            if let Err(error) = directory.hard_link(&temp_name, hook_name) {
                if let Some(recovery) = recovery_name.as_ref() {
                    let _ = directory.hard_link(recovery, hook_name);
                }
                return Err(if error.kind() == io::ErrorKind::AlreadyExists {
                    io::Error::new(
                        io::ErrorKind::WouldBlock,
                        "hook was recreated by another process; it was not overwritten",
                    )
                } else {
                    error
                });
            }
            directory.open_file(hook_name)?.sync_all()?;
            directory.sync()?;
            if let Some(recovery) = recovery_name.as_ref() {
                promote_recovery_to_backup(&directory, hook_name, recovery)?;
            }
            directory.unlink(&temp_name)?;
            directory.sync()
        })();
        if result.is_err() {
            let _ = directory.unlink(&temp_name);
        }
        result
    }
}

/// Returns Ok(true) if settings.json was modified, Ok(false) if already correct.
fn register_in_settings(settings_path: &Path, hook_path: &Path) -> io::Result<bool> {
    register_in_settings_with_before_replace(settings_path, hook_path, || Ok(()))
}

fn register_in_settings_with_before_replace<F>(
    settings_path: &Path,
    hook_path: &Path,
    before_replace: F,
) -> io::Result<bool>
where
    F: FnOnce() -> io::Result<()>,
{
    #[cfg(not(unix))]
    return Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "safe settings installation requires Unix openat support",
    ));

    #[cfg(unix)]
    {
        let hook_cmd = hook_path.to_string_lossy().to_string();
        let settings_dir =
            AnchoredDir::open(settings_path.parent().unwrap_or_else(|| Path::new(".")))?;
        let settings_name = entry_name(settings_path)?;
        recover_interrupted_settings_write(&settings_dir, settings_name)?;

        let (existing, existing_metadata) = match settings_dir.read(settings_name) {
            Ok((bytes, metadata)) => (Some(bytes), Some(metadata)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => (None, None),
            Err(error) => return Err(error),
        };

        let mut settings: Value = match existing.as_deref() {
            Some(bytes) => parse_strict_json(bytes).map_err(|e| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("invalid settings JSON: {e}"),
                )
            })?,
            None => json!({}),
        };

        validate_settings_for_hook_change(&settings, &hook_cmd)?;

        if is_fully_registered(&settings, &hook_cmd) {
            return Ok(false);
        }

        // Navigate/create the canonical event entries after validating any
        // existing values.
        let hooks = settings
            .as_object_mut()
            .unwrap()
            .entry("hooks")
            .or_insert_with(|| json!({}));
        let hooks = hooks.as_object_mut().unwrap();

        // Remove current, duplicate, and renamed Breather handlers from every event.
        // Keep their containing groups so unrelated handlers and group metadata survive.
        let mut canonical_groups: Vec<(String, usize, Value)> = Vec::new();
        for (event_name, event) in hooks.iter_mut() {
            let Some(groups) = event.as_array_mut() else {
                continue;
            };
            for (group_index, group) in groups.iter_mut().enumerate() {
                if let Some(handlers) = group.get_mut("hooks").and_then(Value::as_array_mut) {
                    let matched = handlers
                        .iter()
                        .any(|handler| is_breather_hook(handler, &hook_cmd));
                    handlers.retain(|handler| !is_breather_hook(handler, &hook_cmd));
                    if matched
                        && CANONICAL_EVENTS.contains(&event_name.as_str())
                        && handlers.is_empty()
                    {
                        let event_already_chosen = canonical_groups
                            .iter()
                            .any(|(chosen_event, _, _)| chosen_event == event_name);
                        if !event_already_chosen {
                            canonical_groups.push((event_name.clone(), group_index, group.clone()));
                        }
                    }
                }
            }
        }

        let canonical_handler =
            json!([{"type": "command", "command": shell_quote(&hook_cmd), "timeout": 1}]);
        // Add exactly one canonical current handler to each event.
        for event_name in CANONICAL_EVENTS {
            let event_arr = hooks
                .entry(event_name)
                .or_insert_with(|| json!([]))
                .as_array_mut()
                .unwrap();
            if let Some((_, position, mut group)) = canonical_groups
                .iter()
                .find(|(chosen_event, _, _)| chosen_event == event_name)
                .cloned()
            {
                let object = group.as_object_mut().unwrap();
                object.insert("matcher".into(), Value::String(String::new()));
                object.insert("hooks".into(), canonical_handler.clone());
                if position < event_arr.len() {
                    event_arr[position] = group;
                } else {
                    event_arr.push(group);
                }
            } else {
                event_arr.push(json!({"matcher": "", "hooks": canonical_handler.clone()}));
            }
        }

        let mut text = serde_json::to_vec_pretty(&settings).map_err(io::Error::other)?;
        text.push(b'\n');

        replace_settings(
            &settings_dir,
            settings_name,
            existing.as_deref(),
            existing_metadata.as_ref(),
            &text,
            before_replace,
        )?;

        Ok(true)
    }
}

fn unregister_from_settings(settings_path: &Path, hook_path: &Path) -> io::Result<bool> {
    unregister_from_settings_with_before_replace(settings_path, hook_path, || Ok(()))
}

fn unregister_from_settings_with_before_replace<F>(
    settings_path: &Path,
    hook_path: &Path,
    before_replace: F,
) -> io::Result<bool>
where
    F: FnOnce() -> io::Result<()>,
{
    #[cfg(not(unix))]
    return Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "safe settings changes require Unix openat support",
    ));

    #[cfg(unix)]
    {
        let hook_cmd = hook_path.to_string_lossy().to_string();
        let settings_dir =
            AnchoredDir::open(settings_path.parent().unwrap_or_else(|| Path::new(".")))?;
        let settings_name = entry_name(settings_path)?;
        recover_interrupted_settings_write(&settings_dir, settings_name)?;

        let (existing, existing_metadata) = match settings_dir.read(settings_name) {
            Ok(value) => value,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error),
        };
        let mut settings = parse_strict_json(&existing).map_err(|error| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("invalid settings JSON: {error}"),
            )
        })?;
        validate_settings_for_hook_change(&settings, &hook_cmd)?;

        let mut removed = false;
        let mut empty_events = Vec::new();
        {
            let root = settings.as_object_mut().unwrap();
            let Some(hooks) = root.get_mut("hooks").and_then(Value::as_object_mut) else {
                return Ok(false);
            };

            for (event_name, event) in hooks.iter_mut() {
                let groups = event.as_array_mut().unwrap();
                let mut event_changed = false;
                groups.retain_mut(|group| {
                    let handlers = group
                        .get_mut("hooks")
                        .and_then(Value::as_array_mut)
                        .unwrap();
                    let previous_len = handlers.len();
                    handlers.retain(|handler| !is_breather_hook(handler, &hook_cmd));
                    if handlers.len() == previous_len {
                        return true;
                    }

                    removed = true;
                    event_changed = true;
                    if !handlers.is_empty() {
                        return true;
                    }

                    // An empty group that only held Breather plumbing can go.
                    // Custom group fields belong to the user or another tool,
                    // so keep those fields together with an empty hooks array.
                    group.as_object().is_some_and(|object| {
                        object
                            .keys()
                            .any(|key| !matches!(key.as_str(), "matcher" | "hooks"))
                    })
                });
                if event_changed && groups.is_empty() {
                    empty_events.push(event_name.clone());
                }
            }
            for event_name in empty_events.drain(..) {
                hooks.remove(&event_name);
            }
            if removed && hooks.is_empty() {
                root.remove("hooks");
            }
        }

        if !removed {
            return Ok(false);
        }

        let mut text = serde_json::to_vec_pretty(&settings).map_err(io::Error::other)?;
        text.push(b'\n');
        replace_settings(
            &settings_dir,
            settings_name,
            Some(&existing),
            Some(&existing_metadata),
            &text,
            before_replace,
        )?;
        Ok(true)
    }
}

fn validate_settings_for_hook_change(settings: &Value, hook_cmd: &str) -> io::Result<()> {
    let root = settings.as_object().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "settings JSON must be an object",
        )
    })?;
    let Some(hooks) = root.get("hooks") else {
        return Ok(());
    };
    let hooks = hooks.as_object().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "settings hooks must be an object",
        )
    })?;
    for (event_name, event) in hooks {
        let Some(groups) = event.as_array() else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("settings hooks.{event_name} must be an array"),
            ));
        };
        for group in groups {
            if !group.is_object() || group.get("hooks").and_then(Value::as_array).is_none() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("settings hooks.{event_name} contains an invalid hook group"),
                ));
            }
            let handlers = group["hooks"].as_array().unwrap();
            if handlers
                .iter()
                .any(|handler| !is_valid_hook_handler(handler))
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("settings hooks.{event_name} contains an invalid hook handler"),
                ));
            }
            if handlers
                .iter()
                .any(|handler| is_ambiguous_breather_hook(handler, hook_cmd))
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "settings contains a compound Breather hook command that cannot be changed safely",
                ));
            }
        }
    }
    Ok(())
}

fn is_valid_hook_handler(handler: &Value) -> bool {
    let Some(object) = handler.as_object() else {
        return false;
    };
    match object.get("type").and_then(Value::as_str) {
        Some("command") => has_non_empty_string(object, "command"),
        Some("http") => has_non_empty_string(object, "url"),
        Some("prompt" | "agent") => has_non_empty_string(object, "prompt"),
        Some("mcp_tool") => {
            has_non_empty_string(object, "server") && has_non_empty_string(object, "tool")
        }
        Some(_) | None => false,
    }
}

fn has_non_empty_string(object: &serde_json::Map<String, Value>, field: &str) -> bool {
    object
        .get(field)
        .and_then(Value::as_str)
        .is_some_and(|value| !value.trim().is_empty())
}

fn is_fully_registered(settings: &Value, current: &str) -> bool {
    let Some(hooks) = settings.get("hooks").and_then(Value::as_object) else {
        return false;
    };
    let canonical = shell_quote(current);
    let mut current_counts = [0_usize; CANONICAL_EVENTS.len()];

    for (event_name, event) in hooks {
        let Some(groups) = event.as_array() else {
            continue;
        };
        for group in groups {
            let Some(handlers) = group.get("hooks").and_then(Value::as_array) else {
                continue;
            };
            for handler in handlers {
                if !is_breather_hook(handler, current) {
                    continue;
                }

                let Some(event_index) = CANONICAL_EVENTS
                    .iter()
                    .position(|canonical_event| *canonical_event == event_name)
                else {
                    return false;
                };
                let is_current = group.get("matcher").and_then(Value::as_str) == Some("")
                    && handlers.len() == 1
                    && handler == &json!({"type": "command", "command": canonical, "timeout": 1});
                if !is_current {
                    return false;
                }
                current_counts[event_index] += 1;
            }
        }
    }

    current_counts == [1, 1]
}

/// Detect current and renamed Breather hook commands without touching unrelated hooks.
fn is_breather_hook(handler: &Value, current: &str) -> bool {
    if handler.get("type").and_then(Value::as_str) != Some("command") {
        return false;
    }
    let Some(command) = handler.get("command").and_then(Value::as_str) else {
        return false;
    };

    !has_unquoted_shell_operator(command)
        && (command_targets_path(command, current)
            || current_home_legacy_hook(current)
                .is_some_and(|legacy| command_targets_path(command, &legacy)))
}

fn current_home_legacy_hook(current: &str) -> Option<String> {
    current
        .strip_suffix("/.breather/hook.sh")
        .map(|home| format!("{home}/.vibe-break/hook.sh"))
        .or_else(|| {
            current
                .strip_suffix("\\.breather\\hook.sh")
                .map(|home| format!("{home}\\.vibe-break\\hook.sh"))
        })
}

fn is_ambiguous_breather_hook(handler: &Value, current: &str) -> bool {
    handler.get("type").and_then(Value::as_str) == Some("command")
        && handler
            .get("command")
            .and_then(Value::as_str)
            .is_some_and(|command| {
                has_unquoted_shell_operator(command)
                    && (command_targets_path_in_any_segment(command, current)
                        || current_home_legacy_hook(current).is_some_and(|legacy| {
                            command_targets_path_in_any_segment(command, &legacy)
                        }))
            })
}

#[derive(Debug)]
enum ShellLexeme {
    Word(String),
    CommandBoundary,
    Redirection,
}

/// Returns true only when `path` occupies an executable-command position in
/// one of the shell command's top-level segments. Arguments, assignment
/// values, redirection targets, and similarly prefixed paths do not match.
pub(crate) fn command_targets_path_in_any_segment(command: &str, path: &str) -> bool {
    let lexemes = shell_lexemes(command);
    let mut segment_start = 0;

    for (index, lexeme) in lexemes.iter().enumerate() {
        if matches!(lexeme, ShellLexeme::CommandBoundary) {
            if simple_command_targets_path(&lexemes[segment_start..index], path) {
                return true;
            }
            segment_start = index + 1;
        }
    }

    simple_command_targets_path(&lexemes[segment_start..], path)
}

fn simple_command_targets_path(lexemes: &[ShellLexeme], path: &str) -> bool {
    let mut index = 0;

    // Shell assignments and redirections may precede the executable word.
    while index < lexemes.len() {
        match &lexemes[index] {
            ShellLexeme::Redirection => {
                index += 1;
                if matches!(lexemes.get(index), Some(ShellLexeme::Word(_))) {
                    index += 1;
                }
            }
            ShellLexeme::Word(word)
                if word.bytes().all(|byte| byte.is_ascii_digit())
                    && matches!(lexemes.get(index + 1), Some(ShellLexeme::Redirection)) =>
            {
                index += 1;
            }
            ShellLexeme::Word(word) if is_shell_assignment(word) => index += 1,
            ShellLexeme::Word(word) if word == "!" => index += 1,
            ShellLexeme::Word(_) => break,
            ShellLexeme::CommandBoundary => unreachable!("segments exclude command boundaries"),
        }
    }

    let Some(ShellLexeme::Word(executable)) = lexemes.get(index) else {
        return false;
    };
    if executable == path {
        return true;
    }

    if matches!(executable.as_str(), "sh" | "bash" | "/bin/sh" | "/bin/bash") {
        index += 1;
        while let Some(lexeme) = lexemes.get(index) {
            match lexeme {
                ShellLexeme::Word(word) if word.starts_with('-') => index += 1,
                ShellLexeme::Word(word) => return word == path,
                ShellLexeme::Redirection => {
                    index += 1;
                    if matches!(lexemes.get(index), Some(ShellLexeme::Word(_))) {
                        index += 1;
                    }
                }
                ShellLexeme::CommandBoundary => {
                    unreachable!("segments exclude command boundaries")
                }
            }
        }
    }

    false
}

fn is_shell_assignment(word: &str) -> bool {
    let Some((name, _)) = word.split_once('=') else {
        return false;
    };
    let mut characters = name.chars();
    characters
        .next()
        .is_some_and(|character| character == '_' || character.is_ascii_alphabetic())
        && characters.all(|character| character == '_' || character.is_ascii_alphanumeric())
}

fn shell_lexemes(command: &str) -> Vec<ShellLexeme> {
    fn finish_word(lexemes: &mut Vec<ShellLexeme>, word: &mut String, started: &mut bool) {
        if *started {
            lexemes.push(ShellLexeme::Word(std::mem::take(word)));
            *started = false;
        }
    }

    let mut lexemes = Vec::new();
    let mut word = String::new();
    let mut word_started = false;
    let mut quote = None;
    let mut escaped = false;

    for character in command.chars() {
        if escaped {
            word.push(character);
            word_started = true;
            escaped = false;
        } else if character == '\\' && quote != Some('\'') {
            escaped = true;
            word_started = true;
        } else if let Some(delimiter) = quote {
            if character == delimiter {
                quote = None;
            } else {
                word.push(character);
            }
            word_started = true;
        } else if matches!(character, '\'' | '"') {
            quote = Some(character);
            word_started = true;
        } else if character.is_whitespace() && !matches!(character, '\n' | '\r') {
            finish_word(&mut lexemes, &mut word, &mut word_started);
        } else if matches!(character, ';' | '&' | '|' | '\n' | '\r') {
            finish_word(&mut lexemes, &mut word, &mut word_started);
            if !matches!(lexemes.last(), Some(ShellLexeme::CommandBoundary)) {
                lexemes.push(ShellLexeme::CommandBoundary);
            }
        } else if matches!(character, '<' | '>') {
            finish_word(&mut lexemes, &mut word, &mut word_started);
            if !matches!(lexemes.last(), Some(ShellLexeme::Redirection)) {
                lexemes.push(ShellLexeme::Redirection);
            }
        } else {
            word.push(character);
            word_started = true;
        }
    }
    if escaped {
        word.push('\\');
        word_started = true;
    }
    finish_word(&mut lexemes, &mut word, &mut word_started);
    lexemes
}

pub(crate) fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\"'\"'"))
}

pub(crate) fn command_targets_path(command: &str, path: &str) -> bool {
    if exact_unquoted_command_path(command, path) {
        return true;
    }
    let tokens = shell_tokens(command);
    let candidate = if matches!(
        tokens.first().map(String::as_str),
        Some("sh" | "bash" | "/bin/sh" | "/bin/bash")
    ) {
        tokens.get(1).map(String::as_str)
    } else {
        tokens.first().map(String::as_str)
    };
    let Some(candidate) = candidate else {
        return false;
    };
    if candidate.contains('=') {
        return false;
    }

    candidate == path
}

fn exact_unquoted_command_path(command: &str, path: &str) -> bool {
    let mut command = command.trim_start();
    for shell in ["sh", "bash", "/bin/sh", "/bin/bash"] {
        if let Some(rest) = command.strip_prefix(shell) {
            if rest.chars().next().is_some_and(char::is_whitespace) {
                command = rest.trim_start();
                break;
            }
        }
    }
    command
        .strip_prefix(path)
        .is_some_and(|rest| rest.is_empty() || rest.chars().next().is_some_and(char::is_whitespace))
}

fn has_unquoted_shell_operator(command: &str) -> bool {
    let mut quote = None;
    let mut escaped = false;
    let mut characters = command.chars().peekable();
    while let Some(character) = characters.next() {
        if matches!(character, '\n' | '\r') && quote.is_none() {
            return true;
        } else if escaped {
            escaped = false;
        } else if character == '\\' && quote != Some('\'') {
            escaped = true;
        } else if let Some(delimiter) = quote {
            if character == delimiter {
                quote = None;
            } else if delimiter != '\''
                && (character == '`' || (character == '$' && characters.peek() == Some(&'(')))
            {
                return true;
            }
        } else if matches!(character, '\'' | '"') {
            quote = Some(character);
        } else if character == '`'
            || (character == '$' && characters.peek() == Some(&'('))
            || matches!(character, ';' | '&' | '|' | '<' | '>')
        {
            return true;
        }
    }
    quote.is_some() || escaped
}

fn shell_tokens(command: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut token = String::new();
    let mut quote = None;
    let mut escaped = false;
    for character in command.trim_start().chars() {
        if escaped {
            token.push(character);
            escaped = false;
        } else if character == '\\' && quote != Some('\'') {
            escaped = true;
        } else if let Some(delimiter) = quote {
            if character == delimiter {
                quote = None;
            } else {
                token.push(character);
            }
        } else if matches!(character, '\'' | '"') {
            quote = Some(character);
        } else if character.is_whitespace() {
            if !token.is_empty() {
                tokens.push(std::mem::take(&mut token));
                if tokens.len() == 2 {
                    break;
                }
            }
        } else if matches!(character, ';' | '&' | '|' | '<' | '>') {
            if !token.is_empty() {
                tokens.push(std::mem::take(&mut token));
            }
            break;
        } else {
            token.push(character);
        }
    }
    if !token.is_empty() && tokens.len() < 2 {
        tokens.push(token);
    }
    tokens
}

pub(crate) fn replace_settings<F>(
    directory: &AnchoredDir,
    name: &OsStr,
    expected: Option<&[u8]>,
    existing_metadata: Option<&fs::Metadata>,
    contents: &[u8],
    before_replace: F,
) -> io::Result<()>
where
    F: FnOnce() -> io::Result<()>,
{
    replace_settings_with_before_move(
        directory,
        name,
        expected,
        existing_metadata,
        contents,
        before_replace,
        || Ok(()),
    )
}

fn replace_settings_with_before_move<F, G>(
    directory: &AnchoredDir,
    name: &OsStr,
    expected: Option<&[u8]>,
    existing_metadata: Option<&fs::Metadata>,
    contents: &[u8],
    before_replace: F,
    before_move: G,
) -> io::Result<()>
where
    F: FnOnce() -> io::Result<()>,
    G: FnOnce() -> io::Result<()>,
{
    let mode = settings_mode(existing_metadata);
    let tmp = create_temp_file(directory, name, contents, mode)?;
    let mut recovery = None;
    let result = (|| {
        before_replace()?;
        ensure_settings_unchanged(directory, name, expected, existing_metadata)?;

        if let Some(original) = expected {
            let recovery_name = unique_entry_name(name, "recovery")?;
            before_move()?;
            directory.rename_no_replace(name, &recovery_name)?;
            directory.sync()?;
            let (moved_bytes, moved_metadata) = directory.read(&recovery_name)?;
            recovery = Some(recovery_name.clone());
            if existing_metadata
                .is_none_or(|metadata| !same_settings_metadata(metadata, &moved_metadata))
                || moved_bytes != original
            {
                let _ = restore_recovery_without_overwrite(directory, name, &recovery_name);
                return Err(concurrent_settings_error());
            }
        }

        if let Err(error) = directory.hard_link(&tmp, name) {
            if let Some(recovery_name) = recovery.as_ref() {
                let _ = restore_recovery_without_overwrite(directory, name, recovery_name);
            }
            if error.kind() == io::ErrorKind::AlreadyExists {
                return Err(concurrent_settings_error());
            }
            return Err(error);
        }
        directory.open_file(name)?.sync_all()?;
        directory.sync()?;
        if let Some(recovery_name) = recovery.as_ref() {
            promote_recovery_to_backup(directory, name, recovery_name)?;
        }
        directory.unlink(&tmp)?;
        directory.sync()
    })();

    if result.is_err() {
        let _ = directory.unlink(&tmp);
    }
    result
}

fn recovery_files(directory: &AnchoredDir, name: &OsStr) -> io::Result<Vec<std::ffi::OsString>> {
    let mut prefix = name.as_bytes().to_vec();
    prefix.extend_from_slice(b".recovery-");
    Ok(directory
        .names_with_prefix(&prefix)?
        .into_iter()
        .filter(|candidate| {
            let bytes = candidate.as_bytes();
            let Some(tail) = bytes.strip_prefix(prefix.as_slice()) else {
                return false;
            };
            let parts = tail.split(|byte| *byte == b'-').collect::<Vec<_>>();
            parts.len() == 3
                && parts
                    .iter()
                    .all(|part| !part.is_empty() && part.iter().all(u8::is_ascii_digit))
        })
        .collect())
}

fn promote_recovery_to_backup(
    directory: &AnchoredDir,
    settings_name: &OsStr,
    recovery: &OsStr,
) -> io::Result<std::ffi::OsString> {
    const MAX_ATTEMPTS: u32 = 100;
    for attempt in 0..MAX_ATTEMPTS {
        let mut backup_name = settings_name.to_os_string();
        backup_name.push(format!(
            ".bak.{}-{}-{attempt}",
            unique_nonce(),
            std::process::id()
        ));
        match directory.hard_link(recovery, &backup_name) {
            Ok(()) => {
                directory.open_file(&backup_name)?.sync_all()?;
                directory.sync()?;
                directory.unlink(recovery)?;
                directory.sync()?;
                return Ok(backup_name);
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not create a unique settings backup",
    ))
}

fn restore_recovery_without_overwrite(
    directory: &AnchoredDir,
    settings_name: &OsStr,
    recovery: &OsStr,
) -> io::Result<bool> {
    match directory.hard_link(recovery, settings_name) {
        Ok(()) => {
            directory.open_file(settings_name)?.sync_all()?;
            directory.sync()?;
            promote_recovery_to_backup(directory, settings_name, recovery)?;
            Ok(true)
        }
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(false),
        Err(error) => Err(error),
    }
}

pub(crate) fn recover_interrupted_settings_write(
    directory: &AnchoredDir,
    name: &OsStr,
) -> io::Result<()> {
    let recoveries = recovery_files(directory, name)?;
    if recoveries.is_empty() {
        return Ok(());
    }
    for recovery in &recoveries {
        directory.read(recovery)?;
    }

    let active_exists = match directory.open_file(name) {
        Ok(_) => true,
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => return Err(error),
    };
    if !active_exists {
        if recoveries.len() != 1 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "settings is missing and multiple recovery files exist",
            ));
        }
        directory.hard_link(&recoveries[0], name).map_err(|error| {
            if error.kind() == io::ErrorKind::AlreadyExists {
                concurrent_settings_error()
            } else {
                error
            }
        })?;
        directory.open_file(name)?.sync_all()?;
        directory.sync()?;
    }
    for recovery in recoveries {
        promote_recovery_to_backup(directory, name, &recovery)?;
    }
    Ok(())
}

fn create_temp_file(
    directory: &AnchoredDir,
    name: &OsStr,
    contents: &[u8],
    mode: u32,
) -> io::Result<std::ffi::OsString> {
    const MAX_ATTEMPTS: u32 = 100;
    for attempt in 0..MAX_ATTEMPTS {
        let mut tmp_name = std::ffi::OsString::from(".");
        tmp_name.push(name);
        tmp_name.push(format!(
            ".tmp-{}-{}-{attempt}",
            std::process::id(),
            unique_nonce()
        ));
        let mut file = match directory.create_new_file(&tmp_name, mode) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        };
        let result = (|| {
            #[cfg(unix)]
            file.set_permissions({
                use std::os::unix::fs::PermissionsExt;
                fs::Permissions::from_mode(mode)
            })?;
            file.write_all(contents)?;
            file.sync_all()
        })();
        if result.is_err() {
            drop(file);
            let _ = directory.unlink(&tmp_name);
        }
        result?;
        return Ok(tmp_name);
    }

    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not create a unique temporary settings file",
    ))
}

fn ensure_settings_unchanged(
    directory: &AnchoredDir,
    name: &OsStr,
    expected: Option<&[u8]>,
    expected_metadata: Option<&fs::Metadata>,
) -> io::Result<()> {
    match directory.read(name) {
        Ok((bytes, metadata)) => match (expected, expected_metadata) {
            (Some(original), Some(original_metadata))
                if same_settings_metadata(original_metadata, &metadata) && bytes == original =>
            {
                Ok(())
            }
            _ => Err(concurrent_settings_error()),
        },
        Err(error) if error.kind() == io::ErrorKind::NotFound && expected.is_none() => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Err(concurrent_settings_error()),
        Err(error) => Err(error),
    }
}

#[cfg(unix)]
fn same_settings_metadata(expected: &fs::Metadata, current: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;

    expected.dev() == current.dev()
        && expected.ino() == current.ino()
        && expected.mode() == current.mode()
}

#[cfg(not(unix))]
fn same_settings_metadata(expected: &fs::Metadata, current: &fs::Metadata) -> bool {
    expected.is_file() == current.is_file()
        && expected.permissions().readonly() == current.permissions().readonly()
}

fn concurrent_settings_error() -> io::Error {
    io::Error::new(
        io::ErrorKind::WouldBlock,
        "settings changed while installing; refusing to overwrite the newer file",
    )
}

fn unique_nonce() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos()
}

#[cfg(unix)]
fn settings_mode(metadata: Option<&fs::Metadata>) -> u32 {
    use std::os::unix::fs::PermissionsExt;

    metadata
        .map(|metadata| metadata.permissions().mode() & 0o7777)
        .unwrap_or(0o600)
}

#[cfg(not(unix))]
fn settings_mode(_metadata: Option<&fs::Metadata>) -> u32 {
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let d = std::env::temp_dir().join(format!("breather-hook-{label}-{nanos}"));
        fs::create_dir_all(&d).ok();
        d
    }

    #[cfg(unix)]
    #[test]
    fn auth_token_is_random_private_and_stable() {
        use std::os::unix::fs::PermissionsExt;

        let dir = unique_dir("auth-token");
        let token_path = dir.join(AUTH_TOKEN_FILE_NAME);
        let (first, created) = load_or_create_auth_token_at(&token_path).unwrap();
        assert!(created);

        let contents = fs::read_to_string(&token_path).unwrap();
        assert_eq!(contents.len(), 65);
        assert!(contents.ends_with('\n'));
        assert!(contents[..64]
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)));
        assert!(first.matches_encoded(contents.trim_end()));
        assert_eq!(
            fs::metadata(&token_path).unwrap().permissions().mode() & 0o7777,
            0o600
        );

        let (second, created) = load_or_create_auth_token_at(&token_path).unwrap();
        assert!(!created);
        assert!(second.matches_encoded(contents.trim_end()));
        assert_eq!(fs::read_to_string(&token_path).unwrap(), contents);
    }

    #[test]
    fn hmac_sha256_matches_the_cross_language_protocol_vector() {
        let token = AuthToken([0_u8; AUTH_TOKEN_BYTES]);
        let signature = "fd7adb152c05ef80dccf50a1fa4c05d5a3ec6da95575fc312ae7c5d091836351";

        assert_eq!(token.sign_hmac_hex_for_test(b"abc"), signature);
        assert!(token.verify_hmac_sha256(b"abc", signature));
        assert!(!token.verify_hmac_sha256(b"abd", signature));
        assert!(!token.verify_hmac_sha256(b"abc", &signature.to_uppercase()));
    }

    #[cfg(unix)]
    #[test]
    fn auth_token_rejects_symlink_non_file_permissions_and_contents() {
        use std::os::unix::fs::{symlink, PermissionsExt};

        for kind in ["symlink", "directory", "permissive", "invalid"] {
            let dir = unique_dir(&format!("auth-token-{kind}"));
            let token_path = dir.join(AUTH_TOKEN_FILE_NAME);
            match kind {
                "symlink" => {
                    let target = dir.join("outside-token");
                    fs::write(&target, format!("{}\n", "a1".repeat(32))).unwrap();
                    fs::set_permissions(&target, fs::Permissions::from_mode(0o600)).unwrap();
                    symlink(&target, &token_path).unwrap();
                }
                "directory" => fs::create_dir(&token_path).unwrap(),
                "permissive" => {
                    fs::write(&token_path, format!("{}\n", "a1".repeat(32))).unwrap();
                    fs::set_permissions(&token_path, fs::Permissions::from_mode(0o644)).unwrap();
                }
                "invalid" => {
                    fs::write(&token_path, b"private-token-sentinel\n").unwrap();
                    fs::set_permissions(&token_path, fs::Permissions::from_mode(0o600)).unwrap();
                }
                _ => unreachable!(),
            }

            let error = match load_or_create_auth_token_at(&token_path) {
                Err(error) => error,
                Ok(_) => panic!("unsafe {kind} authentication token was accepted"),
            };
            assert!(!error.to_string().contains("private-token-sentinel"));
            if kind == "symlink" {
                assert!(fs::symlink_metadata(&token_path)
                    .unwrap()
                    .file_type()
                    .is_symlink());
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn concurrent_auth_token_creation_converges_on_one_value() {
        let dir = unique_dir("auth-token-concurrent");
        let token_path = dir.join(AUTH_TOKEN_FILE_NAME);
        let first_path = token_path.clone();
        let second_path = token_path.clone();
        let first = std::thread::spawn(move || load_or_create_auth_token_at(&first_path));
        let second = std::thread::spawn(move || load_or_create_auth_token_at(&second_path));
        let (first, _) = first.join().unwrap().unwrap();
        let (second, _) = second.join().unwrap().unwrap();
        let contents = fs::read_to_string(&token_path).unwrap();

        assert!(first.matches_encoded(contents.trim_end()));
        assert!(second.matches_encoded(contents.trim_end()));
    }

    #[test]
    fn disconnect_removes_only_breather_handlers_and_preserves_local_data() {
        let home = unique_dir("disconnect-preserve");
        let claude_dir = home.join(".claude");
        let breather_dir = home.join(".breather");
        fs::create_dir_all(&claude_dir).unwrap();
        fs::create_dir_all(&breather_dir).unwrap();
        let settings = claude_dir.join("settings.json");
        let hook = breather_dir.join("hook.sh");
        let token = breather_dir.join(AUTH_TOKEN_FILE_NAME);
        let state = breather_dir.join("state.json");
        let hook_bytes = b"#!/bin/bash\n# keep installed for reconnect\n";
        let token_bytes = format!("{}\n", "a1".repeat(32));
        let state_bytes = br#"{"history":"keep"}"#;
        fs::write(&hook, hook_bytes).unwrap();
        fs::write(&token, &token_bytes).unwrap();
        fs::write(&state, state_bytes).unwrap();

        let current = hook.to_string_lossy().to_string();
        let legacy = home
            .join(".vibe-break")
            .join("hook.sh")
            .to_string_lossy()
            .to_string();
        let third_party = "/Users/test/third-party/hook.sh";
        let similar = format!("{current}.backup");
        fs::write(
            &settings,
            serde_json::to_vec_pretty(&json!({
                "theme": "dark",
                "hooks": {
                    "PreToolUse": [{
                        "matcher": "Bash",
                        "description": "keep group metadata",
                        "hooks": [
                            {"type": "command", "command": current},
                            {"type": "command", "command": third_party, "keep": true}
                        ]
                    }],
                    "Notification": [{
                        "matcher": "",
                        "custom": {"preserve": true},
                        "hooks": [{"type": "command", "command": legacy}]
                    }],
                    "Stop": [{
                        "matcher": "",
                        "hooks": [{"type": "command", "command": shell_quote(&current)}]
                    }],
                    "UserPromptSubmit": [{
                        "matcher": "",
                        "hooks": [{"type": "command", "command": current}]
                    }],
                    "PostToolUse": [{
                        "matcher": "Edit",
                        "hooks": [{"type": "command", "command": similar}]
                    }],
                    "EmptyEvent": []
                }
            }))
            .unwrap(),
        )
        .unwrap();

        assert_eq!(disconnect_claude_at(&home), DisconnectOutcome::Disconnected);

        let saved: Value = serde_json::from_slice(&fs::read(&settings).unwrap()).unwrap();
        assert_eq!(saved["theme"], "dark");
        assert_eq!(
            saved["hooks"]["PreToolUse"][0]["description"],
            "keep group metadata"
        );
        assert_eq!(
            saved["hooks"]["PreToolUse"][0]["hooks"][0]["command"],
            third_party
        );
        assert_eq!(saved["hooks"]["PreToolUse"][0]["hooks"][0]["keep"], true);
        assert_eq!(
            saved["hooks"]["Notification"][0]["custom"]["preserve"],
            true
        );
        assert!(saved["hooks"]["Notification"][0]["hooks"]
            .as_array()
            .unwrap()
            .is_empty());
        assert!(saved["hooks"].get("Stop").is_none());
        assert!(saved["hooks"].get("UserPromptSubmit").is_none());
        assert_eq!(
            saved["hooks"]["PostToolUse"][0]["hooks"][0]["command"],
            similar
        );
        assert_eq!(saved["hooks"]["EmptyEvent"], json!([]));
        assert_eq!(fs::read(&hook).unwrap(), hook_bytes);
        assert_eq!(fs::read_to_string(&token).unwrap(), token_bytes);
        assert_eq!(fs::read(&state).unwrap(), state_bytes);
    }

    #[test]
    fn disconnect_is_idempotent_and_missing_settings_are_unchanged() {
        let dir = unique_dir("disconnect-idempotent");
        let settings = dir.join("settings.json");
        let hook = dir.join(".breather").join("hook.sh");
        fs::write(
            &settings,
            serde_json::to_vec(&json!({
                "hooks": {"Stop": [{"hooks": [
                    {"type": "command", "command": hook.to_string_lossy()}
                ]}]}
            }))
            .unwrap(),
        )
        .unwrap();

        assert!(unregister_from_settings(&settings, &hook).unwrap());
        let disconnected = fs::read(&settings).unwrap();
        assert!(!unregister_from_settings(&settings, &hook).unwrap());
        assert_eq!(fs::read(&settings).unwrap(), disconnected);

        let missing = dir.join("missing.json");
        assert!(!unregister_from_settings(&missing, &hook).unwrap());
        assert!(!missing.exists());

        let home = unique_dir("disconnect-outcomes");
        assert_eq!(
            disconnect_claude_at(&home),
            DisconnectOutcome::ClaudeNotFound
        );
        fs::create_dir(home.join(".claude")).unwrap();
        assert_eq!(
            disconnect_claude_at(&home),
            DisconnectOutcome::AlreadyDisconnected
        );
    }

    #[test]
    fn disconnect_rejects_invalid_or_ambiguous_settings_without_changing_bytes() {
        for (label, bytes) in [
            ("invalid", b"not json".to_vec()),
            (
                "ambiguous",
                serde_json::to_vec(&json!({
                    "hooks": {"Stop": [{"hooks": [{
                        "type": "command",
                        "command": "/tmp/.breather/hook.sh && /usr/bin/other"
                    }]}]}
                }))
                .unwrap(),
            ),
        ] {
            let dir = unique_dir(&format!("disconnect-{label}"));
            let settings = dir.join("settings.json");
            let hook = dir.join(".breather").join("hook.sh");
            let bytes = if label == "ambiguous" {
                String::from_utf8(bytes)
                    .unwrap()
                    .replace("/tmp/.breather/hook.sh", &hook.to_string_lossy())
                    .into_bytes()
            } else {
                bytes
            };
            fs::write(&settings, &bytes).unwrap();

            assert!(unregister_from_settings(&settings, &hook).is_err());
            assert_eq!(fs::read(&settings).unwrap(), bytes);
        }
    }

    #[cfg(unix)]
    #[test]
    fn disconnect_rejects_settings_symlink_without_touching_target() {
        use std::os::unix::fs::symlink;

        let dir = unique_dir("disconnect-symlink");
        let target = dir.join("real-settings.json");
        let settings = dir.join("settings.json");
        let hook = dir.join(".breather").join("hook.sh");
        let original = br#"{"theme":"keep"}"#;
        fs::write(&target, original).unwrap();
        symlink(&target, &settings).unwrap();

        assert!(unregister_from_settings(&settings, &hook).is_err());
        assert_eq!(fs::read(&target).unwrap(), original);
        assert!(fs::symlink_metadata(&settings)
            .unwrap()
            .file_type()
            .is_symlink());
    }

    #[test]
    fn concurrent_settings_change_aborts_disconnect() {
        let dir = unique_dir("disconnect-concurrent");
        let settings = dir.join("settings.json");
        let hook = dir.join(".breather").join("hook.sh");
        let original = serde_json::to_vec(&json!({
            "hooks": {"Stop": [{"hooks": [
                {"type": "command", "command": hook.to_string_lossy()}
            ]}]}
        }))
        .unwrap();
        let concurrent = br#"{"theme":"changed-by-another-process"}"#;
        fs::write(&settings, original).unwrap();

        let result = unregister_from_settings_with_before_replace(&settings, &hook, || {
            fs::write(&settings, concurrent)
        });

        assert!(result.is_err());
        assert_eq!(fs::read(&settings).unwrap(), concurrent);
    }

    #[test]
    fn installs_into_empty_settings() {
        let dir = unique_dir("empty");
        let settings = dir.join("settings.json");
        let hook = dir.join("hook.sh");
        let modified = register_in_settings(&settings, &hook).unwrap();
        assert!(modified);
        let saved: Value = serde_json::from_slice(&fs::read(&settings).unwrap()).unwrap();
        let command = shell_quote(&hook.to_string_lossy());
        for event_name in CANONICAL_EVENTS {
            assert_eq!(
                saved["hooks"][event_name],
                json!([{
                    "matcher": "",
                    "hooks": [{"type": "command", "command": command, "timeout": 1}]
                }])
            );
        }
    }

    #[test]
    fn second_install_is_noop() {
        let dir = unique_dir("noop");
        let settings = dir.join("settings.json");
        let hook = dir.join("hook.sh");
        assert!(register_in_settings(&settings, &hook).unwrap());
        assert!(
            !register_in_settings(&settings, &hook).unwrap(),
            "already correct should be no-op"
        );
    }

    #[test]
    fn upgrades_old_vibe_break_path() {
        let dir = unique_dir("upgrade");
        let settings = dir.join("settings.json");
        let old_hook = dir.join(".vibe-break").join("hook.sh");
        fs::write(
            &settings,
            serde_json::to_string_pretty(&json!({
                "hooks": {
                    "Stop": [{
                        "matcher": "",
                        "hooks": [{"type": "command", "command": old_hook.to_string_lossy()}]
                    }]
                }
            }))
            .unwrap(),
        )
        .unwrap();

        let hook = dir.join(".breather").join("hook.sh");
        assert!(register_in_settings(&settings, &hook).unwrap());
        let text = fs::read_to_string(&settings).unwrap();
        assert!(
            !text.contains(".vibe-break"),
            "old hook should have been removed"
        );
        assert!(text.contains(&hook.to_string_lossy().to_string()));
    }

    #[test]
    fn preserves_unrelated_hooks() {
        let dir = unique_dir("preserve");
        let settings = dir.join("settings.json");
        let unrelated = "/Users/test/my-other-tool/hook.sh";
        fs::write(
            &settings,
            serde_json::to_string_pretty(&json!({
                "hooks": {
                    "PostToolUse": [{
                        "matcher": "",
                        "hooks": [{"type": "command", "command": unrelated}]
                    }]
                }
            }))
            .unwrap(),
        )
        .unwrap();

        let hook = dir.join("hook.sh");
        register_in_settings(&settings, &hook).unwrap();
        let text = fs::read_to_string(&settings).unwrap();
        assert!(text.contains(unrelated), "unrelated hook must be preserved");
    }

    #[test]
    fn rejects_invalid_existing_settings_without_changing_bytes() {
        let cases = [
            ("malformed-json", b"this is not json".as_slice()),
            ("non-object-root", b"[1, 2, 3]".as_slice()),
            ("non-object-hooks", br#"{"hooks":"invalid"}"#.as_slice()),
            (
                "non-array-stop",
                br#"{"hooks":{"Stop":{"hooks":[]}}}"#.as_slice(),
            ),
            (
                "non-array-other-event",
                br#"{"hooks":{"PostToolUse":{}}}"#.as_slice(),
            ),
            (
                "invalid-hook-group",
                br#"{"hooks":{"PostToolUse":[{"matcher":""}]}}"#.as_slice(),
            ),
        ];

        for (label, original) in cases {
            let dir = unique_dir(label);
            let settings = dir.join("settings.json");
            fs::write(&settings, original).unwrap();
            let hook = dir.join("hook.sh");

            let result = register_in_settings(&settings, &hook);

            assert!(result.is_err(), "{label} must be rejected");
            assert_eq!(
                fs::read(&settings).unwrap(),
                original,
                "{label} must remain byte-for-byte unchanged"
            );
        }
    }

    #[test]
    fn rejects_duplicate_json_keys_without_changing_bytes() {
        let dir = unique_dir("duplicate-json-key");
        let settings = dir.join("settings.json");
        let original = br#"{"theme":"first","theme":"second"}"#;
        fs::write(&settings, original).unwrap();

        let result = register_in_settings(&settings, &dir.join(".breather").join("hook.sh"));

        assert!(result.is_err());
        assert_eq!(fs::read(&settings).unwrap(), original);
    }

    #[test]
    fn rejects_imprecise_decimal_without_changing_bytes() {
        let dir = unique_dir("imprecise-decimal");
        let settings = dir.join("settings.json");
        let original = br#"{"ratio":0.1234567890123456789012345}"#;
        fs::write(&settings, original).unwrap();

        let result = register_in_settings(&settings, &dir.join(".breather").join("hook.sh"));

        assert!(result.is_err());
        assert_eq!(fs::read(&settings).unwrap(), original);
    }

    #[test]
    fn backup_failure_does_not_modify_existing_settings() {
        let dir = unique_dir("backup-failure");
        // The original file name fits within common filesystem limits, while
        // adding the unique backup suffix does not.
        let settings = dir.join("s".repeat(240));
        let original = br#"{"theme":"dark"}"#;
        fs::write(&settings, original).unwrap();

        let result = register_in_settings(&settings, &dir.join("hook.sh"));

        assert!(result.is_err(), "a failed backup must abort installation");
        assert_eq!(
            fs::read(&settings).unwrap(),
            original,
            "the original must not be written after backup failure"
        );
    }

    #[test]
    fn cleans_breather_handlers_from_every_event_and_keeps_other_data() {
        let dir = unique_dir("global-cleanup");
        let settings = dir.join("settings.json");
        let hook = dir.join(".breather").join("hook.sh");
        let current = hook.to_string_lossy().to_string();
        let legacy = dir
            .join(".vibe-break")
            .join("hook.sh")
            .to_string_lossy()
            .to_string();
        let third_party = "/Users/test/third-party/hook.sh";
        fs::write(
            &settings,
            serde_json::to_vec_pretty(&json!({
                "theme": "dark",
                "hooks": {
                    "PreToolUse": [{
                        "matcher": "Bash",
                        "description": "keep this group metadata",
                        "hooks": [
                            {"type": "command", "command": current},
                            {"type": "command", "command": third_party, "keep": true}
                        ]
                    }],
                    "Notification": [{
                        "matcher": "",
                        "hooks": [
                            {"type": "command", "command": legacy}
                        ],
                        "custom": {"preserve": true}
                    }],
                    "PostToolUse": [{
                        "matcher": "Edit",
                        "hooks": [
                            {"type": "command", "command": current},
                            {"type": "command", "command": third_party}
                        ],
                        "eventField": "keep"
                    }],
                    "Stop": [{
                        "matcher": "",
                        "hooks": [
                            {"type": "command", "command": current},
                            {"type": "command", "command": "/Users/other/.vibe-break/hook.sh"},
                            {"type": "command", "command": third_party}
                        ],
                        "groupField": 42
                    }, {
                        "matcher": "duplicate",
                        "hooks": [{"type": "command", "command": current}]
                    }]
                }
            }))
            .unwrap(),
        )
        .unwrap();

        assert!(
            register_in_settings(&settings, &hook).unwrap(),
            "an exact current handler must not hide stale handlers or duplicates"
        );

        let saved: Value = serde_json::from_slice(&fs::read(&settings).unwrap()).unwrap();
        assert_eq!(saved["theme"], "dark");
        assert_eq!(
            saved["hooks"]["PreToolUse"][0]["description"],
            "keep this group metadata"
        );
        assert_eq!(
            saved["hooks"]["PreToolUse"][0]["hooks"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            saved["hooks"]["PreToolUse"][0]["hooks"][0]["command"],
            third_party
        );
        assert_eq!(
            saved["hooks"]["Notification"][0]["custom"]["preserve"],
            true
        );
        assert_eq!(saved["hooks"]["PostToolUse"][0]["eventField"], "keep");
        assert_eq!(
            saved["hooks"]["PostToolUse"][0]["hooks"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(saved["hooks"]["Stop"][0]["groupField"], 42);

        let mut breather_handlers = Vec::new();
        for (event, groups) in saved["hooks"].as_object().unwrap() {
            let Some(groups) = groups.as_array() else {
                continue;
            };
            for group in groups {
                let Some(handlers) = group.get("hooks").and_then(Value::as_array) else {
                    continue;
                };
                for handler in handlers {
                    let Some(command) = handler.get("command").and_then(Value::as_str) else {
                        continue;
                    };
                    if is_breather_hook(handler, &current) {
                        breather_handlers.push((event.as_str(), command));
                    }
                }
            }
        }
        breather_handlers.sort_unstable();
        assert_eq!(breather_handlers.len(), 2);
        assert_eq!(breather_handlers[0].0, "Stop");
        assert_eq!(breather_handlers[0].1, shell_quote(&current));
        assert_eq!(breather_handlers[1].0, "UserPromptSubmit");
        assert_eq!(breather_handlers[1].1, shell_quote(&current));
        for event_name in CANONICAL_EVENTS {
            let handler = &saved["hooks"][event_name]
                .as_array()
                .unwrap()
                .iter()
                .flat_map(|group| group["hooks"].as_array().unwrap())
                .find(|handler| is_breather_hook(handler, &current))
                .unwrap();
            assert_eq!(handler["timeout"], 1);
        }

        assert!(
            !register_in_settings(&settings, &hook).unwrap(),
            "the fully normalized result must be a no-op"
        );
    }

    #[test]
    fn write_hook_script_sets_executable() {
        let dir = unique_dir("script");
        let hook = dir.join("hook.sh");
        write_hook_script(&hook).unwrap();
        assert!(hook.exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&hook).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o755);
        }
    }

    #[test]
    fn write_hook_script_upgrades_every_known_legacy_fingerprint() {
        for (label, legacy) in [
            ("original", LEGACY_HOOK_SCRIPT),
            ("p0", LEGACY_P0_HOOK_SCRIPT),
            ("pre-auth", LEGACY_PRE_AUTH_HOOK_SCRIPT),
            ("auth-v1", LEGACY_AUTH_V1_HOOK_SCRIPT),
            ("auth-v2", LEGACY_AUTH_V2_HOOK_SCRIPT),
        ] {
            let dir = unique_dir(&format!("legacy-script-{label}"));
            let hook = dir.join("hook.sh");
            fs::write(&hook, legacy).unwrap();

            write_hook_script(&hook).unwrap();

            assert_eq!(fs::read_to_string(&hook).unwrap(), HOOK_SCRIPT);
        }
    }

    #[cfg(unix)]
    #[test]
    fn write_hook_script_rejects_symlink_without_touching_target() {
        use std::os::unix::fs::symlink;

        let dir = unique_dir("hook-symlink");
        let target = dir.join("target.txt");
        let hook = dir.join("hook.sh");
        fs::write(&target, b"keep me").unwrap();
        symlink(&target, &hook).unwrap();

        assert!(write_hook_script(&hook).is_err());
        assert_eq!(fs::read(&target).unwrap(), b"keep me");
        assert!(fs::symlink_metadata(&hook)
            .unwrap()
            .file_type()
            .is_symlink());
    }

    #[test]
    fn write_hook_script_rejects_unknown_regular_file() {
        let dir = unique_dir("unknown-hook-file");
        let hook = dir.join("hook.sh");
        fs::write(&hook, b"THIRD PARTY CONTENT").unwrap();

        assert!(write_hook_script(&hook).is_err());
        assert_eq!(fs::read(&hook).unwrap(), b"THIRD PARTY CONTENT");
    }

    #[test]
    fn concurrent_settings_change_aborts_before_replace() {
        let dir = unique_dir("concurrent-change");
        let settings = dir.join("settings.json");
        let hook = dir.join("hook.sh");
        let original = br#"{"theme":"dark"}"#;
        let concurrent = br#"{"theme":"changed-by-another-process"}"#;
        fs::write(&settings, original).unwrap();

        let result = register_in_settings_with_before_replace(&settings, &hook, || {
            fs::write(&settings, concurrent)
        });

        assert!(
            result.is_err(),
            "a concurrent change must abort the install"
        );
        assert_eq!(
            fs::read(&settings).unwrap(),
            concurrent,
            "the concurrent writer's bytes must not be replaced"
        );
    }

    #[cfg(unix)]
    #[test]
    fn rejects_settings_symlink_without_touching_link_or_target() {
        use std::os::unix::fs::symlink;

        let dir = unique_dir("settings-symlink");
        let target = dir.join("real-settings.json");
        let settings = dir.join("settings.json");
        let original = br#"{"theme":"target-must-survive"}"#;
        fs::write(&target, original).unwrap();
        symlink(&target, &settings).unwrap();

        let result = register_in_settings(&settings, &dir.join("hook.sh"));

        assert!(result.is_err(), "settings symlinks must be rejected");
        assert!(
            fs::symlink_metadata(&settings)
                .unwrap()
                .file_type()
                .is_symlink(),
            "the settings symlink must not be replaced"
        );
        assert_eq!(fs::read(&target).unwrap(), original);
    }

    #[cfg(unix)]
    #[test]
    fn settings_write_inherits_existing_mode_and_new_file_is_private() {
        use std::os::unix::fs::PermissionsExt;

        let existing_dir = unique_dir("existing-mode");
        let existing = existing_dir.join("settings.json");
        fs::write(&existing, br#"{"theme":"dark"}"#).unwrap();
        fs::set_permissions(&existing, fs::Permissions::from_mode(0o640)).unwrap();
        register_in_settings(&existing, &existing_dir.join("hook.sh")).unwrap();
        assert_eq!(
            fs::metadata(&existing).unwrap().permissions().mode() & 0o777,
            0o640
        );

        let new_dir = unique_dir("new-mode");
        let new_settings = new_dir.join("settings.json");
        register_in_settings(&new_settings, &new_dir.join("hook.sh")).unwrap();
        assert_eq!(
            fs::metadata(&new_settings).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    #[test]
    fn creates_distinct_backups_without_overwriting_previous_backup() {
        let dir = unique_dir("unique-backups");
        let settings = dir.join("settings.json");
        let hook = dir.join("hook.sh");
        let first = br#"{"theme":"first"}"#;
        fs::write(&settings, first).unwrap();
        register_in_settings(&settings, &hook).unwrap();

        let second = br#"{"theme":"second","hooks":{"PostToolUse":[{"hooks":[{"type":"command","command":"/Users/test/.breather/hook.sh"}]}]}}"#;
        fs::write(&settings, second).unwrap();
        register_in_settings(&settings, &hook).unwrap();

        let mut backup_contents = fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .contains("settings.json.bak.")
            })
            .map(|entry| fs::read(entry.path()).unwrap())
            .collect::<Vec<_>>();
        backup_contents.sort();

        let mut expected = vec![first.to_vec(), second.to_vec()];
        expected.sort();
        assert_eq!(backup_contents, expected);
    }

    #[test]
    fn only_removes_command_handlers_with_a_real_hook_path_boundary() {
        let dir = unique_dir("hook-boundaries");
        let settings = dir.join("settings.json");
        let hook = dir.join("hook.sh");
        let current = hook.to_string_lossy().to_string();
        let current_with_args = format!("{current} --quiet");
        let backup_suffix = "/Users/test/.breather/hook.sh.backup";
        let disabled_suffix = "/Users/test/.vibe-break/hook.sh.disabled";
        let non_command = "/Users/test/.breather/hook.sh";
        let argument_only = "/opt/third-party --backup=/Users/test/.breather/hook.sh";
        let environment_assignment = "BACKUP=/Users/test/.breather/hook.sh /opt/third-party";
        let compound_command = format!("{current} && /opt/third-party");
        let quoted_old = "\"/Users/test/.vibe-break/hook.sh\" --quiet";
        fs::write(
            &settings,
            serde_json::to_vec(&json!({
                "hooks": {
                    "PostToolUse": [{
                        "hooks": [
                            {"type": "command", "command": current_with_args},
                            {"type": "command", "command": backup_suffix},
                            {"type": "command", "command": disabled_suffix},
                            {"type": "command", "command": argument_only},
                            {"type": "command", "command": environment_assignment},
                            {"type": "command", "command": quoted_old},
                            {"type": "prompt", "prompt": "keep this handler", "command": non_command}
                        ]
                    }]
                }
            }))
            .unwrap(),
        )
        .unwrap();

        register_in_settings(&settings, &hook).unwrap();
        let saved: Value = serde_json::from_slice(&fs::read(&settings).unwrap()).unwrap();
        let handlers = saved["hooks"]["PostToolUse"][0]["hooks"]
            .as_array()
            .unwrap();

        assert_eq!(handlers.len(), 6);
        assert!(handlers
            .iter()
            .any(|handler| handler["command"] == backup_suffix));
        assert!(handlers
            .iter()
            .any(|handler| handler["command"] == disabled_suffix));
        assert!(handlers
            .iter()
            .any(|handler| { handler["type"] == "prompt" && handler["command"] == non_command }));
        assert!(handlers
            .iter()
            .any(|handler| handler["command"] == argument_only));
        assert!(handlers
            .iter()
            .any(|handler| handler["command"] == environment_assignment));
        let compound_settings = dir.join("compound-settings.json");
        fs::write(
            &compound_settings,
            serde_json::to_vec(&json!({
                "hooks": {"PostToolUse": [{"hooks": [
                    {"type": "command", "command": compound_command}
                ]}]}
            }))
            .unwrap(),
        )
        .unwrap();
        assert!(register_in_settings(&compound_settings, &hook).is_err());
    }

    #[test]
    fn ambiguous_breather_commands_abort_without_writing() {
        let cases = [
            ("newline", "{hook}\necho unexpected"),
            ("carriage-return", "{hook}\recho unexpected"),
            ("backticks", "{hook} `run-third-party`"),
            ("command-substitution", "{hook} $(run-third-party)"),
        ];

        for (label, template) in cases {
            let dir = unique_dir(label);
            let settings = dir.join("settings.json");
            let hook = dir.join(".breather").join("hook.sh");
            let command = template.replace("{hook}", &hook.to_string_lossy());
            let original = serde_json::to_vec(&json!({
                "hooks": {"PostToolUse": [{"hooks": [
                    {"type": "command", "command": command}
                ]}]}
            }))
            .unwrap();
            fs::write(&settings, &original).unwrap();

            let result = register_in_settings(&settings, &hook);

            assert!(result.is_err(), "{label} must be rejected as ambiguous");
            assert_eq!(fs::read(&settings).unwrap(), original);
        }
    }

    #[test]
    fn compound_breather_commands_are_rejected_in_every_command_position() {
        let dir = unique_dir("compound-command-positions");
        let hook = dir.join(".breather").join("hook.sh");
        let current = hook.to_string_lossy().to_string();
        let legacy = dir
            .join(".vibe-break")
            .join("hook.sh")
            .to_string_lossy()
            .to_string();
        let cases = [
            format!("{} && /opt/after", shell_quote(&current)),
            format!("/opt/before && {} || /opt/after", shell_quote(&current)),
            format!("/opt/before | /bin/sh {}", shell_quote(&current)),
            format!("/opt/before; /opt/middle && {}", shell_quote(&legacy)),
            format!(
                "/opt/before && MODE=quiet > /tmp/breather-test {} | /opt/after",
                shell_quote(&current)
            ),
        ];

        for (index, command) in cases.into_iter().enumerate() {
            let settings = dir.join(format!("settings-{index}.json"));
            let original = serde_json::to_vec(&json!({
                "hooks": {"Stop": [{"hooks": [
                    {"type": "command", "command": command}
                ]}]}
            }))
            .unwrap();
            fs::write(&settings, &original).unwrap();

            assert!(
                register_in_settings(&settings, &hook).is_err(),
                "Breather in a real command position must be rejected: {command}"
            );
            assert_eq!(fs::read(&settings).unwrap(), original);
        }
    }

    #[test]
    fn compound_detection_preserves_arguments_literals_and_similar_paths() {
        let dir = unique_dir("compound-non-command-mentions");
        let hook = dir.join(".breather").join("hook.sh");
        let current = hook.to_string_lossy().to_string();
        let cases = [
            format!("/opt/tool --backup={current} && /opt/after"),
            format!("/opt/tool {} | /opt/after", shell_quote(&current)),
            format!("BACKUP={current} /opt/tool && /opt/after"),
            format!("{current}.backup && /opt/after"),
            format!("/opt/before && echo {}", shell_quote(&current)),
            "/opt/acme/.breather/hook.sh && /opt/after".to_string(),
        ];

        for (index, command) in cases.into_iter().enumerate() {
            let settings = dir.join(format!("settings-{index}.json"));
            fs::write(
                &settings,
                serde_json::to_vec(&json!({
                    "hooks": {"Stop": [{"hooks": [
                        {"type": "command", "command": command}
                    ]}]}
                }))
                .unwrap(),
            )
            .unwrap();

            assert!(register_in_settings(&settings, &hook).unwrap());
            let saved: Value = serde_json::from_slice(&fs::read(&settings).unwrap()).unwrap();
            assert!(saved["hooks"]["Stop"]
                .as_array()
                .unwrap()
                .iter()
                .flat_map(|group| group["hooks"].as_array().unwrap())
                .any(|handler| handler["command"] == command));
        }
    }

    #[test]
    fn quoted_line_break_is_not_an_unquoted_command_separator() {
        let dir = unique_dir("quoted-line-break");
        let settings = dir.join("settings.json");
        let hook = dir.join(".breather").join("hook.sh");
        let quoted_multiline = format!("'{}\nnot-the-hook-path'", hook.to_string_lossy());
        fs::write(
            &settings,
            serde_json::to_vec(&json!({
                "hooks": {"PostToolUse": [{"hooks": [
                    {"type": "command", "command": quoted_multiline}
                ]}]}
            }))
            .unwrap(),
        )
        .unwrap();

        assert!(register_in_settings(&settings, &hook).unwrap());
        let saved: Value = serde_json::from_slice(&fs::read(&settings).unwrap()).unwrap();
        assert_eq!(
            saved["hooks"]["PostToolUse"][0]["hooks"][0]["command"],
            quoted_multiline
        );
    }

    #[test]
    fn canonical_hook_with_literal_backtick_in_home_is_idempotent() {
        let home = unique_dir("home-`-literal");
        let settings = home.join("settings.json");
        let hook = home.join(".breather").join("hook.sh");

        assert!(register_in_settings(&settings, &hook).unwrap());
        assert!(
            !register_in_settings(&settings, &hook).unwrap(),
            "a backtick protected by canonical single quoting is literal"
        );
    }

    #[test]
    fn migrates_unquoted_current_home_paths_containing_spaces() {
        let home = unique_dir("home with spaces");
        let settings = home.join("settings.json");
        let hook = home.join(".breather").join("hook.sh");
        let current_with_args = format!("{} --current", hook.to_string_lossy());
        let old_with_args = format!(
            "{} --legacy",
            home.join(".vibe-break").join("hook.sh").to_string_lossy()
        );
        fs::write(
            &settings,
            serde_json::to_vec(&json!({
                "hooks": {"PostToolUse": [{"hooks": [
                    {"type": "command", "command": current_with_args},
                    {"type": "command", "command": old_with_args}
                ]}]}
            }))
            .unwrap(),
        )
        .unwrap();

        register_in_settings(&settings, &hook).unwrap();
        let saved: Value = serde_json::from_slice(&fs::read(&settings).unwrap()).unwrap();
        assert!(saved["hooks"]["PostToolUse"][0]["hooks"]
            .as_array()
            .unwrap()
            .is_empty());
        assert_eq!(saved["hooks"]["Stop"].as_array().unwrap().len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn metadata_mode_change_aborts_even_when_bytes_are_unchanged() {
        use std::os::unix::fs::PermissionsExt;

        let dir = unique_dir("metadata-mode-change");
        let settings = dir.join("settings.json");
        let hook = dir.join(".breather").join("hook.sh");
        let original = br#"{"theme":"dark"}"#;
        fs::write(&settings, original).unwrap();
        fs::set_permissions(&settings, fs::Permissions::from_mode(0o640)).unwrap();

        let result = register_in_settings_with_before_replace(&settings, &hook, || {
            fs::set_permissions(&settings, fs::Permissions::from_mode(0o600))
        });

        assert!(result.is_err());
        assert_eq!(fs::read(&settings).unwrap(), original);
        assert_eq!(
            fs::metadata(&settings).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    #[cfg(unix)]
    #[test]
    fn atomic_same_byte_replacement_aborts_when_inode_changes() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};

        let dir = unique_dir("metadata-inode-change");
        let settings = dir.join("settings.json");
        let replacement = dir.join("replacement.json");
        let hook = dir.join(".breather").join("hook.sh");
        let original = br#"{"theme":"dark"}"#;
        fs::write(&settings, original).unwrap();
        fs::set_permissions(&settings, fs::Permissions::from_mode(0o640)).unwrap();
        let original_inode = fs::metadata(&settings).unwrap().ino();

        let result = register_in_settings_with_before_replace(&settings, &hook, || {
            fs::write(&replacement, original)?;
            fs::set_permissions(&replacement, fs::Permissions::from_mode(0o640))?;
            fs::rename(&replacement, &settings)
        });

        assert!(result.is_err());
        assert_eq!(fs::read(&settings).unwrap(), original);
        assert_ne!(fs::metadata(&settings).unwrap().ino(), original_inode);
    }

    #[test]
    fn accepts_all_supported_handler_schemas() {
        let dir = unique_dir("valid-handler-schemas");
        let settings = dir.join("settings.json");
        let hook = dir.join(".breather").join("hook.sh");
        let supported = json!([
            {"type": "command", "command": "/Users/test/other-hook.sh"},
            {"type": "http", "url": "https://example.test/hook"},
            {"type": "prompt", "prompt": "Review the change"},
            {"type": "agent", "prompt": "Check the repository"},
            {"type": "mcp_tool", "server": "tools", "tool": "review"}
        ]);
        fs::write(
            &settings,
            serde_json::to_vec(&json!({
                "hooks": {"PreToolUse": [{"hooks": supported}]}
            }))
            .unwrap(),
        )
        .unwrap();

        assert!(register_in_settings(&settings, &hook).unwrap());
        let saved: Value = serde_json::from_slice(&fs::read(&settings).unwrap()).unwrap();
        assert_eq!(saved["hooks"]["PreToolUse"][0]["hooks"], supported);
        assert!(!register_in_settings(&settings, &hook).unwrap());
    }

    #[test]
    fn rejects_invalid_handler_schemas_without_changing_bytes() {
        let invalid_handlers = [
            json!({"type": "command"}),
            json!({"type": "command", "command": "  "}),
            json!({"type": "http", "url": ""}),
            json!({"type": "prompt", "prompt": null}),
            json!({"type": "agent", "prompt": "\t"}),
            json!({"type": "mcp_tool", "server": "", "tool": "review"}),
            json!({"type": "mcp_tool", "server": "tools", "tool": 12}),
            json!({"type": "unknown", "command": "safe"}),
            json!({"type": ""}),
            json!({"command": "missing-type"}),
        ];

        for (index, handler) in invalid_handlers.into_iter().enumerate() {
            let dir = unique_dir(&format!("invalid-handler-{index}"));
            let settings = dir.join("settings.json");
            let hook = dir.join(".breather").join("hook.sh");
            let original = serde_json::to_vec(&json!({
                "hooks": {"PreToolUse": [{"hooks": [handler]}]}
            }))
            .unwrap();
            fs::write(&settings, &original).unwrap();

            let result = register_in_settings(&settings, &hook);

            assert!(result.is_err(), "invalid handler case {index} must fail");
            assert_eq!(fs::read(&settings).unwrap(), original);
        }
    }

    #[cfg(unix)]
    #[test]
    fn write_hook_script_rejects_symlinked_parent_without_touching_external_hook() {
        use std::os::unix::fs::symlink;

        let dir = unique_dir("parent-symlink");
        let external = dir.join("external-third-party");
        let breather = dir.join(".breather");
        let external_hook = external.join("hook.sh");
        fs::create_dir(&external).unwrap();
        fs::write(&external_hook, b"THIRD PARTY CONTENT").unwrap();
        symlink(&external, &breather).unwrap();

        assert!(write_hook_script(&breather.join("hook.sh")).is_err());
        assert_eq!(fs::read(&external_hook).unwrap(), b"THIRD PARTY CONTENT");
        assert!(fs::symlink_metadata(&breather)
            .unwrap()
            .file_type()
            .is_symlink());
    }

    #[cfg(unix)]
    #[test]
    fn hook_write_stays_on_open_directory_after_parent_path_is_swapped() {
        use std::os::unix::fs::symlink;

        let dir = unique_dir("hook-parent-race");
        let breather = dir.join(".breather");
        let moved = dir.join("original-breather");
        let external = dir.join("external-third-party");
        let external_hook = external.join("hook.sh");
        fs::create_dir(&breather).unwrap();
        fs::create_dir(&external).unwrap();
        fs::write(&external_hook, b"THIRD PARTY CONTENT").unwrap();

        write_hook_script_with_after_open(&breather.join("hook.sh"), || {
            fs::rename(&breather, &moved)?;
            symlink(&external, &breather)
        })
        .unwrap();

        assert_eq!(fs::read(&external_hook).unwrap(), b"THIRD PARTY CONTENT");
        assert_eq!(
            fs::read(moved.join("hook.sh")).unwrap(),
            HOOK_SCRIPT.as_bytes()
        );
    }

    #[cfg(unix)]
    #[test]
    fn settings_write_stays_on_open_directory_after_parent_path_is_swapped() {
        use std::os::unix::fs::symlink;

        let dir = unique_dir("settings-parent-race");
        let claude = dir.join(".claude");
        let moved = dir.join("original-claude");
        let external = dir.join("external-third-party");
        let settings = claude.join("settings.json");
        let external_settings = external.join("settings.json");
        fs::create_dir(&claude).unwrap();
        fs::create_dir(&external).unwrap();
        fs::write(&settings, b"{}").unwrap();
        fs::write(&external_settings, b"THIRD PARTY CONTENT").unwrap();

        register_in_settings_with_before_replace(
            &settings,
            &dir.join(".breather").join("hook.sh"),
            || {
                fs::rename(&claude, &moved)?;
                symlink(&external, &claude)
            },
        )
        .unwrap();

        assert_eq!(
            fs::read(&external_settings).unwrap(),
            b"THIRD PARTY CONTENT"
        );
        assert!(fs::read_to_string(moved.join("settings.json"))
            .unwrap()
            .contains(".breather/hook.sh"));
    }

    #[test]
    fn similarly_named_third_party_hook_is_preserved() {
        let dir = unique_dir("similarly-named-third-party");
        let settings = dir.join("settings.json");
        let hook = dir.join(".breather").join("hook.sh");
        let third_party = "/opt/acme/.breather/hook.sh --acme";
        fs::write(
            &settings,
            serde_json::to_vec(&json!({
                "hooks": {"Stop": [{"hooks": [
                    {"type": "command", "command": third_party}
                ]}]}
            }))
            .unwrap(),
        )
        .unwrap();

        register_in_settings(&settings, &hook).unwrap();

        let saved: Value = serde_json::from_slice(&fs::read(&settings).unwrap()).unwrap();
        assert_eq!(
            saved["hooks"]["Stop"][0]["hooks"][0]["command"],
            third_party
        );
    }

    #[test]
    fn replacement_at_move_boundary_is_restored_and_preserved() {
        let dir = unique_dir("move-boundary-replacement");
        let settings = dir.join("settings.json");
        let replacement = dir.join("concurrent.json");
        let original = br#"{"theme":"initial"}"#;
        let concurrent = br#"{"theme":"concurrent-writer"}"#;
        let updated = br#"{"theme":"breather-update"}"#;
        fs::write(&settings, original).unwrap();
        let directory = AnchoredDir::open(&dir).unwrap();
        let name = entry_name(&settings).unwrap();
        let (_, metadata) = directory.read(name).unwrap();

        let result = replace_settings_with_before_move(
            &directory,
            name,
            Some(original),
            Some(&metadata),
            updated,
            || Ok(()),
            || {
                fs::write(&replacement, concurrent)?;
                fs::rename(&replacement, &settings)
            },
        );

        assert!(result.is_err());
        assert_eq!(fs::read(&settings).unwrap(), concurrent);
        assert!(fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .any(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .contains("settings.json.bak.")
                    && fs::read(entry.path()).unwrap() == concurrent
            }));
    }

    #[test]
    fn missing_settings_is_restored_from_one_recovery_file() {
        let dir = unique_dir("recover-missing-settings");
        let settings = dir.join("settings.json");
        let recovery = dir.join("settings.json.recovery-123-456-789");
        let original = br#"{"theme":"recovered"}"#;
        fs::write(&recovery, original).unwrap();

        let directory = AnchoredDir::open(&dir).unwrap();
        recover_interrupted_settings_write(&directory, entry_name(&settings).unwrap()).unwrap();

        assert_eq!(fs::read(&settings).unwrap(), original);
        assert!(!recovery.exists());
        assert!(fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .any(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .contains("settings.json.bak.")
                    && fs::read(entry.path()).unwrap() == original
            }));
    }

    #[test]
    fn similarly_prefixed_recovery_file_is_ignored_and_preserved() {
        let dir = unique_dir("ignore-foreign-recovery");
        let settings = dir.join("settings.json");
        let sentinel = dir.join("settings.json.recovery-third-party-note");
        fs::write(&sentinel, b"THIRD PARTY SENTINEL").unwrap();

        register_in_settings(&settings, &dir.join(".breather").join("hook.sh")).unwrap();

        assert_eq!(fs::read(&sentinel).unwrap(), b"THIRD PARTY SENTINEL");
    }
}
