use crate::{
    documents,
    images::Images,
    text::{HEX_LIMIT, TEXT_LIMIT, TextView},
    work::Progress,
};
use anyhow::{Context, Result, bail, ensure};
use pulse_ui::egui;
use std::{
    collections::{BTreeMap, HashSet},
    fs::{self, File, OpenOptions},
    io::Read,
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Component, Path, PathBuf, Prefix},
};
use windows_sys::Win32::{
    Storage::FileSystem::{
        FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
        FILE_ATTRIBUTE_RECALL_ON_OPEN, FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_TAG_INFO,
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_NO_RECALL, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_GENERIC_READ, FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
        FileAttributeTagInfo, GetFileInformationByHandleEx,
    },
    System::SystemServices::{IO_REPARSE_TAG_CLOUD, IO_REPARSE_TAG_CLOUD_MASK},
};

const MAX_PREVIEW: usize = 32 * 1024 * 1024;
const MAX_ENTRIES: usize = 200_000;
pub const SIDES: [&str; 3] = ["Left", "Right", "Third"];
pub const PAIRS: [[usize; 2]; 3] = [[0, 1], [0, 2], [1, 2]];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Item {
    Folder,
    File { size: u64, hash: blake3::Hash },
    Unavailable(String),
}

impl Item {
    pub fn describe(&self) -> String {
        match self {
            Self::Folder => "Folder".into(),
            Self::File { size, .. } => pulse_ui::bytes(*size),
            Self::Unavailable(_) => "Unknown".into(),
        }
    }

    pub fn detail(&self) -> String {
        match self {
            Self::File { size, hash } => format!("{size} bytes\nBLAKE3: {hash}"),
            Self::Folder => "Folder".into(),
            Self::Unavailable(reason) => reason.clone(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Same,
    Changed,
    Left,
    Right,
    Third,
    Missing(usize),
    Partial,
    Conflict,
    TypeConflict,
    Skipped,
}

impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Self::Same => "Same",
            Self::Changed => "Changed",
            Self::Left => "Left only",
            Self::Right => "Right only",
            Self::Third => "Third only",
            Self::Missing(side) => ["No left", "No right", "No third"][side],
            Self::Partial => "Missing + unknown",
            Self::Conflict => "Conflict",
            Self::TypeConflict => "Type conflict",
            Self::Skipped => "Unknown",
        }
    }

    pub fn conflict(self) -> bool {
        matches!(self, Self::Changed | Self::Conflict | Self::TypeConflict)
    }

    pub fn different(self) -> bool {
        !matches!(self, Self::Same | Self::Skipped)
    }
}

#[derive(Clone)]
pub struct Row {
    pub name: String,
    pub paths: Vec<PathBuf>,
    pub entries: Vec<Option<Item>>,
    pub status: Status,
}

fn classify(entries: &[Option<Item>]) -> Status {
    let mut first = None;
    let mut missing = 0;
    let mut unknown = false;
    let mut divergent = false;
    for entry in entries {
        match entry {
            None => missing += 1,
            Some(Item::Unavailable(_)) => unknown = true,
            Some(item) => {
                let other = *first.get_or_insert(item);
                if matches!(other, Item::Folder) != matches!(item, Item::Folder) {
                    return Status::TypeConflict;
                }
                divergent |= item != other;
            }
        }
    }
    // A known disagreement remains a conflict even if another source failed.
    if divergent {
        if entries.len() == 2 {
            Status::Changed
        } else {
            Status::Conflict
        }
    } else if unknown && missing > 0 && first.is_some() {
        Status::Partial
    } else if unknown {
        Status::Skipped
    } else if missing == 0 || first.is_none() {
        Status::Same
    } else if entries.len() - missing == 1 {
        [Status::Left, Status::Right, Status::Third]
            [entries.iter().position(Option::is_some).unwrap()]
    } else {
        Status::Missing(entries.iter().position(Option::is_none).unwrap())
    }
}

