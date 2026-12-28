use super::*;
use ely_core::layout::{ScrollModel, ScrollPlace, ScrollSource, Scrollbar, ScrollbarVisibility};
use ely_editor::FindOptions;
use ely_editor::FindWidget;
use ely_editor::find_all;
use ely_git::DiffLine;
use ely_git::FindSpan;
use gpui::Axis;
use gpui::Hsla;
use gpui::ImageSource;
use gpui::ObjectFit;
use gpui::Pixels;
use gpui::Role;
use gpui::ScrollStrategy;
use gpui::img;
use gpui::rgba;
use gpui_kit::component::Disableable as _;
use std::rc::Rc;

const IMAGE_ZOOM_MIN: f32 = 0.1;
const IMAGE_ZOOM_MAX: f32 = 8.0;
const IMAGE_ZOOM_STEP: f32 = 0.25;

pub(super) struct DiffRowsCache {
    split: bool,
    full: bool,
    open: Vec<usize>,
    folded_code: Vec<(DiffSide, usize)>,
    rows: Rc<Vec<usize>>,
}

fn change_rows_for(file: &FileView, split: bool, full: bool, open: Vec<usize>) -> Rc<Vec<usize>> {
    let folded_code = file.diff_code_folds.clone();
    if let Some(cache) = file.diff_rows.borrow().as_ref()
        && cache.split == split
        && cache.full == full
        && cache.open == open
        && cache.folded_code == folded_code
    {
        return cache.rows.clone();
    }
    let Some(stretches) = file.diff.clone() else {
        return Rc::new(Vec::new());
    };
    let rows = Rc::new(diff_change_rows(stretches, open.clone(), folded_code.clone(), split, full));
    *file.diff_rows.borrow_mut() = Some(DiffRowsCache { split, full, open, folded_code, rows: rows.clone() });
    rows
}

impl Grove {
    /// The visible detail surface a find box can search right now.
    fn find_target(&self) -> Option<FindTarget> {
        let file = self.view().file_key.as_ref().and_then(|key| self.view().file_map.get(key))?;
        match self.state().mode {
            Mode::Files => {
                if matches!(&file.data.content, FileContent::Image(_)) {
                    return None;
                }
                let markdown = super::markdown::is_markdown(&file.data.path) && matches!(&file.data.content, FileContent::Text(_));
                if markdown && file.markdown_preview {
                    return None;
                }
                file.editor.as_ref().map(|_| FindTarget::Preview)
            }
            Mode::Changes => file.diff.as_ref().is_some_and(|diff| !diff.is_empty()).then_some(FindTarget::Diff),
        }
    }

    fn preview_editor(&self) -> Option<Entity<CodeEditor>> {
        self.view().file_key.as_ref().and_then(|key| self.view().file_map.get(key)).and_then(|file| file.editor.clone())
    }

