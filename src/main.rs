#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod compare;
mod documents;
mod images;
mod panels;
mod text;
mod work;

use anyhow::Result;
use compare::{Comparison, Preview, Status};
use pulse_ui::{Shell, eframe, egui::*};
use std::{path::PathBuf, sync::Arc};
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
    Differences,
    LeftOnly,
    RightOnly,
    Changed,
    Same,
    Skipped,
    All,
}

impl Filter {
    fn label(self) -> &'static str {
        match self {
            Self::Differences => "Differences",
            Self::LeftOnly => "Left only",
            Self::RightOnly => "Right only",
            Self::Changed => "Changed",
            Self::Same => "Same",
            Self::Skipped => "Skipped",
            Self::All => "All paths",
        }
    }

    fn matches(self, status: Status) -> bool {
        match self {
            Self::Differences => !matches!(status, Status::Same | Status::Skipped),
            Self::LeftOnly => status == Status::Left,
            Self::RightOnly => status == Status::Right,
            Self::Changed => matches!(status, Status::Changed | Status::TypeConflict),
            Self::Same => status == Status::Same,
            Self::Skipped => status == Status::Skipped,
            Self::All => true,
        }
    }
}

struct App {
    shell: Shell,
    page: usize,
    paths: [String; 2],
    comparison: Option<Arc<Comparison>>,
    visible: Vec<usize>,
    query: String,
    filter: Filter,
    active: Option<usize>,
    preview: Option<Box<Preview>>,
    job: Option<Job<Output>>,
    error: Option<String>,
}

impl App {
    fn new(ctx: &Context, shell: Shell) -> Self {
        let mut args = std::env::args_os().skip(1);
        let paths = std::array::from_fn(|_| {
            args.next()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default()
        });
        let mut app = Self {
            shell,
            page: COMPARE,
            paths,
            comparison: None,
            visible: Vec::new(),
            query: String::new(),
            filter: Filter::All,
            active: None,
            preview: None,
            job: None,
            error: None,
        };
        if app.ready() {
            app.run(ctx);
        }
        app
    }

    fn ready(&self) -> bool {
        self.paths.iter().all(|v| !v.is_empty())
    }

    fn clear_result(&mut self) {
        self.comparison = None;
        self.preview = None;
        self.active = None;
        self.error = None;
        self.page = COMPARE;
    }

    fn run(&mut self, ctx: &Context) {
        if self.job.is_some() || !self.ready() {
            return;
        }
        self.clear_result();
        let roots = self.paths.each_ref().map(PathBuf::from);
        let worker_ctx = ctx.clone();
        self.job = Some(Job::start(
            ctx,
            "Comparing file contents…",
            true,
            move |p| {
                let comparison = compare::compare(roots, p)?;
                let preview = if comparison.directory {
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
            let dialog = rfd::FileDialog::new().set_title(if side == 0 {
                "Choose left side"
            } else {
                "Choose right side"
            });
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
        let pair = result.rows[index].clone();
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
                        (self.filter.matches(row.status) && filter.matches(&row.name))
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
                self.page = if result.directory { COMPARE } else { INSPECT };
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
            self.clear_result();
            if dropped.len() == 1 {
                let side = if self.paths[0].is_empty() {
                    0
                } else if self.paths[1].is_empty() {
                    1
                } else {
                    usize::from(
                        ctx.pointer_hover_pos()
                            .is_some_and(|pos| pos.x > ctx.content_rect().center().x),
                    )
                };
                self.paths[side] = dropped[0].display().to_string();
            } else {
                self.paths = [0, 1].map(|i| dropped[i].display().to_string());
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
