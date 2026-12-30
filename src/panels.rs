use super::*;
use compare::{Content, Item};
use pulse_ui::{self as kit, Palette};

const ROW: f32 = 54.;

fn tint(t: Palette, status: Status) -> Color32 {
    match status {
        Status::Same => t.sub,
        Status::Changed => t.series[1],
        Status::Conflict | Status::TypeConflict => t.danger,
        Status::Left => t.series[2],
        Status::Right => t.series[0],
        Status::Third => t.series[3],
        Status::Missing(_) => t.series[4],
        Status::Skipped | Status::Partial => t.warning,
    }
}

fn caption(item: &Item) -> String {
    if let Item::File { size, hash } = item {
        format!("{}   ·   {}", kit::bytes(*size), &hash.to_hex()[..10])
    } else {
        item.describe()
    }
}

fn copy_options(ui: &mut Ui, pair: &Row, side: usize) {
    let name = SIDES[side];
    if let Some(entry) = &pair.entries[side] {
        if ui.button(format!("Copy {name} path")).clicked() {
            ui.ctx().copy_text(pair.paths[side].display().to_string());
            ui.close();
        }
        if let Item::File { hash, .. } = entry
            && ui.button(format!("Copy {name} BLAKE3")).clicked()
        {
            ui.ctx().copy_text(hash.to_string());
            ui.close();
        }
    }
}

fn side_color(t: Palette, side: usize) -> Color32 {
    [t.series[2], t.series[0], t.series[3]][side]
}

fn relation(row: &Row, pair: [usize; 2]) -> String {
    match row.pair_status(pair) {
        Status::Left => format!("{} only", SIDES[pair[0]]),
        Status::Right => format!("{} only", SIDES[pair[1]]),
        Status::Same if row.entries[pair[0]].is_none() => "Both absent".into(),
        status => status.label().into(),
    }
}

fn row(ui: &mut Ui, t: Palette, pair: &Row, selected: bool, reviewed: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
    response.widget_info(|| {
        WidgetInfo::selected(
            WidgetType::SelectableLabel,
            ui.is_enabled(),
            selected,
            &pair.name,
        )
    });
    let status = tint(t, pair.status);
    let bg = if selected {
        t.hover
    } else if response.hovered() || response.has_focus() {
        t.surface
    } else {
        t.panel
    };
    ui.painter().rect_filled(rect, 6, bg);
    let width = rect.width() / pair.entries.len() as f32;
    let mut label = pair.status.label().to_owned();
    if pair.status.conflict() && pair.unknown() {
        label.push_str(" + unknown");
    }
    if reviewed {
        label.push_str("  ·  Reviewed");
    }
    let top = Rect::from_min_size(rect.min + vec2(10., 4.), vec2(rect.width() - 20., 21.));
    kit::text(
        ui,
        Rect::from_min_max(top.min, top.max - vec2(206., 0.)),
        &pair.name,
        kit::bold(kit::BODY),
        t.ink,
        Align::Min,
    );
    kit::text(
        ui,
        Rect::from_min_max(top.right_top() - vec2(206., 0.), top.max),
        &label,
        kit::bold(kit::CAPTION),
        status,
        Align::Max,
    );
    for (i, item) in pair.entries.iter().enumerate() {
        let bounds = Rect::from_min_size(
            rect.min + vec2(10. + width * i as f32, 28.),
            vec2(width - 18., 21.),
        );
        let color = match item {
            Some(Item::Unavailable(_)) => t.warning,
            None => t.sub,
            _ => side_color(t, i),
        };
        let summary = item
            .as_ref()
            .map(caption)
            .unwrap_or_else(|| "Absent".into());
        kit::text(
            ui,
            bounds,
            &format!("{}  ·  {summary}", SIDES[i]),
            FontId::proportional(kit::CAPTION),
            color,
            Align::Min,
        );
    }
    if response.has_focus() {
        ui.painter()
            .rect_stroke(rect, 4, Stroke::new(1_f32, t.accent), StrokeKind::Inside);
    }
    response
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_ui(|ui| {
            ui.set_max_width(520.);
            ui.label(kit::section(&pair.name));
            for (side, entry) in pair.entries.iter().enumerate() {
                ui.label(format!("{}: {}", SIDES[side], pair.paths[side].display()));
                ui.label(kit::small(
                    t,
                    entry
                        .as_ref()
                        .map(Item::detail)
                        .unwrap_or_else(|| "Absent".into()),
                ));
            }
        })
}