    fn ensure_find_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.find.input.is_some() {
            return;
        }
        let input = cx.new(|cx| TextInput::new(window, cx).placeholder("Find").label("Find"));
        let subscription = cx.subscribe(&input, |this, _, event: &InputEvent, cx| {
            if *event == InputEvent::Changed {
                this.recompute_find(cx);
            }
        });
        self.find.input = Some(input);
        self.find.subscription = Some(subscription);
    }

    fn show_find(&mut self, target: FindTarget, window: &mut Window, cx: &mut Context<Self>) {
        self.ensure_find_input(window, cx);
        self.find.visible = true;
        self.find.target = Some(target);
        if let Some(input) = self.find.input.clone() {
            let focus = input.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
        }
        self.recompute_find(cx);
    }

    fn selected_preview_text(&self, cx: &App) -> Option<String> {
        let editor = self.preview_editor()?;
        let editor = editor.read(cx);
        let selection = editor.selections().last()?;
        find_seed_for_selection(editor.text(), selection.range())
    }

    pub(super) fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.find_target() else {
            return;
        };
        let selected = match target {
            FindTarget::Preview => self.selected_preview_text(cx),
            FindTarget::Diff | FindTarget::Terminal => None,
        };
        self.show_find(target, window, cx);
        if let Some(selected) = selected
            && let Some(input) = self.find.input.clone()
        {
            input.update(cx, |input, cx| input.set_text(selected, cx));
        }
    }

    /// Cmd-F in a terminal searches its scrollback, as Ghostty's find does.
    pub(super) fn open_terminal_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings_open || !self.state().terminal_visible() || self.terminal_entity().is_none() {
            return;
        }
        self.show_find(FindTarget::Terminal, window, cx);
    }

    /// Drops a terminal find without focusing anything, for when its session or dock goes away.
    pub(super) fn forget_terminal_find(&mut self) {
        if self.find.visible && self.find.target == Some(FindTarget::Terminal) {
            self.find.visible = false;
            self.find.matches.clear();
            self.find.current = 0;
            self.find.terminal_matches = 0;
            self.find.terminal_current = None;
            self.find.error = None;
        }
    }

    /// The terminal the dock shows, which a terminal find searches.
    fn terminal_entity(&self) -> Option<Entity<ely_terminal::Terminal>> {
        let view = self.view();
        view.state
            .session
            .and_then(|id| view.session_list.iter().find(|session| session.id == id))
            .and_then(|session| session.terminal.clone())
    }

    pub(super) fn close_find(&mut self, cx: &mut Context<Self>) {
        if !self.find.visible {
            return;
        }
        let terminal = (self.find.target == Some(FindTarget::Terminal)).then(|| self.terminal_entity()).flatten();
        self.find.visible = false;
        self.find.matches.clear();
        self.find.current = 0;
        self.find.terminal_matches = 0;
        self.find.terminal_current = None;
        self.find.error = None;
        if let Some(terminal) = terminal {
            terminal.update(cx, |terminal, cx| terminal.clear_search(cx));
            // The box owned the focus; the dock hands it back to the shell it searched.
            self.workspace_list[self.active].terminal_focus = true;
        }
        if let Some(editor) = self.preview_editor() {
            editor.update(cx, |editor, cx| editor.set_backgrounds(Vec::new(), cx));
        }
        cx.notify();
    }

    pub(super) fn recompute_find(&mut self, cx: &mut Context<Self>) {
        if !self.find.visible {
            return;
        }
        let Some(target) = self.find.target else {
            return;
        };
        let query = self.find.input.as_ref().map(|input| input.read(cx).text().to_string()).unwrap_or_default();
        self.find.query = query.clone();
        let mut matches = Vec::new();
        let mut current = 0;
        let mut terminal_matches = 0;
        let mut terminal_current = None;
        let mut error = None;
        if target == FindTarget::Terminal {
            if let Some(terminal) = self.terminal_entity() {
                let outcome = if query.is_empty() {
                    terminal.update(cx, |terminal, cx| terminal.clear_search(cx));
                    Ok(())
                } else {
                    terminal.update(cx, |terminal, cx| terminal.find(&query, FindOptions::default(), cx)).map(|_| ())
                };
                match outcome {
                    Ok(()) => {
                        let (total, at) = terminal.read(cx).matches();
                        terminal_matches = total;
                        terminal_current = at;
                        current = at.unwrap_or(0);
                    }
                    Err(message) => error = Some(message),
                }
            }
        } else if !query.is_empty() {
            match target {
                FindTarget::Terminal => {}
                FindTarget::Preview => {
                    let Some(editor) = self.preview_editor() else {
                        return;
                    };
                    let text = editor.read(cx).text().to_string();
                    match find_all(&text, &query, FindOptions::default()) {
                        Ok(found) => matches = found.into_iter().map(FindMatch::Preview).collect(),
                        Err(message) => error = Some(message),
                    }
                }
                FindTarget::Diff => {
                    let Some(file) = self.view().file_key.as_ref().and_then(|key| self.view().file_map.get(key)) else {
                        return;
                    };
                    let Some(stretches) = file.diff.as_ref() else {
                        return;
                    };
                    match diff_find_matches(stretches, &query) {
                        Ok(found) => matches = found,
                        Err(message) => error = Some(message),
                    }
                }
            }
        }
        self.find.matches = matches;
        self.find.current = current;
        self.find.terminal_matches = terminal_matches;
        self.find.terminal_current = terminal_current;
        self.find.error = error;
        self.apply_find(cx);
        cx.notify();
    }

    fn step_find(&mut self, next: bool, cx: &mut Context<Self>) {
        if self.find.target == Some(FindTarget::Terminal) {
            let Some(terminal) = self.terminal_entity() else {
                return;
            };
            terminal.update(cx, |terminal, cx| terminal.step(next, cx));
            let (total, at) = terminal.read(cx).matches();
            self.find.terminal_matches = total;
            self.find.terminal_current = at;
            cx.notify();
            return;
        }
        let total = self.find.matches.len();
        if total == 0 {
            return;
        }
        self.find.current = if next { (self.find.current + 1) % total } else { (self.find.current + total - 1) % total };
        self.apply_find(cx);
        cx.notify();
    }

    fn apply_find(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.find.target else {
            return;
        };
        match target {
            FindTarget::Preview => {
                let Some(editor) = self.preview_editor() else {
                    return;
                };
                let text = editor.read(cx).text().to_string();
                let current = self.find.current;
                let colors: Vec<(Range<usize>, Hsla)> = self
                    .find
                    .matches
                    .iter()
                    .enumerate()
                    .filter_map(|(index, hit)| {
                        let FindMatch::Preview(range) = hit else {
                            return None;
                        };
                        let color = if index == current { rgba(0xff9f0a88) } else { rgba(0xffd60a55) };
                        Some((range.clone(), color.into()))
                    })
                    .collect();
                let line = self
                    .find
                    .matches
                    .get(current)
                    .and_then(|hit| {
                        let FindMatch::Preview(range) = hit else {
                            return None;
                        };
                        Some(text[..range.start].bytes().filter(|byte| *byte == b'\n').count())
                    })
                    .unwrap_or(0);
                let has_match = !self.find.matches.is_empty();
                editor.update(cx, |editor, cx| {
                    editor.set_backgrounds(colors, cx);
                    if has_match {
                        editor.scroll_line_to_top(line);
                    }
                });
            }
            FindTarget::Diff => self.apply_diff_find(),
            // The grid holds its own matches and scrolls to them when it finds or steps.
            FindTarget::Terminal => {}
        }
    }

    fn diff_find_spans(&self, split: bool) -> Vec<FindSpan> {
        diff_find_spans_for_matches(&self.find.matches, self.find.current, split)
    }

    fn apply_diff_find(&mut self) {
        let Some(FindMatch::Diff { stretch, hits }) = self.find.matches.get(self.find.current).cloned() else {
            return;
        };
        let (split, full) = {
            let state = self.state();
            (state.split, state.diff_full)
        };
        let hit = if split {
            hits.first()
        } else {
            hits.iter().find(|hit| hit.side == DiffSide::New).or_else(|| hits.first())
        };
        let Some(hit) = hit.cloned() else {
            return;
        };
        let Some(key) = self.view().file_key.clone() else {
            return;
        };
        let Some(file) = self.workspace_list[self.active].file_map.get_mut(&key) else {
            return;
        };
        let Some(stretches) = file.diff.clone() else {
            return;
        };
        if !full && matches!(stretches.get(stretch), Some(Stretch::Folded(_))) {
            file.diff_open.insert(stretch);
        }
        if let Some(row) = diff_match_row(&stretches, &file.diff_open, &hit, split, full) {
            file.diff_scroll.scroll_to_item(row, ScrollStrategy::Nearest);
        }
    }

    pub(super) fn find_overlay(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(input) = self.find.input.as_ref() else {
            return div().into_any_element();
        };
        let (total, current) = match self.find.target {
            Some(FindTarget::Terminal) => (self.find.terminal_matches, self.find.terminal_current),
            _ => {
                let total = self.find.matches.len();
                (total, if total > 0 { Some(self.find.current.min(total - 1)) } else { None })
            }
        };
        let owner = cx.entity().downgrade();
        let step_owner = owner.clone();
        let close_owner = owner;
        let mut widget = FindWidget::new("grove-find", input, current, total)
            .on_step(move |next, _, cx| {
                let _ = step_owner.update(cx, |this, cx| this.step_find(next, cx));
            })
            .on_close(move |_, cx| {
                let _ = close_owner.update(cx, |this, cx| this.close_find(cx));
            });
        if let Some(error) = &self.find.error {
            widget = widget.error(error.clone());
        }
        div().absolute().top(px(SPACE_1_5)).right(px(SPACE_3)).child(widget).into_any_element()
    }

    fn set_image_zoom(&mut self, workspace_id: usize, key: &FileKey, zoom: Option<f32>, cx: &mut Context<Self>) {
        let Some(file) = self
            .workspace_list
            .iter_mut()
            .find(|workspace| workspace.id == workspace_id)
            .and_then(|workspace| workspace.file_map.get_mut(key))
        else {
            return;
        };
        let zoom = zoom.map(clamp_image_zoom);
        if file.image_zoom == zoom {
            return;
        }
        file.image_zoom = zoom;
        cx.notify();
    }

    fn step_image_zoom(&mut self, workspace_id: usize, key: &FileKey, steps: f32, cx: &mut Context<Self>) {
        let Some(file) = self
            .workspace_list
            .iter_mut()
            .find(|workspace| workspace.id == workspace_id)
            .and_then(|workspace| workspace.file_map.get_mut(key))
        else {
            return;
        };
        let current = file.image_zoom.unwrap_or(1.0);
        let zoom = clamp_image_zoom(current + steps * IMAGE_ZOOM_STEP);
        if file.image_zoom == Some(zoom) {
            return;
        }
        file.image_zoom = Some(zoom);
        cx.notify();
    }

    fn image_view(&self, image: &ImageData, source: ImageSource, zoom: Option<f32>) -> AnyElement {
        let dimensions = image.width.zip(image.height).filter(|(width, height)| *width > 0 && *height > 0);
        let effective_zoom = zoom.filter(|_| dimensions.is_some()).map(clamp_image_zoom);
        let metadata = image_metadata_label(image);
        let zoom_label = image_zoom_label(effective_zoom);
        let canvas = match (dimensions, effective_zoom) {
            (Some((width, height)), Some(scale)) => {
                let width = width as f32 * scale;
                let height = height as f32 * scale;
                div().id("file-image-canvas").flex_1().min_w_0().min_h_0().overflow_scroll().bg(rgb(BG)).child(
                    h_flex()
                        .min_w_full()
                        .min_h_full()
                        .w(px(width))
                        .h(px(height))
                        .items_center()
                        .justify_center()
                        .child(img(source).id("file-image").w(px(width)).h(px(height)).flex_shrink_0().object_fit(ObjectFit::Contain)),
                )
            }
            _ => div()
                .id("file-image-fit")
                .flex_1()
                .min_w_0()
                .min_h_0()
                .overflow_hidden()
                .bg(rgb(BG))
                .child(img(source).id("file-image").size_full().object_fit(ObjectFit::Contain)),
        };
        v_flex()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .child(canvas)
            .child(
                h_flex()
                    .id("file-image-metadata")
                    .role(Role::Label)
                    .aria_label(format!("{metadata}; {zoom_label}"))
                    .flex_shrink_0()
                    .min_w_0()
                    .items_center()
                    .gap(px(SPACE_3))
                    .px(px(SPACE_3))
                    .py(px(SPACE_1))
                    .bg(rgb(SURFACE))
                    .border_t_1()
                    .border_color(rgb(BORDER))
                    .refine_style(&self.settings.secondary_ui_style())
                    .text_color(rgb(MUTED))
                    .child(div().min_w_0().flex_1().overflow_hidden().whitespace_nowrap().child(metadata))
                    .child(div().id("file-image-zoom-label").flex_shrink_0().child(zoom_label)),
            )
            .into_any_element()
    }

    fn navigate_diff(&mut self, workspace_id: usize, file_key: &FileKey, target: usize, cx: &mut Context<Self>) {
        let Some(workspace) = self.workspace_list.iter_mut().find(|workspace| workspace.id == workspace_id) else {
            return;
        };
        let (split, full) = (workspace.state.split, workspace.state.diff_full);
        let Some(file) = workspace.file_map.get_mut(file_key) else {
            return;
        };
        let Some(stretches) = file.diff.as_ref() else {
            return;
        };
        let open = open_stretches(stretches, &file.diff_open, full);
        let rows = change_rows_for(file, split, full, open);
        let Some(row) = rows.get(target).copied() else {
            return;
        };
        file.diff_change = Some(target);
        file.diff_scroll.scroll_to_item(row, ScrollStrategy::Center);
        cx.notify();
    }

    pub(super) fn detail(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let message = self.state().mode == Mode::Changes && self.state().file == FileSelection::Message;
        let (title, refresh_id, refresh_label, refresh_target) = if message {
            ("COMMIT_MSG", "refresh-message", "Refresh commit message", RefreshTarget::History)
        } else if self.state().mode == Mode::Files {
            ("FILE", "refresh-preview", "Refresh file preview", RefreshTarget::File)
        } else {
            ("DIFF", "refresh-diff", "Refresh diff", RefreshTarget::File)
        };
        if let Some(notice) = &self.view().error {
            let head = self.chrome(title).child(div().flex_1()).child(self.refresh_button(refresh_id, refresh_label, refresh_target, cx));
            return v_flex().size_full().child(head).child(self.notice(notice.clone())).into_any_element();
        }
        if message {
            let preview = self.state().preview;
            let workspace = self.active;
            let head = self
                .chrome("COMMIT_MSG")
                .child(div().flex_1())
                .child(
                    // The same toolbar position represents the current source/preview mode.
                    self.icon_button(
                        "message-view",
                        if preview { IconName::Eye } else { IconName::FileCode },
                        if preview {
                            "Commit message preview; switch to source"
                        } else {
                            "Commit message source; switch to preview"
                        },
                    )
                    .toggled(preview)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.workspace_list[workspace].state.preview = !preview;
                        cx.notify();
                    })),
                )
                .child(self.refresh_button("refresh-message", "Refresh commit message", RefreshTarget::History, cx));
            let Some(history) = &self.view().history_data else {
                return v_flex().size_full().child(head).child(self.notice("Reading commit…")).into_any_element();
            };
            let body = if preview {
                div()
                    .id("message-markdown")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p(px(SPACE_4))
                    .bg(rgb(0xffffff))
                    .child(super::markdown_theme::render(history.message.clone(), &self.settings.preview, None))
                    .into_any_element()
            } else if let Some(editor) = &self.view().message_editor {
                editor_view(editor, &self.settings, window, cx)
            } else {
                self.notice("Reading message…")
            };
            return v_flex().size_full().child(head).child(div().flex_1().min_h_0().overflow_hidden().child(body)).into_any_element();
        }
        let Some(file) = self.view().file_key.as_ref().and_then(|key| self.view().file_map.get(key)) else {
            let head = self.chrome(title).child(div().flex_1()).child(self.refresh_button(refresh_id, refresh_label, refresh_target, cx));
            return v_flex()
                .size_full()
                .child(head)
                .child(self.notice(if self.view().loading { "Reading selected file…" } else { "Select a file to inspect" }))
                .into_any_element();
        };
        if self.state().mode == Mode::Files {
            let workspace_root = self.view().selected_worktree.clone().or_else(|| self.view().worktree().map(|worktree| worktree.path.clone()));
            let markdown_base = workspace_root.map(|workspace_root| {
                let document_dir = workspace_root.join(&file.data.path).parent().map(Path::to_path_buf).unwrap_or_else(|| workspace_root.clone());
                super::markdown_theme::MarkdownBase { workspace_root, document_dir }
            });
            let markdown = super::markdown::is_markdown(&file.data.path) && matches!(&file.data.content, FileContent::Text(_));
            let preview = markdown && file.markdown_preview;
            let is_image = matches!(&file.data.content, FileContent::Image(_));
            let can_zoom = match &file.data.content {
                FileContent::Image(image) => image.width.zip(image.height).is_some_and(|(width, height)| width > 0 && height > 0),
                _ => false,
            };
            let image_zoom = if can_zoom { file.image_zoom.map(clamp_image_zoom) } else { None };
            let workspace_id = self.view().id;
            let file_key = self.view().file_key.as_ref().unwrap().clone();
            let markdown_key = file_key.clone();
            let image_fit_key = file_key.clone();
            let image_actual_key = file_key.clone();
            let image_zoom_out_key = file_key.clone();
            let image_zoom_in_key = file_key.clone();
            let blame_on = self.state().file_blame;
            let blame_available = file.blame_column.is_some();
            let show_file_blame = file.editor.is_some() && !preview;
            let zoom_out_disabled = !can_zoom || image_zoom.is_some_and(|scale| scale <= IMAGE_ZOOM_MIN);
            let zoom_in_disabled = !can_zoom || image_zoom.is_some_and(|scale| scale >= IMAGE_ZOOM_MAX);
            let head = self
                .chrome("FILE")
                .child(div().flex_1())
                .when(is_image, |head| {
                    head.child(
                        self.text_button("file-image-fit", "Fit", "Fit image to pane")
                            .toggled(image_zoom.is_none())
                            .on_click(cx.listener(move |this, _, _, cx| this.set_image_zoom(workspace_id, &image_fit_key, None, cx))),
                    )
                    .child(
                        self.text_button("file-image-actual", "1:1", "Zoom to 100%")
                            .toggled(image_zoom == Some(1.0))
                            .disabled(!can_zoom)
                            .when(!can_zoom, |button| button.opacity(0.35))
                            .on_click(cx.listener(move |this, _, _, cx| this.set_image_zoom(workspace_id, &image_actual_key, Some(1.0), cx))),
                    )
                    .child(
                        self.icon_button("file-image-zoom-out", IconName::ZoomOut, "Zoom out")
                            .disabled(zoom_out_disabled)
                            .when(zoom_out_disabled, |button| button.opacity(0.35))
                            .on_click(cx.listener(move |this, _, _, cx| this.step_image_zoom(workspace_id, &image_zoom_out_key, -1.0, cx))),
                    )
                    .child(
                        self.icon_button("file-image-zoom-in", IconName::ZoomIn, "Zoom in")
                            .disabled(zoom_in_disabled)
                            .when(zoom_in_disabled, |button| button.opacity(0.35))
                            .on_click(cx.listener(move |this, _, _, cx| this.step_image_zoom(workspace_id, &image_zoom_in_key, 1.0, cx))),
                    )
                })
                .when(markdown, |head| {
                    head.child(
                        self.icon_button(
                            "file-markdown-view",
                            if preview { IconName::Eye } else { IconName::FileCode },
                            if preview { "Markdown preview; switch to source" } else { "Markdown source; switch to preview" },
                        )
                        .toggled(preview)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(file) = this
                                .workspace_list
                                .iter_mut()
                                .find(|workspace| workspace.id == workspace_id)
                                .and_then(|workspace| workspace.file_map.get_mut(&markdown_key))
                            {
                                file.markdown_preview = !preview;
                                cx.notify();
                            }
                        })),
                    )
                })
                .when(show_file_blame, |head| {
                    head.child(
                        self.icon_button("file-blame", IconName::GitBranch, if blame_on { "Hide blame" } else { "Show blame" })
                            .toggled(blame_on)
                            .disabled(!blame_available)
                            .when(!blame_available, |button| button.opacity(0.35))
                            .on_click(cx.listener(move |this, _, _, cx| this.set_file_blame(workspace_id, !blame_on, cx))),
                    )
                })
                .when(!is_image, |head| {
                    head.child(
                        self.icon_button("preview-find", IconName::Search, "Find in preview")
                            .on_click(cx.listener(|this, _, window, cx| this.open_find(window, cx))),
                    )
                })
                .child(self.refresh_button("refresh-preview", "Refresh file preview", RefreshTarget::File, cx));
            let body = match &file.data.content {
                FileContent::Image(image) => match file.image_source.clone() {
                    Some(source) => self.image_view(image, source, file.image_zoom),
                    None => self.notice(content_notice(&file.data.content)),
                },
                FileContent::Text(source) if preview => div()
                    .id("file-markdown-preview")
                    .size_full()
                    .min_w_0()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p(px(SPACE_4))
                    .bg(rgb(0xffffff))
                    .child(super::markdown_theme::render(source.clone(), &self.settings.preview, markdown_base))
                    .into_any_element(),
                _ => file
                    .editor
                    .as_ref()
                    .map(|editor| editor_view(editor, &self.settings, window, cx))
                    .unwrap_or_else(|| self.notice(content_notice(&file.data.content))),
            };
            let show_find = self.find.visible && self.find.target == Some(FindTarget::Preview) && !is_image;
            let body_box = div()
                .relative()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .overflow_hidden()
                .child(body)
                .when(show_find, |body_box| body_box.child(self.find_overlay(cx)));
            return v_flex().size_full().min_w_0().min_h_0().overflow_hidden().child(head).child(body_box).into_any_element();
        }
        let split = self.state().split;
        let full = self.state().diff_full;
        let blame_on = self.state().diff_blame;
        let split_ratio = self.state().diff_split_ratio;
        let workspace_id = self.view().id;
        let file_key = self.view().file_key.as_ref().unwrap().clone();
        let close_file_key = file_key.clone();
        let previous_key = file_key.clone();
        let next_key = file_key.clone();
        let owner = cx.entity().downgrade();
        let close_owner = owner.clone();
        let code_fold_owner = owner.clone();
        let split_owner = owner.clone();
        let code_fold_key = file_key.clone();
        let folded_code: Vec<(DiffSide, usize)> = file.diff_code_folds.to_vec();
        let workspace = self.active;
        let open = file.diff.as_ref().map(|stretches| open_stretches(stretches, &file.diff_open, full)).unwrap_or_default();
        let change_rows = if file.diff.is_some() {
            change_rows_for(file, split, full, open.clone())
        } else {
            Rc::new(Vec::new())
        };
        let blame_old = if blame_on { file.diff_blame_old.clone() } else { None };
        let blame_new = if blame_on { file.diff_blame_new.clone() } else { None };
        let active_change = file.diff_change.filter(|index| *index < change_rows.len());
        let previous_target = active_change.and_then(|index| index.checked_sub(1));
        let next_target = match active_change {
            Some(index) if index + 1 < change_rows.len() => Some(index + 1),
            Some(_) => None,
            None => (!change_rows.is_empty()).then_some(0),
        };
        let head = self
            .chrome("DIFF")
            .child(div().flex_1())
            .child(
                self.icon_button("diff-previous", IconName::ChevronUp, "Previous diff in this file")
                    .disabled(previous_target.is_none())
                    .when(previous_target.is_none(), |button| button.opacity(0.35))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(target) = previous_target {
                            this.navigate_diff(workspace_id, &previous_key, target, cx);
                        }
                    })),
            )
            .child(
                self.icon_button("diff-next", IconName::ChevronDown, "Next diff in this file")
                    .disabled(next_target.is_none())
                    .when(next_target.is_none(), |button| button.opacity(0.35))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(target) = next_target {
                            this.navigate_diff(workspace_id, &next_key, target, cx);
                        }
                    })),
            )
            .child(
                self.icon_button(
                    "diff-layout",
                    if split { IconName::Columns2 } else { IconName::Rows2 },
                    if split {
                        "Side-by-side diff; switch to unified diff"
                    } else {
                        "Unified diff; switch to side-by-side diff"
                    },
                )
                .toggled(split)
                .on_click(cx.listener(move |this, _, _, cx| this.set_diff_layout(workspace, !split, cx))),
            )
            .child(
                self.icon_button(
                    "diff-context",
                    if full { IconName::Minimize2 } else { IconName::ChevronsUpDown },
                    if full { "Full diff; collapse unchanged lines" } else { "Collapsed diff; expand unchanged lines" },
                )
                .toggled(full)
                .on_click(cx.listener(move |this, _, _, cx| this.set_diff_context(workspace, !full, cx))),
            )
            .child(
                self.icon_button("diff-blame", IconName::GitBranch, if blame_on { "Hide blame" } else { "Show blame" })
                    .toggled(blame_on)
                    .on_click(cx.listener(move |this, _, _, cx| this.set_diff_blame(workspace, !blame_on, cx))),
            )
            .child(self.refresh_button("refresh-diff", "Refresh diff", RefreshTarget::File, cx));
        let find_spans = if self.find.visible && self.find.target == Some(FindTarget::Diff) {
            self.diff_find_spans(split)
        } else {
            Vec::new()
        };
        let body = file
            .diff
            .as_ref()
            .filter(|stretches| !stretches.is_empty())
            .map(|stretches| {
                let visibility = if self.settings.editor_always_show_scrollbar {
                    ScrollbarVisibility::Always
                } else {
                    ScrollbarVisibility::Overflow
                };
                let rounded = self.settings.editor_scrollbar_rounded;
                let inset = self.settings.editor_scrollbar_inset;
                let viewer = DiffViewer::from_stretches("file-diff", file.data.path.to_string_lossy().into_owned(), stretches.clone())
                    .headless()
                    .show_caret(false)
                    .gutter_strip(true)
                    .adaptive_gutter(true)
                    .track_scroll(&file.diff_scroll)
                    .scrollbar_style(rounded, inset, visibility)
                    .split_ratio(split_ratio)
                    .on_split_ratio_change(move |ratio, _, cx| {
                        let _ = split_owner.update(cx, |this, cx| this.set_diff_split_ratio(workspace_id, ratio, cx));
                    })
                    .open(open.iter().copied())
                    .on_open(move |stretch, _, cx| {
                        let _ = owner.update(cx, |this, cx| this.open_diff_context(workspace_id, &file_key, stretch, cx));
                    })
                    .on_close(move |stretch, _, cx| {
                        let _ = close_owner.update(cx, |this, cx| this.close_diff_context(workspace_id, &close_file_key, stretch, cx));
                    })
                    // A fully expanded diff reads as plain source: neither fold hints nor hunk range rows disturb it.
                    .fold_controls(!full)
                    .code_folds(true)
                    .folded_code(folded_code)
                    .on_code_fold(move |side, line, _, cx| {
                        let _ = code_fold_owner.update(cx, |this, cx| this.toggle_diff_code_fold(workspace_id, &code_fold_key, side, line, cx));
                    })
                    .hunk_headers(!full)
                    .font_family(self.settings.editor.font_family.clone())
                    .font_size(self.settings.editor.font_size)
                    .font_weight(FontWeight(f32::from(self.settings.editor.font_weight)))
                    .line_height(self.settings.editor.leading())
                    .layout(if split { DiffLayout::Split } else { DiffLayout::Unified })
                    .find_spans(find_spans);
                let viewer = if let Some(highlighter) = file.diff_highlighter.clone() {
                    viewer.highlighter(highlighter)
                } else {
                    viewer
                };
                let viewer = if let Some(blame) = blame_old.clone() { viewer.blame(DiffSide::Old, blame) } else { viewer };
                let viewer = if let Some(blame) = blame_new.clone() { viewer.blame(DiffSide::New, blame) } else { viewer };
                viewer.into_any_element()
            })
            .unwrap_or_else(|| {
                if let Some(error) = file.error.as_ref().or(file.data.notice.as_ref()) {
                    self.notice(error.clone())
                } else if let Some(patch) = &file.data.patch {
                    div()
                        .id("patch-fallback")
                        .size_full()
                        .overflow_scroll()
                        .whitespace_nowrap()
                        .p(px(SPACE_4))
                        .text_color(rgb(MUTED))
                        .refine_style(&self.settings.editor.style())
                        .child(patch.to_string())
                        .into_any_element()
                } else {
                    self.notice(content_notice(&file.data.content))
                }
            });
        let show_find = self.find.visible && self.find.target == Some(FindTarget::Diff);
        v_flex()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .child(head)
            .children(file.data.notice.as_ref().filter(|_| file.diff.as_ref().is_some_and(|diff| !diff.is_empty())).map(|notice| {
                div()
                    .flex_shrink_0()
                    .px(px(SPACE_2))
                    .py(px(SPACE_1))
                    .refine_style(&self.settings.secondary_ui_style())
                    .text_color(rgb(MUTED))
                    .child(notice.clone())
            }))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .overflow_hidden()
                    .child(body)
                    .when(show_find, |body| body.child(self.find_overlay(cx))),
            )
            .into_any_element()
    }
}

