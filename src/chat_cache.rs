//! Best-effort local chat directory used to paint the sidebar before the
//! network answers. Only list metadata is stored: never message previews,
//! bodies, drafts or attachments.

use crate::avatars::GroupHint;
use crate::graph::ChatSummary;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
#[cfg(unix)]
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

const STORE_VERSION: u32 = 1;
const MAX_BYTES: usize = 2 * 1024 * 1024;
const MAX_CHATS: usize = 1000;
const MAX_ID_BYTES: usize = 4096;
const MAX_TITLE_BYTES: usize = 2048;
const MAX_NAME_BYTES: usize = 2048;

static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// One chat row as it is safe to keep on disk.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct CachedChat {
    pub id: String,
    pub title: String,
    pub peer_name_verified: bool,
    pub person_id: Option<String>,
    pub is_group: bool,
    pub group_picture: Option<String>,
    pub group_meeting: bool,
    pub muted: Option<bool>,
    pub hidden: Option<bool>,
    pub unread: Option<bool>,
    pub last_message_time: Option<String>,
    /// Server id of the conversation's latest message; absent in old caches.
    #[serde(default)]
    pub last_message_id: Option<String>,
    pub read_frontier: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct CachedDirectory {
    pub version: u32,
    pub account_id: String,
    pub saved_at: u64,
    pub user_name: String,
    pub user_email: String,
    pub company_name: String,
    pub chats: Vec<CachedChat>,
}

impl CachedDirectory {
    pub fn new(
        account_id: &str,
        user_name: &str,
        user_email: &str,
        company_name: &str,
        chats: &[ChatSummary],
    ) -> Self {
        let saved_at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_secs())
            .unwrap_or(0);
        let chats = chats
            .iter()
            .filter(|chat| !chat.id.trim().is_empty())
            .take(MAX_CHATS)
            .map(|chat| CachedChat {
                id: chat.id.clone(),
                title: chat.title.clone(),
                peer_name_verified: chat.peer_name_verified,
                person_id: chat.person_id.clone(),
                is_group: chat.is_group,
                group_picture: chat.group_avatar.picture.clone(),
                group_meeting: chat.group_avatar.meeting,
                muted: chat.muted,
                hidden: chat.hidden,
                unread: chat.unread,
                last_message_time: chat.last_message_time.clone(),
                last_message_id: chat.last_message_id.clone(),
                read_frontier: chat.read_frontier.clone(),
            })
            .collect();
        Self {
            version: STORE_VERSION,
            account_id: account_id.trim().to_owned(),
            saved_at,
            user_name: user_name.to_owned(),
            user_email: user_email.to_owned(),
            company_name: company_name.to_owned(),
            chats,
        }
    }

    pub fn into_chats(self) -> Vec<ChatSummary> {
        self.chats
            .into_iter()
            .map(|chat| ChatSummary {
                id: chat.id,
                title: chat.title,
                peer_name_verified: chat.peer_name_verified,
                // Message text is deliberately not cached.
                subtitle: String::new(),
                preview: String::new(),
                last_message_time: chat.last_message_time,
                last_message_id: chat.last_message_id,
                last_message_is_mine: None,
                person_id: chat.person_id,
                is_group: chat.is_group,
                group_avatar: GroupHint {
                    picture: chat.group_picture,
                    meeting: chat.group_meeting,
                },
                muted: chat.muted,
                hidden: chat.hidden,
                unread: chat.unread,
                read_frontier: chat.read_frontier,
                active_call: None,
                has_thread_properties: false,
                has_pinned_items_property: false,
                pinned_message_ids: Vec::new(),
            })
            .collect()
    }
}

#[derive(Clone)]
pub struct Store {
    directory: PathBuf,
}

