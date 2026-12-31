//! Short-lived accelerator for consecutive reviews of one verified local Git tree.
//! Arm before scanning and never reset a signalled handle. A lost notification,
//! a failed wait or a changed directory identity forces a fresh full observation.
use std::{
    fs,
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::Path,
    sync::{Arc, Mutex},
};
use windows_sys::Win32::{
    Foundation::{INVALID_HANDLE_VALUE, WAIT_TIMEOUT},
    Storage::FileSystem::*,
    System::Threading::WaitForSingleObject,
};

#[derive(Clone, Default)]
pub(super) struct Cache(Arc<Mutex<Option<Watch>>>);

struct Watch {
    handle: isize,
    directory: (u32, u32, u32),
    fingerprint: String,
}

impl Drop for Watch {
    fn drop(&mut self) {
        // FindFirstChangeNotification owns a notification handle, not a file.
        unsafe {
            FindCloseChangeNotification(self.handle as _);
        }
    }
}

fn info(file: &fs::File) -> Option<BY_HANDLE_FILE_INFORMATION> {
    let mut out = BY_HANDLE_FILE_INFORMATION::default();
    (unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut out) } != 0).then_some(out)
}

fn identity(root: &Path) -> Option<(u32, u32, u32)> {
    let file = fs::OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(root)
        .ok()?;
    let id = info(&file)?;
    if id.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return None;
    }
    Some((id.dwVolumeSerialNumber, id.nFileIndexHigh, id.nFileIndexLow))
}

impl Watch {
    fn arm(root: &Path, expected: &str) -> Option<Self> {
        let git = root.join(".git").symlink_metadata().ok()?;
        if !git.is_dir()
            || git.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
            || root.join(".git/commondir").try_exists().ok()?
        {
            return None;
        }
        let path: Vec<u16> = root.as_os_str().encode_wide().chain([0]).collect();
        if path.len() < 4
            || path[1] != b':' as u16
            || unsafe { GetDriveTypeW([path[0], path[1], path[2], 0].as_ptr()) } != 3
        {
            return None;
        }
        let directory = identity(root)?;
        let mask = FILE_NOTIFY_CHANGE_FILE_NAME
            | FILE_NOTIFY_CHANGE_DIR_NAME
            | FILE_NOTIFY_CHANGE_SIZE
            | FILE_NOTIFY_CHANGE_LAST_WRITE
            | FILE_NOTIFY_CHANGE_ATTRIBUTES
            | FILE_NOTIFY_CHANGE_CREATION
            | FILE_NOTIFY_CHANGE_SECURITY;
        let handle = unsafe { FindFirstChangeNotificationW(path.as_ptr(), 1, mask) };
        if handle == INVALID_HANDLE_VALUE {
            return None;
        }
        Some(Self {
            handle: handle as isize,
            directory,
            fingerprint: expected.to_owned(),
        })
    }

    fn valid(&self, root: &Path, expected: &str) -> bool {
        self.fingerprint == expected
            && identity(root) == Some(self.directory)
            && unsafe { WaitForSingleObject(self.handle as _, 0) } == WAIT_TIMEOUT
    }
}

impl Cache {
    pub(super) fn check(
        &self,
        root: &Path,
        expected: &str,
        scan: impl FnOnce(&mut bool) -> arco_agent_api::Result<String>,
    ) -> arco_agent_api::Result<String> {
        let mut active = self.0.lock().unwrap();
        if active.as_ref().is_some_and(|w| w.valid(root, expected)) {
            return Ok(expected.to_owned());
        }
        *active = None;
        let watch = Watch::arm(root, expected);
        let mut eligible = watch.is_some();
        let observed = scan(&mut eligible)?;
        if eligible && observed == expected {
            *active = watch.filter(|w| w.valid(root, expected));
        }
        Ok(observed)
    }
}

// Writes through another name could occur outside the watched directory.
pub(super) fn single_link(file: &fs::File) -> bool {
    info(file).is_some_and(|i| i.nNumberOfLinks == 1)
}
