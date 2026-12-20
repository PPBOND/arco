//! Explicit file transfers are separate from the MIME-limited HTML asset reader.
use super::*;
use arco_proto::rpc::{WorkspaceDownloadParams, WorkspaceDownloadResult};
use std::io::{Seek, SeekFrom};

const CHUNK: u64 = 1024 * 1024;

pub(crate) fn download_file(
    root: &Path,
    params: &WorkspaceDownloadParams,
    private: &Private,
) -> Result<WorkspaceDownloadResult> {
    let root = files::directory(root)?;
    let path = if names_location(&params.path) {
        expand_tilde(&params.path)?
    } else {
        root.join(relative_path(&params.path)?)
    };
    check_preview_target(&path, Some(&root))?;
    let (mut file, meta, resolved) = open_preview_file(&path, Some(&root))?;
    private.check(&resolved)?;
    let size = meta.len();
    let modified = meta.modified().map_err(internal)?;
    let snapshot = crate::sha256_hex(
        format!("{resolved:?}:{size}:{modified:?}:{:?}", meta.created().ok()).as_bytes(),
    );
    if params.offset > size || (params.offset > 0 && params.snapshot.is_none()) {
        return Err(bad_request("Invalid download offset or missing snapshot"));
    }
    let changed = || {
        arco_agent_api::AgentError::new(
            arco_proto::rpc::ErrorCode::HistoryChanged,
            "The file changed during download. Retry the download.",
        )
    };
    if params
        .snapshot
        .as_ref()
        .is_some_and(|expected| expected != &snapshot)
    {
        return Err(changed());
    }
    let mut data = vec![0; (size - params.offset).min(CHUNK) as usize];
    file.seek(SeekFrom::Start(params.offset))
        .map_err(internal)?;
    file.read_exact(&mut data).map_err(internal)?;
    let after = file.metadata().map_err(internal)?;
    if after.len() != size || after.modified().map_err(internal)? != modified {
        return Err(changed());
    }
    Ok(WorkspaceDownloadResult {
        snapshot,
        offset: params.offset,
        size_bytes: size,
        base64: STANDARD.encode(data),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn download_is_scoped_and_rejects_changed_or_private_files() {
        let temp = tempfile::tempdir().unwrap();
        let root = files::normalize(temp.path());
        let file = root.join("release.zip");
        let private = Private::new(vec![], vec![]);
        let bytes = vec![0x81; CHUNK as usize + 7];
        fs::write(&file, &bytes).unwrap();
        let mut params = WorkspaceDownloadParams {
            cwd: root.to_string_lossy().into(),
            path: "release.zip".into(),
            offset: 0,
            snapshot: None,
        };
        let first = download_file(&root, &params, &private).unwrap();
        assert_eq!(
            STANDARD.decode(first.base64).unwrap(),
            bytes[..CHUNK as usize]
        );
        params.offset = CHUNK;
        assert!(download_file(&root, &params, &private).is_err());
        params.snapshot = Some(first.snapshot);
        params.path = file.to_string_lossy().into();
        let last = download_file(&root, &params, &private).unwrap();
        assert_eq!(
            STANDARD.decode(last.base64).unwrap(),
            bytes[CHUNK as usize..]
        );
        fs::write(&file, b"replacement").unwrap();
        params.offset = 0;
        assert!(download_file(&root, &params, &private).is_err());
        params.snapshot = None;
        assert!(download_file(&root, &params, &Private::new(vec![], vec![file])).is_err());
        for path in ["../outside", ".git/config", "."] {
            params.path = path.into();
            assert!(download_file(&root, &params, &private).is_err());
        }
    }
}
