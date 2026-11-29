use super::*;
use ely_core::buttons::ButtonVariant;
use ely_core::menus::DropdownMenu;
use ely_core::menus::Menu;
use ely_core::menus::MenuItem;

/// The commit list keeps room for `YYYY-MM-DD HH:MM:SS`.
const DATE_WIDTH: f32 = 132.;
impl Grove {
    pub(super) fn history_row(&self, selection: HistorySelection, label: String, index: usize, cx: &mut Context<Self>) -> impl IntoElement {
        let typography = &self.settings.commits;
        h_flex()
            .id(("history", index))
            .h(px(typography.row_height()))
            .flex_shrink_0()
            .items_center()
            .overflow_hidden()
            .refine_style(&typography.style())
            .cursor_pointer()
            .border_b_1()
            .border_color(rgb(0xf1f1f4))
            .when(self.state().history == selection, |this| this.bg(rgb(SELECT)))
            .hover(|this| this.bg(rgb(SURFACE)))
            .child(history_dot())
            .child(div().flex_1().flex_shrink_0().whitespace_nowrap().child(label))
            .on_click(cx.listener(move |this, _, _, cx| this.select_history(selection, cx)))
    }

    /// A dropdown of the local base refs, replacing the click-through cycle.
    fn compare_base_menu(&self, cx: &mut Context<Self>) -> AnyElement {
        let current = self.state().base;
        let base_list = self.view().worktree_data.as_ref().map(|data| data.base_ref_list.clone()).unwrap_or_default();
        let label = base_list.get(current).cloned().unwrap_or_else(|| "No local base ref".into());
        let mut menu = Menu::new();
        if base_list.is_empty() {
            menu = menu.item(MenuItem::new("No local base ref").disabled(true));
        }
        for (index, reference) in base_list.iter().enumerate() {
            let owner = cx.weak_entity();
            menu = menu.item(MenuItem::radio(reference.clone(), index == current).on_click(move |_, cx| {
                let _ = owner.update(cx, |this, cx| this.select_base(index, cx));
            }));
        }
        DropdownMenu::new("compare-base", label, menu).variant(ButtonVariant::Ghost).into_any_element()
    }

    pub(super) fn select_base(&mut self, base: usize, cx: &mut Context<Self>) {
        let view = &mut self.workspace_list[self.active];
        view.state.base = base;
        view.state.compare = true;
        self.select_history(HistorySelection::Comparison, cx);
    }

    pub(super) fn commits(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let compare = self.state().compare;
        let typography = &self.settings.commits;
        let mut head = self
            .chrome("Commits")
            .child(div().flex_1())
            .child(self.segment("workspace-scope", "Workspace", !compare).on_click(cx.listener(|this, _, _, cx| {
                this.state_mut().compare = false;
                this.select_history(HistorySelection::Unstaged, cx);
            })))
            .child(self.segment("pr-scope", "PR", compare).on_click(cx.listener(|this, _, _, cx| {
                this.state_mut().compare = true;
                this.select_history(HistorySelection::Comparison, cx);
            })));
        if compare {
            head = head.child(self.compare_base_menu(cx));
        }
        head = head.child(self.refresh_button("refresh-commits", "Refresh worktree history", RefreshTarget::Worktree, cx));
        let mut body = v_flex().id("commit-list").flex_1().min_h_0().overflow_y_scroll().track_scroll(&self.view().commit_scroll);
        let query = self.state().commit_query.clone();
        let filtering = !query.is_empty();
        let mut body_has_row = false;
        if let Some(data) = &self.view().worktree_data {
            if compare {
                body = body.child(self.history_row(HistorySelection::Comparison, "Local merge-base → HEAD · no remote PR metadata".into(), 2, cx));
            } else {
                if !filtering {
                    body = body
                        .child(self.history_row(HistorySelection::Unstaged, format!("Unstaged changes ({})", data.unstaged_list.len()), 0, cx))
                        .child(self.history_row(HistorySelection::Staged, format!("Staged changes ({})", data.staged_list.len()), 1, cx));
                }
                let graph_width = (self.view().graph_list.iter().map(|row| row.lane_count).max().unwrap_or(1) as f32 * 12. + 20.).max(36.);
                // Numeric columns use the fixed-width editor face so they align row to row.
                let numeric_font = self.settings.editor.font_family.clone();
                // The fixed columns grow with the configured size instead of clipping the date.
                let date_width = (typography.font_size * 11.8).max(DATE_WIDTH);
                for (index, commit) in data.commit_list.iter().enumerate() {
                    if filtering && !(commit.subject.to_lowercase().contains(&query) || commit.author.to_lowercase().contains(&query) || commit.oid.to_lowercase().contains(&query)) {
                        continue;
                    }
                    body_has_row = true;
                    body = body.child(
                        h_flex()
                            .id(("commit", index))
                            .h(px(typography.row_height()))
                            .flex_shrink_0()
                            .items_center()
                            .overflow_hidden()
                            .refine_style(&typography.style())
                            .gap(px(8.))
                            .pr(px(8.))
                            .border_b_1()
                            .border_color(rgb(0xf1f1f4))
                            .cursor_pointer()
                            .when(self.state().history == HistorySelection::Commit(index), |this| this.bg(rgb(SELECT)))
                            .hover(|this| this.bg(rgb(SURFACE)))
                            .child(commit_graph(&self.view().graph_list[index], graph_width))
                            // The subject yields so the right-hand columns keep one fixed grid.
                            .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(commit.subject.clone()))
                            .child(
                                div()
                                    .max_w(px(160.))
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_color(rgb(MUTED))
                                    .child(commit.author.clone()),
                            )
                            .child(
                                div()
                                    .w(px(date_width))
                                    .flex_shrink_0()
                                    .whitespace_nowrap()
                                    .font_family(numeric_font.clone())
                                    .text_color(rgb(META))
                                    .child(commit.date.clone()),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| this.select_history(HistorySelection::Commit(index), cx))),
                    );
                }
                if data.commit_list.is_empty() {
                    body = body.child(self.notice("No commits on this worktree (unborn HEAD)"));
                } else if filtering && !body_has_row {
                    body = body.child(self.notice("No commits match this search"));
                }
            }
        } else {
            body = body.child(self.notice("Select a worktree to read its history"));
        }
        v_flex().size_full().child(head).child(self.search_bar(SearchPanel::Commits, cx)).child(body)
    }
}