fn open_stretches(stretches: &[Stretch], diff_open: &HashSet<usize>, full: bool) -> Vec<usize> {
    stretches
        .iter()
        .enumerate()
        .filter_map(|(index, stretch)| (matches!(stretch, Stretch::Folded(_)) && (full || diff_open.contains(&index))).then_some(index))
        .collect()
}

fn diff_change_rows(stretches: Rc<Vec<Stretch>>, open: Vec<usize>, folded_code: Vec<(DiffSide, usize)>, split: bool, full: bool) -> Vec<usize> {
    DiffViewer::from_stretches("file-diff-changes", "file", stretches)
        .headless()
        .show_caret(false)
        .layout(if split { DiffLayout::Split } else { DiffLayout::Unified })
        .open(open)
        .on_close(|_, _, _| {})
        .fold_controls(!full)
        .code_folds(true)
        .folded_code(folded_code)
        .hunk_headers(!full)
        .change_rows()
}

fn diff_find_matches(stretches: &[Stretch], query: &str) -> Result<Vec<FindMatch>, String> {
    if query.is_empty() {
        return Ok(Vec::new());
    }
    let mut matches = Vec::new();
    for (stretch_index, stretch) in stretches.iter().enumerate() {
        let lines = match stretch {
            Stretch::Hunk { lines, .. } | Stretch::Folded(lines) => lines,
        };
        for line in lines {
            for range in find_all(&line.text, query, FindOptions::default())? {
                let mut hits = Vec::new();
                if let Some(line_number) = line.old {
                    hits.push(DiffFindHit { side: DiffSide::Old, line: line_number, range: range.clone() });
                }
                if let Some(line_number) = line.new {
                    hits.push(DiffFindHit { side: DiffSide::New, line: line_number, range: range.clone() });
                }
                if !hits.is_empty() {
                    matches.push(FindMatch::Diff { stretch: stretch_index, hits });
                }
            }
        }
    }
    Ok(matches)
}

