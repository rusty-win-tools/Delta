use anyhow::{Context, Result, bail, ensure};
use rusty_delta_engine::{
    documents, images,
    scan::{self, Comparison, Pair, Progress},
    text::{TEXT_LIMIT, TextView},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::atomic::Ordering,
    thread::{self, JoinHandle},
};

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
enum Command {
    Inputs {
        paths: Vec<PathBuf>,
    },
    Compare {
        paths: Vec<PathBuf>,
        shares: bool,
    },
    Rows {
        id: u64,
        filter: u8,
        query: String,
        offset: usize,
    },
    Mark {
        id: u64,
        index: usize,
    },
    Adjacent {
        id: u64,
        filter: u8,
        query: String,
        index: usize,
        previous: bool,
    },
    Inspect {
        id: u64,
        index: usize,
        pair: usize,
    },
    Lines {
        offset: usize,
        #[serde(default)]
        column: usize,
    },
    FullLine {
        index: usize,
    },
    Cancel,
    Status,
}

enum Output {
    Comparison(Comparison),
    Lines(TextView, Option<String>),
    Image(Value),
}

struct Job {
    progress: Progress,
    worker: JoinHandle<Result<Output>>,
}

#[derive(Default)]
pub struct Engine {
    revision: u64,
    comparison: Option<Comparison>,
    lines: Option<TextView>,
    job: Option<Job>,
}

impl Drop for Engine {
    fn drop(&mut self) {
        if let Some(job) = self.job.take() {
            job.progress.cancelled.store(true, Ordering::Relaxed);
            let _ = job.worker.join();
        }
    }
}

fn inspect(pair: Pair, progress: &mut Progress) -> Result<Output> {
    let data = pair.read(progress)?;
    let bytes = data
        .each_ref()
        .map(|v| v.as_ref().map_or(&[][..], |f| f.bytes.as_slice()));
    let sizes = data.each_ref().map(|v| v.as_ref().map_or(0, |f| f.size));
    let formats = data
        .each_ref()
        .map(|v| v.as_ref().and_then(|f| documents::format(&f.path)));
    let visual = || -> Result<Output> {
        if sizes.iter().any(|s| *s > scan::PREVIEW_LIMIT) {
            bail!("A file exceeds the 32 MiB visual preview limit. Full hashes are available.");
        }
        if formats.iter().any(Option::is_some) {
            ensure!(
                !(0..2).any(|i| formats[i].is_none() && sizes[i] > TEXT_LIMIT as u64),
                "The other text exceeds 4 MiB."
            );
            return Ok(Output::Lines(documents::compare(formats, bytes)?, None));
        }
        if bytes.iter().any(|buf| image::guess_format(buf).is_ok()) {
            let images = data
                .each_ref()
                .map(|v| v.as_ref().map(|f| f.bytes.as_slice()));
            return Ok(Output::Image(images::compare(images, progress)?));
        }
        Ok(Output::Lines(TextView::from_bytes(bytes, sizes)?, None))
    };
    match visual() {
        Ok(contents) => Ok(contents),
        Err(e) => {
            progress.check()?;
            Ok(Output::Lines(
                TextView::from_bytes(bytes, sizes)?,
                Some(format!("{e:#}")),
            ))
        }
    }
}

impl Engine {
    pub fn handle(&mut self, request: &Value) -> Result<Value> {
        let command = serde_json::from_value(request.clone())?;
        match command {
            Command::Cancel => {
                if let Some(job) = &self.job {
                    job.progress.cancelled.store(true, Ordering::Relaxed);
                }
                return Ok(json!(true));
            }
            Command::Status => return self.status(),
            _ => ensure!(self.job.is_none(), "Wait for the current comparison."),
        }
        match command {
            Command::Inputs { paths } => Ok(json!({"folders":scan::intake(&paths)?})),
            Command::Compare { paths, shares } => {
                self.start(move |p| scan::compare(paths, shares, p).map(Output::Comparison))
            }
            Command::Rows {
                id,
                filter,
                query,
                offset,
            } => self.current(id)?.list(filter, &query, offset),
            Command::Mark { id, index } => Ok(json!(self.current(id)?.mark(index)?)),
            Command::Adjacent {
                id,
                filter,
                query,
                index,
                previous,
            } => Ok(json!(
                self.current(id)?
                    .adjacent(filter, &query, index, previous)?
            )),
            Command::Inspect { id, index, pair } => {
                self.lines = None;
                let pair = self.current(id)?.select(index, pair)?;
                self.start(move |p| inspect(pair, p))
            }
            Command::Lines { offset, column } => Ok(self
                .lines
                .as_ref()
                .context("Inspect a text pair.")?
                .rows(offset, column)),
            Command::FullLine { index } => self
                .lines
                .as_ref()
                .context("Inspect a text pair.")?
                .line(index),
            Command::Cancel | Command::Status => unreachable!(),
        }
    }

