use crate::{
    engine::{EXTENSIONS, Plan},
    options,
    queue::{Entry, LIMIT, Queue, State},
};
use pulse_ui::{self as p, Palette, Shell, eframe, egui::*};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

pub struct App {
    shell: Shell,
    page: usize,
    queue: Queue,
    plan: Plan,
    texture: Option<(u64, TextureHandle)>,
    focus_row: bool,
    details: bool,
    closing: bool,
}

impl App {
    pub fn new(shell: Shell) -> Self {
        Self {
            shell,
            page: 0,
            queue: Queue::default(),
            plan: Plan::default(),
            texture: None,
            focus_row: false,
            details: false,
            closing: false,
        }
    }

    fn add(&mut self, files: Vec<PathBuf>) {
        if self.queue.busy() {
            self.shell
                .notice("Wait for the batch to finish or cancel it before adding files.");
            return;
        }
        self.page = 0;
        self.details = false;
        self.focus_row = true;
        let skipped = self.queue.add(files);
        if skipped > 0 {
            self.shell.notice(format!(
                "Skipped {skipped} duplicate or excess files. Queue limit: {LIMIT}."
            ));
        }
    }

    fn browse(&mut self) {
        if let Some(files) = rfd::FileDialog::new()
            .set_title("Add files to the queue")
            .add_filter(options::PICKER, EXTENSIONS)
            .pick_files()
        {
            self.add(files);
        }
    }

    fn destination(&mut self) {
        if let Some(folder) = rfd::FileDialog::new()
            .set_title("Save new copies in…")
            .pick_folder()
        {
            self.plan.folder = Some(folder);
        }
    }