fn diff_find_spans_for_matches(matches: &[FindMatch], current: usize, split: bool) -> Vec<FindSpan> {
    let mut spans = Vec::new();
    for (index, item) in matches.iter().enumerate() {
        let FindMatch::Diff { hits, .. } = item else {
            continue;
        };
        let is_current = index == current;
        if split {
            spans.extend(hits.iter().map(|hit| FindSpan { side: hit.side, line: hit.line, range: hit.range.clone(), current: is_current }));
        } else if let Some(hit) = hits.iter().find(|hit| hit.side == DiffSide::New).or_else(|| hits.first()) {
            spans.push(FindSpan { side: hit.side, line: hit.line, range: hit.range.clone(), current: is_current });
        }
    }
    spans
}

fn diff_line_matches(line: &DiffLine, hit: &DiffFindHit) -> bool {
    match hit.side {
        DiffSide::Old => line.old == Some(hit.line),
        DiffSide::New => line.new == Some(hit.line),
    }
}

fn diff_lines_row(lines: &[DiffLine], mut row: usize, hit: &DiffFindHit, split: bool) -> Result<usize, usize> {
    if split {
        for (left, right) in ely_git::pairs(lines) {
            if left.is_some_and(|line| diff_line_matches(line, hit)) || right.is_some_and(|line| diff_line_matches(line, hit)) {
                return Ok(row);
            }
            row += 1;
            if left.is_some_and(|line| line.no_newline) || right.is_some_and(|line| line.no_newline) {
                row += 1;
            }
        }
    } else {
        for line in lines {
            if diff_line_matches(line, hit) {
                return Ok(row);
            }
            row += 1;
            if line.no_newline {
                row += 1;
            }
        }
    }
    Err(row)
}

