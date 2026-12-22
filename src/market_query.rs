//! Parse the search field before dispatching any Open VSX request. Keep
//! all local filters on device, including while a user is typing them.
use super::*;

pub const CATEGORIES: &[&str] = &[
    "AI",
    "Azure",
    "Chat",
    "Data Science",
    "Debuggers",
    "Education",
    "Extension Packs",
    "Formatters",
    "Keymaps",
    "Language Packs",
    "Linters",
    "Machine Learning",
    "Notebooks",
    "Programming Languages",
    "SCM Providers",
    "Snippets",
    "Testing",
    "Themes",
    "Visualization",
    "Other",
];

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sort {
    #[default]
    Relevance,
    Downloads,
    Rating,
    Published,
}
impl Sort {
    pub const OPTIONS: &[(Self, &str, &str)] = &[
        (Self::Relevance, "Relevance", ""),
        (Self::Downloads, "Install Count", "@sort:installs"),
        (Self::Rating, "Rating", "@sort:rating"),
        (Self::Published, "Updated Date", "@sort:updateDate"),
    ];
    pub fn key(self, empty: bool) -> &'static str {
        match self {
            Self::Relevance if !empty => "relevance",
            Self::Downloads | Self::Relevance => "downloadCount",
            Self::Rating => "rating",
            Self::Published => "timestamp",
        }
    }
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    #[default]
    Market,
    Installed,
    Enabled,
    Disabled,
    Owned,
    Imported,
}
impl Scope {
    pub const OPTIONS: &[(Self, &str, &str)] = &[
        (Self::Market, "Open VSX", ""),
        (Self::Installed, "Installed", "@installed"),
        (Self::Enabled, "Enabled", "@enabled"),
        (Self::Disabled, "Disabled", "@disabled"),
        (Self::Owned, "Installed in Oxide", "@oxide"),
        (Self::Imported, "From VS Code", "@vscode"),
    ];
    pub fn title(self) -> &'static str {
        Self::OPTIONS
            .iter()
            .find(|(value, ..)| *value == self)
            .map_or("Installed", |(_, label, _)| label)
    }
}
#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub struct Query {
    pub term: String,
    pub scope: Scope,
    pub category: Option<&'static str>,
    pub sort: Sort,
    pub exact: Option<String>,
    pub error: Option<&'static str>,
}
pub(super) fn valid_id(id: &str) -> bool {
    id.split_once('.').is_some_and(|(publisher, slug)| {
        packages::identifier(publisher) && packages::identifier(slug)
    })
}