    fn input(&mut self, ctx: &Context) {
        let files = p::dropped(ctx);
        if !files.is_empty() {
            self.add(files);
        }
        if self.details {
            return;
        }
        let ctrl = |key| ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, key));
        if self.queue.busy() {
            if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
                self.queue.cancel();
            }
        } else if ctrl(Key::O) {
            self.browse();
        } else if self.page == 0 {
            if ctrl(Key::D) {
                self.destination();
            }
            if ctrl(Key::Enter) {
                self.queue.start(&self.plan);
            }
        }
        if self.page == 0 && !self.queue.items.is_empty() {
            if ctrl(Key::I) {
                self.details = true;
            }
            if ctrl(Key::ArrowUp) {
                self.queue.selected = self.queue.selected.saturating_sub(1);
                self.focus_row = true;
            }
            if ctrl(Key::ArrowDown) {
                self.queue.selected = (self.queue.selected + 1).min(self.queue.items.len() - 1);
                self.focus_row = true;
            }
        }
    }

    fn load_texture(&mut self, ctx: &Context) {
        let Some(item) = self.queue.current() else {
            self.texture = None;
            return;
        };
        if self.texture.as_ref().is_some_and(|(id, _)| *id == item.id) {
            return;
        }
        self.texture = item
            .preview
            .as_ref()
            .and_then(|preview| preview.pixels.as_ref())
            .map(|pixels| {
                (
                    item.id,
                    ctx.load_texture("source preview", pixels.clone(), TextureOptions::LINEAR),
                )
            });
    }

    fn setup(&mut self, ui: &mut Ui) {
        let t = self.shell.t;
        let editable = !self.queue.busy();
        TopBottomPanel::bottom("destination")
            .frame(spacer(0, 10))
            .exact_height(116.)
            .show_separator_line(false)
            .show_inside(ui, |ui| {
                block(ui, t, 10, |ui| {
                    ui.spacing_mut().item_spacing.y = 3.;
                    ui.horizontal(|ui| {
                        ui.label(p::section("Save to"));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.add_enabled_ui(editable, |ui| {
                                if ui
                                    .button("Choose…")
                                    .on_hover_text("Choose a folder (Ctrl+D)")
                                    .clicked()
                                {
                                    self.destination();
                                }
                                if self.plan.folder.is_some()
                                    && p::glyph_button(
                                        ui,
                                        "\u{e7a7}",
                                        "Reset: beside each original",
                                    )
                                    .clicked()
                                {
                                    self.plan.folder = None;
                                }
                            });
                        });
                    });
                    let destination = self.plan.folder.as_deref().map_or_else(
                        || "Beside each original".into(),
                        |path| path.display().to_string(),
                    );
                    line(ui, destination, t.ink);
                    line(
                        ui,
                        format!(
                            "New copy: name - converted.{}",
                            self.plan.settings.extension()
                        ),
                        t.sub,
                    );
                })
            });
        block(ui, t, 12, |ui| {
            ui.horizontal(|ui| {
                ui.label(p::section("Output"));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add_enabled(editable, Button::new("Defaults").small())
                        .clicked()
                    {
                        self.plan.settings = Default::default();
                    }
                });
            });
            ScrollArea::vertical()
                .id_salt("settings")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 6.;
                    ui.spacing_mut().interact_size.y = 30.;
                    ui.add_enabled_ui(editable, |ui| options::show(ui, t, &mut self.plan.settings));
                });
        });
    }

    fn footer(&mut self, ui: &mut Ui) {
        let t = self.shell.t;
        let count = self.queue.items.len();
        let pending = self.queue.outstanding();
        let failed = self
            .queue
            .items
            .iter()
            .filter(|e| matches!(e.state, State::Failed(_)))
            .count();
        let canceled = self
            .queue
            .items
            .iter()
            .filter(|e| matches!(e.state, State::Canceled))
            .count();
        let (text, fraction) = if self.queue.stopping() || self.closing {
            ("Stopping safely · keeping completed files…".into(), 0.)
        } else if let Some(progress) = self.queue.progress() {
            progress
        } else if count == 0 {
            ("Works offline · Originals stay untouched".into(), 0.)
        } else {
            let saved = count - pending;
            let mut summary = format!("{saved} of {count} saved");
            if failed > 0 {
                summary.push_str(&format!(" · {failed} failed"));
            }
            if canceled > 0 {
                summary.push_str(&format!(" · {canceled} canceled"));
            }
            if pending == 0 {
                summary.push_str(" · See Saved files");
            }
            (summary, saved as f32 / count as f32)
        };
        ui.horizontal(|ui| {
            ui.allocate_ui_with_layout(
                vec2((ui.available_width() - 176.).max(100.), 44.),
                Layout::top_down(Align::Min),
                |ui| {
                    ui.spacing_mut().item_spacing.y = 6.;
                    line(ui, text, if failed > 0 { t.danger } else { t.ink });
                    p::meter(ui, t, fraction, if self.queue.busy() { t.accent } else { t.series[0] });
                },
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if self.queue.busy() {
                    if ui.add_enabled(!self.queue.stopping(), Button::new("Cancel batch"))
                        .on_hover_text("Ask Windows to stop the active transcode (Esc)").clicked() {
                        self.queue.cancel();
                    }
                } else {
                    let caption = if count == 0 { "Convert".into() } else if pending == 0 {
                        "Convert again".into()
                    } else {
                        format!("Convert ({pending})")
                    };
                    ui.add_enabled_ui(count > 0, |ui| {
                        if p::primary(ui, t, &caption).on_hover_text("Convert unsaved items, or make another set if all are saved (Ctrl+Enter)").clicked() {
                            self.queue.start(&self.plan);
                        }
                    });
                }
            });
        });
    }

    fn list(&mut self, ui: &mut Ui) {
        let t = self.shell.t;
        if self.queue.items.is_empty() {
            block(ui, t, 16, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(((ui.available_height() - 215.) * 0.45).max(0.));
                    ui.label(
                        RichText::new(options::ICON)
                            .font(p::symbol(46.))
                            .color(t.accent),
                    );
                    ui.label(p::section(options::DROP));
                    ui.label(p::small(t, options::INPUTS));
                    if p::primary(ui, t, "Browse files…").clicked() {
                        self.browse();
                    }
                    ui.label(p::small(t, format!("Ctrl+O · up to {LIMIT} local files")));
                });
            });
            return;
        }
        let height = (ui.available_height() * 0.38).clamp(150., 228.);
        TopBottomPanel::bottom("inspector")
            .frame(spacer(0, 10))
            .exact_height(height)
            .show_separator_line(false)
            .show_inside(ui, |ui| self.inspector(ui));
        let mut remove = false;
        block(ui, t, 10, |ui| {
            ui.spacing_mut().item_spacing.y = 4.;
            ui.horizontal(|ui| {
                ui.label(p::section("Queue"));
                p::badge(ui, t, &self.queue.items.len().to_string());
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    remove = ui
                        .add_enabled(!self.queue.busy(), Button::new("Remove").small())
                        .on_hover_text("Remove the selected row without deleting files (Delete)")
                        .clicked();
                });
            });
            let mut scroll = ScrollArea::vertical()
                .id_salt("queue")
                .auto_shrink([false, false]);
            if self.focus_row {
                let top = self.queue.selected as f32 * 60. - ui.available_height() / 2. + 30.;
                scroll = scroll.vertical_scroll_offset(top.max(0.));
            }
            scroll.show_rows(ui, 56., self.queue.items.len(), |ui, rows| {
                for index in rows {
                    let item = &self.queue.items[index];
                    let selected = index == self.queue.selected;
                    let response = row(ui, t, item, selected, self.queue.step(item.id));
                    if selected && self.focus_row {
                        response.request_focus();
                        self.focus_row = false;
                    }
                    if response.clicked() {
                        response.request_focus();
                        self.queue.selected = index;
                        self.details = response.double_clicked();
                        ui.ctx().request_repaint();
                    }
                    if response.has_focus()
                        && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Delete))
                    {
                        self.queue.selected = index;
                        remove = true;
                    }
                }
            });
        });
        if remove {
            self.queue.remove();
            self.focus_row = true;
        }
    }

    fn inspector(&mut self, ui: &mut Ui) {
        let t = self.shell.t;
        self.load_texture(ui.ctx());
        let Some(item) = self.queue.current() else {
            return;
        };
        block(ui, t, 10, |ui| {
            ui.horizontal_top(|ui| {
                let size = vec2(
                    (ui.available_width() * 0.32).min(248.),
                    ui.available_height(),
                );
                let response = frame(ui, t, size, self.texture.as_ref());
                self.details |= response
                    .on_hover_text("Inspect the source and output (Ctrl+I)")
                    .clicked();
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 3.;
                    if let Some(preview) = &item.preview {
                        line(ui, preview.summary.clone(), t.ink);
                        line(ui, preview.details.clone(), t.sub);
                    } else {
                        line(ui, item.name(), t.ink);
                    }
                    match &item.state {
                        State::Failed(error) => line(ui, error.clone(), t.danger),
                        State::Canceled => {
                            line(ui, "Canceled · Convert to retry".into(), t.warning)
                        }
                        State::Saved(export) => line(
                            ui,
                            format!("Saved · {} · {}", p::bytes(export.bytes), export.details),
                            t.series[0],
                        ),
                        _ => {
                            if let Some(preview) = &item.preview {
                                line(
                                    ui,
                                    format!("→ {}", preview.target(&self.plan.settings)),
                                    t.accent,
                                );
                            } else {
                                line(ui, "Waiting for preview…".into(), t.sub);
                            }
                        }
                    }
                    ui.horizontal(|ui| {
                        self.details |= ui.button("Details").clicked();
                        if let State::Saved(export) = &item.state
                            && ui.button("Show file").clicked()
                        {
                            reveal(&mut self.shell, &export.path);
                        }
                    });
                });
            });
        });
    }

    fn dialog(&mut self, ctx: &Context) {
        self.load_texture(ctx);
        let Some(item) = self.queue.current() else {
            self.details = false;
            return;
        };
        let t = self.shell.t;
        let dialog = Modal::new("file details".into()).frame(p::card(t)).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 100.).min(644.));
            let close = ui.horizontal(|ui| {
                ui.label(p::section("File details"));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.button("Close").clicked()).inner
            }).inner;
            ScrollArea::vertical().max_height((ctx.content_rect().height() - 140.).max(160.)).show(ui, |ui| {
                ui.label(RichText::new(item.path.display().to_string()).font(p::bold(p::BODY)));
                if let Some(preview) = &item.preview {
                    ui.label(format!("{} · {}", preview.summary, preview.details));
                    if preview.pixels.is_some() {
                        frame(ui, t, vec2(ui.available_width(), 250.), self.texture.as_ref());
                    } else {
                        ui.label(p::small(t, "Preview unavailable. You can still try converting this file."));
                    }
                    ui.label(p::small(t, format!("Current output settings: {}", preview.target(&self.plan.settings))));
                }
                match &item.state {
                    State::Saved(export) => {
                        ui.separator();
                        ui.colored_label(t.series[0], format!("Saved · {} · {}", export.details, p::bytes(export.bytes)));
                        ui.label(export.path.display().to_string());
                        ui.horizontal(|ui| {
                            if ui.button("Show in folder").clicked() { reveal(&mut self.shell, &export.path); }
                            if ui.button("Copy path").clicked() { ctx.copy_text(export.path.display().to_string()); }
                        });
                    }
                    State::Failed(error) => {
                        ui.colored_label(t.danger, error);
                        ui.label(p::small(t, "Check the source, output settings or folder and convert again. Saved rows are skipped."));
                    }
                    State::Canceled => { ui.label("Canceled. Convert again to include this file."); }
                    _ => {}
                }
            });
            close
        });
        if dialog.inner || dialog.should_close() {
            self.details = false;
        }
    }

    fn convert_page(&mut self, ui: &mut Ui) {
        p::header(ui, options::TITLE, |ui| {
            ui.add_enabled_ui(!self.queue.busy(), |ui| {
                if ui.button("Add files…").on_hover_text("Ctrl+O").clicked() {
                    self.browse();
                }
                if ui
                    .add_enabled(!self.queue.items.is_empty(), Button::new("Clear queue"))
                    .on_hover_text("Remove all rows without deleting files")
                    .clicked()
                {
                    self.queue.clear();
                }
            });
        });
        TopBottomPanel::bottom("batch")
            .frame(spacer(0, 12))
            .exact_height(60.)
            .show_separator_line(false)
            .show_inside(ui, |ui| self.footer(ui));
        SidePanel::right("outputs")
            .frame(spacer(12, 0))
            .exact_width((ui.available_width() * 0.37).clamp(266., 340.))
            .resizable(false)
            .show_separator_line(false)
            .show_inside(ui, |ui| self.setup(ui));
        self.list(ui);
    }

    fn saved(&mut self, ui: &mut Ui) {
        let t = self.shell.t;
        p::header(ui, "Saved files", |ui| {
            if ui
                .add_enabled(!self.queue.history.is_empty(), Button::new("Clear list"))
                .on_hover_text("Does not delete files")
                .clicked()
            {
                self.queue.history.clear();
            }
        });
        if self.queue.history.is_empty() {
            p::empty(
                ui,
                t,
                "\u{e8b7}",
                "No saved copies in this list",
                "Completed conversions appear here until you clear the list or close the app.",
            );
            if p::primary(ui, t, "Go to queue").clicked() {
                self.page = 0;
            }
            return;
        }
        ui.label(p::small(
            t,
            "This session · newest first · click a file to show it in Explorer",
        ));
        ScrollArea::vertical().show_rows(ui, 62., self.queue.history.len(), |ui, rows| {
            for index in rows {
                let output = &self.queue.history[index];
                ui.horizontal(|ui| {
                    if p::glyph_button(ui, "\u{e8c8}", "Copy full path").clicked() {
                        ui.ctx().copy_text(output.path.display().to_string());
                        self.shell.notice("Output path copied.");
                    }
                    let name = output
                        .path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy();
                    let subtitle = format!("{} · {}", p::bytes(output.bytes), output.details);
                    if p::item(ui, t, &name, &subtitle, false)
                        .on_hover_text(output.path.display().to_string())
                        .clicked()
                    {
                        reveal(&mut self.shell, &output.path);
                    }
                });
            }
        });
    }

    fn help(&self, ui: &mut Ui) {
        let t = self.shell.t;
        p::header(ui, "How to convert", |_| {});
        ScrollArea::vertical().show(ui, |ui| {
            p::panel(ui, t, |ui| {
                ui.label(p::section("Batch workflow"));
                ui.label("Drop local files or press Ctrl+O. Select a row to preview it. Set one output profile and choose a folder with Ctrl+D, or save beside each original. Press Ctrl+Enter to start. Esc stops the batch.");
                ui.label("Only unsaved rows are processed. Once all succeed, Convert again makes another set. Each output gets a new name; numbered copies resolve collisions. Removing rows and clearing lists never deletes your files.");
            });
            p::panel(ui, t, |ui| {
                ui.label(p::section("Keyboard"));
                ui.label("Ctrl+Up / Down: select a row    ·    Ctrl+I: file details    ·    Delete: remove focused row\nCtrl+B: toggle sidebar    ·    Tab / Shift+Tab: move focus    ·    Esc: close details");
            });
            for &(title, content) in options::HELP {
                p::panel(ui, t, |ui| {
                    ui.label(p::section(title));
                    ui.label(content);
                });
            }
            ui.label(p::small(t, "Files are processed locally. Only appearance settings persist; the queue and saved list are not stored."));
        });
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        if ctx.input(|i| i.viewport().close_requested()) && self.queue.active() {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.closing = true;
            self.details = false;
            self.page = 0;
            self.queue.cancel();
        }
        self.shell.nav(
            ctx,
            &mut self.page,
            &[
                (options::ICON, "Convert"),
                ("\u{e8b7}", "Saved files"),
                ("\u{e897}", "Help"),
            ],
            "Ctrl+O   Add files\nCtrl+Enter   Convert\nEsc   Cancel batch",
        );
        if !self.closing {
            self.input(ctx);
        }
        let t = self.shell.t;
        p::body(t).show(ctx, |ui| {
            if self.closing {
                ui.disable();
            }
            match self.page {
                0 => self.convert_page(ui),
                1 => self.saved(ui),
                _ => self.help(ui),
            }
        });
        if self.details {
            self.dialog(ctx);
        }
        if ctx.input(|i| !i.raw.hovered_files.is_empty()) {
            Area::new("drop".into())
                .order(Order::Foreground)
                .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    p::card(t)
                        .stroke(Stroke::new(2_f32, t.accent))
                        .show(ui, |ui| {
                            ui.label(p::section(if self.queue.busy() {
                                "Wait for the batch to finish"
                            } else {
                                options::DROP
                            }));
                        });
                });
        }
        let active = self.queue.active();
        self.queue.tick(self.closing);
        if self.closing && !self.queue.active() {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        } else if active || self.queue.active() {
            ctx.request_repaint_after(Duration::from_millis(55));
        }
        self.shell.finish(ctx);
    }
}