fn diff_match_row(stretches: &[Stretch], open: &std::collections::HashSet<usize>, hit: &DiffFindHit, split: bool, full: bool) -> Option<usize> {
    let mut row = 0usize;
    for (stretch_index, stretch) in stretches.iter().enumerate() {
        match stretch {
            Stretch::Hunk { lines, .. } => {
                if !full {
                    row += 1;
                }
                match diff_lines_row(lines, row, hit, split) {
                    Ok(row) => return Some(row),
                    Err(next) => row = next,
                }
            }
            Stretch::Folded(lines) => {
                let expanded = open.contains(&stretch_index) || full;
                if !full {
                    row += 1;
                }
                if expanded {
                    match diff_lines_row(lines, row, hit, split) {
                        Ok(row) => return Some(row),
                        Err(next) => row = next,
                    }
                }
            }
        }
    }
    None
}

struct EditorScroll {
    handle: gpui::ScrollHandle,
    leading_inset: Pixels,
}

impl ScrollModel for EditorScroll {
    fn place(&self, axis: Axis, _: &App) -> Option<ScrollPlace> {
        let view = self.handle.bounds().size;
        let max = self.handle.max_offset();
        let offset = self.handle.offset();
        let (span, reach, scrolled) = match axis {
            Axis::Horizontal => ((view.width - self.leading_inset).max(Pixels::ZERO), max.x, -offset.x),
            Axis::Vertical => (view.height, max.y, -offset.y),
        };
        if reach <= Pixels::ZERO || span <= Pixels::ZERO {
            return None;
        }
        Some(ScrollPlace { span, shown: span / (span + reach), passed: (scrolled / reach).clamp(0.0, 1.0) })
    }

