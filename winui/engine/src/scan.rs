use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    fs::{self, File, OpenOptions},
    io::Read,
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Component, Path, PathBuf, Prefix},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Storage::FileSystem::*,
    System::SystemServices::{IO_REPARSE_TAG_CLOUD, IO_REPARSE_TAG_CLOUD_MASK},
};

const SIDES: [&str; 3] = ["Left", "Right", "Third"];
const PAIRS: [[usize; 2]; 3] = [[0, 1], [0, 2], [1, 2]];
const LIMIT: usize = 200_000;
pub const PREVIEW_LIMIT: u64 = 32 << 20;

#[derive(Clone, Default)]
pub struct Progress {
    pub cancelled: Arc<AtomicBool>,
    pub label: Arc<Mutex<String>>,
    last: Option<Instant>,
}

impl Progress {
    pub fn check(&self) -> Result<()> {
        ensure!(
            !self.cancelled.load(Ordering::Relaxed),
            "Comparison cancelled."
        );
        Ok(())
    }

    fn step(&mut self, side: usize, path: &Path) -> Result<()> {
        self.check()?;
        if self
            .last
            .is_none_or(|t| t.elapsed() >= Duration::from_millis(100))
        {
            self.last = Some(Instant::now());
            if let Ok(mut label) = self.label.lock() {
                *label = format!("{} · {}", SIDES[side], path.display());
            }
        }
        Ok(())
    }
}

#[derive(Clone, PartialEq, Eq)]
enum Item {
    File(u64, blake3::Hash),
    Folder,
    Unknown(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Same,
    Changed,
    Conflict,
    Type,
    Only(usize),
    Missing(usize),
    Partial,
    Unknown,
}

impl State {
    fn label(self) -> &'static str {
        match self {
            Self::Same => "Same",
            Self::Changed => "Changed",
            Self::Conflict => "Conflict",
            Self::Type => "Type conflict",
            Self::Only(i) => ["Left only", "Right only", "Third only"][i],
            Self::Missing(i) => ["No left", "No right", "No third"][i],
            Self::Partial => "Missing + unknown",
            Self::Unknown => "Unknown",
        }
    }

    fn different(self) -> bool {
        !matches!(self, Self::Same | Self::Unknown)
    }
    fn conflict(self) -> bool {
        matches!(self, Self::Changed | Self::Conflict | Self::Type)
    }
}

fn classify(items: &[Option<Item>]) -> State {
    let mut first = None;
    let mut missing = 0;
    let mut unknown = false;
    let mut changed = false;
    for entry in items {
        match entry {
            None => missing += 1,
            Some(Item::Unknown(_)) => unknown = true,
            Some(item) => {
                let other = *first.get_or_insert(item);
                if matches!(other, Item::Folder) != matches!(item, Item::Folder) {
                    return State::Type;
                }
                changed |= other != item;
            }
        }
    }
    if changed {
        if items.len() == 2 {
            State::Changed
        } else {
            State::Conflict
        }
    } else if unknown && missing > 0 && first.is_some() {
        State::Partial
    } else if unknown {
        State::Unknown
    } else if missing == 0 || first.is_none() {
        State::Same
    } else if items.len() - missing == 1 {
        State::Only(items.iter().position(Option::is_some).unwrap())
    } else {
        State::Missing(items.iter().position(Option::is_none).unwrap())
    }
}

struct Row {
    name: String,
    items: Vec<Option<Item>>,
    state: State,
}

impl Row {
    fn new(name: String, items: Vec<Option<Item>>) -> Self {
        let state = classify(&items);
        Self { name, items, state }
    }

    fn unknown(&self) -> bool {
        self.items
            .iter()
            .any(|entry| matches!(entry, Some(Item::Unknown(_))))
    }

    fn pair(&self, pair: usize) -> State {
        let indices = PAIRS[pair];
        match classify(&indices.map(|side| self.items[side].clone())) {
            State::Only(i) => State::Only(indices[i]),
            state => state,
        }
    }

    fn matches(&self, filter: u8, reviewed: bool) -> bool {
        match filter {
            0 => true,
            1 => !reviewed && self.state != State::Same,
            2 => self.state.different(),
            3 => self.state.conflict(),
            4 => self.items.iter().any(Option::is_none),
            5 => self.unknown(),
            6 => self.state == State::Same,
            7..=9 => self.state == State::Only(usize::from(filter - 7)),
            10..=12 => self.pair(usize::from(filter - 10)).different(),
            _ => false,
        }
    }