fn history_dot() -> AnyElement {
    div()
        .w(px(36.))
        .flex_shrink_0()
        .child(
            canvas(
                |_, _, _| (),
                |bounds, _, window, _| {
                    let center = point(bounds.origin.x + px(18.), bounds.origin.y + bounds.size.height / 2.);
                    window.paint_quad(quad(
                        Bounds::new(center - point(px(3.), px(3.)), size(px(6.), px(6.))),
                        px(3.),
                        rgb(ACCENT),
                        px(0.),
                        rgb(ACCENT),
                        BorderStyle::Solid,
                    ));
                },
            )
            .size_full(),
        )
        .into_any_element()
}

fn commit_graph(row: &grove_core::commit_graph::GraphRow, width: f32) -> impl IntoElement {
    let lane = row.lane;
    let incoming = row.incoming;
    let pass_list = row.pass_list.clone();
    let parent_lane_list = row.parent_lane_list.clone();
    div().w(px(width.max(36.))).h_full().flex_shrink_0().child(
        canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let x = |lane: usize| bounds.origin.x + px(18. + lane as f32 * 12.);
                let mid = bounds.origin.y + bounds.size.height / 2.;
                let mut path = PathBuilder::stroke(px(1.3));
                for (before, after) in &pass_list {
                    path.move_to(point(x(*before), bounds.origin.y));
                    path.cubic_bezier_to(point(x(*after), bounds.bottom()), point(x(*before), mid), point(x(*after), mid));
                }
                if incoming {
                    path.move_to(point(x(lane), bounds.origin.y));
                    path.line_to(point(x(lane), mid));
                }
                for parent in &parent_lane_list {
                    path.move_to(point(x(lane), mid));
                    path.cubic_bezier_to(point(x(*parent), bounds.bottom()), point(x(lane), mid + px(5.)), point(x(*parent), bounds.bottom() - px(5.)));
                }
                if let Ok(path) = path.build() {
                    window.paint_path(path, rgb(0xc7c7cc));
                }
                window.paint_quad(quad(
                    Bounds::new(point(x(lane) - px(3.), mid - px(3.)), size(px(6.), px(6.))),
                    px(3.),
                    rgb(if parent_lane_list.len() > 1 { BG } else { ACCENT }),
                    px(if parent_lane_list.len() > 1 { 1.5 } else { 0. }),
                    rgb(ACCENT),
                    BorderStyle::Solid,
                ));
            },
        )
        .size_full(),
    )
}