    fn span(&self, axis: Axis, _: &App) -> Option<Pixels> {
        let view = self.handle.bounds().size;
        let span = match axis {
            Axis::Horizontal => (view.width - self.leading_inset).max(Pixels::ZERO),
            Axis::Vertical => view.height,
        };
        (span > Pixels::ZERO).then_some(span)
    }

    fn set(&self, axis: Axis, ratio: f32, _: &mut App) {
        let max = self.handle.max_offset();
        let offset = self.handle.offset();
        self.handle.set_offset(match axis {
            Axis::Horizontal => gpui::point(-(max.x * ratio), offset.y),
            Axis::Vertical => gpui::point(offset.x, -(max.y * ratio)),
        });
    }

    fn offset(&self, _: &App) -> gpui::Point<Pixels> {
        self.handle.offset()
    }
}

fn editor_view(editor: &Entity<CodeEditor>, settings: &crate::settings::Settings, window: &Window, cx: &App) -> AnyElement {
    let scroll_handle = editor.read(cx).scroll_handle();
    let code_inset = editor.read(cx).code_inset(window, cx);
    let id = editor.entity_id().as_u64();
    let visibility = if settings.editor_always_show_scrollbar {
        ScrollbarVisibility::Always
    } else {
        ScrollbarVisibility::Overflow
    };
    let rounded = settings.editor_scrollbar_rounded;
    let inset = settings.editor_scrollbar_inset;
    let thickness = cx.theme().scrollbar_thickness().to_pixels(window.rem_size());
    let track = if inset { cx.theme().scrollbar_track().to_pixels(window.rem_size()) } else { thickness };
    let horizontal_source = ScrollSource::Model(Rc::new(EditorScroll { handle: scroll_handle.clone(), leading_inset: code_inset }));
    div()
        .size_full()
        .min_w_0()
        .min_h_0()
        .flex()
        .flex_col()
        .child(
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .child(div().relative().flex_1().min_w_0().min_h_0().child(editor.clone()))
                .child(
                    div().relative().flex_none().w(track).self_stretch().child(
                        Scrollbar::new(("editor-scrollbar-y", id), &scroll_handle, Axis::Vertical)
                            .visibility(visibility)
                            .rounded(rounded)
                            .inset(inset),
                    ),
                ),
        )
        .child(
            div()
                .flex()
                .flex_none()
                .h(track)
                .min_h_0()
                .child(div().flex_none().w(code_inset).h_full().bg(cx.theme().colors.sunken))
                .child(
                    div().relative().flex_1().min_w_0().h_full().child(
                        Scrollbar::new(("editor-scrollbar-x", id), horizontal_source, Axis::Horizontal)
                            .visibility(visibility)
                            .rounded(rounded)
                            .inset(inset),
                    ),
                )
                .child(div().flex_none().w(track).h_full()),
        )
        .into_any_element()
}