    fn viewable_difference(&self, filter: u8) -> bool {
        let can_view = |pair: usize| {
            let [a, b] = PAIRS[pair];
            self.pair(pair).different()
                && [a, b]
                    .iter()
                    .all(|&side| matches!(self.items[side], None | Some(Item::File(..))))
                && [a, b]
                    .iter()
                    .any(|&side| matches!(self.items[side], Some(Item::File(..))))
        };
        if (10..=12).contains(&filter) {
            can_view(usize::from(filter - 10))
        } else {
            self.state != State::Type
                && (0..if self.items.len() == 2 { 1 } else { 3 }).any(can_view)
        }
    }
}

pub struct Comparison {
    roots: Vec<PathBuf>,
    directory: bool,
    issues: Vec<String>,
    rows: Vec<Row>,
    reviewed: HashSet<usize>,
}

pub struct Pair {
    sides: [usize; 2],
    data: [Option<Item>; 2],
    paths: [PathBuf; 2],
}

pub struct Content {
    pub bytes: Vec<u8>,
    pub size: u64,
    pub path: PathBuf,
}

impl Pair {
    pub fn read(&self, p: &mut Progress) -> Result<[Option<Content>; 2]> {
        let mut sides = [None, None];
        for (i, entry) in self.data.iter().enumerate() {
            let Some(item @ Item::File(size, _)) = entry else {
                continue;
            };
            let path = &self.paths[i];
            p.step(self.sides[i], path)?;
            let (_pins, mut file) = lock_path(path)?;
            let (actual, bytes) = digest(&mut file, true, p)?;
            ensure!(
                &actual == item,
                "{} changed. Compare again before inspecting.",
                path.display()
            );
            sides[i] = Some(Content {
                bytes,
                size: *size,
                path: path.clone(),
            });
        }
        Ok(sides)
    }
}

impl Comparison {
    pub fn summary(&self) -> Value {
        json!({"running":false,"folder":self.directory,"roots":self.roots,"count":self.rows.len(),
            "differences":self.rows.iter().filter(|r| r.state.different()).count(),
            "conflicts":self.rows.iter().filter(|r| r.state.conflict()).count(),
            "unknown":self.rows.iter().filter(|r| r.unknown()).count(),"issues":self.issues})
    }

    fn paths(&self, row: &Row) -> Vec<PathBuf> {
        if self.directory {
            self.roots.iter().map(|r| r.join(&row.name)).collect()
        } else {
            self.roots.clone()
        }
    }

    pub fn mark(&mut self, index: usize) -> Result<bool> {
        ensure!(index < self.rows.len(), "Select a path.");
        if self.reviewed.remove(&index) {
            Ok(false)
        } else {
            Ok(self.reviewed.insert(index))
        }
    }

