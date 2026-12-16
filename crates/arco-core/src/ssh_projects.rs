//! Recognize offline paths saved by the old SSHFS preview without probing a network drive.
const PREFIX: &str = r"\\localhost\ArcoSSH-";
pub(crate) fn project(path: &str) -> Option<(String, bool)> {
    let root = path.strip_prefix(PREFIX)?.trim_end_matches('\\');
    let (id, label) = root.split_once('-')?;
    if id.len() != 16 || !id.bytes().all(|c| c.is_ascii_hexdigit()) || label.contains('\\') {
        return None;
    }
    Some((label.replacen('+', " · ", 1), false))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn disconnected_root_is_offline() {
        assert_eq!(
            project(r"\\localhost\ArcoSSH-1234567890abcdef-vm+repo\"),
            Some(("vm · repo".into(), false))
        );
        assert!(project(r"C:\work").is_none());
        assert!(project(r"\\localhost\other").is_none());
    }
}
