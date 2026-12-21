//! Updates from the project's GitHub releases.
//!
//! Every release carries `SHA256SUMS`, signed with the project's release key
//! (`SHA256SUMS.sig`). Twyn only installs a download whose checksum is in that list and whose
//! list carries a valid signature from the key built into this program, so a tampered file or
//! a hijacked release page can't slip in a different program. The desktop app's installers are
//! signed with the same key.
//!
//! Checks run at most once a day while automatic checks are on (Settings), and they only ask
//! GitHub which version is newest. Nothing is installed without the user saying so.
use crate::{changelog::VERSION, download::Progress, engine, now, store};
use anyhow::{Context, Result, bail, ensure};
use base64::Engine as _;
use reqwest::Client;
use rusqlite::Connection;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{path::PathBuf, time::Duration};

/// Where releases are published.
pub const REPO: &str = "realvitali/twyn-desktop";

/// The release key's public half (as `tauri signer generate` writes it: a minisign public key
/// file in base64). Its private half never leaves the maintainer's release setup.
const PUBLIC_KEY: &str = include_str!("../release-key.pub");

/// How often automatic checks look for a new version.
const CHECK_EVERY: i64 = 24 * 3600;

/// A newer version on the releases page.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Release {
    pub version: String,
    /// The release notes, as written on the releases page.
    pub notes: String,
    /// The release's web page.
    pub page: String,
    /// Download links for this program's build, its checksum list and the list's signature.
    /// None when this computer has no build in the release.
    #[serde(skip)]
    files: Option<Files>,
    /// The desktop app's update manifest, when the release has one.
    pub desktop_manifest: Option<String>,
}

#[derive(Debug, Clone)]
struct Files {
    name: String,
    program: String,
    sums: String,
    signature: String,
}

impl Release {
    /// Whether this computer can install it from inside Twyn.
    pub fn installable(&self) -> bool {
        self.files.is_some() && self_updating()
    }
}

/// Whether automatic checks are on (they are unless the user turned them off).
pub fn automatic(db: &Connection) -> bool {
    store::get(db, "auto_update").as_deref() != Some("0")
}

pub fn set_automatic(db: &Connection, on: bool) -> Result<()> {
    store::set(db, "auto_update", if on { "1" } else { "0" })
}

/// Whether an automatic check is due now.
pub fn due(db: &Connection) -> bool {
    let last: i64 = store::get(db, "update_checked")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    automatic(db) && now() - last >= CHECK_EVERY
}

/// Remember that a check happened, so automatic checks wait a day for the next one.
pub fn checked(db: &Connection) -> Result<()> {
    store::set(db, "update_checked", &now().to_string())
}

/// Builds made by the project's release process replace themselves; a build from source is
/// updated the way it was built, so it's only told about new versions.
pub fn self_updating() -> bool {
    option_env!("TWYN_RELEASE_BUILD").is_some()
}

/// The newest release, if it's newer than this program.
pub async fn check(http: &Client) -> Result<Option<Release>> {
    // The list (not /releases/latest) so preview releases count while Twyn is in alpha.
    let list: Value = http
        .get(format!(
            "https://api.github.com/repos/{REPO}/releases?per_page=20"
        ))
        .header("Accept", "application/vnd.github+json")
        .header("User-Agent", format!("twyn/{VERSION}"))
        .timeout(Duration::from_secs(15))
        .send()
        .await
        .context("Couldn't reach GitHub to check for updates")?
        .error_for_status()
        .context("GitHub didn't answer the update check")?
        .json()
        .await?;
    Ok(newest(&list, VERSION, &build_name))
}

