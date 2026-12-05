//! `.chefignore` / `chefignore` pattern matching.
//!
//! Patterns are matched against the cookbook-relative path. A pattern without
//! a slash matches any path component; a pattern with a slash matches the full
//! path or an ancestor directory, so a directory pattern ignores everything
//! below it. `!` negates a pattern and the last matching pattern wins.

use std::path::Path;

#[derive(Debug)]
pub struct Chefignore {
    patterns: Vec<Pattern>,
}

#[derive(Debug)]
struct Pattern {
    glob: String,
    negated: bool,
}

impl Chefignore {
    pub fn from_dir(directory: &Path) -> Self {
        let path = [directory.join(".chefignore"), directory.join("chefignore")]
            .into_iter()
            .find(|path| path.is_file())
            .or_else(|| {
                directory.ancestors().skip(1).find_map(|ancestor| {
                    let candidate = ancestor.join("chefignore");
                    candidate.is_file().then_some(candidate)
                })
            });
        let mut patterns = Vec::new();
        if let Some(path) = path {
            if let Ok(text) = std::fs::read_to_string(path) {
                for line in text.lines() {
                    let line = line.trim();
                    if line.is_empty() || line.starts_with('#') {
                        continue;
                    }
                    let (negated, pattern) = match line.strip_prefix('!') {
                        Some(pattern) => (true, pattern),
                        None => (false, line),
                    };
                    let glob = pattern.trim_start_matches('/').trim_end_matches('/');
                    if !glob.is_empty() {
                        patterns.push(Pattern {
                            glob: glob.to_string(),
                            negated,
                        });
                    }
                }
            }
        }
        Self { patterns }
    }

    pub fn ignored(&self, relative: &Path) -> bool {
        let path = relative.to_string_lossy().replace('\\', "/");
        let mut ignored = false;
        for pattern in &self.patterns {
            if pattern.matches(&path) {
                ignored = !pattern.negated;
            }
        }
        ignored
    }
}

impl Pattern {
    fn matches(&self, path: &str) -> bool {
        if self.glob.contains('/') {
            let mut candidate = path;
            loop {
                if glob(&self.glob, candidate) {
                    return true;
                }
                match candidate.rfind('/') {
                    Some(index) => candidate = &candidate[..index],
                    None => return false,
                }
            }
        }
        path.split('/').any(|component| glob(&self.glob, component))
    }
}

fn glob(pattern: &str, text: &str) -> bool {
    glob_bytes(pattern.as_bytes(), text.as_bytes())
}

fn glob_bytes(pattern: &[u8], text: &[u8]) -> bool {
    if pattern.is_empty() {
        return text.is_empty();
    }
    match pattern[0] {
        b'*' => {
            for index in 0..=text.len() {
                if glob_bytes(&pattern[1..], &text[index..]) {
                    return true;
                }
            }
            false
        }
        b'?' => !text.is_empty() && glob_bytes(&pattern[1..], &text[1..]),
        b'\\' if pattern.len() > 1 => {
            !text.is_empty() && text[0] == pattern[1] && glob_bytes(&pattern[2..], &text[1..])
        }
        byte => !text.is_empty() && text[0] == byte && glob_bytes(&pattern[1..], &text[1..]),
    }
}
