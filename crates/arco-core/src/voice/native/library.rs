use super::*;

pub(crate) fn find_c_api_lib(runtime: &super::super::Runtime) -> Option<PathBuf> {
    let target = format!(
        "{}sherpa-onnx-c-api{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    );
    for dir in &runtime.lib_dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file()
                && path
                    .file_name()
                    .is_some_and(|name| name.eq_ignore_ascii_case(&target))
            {
                return Some(path);
            }
        }
    }
    None
}

impl CStringArena {
    pub(super) fn str(&self, value: &str) -> Result<*const c_char> {
        let cstr = CString::new(value).map_err(|error| {
            AgentError::new(
                ErrorCode::BadRequest,
                format!("Voice parameter contains invalid NUL byte: {error}"),
            )
        })?;
        let ptr = cstr.as_ptr();
        self.0.borrow_mut().push(cstr);
        Ok(ptr)
    }

    pub(super) fn path(&self, path: &Path) -> Result<*const c_char> {
        let value = path.to_str().ok_or_else(|| {
            AgentError::new(
                ErrorCode::Internal,
                format!("Non-UTF-8 path in voice model: {}", path.display()),
            )
        })?;
        self.str(value)
    }
}

pub(super) fn load_library(path: &Path) -> Result<Library> {
    #[cfg(windows)]
    let loaded = unsafe {
        const LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR: u32 = 0x0000_0100;
        const LOAD_LIBRARY_SEARCH_DEFAULT_DIRS: u32 = 0x0000_1000;
        libloading::os::windows::Library::load_with_flags(
            path,
            LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
        )
        .map(Library::from)
    };
    #[cfg(not(windows))]
    let loaded = unsafe { Library::new(path) };
    loaded.map_err(|error| {
        AgentError::new(
            ErrorCode::AgentUnavailable,
            format!(
                "Could not load voice shared library {}: {error}",
                path.display()
            ),
        )
    })
}

pub(super) fn symbol<T: Copy>(lib: &Library, name: &[u8]) -> Result<T> {
    let resolved = unsafe { lib.get::<T>(name) }.map_err(|error| {
        let label = String::from_utf8_lossy(name);
        AgentError::new(
            ErrorCode::AgentUnavailable,
            format!("Missing symbol {label} in voice library: {error}"),
        )
    })?;
    Ok(*resolved)
}