impl Row {
    fn new(name: String, paths: Vec<PathBuf>, entries: Vec<Option<Item>>) -> Self {
        let status = classify(&entries);
        Self {
            name,
            paths,
            entries,
            status,
        }
    }

    pub fn unknown(&self) -> bool {
        self.entries
            .iter()
            .any(|entry| matches!(entry, Some(Item::Unavailable(_))))
    }

    pub fn pair_status(&self, [a, b]: [usize; 2]) -> Status {
        match (&self.entries[a], &self.entries[b]) {
            (Some(Item::Unavailable(_)), _) | (_, Some(Item::Unavailable(_))) => Status::Skipped,
            (None, Some(_)) => Status::Right,
            (Some(_), None) => Status::Left,
            (x, y) if x == y => Status::Same,
            (Some(Item::File { .. }), Some(Item::File { .. })) => Status::Changed,
            _ => Status::TypeConflict,
        }
    }

    pub fn best_pair(&self) -> [usize; 2] {
        if self.entries.len() == 2 {
            return PAIRS[0];
        }
        // Prefer an actual difference, not an arbitrary order or time stamp.
        PAIRS
            .into_iter()
            .min_by_key(|&pair| match self.pair_status(pair) {
                Status::Changed => 0,
                Status::TypeConflict => 1,
                Status::Left | Status::Right => 2,
                Status::Same if self.entries[pair[0]].is_some() => 3,
                _ => 4,
            })
            .unwrap()
    }

    pub fn select(&self, pair: [usize; 2]) -> Self {
        Self::new(
            self.name.clone(),
            pair.map(|s| self.paths[s].clone()).into(),
            pair.map(|s| self.entries[s].clone()).into(),
        )
    }

    pub fn viewable(&self) -> bool {
        self.entries
            .iter()
            .any(|item| matches!(item, Some(Item::File { .. })))
            && !matches!(self.status, Status::Skipped | Status::TypeConflict)
    }
}

pub struct Comparison {
    pub roots: Vec<PathBuf>,
    pub directory: bool,
    pub rows: Vec<Row>,
    pub differences: usize,
    pub conflicts: usize,
    pub skipped: usize,
    pub root_issues: Vec<String>,
}

fn check_attributes(attributes: u32, tag: Option<u32>) -> Result<()> {
    ensure!(
        attributes
            & (FILE_ATTRIBUTE_OFFLINE
                | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS
                | FILE_ATTRIBUTE_RECALL_ON_OPEN)
            == 0,
        "Offline or online-only. Make it available on this device, then rescan."
    );
    ensure!(
        attributes & FILE_ATTRIBUTE_REPARSE_POINT == 0
            || tag.is_some_and(|tag| tag & !IO_REPARSE_TAG_CLOUD_MASK == IO_REPARSE_TAG_CLOUD),
        "Link or unsupported reparse point."
    );
    Ok(())
}

fn checked_metadata(file: &File, path: &Path) -> Result<fs::Metadata> {
    let meta = file.metadata()?;
    let attributes = meta.file_attributes();
    let mut info = FILE_ATTRIBUTE_TAG_INFO::default();
    let tag = if attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        // Query the pinned handle, not a path that could have been swapped for a link.
        let ok = unsafe {
            GetFileInformationByHandleEx(
                file.as_raw_handle(),
                FileAttributeTagInfo,
                (&raw mut info).cast(),
                size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32,
            )
        };
        (ok != 0).then_some(info.ReparseTag)
    } else {
        None
    };
    check_attributes(attributes, tag).with_context(|| path.display().to_string())?;
    Ok(meta)
}

fn open(path: &Path, ancestor: bool) -> Result<File> {
    // Do not request data access from the provider until offline flags and the
    // reparse tag are known. Keep the no-delete metadata handle pinned meanwhile.
    let mut options = OpenOptions::new();
    let pin = options
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_OPEN_NO_RECALL,
        )
        .open(path)
        .with_context(|| format!("Cannot inspect {}", path.display()))?;
    let meta = checked_metadata(&pin, path)?;
    if meta.is_dir() {
        return Ok(pin);
    }
    ensure!(!ancestor, "Not a folder: {}", path.display());
    ensure!(meta.is_file(), "Expected a regular file.");
    let file = options
        .access_mode(FILE_GENERIC_READ)
        .share_mode(FILE_SHARE_READ)
        .open(path)
        .with_context(|| format!("Cannot read {}", path.display()))?;
    checked_metadata(&file, path)?;
    Ok(file)
}

