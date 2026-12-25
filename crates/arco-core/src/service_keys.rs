//! Keys that the user gives to Arco, for model services and for MCP servers. Clients read the
//! settings, so keys have a file of their own. Windows encrypts them for the user's account.
//! Elsewhere the file is in a folder that only the user can open, like Arco's other private data.
use crate::{home::Home, internal};
use arco_agent_api::Result;
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

pub(crate) struct ServiceKeys(PathBuf);

fn entry(agent: &str, service: &str) -> String {
    format!("{agent}/{service}")
}

impl ServiceKeys {
    /// `data` is Arco's own folder.
    pub fn in_folder(data: &Path) -> Self {
        Self(data.join("service-keys.json"))
    }

    fn read(&self) -> BTreeMap<String, String> {
        // Keys that cannot be read any more have to be entered again.
        Home::read_json(&self.0).ok().flatten().unwrap_or_default()
    }

    pub fn get(&self, agent: &str, service: &str) -> Option<String> {
        let sealed = STANDARD.decode(self.read().get(&entry(agent, service))?);
        String::from_utf8(open(&sealed.ok()?)?).ok()
    }

    /// Everything that has a key.
    #[cfg(any(feature = "claude", feature = "codex"))]
    pub fn names(&self) -> impl Iterator<Item = String> {
        self.read().into_keys()
    }

    /// Without a key it removes the one that is there.
    pub fn set(&self, agent: &str, service: &str, key: Option<&str>) -> Result<()> {
        let mut keys = self.read();
        let entry = entry(agent, service);
        match key {
            Some(key) => {
                let sealed = seal(key.as_bytes())
                    .ok_or_else(|| internal("Windows could not encrypt the key"))?;
                keys.insert(entry, STANDARD.encode(sealed));
            }
            None if !keys.contains_key(&entry) => return Ok(()),
            None => drop(keys.remove(&entry)),
        }
        Home::write_json(&self.0, &keys)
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

#[cfg(not(windows))]
fn seal(data: &[u8]) -> Option<Vec<u8>> {
    Some(data.to_vec())
}

#[cfg(not(windows))]
fn open(data: &[u8]) -> Option<Vec<u8>> {
    Some(data.to_vec())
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
    #[cfg(windows)]
    assert!(!file.contains(&STANDARD.encode("two")));
    keys.set("pi", "gate", None).unwrap();
    assert_eq!(keys.get("pi", "gate"), None);
    assert_eq!(keys.get("pi", "other").as_deref(), Some("two"));
    std::fs::write(&keys.0, "broken").unwrap();
    assert_eq!(keys.get("pi", "other"), None);
}