fn spacer(left: i8, top: i8) -> Frame {
    Frame::NONE.inner_margin(Margin {
        left,
        top,
        ..Margin::ZERO
    })
}

fn block(ui: &mut Ui, t: Palette, margin: i8, content: impl FnOnce(&mut Ui)) {
    p::card(t)
        .inner_margin(Margin::same(margin))
        .show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            content(ui);
        });
}

fn reveal(shell: &mut Shell, path: &Path) {
    if let Err(error) = p::native::reveal(path) {
        shell.notice(format!("Could not show the saved file: {error}"));
    }
}

fn line(ui: &mut Ui, text: String, color: Color32) {
    ui.add(Label::new(RichText::new(&text).size(14.).color(color)).truncate())
        .on_hover_text(text);
}

fn row(
    ui: &mut Ui,
    t: Palette,
    entry: &Entry,
    selected: bool,
    step: Option<(&str, u8)>,
) -> Response {
    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 56.), Sense::click());
    let (state, color) = match entry.state {
        State::Ready if step.is_some() => ("Checking".into(), t.sub),
        State::Ready => ("Ready".into(), t.sub),
        State::Queued => ("Queued".into(), t.sub),
        State::Converting => (format!("{}%", step.unwrap_or_default().1), t.accent),
        State::Saved(_) => ("Saved".into(), t.series[0]),
        State::Failed(_) => ("Failed".into(), t.danger),
        State::Canceled => ("Canceled".into(), t.warning),
    };
    let name = entry.name();
    r.widget_info(|| {
        WidgetInfo::selected(
            WidgetType::SelectableLabel,
            true,
            selected,
            format!("{name}, {state}"),
        )
    });
    let fill = if selected {
        t.hover
    } else if r.hovered() || r.has_focus() {
        t.surface
    } else {
        t.panel
    };
    ui.painter().rect_filled(rect, p::RADIUS, fill);
    if r.has_focus() {
        ui.painter().rect_stroke(
            rect,
            p::RADIUS,
            Stroke::new(1_f32, t.accent),
            StrokeKind::Inside,
        );
    }
    let status = Rect::from_center_size(pos2(rect.right() - 49., rect.center().y), vec2(80., 25.));
    ui.painter()
        .rect_filled(status, 6., t.panel.lerp_to_gamma(color, 0.10));
    p::text(ui, status, &state, p::bold(13.), color, Align::Center);
    let text = |y| {
        Rect::from_min_size(
            rect.min + vec2(10., y),
            vec2((rect.width() - 106.).max(1.), 21.),
        )
    };
    p::text(
        ui,
        text(6.),
        &name,
        p::bold(15.),
        if selected { t.accent } else { t.ink },
        Align::Min,
    );
    let subtitle = match &entry.state {
        State::Failed(error) => error.clone(),
        State::Saved(copy) => format!("{} · {}", p::bytes(copy.bytes), copy.details),
        State::Converting => step.unwrap_or_default().0.into(),
        _ => entry.preview.as_ref().map_or_else(
            || entry.path.display().to_string(),
            |preview| preview.summary.clone(),
        ),
    };
    p::text(
        ui,
        text(28.),
        &subtitle,
        FontId::proportional(13.),
        t.sub,
        Align::Min,
    );
    r.on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(format!("{}\n{subtitle}", entry.path.display()))
}

fn frame(ui: &mut Ui, t: Palette, size: Vec2, texture: Option<&(u64, TextureHandle)>) -> Response {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let painter = ui.painter();
    painter.rect_filled(rect, p::RADIUS, t.surface);
    if let Some((_, texture)) = texture {
        let native = texture.size_vec2();
        let fit = ((rect.width() - 6.) / native.x).min((rect.height() - 6.) / native.y);
        let picture = Rect::from_center_size(rect.center(), native * fit.max(0.));
        painter.image(
            texture.id(),
            picture,
            Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
            Color32::WHITE,
        );
    } else {
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            options::ICON,
            p::symbol(30.),
            t.sub,
        );
    }
    response.on_hover_cursor(CursorIcon::PointingHand)
}