impl App {
    fn choices(&mut self, ui: &mut Ui, t: Palette) {
        let ctx = ui.ctx().clone();
        kit::header(ui, "Compare", |ui| {
            if ui
                .add_enabled_ui(self.ready(), |ui| kit::primary(ui, t, "Compare"))
                .inner
                .on_hover_text("Compare now  (Ctrl+Enter or F5)")
                .clicked()
            {
                self.run(&ctx);
            }
            if ui.button("Swap").clicked() {
                self.paths.swap(0, 1);
                self.clear_result();
                if self.ready() {
                    self.run(&ctx);
                }
            }
            if ui
                .button(if self.third {
                    "Remove third"
                } else {
                    "+ Third location"
                })
                .clicked()
            {
                self.third = !self.third;
                self.paths[2].clear();
                self.clear_result();
            }
            if kit::glyph_button(ui, "\u{e711}", "Clear paths").clicked() {
                self.paths = Default::default();
                self.clear_result();
            }
        });
        ui.columns(self.sides(), |columns| {
            for (i, col) in columns.iter_mut().enumerate() {
                kit::card(t)
                    .inner_margin(Margin::symmetric(12, 10))
                    .show(col, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(SIDES[i])
                                    .color(side_color(t, i))
                                    .font(kit::bold(kit::SECTION)),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if kit::glyph_button(ui, "\u{e8b7}", "Choose a folder").clicked() {
                                    self.pick(&ctx, i, true);
                                }
                                if kit::glyph_button(
                                    ui,
                                    "\u{e8a5}",
                                    [
                                        "Choose a file  (Ctrl+O)",
                                        "Choose a file  (Ctrl+Shift+O)",
                                        "Choose a file",
                                    ][i],
                                )
                                .clicked()
                                {
                                    self.pick(&ctx, i, false);
                                }
                            });
                        });
                        let response = ui.add_sized(
                            [ui.available_width(), kit::CONTROL],
                            TextEdit::singleline(&mut self.paths[i]).hint_text("Drive or UNC path"),
                        );
                        if response.changed() {
                            self.clear_result();
                        }
                        if !self.paths[i].is_empty() {
                            response.on_hover_text(&self.paths[i]);
                        }
                    });
            }
        });
    }

    pub(super) fn compare_page(&mut self, ui: &mut Ui, t: Palette) {
        self.choices(ui, t);
        let Some(result) = self.comparison.clone() else {
            ui.add_space(kit::UNIT);
            kit::empty(
                ui,
                t,
                "\u{e8aa}",
                "Drop two or three files or folders",
                "Compare local, synced and mapped folders or a trusted \\\\server\\share. Use the same kind at every location. Contents decide equality, not clocks. Nothing is synced, changed or selected as a winner.",
            );
            return;
        };
        for issue in &result.root_issues {
            ui.add(Label::new(RichText::new(issue).color(t.warning)).truncate())
                .on_hover_text(issue);
        }
        let old = (self.filter, self.query.clone());
        ui.horizontal_wrapped(|ui| {
            kit::badge(ui, t, &format!("{} different", result.differences));
            if result.conflicts > 0
                && ui.button(RichText::new(format!("{} conflicts", result.conflicts)).color(t.danger))
                    .on_hover_text("Diverging bytes or types. No winner is assumed.")
                    .clicked()
            {
                self.filter = Filter::Conflicts;
                self.query.clear();
            }
            if result.skipped > 0
                && ui
                    .button(RichText::new(format!("{} unknown", result.skipped)).color(t.warning))
                    .on_hover_text("Unavailable sources are never counted as absent. Known conflicts may also have unknowns.")
                    .clicked()
            {
                self.filter = Filter::Skipped;
                self.query.clear();
            }
            ComboBox::from_id_salt("filter")
                .width(132.)
                .selected_text(self.filter.label())
                .show_ui(ui, |ui| {
                    for filter in [
                        Filter::ToReview,
                        Filter::Differences,
                        Filter::Conflicts,
                        Filter::Missing,
                        Filter::LeftOnly,
                        Filter::RightOnly,
                    ] {
                        ui.selectable_value(&mut self.filter, filter, filter.label());
                    }
                    if self.third {
                        ui.selectable_value(&mut self.filter, Filter::ThirdOnly, Filter::ThirdOnly.label());
                        for pair in PAIRS {
                            let filter = Filter::Pair(pair);
                            ui.selectable_value(&mut self.filter, filter, filter.label());
                        }
                    }
                    for filter in [Filter::Same, Filter::Skipped, Filter::All] {
                        ui.selectable_value(&mut self.filter, filter, filter.label());
                    }
                });
        });
        ui.horizontal(|ui| {
            kit::search(
                ui,
                &mut self.query,
                "Filter paths  ·  Ctrl+F",
                (ui.available_width() - 72.).max(145.),
            );
            if kit::glyph_button(ui, "\u{e711}", "Clear search").clicked() {
                self.query.clear();
            }
        });
        if self.filter != old.0 || self.query != old.1 {
            self.refilter();
        }
        if self.visible.is_empty() {
            let empty = result.rows.is_empty();
            kit::empty(
                ui,
                t,
                "\u{e721}",
                if empty {
                    if result.root_issues.is_empty() {
                        "Folders are empty"
                    } else {
                        "No readable entries"
                    }
                } else {
                    "No matching paths"
                },
                if empty {
                    "Press F5 after making changes."
                } else {
                    "Try All paths or clear the search text."
                },
            );
            return;
        }
        ui.label(kit::small(
            t,
            format!(
                "{} of {}  ·  {} reviewed  ·  Select a row to inspect. Right-click for paths and hashes.",
                self.visible.len(), result.rows.len(), self.reviewed.len()
            ),
        ))
        .on_hover_text(result.roots.iter().enumerate().map(|(i, path)| format!("{}: {}", SIDES[i], path.display())).collect::<Vec<_>>().join("\n"));
        ui.spacing_mut().item_spacing.y = 4.;
        ScrollArea::vertical()
            .id_salt("pairs")
            .auto_shrink([false, false])
            .show_rows(ui, ROW, self.visible.len(), |ui, range| {
                for position in range {
                    let index = self.visible[position];
                    let pair = &result.rows[index];
                    let response = row(
                        ui,
                        t,
                        pair,
                        self.active == Some(index),
                        self.reviewed.contains(&index),
                    );
                    if response.clicked() {
                        self.inspect(ui.ctx(), index);
                    }
                    response.context_menu(|ui| {
                        if ui.button("Inspect versions").clicked() {
                            self.inspect(ui.ctx(), index);
                            ui.close();
                        }
                        for side in 0..pair.entries.len() {
                            copy_options(ui, pair, side);
                        }
                    });
                }
            });
    }

    pub(super) fn inspect_page(&mut self, ui: &mut Ui, t: Palette) {
        let (Some(comparison), Some(index)) = (self.comparison.clone(), self.active) else {
            kit::empty(
                ui,
                t,
                "\u{e721}",
                "Choose versions to inspect",
                "Compare two files or select a path in your results.",
            );
            if kit::primary(ui, t, "Compare").clicked() {
                self.page = COMPARE;
            }
            return;
        };
        let pair = &comparison.rows[index];
        ui.horizontal(|ui| {
            if ui
                .button(if comparison.directory {
                    "Results"
                } else {
                    "Paths"
                })
                .on_hover_text("Back  (Esc)")
                .clicked()
            {
                self.page = COMPARE;
            }
            if comparison.directory {
                if kit::glyph_button(ui, "\u{e76b}", "Previous changed file  (Alt+Left)").clicked()
                {
                    self.next_file(ui.ctx(), true);
                }
                if kit::glyph_button(ui, "\u{e76c}", "Next changed file  (Alt+Right)").clicked() {
                    self.next_file(ui.ctx(), false);
                }
            }
            ui.colored_label(tint(t, pair.status), pair.status.label());
            let mut reviewed = self.reviewed.contains(&index);
            if ui
                .checkbox(&mut reviewed, "Reviewed")
                .on_hover_text(
                    "Mark for this scan only. Use To review to find remaining differences.",
                )
                .changed()
            {
                if reviewed {
                    self.reviewed.insert(index);
                } else {
                    self.reviewed.remove(&index);
                }
                if self.filter == Filter::ToReview {
                    self.refilter();
                }
            }
            ui.add(Label::new(kit::section(&pair.name)).truncate())
                .on_hover_text(&pair.name);
        });
        if self.third {
            ui.horizontal_wrapped(|ui| {
                for sides @ [a, b] in PAIRS {
                    let label =
                        format!("{} / {}  ·  {}", SIDES[a], SIDES[b], relation(pair, sides));
                    if ui.selectable_label(self.pair == sides, label).clicked()
                        && self.pair != sides
                    {
                        self.inspect_pair(ui.ctx(), index, sides);
                    }
                }
            });
        }
        for (side, entry) in pair.entries.iter().enumerate() {
            if let Some(Item::Unavailable(reason)) = entry {
                let issue = format!("{}: {reason}", SIDES[side]);
                ui.add(Label::new(RichText::new(&issue).color(t.warning)).truncate())
                    .on_hover_text(issue);
            }
        }
        ui.columns(2, |columns| {
            for (i, col) in self.pair.into_iter().zip(columns.iter_mut()) {
                let item = pair.entries[i].as_ref();
                let title = pair.paths[i]
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy();
                let path = pair.paths[i].display().to_string();
                let frame = kit::card(t)
                    .inner_margin(Margin::symmetric(12, 9))
                    .show(col, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.spacing_mut().item_spacing.y = 3.;
                        let text = format!("{}  ·  {title}", SIDES[i]);
                        ui.add(
                            Label::new(
                                RichText::new(text)
                                    .color(side_color(t, i))
                                    .font(kit::bold(kit::BODY)),
                            )
                            .truncate(),
                        )
                        .on_hover_text(&path);
                        let summary = item.map(caption).unwrap_or_else(|| "Not present".into());
                        ui.add(Label::new(kit::small(t, summary)).truncate())
                            .on_hover_text(item.map(Item::detail).unwrap_or_default());
                    });
                if item.is_some() {
                    frame
                        .response
                        .interact(Sense::click())
                        .context_menu(|ui| copy_options(ui, pair, i));
                }
            }
        });
        if let Some(preview) = &mut self.preview {
            if let Some(message) = &preview.warning {
                ui.add(Label::new(RichText::new(message).color(t.warning)).truncate())
                    .on_hover_text(message);
            }
            match &mut preview.content {
                Content::Lines(view) => view.show(ui, t),
                Content::Image(view) => view.show(ui, t),
            }
        } else if pair.pair_status(self.pair) == Status::Skipped {
            ui.label("Check access, reconnect the share or make the file available offline. Press F5 to rescan.");
        } else if pair.pair_status(self.pair) == Status::TypeConflict {
            ui.label("A folder and a file share this path. Their contents cannot be aligned.");
        } else if self.pair.iter().all(|&s| pair.entries[s].is_none()) {
            ui.label("Neither of these locations contains this path.");
        } else if self
            .pair
            .iter()
            .any(|&s| matches!(pair.entries[s], Some(Item::Folder)))
        {
            let prefix = format!("{}\\", pair.name);
            ui.label("Folder rows compare existence and type. Children are compared separately.");
            if ui.button("Show children in results").clicked() {
                self.query = prefix;
                self.filter = Filter::All;
                self.refilter();
                self.page = COMPARE;
            }
        }
    }
}