fn checked_path(input: &Path) -> Result<PathBuf> {
    ensure!(
        !input.as_os_str().is_empty(),
        "Choose a file or folder on both sides."
    );
    let path = if input.is_absolute() {
        input.to_owned()
    } else {
        ensure!(
            !input.has_root() && !matches!(input.components().next(), Some(Component::Prefix(_))),
            "Use an absolute path or a relative file name."
        );
        std::env::current_dir()?.join(input)
    };
    for part in path.components() {
        match part {
            Component::Prefix(p) => match p.kind() {
                Prefix::Disk(_) | Prefix::VerbatimDisk(_) => {}
                Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share) => {
                    for name in [server, share] {
                        let name = name.to_str().context("Invalid UNC path.")?;
                        ensure!(
                            !name.is_empty()
                                && !name.ends_with([' ', '.'])
                                && !name.contains([':', '\\', '/', '?', '*', '<', '>', '"', '|'])
                                && !name.contains(char::is_control),
                            "Use a UNC file share such as \\\\server\\share."
                        );
                    }
                    let share = share.to_str().context("Invalid UNC share.")?;
                    ensure!(
                        !["IPC$", "PIPE", "MAILSLOT"]
                            .iter()
                            .any(|s| share.eq_ignore_ascii_case(s)),
                        "Choose a file share, not a device."
                    );
                }
                _ => bail!("Device paths are not supported."),
            },
            Component::ParentDir => bail!("Choose a path without parent traversal."),
            Component::Normal(s) => {
                let name = s.to_str().context("File name is not valid Unicode.")?;
                let stem = name.split('.').next().unwrap().trim_end().to_uppercase();
                let reserved = matches!(
                    stem.as_str(),
                    "NUL" | "PRN" | "CON" | "AUX" | "CONIN$" | "CONOUT$"
                ) || ["COM", "LPT"].iter().any(|p| {
                    stem.strip_prefix(p)
                        .is_some_and(|n| n.chars().count() == 1 && "0123456789¹²³".contains(n))
                });
                ensure!(
                    !reserved
                        && !name.contains([':', '\\', '/', '?', '*', '<', '>', '"', '|'])
                        && !name.contains(char::is_control)
                        && !name.ends_with([' ', '.']),
                    "Unsupported file name: {name:?}"
                );
            }
            _ => {}
        }
    }
    Ok(path)
}

fn lock_path(path: &Path) -> Result<(Vec<File>, File)> {
    let ancestors: Vec<_> = path.ancestors().skip(1).collect();
    let pins = ancestors
        .into_iter()
        .rev()
        .map(|p| open(p, true))
        .collect::<Result<_>>()?;
    Ok((pins, open(path, false)?))
}

fn read(file: &mut File, retain: bool, p: &Progress) -> Result<(Item, Vec<u8>)> {
    let meta = file.metadata()?;
    ensure!(meta.is_file(), "Expected a regular file.");
    let keep = if !retain {
        0
    } else if meta.len() > MAX_PREVIEW as u64 {
        HEX_LIMIT
    } else {
        meta.len() as usize
    };
    let mut preview = Vec::with_capacity(keep);
    let mut chunk = vec![0; 64 * 1024];
    let mut size = 0;
    let mut hasher = blake3::Hasher::new();
    loop {
        p.check()?;
        let n = file.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        hasher.update(&chunk[..n]);
        size += n as u64;
        preview.extend_from_slice(&chunk[..n.min(keep - preview.len())]);
    }
    ensure!(meta.len() == size, "File changed while reading.");
    Ok((
        Item::File {
            size,
            hash: hasher.finalize(),
        },
        preview,
    ))
}