    fn filtered<'a>(
        &'a self,
        filter: u8,
        query: &'a str,
    ) -> Result<impl Iterator<Item = (usize, &'a Row)>> {
        ensure!(
            filter <= 12 && (self.roots.len() == 3 || !matches!(filter, 9 | 11 | 12)),
            "This filter needs a third location."
        );
        let query = query.trim();
        let needle = query.to_lowercase();
        Ok(self.rows.iter().enumerate().filter(move |(index, row)| {
            row.matches(filter, self.reviewed.contains(index))
                && (needle.is_empty()
                    || if query.ends_with('\\') {
                        row.name.starts_with(query)
                    } else {
                        row.name.to_lowercase().contains(&needle)
                    })
        }))
    }

    pub fn adjacent(
        &self,
        filter: u8,
        query: &str,
        current: usize,
        previous: bool,
    ) -> Result<usize> {
        ensure!(current < self.rows.len(), "Select a path first.");
        let mut last_before = None;
        let mut wrap = None;
        for (position, (index, row)) in self.filtered(filter, query)?.enumerate() {
            if !row.viewable_difference(filter) {
                continue;
            }
            if previous {
                if index < current {
                    last_before = Some(position);
                }
                wrap = Some(position);
            } else {
                if index > current {
                    return Ok(position);
                }
                wrap.get_or_insert(position);
            }
        }
        last_before
            .or(wrap)
            .context("No changed files in this filter.")
    }

    pub fn list(&self, filter: u8, query: &str, offset: usize) -> Result<Value> {
        let mut total = 0;
        let mut rows = Vec::new();
        for (index, row) in self.filtered(filter, query)? {
            let reviewed = self.reviewed.contains(&index);
            if total >= offset && rows.len() < 100 {
                let details: Vec<_> = row
                    .items
                    .iter()
                    .map(|entry| match entry {
                        None => "Absent".to_string(),
                        Some(Item::Unknown(reason)) => format!("Unknown: {reason}"),
                        Some(Item::Folder) => "Folder".to_string(),
                        Some(Item::File(size, hash)) => format!("{size} bytes  ·  BLAKE3 {hash}"),
                    })
                    .collect();
                let pairs: Vec<_> = (0..if row.items.len() == 2 { 1 } else { 3 })
                    .map(|pair| row.pair(pair).label())
                    .collect();
                let digests: Vec<_> = row
                    .items
                    .iter()
                    .map(|entry| match entry {
                        Some(Item::File(_, hash)) => Some(hash.to_hex().to_string()),
                        _ => None,
                    })
                    .collect();
                let best = (0..pairs.len())
                    .min_by_key(|&i| match row.pair(i) {
                        State::Changed => 0,
                        State::Type => 1,
                        State::Only(_) => 2,
                        State::Same if row.items[PAIRS[i][0]].is_some() => 3,
                        _ => 4,
                    })
                    .unwrap_or(0);
                let best = if (10..=12).contains(&filter) {
                    usize::from(filter - 10)
                } else {
                    best
                };
                rows.push(json!({"index":index,"name":row.name,"status":row.state.label(),
                    "reviewed":reviewed,"details":details,"digests":digests,"paths":self.paths(row),"pairs":pairs,"best":best,
                    "folder":row.items.contains(&Some(Item::Folder))}));
            }
            total += 1;
        }
        Ok(json!({"total":total,"rows":rows,"reviewed":self.reviewed.len()}))
    }

    pub fn select(&self, index: usize, pair: usize) -> Result<Pair> {
        let row = self.rows.get(index).context("Select a path.")?;
        let ids = PAIRS
            .get(pair)
            .filter(|ids| ids[1] < self.roots.len())
            .context("Select a valid pair.")?;
        let paths = self.paths(row);
        let data = ids.map(|i| row.items[i].clone());
        ensure!(
            data.iter().any(|v| matches!(v, Some(Item::File(..))))
                && data
                    .iter()
                    .all(|v| matches!(v, None | Some(Item::File(..)))),
            "Select readable file versions. Folders, type conflicts and unknowns cannot be previewed."
        );
        Ok(Pair {
            sides: *ids,
            data,
            paths: ids.map(|i| paths[i].clone()),
        })
    }
}

fn validate(path: &Path, shares: bool) -> Result<()> {
    let valid = |name: &str| {
        !name.is_empty()
            && !name.ends_with([' ', '.'])
            && !name
                .chars()
                .any(|c| c.is_control() || r#"<>:"/\|?*"#.contains(c))
    };
    let share_root = shares
        && matches!(path.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::UNC(..)));
    ensure!(
        path.is_absolute() && (path.file_name().is_some() || share_root),
        "Select a file or a specific folder, not an entire drive."
    );
    for part in path.components() {
        match part {
            Component::Prefix(prefix) => match prefix.kind() {
                Prefix::Disk(letter) => {
                    if !shares {
                        let root = [u16::from(letter), 58, 92, 0];
                        // A drive letter can refer to a mapped network location.
                        ensure!(
                            unsafe { GetDriveTypeW(root.as_ptr()) } != 4,
                            "Review mapped network drives explicitly before comparing."
                        );
                    }
                }
                Prefix::UNC(server, share) if shares => {
                    let server = server.to_str().context("Invalid server.")?;
                    let share = share.to_str().context("Invalid share.")?;
                    ensure!(
                        valid(server)
                            && valid(share)
                            && !["IPC$", "PIPE", "MAILSLOT"]
                                .iter()
                                .any(|s| share.eq_ignore_ascii_case(s)),
                        "Choose a trusted file share, not a device."
                    );
                }
                _ => bail!("Choose an ordinary drive path or confirm an explicit file share."),
            },
            Component::Normal(part) => {
                let name = part.to_str().context("A path is not Unicode.")?;
                let stem = name
                    .split('.')
                    .next()
                    .unwrap_or_default()
                    .trim_end()
                    .to_uppercase();
                let reserved = matches!(
                    stem.as_str(),
                    "NUL" | "PRN" | "CON" | "AUX" | "CONIN$" | "CONOUT$" | "CLOCK$"
                ) || ["COM", "LPT"].iter().any(|p| {
                    stem.strip_prefix(p)
                        .is_some_and(|n| n.chars().count() == 1 && "0123456789¹²³".contains(n))
                });
                ensure!(valid(name) && !reserved, "Unsupported file name: {name:?}");
            }
            Component::RootDir => {}
            _ => bail!("Choose a path without traversal."),
        }
    }
    Ok(())
}

