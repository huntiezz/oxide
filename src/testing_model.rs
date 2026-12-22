use super::*;
pub(super) const MAX_ITEMS: usize = 8192;

pub(super) fn clip(input: &str, limit: usize) -> String {
    let mut output: String = input
        .chars()
        .filter(|ch| !ch.is_control() || matches!(ch, '\t' | '\n'))
        .take(limit)
        .collect();
    if input.len() > limit && input.chars().nth(limit).is_some() {
        output.push('…')
    }
    output
}

#[derive(Default, Debug, Deserialize, Clone, Copy, PartialEq, Eq)]
pub(super) enum Status {
    Queued,
    Running,
    Passed,
    Skipped,
    Failed,
    Errored,
    #[default]
    #[serde(other)]
    Unset,
}
impl Status {
    pub fn failed(self) -> bool {
        matches!(self, Self::Failed | Self::Errored)
    }
    pub fn active(self) -> bool {
        matches!(self, Self::Queued | Self::Running)
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Queued => "Queued",
            Self::Running => "Running",
            Self::Passed => "Passed",
            Self::Skipped => "Skipped",
            Self::Failed => "Failed",
            Self::Errored => "Errored",
            Self::Unset => "Not run",
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct Profile {
    pub key: u64,
    pub label: String,
    pub kind: u8,
    pub is_default: bool,
    pub tag: Option<String>,
    pub continuous: bool,
}
impl Profile {
    pub fn supports(&self, item: Option<&Item>) -> bool {
        self.tag
            .as_ref()
            .is_none_or(|tag| item.is_none_or(|test| test.tags.contains(tag)))
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct Item {
    pub key: u64,
    #[serde(skip)]
    pub fingerprint: u64,
    pub parent: Option<u64>,
    pub label: String,
    pub description: Option<String>,
    pub tags: Vec<String>,
    pub path: Option<PathBuf>,
    pub line: Option<usize>,
    pub column: Option<usize>,
    pub busy: bool,
    pub can_resolve: bool,
    pub status: Status,
    pub duration: Option<f64>,
    pub message: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct Controller {
    pub key: u64,
    pub id: String,
    pub label: String,
    pub extension: String,
    pub busy: bool,
    pub running: bool,
    pub can_refresh: bool,
    pub profiles: Vec<Profile>,
    pub items: Vec<Item>,
    #[serde(skip)]
    pub lookup: HashMap<u64, usize>,
    #[serde(skip)]
    pub children: HashMap<Option<u64>, Vec<u64>>,
}
impl Controller {
    pub fn prepare(&mut self) {
        self.profiles.truncate(128);
        self.label = clip(&self.label, 300);
        self.lookup.clear();
        self.children.clear();
        let mut keys = HashSet::new();
        self.items.retain(|test| keys.insert(test.key));
        for (i, test) in self.items.iter_mut().enumerate() {
            if test
                .parent
                .is_some_and(|id| id == test.key || !keys.contains(&id))
            {
                test.parent = None;
            }
            test.label = clip(&test.label, 1024).replace(['\t', '\n'], " ");
            if let Some(msg) = &mut test.message {
                *msg = clip(msg, 16 * 1024)
            }
            if let Some(desc) = &mut test.description {
                *desc = clip(desc, 1024)
            }
            test.duration = test.duration.filter(|n| n.is_finite() && *n >= 0.);
            self.lookup.insert(test.key, i);
            self.children.entry(test.parent).or_default().push(test.key);
        }
    }
    pub fn item(&self, key: u64) -> Option<&Item> {
        self.items.get(*self.lookup.get(&key)?)
    }
    pub fn item_mut(&mut self, key: u64) -> Option<&mut Item> {
        self.items.get_mut(*self.lookup.get(&key)?)
    }
    pub fn children_of(&self, parent: Option<u64>) -> &[u64] {
        self.children
            .get(&parent)
            .map(Vec::as_slice)
            .unwrap_or_default()
    }
    pub fn profile(&self, kind: u8, item: Option<&Item>) -> Option<&Profile> {
        self.profiles
            .iter()
            .filter(|profile| {
                profile.kind == kind
                    && (profile.supports(item)
                        || item.is_some_and(|t| !self.children_of(Some(t.key)).is_empty()))
            })
            .max_by_key(|profile| profile.is_default)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub(super) enum Source {
    Builtin(u64),
    Extension(u64),
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub(super) struct TestId {
    pub source: Source,
    pub item: Option<u64>,
}
impl TestId {
    pub fn new(source: Source, item: Option<u64>) -> Self {
        Self { source, item }
    }
}
#[derive(Debug, Clone)]
pub(super) enum Scope {
    All,
    File(PathBuf),
    Cursor(PathBuf, usize),
    Failed,
    Last,
    Item(TestId),
}
#[derive(Debug, Clone)]
pub(super) struct Request {
    pub scope: Scope,
    pub kind: u8,
    pub profile: Option<u64>,
    pub continuous: bool,
}
impl Request {
    pub fn new(scope: Scope, kind: u8) -> Self {
        Self {
            scope,
            kind,
            profile: None,
            continuous: false,
        }
    }
}
#[derive(Debug, Clone)]
pub(super) struct Row {
    pub id: TestId,
    pub depth: usize,
    pub label: String,
    pub description: String,
    pub status: Status,
    pub duration: Option<f64>,
    pub expandable: bool,
    pub open: bool,
    pub busy: bool,
}
#[derive(Debug, Default, Clone, Copy)]
pub(super) struct Totals {
    pub passed: usize,
    pub failed: usize,
    pub skipped: usize,
    pub active: usize,
    pub all: usize,
}
impl Totals {
    pub fn add(&mut self, status: Status) {
        self.all += 1;
        if status.failed() {
            self.failed += 1;
        }
        if status.active() {
            self.active += 1;
        }
        if status == Status::Passed {
            self.passed += 1;
        }
        if status == Status::Skipped {
            self.skipped += 1;
        }
    }
    pub fn completed(&self) -> usize {
        self.passed + self.failed + self.skipped
    }
}
impl Controller {
    pub fn location(&self, key: u64) -> Option<(&Path, usize, usize)> {
        let item = self.item(key)?;
        let mut current = item;
        for _ in 0..64 {
            if let Some(path) = &current.path {
                return Some((
                    path,
                    item.line.or(current.line).unwrap_or_default(),
                    item.column.unwrap_or_default(),
                ));
            }
            current = self.item(current.parent?)?;
        }
        None
    }
    pub fn in_group(&self, key: u64, group: u64) -> bool {
        let mut current = Some(key);
        for _ in 0..64 {
            let Some(id) = current else { return false };
            if id == group {
                return true;
            }
            current = self.item(id).and_then(|item| item.parent);
        }
        false
    }
    pub fn matching(&self, scope: &Scope) -> Vec<Option<u64>> {
        match scope {
            Scope::All => vec![None],
            Scope::File(path) => self
                .items
                .iter()
                .filter(|test| {
                    self.location(test.key)
                        .is_some_and(|(file, _, _)| file == path)
                        && !test.parent.is_some_and(|p| {
                            self.location(p).is_some_and(|(file, _, _)| file == path)
                        })
                })
                .map(|test| Some(test.key))
                .collect(),
            Scope::Cursor(path, line) => {
                let mut candidates = self.items.iter().filter_map(|test| {
                    let (file, row, _) = self.location(test.key)?;
                    (file == path && row <= *line && test.line.is_some()).then_some((
                        row,
                        self.children_of(Some(test.key)).is_empty(),
                        test.key,
                    ))
                });
                candidates
                    .by_ref()
                    .max()
                    .map(|(_, _, id)| vec![Some(id)])
                    .unwrap_or_default()
            }
            Scope::Failed => self
                .items
                .iter()
                .filter(|test| test.status.failed() && self.children_of(Some(test.key)).is_empty())
                .map(|test| Some(test.key))
                .collect(),
            _ => Vec::new(),
        }
    }
}

impl Controller {
    /// Prefer a single request preserving the selected suite or file. Where
    /// profiles require different TestTags, address each covered leaf through
    /// its own default profile and never silently broaden the selection.
    pub fn run_groups(&self, request: &Request, items: &[u64]) -> Vec<(u64, Vec<u64>)> {
        let profiles = self
            .profiles
            .iter()
            .filter(|profile| {
                profile.kind == request.kind
                    && request.profile.is_none_or(|key| profile.key == key)
                    && (!request.continuous || profile.continuous)
            })
            .collect::<Vec<_>>();
        let select = |selected: &[u64]| {
            profiles
                .iter()
                .filter(|profile| selected.iter().all(|&id| profile.supports(self.item(id))))
                .max_by_key(|profile| profile.is_default)
                .map(|p| p.key)
        };
        if let Some(key) = select(items) {
            return vec![(key, items.to_vec())];
        }
        if profiles.is_empty() {
            return Vec::new();
        }
        let mut seen = HashSet::new();
        let mut pending = VecDeque::from(items.to_vec());
        let mut groups = Vec::<(u64, Vec<u64>)>::new();
        while let Some(id) = pending.pop_front() {
            if !seen.insert(id) {
                continue;
            }
            if let Some(key) = select(&[id]) {
                if let Some((_, bucket)) = groups.iter_mut().find(|(k, _)| *k == key) {
                    bucket.push(id)
                } else {
                    groups.push((key, vec![id]));
                }
            } else {
                let children = self.children_of(Some(id));
                if children.is_empty() {
                    return Vec::new();
                }
                pending.extend(children);
            }
        }
        groups
    }
}