type Entries = BTreeMap<PathBuf, [Option<Item>; 3]>;

fn visit(
    root: &Path,
    dir: &Path,
    side: usize,
    entries: &mut Entries,
    progress: &mut Progress,
) -> Result<()> {
    ensure!(
        dir.components().count() <= 128,
        "Skipped deeply nested folder."
    );
    let path = root.join(dir);
    for child in fs::read_dir(&path).with_context(|| format!("Cannot read {}", path.display()))? {
        let relative = dir.join(child?.file_name());
        let full = root.join(&relative);
        progress.step(SIDES[side], &full)?;
        ensure!(
            entries.len() < MAX_ENTRIES || entries.contains_key(&relative),
            "Comparison exceeds {MAX_ENTRIES} entries."
        );
        entries.entry(relative.clone()).or_default();
        let mut probe = || -> Result<Item> {
            checked_path(&full)?;
            let mut file = open(&full, false)?;
            if file.metadata()?.is_dir() {
                visit(root, &relative, side, entries, progress)?;
                Ok(Item::Folder)
            } else {
                Ok(read(&mut file, false, progress)?.0)
            }
        };
        let item = probe().unwrap_or_else(|e| Item::Unavailable(format!("{e:#}")));
        progress.check()?;
        entries.entry(relative).or_default()[side] = Some(item);
    }
    Ok(())
}

pub fn compare(input: impl IntoIterator<Item = PathBuf>, p: &mut Progress) -> Result<Comparison> {
    let roots: Vec<_> = input
        .into_iter()
        .map(|path| checked_path(&path))
        .collect::<Result<_>>()?;
    ensure!(
        (2..=3).contains(&roots.len()),
        "Choose two or three locations."
    );
    let mut directory = None;
    let mut entries = Vec::new();
    let mut pairs = Entries::new();
    let mut root_issues = Vec::new();
    for (side, root) in roots.iter().enumerate() {
        p.step(SIDES[side], root)?;
        let mut probe = || -> Result<Item> {
            let (_pins, mut file) = lock_path(root)?;
            if file.metadata()?.is_dir() {
                visit(root, Path::new(""), side, &mut pairs, p)?;
                Ok(Item::Folder)
            } else {
                Ok(read(&mut file, false, p)?.0)
            }
        };
        let entry = match probe() {
            Ok(item) => {
                let folder = item == Item::Folder;
                ensure!(
                    *directory.get_or_insert(folder) == folder,
                    "Use files for all locations or folders for all locations."
                );
                item
            }
            Err(e) => {
                p.check()?;
                let issue = format!("{} unavailable: {e:#}", SIDES[side]);
                root_issues.push(issue.clone());
                Item::Unavailable(issue)
            }
        };
        entries.push(Some(entry));
    }
    let directory = directory.context(root_issues.join("\n"))?;
    if !directory && roots.len() == 2 && !root_issues.is_empty() {
        bail!("{}", root_issues.join("\n"));
    }
    let rows = if directory {
        // A missing match below an unreadable directory is unknown, not proof
        // that a file exists on just one side.
        for (side, root) in entries.iter().enumerate() {
            p.check()?;
            let blocked: HashSet<_> = pairs
                .iter()
                .filter(|(_, entries)| matches!(entries[side], Some(Item::Unavailable(_))))
                .map(|(key, _)| key.clone())
                .collect();
            let unavailable = matches!(root, Some(Item::Unavailable(_)));
            if unavailable || !blocked.is_empty() {
                for (key, entries) in &mut pairs {
                    if entries[side].is_some() {
                        continue;
                    }
                    if unavailable {
                        entries[side] = Some(Item::Unavailable(format!(
                            "{} folder unavailable. Check access or reconnect, then rescan.",
                            SIDES[side]
                        )));
                    } else if let Some(parent) =
                        key.ancestors().skip(1).find(|p| blocked.contains(*p))
                    {
                        entries[side] = Some(Item::Unavailable(format!(
                            "Could not inspect {}",
                            parent.display()
                        )));
                    }
                }
            }
        }
        pairs
            .into_iter()
            .map(|(key, entries)| {
                Row::new(
                    key.display().to_string(),
                    roots.iter().map(|root| root.join(&key)).collect(),
                    entries.into_iter().take(roots.len()).collect(),
                )
            })
            .collect()
    } else {
        let title = roots
            .iter()
            .filter_map(|path| path.file_name())
            .map(|name| name.to_string_lossy())
            .collect::<Vec<_>>()
            .join("  /  ");
        vec![Row::new(title, roots.clone(), entries)]
    };
    let skipped = rows.iter().filter(|r| r.unknown()).count();
    let differences = rows.iter().filter(|r| r.status.different()).count();
    let conflicts = rows.iter().filter(|r| r.status.conflict()).count();
    Ok(Comparison {
        roots,
        directory,
        rows,
        differences,
        conflicts,
        skipped,
        root_issues,
    })
}

