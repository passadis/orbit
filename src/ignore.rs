//! `.orbignore` support.
//!
//! Deliberately small, gitignore-flavoured rules, one per line:
//!   name        any file or directory called `name`, at any depth
//!   dir/        same, but only directories
//!   *.ext       any file whose name ends in `.ext`
//!   /path/x     a path relative to the repository root
//!   # comment   ignored; blank lines too
//! `.orb` and `.git` are always ignored.

use std::path::Path;

#[derive(Debug, Default)]
pub struct Ignore {
    names: Vec<String>,
    dir_names: Vec<String>,
    suffixes: Vec<String>,
    anchored: Vec<String>,
}

impl Ignore {
    pub fn load() -> Self {
        let text = std::fs::read_to_string(".orbignore").unwrap_or_default();
        Self::parse(&text)
    }

    pub fn parse(text: &str) -> Self {
        let mut ig = Ignore::default();
        for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
            if let Some(rest) = line.strip_prefix('/') {
                ig.anchored.push(rest.trim_end_matches('/').to_string());
            } else if let Some(ext) = line.strip_prefix('*') {
                ig.suffixes.push(ext.to_string());
            } else if let Some(dir) = line.strip_suffix('/') {
                ig.dir_names.push(dir.to_string());
            } else {
                ig.names.push(line.to_string());
            }
        }
        ig
    }

    /// `rel_path` uses `/` separators and is relative to the repository root.
    pub fn is_ignored(&self, rel_path: &str, is_dir: bool) -> bool {
        let name = Path::new(rel_path).file_name().and_then(|n| n.to_str()).unwrap_or(rel_path);
        name == ".orb"
            || name == ".git"
            || self.names.iter().any(|n| n == name)
            || (is_dir && self.dir_names.iter().any(|n| n == name))
            || (!is_dir && self.suffixes.iter().any(|s| name.ends_with(s.as_str())))
            || self.anchored.iter().any(|a| rel_path == a || rel_path.starts_with(&format!("{}/", a)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules() {
        let ig = Ignore::parse("# c\ntarget/\n*.log\n.env\n/docs/build\n");
        assert!(ig.is_ignored("target", true));
        assert!(!ig.is_ignored("target", false));
        assert!(ig.is_ignored("a/b/x.log", false));
        assert!(ig.is_ignored("sub/.env", false));
        assert!(ig.is_ignored("docs/build/x.html", false));
        assert!(!ig.is_ignored("src/docs/build", true));
        assert!(ig.is_ignored(".git", true));
        assert!(!ig.is_ignored("src/main.rs", false));
    }
}