fn metadata(file: &File) -> Result<fs::Metadata> {
    let meta = file.metadata()?;
    let flags = meta.file_attributes();
    ensure!(
        flags
            & (FILE_ATTRIBUTE_OFFLINE
                | FILE_ATTRIBUTE_RECALL_ON_OPEN
                | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS)
            == 0,
        "Offline or online-only. Make it available locally and compare again."
    );
    if flags & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        let mut info = FILE_ATTRIBUTE_TAG_INFO::default();
        // Inspect the pinned handle, not a second resolution of the path.
        let ok = unsafe {
            GetFileInformationByHandleEx(
                file.as_raw_handle(),
                FileAttributeTagInfo,
                (&raw mut info).cast(),
                size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32,
            )
        };
        ensure!(
            ok != 0 && info.ReparseTag & !IO_REPARSE_TAG_CLOUD_MASK == IO_REPARSE_TAG_CLOUD,
            "Links and unsupported reparse points are skipped."
        );
    }
    Ok(meta)
}

fn open(path: &Path, ancestor: bool) -> Result<File> {
    let mut options = OpenOptions::new();
    let pin = options
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(
            FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_OPEN_NO_RECALL | FILE_FLAG_BACKUP_SEMANTICS,
        )
        .open(path)
        .with_context(|| format!("Cannot inspect {}", path.display()))?;
    let meta = metadata(&pin)?;
    if meta.is_dir() {
        return Ok(pin);
    }
    ensure!(!ancestor && meta.is_file(), "Not a regular file.");
    let file = options
        .access_mode(FILE_GENERIC_READ)
        .share_mode(FILE_SHARE_READ)
        .open(path)
        .with_context(|| format!("Cannot read {}", path.display()))?;
    metadata(&file)?;
    Ok(file)
}

fn lock_path(path: &Path) -> Result<(Vec<File>, File)> {
    let parents = path.ancestors().skip(1).collect::<Vec<_>>();
    let pins = parents
        .into_iter()
        .rev()
        .map(|p| open(p, true))
        .collect::<Result<_>>()?;
    Ok((pins, open(path, false)?))
}

pub fn intake(paths: &[PathBuf]) -> Result<bool> {
    ensure!(
        (1..=3).contains(&paths.len()),
        "Use up to three files or three folders."
    );
    for path in paths {
        validate(path, false)?;
    }
    let mut folders = None;
    for path in paths {
        let (_pins, file) = lock_path(path)?;
        let is_folder = file.metadata()?.is_dir();
        ensure!(
            *folders.get_or_insert(is_folder) == is_folder,
            "Choose all files or all folders."
        );
    }
    folders.context("Select a local file or folder.")
}

fn digest(file: &mut File, preview: bool, p: &Progress) -> Result<(Item, Vec<u8>)> {
    let meta = file.metadata()?;
    ensure!(meta.is_file(), "Expected a regular file.");
    let retain = if !preview {
        0
    } else if meta.len() > PREVIEW_LIMIT {
        crate::text::HEX_LIMIT
    } else {
        meta.len() as usize
    };
    let mut bytes = Vec::with_capacity(retain);
    let mut hash = blake3::Hasher::new();
    let mut chunk = vec![0; 64 << 10];
    let mut count = 0;
    loop {
        p.check()?;
        let n = file.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        hash.update(&chunk[..n]);
        count += n as u64;
        bytes.extend_from_slice(&chunk[..n.min(retain - bytes.len())]);
    }
    ensure!(count == meta.len(), "File changed while reading.");
    Ok((Item::File(count, hash.finalize()), bytes))
}