pub enum Content {
    Lines(TextView),
    Image(Images),
}

pub struct Preview {
    pub content: Content,
    pub warning: Option<String>,
}

pub fn preview(pair: &Row, ctx: &egui::Context, p: &mut Progress) -> Result<Preview> {
    ensure!(
        pair.entries.len() == 2 && pair.viewable(),
        "Select a readable file pair."
    );
    let mut data = [Vec::new(), Vec::new()];
    let mut sizes = [0; 2];
    let mut formats = [None, None];
    for (i, entry) in pair.entries.iter().enumerate() {
        if let Some(item @ Item::File { size, .. }) = entry {
            let path = &pair.paths[i];
            p.step("Reading", path)?;
            let (_pins, mut file) = lock_path(path)?;
            let (actual, bytes) = read(&mut file, true, p)?;
            ensure!(
                item == &actual,
                "{} changed. Compare again before previewing.",
                path.display()
            );
            data[i] = bytes;
            sizes[i] = *size;
            formats[i] = documents::format(path);
        }
    }
    let bytes = data.each_ref().map(Vec::as_slice);
    let visual = || -> Result<Content> {
        if sizes.iter().any(|&s| s > MAX_PREVIEW as u64) {
            bail!("A file exceeds the 32 MiB visual preview limit. Full hashes are available.");
        }
        if formats.iter().any(Option::is_some) {
            ensure!(
                !(0..2).any(|i| formats[i].is_none() && sizes[i] > TEXT_LIMIT as u64),
                "Other text exceeds 4 MiB."
            );
            return documents::compare(formats, bytes).map(Content::Lines);
        }
        if bytes.iter().any(|b| image::guess_format(b).is_ok()) {
            let images = [0, 1].map(|i| pair.entries[i].as_ref().map(|_| bytes[i]));
            return Images::load(ctx, images, p).map(Content::Image);
        }
        Ok(Content::Lines(TextView::from_bytes(bytes, sizes)))
    };
    let preview = match visual() {
        Ok(content) => Preview {
            content,
            warning: None,
        },
        Err(e) => Preview {
            content: Content::Lines(TextView::from_bytes(bytes, sizes)),
            warning: Some(format!("{e:#}")),
        },
    };
    p.check()?;
    Ok(preview)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_drive_and_unc_shares_without_allowing_device_or_stream_names() -> Result<()> {
        for path in [
            r"Z:\mapped\release",
            r"\\files.example\design$\v2",
            r"\\?\UNC\host\share\notes",
        ] {
            assert_eq!(checked_path(Path::new(path))?, Path::new(path));
        }
        for path in [
            r"\\.\PhysicalDrive0",
            r"\\?\GLOBALROOT\Device",
            r"\\server\pipe\any",
            r"\\server\IPC$\data",
            r"\\server\share\..\outside",
            r"\\server\share\file:stream",
            r"\\server\share\CON.txt",
        ] {
            assert!(checked_path(Path::new(path)).is_err(), "{path}");
        }
        Ok(())
    }

    #[test]
    fn hydrated_cloud_files_are_distinct_from_recall_placeholders_and_links() {
        let point = FILE_ATTRIBUTE_REPARSE_POINT;
        let cloud = Some(IO_REPARSE_TAG_CLOUD | 0x3000);
        assert!(check_attributes(point, cloud).is_ok());
        for flag in [
            FILE_ATTRIBUTE_OFFLINE,
            FILE_ATTRIBUTE_RECALL_ON_OPEN,
            FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
        ] {
            assert!(check_attributes(point | flag, cloud).is_err());
            assert!(check_attributes(flag, None).is_err());
        }
        assert!(check_attributes(point, None).is_err());
        assert!(check_attributes(point, Some(0xa000000c)).is_err());
    }

    #[test]
    fn three_sources_preserve_all_versions_and_pair_filters_ignore_clocks() -> Result<()> {
        let dir = crate::fixture()?;
        let roots = ["local", "mapped", "synced"].map(|name| dir.path().join(name));
        for (i, root) in roots.iter().enumerate() {
            fs::create_dir(root)?;
            fs::write(root.join("same"), "unchanged")?;
            fs::write(root.join("split"), ["A", "A", "B"][i])?;
            fs::write(root.join("three"), [i as u8])?;
            if i != 1 {
                fs::write(root.join("copies"), "two")?;
            }
        }
        File::options()
            .write(true)
            .open(roots[0].join("same"))?
            .set_modified(std::time::UNIX_EPOCH)?;
        fs::write(roots[2].join("extra"), "third")?;
        fs::write(roots[2].join("kind"), "x")?;
        fs::create_dir(roots[1].join("kind"))?;
        let mut p = Progress::default();
        let result = compare(roots, &mut p)?;
        let row = |name: &str| result.rows.iter().find(|row| row.name == name).unwrap();
        assert_eq!(row("same").status, Status::Same);
        assert_eq!(row("copies").status, Status::Missing(1));
        assert_eq!(row("extra").status, Status::Third);
        assert_eq!(row("kind").status, Status::TypeConflict);
        assert_eq!(row("split").status, Status::Conflict);
        assert_eq!(row("three").status, Status::Conflict);
        assert_eq!(result.conflicts, 3);
        let split = row("split");
        assert!(!crate::Filter::Pair([0, 1]).matches(split, false));
        assert!(crate::Filter::Pair([1, 2]).matches(split, false));
        assert!(!crate::Filter::ToReview.matches(split, true));
        assert_eq!(split.best_pair(), [0, 2]);
        assert!(matches!(
            preview(&split.select([1, 2]), &egui::Context::default(), &mut p)?.content,
            Content::Lines(_)
        ));
        Ok(())
    }

    #[test]
    fn inaccessible_location_cannot_imply_a_missing_copy_or_hide_a_known_conflict() -> Result<()> {
        let dir = crate::fixture()?;
        let roots = ["local", "remote", "offline"].map(|name| dir.path().join(name));
        for root in &roots[..2] {
            fs::create_dir(root)?;
            fs::write(root.join("equal"), "same")?;
        }
        fs::write(roots[0].join("conflict"), "A")?;
        fs::write(roots[1].join("conflict"), "B")?;
        fs::write(roots[0].join("partial"), "only known copy")?;
        let result = compare(roots, &mut Progress::default())?;
        assert_eq!(result.skipped, 3);
        assert_eq!(result.conflicts, 1);
        assert_eq!(result.differences, 2);
        assert_eq!(result.root_issues.len(), 1);
        for row in &result.rows {
            assert!(crate::Filter::Skipped.matches(row, false));
            assert_eq!(
                crate::Filter::Missing.matches(row, false),
                row.name == "partial"
            );
            assert_ne!(row.status, Status::Left);
            assert!(!crate::Filter::Pair([1, 2]).matches(row, false));
        }
        Ok(())
    }

    #[test]
    fn recursive_content_match_type_conflicts_and_one_sided_names() -> Result<()> {
        let temp = crate::fixture()?;
        let a = temp.path().join("a");
        let b = temp.path().join("b");
        for dir in [&a, &b] {
            fs::create_dir_all(dir.join("nested"))?;
            fs::write(dir.join("same"), [0, 1, 255])?;
        }
        fs::write(a.join(r"nested\file.txt"), "ABCD")?;
        fs::write(b.join(r"nested\file.txt"), "ABCE")?;
        fs::write(a.join("type"), "file")?;
        fs::create_dir(b.join("type"))?;
        fs::create_dir(a.join("empty"))?;
        fs::write(b.join("only"), "present")?;
        let mut p = Progress::default();
        let result = compare([a, b], &mut p)?;
        let row = |name: &str| result.rows.iter().find(|row| row.name == name).unwrap();
        assert_eq!(row("same").status, Status::Same);
        assert_eq!(row(r"nested\file.txt").status, Status::Changed);
        assert_eq!(row("type").status, Status::TypeConflict);
        assert_eq!(row("empty").status, Status::Left);
        assert_eq!(row("only").status, Status::Right);
        assert_eq!(result.differences, 4);
        assert!(matches!(
            preview(row("only"), &egui::Context::default(), &mut p)?.content,
            Content::Lines(_)
        ));
        Ok(())
    }

    #[test]
    fn direct_comparisons_check_content_and_refuse_a_stale_preview() -> Result<()> {
        let temp = crate::fixture()?;
        let a = temp.path().join("old");
        let b = temp.path().join("new");
        fs::write(&a, "hello\n")?;
        fs::write(&b, "world\n")?;
        let mut p = Progress::default();
        let result = compare([a, b.clone()], &mut p)?;
        assert!(!result.directory);
        let row = &result.rows[0];
        assert_eq!(row.status, Status::Changed);
        fs::write(&b, "third\n")?;
        assert!(preview(row, &egui::Context::default(), &mut p).is_err());
        Ok(())
    }

    #[test]
    fn locked_third_file_allows_pair_review_and_retry_without_claiming_absence() -> Result<()> {
        let temp = crate::fixture()?;
        let paths = ["first.txt", "second.txt", "third.txt"].map(|n| temp.path().join(n));
        for (i, path) in paths.iter().enumerate() {
            fs::write(path, format!("edit {i}"))?;
        }
        let mut p = Progress::default();
        let lock = OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&paths[2])?;
        let result = compare(paths.clone(), &mut p)?;
        let row = &result.rows[0];
        assert!(row.unknown() && row.status == Status::Conflict);
        assert_eq!(row.pair_status([1, 2]), Status::Skipped);
        assert!(preview(&row.select([0, 1]), &egui::Context::default(), &mut p).is_ok());
        drop(lock);
        let refreshed = compare(paths.clone(), &mut p)?;
        let selected = refreshed.rows[0].select([1, 2]);
        assert_eq!(selected.status, Status::Changed);
        fs::write(&paths[2], "later edit")?;
        assert!(preview(&selected, &egui::Context::default(), &mut p).is_err());
        Ok(())
    }

    #[test]
    fn a_junction_is_reported_without_following_it() -> Result<()> {
        let temp = crate::fixture()?;
        let a = temp.path().join("a");
        let b = temp.path().join("b");
        fs::create_dir(&a)?;
        fs::create_dir(&b)?;
        fs::write(b.join("other"), "outside")?;
        let link = a.join("junction");
        junction::create(&b, &link)?;
        fs::create_dir(b.join("junction"))?;
        fs::write(b.join(r"junction\inside"), "unknown counterpart")?;
        let mut p = Progress::default();
        let result = compare([a, b.clone()], &mut p)?;
        assert_eq!(result.skipped, 2);
        assert_eq!(result.rows.len(), 3);
        assert_eq!(result.differences, 1);
        assert!(compare([link.join("other"), b.join("other")], &mut p).is_err());
        junction::delete(&link)?;
        Ok(())
    }
}
