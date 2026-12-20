use super::*;
use anyhow::{Result, ensure};
use arco_relay_channel::{Target, generate_keypair, origin};
use arco_relay_wire::decode;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs,
    io::Write,
    path::{Path, PathBuf},
};

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Profile {
    version: u8,
    pub id: String,
    pub target: Target,
    pub key: [u8; 32],
    pub slot: String,
    pub secret: String,
    pub grants: Vec<Grant>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Grant {
    pub peer: String,
    pub device: RemoteDevice,
}
impl Profile {
    pub fn configure(root: &Path, params: ConfigureRelayParams) -> Result<Self> {
        let path = path(root, &params.profile_id)?;
        decode::<16>(&params.slot)?;
        decode::<32>(&params.secret)?;
        let origin = origin(&params.origin)?;
        let mut profile = if path.try_exists()? {
            let current = Self::load(root, &params.profile_id)?;
            ensure!(
                current.target.origin == origin,
                "new origin needs a new profile"
            );
            current
        } else {
            let (key, host_key) = generate_keypair()?;
            Self {
                version: 1,
                id: params.profile_id,
                target: Target {
                    origin,
                    route: random::<24>()?,
                    host_key,
                },
                key,
                slot: String::new(),
                secret: String::new(),
                grants: Vec::new(),
            }
        };
        profile.slot = params.slot;
        profile.secret = params.secret;
        profile.save(root)?;
        Ok(profile)
    }
    pub fn load(root: &Path, id: &str) -> Result<Self> {
        let path = path(root, id)?;
        let metadata = path.symlink_metadata()?;
        ensure!(
            metadata.is_file() && metadata.len() <= 1024 * 1024,
            "invalid profile"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            ensure!(
                metadata.permissions().mode() & 0o077 == 0,
                "public key file"
            );
        }
        let bytes = fs::read(path)?;
        #[cfg(windows)]
        let bytes = stellar_agent_windows_identity::dpapi_unprotect(&bytes)?;
        let p: Self = serde_json::from_slice(&bytes)?;
        ensure!(
            p.version == 1 && p.id == id && p.grants.len() <= 256,
            "invalid profile"
        );
        p.target.validate()?;
        decode::<16>(&p.slot)?;
        decode::<32>(&p.secret)?;
        let mut ids = HashSet::new();
        let mut keys = HashSet::new();
        for g in &p.grants {
            ensure!(
                arco_relay_channel::Auth::device_bytes(&g.device.id).is_ok()
                    && ids.insert(&g.device.id)
                    && keys.insert(decode::<32>(&g.peer)?),
                "invalid grant"
            );
        }
        Ok(p)
    }
    pub fn save(&self, root: &Path) -> Result<()> {
        let path = path(root, &self.id)?;
        let bytes = serde_json::to_vec(self)?;
        #[cfg(windows)]
        let bytes = stellar_agent_windows_identity::dpapi_protect(&bytes)?;
        let dir = path.parent().unwrap();
        let mut temp = tempfile::NamedTempFile::new_in(dir)?;
        temp.write_all(&bytes)?;
        temp.as_file().sync_all()?;
        temp.persist(&path)?;
        #[cfg(unix)]
        fs::File::open(dir)?.sync_all()?;
        Ok(())
    }
}

fn path(root: &Path, id: &str) -> Result<PathBuf> {
    ensure!(
        (1..=64).contains(&id.len())
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')),
        "invalid profile name"
    );
    let dir = root.join("relay-v1");
    #[cfg(windows)]
    {
        use stellar_agent_windows_identity::{
            admits_only_current_user, create_owner_only_directory,
        };
        if !dir.try_exists()? {
            create_owner_only_directory(&dir)?
        }
        ensure!(admits_only_current_user(&dir, true)?, "insecure ACL");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        if !dir.try_exists()? {
            fs::DirBuilder::new().mode(0o700).create(&dir)?
        }
        ensure!(
            dir.metadata()?.permissions().mode() & 0o077 == 0,
            "public directory"
        );
    }
    ensure!(
        dir.symlink_metadata()?.is_dir(),
        "invalid profile directory"
    );
    Ok(dir.join(format!("profile-{id}.bin")))
}