/// The newest published release in a GitHub release list that is newer than `current`.
fn newest(list: &Value, current: &str, name: &dyn Fn(&str) -> String) -> Option<Release> {
    let current = semver::Version::parse(current).ok()?;
    let (version, r) = list
        .as_array()?
        .iter()
        .filter(|r| r["draft"] != true)
        .filter_map(|r| {
            let tag = r["tag_name"].as_str()?;
            let v = semver::Version::parse(tag.trim_start_matches('v')).ok()?;
            Some((v, r))
        })
        .filter(|(v, _)| *v > current)
        .max_by(|a, b| a.0.cmp(&b.0))?;
    let link = |file: &str| {
        r["assets"].as_array()?.iter().find(|a| a["name"] == file)?["browser_download_url"]
            .as_str()
            .map(String::from)
    };
    let version = version.to_string();
    let program = name(&version);
    let files = (|| {
        Some(Files {
            program: link(&program)?,
            sums: link("SHA256SUMS")?,
            signature: link("SHA256SUMS.sig")?,
            name: program.clone(),
        })
    })();
    Some(Release {
        notes: r["body"].as_str().unwrap_or_default().to_string(),
        page: r["html_url"].as_str().unwrap_or_default().to_string(),
        desktop_manifest: link("latest.json"),
        files,
        version,
    })
}

/// The terminal app's file name in a release, like `twyn-0.0.2-alpha-linux-x86_64`.
fn build_name(version: &str) -> String {
    format!(
        "twyn-{version}-{}-{}{}",
        std::env::consts::OS,
        std::env::consts::ARCH,
        std::env::consts::EXE_SUFFIX
    )
}

/// Download a release, check it, and put it in place of this program. The new version runs
/// from the next start. Returns where it was installed.
pub async fn install(http: &Client, release: &Release, progress: &Progress) -> Result<PathBuf> {
    ensure!(
        self_updating(),
        "This copy of Twyn was built from source; update it the same way"
    );
    let Some(f) = &release.files else {
        bail!(
            "Version {} has no download for this computer yet",
            release.version
        );
    };
    let get = |url: &str| {
        http.get(url)
            .header("User-Agent", format!("twyn/{VERSION}"))
            .timeout(Duration::from_secs(60))
            .send()
    };
    let sums = get(&f.sums).await?.error_for_status()?.text().await?;
    let signature = get(&f.signature).await?.error_for_status()?.text().await?;
    verify(sums.as_bytes(), &signature, PUBLIC_KEY)?;
    let sha = expected_sha(&sums, &f.name)
        .with_context(|| format!("{} isn't in the release's checksum list", f.name))?;
    let dir = engine::data_dir().join("updates");
    std::fs::create_dir_all(&dir)?;
    let file = dir.join(&f.name);
    crate::download::fetch(
        http,
        &f.program,
        &sha,
        &file,
        "Downloading the update",
        progress,
    )
    .await?;
    // Checked once more right before use: the file sat on disk in between.
    let bytes = std::fs::read(&file)?;
    ensure!(
        hex(&Sha256::digest(&bytes)) == sha,
        "The update didn't match its checksum"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755))?;
    }
    self_replace::self_replace(&file).context("Couldn't put the update in place")?;
    let _ = std::fs::remove_file(&file);
    Ok(std::env::current_exe()?)
}

/// Check a release key signature (both written by `tauri signer`, base64-wrapped minisign).
fn verify(data: &[u8], signature: &str, public_key: &str) -> Result<()> {
    let text = |b64: &str| -> Result<String> {
        let raw = base64::engine::general_purpose::STANDARD
            .decode(b64.trim())
            .context("The release signature isn't readable")?;
        Ok(String::from_utf8(raw)?)
    };
    let key = minisign_verify::PublicKey::decode(&text(public_key)?)
        .map_err(|e| anyhow::anyhow!("Twyn's release key isn't readable: {e}"))?;
    let sig = minisign_verify::Signature::decode(&text(signature)?)
        .map_err(|e| anyhow::anyhow!("The release signature isn't readable: {e}"))?;
    key.verify(data, &sig, false)
        .map_err(|_| anyhow::anyhow!("The update's signature is wrong, so it wasn't installed"))
}

