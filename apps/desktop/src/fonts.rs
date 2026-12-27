pub(crate) fn family_names() -> Result<Vec<String>, String> {
    Ok(clean_names(platform_family_names()?))
}

// A picker value must survive assets::fonts as one unchanged family.
fn usable_family_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name.trim().trim_matches(['\'', '"']) == name
        && !name.chars().any(|c| c.is_control() || ",;{}".contains(c))
}

fn clean_names(mut names: Vec<String>) -> Vec<String> {
    names.retain(|name| usable_family_name(name) && !name.starts_with(['.', '@']));
    names.sort_unstable();
    names.dedup();
    names
}

#[cfg(target_os = "windows")]
pub(crate) fn native_families() -> Result<(Vec<String>, Vec<String>), String> {
    let (all, mono) = windows_families(true)?;
    Ok((clean_names(all), clean_names(mono)))
}

#[cfg(target_os = "windows")]
pub(crate) fn native_family_available(name: &str, mono: bool) -> bool {
    use windows::{
        Win32::Graphics::DirectWrite::*,
        core::{BOOL, Interface, PCWSTR},
    };
    if !usable_family_name(name) {
        return false;
    }
    let available = || -> windows::core::Result<bool> {
        unsafe {
            let factory: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let mut collection = None;
            factory.GetSystemFontCollection(&mut collection, false)?;
            let Some(collection) = collection else {
                return Ok(false);
            };
            let mut index = 0;
            let mut exists = BOOL(0);
            let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
            collection.FindFamilyName(PCWSTR(name.as_ptr()), &mut index, &mut exists)?;
            if !exists.as_bool() {
                return Ok(false);
            }
            if !mono {
                return Ok(true);
            }
            let font = collection
                .GetFontFamily(index)?
                .GetFirstMatchingFont(
                    DWRITE_FONT_WEIGHT_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    DWRITE_FONT_STYLE_NORMAL,
                )?
                .cast::<IDWriteFont1>()?;
            Ok(font.IsMonospacedFont().as_bool())
        }
    };
    available().unwrap_or(false)
}

#[cfg(target_os = "macos")]
fn platform_family_names() -> Result<Vec<String>, String> {
    use objc2_core_foundation::{CFArray, CFRetained, CFString};
    use objc2_core_text::CTFontManagerCopyAvailableFontFamilyNames;

    // SAFETY: CoreText documents the returned array as containing only CFStrings.
    let families = unsafe {
        CFRetained::cast_unchecked::<CFArray<CFString>>(CTFontManagerCopyAvailableFontFamilyNames())
    };
    Ok(families.iter().map(|name| name.to_string()).collect())
}

#[cfg(target_os = "windows")]
fn platform_family_names() -> Result<Vec<String>, String> {
    Ok(windows_families(false)?.0)
}

#[cfg(target_os = "windows")]
fn windows_families(include_mono: bool) -> Result<(Vec<String>, Vec<String>), String> {
    use windows::Win32::Globalization::GetUserDefaultLocaleName;
    use windows::Win32::Graphics::DirectWrite::{
        DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
        DWRITE_FONT_WEIGHT_NORMAL, DWriteCreateFactory, IDWriteFactory, IDWriteFont1,
        IDWriteFontCollection,
    };
    use windows::core::Interface;

    unsafe {
        let mut locale_buf = [0u16; 85];
        let locale_len = GetUserDefaultLocaleName(&mut locale_buf);
        let user_locale = (locale_len > 1).then(|| &locale_buf[..locale_len as usize]);

        let factory: IDWriteFactory =
            DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).map_err(|error| error.to_string())?;
        let mut collection: Option<IDWriteFontCollection> = None;
        factory
            .GetSystemFontCollection(&mut collection, false)
            .map_err(|error| error.to_string())?;
        let collection = collection.ok_or("DirectWrite returned no system font collection")?;

        let count = collection.GetFontFamilyCount();
        let mut out = Vec::with_capacity(count as usize);
        let mut mono = Vec::new();
        for index in 0..count {
            let Ok(family) = collection.GetFontFamily(index) else {
                continue;
            };
            let Ok(names) = family.GetFamilyNames() else {
                continue;
            };
            let names = localized_names(&names, user_locale);
            if include_mono
                && family
                    .GetFirstMatchingFont(
                        DWRITE_FONT_WEIGHT_NORMAL,
                        DWRITE_FONT_STRETCH_NORMAL,
                        DWRITE_FONT_STYLE_NORMAL,
                    )
                    .and_then(|font| font.cast::<IDWriteFont1>())
                    .is_ok_and(|font| font.IsMonospacedFont().as_bool())
            {
                mono.extend(names.iter().cloned());
            }
            out.extend(names);
        }
        Ok((out, mono))
    }
}

