#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod compare;
mod documents;
mod images;
mod panels;
mod text;
mod work;

use anyhow::Result;
use compare::{Comparison, PAIRS, Preview, Row, SIDES, Status};
use pulse_ui::{Shell, eframe, egui::*};
use std::{collections::HashSet, path::PathBuf, sync::Arc};
use work::Job;

const COMPARE: usize = 0;
const INSPECT: usize = 1;

fn main() {
    pulse_ui::run("Delta", |cc, shell| App::new(&cc.egui_ctx, shell));
}

enum Output {
    Compared(Arc<Comparison>, Option<Box<Preview>>),
    Preview(usize, Box<Preview>),
    Picked(usize, Option<PathBuf>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Filter {
    ToReview,
    Differences,
    Conflicts,
    Missing,
    LeftOnly,
    RightOnly,
    ThirdOnly,
    Pair([usize; 2]),
    Same,
    Skipped,
    All,
}

impl Filter {
    fn label(self) -> &'static str {
        match self {
            Self::ToReview => "To review",
            Self::Differences => "Differences",
            Self::Conflicts => "Conflicts",
            Self::Missing => "Missing copies",
            Self::LeftOnly => "Left only",
            Self::RightOnly => "Right only",
            Self::ThirdOnly => "Third only",
            Self::Pair([0, 1]) => "Left ≠ Right",
            Self::Pair([0, 2]) => "Left ≠ Third",
            Self::Pair(_) => "Right ≠ Third",
            Self::Same => "Same",
            Self::Skipped => "Unknown",
            Self::All => "All paths",
        }
    }

    fn matches(self, row: &Row, reviewed: bool) -> bool {
        let status = row.status;
        match self {
            Self::ToReview => !reviewed && status != Status::Same,
            Self::Differences => status.different(),
            Self::Conflicts => status.conflict(),
            Self::Missing => row.entries.iter().any(Option::is_none),
            Self::LeftOnly => status == Status::Left,
            Self::RightOnly => status == Status::Right,
            Self::ThirdOnly => status == Status::Third,
            Self::Pair(pair) => row.pair_status(pair).different(),
            Self::Same => status == Status::Same,
            Self::Skipped => row.unknown(),
            Self::All => true,
        }
    }
}

struct App {
    shell: Shell,
    page: usize,
    paths: [String; 3],
    third: bool,
    comparison: Option<Arc<Comparison>>,
    visible: Vec<usize>,
    query: String,
    filter: Filter,
    active: Option<usize>,
    pair: [usize; 2],
    reviewed: HashSet<usize>,
    preview: Option<Box<Preview>>,
    job: Option<Job<Output>>,
    error: Option<String>,
}

impl App {
    fn new(ctx: &Context, shell: Shell) -> Self {
        let mut args = std::env::args_os().skip(1);
        let paths: [String; 3] = std::array::from_fn(|_| {
            args.next()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default()
        });
        let mut app = Self {
            shell,
            page: COMPARE,
            third: !paths[2].is_empty(),
            paths,
            comparison: None,
            visible: Vec::new(),
            query: String::new(),
            filter: Filter::All,
            active: None,
            pair: PAIRS[0],
            reviewed: HashSet::new(),
            preview: None,
            job: None,
            error: None,
        };
        if app.ready() {
            app.run(ctx);
        }
        app
    }

    fn sides(&self) -> usize {
        if self.third { 3 } else { 2 }
    }

    fn ready(&self) -> bool {
        self.paths[..self.sides()]
            .iter()
            .all(|v| !v.trim().is_empty())
    }

    fn clear_result(&mut self) {
        self.comparison = None;
        self.preview = None;
        self.active = None;
        self.reviewed.clear();
        self.visible.clear();
        self.error = None;
        self.page = COMPARE;
    }

