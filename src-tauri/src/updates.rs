//! An explicit, read-only release check. Never run at startup, follow URLs from
//! metadata, download installers or claim that an asset name proves signing.

use serde::Deserialize;
use std::io::Read;
use std::process::{Command, Stdio};
use tauri::menu::MenuItem;
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};

pub const MENU_TITLE: &str = "Check for Updates…";
const CURRENT: &str = env!("CARGO_PKG_VERSION");
const BUILD: &str = env!("BREATHER_BUILD_VERSION");
const LATEST: &str = "https://api.github.com/repos/zly1203/Breather/releases/latest";
const MAX_RESPONSE: u64 = 128 * 1024;

#[derive(Deserialize)]
struct Release {
    draft: bool,
    prerelease: bool,
    published_at: String,
    tag_name: String,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    state: String,
    size: u64,
}

#[derive(Debug, PartialEq)]
enum Status {
    Unavailable,
    NoCompatibleRelease,
    Current,
    Newer(String),
    DifferentBuild(String),
}

fn version(text: &str) -> Option<[u32; 3]> {
    let mut parts = text.split('.');
    let mut numbers = [0; 3];
    for number in &mut numbers {
        *number = parts.next()?.parse().ok()?;
    }
    let [major, minor, patch] = numbers;
    (text == format!("{major}.{minor}.{patch}")).then_some(numbers)
}

// Match the public asset pair produced by release-candidate.yml. Internal
// builds, partial uploads and withdrawn DMGs must not generate update prompts.
fn installer_build<'a>(assets: &'a [Asset], version: &str) -> Option<&'a str> {
    let mut dmgs = assets.iter().filter(|asset| asset.name.ends_with(".dmg"));
    let dmg = dmgs.next()?;
    let uploaded = |asset: &Asset| asset.state == "uploaded" && asset.size > 0;
    if dmgs.next().is_some()
        || !uploaded(dmg)
        || !assets
            .iter()
            .any(|a| a.name == "SHA256SUMS.txt" && uploaded(a))
    {
        return None;
    }
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let prefix = format!("Breather_{version}_universal_signed_");
    let build = dmg.name.strip_prefix(&prefix)?.strip_suffix(".dmg")?;
    let (run, attempt) = build.strip_prefix("gh")?.split_once('.')?;
    (digits(run) && digits(attempt)).then_some(build)
}

fn classify(response: &[u8], installed: &str) -> Status {
    // curl appends its three-digit HTTP status. Reject redirects and error bodies.
    let Some(body) = response.strip_suffix(b"200") else {
        return Status::Unavailable;
    };
    let Ok(release) = serde_json::from_slice::<Release>(body) else {
        return Status::Unavailable;
    };
    let Some(candidate) = release.tag_name.strip_prefix('v') else {
        return Status::Unavailable;
    };
    let (installed, build) = installed.split_once('+').unwrap_or((installed, ""));
    let (Some(latest), Some(current)) = (version(candidate), version(installed)) else {
        return Status::Unavailable;
    };
    let Some(published_build) = installer_build(&release.assets, candidate) else {
        return Status::NoCompatibleRelease;
    };
    if release.draft || release.prerelease || release.published_at.is_empty() || latest < [0, 2, 0]
    {
        Status::NoCompatibleRelease
    } else if latest > current {
        Status::Newer(candidate.to_owned())
    } else if latest == current && !build.is_empty() && build != published_build {
        // Build IDs are opaque, not a version ordering. Never claim a newer release.
        Status::DifferentBuild(candidate.to_owned())
    } else {
        Status::Current
    }
}