pub(super) fn guide(ui: &mut Ui, t: Palette) {
    ui.heading("Comparison guide");
    ScrollArea::vertical().show(ui, |ui| {
        for (title, message) in [
            ("Read-only review", "Drop two or three files or folders. Add Third location to compare another copy. Ctrl+O and Ctrl+Shift+O pick left and right files. Ctrl+Enter compares; F5 rescans."),
            ("Conflict or missing?", "Different readable copies or types conflict, even if two match. An absent copy alone is not a conflict. Time stamps and majority never decide a winner. Inspect each pair, mark paths Reviewed, then use To review. Rescanning clears marks."),
            ("Networks and sync", "Use trusted mapped drives or \\\\server\\share paths. Windows may authenticate to a share. Unknown means not verified, not absent. Check permissions or make online-only files available on this device before rescanning."),
            ("Folders", "Relative paths match exactly, including case. Files are checked by size and BLAKE3 content. Folders describe their own existence and type, not the state of every child. Check skipped links or unreadable paths before trusting a result."),
            ("Text and documents", "Inserted or removed lines are shaded, with stronger color on edited spans. Use the column slider for long lines. Word and OpenDocument show extracted body text; changes in layout or embedded objects can still change the file hash."),
            ("Images", "Split shows originals. Overlay mixes right over left. Changes isolates the mask; Highlight tints changed RGBA pixels. Drag to pan. Double-click to fit. The outline marks the current region."),
            ("Navigate", "F7 and Shift+F7 move through text blocks or image regions. Alt+Left and Alt+Right move through changed files in the current filter. Esc goes back to the results. Ctrl+B collapses navigation."),
        ] {
            kit::panel(ui, t, |ui| { ui.label(kit::section(title)); ui.label(message); });
        }
    });
}