    fn run(&mut self, ctx: &Context) {
        if self.job.is_some() || !self.ready() {
            return;
        }
        self.clear_result();
        let roots: Vec<_> = self.paths[..self.sides()]
            .iter()
            .map(PathBuf::from)
            .collect();
        let worker_ctx = ctx.clone();
        self.job = Some(Job::start(
            ctx,
            "Comparing file contents…",
            true,
            move |p| {
                let comparison = compare::compare(roots, p)?;
                let preview = if comparison.directory || comparison.roots.len() == 3 {
                    None
                } else {
                    Some(Box::new(compare::preview(
                        &comparison.rows[0],
                        &worker_ctx,
                        p,
                    )?))
                };
                Ok(Output::Compared(Arc::new(comparison), preview))
            },
        ));
        ctx.request_repaint();
    }

    fn pick(&mut self, ctx: &Context, side: usize, folder: bool) {
        self.job = Some(Job::start(ctx, "Choose a path…", false, move |_| {
            let dialog = rfd::FileDialog::new().set_title(format!("{} location", SIDES[side]));
            Ok(Output::Picked(
                side,
                if folder {
                    dialog.pick_folder()
                } else {
                    dialog.pick_file()
                },
            ))
        }));
        ctx.request_repaint();
    }

    fn inspect(&mut self, ctx: &Context, index: usize) {
        let Some(result) = &self.comparison else {
            return;
        };
        let sides = match self.filter {
            Filter::Pair(pair) => pair,
            _ => result.rows[index].best_pair(),
        };
        self.inspect_pair(ctx, index, sides);
    }

    fn inspect_pair(&mut self, ctx: &Context, index: usize, sides: [usize; 2]) {
        let Some(result) = &self.comparison else {
            return;
        };
        let pair = result.rows[index].select(sides);
        self.pair = sides;
        self.page = INSPECT;
        self.active = Some(index);
        self.preview = None;
        self.error = None;
        if !pair.viewable() {
            return;
        }
        let worker_ctx = ctx.clone();
        self.job = Some(Job::start(
            ctx,
            "Preparing visual comparison…",
            true,
            move |p| {
                Ok(Output::Preview(
                    index,
                    Box::new(compare::preview(&pair, &worker_ctx, p)?),
                ))
            },
        ));
        ctx.request_repaint();
    }

    fn next_file(&mut self, ctx: &Context, backwards: bool) {
        let Some(result) = &self.comparison else {
            return;
        };
        let current = self.active.unwrap_or_default();
        let mut files = self.visible.iter().copied().filter(|&i| {
            let pair = &result.rows[i];
            pair.viewable() && pair.status != Status::Same
        });
        let next = if backwards {
            files
                .clone()
                .rev()
                .find(|&i| i < current)
                .or_else(|| files.next_back())
        } else {
            files
                .clone()
                .find(|&i| i > current)
                .or_else(|| files.next())
        };
        if let Some(index) = next {
            self.inspect(ctx, index);
        } else {
            self.shell.notice("No changed files in this filter.");
        }
    }

    fn refilter(&mut self) {
        self.visible.clear();
        if let Some(comparison) = &self.comparison {
            let mut filter = pulse_ui::TextFilter::new(&self.query);
            self.visible.extend(
                comparison
                    .rows
                    .iter()
                    .enumerate()
                    .filter_map(|(index, row)| {
                        let reviewed =
                            self.filter == Filter::ToReview && self.reviewed.contains(&index);
                        (self.filter.matches(row, reviewed) && filter.matches(&row.name))
                            .then_some(index)
                    }),
            );
        }
    }

    fn receive(&mut self, outcome: Result<Output>) {
        self.job = None;
        match outcome {
            Err(err) => self.error = Some(format!("{err:#}")),
            Ok(Output::Picked(side, Some(path))) => {
                self.clear_result();
                self.paths[side] = path.display().to_string();
            }
            Ok(Output::Picked(_, None)) => {}
            Ok(Output::Compared(result, preview)) => {
                self.filter = if result.differences > 0 && result.skipped == 0 {
                    Filter::Differences
                } else {
                    Filter::All
                };
                self.query.clear();
                self.page = if preview.is_some() { INSPECT } else { COMPARE };
                self.pair = PAIRS[0];
                self.active = preview.as_ref().map(|_| 0);
                self.preview = preview;
                self.comparison = Some(result);
                self.refilter();
            }
            Ok(Output::Preview(index, preview)) => {
                self.active = Some(index);
                self.preview = Some(preview);
                self.page = INSPECT;
            }
        }
    }