fn fetch() -> std::io::Result<Status> {
    // Suppress .curlrc and inherited proxy/credential overrides. Bound even
    // chunked responses on older system curl versions, without writing to disk.
    let mut child = Command::new("/usr/bin/curl")
        .env_clear()
        .args([
            "-q",
            "--silent",
            "--proto",
            "=https",
            "--connect-timeout",
            "5",
            "--max-time",
            "10",
            "--user-agent",
            "Breather",
            "--write-out",
            "%{http_code}",
            LATEST,
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut bytes = Vec::new();
    let read = child
        .stdout
        .take()
        .expect("piped stdout")
        .take(MAX_RESPONSE + 1)
        .read_to_end(&mut bytes);
    if read.is_err() || bytes.len() as u64 > MAX_RESPONSE {
        let _ = child.kill();
        let _ = child.wait();
        return Ok(Status::Unavailable);
    }
    Ok(if child.wait()?.success() {
        classify(&bytes, BUILD)
    } else {
        Status::Unavailable
    })
}

pub fn check(item: MenuItem<tauri::Wry>) {
    if !item.is_enabled().unwrap_or(false) || item.set_enabled(false).is_err() {
        return;
    }
    let _ = item.set_text("Checking for Updates…");
    tauri::async_runtime::spawn_blocking(move || {
        let status = fetch().unwrap_or(Status::Unavailable);
        let _ = item.set_text(MENU_TITLE);
        let dialog = item.app_handle().dialog();
        let message = match &status {
            Status::Unavailable => "Couldn’t check GitHub for updates. Please try again later.".into(),
            Status::NoCompatibleRelease => "No compatible Breather release is available for Codex yet.".into(),
            Status::Current => format!("Breather {CURRENT} is up to date."),
            Status::DifferentBuild(_) => format!("The public release of Breather {CURRENT} is a different build from yours. Open its page on GitHub?"),
            Status::Newer(version) => format!("Breather {version} is available. You have {CURRENT}. Open the release page in your browser?"),
        };
        let prompt = dialog.message(message).title("Breather Updates");
        if let Status::Newer(version) | Status::DifferentBuild(version) = status {
            let accepted = prompt
                .buttons(MessageDialogButtons::OkCancelCustom(
                    "Open GitHub".into(),
                    "Not Now".into(),
                ))
                .blocking_show();
            if accepted
                && !Command::new("/usr/bin/open")
                    .arg(format!(
                        "https://github.com/zly1203/Breather/releases/tag/v{version}"
                    ))
                    .status()
                    .is_ok_and(|s| s.success())
            {
                dialog
                    .message("Couldn’t open the release page.")
                    .blocking_show();
            }
        } else {
            prompt.blocking_show();
        }
        let _ = item.set_enabled(true);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn fixture(version: &str) -> Value {
        json!({
            "tag_name": format!("v{version}"),
            "draft": false, "prerelease": false, "published_at": "2026-12-24T12:00:00Z",
            "html_url": "https://example.invalid/untrusted",
            "assets": [
                {"name": format!("Breather_{version}_universal_signed_gh19.2.dmg"), "size": 123, "state": "uploaded"},
                {"name":"SHA256SUMS.txt", "size": 76, "state":"uploaded"}
            ]
        })
    }

    fn check_release(release: Value) -> Status {
        classify(format!("{release}200").as_bytes(), "0.2.9")
    }

    #[test]
    fn compares_numeric_versions_and_never_offers_a_downgrade() {
        assert_eq!(
            check_release(fixture("0.2.10")),
            Status::Newer("0.2.10".into())
        );
        assert_eq!(check_release(fixture("0.2.9")), Status::Current);
        assert_eq!(check_release(fixture("0.2.8")), Status::Current);
        assert_eq!(check_release(fixture("0.1.0")), Status::NoCompatibleRelease);
    }

    #[test]
    fn distinguishes_local_and_published_builds_without_ordering_build_ids() {
        let response = format!("{}200", fixture("0.2.0"));
        let check = |installed| classify(response.as_bytes(), installed);
        assert_eq!(check("0.2.0+gh19.2"), Status::Current);
        for installed in ["0.2.0+local123", "0.2.0+gh19.1", "0.2.0+gh20.1"] {
            assert_eq!(check(installed), Status::DifferentBuild("0.2.0".into()));
        }
        assert_eq!(check("0.2.1+local123"), Status::Current);
        assert_eq!(check("0.1.0+local123"), Status::Newer("0.2.0".into()));
        let mut ambiguous = fixture("0.2.0");
        let duplicate = ambiguous["assets"][0].clone();
        ambiguous["assets"].as_array_mut().unwrap().push(duplicate);
        assert_eq!(
            classify(format!("{ambiguous}200").as_bytes(), "0.2.0+local123"),
            Status::NoCompatibleRelease
        );
    }

    #[test]
    fn rejects_invalid_tags_redirects_errors_and_bad_responses() {
        for text in [
            "1",
            "1.2",
            "1.2.3.4",
            "+1.2.3",
            "1.0.01",
            "1.0.0-beta",
            "1.0.0?url=x",
            "1.2.3/..",
            "4294967296.0.0",
        ] {
            assert_eq!(check_release(fixture(text)), Status::Unavailable);
        }
        let valid = fixture("1.0.0");
        for code in ["301", "403", "404", "429", "503"] {
            assert_eq!(
                classify(format!("{valid}{code}").as_bytes(), CURRENT),
                Status::Unavailable
            );
        }
        assert_eq!(classify(b"<html>200", CURRENT), Status::Unavailable);
        assert_eq!(classify(b"", CURRENT), Status::Unavailable);
    }

    #[test]
    fn requires_a_published_release_with_the_matching_signed_filename_and_checksum() {
        for (path, value) in [
            ("/draft", json!(true)),
            ("/prerelease", json!(true)),
            ("/published_at", json!("")),
            ("/assets/0/state", json!("starter")),
            (
                "/assets/0/name",
                json!("Breather_1.0.0_universal_internal-unsigned_gh19.2.dmg"),
            ),
            (
                "/assets/0/name",
                json!("Breather_1.0.1_universal_signed_gh19.2.dmg"),
            ),
            (
                "/assets/0/name",
                json!("Breather_1.0.0_universal_signed_gh19.2.tmp.dmg"),
            ),
            ("/assets/1/name", json!("other.txt")),
            ("/assets/1/size", json!(0)),
            ("/assets", json!([])),
        ] {
            let mut release = fixture("1.0.0");
            *release.pointer_mut(path).unwrap() = value;
            assert_eq!(check_release(release), Status::NoCompatibleRelease);
        }
    }
}