fn words(raw: &str) -> (Vec<String>, bool) {
    let mut list = Vec::new();
    let mut token = String::new();
    let mut quote = None;
    for ch in raw.chars() {
        if Some(ch) == quote {
            quote = None;
        } else if quote.is_none() && (ch == '"' || ch == '\'' && token.ends_with(':')) {
            quote = Some(ch);
        } else if quote.is_none() && ch.is_whitespace() {
            if !token.is_empty() {
                list.push(std::mem::take(&mut token));
            }
        } else {
            token.push(ch);
        }
    }
    if !token.is_empty() {
        list.push(token);
    }
    (list, quote.is_some())
}
impl Query {
    pub fn parse(raw: &str) -> Self {
        let mut query = Self::default();
        if raw.len() > 1024 {
            query.error = Some("Use a shorter extension search.");
            return query;
        }
        let (words, incomplete) = words(raw);
        if incomplete {
            query.error = Some("Finish the quoted search term.");
        }
        let mut terms = Vec::new();
        for word in words {
            let lower = word.to_ascii_lowercase();
            if let Some((scope, ..)) = Scope::OPTIONS
                .iter()
                .find(|(_, _, s)| !s.is_empty() && *s == lower)
            {
                query.scope = *scope;
            } else if let Some(category) = lower
                .strip_prefix("category:")
                .or_else(|| lower.strip_prefix("@category:"))
            {
                if let Some(name) = CATEGORIES.iter().find(|s| s.eq_ignore_ascii_case(category)) {
                    query.category = Some(name);
                } else {
                    query.error = Some("Choose a category from the filter menu.");
                }
            } else if let Some(id) = lower.strip_prefix("@id:") {
                if valid_id(id) {
                    query.exact = Some(id.into());
                } else {
                    query.error = Some("Use @id:publisher.extension for an exact match.");
                }
            } else if let Some((sort, ..)) = Sort::OPTIONS
                .iter()
                .find(|(_, _, s)| !s.is_empty() && s.eq_ignore_ascii_case(&lower))
            {
                query.sort = *sort;
            } else if lower == "@popular" {
                query.sort = Sort::Downloads;
            } else if lower == "@recentlypublished" {
                query.sort = Sort::Published;
            } else if lower.starts_with('@') {
                query.error = Some("Choose a supported filter or sort order.");
            } else if let Some(tag) = lower.strip_prefix("tag:") {
                terms.push(tag.into());
            } else {
                terms.push(word);
            }
        }
        query.term = terms.join(" ");
        query
    }
    pub fn local(&self) -> bool {
        self.scope != Scope::Market
    }
    pub fn matches(&self, p: &Package) -> bool {
        if self.exact.as_ref().is_some_and(|id| id != &p.id) {
            return false;
        }
        if self.category.is_some_and(|category| {
            !p.categories
                .iter()
                .any(|c| c.eq_ignore_ascii_case(category))
        }) {
            return false;
        }
        let allowed = match self.scope {
            Scope::Installed | Scope::Market => true,
            Scope::Enabled => p.enabled,
            Scope::Disabled => !p.enabled,
            Scope::Owned => p.owned,
            Scope::Imported => !p.owned,
        };
        if !allowed || self.term.is_empty() {
            return allowed;
        }
        let searchable = format!(
            "{} {} {} {} {} {}",
            p.id,
            p.name,
            p.description,
            p.categories.join(" "),
            p.tags.join(" "),
            p.languages.join(" ")
        )
        .to_lowercase();
        self.term
            .split_whitespace()
            .all(|word| searchable.contains(&word.to_lowercase()))
    }
    pub fn field(&self) -> String {
        let mut pieces = Vec::new();
        if let Some((_, _, s)) = Scope::OPTIONS
            .iter()
            .find(|(scope, _, _)| *scope == self.scope && self.local())
        {
            pieces.push((*s).to_string());
        }
        if let Some(id) = &self.exact {
            pieces.push(format!("@id:{id}"));
        }
        if let Some(c) = self.category {
            pieces.push(if c.contains(' ') {
                format!("category:\"{c}\"")
            } else {
                format!("category:{c}")
            });
        }
        if !self.local()
            && self.sort != Sort::Relevance
            && let Some((_, _, s)) = Sort::OPTIONS.iter().find(|(sort, ..)| *sort == self.sort)
        {
            pieces.push((*s).into());
        }
        if !self.term.is_empty() {
            pieces.push(self.term.clone());
        }
        pieces.join(" ")
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recognized_filters_are_separate_from_search_and_never_relax_local_scope() {
        let query =
            Query::parse("  @installed  category:\"Programming Languages\" lua @sort:rating  ");
        assert!(query.local());
        assert_eq!(query.term, "lua");
        assert_eq!(query.category, Some("Programming Languages"));
        assert_eq!(query.sort, Sort::Rating);
        assert!(Query::parse(&query.field()).local());
        assert!(Query::parse("@o").error.is_some());
        assert!(Query::parse("@installed @unknown").local());
        assert_eq!(
            Query::parse("@id:PKief.material-icon-theme")
                .exact
                .as_deref(),
            Some("pkief.material-icon-theme")
        );
        for bad in [
            "@id:../../foo.bar",
            "@id:example",
            "@id:foo.zz?x",
            "@id:.foo",
            "@id:",
            "category:\"Themes",
        ] {
            assert!(Query::parse(bad).error.is_some(), "{bad}");
        }
    }
    #[test]
    fn query_roundtrip_includes_quoted_categories_and_sort_options() {
        for c in CATEGORIES {
            for (sort, ..) in Sort::OPTIONS {
                let q = Query {
                    term: "type script".into(),
                    category: Some(c),
                    sort: *sort,
                    ..Default::default()
                };
                assert_eq!(Query::parse(&q.field()), q);
            }
        }
        let query = Query::parse("@popular");
        assert_eq!(query.sort, Sort::Downloads);
        assert_eq!(Query::parse("my tool").sort.key(false), "relevance");
    }
}
