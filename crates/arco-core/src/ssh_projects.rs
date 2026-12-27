//! Recognize offline paths saved by the old SSHFS preview without probing a network drive.
const PREFIX: &str = r"localhost\ArcoSSH-";

pub(crate) fn project(path: &str) -> Option<(String, bool)> {
    let (prefix, root) = path.strip_prefix(r"\\")?.split_at_checked(PREFIX.len())?;
    if !prefix.eq_ignore_ascii_case(PREFIX) {
        return None;
    }
    let (id, label) = root.trim_end_matches(['\\', '/']).split_once('-')?;
    if id.len() != 16 || !id.bytes().all(|c| c.is_ascii_hexdigit()) || label.contains(['\\', '/']) {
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

    #[test]
    fn unc_prefix_ignores_case_but_preserves_the_label() {
        assert_eq!(
            project(r"\\LOCALHOST\arcossh-1234567890ABCDEF-VM+Repo+One/"),
            Some(("VM · Repo+One".into(), false))
        );
        assert!(project(r"\\otherhost\ArcoSSH-1234567890abcdef-VM+Repo").is_none());
        assert!(project(r"\\LOCALHOST\ArcoSSH-1234567890abcdef-VM+Repo\src").is_none());
        assert!(project(r"\\localhost\ArcoSSH-1234567890abcdef-VM+Repo/src").is_none());
    }
}