#[cfg(target_os = "windows")]
unsafe fn localized_names(
    names: &windows::Win32::Graphics::DirectWrite::IDWriteLocalizedStrings,
    user_locale: Option<&[u16]>,
) -> Vec<String> {
    use windows::core::{BOOL, PCWSTR, w};

    let mut result = Vec::new();
    unsafe {
        if names.GetCount() == 0 {
            return result;
        }
        unsafe fn push_index(
            names: &windows::Win32::Graphics::DirectWrite::IDWriteLocalizedStrings,
            result: &mut Vec<String>,
            idx: u32,
        ) {
            let Ok(len) = (unsafe { names.GetStringLength(idx) }) else {
                return;
            };
            let len = len as usize;
            let mut buffer = vec![0u16; len + 1];
            if unsafe { names.GetString(idx, &mut buffer) }.is_ok() {
                let s = String::from_utf16_lossy(&buffer[..len]);
                if !result.contains(&s) {
                    result.push(s);
                }
            }
        }

        let mut local_idx = 0;
        if let Some(loc) = user_locale {
            let mut exists = BOOL(0);
            if names
                .FindLocaleName(PCWSTR(loc.as_ptr()), &mut local_idx, &mut exists)
                .is_ok()
                && exists.as_bool()
            {
                push_index(names, &mut result, local_idx);
            }
        }
        let mut en_idx = 0;
        let mut en_exists = BOOL(0);
        if names
            .FindLocaleName(w!("en-us"), &mut en_idx, &mut en_exists)
            .is_ok()
            && en_exists.as_bool()
            && (result.is_empty() || en_idx != local_idx)
        {
            push_index(names, &mut result, en_idx);
        }
        if result.is_empty() {
            push_index(names, &mut result, 0);
        }
    }
    result
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn platform_family_names() -> Result<Vec<String>, String> {
    use std::io::Read;
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    let mut command = Command::new("fc-list");
    #[cfg(target_os = "linux")]
    arco_agent_api::process::remove_appimage_environment(&mut command);
    command.process_group(0);
    let mut child = command
        .args(["--format", "%{family[0]}\\n"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| error.to_string())?;

    let pid = child.id();
    let stdout = child.stdout.take().ok_or("Missing fc-list stdout")?;
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout.take(1_048_576).read_to_end(&mut buf);
        let _ = tx.send(buf);
    });

    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match child.try_wait().map_err(|error| error.to_string())? {
            Some(status) => {
                if !status.success() {
                    kill_group(&mut child, pid);
                    return Err(format!("fc-list exited with {status}"));
                }
                let remaining = deadline.saturating_duration_since(Instant::now());
                let Ok(output) = rx.recv_timeout(remaining) else {
                    kill_group(&mut child, pid);
                    return Err("fc-list output timed out".into());
                };
                return Ok(String::from_utf8_lossy(&output)
                    .lines()
                    .map(str::to_owned)
                    .collect());
            }
            None if Instant::now() >= deadline => {
                kill_group(&mut child, pid);
                return Err("fc-list timed out".into());
            }
            None => std::thread::sleep(Duration::from_millis(25)),
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn kill_group(child: &mut std::process::Child, pid: u32) {
    if let Ok(pgid) = i32::try_from(pid) {
        unsafe {
            libc::kill(-pgid, libc::SIGKILL);
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listed_families_survive_the_font_preference_parser() {
        let limit = "字".repeat(42) + "ab";
        let names = clean_names(vec![
            limit.clone(),
            "字".repeat(43),
            "One,Two".into(),
            "\"Quoted\"".into(),
            "Padded ".into(),
            "Bad;Name".into(),
            "Bad\0Name".into(),
            "O'Brien".into(),
        ]);
        assert_eq!(names, ["O'Brien".to_owned(), limit]);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn native_code_fonts_are_installed_fixed_pitch_families() {
        let (all, mono) = native_families().unwrap();
        assert!(!all.is_empty());
        assert!(!mono.is_empty());
        assert!(mono.windows(2).all(|pair| pair[0] < pair[1]));
        assert!(mono.iter().all(|name| all.binary_search(name).is_ok()));
        if all.iter().any(|name| name == "Consolas") {
            assert!(mono.iter().any(|name| name == "Consolas"));
            assert!(native_family_available("Consolas", true));
        }
        assert!(!mono.iter().any(|name| name == "Arial"));
        assert!(!native_family_available("Arial", true));
        assert!(!native_family_available(
            "not-an-installed-arco-font",
            false
        ));
        assert!(!native_family_available("Arial; font-size: 50px", false));
    }

    #[test]
    fn enumerates_non_empty_sorted_font_families() {
        let Ok(names) = family_names() else {
            // Headless Linux containers without fontconfig may legitimately lack fc-list.
            return;
        };
        assert!(!names.is_empty());
        assert!(names.windows(2).all(|pair| pair[0] < pair[1]));
        assert!(
            names
                .iter()
                .all(|name| !name.starts_with('.') && !name.starts_with('@'))
        );
    }
}
