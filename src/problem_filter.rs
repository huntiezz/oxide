//! Match diagnostic sources, file globs and free-text Problems queries.
//! Compile the filter once per edit rather than once per row per frame.
use ignore::overrides::{Override, OverrideBuilder};
use regex::Regex;
use std::{path::Path, sync::LazyLock};

#[derive(Default)]
pub(super) struct Filter {
    original: String,
    sources: Vec<String>,
    exclude_sources: Vec<String>,
    paths: Option<Override>,
    words: Vec<String>,
    exclude_words: Vec<String>,
}

fn parts(input: &str) -> impl Iterator<Item = &str> {
    let mut depth = 0usize;
    input
        .split(move |c| {
            match c {
                '{' | '[' => depth += 1,
                '}' | ']' => depth = depth.saturating_sub(1),
                ',' if depth == 0 => return true,
                _ => {}
            }
            false
        })
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

impl Filter {
    pub(super) fn update(&mut self, input: &str) {
        if self.original != input {
            *self = Self::parse(input);
        }
    }

    fn parse(input: &str) -> Self {
        static SOURCE: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r#"(?i)(!)?@source:("[^"]*"|[^\s,]+)"#).unwrap());
        let mut result = Self {
            original: input.into(),
            ..Self::default()
        };
        for captures in SOURCE.captures_iter(input) {
            let name = captures[2].trim_matches('"').trim().to_lowercase();
            if name.is_empty() {
                continue;
            }
            if captures.get(1).is_some() {
                result.exclude_sources.push(name);
            } else {
                result.sources.push(name);
            }
        }
        let text = SOURCE.replace_all(input, "");
        let mut paths = OverrideBuilder::new("");
        let _ = paths.case_insensitive(true);
        let mut paths_added = false;
        let mut globs = Vec::new();
        for part in parts(&text) {
            let negative = part.starts_with('!');
            let term = part.trim_start_matches('!').trim();
            if term.is_empty() {
                continue;
            }
            if term.starts_with('.') || term.contains(['*', '?', '/', '\\', '{', '[']) {
                let pattern = term.replace('\\', "/");
                let mut pattern = pattern
                    .trim_start_matches("./")
                    .trim_end_matches('/')
                    .to_owned();
                if pattern.starts_with('.') {
                    pattern.insert(0, '*');
                }
                if !pattern.is_empty() {
                    globs.push((negative, pattern));
                    continue;
                }
            }
            if negative {
                result.exclude_words.push(term.to_lowercase());
            } else {
                result.words.push(term.to_lowercase());
            }
        }
        // Exclusions win even when the user types a later positive glob.
        globs.sort_by_key(|(negative, _)| *negative);
        for (negative, pattern) in globs {
            let prefix = if negative { "!" } else { "" };
            let pattern = pattern.trim_start_matches('/');
            let recursive = if pattern.starts_with("**/") {
                ""
            } else {
                "**/"
            };
            let filter = format!("{prefix}{recursive}{pattern}");
            if paths.add(&filter).is_ok() {
                paths_added = true;
                if !pattern.ends_with("/**") {
                    let _ = paths.add(&format!("{filter}/**"));
                }
            } else {
                let words = if negative {
                    &mut result.exclude_words
                } else {
                    &mut result.words
                };
                words.push(pattern.to_lowercase());
            }
        }
        if paths_added {
            result.paths = paths.build().ok();
        }
        result
    }

    pub(super) fn file(&self, path: &Path) -> bool {
        !self
            .paths
            .as_ref()
            .is_some_and(|paths| paths.matched(path, false).is_ignore())
    }

    pub(super) fn matches(&self, file: &str, source: &str, message: &str) -> bool {
        if !self.sources.is_empty() || !self.exclude_sources.is_empty() {
            let source = source.to_lowercase();
            if self.exclude_sources.contains(&source)
                || (!self.sources.is_empty() && !self.sources.contains(&source))
            {
                return false;
            }
        }
        if self.words.is_empty() && self.exclude_words.is_empty() {
            return true;
        }
        let lower = format!("{file}\n{source}\n{message}").to_lowercase();
        let has = |word: &String| lower.contains(word);
        !self.exclude_words.iter().any(has) && (self.words.is_empty() || self.words.iter().any(has))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn source_filters_support_quotes_multiple_names_and_vetoes() {
        let f = Filter::parse(r#"@source:ts @source:"Code Analysis" !@source:TS issue"#);
        assert!(f.matches("demo.rs", "code analysis", "ISSUE here"));
        assert!(!f.matches("demo.rs", "Code Analysis", "other"));
        assert!(!f.matches("demo.ts", "ts", "Issue"));
        assert!(!f.matches("issue.rs", "", ""));
        let mut f = Filter::parse("!@source:ts");
        assert!(f.matches("demo.txt", "", ""));
        f.update("");
        assert!(f.matches("demo.ts", "ts", ""));
    }
    #[test]
    fn include_globs_exclusions_and_message_text_compose() {
        let f = Filter::parse("!**/node_modules/**, **/*.{ts,tsx}, Warning, !deprecated");
        assert!(f.file(Path::new("app/src/Main.TSX")));
        assert!(f.file(Path::new("src/x.ts")));
        assert!(!f.file(Path::new("node_modules/foo/a.ts")));
        assert!(!f.file(Path::new("other.rs")));
        assert!(f.matches("x.ts", "ts", "Warning"));
        assert!(!f.matches("x.ts", "ts", "Warning deprecated"));
        assert!(Filter::parse(".js").file(Path::new("index.js")));
        assert!(!Filter::parse(".js").file(Path::new("index.ts")));
    }
}
