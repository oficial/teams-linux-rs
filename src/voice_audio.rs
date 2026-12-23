//! Downloads Teams voice notes to a private temporary file and opens them in
//! the desktop's default external audio player. No audio is played in-process
//! and nothing is sent to third parties.

use crate::{auth::TeamsSession, i18n::tr};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, SystemTime},
};
use url::Url;

const MAX_AUDIO_BYTES: usize = 64 * 1024 * 1024;
const AUDIO_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_REDIRECTS: usize = 3;
const CACHE_MAX_AGE: Duration = Duration::from_secs(60 * 60);
const CACHE_MAX_FILES: usize = 32;
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

pub(crate) fn valid_audio_url(raw: &str) -> bool {
    let Ok(url) = Url::parse(raw.trim()) else {
        return false;
    };
    crate::images::is_teams_media_url(&url)
        && url.path().to_ascii_lowercase().contains("/views/audio")
}

/// Pick a safe extension from magic bytes first, then from an audio MIME type.
pub(crate) fn audio_extension(content_type: Option<&str>, bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"OggS") {
        return Some("ogg");
    }
    if bytes.starts_with(b"fLaC") {
        return Some("flac");
    }
    if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WAVE" {
        return Some("wav");
    }
    if bytes.starts_with(b"#!AMR") {
        return Some("amr");
    }
    if bytes.len() >= 8 && &bytes[4..8] == b"ftyp" {
        return Some("m4a");
    }
    if bytes.starts_with(b"ID3")
        || (bytes.len() >= 2 && bytes[0] == 0xff && (bytes[1] & 0xe0) == 0xe0)
    {
        return Some("mp3");
    }
    if bytes.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]) {
        return Some("webm");
    }
    let mime = content_type?
        .split(';')
        .next()?
        .trim()
        .to_ascii_lowercase();
    match mime.as_str() {
        "audio/ogg" | "application/ogg" => Some("ogg"),
        "audio/mpeg" | "audio/mp3" => Some("mp3"),
        "audio/mp4" | "audio/x-m4a" | "audio/m4a" => Some("m4a"),
        "audio/wav" | "audio/x-wav" | "audio/wave" => Some("wav"),
        "audio/flac" => Some("flac"),
        "audio/webm" => Some("webm"),
        "audio/amr" => Some("amr"),
        "audio/aac" | "audio/x-aac" => Some("aac"),
        _ => None,
    }
}

fn voice_dir() -> Result<PathBuf, String> {
    if let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR") {
        let path = PathBuf::from(runtime);
        if path.is_absolute() {
            return Ok(path.join("teams-linux-rs/voice"));
        }
    }
    if let Some(cache) = std::env::var_os("XDG_CACHE_HOME") {
        let path = PathBuf::from(cache);
        if path.is_absolute() {
            return Ok(path.join("teams-linux-rs/voice"));
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        let path = PathBuf::from(home);
        if path.is_absolute() {
            return Ok(path.join(".cache/teams-linux-rs/voice"));
        }
    }
    Err(tr("Could not locate a temporary folder.").to_owned())
}

fn ensure_private_dir(dir: &Path) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|_| tr("Could not create the temporary audio folder.").to_owned())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
            .map_err(|_| tr("Could not protect the temporary audio folder.").to_owned())?;
    }
    Ok(())
}

fn write_private_atomic(dir: &Path, path: &Path, bytes: &[u8]) -> Result<(), String> {
    let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let temp = dir.join(format!(".voice-{}-{sequence}.tmp", std::process::id()));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let write = || -> std::io::Result<()> {
        let mut file = options.open(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, path)
    };
    if write().is_err() {
        let _ = fs::remove_file(&temp);
        return Err(tr("Could not save the voice message.").to_owned());
    }
    Ok(())
}

fn find_cached(dir: &Path, key: &str) -> Option<PathBuf> {
    let entries = fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_str()?;
        if !name.starts_with(key)
            || name.as_bytes().get(key.len()) != Some(&b'.')
            || name.len() <= key.len() + 1
        {
            continue;
        }
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        if metadata.is_file() && metadata.len() > 0 {
            return Some(entry.path());
        }
    }
    None
}

fn prune(dir: &Path, now: SystemTime) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut files = Vec::new();
    for entry in entries.flatten() {
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        if !metadata.is_file() {
            continue;
        }
        let path = entry.path();
        let temp = entry.file_name().to_string_lossy().starts_with('.');
        let modified = metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        let expired = now
            .duration_since(modified)
            .is_ok_and(|age| age > CACHE_MAX_AGE);
        if temp || expired {
            let _ = fs::remove_file(path);
        } else {
            files.push((modified, path));
        }
    }
    files.sort_by(|a, b| b.0.cmp(&a.0));
    for (_, path) in files.into_iter().skip(CACHE_MAX_FILES) {
        let _ = fs::remove_file(path);
    }
}

