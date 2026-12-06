//! Validation for every name that can end up in a filesystem path or URL.

/// Namespace reserved for repositories without an owner segment.
pub const SHARED_NAMESPACE: &str = "shared";

/// Branch names: one path component, conservative charset, no dot-files.
pub fn is_valid_branch(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 100
        && !name.starts_with('.')
        && !name.contains("..")
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn is_valid_segment(seg: &str) -> bool {
    !seg.is_empty()
        && seg.len() <= 100
        && !seg.starts_with('.')
        && seg.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

/// `owner/repo` (or a bare owner-less `repo`). No segment may start with a
/// dot, which rules out `.` and `..`.
pub fn is_valid_repo_name(name: &str) -> bool {
    let parts: Vec<&str> = name.split('/').collect();
    match parts.as_slice() {
        [repo] => is_valid_segment(repo),
        [owner, repo] => *owner != SHARED_NAMESPACE && is_valid_segment(owner) && is_valid_segment(repo),
        _ => false,
    }
}

/// The namespace an email address owns: the lowercased local part.
pub fn namespace_of(email: &str) -> String {
    email.split('@').next().unwrap_or(email).to_ascii_lowercase()
}

/// Plain ASCII `local@domain`, nothing that could smuggle a path or header.
pub fn is_valid_email(email: &str) -> bool {
    let Some((local, domain)) = email.split_once('@') else { return false };
    !local.is_empty()
        && !domain.is_empty()
        && !domain.contains('@')
        && email.len() <= 254
        && (domain.contains('.') || domain == "localhost")
        && is_valid_segment(local)
        && local.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'+'))
        && domain.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn traversal_is_rejected() {
        for bad in ["", "../x", "..", "a/b", ".hidden", "a\\b", "../../../../etc/passwd"] {
            assert!(!is_valid_branch(bad), "{bad}");
        }
        for bad in ["a/b/c", "../x", "alice/..", "alice/.git", "/abs", "shared/x", ""] {
            assert!(!is_valid_repo_name(bad), "{bad}");
        }
        assert!(is_valid_repo_name("first.last/project"));
    }

    #[test]
    fn emails() {
        assert!(is_valid_email("alice@corp.com"));
        assert!(is_valid_email("me@localhost"));
        assert!(!is_valid_email("alice"));
        assert!(!is_valid_email("a@b@c.com"));
        assert!(!is_valid_email("../x@corp.com"));
        assert!(!is_valid_email("al ice@corp.com"));
        assert_eq!(namespace_of("Alice@Corp.com"), "alice");
    }
}
