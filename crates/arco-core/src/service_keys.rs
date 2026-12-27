//! Keys that the user gives to Arco, for model services and for MCP servers. Clients read the
//! settings, so keys have a file of their own. Windows encrypts them for the user's account.
//! Elsewhere the file is in a folder that only the user can open, like Arco's other private data.
use crate::{home::Home, internal};
use arco_agent_api::Result;
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{
    collections::BTreeMap,
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::Mutex,
};

pub(crate) struct ServiceKeys(PathBuf);

/// The keys that the file had at one moment.
#[derive(Clone, Default, PartialEq)]
pub(crate) struct Keys(BTreeMap<String, String>);

fn entry(agent: &str, service: &str) -> String {
    format!("{agent}/{service}")
}

#[cfg(any(feature = "claude", feature = "codex"))]
fn owner(entry: &str) -> &str {
    entry.rsplit_once('/').map_or(entry, |(owner, _)| owner)
}

impl ServiceKeys {
    /// `data` is Arco's own folder.
    pub fn in_folder(data: &Path) -> Self {
        Self(data.join("service-keys.json"))
    }

    /// The keys of a file with broken contents are lost and have to be entered again. A file that
    /// only cannot be read now still has them.
    pub fn read(&self) -> Result<Keys> {
        match std::fs::read(&self.0) {
            Ok(text) => Ok(Keys(serde_json::from_slice(&text).unwrap_or_default())),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(Keys::default()),
            Err(error) => Err(internal(format!("The stored keys cannot be read: {error}"))),
        }
    }

    #[cfg(any(test, feature = "pi", all(feature = "claude", feature = "codex")))]
    pub fn get(&self, agent: &str, service: &str) -> Option<String> {
        self.read().ok()?.get(agent, service)
    }

    /// Everything that has a key.
    #[cfg(any(feature = "claude", feature = "codex"))]
    pub fn names(&self) -> impl Iterator<Item = String> {
        self.read().unwrap_or_default().0.into_keys()
    }

    /// Changes the keys that the file has now, or nothing after an error. Each change writes all of
    /// them, so two at a time would lose one.
    pub fn change<T>(&self, change: impl FnOnce(&mut Keys) -> Result<T>) -> Result<T> {
        static WRITER: Mutex<()> = Mutex::new(());
        let _writer = WRITER.lock().unwrap();
        let before = self.read()?;
        let mut keys = before.clone();
        let changed = change(&mut keys)?;
        if keys != before {
            Home::write_json(&self.0, &keys.0)?;
        }
        Ok(changed)
    }

    #[cfg(test)]
    pub fn set(&self, agent: &str, service: &str, key: Option<&str>) -> Result<()> {
        self.change(|keys| keys.set(agent, service, key))
    }
}

impl Keys {
    pub fn get(&self, agent: &str, service: &str) -> Option<String> {
        if self.0.is_empty() {
            return None;
        }
        let bytes = STANDARD.decode(self.0.get(&entry(agent, service))?).ok()?;
        #[cfg(windows)]
        let bytes = open(&bytes)?;
        String::from_utf8(bytes).ok()
    }

    /// Without a key it removes the one that is there.
    pub fn set(&mut self, agent: &str, service: &str, key: Option<&str>) -> Result<()> {
        let entry = entry(agent, service);
        match key {
            Some(key) => {
                #[cfg(windows)]
                let key = seal(key.as_bytes())
                    .ok_or_else(|| internal("Windows could not encrypt the key"))?;
                self.0.insert(entry, STANDARD.encode(key));
            }
            None => drop(self.0.remove(&entry)),
        }
        Ok(())
    }

    /// Removes all keys of a server.
    #[cfg(any(feature = "claude", feature = "codex"))]
    pub fn forget(&mut self, server: &str) {
        self.0.retain(|entry, _| owner(entry) != server);
    }

    /// Gives a server the keys back that it had before, and no others.
    #[cfg(any(feature = "claude", feature = "codex"))]
    pub fn restore(&mut self, server: &str, before: &Self) {
        self.forget(server);
        let own = before.0.iter().filter(|(entry, _)| owner(entry) == server);
        self.0
            .extend(own.map(|(entry, key)| (entry.clone(), key.clone())));
    }
}

#[cfg(windows)]
fn seal(data: &[u8]) -> Option<Vec<u8>> {
    crypt(data, true)
}

