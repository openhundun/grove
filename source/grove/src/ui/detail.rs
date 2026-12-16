use super::*;
use ely_editor::FindOptions;
use ely_editor::FindWidget;
use ely_editor::find_all;
use ely_git::FindSpan;
use ely_git::hunk_rows;
use ely_git::visible_lines;
use gpui::Hsla;
use gpui::ScrollStrategy;
use gpui::rgba;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::scroll::Scrollbar;
use gpui_kit::component::scroll::ScrollbarMode;

impl Grove {
    /// The visible detail surface a find box can search right now.
    fn find_target(&self) -> Option<FindTarget> {
        let file = self.view().file_key.as_ref().and_then(|key| self.view().file_map.get(key))?;
        match self.state().mode {
            Mode::Files => {
                let markdown = super::markdown::is_markdown(&file.data.path) && matches!(&file.data.content, FileContent::Text(_));
                if markdown && file.markdown_preview {
                    return None;
                }
                file.editor.as_ref().map(|_| FindTarget::Preview)
            }
            Mode::Changes => file.diff.as_ref().filter(|stretches| !stretches.is_empty()).map(|_| FindTarget::Diff),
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

    pub(super) fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.find_target() else {
            return;
        };
        self.show_find(target, window, cx);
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
                    let split = self.state().split;
                    let full = self.state().diff_full;
                    let layout = if split { DiffLayout::Split } else { DiffLayout::Unified };
                    let open: Vec<usize> = if full {
                        (0..stretches.len()).filter(|index| matches!(stretches[*index], Stretch::Folded(_))).collect()
                    } else {
                        file.diff_open.iter().copied().collect()
                    };
                    for line in visible_lines(stretches, layout, &open, !full) {
                        match find_all(&line.text, &query, FindOptions::default()) {
                            Ok(found) => {
                                for range in found {
                                    matches.push(FindMatch::Diff { row: line.row, side: line.side, line: line.line, range });
                                }
                            }
                            Err(message) => {
                                error = Some(message);
                                break;
                            }
                        }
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
                    .filter_map(|(index, hit)| match hit {
                        FindMatch::Preview(range) => {
                            let color = if index == current { rgba(0xff9f0a88) } else { rgba(0xffd60a55) };
                            Some((range.clone(), color.into()))
                        }
                        FindMatch::Diff { .. } => None,
                    })
                    .collect();
                let line = self
                    .find
                    .matches
                    .get(current)
                    .and_then(|hit| match hit {
                        FindMatch::Preview(range) => Some(text[..range.start].bytes().filter(|byte| *byte == b'\n').count()),
                        FindMatch::Diff { .. } => None,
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
            FindTarget::Diff => {
                if let Some(row) = self.find.matches.get(self.find.current).and_then(|hit| match hit {
                    FindMatch::Diff { row, .. } => Some(*row),
                    FindMatch::Preview(_) => None,
                }) {
                    self.scroll_diff_to_row(row);
                }
            }
            // The grid holds its own matches and scrolls to them when it finds or steps.
            FindTarget::Terminal => {}
        }
    }

    fn scroll_diff_to_row(&self, row: usize) {
        let Some(file) = self.view().file_key.as_ref().and_then(|key| self.view().file_map.get(key)) else {
            return;
        };
        let scroll = file.diff_scroll.clone();
        if self.state().split {
            scroll.left().scroll_to_item(row, ScrollStrategy::Center);
            scroll.right().scroll_to_item(row, ScrollStrategy::Center);
        } else {
            scroll.unified().scroll_to_item(row, ScrollStrategy::Center);
        }
    }

    fn diff_find_spans(&self) -> Vec<FindSpan> {
        if !self.find.visible || self.find.target != Some(FindTarget::Diff) {
            return Vec::new();
        }
        self.find
            .matches
            .iter()
            .enumerate()
            .filter_map(|(index, hit)| match hit {
                FindMatch::Diff { side, line, range, .. } => Some(FindSpan { side: *side, line: *line, range: range.clone(), current: index == self.find.current }),
                FindMatch::Preview(_) => None,
            })
            .collect()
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
        div().absolute().top(px(6.)).right(px(12.)).child(widget).into_any_element()
    }

    fn navigate_diff(&mut self, workspace_id: usize, file_key: &FileKey, target: usize, cx: &mut Context<Self>) {
        let Some(workspace) = self.workspace_list.iter_mut().find(|workspace| workspace.id == workspace_id) else {
            return;
        };
        let split = workspace.state.split;
        let full = workspace.state.diff_full;
        let Some(file) = workspace.file_map.get_mut(file_key) else {
            return;
        };
        let Some(stretches) = file.diff.as_ref() else {
            return;
        };
        let layout = if split { DiffLayout::Split } else { DiffLayout::Unified };
        let open: Vec<usize> = if full {
            (0..stretches.len()).filter(|index| matches!(stretches[*index], Stretch::Folded(_))).collect()
        } else {
            file.diff_open.iter().copied().collect()
        };
        let Some(row) = hunk_rows(stretches, layout, &open, !full).get(target).copied() else {
            return;
        };
        file.diff_change = Some(target);
        let scroll = file.diff_scroll.clone();
        if split {
            scroll.left().scroll_to_item(row, ScrollStrategy::Center);
            scroll.right().scroll_to_item(row, ScrollStrategy::Center);
        } else {
            scroll.unified().scroll_to_item(row, ScrollStrategy::Center);
        }
        cx.notify();
    }

    pub(super) fn detail(&self, cx: &mut Context<Self>) -> AnyElement {
        let message = self.state().mode == Mode::Changes && self.state().file == FileSelection::Message;
        let (title, refresh_id, refresh_label, refresh_target) = if message {
            ("Message", "refresh-message", "Refresh commit message", RefreshTarget::History)
        } else if self.state().mode == Mode::Files {
            ("Preview", "refresh-preview", "Refresh file preview", RefreshTarget::File)
        } else {
            ("Diff", "refresh-diff", "Refresh diff", RefreshTarget::File)
        };
        if let Some(notice) = &self.view().error {
            let head = self.chrome(title).child(div().flex_1()).child(self.refresh_button(refresh_id, refresh_label, refresh_target, cx));
            return v_flex().size_full().child(head).child(self.notice(notice.clone())).into_any_element();
        }
        if message {
            let preview = self.state().preview;
            let workspace = self.active;
            let head = self
                .chrome("Message")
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
                    .p(px(18.))
                    .bg(rgb(0xffffff))
                    .child(super::markdown_theme::render(history.message.clone(), &self.settings.preview))
                    .into_any_element()
            } else if let Some(editor) = &self.view().message_editor {
                editor_view(editor, cx).into_any_element()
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
            let markdown = super::markdown::is_markdown(&file.data.path) && matches!(&file.data.content, FileContent::Text(_));
            let preview = markdown && file.markdown_preview;
            let workspace_id = self.view().id;
            let file_key = self.view().file_key.as_ref().unwrap().clone();
            let head = self
                .chrome("Preview")
                .child(div().flex_1())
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
                                .and_then(|workspace| workspace.file_map.get_mut(&file_key))
                            {
                                file.markdown_preview = !preview;
                                cx.notify();
                            }
                        })),
                    )
                })
                .child(
                    self.icon_button("preview-find", IconName::Search, "Find in preview")
                        .on_click(cx.listener(|this, _, window, cx| this.open_find(window, cx))),
                )
                .child(self.refresh_button("refresh-preview", "Refresh file preview", RefreshTarget::File, cx));
            let body = match (&file.data.content, preview) {
                (FileContent::Text(source), true) => div()
                    .id("file-markdown-preview")
                    .size_full()
                    .min_w_0()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p(px(18.))
                    .bg(rgb(0xffffff))
                    .child(super::markdown_theme::render(source.clone(), &self.settings.preview))
                    .into_any_element(),
                _ => file
                    .editor
                    .as_ref()
                    .map(|editor| editor_view(editor, cx).into_any_element())
                    .unwrap_or_else(|| self.notice(content_notice(&file.data.content))),
            };
            let show_find = self.find.visible && self.find.target == Some(FindTarget::Preview);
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
        let workspace_id = self.view().id;
        let file_key = self.view().file_key.as_ref().unwrap().clone();
        let close_file_key = file_key.clone();
        let previous_key = file_key.clone();
        let next_key = file_key.clone();
        let owner = cx.entity().downgrade();
        let close_owner = owner.clone();
        let workspace = self.active;
        let diff_layout = if split { DiffLayout::Split } else { DiffLayout::Unified };
        let open_stretches: Vec<usize> = match (&file.diff, full) {
            (Some(stretches), true) => (0..stretches.len()).filter(|index| matches!(stretches[*index], Stretch::Folded(_))).collect(),
            _ => file.diff_open.iter().copied().collect(),
        };
        let change_rows: Vec<usize> = file.diff.as_ref().map(|stretches| hunk_rows(stretches, diff_layout, &open_stretches, !full)).unwrap_or_default();
        let active_change = file.diff_change.filter(|index| *index < change_rows.len());
        let previous_target = active_change.and_then(|index| index.checked_sub(1));
        let next_target = match active_change {
            Some(index) if index + 1 < change_rows.len() => Some(index + 1),
            Some(_) => None,
            None => (!change_rows.is_empty()).then_some(0),
        };
        let head = self
            .chrome("Diff")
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
                self.icon_button("diff-find", IconName::Search, "Find in diff")
                    .on_click(cx.listener(|this, _, window, cx| this.open_find(window, cx))),
            )
            .child(self.refresh_button("refresh-diff", "Refresh diff", RefreshTarget::File, cx));
        let find_spans = self.diff_find_spans();
        let show_find = self.find.visible && self.find.target == Some(FindTarget::Diff);
        let body = file
            .diff
            .as_ref()
            .filter(|stretches| !stretches.is_empty())
            .map(|stretches| {
                // Split links both axes across the two actual pane scroll handles; each pane owns its bars.
                div()
                    .relative()
                    .size_full()
                    .min_w_0()
                    .min_h_0()
                    .overflow_hidden()
                    .child(
                        DiffViewer::from_stretches("file-diff", file.data.path.to_string_lossy().into_owned(), stretches.clone())
                            .headless()
                            .open(
                                stretches
                                    .iter()
                                    .enumerate()
                                    .filter_map(|(index, stretch)| (matches!(stretch, Stretch::Folded(_)) && (full || file.diff_open.contains(&index))).then_some(index)),
                            )
                            .on_open(move |stretch, _, cx| {
                                let _ = owner.update(cx, |this, cx| this.open_diff_context(workspace_id, &file_key, stretch, cx));
                            })
                            .on_close(move |stretch, _, cx| {
                                let _ = close_owner.update(cx, |this, cx| this.close_diff_context(workspace_id, &close_file_key, stretch, cx));
                            })
                            // A fully expanded diff reads as plain source: neither fold hints nor hunk range rows disturb it.
                            .fold_controls(!full)
                            .hunk_headers(!full)
                            .find_spans(find_spans)
                            .when(super::markdown::is_markdown(&file.data.path), |viewer| viewer.highlighter(super::markdown::diff_highlighter))
                            .font_family(self.settings.editor.font_family.clone())
                            .font_size(self.settings.editor.font_size)
                            .font_weight(FontWeight(f32::from(self.settings.editor.font_weight)))
                            .line_height(self.settings.editor.line_height)
                            .layout(if split { DiffLayout::Split } else { DiffLayout::Unified })
                            .track_scroll(&file.diff_scroll)
                            .scrollbars(|handle, _, _| Scrollbar::new(handle).id("file-diff-scrollbar").mode(ScrollbarMode::Always).into_any_element()),
                    )
                    .when(show_find, |body| body.child(self.find_overlay(cx)))
                    .into_any_element()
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
                        .p(px(16.))
                        .text_color(rgb(MUTED))
                        .refine_style(&self.settings.editor.style())
                        .child(patch.to_string())
                        .into_any_element()
                } else {
                    self.notice(content_notice(&file.data.content))
                }
            });
        v_flex()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .child(head)
            .children(file.data.notice.as_ref().filter(|_| file.diff.as_ref().is_some_and(|diff| !diff.is_empty())).map(|notice| {
                div()
                    .flex_shrink_0()
                    .px(px(8.))
                    .py(px(4.))
                    .refine_style(&self.settings.secondary_ui_style())
                    .text_color(rgb(MUTED))
                    .child(notice.clone())
            }))
            .child(div().flex_1().min_w_0().min_h_0().overflow_hidden().child(body))
            .into_any_element()
    }
}

fn editor_view(editor: &Entity<CodeEditor>, cx: &App) -> impl IntoElement {
    let scroll_handle = editor.read(cx).scroll_handle();
    div().relative().size_full().min_w_0().min_h_0().child(editor.clone()).child(
        div()
            .absolute()
            .inset_0()
            .child(Scrollbar::new(&scroll_handle).id(("editor-scrollbar", editor.entity_id())).mode(ScrollbarMode::Always)),
    )
}

fn content_notice(content: &FileContent) -> String {
    match content {
        FileContent::Text(_) => "No textual patch available".into(),
        FileContent::Binary => "Binary or non-UTF-8 content; text preview is unavailable".into(),
        FileContent::Unavailable(error) => error.clone(),
    }
}