type Tree = BTreeMap<PathBuf, [Option<Item>; 3]>;

fn walk(root: &Path, dir: &Path, side: usize, tree: &mut Tree, p: &mut Progress) -> Result<()> {
    ensure!(
        dir.components().count() <= 128,
        "Folder depth exceeds 128 levels."
    );
    for entry in fs::read_dir(root.join(dir))? {
        let key = dir.join(entry?.file_name());
        let path = root.join(&key);
        p.step(side, &path)?;
        ensure!(
            tree.len() < LIMIT || tree.contains_key(&key),
            "More than {LIMIT} paths."
        );
        tree.entry(key.clone()).or_default();
        let item = (|| -> Result<Item> {
            validate(&path, true)?;
            let mut file = open(&path, false)?;
            if file.metadata()?.is_dir() {
                walk(root, &key, side, tree, p)?;
                Ok(Item::Folder)
            } else {
                Ok(digest(&mut file, false, p)?.0)
            }
        })()
        .unwrap_or_else(|e| Item::Unknown(format!("{e:#}")));
        p.check()?;
        tree.entry(key).or_default()[side] = Some(item);
    }
    Ok(())
}

pub fn compare(roots: Vec<PathBuf>, shares: bool, p: &mut Progress) -> Result<Comparison> {
    ensure!(
        (2..=3).contains(&roots.len()),
        "Choose two or three inputs."
    );
    for root in &roots {
        validate(root, shares)?;
    }
    let mut tree = Tree::new();
    let mut directory = None;
    let mut items = vec![];
    let mut issues = vec![];
    for (side, root) in roots.iter().enumerate() {
        p.step(side, root)?;
        let probe = (|| -> Result<Item> {
            let (_pins, mut file) = lock_path(root)?;
            if file.metadata()?.is_dir() {
                walk(root, Path::new(""), side, &mut tree, p)?;
                Ok(Item::Folder)
            } else {
                Ok(digest(&mut file, false, p)?.0)
            }
        })();
        p.check()?;
        let item = match probe {
            Ok(item) => {
                let is_dir = item == Item::Folder;
                ensure!(
                    *directory.get_or_insert(is_dir) == is_dir,
                    "Choose all files or all folders."
                );
                item
            }
            Err(e) => {
                let issue = format!("{} unavailable: {e:#}", SIDES[side]);
                issues.push(issue.clone());
                Item::Unknown(issue)
            }
        };
        items.push(Some(item));
    }
    let directory = directory.context(issues.join("\n"))?;
    let rows = if directory {
        // A path below an unreadable ancestor is unknown, not a missing copy.
        for (side, root) in items.iter().enumerate() {
            let blocked: HashSet<_> = tree
                .iter()
                .filter(|(_, v)| matches!(v[side], Some(Item::Unknown(_))))
                .map(|(path, _)| path.clone())
                .collect();
            let unavailable = matches!(root, Some(Item::Unknown(_)));
            if unavailable || !blocked.is_empty() {
                for (key, versions) in &mut tree {
                    p.check()?;
                    if versions[side].is_none()
                        && (unavailable || key.ancestors().skip(1).any(|a| blocked.contains(a)))
                    {
                        versions[side] = Some(Item::Unknown(
                            "The parent folder could not be inspected.".into(),
                        ));
                    }
                }
            }
        }
        tree.into_iter()
            .map(|(path, items)| {
                Row::new(
                    path.display().to_string(),
                    items.into_iter().take(roots.len()).collect(),
                )
            })
            .collect()
    } else {
        let name = roots
            .iter()
            .filter_map(|p| p.file_name())
            .map(|n| n.to_string_lossy())
            .collect::<Vec<_>>()
            .join(" / ");
        vec![Row::new(name, items)]
    };
    Ok(Comparison {
        roots,
        directory,
        issues,
        rows,
        reviewed: HashSet::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_explicit_share_review_allows_a_share_root() {
        let share = Path::new(r"\\example.invalid\documents");
        assert!(validate(share, false).is_err());
        assert!(validate(share, true).is_ok());
        assert!(validate(Path::new(r"\\example.invalid\PIPE"), true).is_err());
        assert!(validate(Path::new(r"C:\"), true).is_err());
    }
}