impl Store {
    /// One cache per configured app profile. The account id is validated on
    /// load so a different sign-in never inherits another account's rows.
    pub fn for_profile(profile: &str) -> Option<Self> {
        if profile.trim().is_empty() {
            return None;
        }
        let base = std::env::var_os("XDG_STATE_HOME")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME")
                    .map(PathBuf::from)
                    .map(|home| home.join(".local/state"))
            })?;
        Self::at(&base, profile)
    }

    fn at(base: &Path, profile: &str) -> Option<Self> {
        if profile.trim().is_empty() {
            return None;
        }
        let hash = format!("{:x}", Sha256::digest(profile.as_bytes()));
        Some(Self {
            directory: base.join("teams-linux-rs/chat-cache").join(hash),
        })
    }

    pub fn load(&self) -> Option<CachedDirectory> {
        let bytes = fs::read(self.directory.join("directory.json")).ok()?;
        if bytes.len() > MAX_BYTES {
            return None;
        }
        let directory: CachedDirectory = serde_json::from_slice(&bytes).ok()?;
        if directory.version != STORE_VERSION
            || directory.account_id.trim().is_empty()
            || directory.chats.len() > MAX_CHATS
            || directory.chats.iter().any(|chat| {
                !valid_text(&chat.id, MAX_ID_BYTES) || !valid_text(&chat.title, MAX_TITLE_BYTES)
            })
            || !valid_optional_text(&directory.user_name, MAX_NAME_BYTES)
            || !valid_optional_text(&directory.user_email, MAX_NAME_BYTES)
            || !valid_optional_text(&directory.company_name, MAX_NAME_BYTES)
        {
            return None;
        }
        Some(directory)
    }

    pub fn save(&self, directory: &CachedDirectory) -> Result<(), String> {
        if directory.chats.len() > MAX_CHATS {
            return Err("O diretório local de conversas excede o limite permitido.".into());
        }
        let bytes = serde_json::to_vec(directory)
            .map_err(|_| "Não foi possível preparar o diretório local de conversas.".to_owned())?;
        if bytes.len() > MAX_BYTES {
            return Err("O diretório local de conversas excede o limite permitido.".into());
        }
        fs::create_dir_all(&self.directory)
            .map_err(|_| "Não foi possível criar o diretório local de conversas.".to_owned())?;
        #[cfg(unix)]
        fs::set_permissions(&self.directory, fs::Permissions::from_mode(0o700))
            .map_err(|_| "Não foi possível proteger o diretório local de conversas.".to_owned())?;

        let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let temp = self.directory.join(format!(
            ".directory-{}-{sequence}.tmp",
            std::process::id()
        ));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        options.mode(0o600);
        let mut file = options
            .open(&temp)
            .map_err(|_| "Não foi possível gravar o diretório local de conversas.".to_owned())?;
        if file.write_all(&bytes).is_err() || file.sync_all().is_err() {
            let _ = fs::remove_file(&temp);
            return Err("Não foi possível gravar o diretório local de conversas.".into());
        }
        drop(file);
        if fs::rename(&temp, self.directory.join("directory.json")).is_err() {
            let _ = fs::remove_file(&temp);
            return Err("Não foi possível salvar o diretório local de conversas.".into());
        }
        Ok(())
    }

    pub fn clear(&self) -> Result<(), String> {
        match fs::remove_file(self.directory.join("directory.json")) {
            Ok(()) => {
                let _ = fs::remove_dir(&self.directory);
                Ok(())
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(_) => Err("Não foi possível remover o diretório local de conversas.".into()),
        }
    }
}

fn valid_text(value: &str, max_bytes: usize) -> bool {
    !value.trim().is_empty()
        && value.len() <= max_bytes
        && !value.chars().any(char::is_control)
}

fn valid_optional_text(value: &str, max_bytes: usize) -> bool {
    value.len() <= max_bytes && !value.chars().any(char::is_control)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temporary_store(label: &str) -> (Store, PathBuf) {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!(
            "teams-linux-rs-chat-cache-{label}-{}-{nonce}",
            std::process::id()
        ));
        (Store::at(&base, "profile").unwrap(), base)
    }

    fn summary() -> ChatSummary {
        ChatSummary {
            id: "19:chat@thread.v2".into(),
            title: "Projeto".into(),
            peer_name_verified: true,
            subtitle: "mensagem secreta".into(),
            preview: "conteúdo da mensagem".into(),
            last_message_time: Some("2026-12-16T12:00:00Z".into()),
            last_message_id: Some("1797000000000".into()),
            last_message_is_mine: Some(true),
            person_id: Some("peer-id".into()),
            is_group: true,
            group_avatar: GroupHint {
                picture: Some("https://example.invalid/picture".into()),
                meeting: false,
            },
            muted: Some(false),
            hidden: Some(false),
            unread: Some(true),
            read_frontier: Some("frontier".into()),
            active_call: None,
            has_thread_properties: false,
            has_pinned_items_property: false,
            pinned_message_ids: Vec::new(),
        }
    }

    #[test]
    fn roundtrip_keeps_metadata_and_never_writes_message_text() {
        let (store, root) = temporary_store("roundtrip");
        let directory = CachedDirectory::new(
            "account-id",
            "Ana",
            "ana@example.invalid",
            "Contoso",
            &[summary()],
        );
        store.save(&directory).unwrap();
        let loaded = store.load().unwrap();
        assert_eq!(loaded.account_id, "account-id");
        assert_eq!(loaded.chats.len(), 1);
        assert_eq!(loaded.chats[0].title, "Projeto");
        assert!(loaded.chats[0].hidden == Some(false));

        let raw = fs::read_to_string(store.directory.join("directory.json")).unwrap();
        assert!(!raw.contains("mensagem secreta"));
        assert!(!raw.contains("conteúdo da mensagem"));
        let restored = loaded.into_chats();
        assert_eq!(restored[0].title, "Projeto");
        assert_eq!(restored[0].last_message_id.as_deref(), Some("1797000000000"));
        assert!(restored[0].preview.is_empty());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn profiles_get_distinct_directories_and_clear_is_idempotent() {
        let base = std::env::temp_dir().join(format!(
            "teams-linux-rs-chat-cache-profiles-{}",
            std::process::id()
        ));
        let first = Store::at(&base, "profile-one").unwrap();
        let second = Store::at(&base, "profile-two").unwrap();
        assert_ne!(first.directory, second.directory);
        first.clear().unwrap();
        first.clear().unwrap();
        let _ = fs::remove_dir_all(base);
    }
}