fn content_notice(content: &FileContent) -> String {
    match content {
        FileContent::Text(_) => "No textual patch available".into(),
        FileContent::Binary => "Binary or non-UTF-8 content; text preview is unavailable".into(),
        FileContent::Image(_) => "Image preview is unavailable".into(),
        FileContent::Unavailable(error) => error.clone(),
    }
}

fn clamp_image_zoom(scale: f32) -> f32 {
    if scale.is_nan() { 1.0 } else { scale.clamp(IMAGE_ZOOM_MIN, IMAGE_ZOOM_MAX) }
}

fn image_zoom_label(zoom: Option<f32>) -> String {
    match zoom {
        None => "Fit".into(),
        Some(scale) => format!("{}%", (clamp_image_zoom(scale) * 100.0).round() as i64),
    }
}

fn format_image_bytes(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KiB", "MiB", "GiB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 { format!("{bytes} B") } else { format!("{value:.1} {}", UNITS[unit]) }
}

fn find_seed_for_selection(text: &str, range: Range<usize>) -> Option<String> {
    if range.is_empty() {
        return None;
    }
    let selected = text.get(range)?;
    (!selected.is_empty() && selected.len() <= 256 && !selected.contains('\n') && !selected.contains('\r')).then(|| selected.to_owned())
}