#[cfg(windows)]
fn open(data: &[u8]) -> Option<Vec<u8>> {
    crypt(data, false)
}

#[cfg(windows)]
fn crypt(data: &[u8], seal: bool) -> Option<Vec<u8>> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
        },
    };
    let input = CRYPT_INTEGER_BLOB {
        cbData: data.len().try_into().ok()?,
        pbData: data.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: null_mut(),
    };
    let flags = CRYPTPROTECT_UI_FORBIDDEN;
    // SAFETY: `input` outlives the call, and Windows only reads it. The unused pointers may be
    // null. On success `output` holds a buffer that Windows allocated.
    let done = unsafe {
        if seal {
            CryptProtectData(&input, null(), null(), null(), null(), flags, &mut output)
        } else {
            CryptUnprotectData(
                &input,
                null_mut(),
                null(),
                null(),
                null(),
                flags,
                &mut output,
            )
        }
    };
    if done == 0 || output.pbData.is_null() {
        return None;
    }
    // SAFETY: the buffer has `cbData` bytes, and nothing uses it after `LocalFree`.
    unsafe {
        let bytes = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        LocalFree(output.pbData.cast());
        Some(bytes)
    }
}

#[test]
fn keys_are_kept_apart_and_unreadable_in_the_file() {
    let folder = tempfile::tempdir().unwrap();
    let keys = ServiceKeys::in_folder(folder.path());
    assert_eq!(keys.get("pi", "gate"), None);
    keys.set("pi", "gate", None).unwrap();
    assert!(!keys.0.exists());
    keys.set("pi", "gate", Some("sk-鍵 1")).unwrap();
    keys.set("pi", "other", Some("two")).unwrap();
    assert_eq!(keys.get("pi", "gate").as_deref(), Some("sk-鍵 1"));
    let file = std::fs::read_to_string(&keys.0).unwrap();
    assert!(!file.contains("sk-"));
    let stored: BTreeMap<String, String> = serde_json::from_str(&file).unwrap();
    #[cfg(windows)]
    assert_ne!(stored["pi/other"], STANDARD.encode("two"));
    #[cfg(not(windows))]
    assert_eq!(stored["pi/other"], STANDARD.encode("two"));
    keys.set("pi", "gate", None).unwrap();
    assert_eq!(keys.get("pi", "gate"), None);
    assert_eq!(keys.get("pi", "other").as_deref(), Some("two"));
    std::fs::write(&keys.0, "broken").unwrap();
    assert_eq!(keys.get("pi", "other"), None);
}

#[test]
fn writers_at_the_same_time_keep_the_keys_of_each_other() {
    let folder = tempfile::tempdir().unwrap();
    std::thread::scope(|scope| {
        for agent in ["pi", "mcp/docs"] {
            let path = folder.path();
            scope.spawn(move || {
                let keys = ServiceKeys::in_folder(path);
                for n in 0..10 {
                    keys.set(agent, &n.to_string(), Some("x")).unwrap();
                }
            });
        }
    });
    let keys = ServiceKeys::in_folder(folder.path());
    for n in 0..10 {
        for agent in ["pi", "mcp/docs"] {
            assert!(keys.get(agent, &n.to_string()).is_some(), "{agent} {n}");
        }
    }
}

#[test]
fn only_a_file_without_usable_keys_counts_as_empty() {
    let folder = tempfile::tempdir().unwrap();
    let keys = ServiceKeys::in_folder(folder.path());
    std::fs::write(&keys.0, "broken").unwrap();
    keys.set("pi", "gate", Some("one")).unwrap();
    assert_eq!(keys.get("pi", "gate").as_deref(), Some("one"));
    // An error that passes is no reason to write a file with this key alone.
    #[cfg(unix)]
    {
        std::fs::remove_file(&keys.0).unwrap();
        std::os::unix::fs::symlink(&keys.0, &keys.0).unwrap();
        assert!(keys.set("pi", "gate", Some("two")).is_err());
        assert!(keys.0.symlink_metadata().unwrap().is_symlink());
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        let mut file = std::fs::OpenOptions::new();
        let _busy = file.read(true).share_mode(0).open(&keys.0).unwrap();
        assert!(keys.set("pi", "gate", Some("two")).is_err());
    }
}
