use std::{
    fs::{self, File},
    io::{Read, Seek, SeekFrom},
};

/// How far a growing file was read, and what that place looked like.
#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub(in crate::history) struct ReadPlace {
    pub offset: u64,
    observed_len: u64,
    stamp: String,
    identity: String,
    anchor: Vec<u8>,
}

impl ReadPlace {
    /// A file that was read to its end.
    #[cfg(feature = "pi")]
    pub fn end(file: &mut File, meta: &fs::Metadata, stamp: &str) -> std::io::Result<Self> {
        let mut place = Self {
            offset: meta.len(),
            ..Self::default()
        };
        place.record(file, meta, stamp)?;
        Ok(place)
    }

    /// Whether the file still starts with what was read. `stamp` is its current `file_mark`.
    pub fn holds(&self, file: &mut File, meta: &fs::Metadata, stamp: &str) -> bool {
        self.offset != 0
            && self.offset <= meta.len()
            && self.identity == identity(meta)
            // A rewrite in place can keep both the length and the bytes at the anchor.
            && (self.stamp == stamp || self.observed_len < meta.len())
            && anchor(file, self.offset).is_ok_and(|bytes| bytes == self.anchor)
    }

    pub fn record(
        &mut self,
        file: &mut File,
        meta: &fs::Metadata,
        stamp: &str,
    ) -> std::io::Result<()> {
        self.anchor = anchor(file, self.offset)?;
        self.observed_len = meta.len();
        self.identity = identity(meta);
        self.stamp = stamp.to_owned();
        Ok(())
    }
}

pub(super) fn identity(meta: &fs::Metadata) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        format!("{}:{}", meta.dev(), meta.ino())
    }
    #[cfg(not(unix))]
    {
        format!("{:?}", meta.created())
    }
}

fn anchor(file: &mut File, offset: u64) -> std::io::Result<Vec<u8>> {
    let start = offset.saturating_sub(128);
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = vec![0; (offset - start) as usize];
    file.read_exact(&mut bytes)?;
    Ok(bytes)
}