fn image_metadata_label(image: &ImageData) -> String {
    let mut parts = vec![image.format.label().to_owned()];
    if let (Some(width), Some(height)) = (image.width, image.height)
        && width > 0
        && height > 0
    {
        parts.push(format!("{width} × {height}"));
    }
    parts.push(format_image_bytes(image.byte_len()));
    parts.join(" · ")
}

#[cfg(test)]
mod tests {
    use super::DiffFindHit;
    use super::FindMatch;
    use super::IMAGE_ZOOM_MAX;
    use super::IMAGE_ZOOM_MIN;
    use super::clamp_image_zoom;
    use super::diff_find_matches;
    use super::diff_find_spans_for_matches;
    use super::diff_match_row;
    use super::find_seed_for_selection;
    use super::format_image_bytes;
    use super::image_metadata_label;
    use super::image_zoom_label;
    use ely_git::DiffLine;
    use ely_git::DiffSide;
    use ely_git::LineKind;
    use ely_git::Stretch;
    use grove_core::data::ImageData;
    use grove_core::data::ImageFormat;
    use std::collections::HashSet;

    #[test]
    fn clamps_image_zoom_to_supported_range() {
        assert_eq!(clamp_image_zoom(0.01), IMAGE_ZOOM_MIN);
        assert_eq!(clamp_image_zoom(1.5), 1.5);
        assert_eq!(clamp_image_zoom(20.0), IMAGE_ZOOM_MAX);
        assert_eq!(clamp_image_zoom(f32::NAN), 1.0);
        assert_eq!(clamp_image_zoom(f32::INFINITY), IMAGE_ZOOM_MAX);
        assert_eq!(clamp_image_zoom(f32::NEG_INFINITY), IMAGE_ZOOM_MIN);
    }

    #[test]
    fn seeds_find_from_single_line_selection() {
        let text = "alpha beta\ngamma";
        assert_eq!(find_seed_for_selection(text, 6..10).as_deref(), Some("beta"));
        assert_eq!(find_seed_for_selection(text, 3..3), None);
        assert_eq!(find_seed_for_selection(text, 0..11), None);
        assert_eq!(find_seed_for_selection(text, 100..101), None);
    }

    #[test]
    fn diff_find_matches_lines_and_maps_spans_per_layout() {
        let stretches = ely_git::diff("one\nlegacy\nthree\n", "one\nmodern\nthree\n", 3);
        let matches = diff_find_matches(&stretches, "one").unwrap();
        assert_eq!(matches.len(), 1);
        let FindMatch::Diff { hits, .. } = &matches[0] else {
            panic!("expected diff hit");
        };
        assert_eq!(hits.len(), 2);
        assert_eq!(diff_find_spans_for_matches(&matches, 0, false).len(), 1);
        assert_eq!(diff_find_spans_for_matches(&matches, 0, true).len(), 2);
        let removed = diff_find_matches(&stretches, "legacy").unwrap();
        let FindMatch::Diff { hits, .. } = &removed[0] else {
            panic!("expected removed hit");
        };
        assert_eq!(hits.iter().map(|hit| hit.side).collect::<Vec<_>>(), vec![DiffSide::Old]);
        let added = diff_find_matches(&stretches, "modern").unwrap();
        let FindMatch::Diff { hits, .. } = &added[0] else {
            panic!("expected added hit");
        };
        assert_eq!(hits[0].side, DiffSide::New);
    }

    #[test]
    fn diff_match_rows_follow_headers_and_open_folded_stretches() {
        let stretches = ely_git::diff("one\ntwo\nthree\n", "one\nTWO\nthree\n", 3);
        let hit = DiffFindHit { side: DiffSide::New, line: 1, range: 0..3 };
        let open = HashSet::new();
        assert_eq!(diff_match_row(&stretches, &open, &hit, false, false), Some(1));
        assert_eq!(diff_match_row(&stretches, &open, &hit, false, true), Some(0));
        let folded = vec![Stretch::Folded(vec![DiffLine {
            kind: LineKind::Same,
            old: Some(1),
            new: Some(1),
            text: "hidden".into(),
            no_newline: false,
            words: Vec::new(),
        }])];
        let folded_hit = DiffFindHit { side: DiffSide::New, line: 1, range: 0..6 };
        assert_eq!(diff_match_row(&folded, &HashSet::new(), &folded_hit, false, false), None);
        assert_eq!(diff_match_row(&folded, &HashSet::from([0]), &folded_hit, false, false), Some(1));
        assert_eq!(diff_match_row(&folded, &HashSet::from([0]), &folded_hit, false, true), Some(0));
    }

    #[test]
    fn formats_image_byte_sizes() {
        assert_eq!(format_image_bytes(0), "0 B");
        assert_eq!(format_image_bytes(1023), "1023 B");
        assert_eq!(format_image_bytes(1024), "1.0 KiB");
        assert_eq!(format_image_bytes(1536), "1.5 KiB");
        assert_eq!(format_image_bytes(1024 * 1024), "1.0 MiB");
        assert_eq!(format_image_bytes(3 * 1024 * 1024 / 2), "1.5 MiB");
    }

    #[test]
    fn labels_image_metadata_and_zoom() {
        let mut image = ImageData {
            format: ImageFormat::Png,
            width: Some(640),
            height: Some(480),
            byte_len: 1536,
            bytes: vec![0u8; 1536],
        };
        assert_eq!(image_metadata_label(&image), format!("{} · 640 × 480 · 1.5 KiB", ImageFormat::Png.label()));
        let taken = std::mem::take(&mut image.bytes);
        assert_eq!(taken.len(), 1536);
        assert_eq!(image_metadata_label(&image), format!("{} · 640 × 480 · 1.5 KiB", ImageFormat::Png.label()));
        let unknown = ImageData { format: ImageFormat::WebP, width: None, height: Some(480), byte_len: 0, bytes: Vec::new() };
        assert_eq!(image_metadata_label(&unknown), format!("{} · 0 B", ImageFormat::WebP.label()));
        assert_eq!(image_zoom_label(None), "Fit");
        assert_eq!(image_zoom_label(Some(0.75)), "75%");
        assert_eq!(image_zoom_label(Some(1.0)), "100%");
    }
}