    fn events(&mut self, ctx: &Context) {
        if let Some(outcome) = self.job.as_ref().and_then(Job::poll) {
            self.receive(outcome);
        }
        if self.job.is_some() {
            return;
        }
        let dropped = pulse_ui::dropped(ctx);
        if !dropped.is_empty() {
            if dropped.len() > 3 {
                self.shell
                    .notice("Drop up to three files or three folders at a time.");
                return;
            }
            self.clear_result();
            if dropped.len() == 1 {
                let count = self.sides();
                let side = self.paths[..count]
                    .iter()
                    .position(String::is_empty)
                    .unwrap_or_else(|| {
                        let rect = ctx.available_rect();
                        let x = ctx.pointer_hover_pos().map_or(0., |pos| pos.x - rect.min.x);
                        ((x / rect.width() * count as f32) as usize).min(count - 1)
                    });
                self.paths[side] = dropped[0].display().to_string();
            } else {
                self.third = dropped.len() == 3;
                self.paths = std::array::from_fn(|i| {
                    dropped
                        .get(i)
                        .map(|p| p.display().to_string())
                        .unwrap_or_default()
                });
                self.run(ctx);
            }
            return;
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::CTRL | Modifiers::SHIFT, Key::O)) {
            self.pick(ctx, 1, false);
        } else if ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::O)) {
            self.pick(ctx, 0, false);
        } else if ctx.input_mut(|i| {
            i.consume_key(Modifiers::CTRL, Key::Enter) || i.consume_key(Modifiers::NONE, Key::F5)
        }) {
            self.run(ctx);
        } else if self.page == INSPECT {
            if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
                self.page = COMPARE;
            } else if self.comparison.as_ref().is_some_and(|c| c.directory) {
                if ctx.input_mut(|i| i.consume_key(Modifiers::ALT, Key::ArrowLeft)) {
                    self.next_file(ctx, true);
                } else if ctx.input_mut(|i| i.consume_key(Modifiers::ALT, Key::ArrowRight)) {
                    self.next_file(ctx, false);
                }
            }
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        self.events(ctx);
        self.shell.nav(
            ctx,
            &mut self.page,
            &[
                ("\u{e8aa}", "Compare"),
                ("\u{e721}", "Inspect"),
                ("\u{e897}", "Guide"),
            ],
            "Ctrl+Enter  Compare\nCtrl+F  Filter paths\nF7  Next difference",
        );
        let t = self.shell.t;
        pulse_ui::body(t).show(ctx, |ui| {
            if let Some(job) = &self.job {
                ui.heading("Comparing");
                pulse_ui::panel(ui, t, |ui| job.show(ui));
                return;
            }
            if let Some(error) = self.error.clone() {
                ui.horizontal(|ui| {
                    if ui.small_button("Dismiss").clicked() {
                        self.error = None;
                    }
                    if ui.small_button("Copy").clicked() {
                        ctx.copy_text(error.clone());
                    }
                    ui.add(Label::new(RichText::new(&error).color(t.danger)).truncate())
                        .on_hover_text(error);
                });
            }
            match self.page {
                COMPARE => self.compare_page(ui, t),
                INSPECT => self.inspect_page(ui, t),
                _ => panels::guide(ui, t),
            }
        });
        self.shell.finish(ctx);
    }
}

#[cfg(test)]
fn fixture() -> anyhow::Result<tempfile::TempDir> {
    let target = std::env::current_dir()?.join("target");
    std::fs::create_dir_all(&target)?;
    Ok(tempfile::TempDir::new_in(target)?)
}