    fn current(&mut self, id: u64) -> Result<&mut Comparison> {
        ensure!(self.revision == id, "Compare again to refresh this view.");
        self.comparison.as_mut().context("Compare inputs first.")
    }

    fn start(
        &mut self,
        run: impl FnOnce(&mut Progress) -> Result<Output> + Send + 'static,
    ) -> Result<Value> {
        let progress = Progress::default();
        let mut worker_progress = progress.clone();
        let worker = thread::Builder::new().spawn(move || {
            let output = run(&mut worker_progress)?;
            worker_progress.check()?;
            Ok(output)
        })?;
        self.job = Some(Job { progress, worker });
        Ok(json!(true))
    }

    fn status(&mut self) -> Result<Value> {
        let job = self.job.as_ref().context("No active comparison.")?;
        if job.worker.is_finished() {
            return self.finish();
        }
        let label = job
            .progress
            .label
            .lock()
            .map_err(|_| anyhow::anyhow!("Progress unavailable."))?;
        Ok(json!({"running":true,"label":*label}))
    }

    fn finish(&mut self) -> Result<Value> {
        let job = self.job.take().context("No active comparison.")?;
        let result = job
            .worker
            .join()
            .map_err(|_| anyhow::anyhow!("The comparison worker stopped."))??;
        job.progress.check()?;
        Ok(match result {
            Output::Comparison(scan) => {
                self.revision += 1;
                self.lines = None;
                let mut reply = scan.summary();
                reply["id"] = json!(self.revision);
                self.comparison = Some(scan);
                reply
            }
            Output::Lines(lines, warning) => {
                let summary = lines.summary(warning);
                self.lines = Some(lines);
                summary
            }
            Output::Image(image) => image,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn three_way_review_finds_the_disagreeing_pair_and_refuses_stale_bytes() -> Result<()> {
        let dir = tempfile::tempdir_in(std::env::current_dir()?)?;
        let paths = ["a.txt", "b.txt", "c.txt"].map(|n| dir.path().join(n));
        for (path, value) in paths.iter().zip(["a", "a", "b"]) {
            fs::write(path, value)?;
        }
        let mut engine = Engine::default();
        engine.handle(&json!({"op":"compare","paths":paths,"shares":false}))?;
        let result = engine.finish()?;
        assert_eq!(result["conflicts"], 1);
        let id = &result["id"];
        let rows = json!({"op":"rows","id":id,"filter":1,"query":"","offset":0});
        assert_eq!(engine.handle(&rows)?["rows"][0]["best"], 1);
        let inspect = json!({"op":"inspect","id":id,"index":0,"pair":1});
        engine.handle(&inspect)?;
        assert_eq!(engine.finish()?["changes"], json!([0]));
        let page = engine.handle(&json!({"op":"lines","offset":0}))?;
        assert_eq!(page[0]["cells"][1]["text"], "b");
        engine.handle(&json!({"op":"mark","id":id,"index":0}))?;
        assert_eq!(engine.handle(&rows)?["total"], 0);
        fs::write(&paths[2], "c")?;
        engine.handle(&inspect)?;
        assert!(engine.finish().is_err());
        Ok(())
    }

    #[test]
    fn cancelling_rescan_keeps_marks_and_type_conflicts_select_the_disagreeing_pair() -> Result<()>
    {
        let dir = tempfile::tempdir_in(std::env::current_dir()?)?;
        let roots = ["left", "right", "third"].map(|n| dir.path().join(n));
        for path in &roots {
            fs::create_dir(path)?;
        }
        fs::create_dir(roots[0].join("item"))?;
        fs::write(roots[2].join("item"), "third")?;
        let mut engine = Engine::default();
        let run = json!({"op":"compare","paths":roots,"shares":false});
        engine.handle(&run)?;
        let id = engine.finish()?["id"].clone();
        let list = json!({"op":"rows","id":id,"filter":3,"query":"","offset":0});
        let row = &engine.handle(&list)?["rows"][0];
        assert_eq!(row["status"], "Type conflict");
        assert_eq!(row["best"], 1);
        let mut adjacent =
            json!({"op":"adjacent","id":id,"index":0,"filter":3,"query":"","previous":false});
        assert!(engine.handle(&adjacent).is_err());
        adjacent["filter"] = json!(12);
        assert_eq!(engine.handle(&adjacent)?, 0);
        engine.handle(&json!({"op":"mark","id":id,"index":0}))?;
        engine.handle(&run)?;
        engine.handle(&json!({"op":"cancel"}))?;
        assert!(engine.finish().is_err());
        assert_eq!(engine.handle(&list)?["reviewed"], 1);
        Ok(())
    }

    #[test]
    fn intake_is_metadata_only_and_invalid_inputs_leave_review_marks_intact() -> Result<()> {
        let dir = tempfile::tempdir_in(std::env::current_dir()?)?;
        let left = dir.path().join("a.txt");
        let right = dir.path().join("b.txt");
        fs::write(&left, "a")?;
        fs::write(&right, "b")?;
        let mut engine = Engine::default();
        let inputs = |paths: Value| json!({"op":"inputs","paths":paths});
        assert_eq!(
            engine.handle(&inputs(json!([left, right])))?["folders"],
            false
        );
        assert!(engine.comparison.is_none() && engine.job.is_none());
        engine.handle(&json!({"op":"compare","paths":[left,right],"shares":false}))?;
        let id = engine.finish()?["id"].clone();
        engine.handle(&json!({"op":"mark","id":id,"index":0}))?;
        for invalid in [
            json!([left, dir.path()]),
            json!([left, dir.path().join("missing")]),
            json!([left, right, left, right]),
            json!([r"..\relative"]),
        ] {
            assert!(engine.handle(&inputs(invalid)).is_err());
        }
        let page = engine.handle(&json!({"op":"rows","id":id,"query":"","offset":0,"filter":0}))?;
        assert_eq!(page["reviewed"], 1);
        assert_eq!(
            page["rows"][0]["digests"][0],
            blake3::hash(b"a").to_hex().to_string()
        );
        Ok(())
    }

    #[test]
    fn adjacent_uses_filtered_positions_and_skips_identical_files_and_folders() -> Result<()> {
        let dir = tempfile::tempdir_in(std::env::current_dir()?)?;
        let roots = ["left", "right"].map(|name| dir.path().join(name));
        for path in &roots {
            fs::create_dir(path)?;
            fs::write(path.join("b.txt"), "same")?;
        }
        fs::write(roots[0].join("a.txt"), "a")?;
        fs::create_dir(roots[0].join("c"))?;
        fs::write(roots[1].join("d.txt"), "d")?;
        let mut comparison = scan::compare(roots.to_vec(), false, &mut Progress::default())?;
        assert_eq!(comparison.adjacent(0, "", 0, false)?, 3);
        assert_eq!(comparison.adjacent(2, "", 0, true)?, 2);
        assert_eq!(comparison.adjacent(0, ".txt", 3, false)?, 0);
        comparison.mark(3)?;
        assert_eq!(comparison.adjacent(1, "", 0, false)?, 0);
        assert!(comparison.adjacent(6, "", 0, false).is_err());
        Ok(())
    }

    #[test]
    fn unavailable_roots_do_not_convert_unknown_to_missing() -> Result<()> {
        let dir = tempfile::tempdir_in(std::env::current_dir()?)?;
        let roots = ["a", "b", "offline"].map(|n| dir.path().join(n));
        for (path, value) in roots.iter().zip(["one", "two"]) {
            fs::create_dir(path)?;
            fs::write(path.join("same"), "x")?;
            fs::write(path.join("change"), value)?;
        }
        let scan = scan::compare(roots.to_vec(), false, &mut Progress::default())?;
        assert_eq!(scan.summary()["unknown"], 2);
        assert_eq!(scan.summary()["conflicts"], 1);
        assert_eq!(scan.list(4, "", 0)?["total"], 0);
        assert_eq!(scan.list(5, "SAME", 0)?["total"], 1);
        Ok(())
    }
}
