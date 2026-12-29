use super::*;
use compare::{Content, Item, Pair};
use pulse_ui::{self as kit, Palette};

const ROW: f32 = 54.;

fn tint(t: Palette, status: Status) -> Color32 {
    match status {
        Status::Same => t.sub,
        Status::Changed => t.series[1],
        Status::TypeConflict => t.danger,
        Status::Left => t.series[2],
        Status::Right => t.series[0],
        Status::Skipped => t.warning,
    }
}

fn caption(item: &Item) -> String {
    if let Item::File { size, hash } = item {
        format!("{}   ·   {}", kit::bytes(*size), &hash.to_hex()[..10])
    } else {
        item.describe()
    }
}

fn copy_options(ui: &mut Ui, pair: &Pair, side: usize) {
    let name = ["left", "right"][side];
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

fn row(ui: &mut Ui, t: Palette, pair: &Pair, selected: bool) -> Response {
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
    let width = (rect.width() - 118.) * 0.5;
    let middle = Rect::from_center_size(rect.center(), vec2(116., rect.height()));
    ui.painter()
        .rect_filled(middle, 3, t.panel.lerp_to_gamma(status, 0.1));
    kit::text(
        ui,
        middle.shrink(4.),
        pair.status.label(),
        kit::bold(kit::CAPTION),
        status,
        Align::Center,
    );
    for (i, item) in pair.entries.iter().enumerate() {
        let top = rect.min + vec2((width + 118.) * i as f32, 0.);
        let side = Rect::from_min_size(top, vec2(width, rect.height()));
        ui.painter()
            .rect_filled(side, 5, if item.is_some() { bg } else { t.base });
        match item {
            Some(item) => {
                let name = if pair.paths[0].file_name() != pair.paths[1].file_name() {
                    pair.paths[i]
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                } else {
                    (&pair.name).into()
                };
                let line = |y| Rect::from_min_size(top + vec2(12., y), vec2(width - 22., 21.));
                let color = if pair.status == Status::Same {
                    t.ink
                } else {
                    [t.series[2], t.series[0]][i]
                };
                kit::text(ui, line(5.), &name, kit::bold(kit::BODY), color, Align::Min);
                kit::text(
                    ui,
                    line(28.),
                    &caption(item),
                    FontId::proportional(kit::CAPTION),
                    t.sub,
                    Align::Min,
                );
            }
            None => kit::text(
                ui,
                side,
                "—",
                FontId::proportional(16.),
                t.sub,
                Align::Center,
            ),
        }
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
                if let Some(item) = entry {
                    ui.label(pair.paths[side].display().to_string());
                    ui.label(kit::small(t, item.detail()));
                }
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
            if kit::glyph_button(ui, "\u{e711}", "Clear both paths").clicked() {
                self.paths = [String::new(), String::new()];
                self.clear_result();
            }
        });
        ui.columns(2, |columns| {
            for (i, col) in columns.iter_mut().enumerate() {
                kit::card(t)
                    .inner_margin(Margin::symmetric(12, 10))
                    .show(col, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(["Left", "Right"][i])
                                    .color([t.series[2], t.series[0]][i])
                                    .font(kit::bold(kit::SECTION)),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if kit::glyph_button(ui, "\u{e8b7}", "Choose a folder").clicked() {
                                    self.pick(&ctx, i, true);
                                }
                                if kit::glyph_button(
                                    ui,
                                    "\u{e8a5}",
                                    ["Choose a file  (Ctrl+O)", "Choose a file  (Ctrl+Shift+O)"][i],
                                )
                                .clicked()
                                {
                                    self.pick(&ctx, i, false);
                                }
                            });
                        });
                        let response = ui.add_sized(
                            [ui.available_width(), kit::CONTROL],
                            TextEdit::singleline(&mut self.paths[i])
                                .hint_text("File or folder path"),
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
                "Drop two files or two folders",
                "Choose the same kind on both sides. Compare folder trees, inspect document text or highlight changed image pixels. Your files stay untouched.",
            );
            return;
        };
        let old = (self.filter, self.query.clone());
        ui.horizontal_wrapped(|ui| {
            kit::badge(ui, t, &format!("{} different", result.differences));
            ui.label(kit::small(
                t,
                format!(
                    "{} same",
                    result.rows.len() - result.differences - result.skipped
                ),
            ));
            if result.skipped > 0
                && ui
                    .button(RichText::new(format!("{} skipped", result.skipped)).color(t.warning))
                    .on_hover_text("Show unreadable paths and reparse points")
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
                        Filter::Differences,
                        Filter::Changed,
                        Filter::LeftOnly,
                        Filter::RightOnly,
                        Filter::Same,
                        Filter::Skipped,
                        Filter::All,
                    ] {
                        ui.selectable_value(&mut self.filter, filter, filter.label());
                    }
                });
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
                    "Both folders are empty"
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
                "{} shown  ·  Select a row to inspect. Right-click for paths and full hashes.",
                self.visible.len()
            ),
        ))
        .on_hover_text(format!(
            "Left: {}\nRight: {}",
            result.roots[0].display(),
            result.roots[1].display()
        ));
        ui.spacing_mut().item_spacing.y = 4.;
        ScrollArea::vertical()
            .id_salt("pairs")
            .auto_shrink([false, false])
            .show_rows(ui, ROW, self.visible.len(), |ui, range| {
                for position in range {
                    let index = self.visible[position];
                    let pair = &result.rows[index];
                    let response = row(ui, t, pair, self.active == Some(index));
                    if response.clicked() {
                        self.inspect(ui.ctx(), index);
                    }
                    response.context_menu(|ui| {
                        if ui.button("Inspect both sides").clicked() {
                            self.inspect(ui.ctx(), index);
                            ui.close();
                        }
                        copy_options(ui, pair, 0);
                        copy_options(ui, pair, 1);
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
                "Choose a pair first",
                "Compare two files or select a result in a folder comparison.",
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
            ui.add(Label::new(kit::section(&pair.name)).truncate())
                .on_hover_text(&pair.name);
        });
        ui.columns(2, |columns| {
            for (i, col) in columns.iter_mut().enumerate() {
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
                        let text = format!("{}  ·  {title}", ["Left", "Right"][i]);
                        ui.add(
                            Label::new(
                                RichText::new(text)
                                    .color([t.series[2], t.series[0]][i])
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
        } else if pair.status == Status::Skipped {
            for item in pair.entries.iter().flatten() {
                if let Item::Unavailable(message) = item {
                    ui.colored_label(t.warning, message);
                }
            }
        } else if pair.status == Status::TypeConflict {
            ui.label("A folder and a file share this path. Their contents cannot be aligned.");
        } else if !pair.viewable() {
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
            ("Compare without changing either side", "Drop a pair or use the file and folder buttons. Ctrl+O and Ctrl+Shift+O pick left and right files. Ctrl+Enter compares; F5 rescans."),
            ("Folders", "Relative paths match exactly, including case. Files are checked by size and BLAKE3 content. Folders describe their own existence and type, not the state of every child. Check skipped links or unreadable paths before trusting a result."),
            ("Text and documents", "Inserted or removed lines are shaded, with stronger color on edited spans. Use the column slider for long lines. Word and OpenDocument show extracted body text; changes in layout or embedded objects can still change the file hash."),
            ("Images", "Split shows originals. Overlay mixes right over left. Changes isolates the mask; Highlight tints changed RGBA pixels. Drag to pan. Double-click to fit. The outline marks the current region."),
            ("Navigate", "F7 and Shift+F7 move through text blocks or image regions. Alt+Left and Alt+Right move through changed files in the current filter. Esc goes back to the results. Ctrl+B collapses navigation."),
        ] {
            kit::panel(ui, t, |ui| { ui.label(kit::section(title)); ui.label(message); });
        }
    });
}
