use super::*;

/// Removing an inactive tab preserves selection; an active tab selects its right neighbor, then left.
fn active_after_close(active: usize, closed: usize, count: usize) -> Option<usize> {
    if count == 1 {
        None
    } else if active == closed {
        Some(closed.min(count - 2))
    } else {
        Some(active - usize::from(closed < active))
    }
}

impl Grove {
    /// Browser-style workspace tabs share the native titlebar with traffic lights and empty drag space.
    pub(super) fn title_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        self.tab_bounds.borrow_mut().clear();
        TitleBar::new().h(px(CHROME)).bg(rgb(SURFACE)).border_color(rgb(BORDER)).child(
            h_flex()
                .size_full()
                .items_center()
                .gap(px(SPACE_1))
                .child(
                    h_flex()
                        .min_w_0()
                        .max_w_full()
                        .gap(px(SPACE_1))
                        .child(
                            h_flex()
                                .id("workspace-tabs")
                                .min_w_0()
                                .gap(px(SPACE_1))
                                .overflow_x_scroll()
                                .children(self.workspace_list.iter().enumerate().map(|(index, workspace)| {
                                    let label = workspace
                                        .root
                                        .file_name()
                                        .map(|name| name.to_string_lossy().into_owned())
                                        .unwrap_or_else(|| grove_platform::native_path(&workspace.root).display().to_string());
                                    let workspace_id = workspace.id;
                                    let close_label = format!("Close workspace {label}");
                                    h_flex()
                                        .id(("workspace", workspace_id))
                                        .role(Role::Tab)
                                        .aria_label(label.clone())
                                        .aria_selected(index == self.active)
                                        .tab_stop(true)
                                        .h(px(CHROME))
                                        .min_w(px(72.))
                                        .max_w(px(200.))
                                        .px(px(SPACE_2))
                                        .gap(px(SPACE_1_5))
                                        .rounded(px(RADIUS_MD))
                                        .cursor_pointer()
                                        .border_1()
                                        .border_color(rgb(if index == self.active { 0xd2d2d7 } else { SURFACE }))
                                        .when(self.tab_drag == Some(workspace_id), |this| this.border_color(rgb(ACCENT)).opacity(0.7))
                                        .when(index == self.active, |this| this.bg(rgb(BG)))
                                        .hover(|this| this.bg(rgb(0xebebef)))
                                        .child(div().size(px(DOT)).flex_shrink_0().rounded_full().bg(rgb(if index == 0 { 0x58c4b0 } else { 0x9b8afb })))
                                        .child(
                                            div()
                                                .min_w_0()
                                                .flex_1()
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .refine_style(&self.settings.ui.style())
                                                .text_color(rgb(if index == self.active { FG } else { MUTED }))
                                                .child(label),
                                        )
                                        .child(
                                            div()
                                                .id(("close-workspace-control", workspace_id))
                                                .flex_shrink_0()
                                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                                .on_mouse_up(
                                                    MouseButton::Left,
                                                    cx.listener(|this, _, _, cx| {
                                                        this.tab_drag = None;
                                                        cx.stop_propagation();
                                                    }),
                                                )
                                                .child(
                                                    Button::new(("close-workspace", workspace_id))
                                                        .child(icon_view(IconName::X, ICON_SM, SECONDARY))
                                                        .accessibility_label(close_label)
                                                        .ghost()
                                                        .xsmall()
                                                        .w(px(SPACE_4))
                                                        .h(px(SPACE_4))
                                                        .p_0()
                                                        .on_click(cx.listener(move |this, _, window, cx| {
                                                            cx.stop_propagation();
                                                            this.close_workspace(workspace_id, window, cx);
                                                        })),
                                                ),
                                        )
                                        .on_prepaint({
                                            let tab_bounds = self.tab_bounds.clone();
                                            move |bounds, _, _| {
                                                tab_bounds.borrow_mut().insert(workspace_id, bounds);
                                            }
                                        })
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, _, cx| {
                                                this.tab_drag = Some(workspace_id);
                                                cx.stop_propagation();
                                            }),
                                        )
                                        .on_mouse_up(
                                            MouseButton::Left,
                                            cx.listener(|this, _, _, cx| {
                                                this.tab_drag = None;
                                                cx.stop_propagation();
                                            }),
                                        )
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            cx.stop_propagation();
                                            if let Some(index) = workspace_index(&this.workspace_list, workspace_id) {
                                                this.activate_workspace(index, window, cx);
                                            }
                                        }))
                                })),
                        )
                        .child(
                            div()
                                .id("add-workspace-control")
                                .flex_shrink_0()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_mouse_up(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _, cx| {
                                        this.tab_drag = None;
                                        cx.stop_propagation();
                                    }),
                                )
                                .child(
                                    Button::new("add-workspace")
                                        .child(icon_view(IconName::Plus, ICON_SM, SECONDARY))
                                        .accessibility_label("Add workspace")
                                        .ghost()
                                        .xsmall()
                                        .w(px(SPACE_6))
                                        .h(px(CHROME))
                                        .p_0()
                                        .rounded_none()
                                        .flex_shrink_0()
                                        .refine_style(&self.settings.ui.style())
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            cx.stop_propagation();
                                            this.add_workspace(window, cx);
                                        })),
                                ),
                        ),
                )
                .child(div().flex_1().min_w(px(SPACE_8)).h_full()),
        )
    }

    fn activate_workspace(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.active = index;
        self.workspace_list[index].terminal_focus = self.state().terminal_visible();
        self.drag_axis = None;
        self.tab_drag = None;
        window.focus(&self.focus, cx);
        cx.notify();
        self.refresh_on_activation(cx);
    }

    /// Reorders workspace tabs under a live tab drag, keeping the active tab identity selected.
    pub(super) fn drag_workspace_tab(&mut self, workspace_id: usize, pointer_x: f32, cx: &mut Context<Self>) {
        let Some(source) = workspace_index(&self.workspace_list, workspace_id) else {
            return;
        };
        let target = {
            let bounds_map = self.tab_bounds.borrow();
            self.workspace_list
                .iter()
                .filter(|workspace| workspace.id != workspace_id)
                .filter(|workspace| {
                    bounds_map
                        .get(&workspace.id)
                        .is_some_and(|bounds| pointer_x > f32::from(bounds.origin.x) + f32::from(bounds.size.width) * 0.5)
                })
                .count()
        };
        if target == source {
            return;
        }
        let active_id = self.workspace_list[self.active].id;
        let workspace = self.workspace_list.remove(source);
        self.workspace_list.insert(target, workspace);
        self.active = workspace_index(&self.workspace_list, active_id).unwrap_or(0);
        cx.notify();
    }

    /// Closing is atomic after confirmation: cancellation leaves tab state and its PTYs untouched.
    fn close_workspace(&mut self, workspace_id: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = workspace_index(&self.workspace_list, workspace_id) else { return };
        if !self.workspace_list[index].session_list.iter().any(|session| session.is_live(cx)) {
            self.finish_close_workspace(workspace_id, window, cx);
            return;
        }
        let confirmation = window.prompt(
            PromptLevel::Warning,
            "Close workspace and end its terminal sessions?",
            Some("Running terminal programs in this workspace will be stopped."),
            &[PromptButton::cancel("Cancel"), PromptButton::ok("Close workspace")],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if confirmation.await == Ok(1) {
                let _ = this.update_in(cx, |this, window, cx| this.finish_close_workspace(workspace_id, window, cx));
            }
        })
        .detach();
    }

    fn finish_close_workspace(&mut self, workspace_id: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = workspace_index(&self.workspace_list, workspace_id) else { return };
        let next_active = active_after_close(self.active, index, self.workspace_list.len());
        let view = &mut self.workspace_list[index];
        view.task = None;
        clear_file_views(&mut view.file_map, cx);
        for session in view.session_list.iter_mut() {
            session.dispose(cx);
        }
        // Keep the final view valid until the native window releases its root; never render an empty list.
        let Some(next_active) = next_active else {
            window.remove_window();
            return;
        };
        self.workspace_list.remove(index);
        if self.active == index {
            self.activate_workspace(next_active, window, cx);
        } else {
            self.active = next_active;
            cx.notify();
        }
    }

    /// A native directory chooser adds isolated workspace state; canonical duplicates reuse their tab.
    fn add_workspace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let source_workspace_id = self.view().id;
        let picker = cx.prompt_for_paths(PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some("Add workspace".into()) });
        cx.spawn_in(window, async move |this, cx| {
            let result = match picker.await {
                Ok(Ok(Some(path_list))) => {
                    let Some(root) = path_list.into_iter().next() else { return };
                    cx.background_spawn(async move {
                        let root = grove_platform::canonicalize_path(&root).map_err(|error| format!("{}: {error}", root.display()))?;
                        if !root.is_dir() {
                            return Err(format!("{} is not a directory", root.display()));
                        }
                        Ok(root)
                    })
                    .await
                }
                Ok(Ok(None)) => return,
                Ok(Err(error)) => Err(error.to_string()),
                Err(error) => Err(error.to_string()),
            };
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok(root) => {
                    let index = if let Some(index) = this.workspace_list.iter().position(|workspace| workspace.root == root) {
                        index
                    } else {
                        let index = this.workspace_list.len();
                        this.workspace_list.push(WorkspaceView::new(root, &mut this.next_workspace_id, &this.settings));
                        this.watch_workspace(index, cx);
                        this.refresh(index, cx);
                        index
                    };
                    this.activate_workspace(index, window, cx);
                }
                Err(error) => {
                    if let Some(index) = workspace_index(&this.workspace_list, source_workspace_id) {
                        this.workspace_list[index].error = Some(error);
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }
    pub(super) fn rail(&self, upper_height: f32, cx: &mut Context<Self>) -> impl IntoElement {
        let button = |index: usize, icon: IconName, label: &'static str, selected: bool| {
            div()
                .id(("mode", index))
                .role(Role::Button)
                .aria_label(label)
                .size(px(CHROME))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .child(
                    div()
                        .size(px(SPACE_6))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(RADIUS_SM))
                        .border_1()
                        .border_color(rgb(if selected { 0xa9c8ed } else { SURFACE }))
                        .when(selected, |this| this.bg(rgb(SELECT)))
                        .child(icon_view(icon, ICON_MD, if selected { ACCENT } else { MUTED })),
                )
        };
        v_flex()
            .relative()
            .w(px(CHROME))
            .h_full()
            .flex_shrink_0()
            .bg(rgb(SURFACE))
            .border_r_1()
            .border_color(rgb(BORDER))
            .children(
                [
                    (Mode::Changes, IconName::GitCompare, grove_platform::MODE_LABEL_LIST[0]),
                    (Mode::Files, IconName::Folder, grove_platform::MODE_LABEL_LIST[1]),
                ]
                .into_iter()
                .enumerate()
                .map(|(index, (mode, icon, label))| {
                    button(index, icon, label, self.state().mode == mode).on_click(cx.listener(move |this, _, window, cx| {
                        window.focus(&this.focus, cx);
                        this.set_mode(mode, cx);
                    }))
                }),
            )
            .child(
                v_flex()
                    .absolute()
                    .left_0()
                    .when(self.state().dock_visible, |this| this.top(px(upper_height)))
                    .when(!self.state().dock_visible, |this| this.bottom_0())
                    .children(
                        [
                            (DockMode::History, IconName::GitBranch, grove_platform::MODE_LABEL_LIST[3]),
                            (DockMode::Terminal, IconName::Terminal, grove_platform::MODE_LABEL_LIST[2]),
                        ]
                        .into_iter()
                        .enumerate()
                        .map(|(index, (mode, icon, label))| {
                            button(index + 2, icon, label, self.state().dock_visible && self.state().dock_mode == mode).on_click(cx.listener(move |this, _, window, cx| {
                                window.focus(&this.focus, cx);
                                this.toggle_dock(mode, cx);
                                if this.state().terminal_visible() {
                                    this.ensure_terminal(window, cx);
                                }
                            }))
                        }),
                    ),
            )
    }
    /// The caret's line and column from the focused source editor, for the status bar.
    fn cursor_position_label(&self, cx: &App) -> Option<String> {
        let view = self.view();
        let editor = match view.state.mode {
            Mode::Files => view.file_key.as_ref().and_then(|key| view.file_map.get(key)).and_then(|file| file.editor.as_ref()),
            Mode::Changes => match view.state.file {
                FileSelection::Message => view.message_editor.as_ref(),
                FileSelection::File(_) => None,
            },
        }?;
        let (line, column) = editor.read(cx).position();
        Some(format!("Ln {line}, Col {column}"))
    }

    pub(super) fn status_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let position_label = self.cursor_position_label(cx);
        h_flex()
            .h(px(CHROME))
            .flex_shrink_0()
            .items_center()
            .pr(px(SPACE_2))
            .bg(rgb(SURFACE))
            .border_t_1()
            .border_color(rgb(BORDER))
            .refine_style(&self.settings.secondary_ui_style())
            .child(
                div().w(px(CHROME)).h(px(CHROME)).flex_shrink_0().flex().items_center().justify_center().child(
                    self.icon_button("settings", IconName::Settings, "Settings")
                        .selected(self.settings_open)
                        .on_click(cx.listener(|this, _, window, cx| {
                            if this.settings_open {
                                this.close_settings(window, cx);
                            } else {
                                this.open_settings(window, cx);
                            }
                        })),
                ),
            )
            .children(position_label.map(|label| div().id("cursor-position").role(Role::Label).pl(px(SPACE_1)).text_color(rgb(MUTED)).child(label)))
            .child(div().flex_1())
            .child(self.memory_meter.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::active_after_close;

    #[test]
    fn closing_inactive_tab_preserves_selected_workspace() {
        assert_eq!(active_after_close(2, 0, 3), Some(1));
        assert_eq!(active_after_close(0, 2, 3), Some(0));
    }

    #[test]
    fn closing_active_tab_selects_adjacent_or_closes_window() {
        assert_eq!(active_after_close(0, 0, 3), Some(0));
        assert_eq!(active_after_close(1, 1, 3), Some(1));
        assert_eq!(active_after_close(2, 2, 3), Some(1));
        assert_eq!(active_after_close(0, 0, 1), None);
    }
}