pub(crate) fn play_voice_message(session: TeamsSession, media_url: &str) -> Result<(), String> {
    let trim = media_url.trim();
    let initial = Url::parse(trim)
        .map_err(|_| tr("The voice message link is invalid.").to_owned())?;
    if !valid_audio_url(initial.as_str()) {
        return Err(tr("The voice message link is invalid.").into());
    }
    let dir = voice_dir()?;
    ensure_private_dir(&dir)?;
    prune(&dir, SystemTime::now());
    let key = format!("{:x}", Sha256::digest(initial.as_str().as_bytes()));
    if let Some(path) = find_cached(&dir, &key) {
        return crate::external_browser::open_file(&path);
    }
    let (_, _, token) = session.image_credentials()?;
    let authorization = format!("skype_token {token}");
    let mut current = initial;
    for hop in 0..=MAX_REDIRECTS {
        if !valid_audio_url(current.as_str()) {
            return Err(tr("The voice message link is invalid.").into());
        }
        let mut response = crate::images::get_with_fresh_retry(
            current.as_str(),
            Some(&authorization),
            &[],
            AUDIO_TIMEOUT,
            tr("Could not download the voice message."),
        )?;
        if response.status().is_redirection() {
            if hop == MAX_REDIRECTS {
                return Err(tr("The voice message redirected too many times.").into());
            }
            let location = response
                .headers()
                .get("location")
                .and_then(|value| value.to_str().ok())
                .ok_or_else(|| tr("The voice message returned an invalid redirect.").to_owned())?;
            current = current
                .join(location)
                .map_err(|_| tr("The voice message returned an invalid redirect.").to_owned())?;
            continue;
        }
        if !response.status().is_success() {
            return Err(tr("The voice message is unavailable.").into());
        }
        let content_type = response
            .headers()
            .get("content-type")
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        let mut bytes = Vec::new();
        response
            .body_mut()
            .as_reader()
            .take((MAX_AUDIO_BYTES + 1) as u64)
            .read_to_end(&mut bytes)
            .map_err(|_| tr("The voice message download was interrupted.").to_owned())?;
        if bytes.len() > MAX_AUDIO_BYTES {
            return Err(tr("The voice message is too large.").into());
        }
        let extension = audio_extension(content_type.as_deref(), &bytes)
            .ok_or_else(|| tr("This voice message audio format is not supported.").to_owned())?;
        let path = dir.join(format!("{key}.{extension}"));
        write_private_atomic(&dir, &path, &bytes)?;
        return crate::external_browser::open_file(&path);
    }
    Err(tr("The voice message redirected too many times.").into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "teams-linux-rs-voice-{label}-{}-{}",
            std::process::id(),
            rand::random::<u64>()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn audio_url_validation_is_limited_to_trusted_audio_views() {
        assert!(valid_audio_url(
            "https://eu-api.asm.skype.com/v1/objects/0-test/views/audio"
        ));
        assert!(valid_audio_url(
            "https://api.asm.skype.com/v1/objects/0-test/views/audio?x=1"
        ));
        for rejected in [
            "http://api.asm.skype.com/v1/objects/0-test/views/audio",
            "https://api.asm.skype.com/v1/objects/0-test/views/imgo",
            "https://api.asm.skype.com.evil.test/v1/objects/0-test/views/audio",
            "https://example.com/audio.ogg",
            "file:///tmp/audio.ogg",
            "not a url",
        ] {
            assert!(!valid_audio_url(rejected), "unexpectedly accepted {rejected}");
        }
    }

    #[test]
    fn audio_format_detection_prefers_magic_bytes_and_rejects_non_audio() {
        assert_eq!(audio_extension(None, b"OggS\x00rest"), Some("ogg"));
        assert_eq!(audio_extension(None, b"ID3\x04rest"), Some("mp3"));
        assert_eq!(audio_extension(None, b"\x00\x00\x00\x18ftypM4A "), Some("m4a"));
        assert_eq!(audio_extension(None, b"RIFF\x10\x00\x00\x00WAVEfmt "), Some("wav"));
        assert_eq!(audio_extension(Some("audio/ogg; codecs=opus"), b"random"), Some("ogg"));
        assert_eq!(audio_extension(Some("text/html"), b"<html></html>"), None);
        assert_eq!(audio_extension(None, b"not audio"), None);
    }

    #[test]
    fn private_audio_write_cache_lookup_and_prune() {
        let dir = temp_dir("write");
        ensure_private_dir(&dir).unwrap();
        let key = "abc123";
        let path = dir.join(format!("{key}.ogg"));
        write_private_atomic(&dir, &path, b"OggSdata").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"OggSdata");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o700);
            let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        assert_eq!(find_cached(&dir, key), Some(path.clone()));
        prune(&dir, SystemTime::now() + CACHE_MAX_AGE + Duration::from_secs(1));
        assert!(!path.exists());
        let _ = fs::remove_dir_all(dir);
    }
}
