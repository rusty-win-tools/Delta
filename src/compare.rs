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
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Component, Path, PathBuf, Prefix},
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_SHARE_READ, FILE_SHARE_WRITE,
};

const MAX_PREVIEW: usize = 32 * 1024 * 1024;
const MAX_ENTRIES: usize = 200_000;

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
            Self::Unavailable(_) => "Skipped".into(),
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
            Self::TypeConflict => "Type conflict",
            Self::Skipped => "Skipped",
        }
    }
}

#[derive(Clone)]
pub struct Pair {
    pub name: String,
    pub paths: [PathBuf; 2],
    pub entries: [Option<Item>; 2],
    pub status: Status,
}

impl Pair {
    fn new(name: String, paths: [PathBuf; 2], entries: [Option<Item>; 2]) -> Self {
        let status = match &entries {
            [Some(Item::Unavailable(_)), _] | [_, Some(Item::Unavailable(_))] => Status::Skipped,
            [None, Some(_)] => Status::Right,
            [Some(_), None] => Status::Left,
            [a, b] if a == b => Status::Same,
            [Some(Item::File { .. }), Some(Item::File { .. })] => Status::Changed,
            _ => Status::TypeConflict,
        };
        Self {
            name,
            paths,
            entries,
            status,
        }
    }

    pub fn viewable(&self) -> bool {
        self.entries
            .iter()
            .any(|item| matches!(item, Some(Item::File { .. })))
            && !matches!(self.status, Status::Skipped | Status::TypeConflict)
    }
}

pub struct Comparison {
    pub roots: [PathBuf; 2],
    pub directory: bool,
    pub rows: Vec<Pair>,
    pub differences: usize,
    pub skipped: usize,
}

fn open(path: &Path, ancestor: bool) -> Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .share_mode(if ancestor {
            FILE_SHARE_READ | FILE_SHARE_WRITE
        } else {
            FILE_SHARE_READ
        })
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .with_context(|| format!("Cannot read {}", path.display()))?;
    let meta = file.metadata()?;
    ensure!(
        meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
        "Link or reparse point: {}",
        path.display()
    );
    ensure!(
        !ancestor || meta.is_dir(),
        "Not a folder: {}",
        path.display()
    );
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
            Component::Prefix(p)
                if !matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)) =>
            {
                bail!("Network and device paths are not supported.")
            }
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
                    !reserved && !name.contains([':', '\\', '/']) && !name.ends_with([' ', '.']),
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

type Pairs = BTreeMap<PathBuf, [Option<Item>; 2]>;

fn visit(
    root: &Path,
    dir: &Path,
    side: usize,
    entries: &mut Pairs,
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
        progress.step(if side == 0 { "Left" } else { "Right" }, &full)?;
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
        ensure!(
            entries.len() < MAX_ENTRIES || entries.contains_key(&relative),
            "Comparison exceeds {MAX_ENTRIES} entries."
        );
        entries.entry(relative).or_default()[side] = Some(item);
    }
    Ok(())
}

pub fn compare(input: [PathBuf; 2], p: &mut Progress) -> Result<Comparison> {
    let roots = [checked_path(&input[0])?, checked_path(&input[1])?];
    let (_left_pins, mut left) = lock_path(&roots[0])?;
    let (_right_pins, mut right) = lock_path(&roots[1])?;
    let directory = left.metadata()?.is_dir();
    ensure!(
        directory == right.metadata()?.is_dir(),
        "Choose two files or two folders."
    );
    let rows = if directory {
        let mut pairs = Pairs::new();
        for (side, root) in roots.iter().enumerate() {
            visit(root, Path::new(""), side, &mut pairs, p)?;
        }
        // A missing match below an unreadable directory is unknown, not proof
        // that a file exists on just one side.
        for side in 0..2 {
            let blocked: HashSet<_> = pairs
                .iter()
                .filter(|(_, entries)| matches!(entries[side], Some(Item::Unavailable(_))))
                .map(|(key, _)| key.clone())
                .collect();
            if !blocked.is_empty() {
                for (key, entries) in &mut pairs {
                    if entries[side].is_none()
                        && let Some(parent) = key.ancestors().skip(1).find(|p| blocked.contains(*p))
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
                Pair::new(
                    key.display().to_string(),
                    roots.each_ref().map(|root| root.join(&key)),
                    entries,
                )
            })
            .collect()
    } else {
        p.step("Left", &roots[0])?;
        let a = read(&mut left, false, p)?.0;
        p.step("Right", &roots[1])?;
        let b = read(&mut right, false, p)?.0;
        vec![Pair::new(
            "File comparison".into(),
            roots.clone(),
            [Some(a), Some(b)],
        )]
    };
    let skipped = rows.iter().filter(|r| r.status == Status::Skipped).count();
    let differences = rows.iter().filter(|r| r.status != Status::Same).count() - skipped;
    Ok(Comparison {
        roots,
        directory,
        rows,
        differences,
        skipped,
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

pub fn preview(pair: &Pair, ctx: &egui::Context, p: &mut Progress) -> Result<Preview> {
    ensure!(pair.viewable(), "Select a readable file.");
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