/// The checksum listed for `name` in a SHA256SUMS file.
fn expected_sha(sums: &str, name: &str) -> Option<String> {
    sums.lines().find_map(|l| {
        let (sha, file) = l.split_once(char::is_whitespace)?;
        (file.trim().trim_start_matches('*') == name).then(|| sha.to_lowercase())
    })
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[test]
fn finds_the_newest_release_for_this_computer() {
    let asset = |name: &str| serde_json::json!({"name": name, "browser_download_url": format!("https://x/{name}")});
    let list = serde_json::json!([
        {"tag_name": "v0.0.3-alpha", "draft": true, "assets": []},
        {"tag_name": "v0.0.2-alpha", "body": "Faster.", "html_url": "https://x/r2", "assets": [
            asset("twyn-0.0.2-alpha-linux-x86_64"), asset("SHA256SUMS"), asset("SHA256SUMS.sig"), asset("latest.json")]},
        {"tag_name": "v0.0.1-alpha", "assets": []},
        {"tag_name": "not-a-version", "assets": []}
    ]);
    let name = |v: &str| format!("twyn-{v}-linux-x86_64");
    let r = newest(&list, "0.0.1-alpha", &name).unwrap();
    assert_eq!(r.version, "0.0.2-alpha");
    assert_eq!(r.notes, "Faster.");
    let f = r.files.unwrap();
    assert_eq!(f.program, "https://x/twyn-0.0.2-alpha-linux-x86_64");
    assert_eq!(r.desktop_manifest.as_deref(), Some("https://x/latest.json"));
    // Already up to date, or a release without a build for this computer.
    assert!(newest(&list, "0.0.2-alpha", &name).is_none());
    let mac = |v: &str| format!("twyn-{v}-macos-aarch64");
    assert!(newest(&list, "0.0.1-alpha", &mac).unwrap().files.is_none());
    // A full release outranks its previews.
    assert!(
        newest(
            &serde_json::json!([{"tag_name": "v0.0.2"}]),
            "0.0.2-alpha",
            &name
        )
        .is_some()
    );
}

#[test]
fn reads_checksum_lists() {
    let sums =
        "ABC123  twyn-0.0.2-alpha-linux-x86_64\ndef456 *twyn-0.0.2-alpha-windows-x86_64.exe\n";
    assert_eq!(
        expected_sha(sums, "twyn-0.0.2-alpha-linux-x86_64").as_deref(),
        Some("abc123")
    );
    assert_eq!(
        expected_sha(sums, "twyn-0.0.2-alpha-windows-x86_64.exe").as_deref(),
        Some("def456")
    );
    assert!(expected_sha(sums, "twyn").is_none());
}

#[test]
fn accepts_only_release_key_signatures() {
    // A checksum list signed with the release key by `tauri signer sign`.
    let sums = b"abc123  twyn-0.0.2-alpha-linux-x86_64\n";
    let sig = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIHRhdXJpIHNlY3JldCBrZXkKUlVTMmJaTGhZNXphcXExWXFrN0w4MDZnSkY0bVNIeU84TzRUMTl2SGFXVGkySU9kYmljMTlBZlo0Z3JITkNXeDgybmJaS3Nja1RXelYvTlBFTGhWMzVNcE5CVGJETDBNdGdvPQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzk3NzcxNTcwCWZpbGU6c3Vtcy1maXh0dXJlCnYvbG9CZVV5Tk9lSy9BN0RUUmNDWmQ0UE5DTHpFL2F1TkkzVHJ2TkZHM1U3bnBva2ptcUJLeGdQTER5WldLMitJc3pQaDBIL0lsd1Y5bnZ4NHhRVUFBPT0K";
    assert!(verify(sums, sig, PUBLIC_KEY).is_ok());
    // One changed checksum, or a signature for something else, is refused.
    assert!(verify(b"abc124  twyn-0.0.2-alpha-linux-x86_64\n", sig, PUBLIC_KEY).is_err());
    assert!(verify(sums, "bm90IGEgc2lnbmF0dXJl", PUBLIC_KEY).is_err());
}

#[test]
fn desktop_app_uses_the_same_release_key() {
    // The desktop app's updater reads its key from its Tauri config.
    let config = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("desktop/tauri.conf.json");
    let Ok(text) = std::fs::read_to_string(config) else {
        return; // Building from the published terminal-app package, which has no desktop app.
    };
    let config: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        config["plugins"]["updater"]["pubkey"].as_str(),
        Some(PUBLIC_KEY.trim())
    );
}
