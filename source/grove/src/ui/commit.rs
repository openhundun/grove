use super::*;
use ely_core::forms::Run as MenuRun;
use ely_core::layout::Scrollbar;
use ely_core::overlays::Popover;
use ely_git::CommitGraph;
use ely_git::Half;
use ely_git::Stroke;
use gpui::Axis;
use gpui::ScrollHandle;
use gpui_kit::ElementId;

/// The spacer between two table columns; at the commits face it reads as one or two letters.
const COLUMN_GAP: f32 = SPACE_2;
/// Dense lists share one minimum row height so commits line up with files and repositories.
const MIN_ROW_HEIGHT: f32 = ROW;
/// Extra room for the fixed worktree labels so text shaping cannot trigger an ellipsis.
const LABEL_SLACK: f32 = SPACE_1;
/// Horizontal inset shared by every row in the commit list.
const ROW_PADDING: f32 = SPACE_2;
/// One commit graph lane, matching Ely's compact lane pitch.
const GRAPH_LANE_WIDTH: f32 = SPACE_4;
/// One compact author avatar in the commit table.
const AVATAR_SIZE: f32 = AVATAR;
/// Gap between an author's avatar and name.
const AVATAR_GAP: f32 = SPACE_1;
/// A very long author name may not eat the subject column.
const AUTHOR_MAX_WIDTH: f32 = 160.;
/// Line-count columns are right-aligned cells of one headerless table.
const ADDITIONS_COLOR: u32 = 0x1a7f37;
const DELETIONS_COLOR: u32 = 0xcf222e;

/// The column widths of the headerless commit table.
///
/// Every row draws the same grid: the graph lane, the author, the date, then the elastic subject
/// and the two line-count columns. Trailing columns are as wide as their widest value in the
/// list, so the table spends no more room than its data needs while every row stays aligned.
#[derive(Clone, Copy, Default)]
pub(super) struct TableColumns {
    graph: f32,
    graph_span: usize,
    author: f32,
    date: f32,
    additions: f32,
    deletions: f32,
}

/// One row in the virtualized commit list: an uncommitted change row or a loaded commit.
#[derive(Clone, Copy)]
enum CommitRow {
    Unstaged,
    Staged,
    Commit { index: usize, head_connection: bool },
}

impl Grove {
    /// The fixed height every row in the commit list shares, so the virtual list can lay out rows without measuring them individually.
    fn commit_row_height(&self) -> f32 {
        let typography = &self.settings.commits;
        (typography.font_size * typography.leading()).max(MIN_ROW_HEIGHT - 2.).max(14.) + 2.
    }

    /// Sizes the trailing columns from their widest value; the subject takes what remains.
    fn table_columns(&self, window: &Window, data: &WorktreeData) -> TableColumns {
        if let Some(columns) = self.view().commit_columns.borrow().as_ref().copied() {
            return columns;
        }
        let typography = &self.settings.commits;
        let numeric = &self.settings.editor;
        let (size, weight) = (typography.font_size, typography.font_weight);
        // The two uncommitted rows sit in the same table, so their totals widen the stat columns.
        let (unstaged_additions, unstaged_deletions) = list_totals(&data.unstaged_list);
        let (staged_additions, staged_deletions) = list_totals(&data.staged_list);
        let mut additions = [unstaged_additions, staged_additions].into_iter().flatten().max().unwrap_or(0);
        let mut deletions = [unstaged_deletions, staged_deletions].into_iter().flatten().max().unwrap_or(0);
        let label_width = text_width(window, "UNSTAGED", &typography.font_family, size, weight).max(text_width(window, "STAGED", &typography.font_family, size, weight)) + LABEL_SLACK;
        let mut author_width = label_width;
        let author_text_max = (AUTHOR_MAX_WIDTH - AVATAR_SIZE - AVATAR_GAP).max(0.);
        let mut author_list: Vec<&str> = Vec::new();
        let mut widest_date = "";
        for commit in &data.commit_list {
            additions = additions.max(commit.additions.unwrap_or(0));
            deletions = deletions.max(commit.deletions.unwrap_or(0));
            if !commit.author.is_empty() && !author_list.contains(&commit.author.as_str()) {
                author_list.push(commit.author.as_str());
                author_width = author_width.max(text_width(window, &commit.author, &typography.font_family, size, weight).min(author_text_max));
            }
            if commit.date.chars().count() > widest_date.chars().count() {
                widest_date = &commit.date;
            }
        }
        // `—` marks the commits Git cannot count; the column still has to fit the sign and digits.
        let additions_width = text_width(window, &format!("+{additions}"), &numeric.font_family, size, weight).max(text_width(window, "—", &numeric.font_family, size, weight));
        let deletions_width = text_width(window, &format!("−{deletions}"), &numeric.font_family, size, weight).max(text_width(window, "—", &numeric.font_family, size, weight));
        let graph_span = self.view().graph_list.iter().map(|row| row.width).max().unwrap_or(1).max(1);
        let columns = TableColumns {
            graph: graph_span as f32 * GRAPH_LANE_WIDTH,
            graph_span,
            author: (author_width + AVATAR_SIZE + AVATAR_GAP).min(AUTHOR_MAX_WIDTH + AVATAR_SIZE + AVATAR_GAP),
            date: if widest_date.is_empty() {
                0.
            } else {
                text_width(window, widest_date, &numeric.font_family, size, weight)
            },
            additions: additions_width,
            deletions: deletions_width,
        };
        *self.view().commit_columns.borrow_mut() = Some(columns);
        columns
    }

    /// A special commit row (unstaged or staged changes) in the same column grid as commits.
    #[allow(clippy::too_many_arguments)]
    fn history_row(
        &self,
        selection: HistorySelection,
        label: String,
        index: usize,
        row_height: f32,
        additions: Option<usize>,
        deletions: Option<usize>,
        columns: TableColumns,
        numeric_font: &SharedString,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let typography = &self.settings.commits;
        let line_height = typography.leading();
        let selected = self.state().history == selection;
        let rail_color = cx.theme().colors.chart[0];
        h_flex()
            .id(("history", index))
            .w_full()
            .role(Role::ListItem)
            .aria_selected(selected)
            .h(px(row_height))
            .flex_shrink_0()
            .items_center()
            .overflow_hidden()
            .refine_style(&typography.style())
            .line_height(relative(line_height))
            .gap(px(COLUMN_GAP))
            .pl(px(ROW_PADDING))
            .pr(px(ROW_PADDING))
            .border_l_2()
            .border_color(rgb(if selected { ACCENT } else { BG }))
            .when(selected, |this| this.bg(rgb(SELECT)))
            .hover(|this| this.bg(rgb(SURFACE)))
            .cursor_pointer()
            .child(history_graph(columns.graph, columns.graph_span, row_height, rail_color))
            .child(
                h_flex()
                    .w(px(columns.author))
                    .flex_shrink_0()
                    .items_center()
                    .gap(px(AVATAR_GAP))
                    .overflow_hidden()
                    .child(div().size(px(AVATAR_SIZE)).flex_none())
                    .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_color(rgb(MUTED)).child(label)),
            )
            .child(div().w(px(columns.date)).flex_shrink_0())
            .child(div().flex_1().min_w_0())
            .child(stat_cell(additions, '+', columns.additions, ADDITIONS_COLOR, numeric_font))
            .child(stat_cell(deletions, '−', columns.deletions, DELETIONS_COLOR, numeric_font))
            .on_click(cx.listener(move |this, _, _, cx| this.select_row(selection, cx)))
    }

    /// One commit row: graph, author, date, subject and line counts, shared by the workspace
    /// history and the comparison range so both scopes look the same.
    fn commit_row(&self, index: usize, head_connection: bool, row_height: f32, columns: TableColumns, numeric_font: &SharedString, cx: &mut Context<Self>) -> AnyElement {
        let Some(commit) = self.view().worktree_data.as_ref().and_then(|data| data.commit_list.get(index)) else {
            return div().h(px(row_height)).w_full().flex_shrink_0().into_any_element();
        };
        let Some(graph) = self.view().graph_list.get(index) else {
            return div().h(px(row_height)).w_full().flex_shrink_0().into_any_element();
        };
        let typography = &self.settings.commits;
        let line_height = typography.leading();
        let selected = self.state().history == HistorySelection::Commit(index);
        let mut graph = graph.clone();
        if head_connection && index == 0 && !graph.strokes.iter().any(|stroke| stroke.half == Half::Top) {
            let lane = graph.lane;
            graph.strokes.push(Stroke { from: 0, to: lane, half: Half::Top });
        }
        h_flex()
            .id(("commit", index))
            .w_full()
            .role(Role::ListItem)
            .aria_selected(selected)
            .h(px(row_height))
            .flex_shrink_0()
            .items_center()
            .overflow_hidden()
            .refine_style(&typography.style())
            .line_height(relative(line_height))
            .gap(px(COLUMN_GAP))
            .pl(px(ROW_PADDING))
            .pr(px(ROW_PADDING))
            .border_l_2()
            .border_color(rgb(if selected { ACCENT } else { BG }))
            .cursor_pointer()
            .when(selected, |this| this.bg(rgb(SELECT)))
            .hover(|this| this.bg(rgb(SURFACE)))
            .child(CommitGraph::new(graph, columns.graph_span).width(px(columns.graph)).height(px(row_height)))
            .child(
                h_flex()
                    .w(px(columns.author))
                    .flex_shrink_0()
                    .items_center()
                    .gap(px(AVATAR_GAP))
                    .overflow_hidden()
                    .child(avatar_box(&commit.author, index))
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_color(rgb(MUTED))
                            .child(commit.author.clone()),
                    ),
            )
            .child(
                div()
                    .w(px(columns.date))
                    .flex_shrink_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .font_family(numeric_font.clone())
                    .text_color(rgb(META))
                    .child(commit.date.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_color(rgb(FG))
                    .child(commit.subject.clone()),
            )
            .child(stat_cell(commit.additions, '+', columns.additions, ADDITIONS_COLOR, numeric_font))
            .child(stat_cell(commit.deletions, '−', columns.deletions, DELETIONS_COLOR, numeric_font))
            .on_click(cx.listener(move |this, _, _, cx| this.select_row(HistorySelection::Commit(index), cx)))
            .into_any_element()
    }

    /// Renders one visible row of the commit list for the virtual list processor.
    fn render_commit_row(&self, row: CommitRow, row_height: f32, columns: TableColumns, numeric_font: &SharedString, cx: &mut Context<Self>) -> AnyElement {
        match row {
            CommitRow::Unstaged => {
                let (additions, deletions) = self.view().worktree_data.as_ref().map(|data| list_totals(&data.unstaged_list)).unwrap_or((None, None));
                self.history_row(HistorySelection::Unstaged, "UNSTAGED".into(), 0, row_height, additions, deletions, columns, numeric_font, cx)
                    .into_any_element()
            }
            CommitRow::Staged => {
                let (additions, deletions) = self.view().worktree_data.as_ref().map(|data| list_totals(&data.staged_list)).unwrap_or((None, None));
                self.history_row(HistorySelection::Staged, "STAGED".into(), 1, row_height, additions, deletions, columns, numeric_font, cx)
                    .into_any_element()
            }
            CommitRow::Commit { index, head_connection } => self.commit_row(index, head_connection, row_height, columns, numeric_font, cx),
        }
    }

    /// The read-only source box: the checked-out branch of this panel's worktree.
    fn source_branch_label(&self) -> String {
        let Some(data) = &self.view().worktree_data else { return String::new() };
        data.branch
            .clone()
            .unwrap_or_else(|| data.head.as_deref().map(|head| format!("detached {}", &head[..head.len().min(8)])).unwrap_or_else(|| "unborn".into()))
    }

    /// The selected comparison target, when a comparison is active.
    fn selected_base(&self) -> Option<&CompareBase> {
        let data = self.view().worktree_data.as_ref()?;
        let reference = self.state().base_ref.as_ref()?;
        data.base_ref_list.iter().find(|base| &base.reference == reference)
    }

    /// The git remote whose branches the target boxes show: the active comparison's remote, else
    /// the remote the user picked, else `None` when no remote is selected.
    fn target_remote(&self) -> Option<String> {
        match self.selected_base() {
            Some(base) => base.remote.clone(),
            None => self.state().target_remote.clone(),
        }
    }

    /// The target branch label; `None` means no target branch, which is the local view.
    fn target_branch_label(&self) -> Option<String> {
        self.selected_base().map(branch_name)
    }

    /// The target repository rows: each remote publishing branches.
    fn target_repo_rows(&self, cx: &mut Context<Self>) -> Vec<(SharedString, MenuRun)> {
        let Some(data) = &self.view().worktree_data else { return Vec::new() };
        let mut row_list = Vec::new();
        for remote in data.compare_repository_list() {
            let owner = cx.weak_entity();
            let label: SharedString = remote.clone().into();
            let target = remote.clone();
            row_list.push((
                label,
                Rc::new(move |_: &mut Window, cx: &mut App| {
                    let _ = owner.update(cx, |this, cx| this.select_target_repo(target.clone(), cx));
                }) as MenuRun,
            ));
        }
        row_list
    }

    /// The target branch rows for the selected remote. Picking the active branch again drops it,
    /// which returns to the local view.
    fn target_branch_rows(&self, cx: &mut Context<Self>) -> Vec<(SharedString, MenuRun)> {
        let Some(data) = &self.view().worktree_data else { return Vec::new() };
        let Some(remote) = self.target_remote() else { return Vec::new() };
        let mut row_list = Vec::new();
        for base in data.base_ref_list.iter().filter(|base| base.remote.as_deref() == Some(remote.as_str())) {
            let owner = cx.weak_entity();
            let label: SharedString = branch_name(base).into();
            let reference = base.reference.clone();
            row_list.push((
                label,
                Rc::new(move |_: &mut Window, cx: &mut App| {
                    let _ = owner.update(cx, |this, cx| this.toggle_target_branch(reference.clone(), cx));
                }) as MenuRun,
            ));
        }
        row_list
    }

    /// One comparison box width: the design width, or less when this commits panel cannot hold
    /// the three boxes beside its title and refresh action. Switching a value never changes it.
    fn compare_box_width(&self, window: &Window) -> f32 {
        let viewport = window.viewport_size();
        let content_width = (f32::from(viewport.width) - CHROME).max(600.);
        let column_width = (content_width * self.state().col_ratio).clamp(200., content_width - 360.);
        let panel_width = content_width - column_width;
        let ui = &self.settings.ui;
        let title_width = text_width(window, "COMMIT", &ui.font_family, ui.font_size, ui.font_weight);
        // Header padding, the title, the refresh action, the gaps and the arrow are fixed.
        let gap_count = COMPARE_BOX_COUNT - 1.;
        let fixed = SPACE_2 + title_width + SPACE_6 + COMPARE_ROW_GAP * gap_count + COMPARE_ARROW_WIDTH;
        ((panel_width - fixed) / COMPARE_BOX_COUNT).clamp(COMPARE_BOX_MIN_WIDTH, COMPARE_BOX_WIDTH)
    }

    /// The comparison bar: the read-only source branch, an arrow, then the target repository and
    /// branch boxes. Box widths follow the panel, never the chosen values, so targets never move.
    fn compare_controls(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let style = self.settings.secondary_ui_style().font_family(self.settings.editor.font_family.clone());
        let box_width = self.compare_box_width(window);
        let source_branch = self.source_branch_label();
        let repo_label = self.target_remote().unwrap_or_default();
        let branch_label = self.target_branch_label();
        let branch_aria = match &branch_label {
            Some(label) => format!("Target branch: {label}"),
            None => "Target branch: not selected".to_owned(),
        };
        let repo_trigger_label = repo_label.clone();
        let repo_box = compare_box(repo_label, true, false, box_width)
            .id("compare-target-repo-trigger")
            .role(Role::Button)
            .aria_label(format!("Target repository: {repo_trigger_label}"))
            .cursor_pointer()
            .hover(|this| this.bg(rgb(SURFACE)))
            .into_any_element();
        let repo_control = compare_menu(
            "compare-target-repo",
            box_width,
            style.clone(),
            move |toggle| {
                compare_box(repo_trigger_label.clone(), true, false, box_width)
                    .id("compare-target-repo-trigger")
                    .role(Role::Button)
                    .aria_label(format!("Target repository: {repo_trigger_label}"))
                    .cursor_pointer()
                    .hover(|this| this.bg(rgb(SURFACE)))
                    .on_click(move |_, window, cx| toggle(window, cx))
                    .into_any_element()
            },
            self.target_repo_rows(cx),
            repo_box,
        );
        let branch_trigger_label = branch_label.clone();
        let branch_box = match &branch_label {
            Some(label) => compare_box(label.clone(), true, false, box_width),
            None => compare_box("", true, true, box_width),
        }
        .id("compare-target-branch-trigger")
        .role(Role::Button)
        .aria_label(branch_aria.clone())
        .cursor_pointer()
        .hover(|this| this.bg(rgb(SURFACE)))
        .into_any_element();
        let branch_control = compare_menu(
            "compare-target-branch",
            box_width,
            style.clone(),
            move |toggle| {
                let trigger = match &branch_trigger_label {
                    Some(label) => compare_box(label.clone(), true, false, box_width),
                    None => compare_box("", true, true, box_width),
                };
                trigger
                    .id("compare-target-branch-trigger")
                    .role(Role::Button)
                    .aria_label(branch_aria.clone())
                    .cursor_pointer()
                    .hover(|this| this.bg(rgb(SURFACE)))
                    .on_click(move |_, window, cx| toggle(window, cx))
                    .into_any_element()
            },
            self.target_branch_rows(cx),
            branch_box,
        );
        h_flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(COMPARE_ROW_GAP))
            .refine_style(&style)
            .child(compare_box(source_branch, false, false, box_width))
            .child(icon_view(IconName::ArrowRight, COMPARE_ARROW_WIDTH, MUTED))
            .child(repo_control)
            .child(branch_control)
            .into_any_element()
    }

    /// A table row press. In a comparison, pressing the selected row again deselects it, which
    /// shows the whole pull request; the local scope keeps a selection.
    fn select_row(&mut self, selection: HistorySelection, cx: &mut Context<Self>) {
        let deselect = self.state().base_ref.is_some() && self.state().history == selection && selection != HistorySelection::Comparison;
        self.select_history(if deselect { HistorySelection::Comparison } else { selection }, cx);
    }

    /// Picks a comparison target by ref name; the active one picked again drops it and returns to
    /// the local view, so the branch menu needs no separate clear row.
    pub(super) fn toggle_target_branch(&mut self, reference: String, cx: &mut Context<Self>) {
        if self.state().base_ref.as_deref() == Some(reference.as_str()) {
            self.clear_base(cx);
        } else {
            self.select_base(reference, cx);
        }
    }

    /// Picks a comparison target by ref name; only remote branches are selectable, and a bare
    /// branch check keeps stale names out.
    fn select_base(&mut self, reference: String, cx: &mut Context<Self>) {
        let view = &mut self.workspace_list[self.active];
        if !view
            .worktree_data
            .as_ref()
            .is_some_and(|data| data.base_ref_list.iter().any(|base| base.reference == reference && base.remote.is_some()))
        {
            return;
        }
        view.state.base_ref = Some(reference);
        view.compare_range = None;
        self.select_history(HistorySelection::Comparison, cx);
    }

    /// Drops the target branch and returns to this checkout's own changes.
    pub(super) fn clear_base(&mut self, cx: &mut Context<Self>) {
        let view = &mut self.workspace_list[self.active];
        view.state.base_ref = None;
        view.compare_range = None;
        self.select_history(HistorySelection::Unstaged, cx);
    }

    /// Picks the remote whose branches the target menu lists. The comparison itself starts only
    /// when a target branch is chosen, so a changed remote returns to the local view.
    pub(super) fn select_target_repo(&mut self, remote: String, cx: &mut Context<Self>) {
        if self.target_remote().as_deref() == Some(remote.as_str()) {
            return;
        }
        let view = &mut self.workspace_list[self.active];
        view.state.target_remote = Some(remote);
        view.state.target_remote_chosen = true;
        view.state.base_ref = None;
        view.compare_range = None;
        self.select_history(HistorySelection::Unstaged, cx);
    }

    /// The comparison scope rows: the uncommitted rows a PR would carry, and the commits the branch adds on top of its base. Returns the rows and the notice shown above the list.
    fn comparison_rows(&self, data: &WorktreeData, filtering: bool, pattern: Option<&Result<regex::Regex, regex::Error>>) -> (Vec<CommitRow>, Option<&'static str>) {
        let mut row_list = Vec::new();
        let mut notice = None;
        if self.view().compare_range.is_none() {
            notice = Some(if data.base_ref_list.is_empty() {
                "No target branch to compare against. Create a branch or fetch a remote first."
            } else if self.view().loading {
                "Reading comparison…"
            } else {
                "This target has no merge base with HEAD; select another branch."
            });
        }
        if !filtering {
            row_list.push(CommitRow::Unstaged);
            row_list.push(CommitRow::Staged);
        }
        let Some(range) = &self.view().compare_range else {
            return (row_list, notice);
        };
        let index_map: HashMap<&str, usize> = data.commit_list.iter().enumerate().map(|(index, commit)| (commit.oid.as_str(), index)).collect();
        let mut match_count = 0;
        for commit in &range.commit_list {
            if filtering && !commit_matches(pattern, commit) {
                continue;
            }
            // The range is rendered from the loaded history so its graph row and selection match.
            let Some(index) = index_map.get(commit.oid.as_str()).copied() else {
                continue;
            };
            match_count += 1;
            row_list.push(CommitRow::Commit { index, head_connection: !filtering });
        }
        if filtering && match_count == 0 {
            notice = Some("No commits match this search");
        }
        (row_list, notice)
    }

    pub(super) fn commits(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if self.view().file_history_path.is_some() {
            return self.file_history_commits(window, cx);
        }
        let comparing = self.state().base_ref.is_some();
        let head =
            self.chrome("COMMIT")
                .child(div().flex_1())
                .child(self.compare_controls(window, cx))
                .child(self.refresh_button("refresh-commits", "Refresh worktree history", RefreshTarget::Worktree, cx));
        let query = self.state().commit_query.clone();
        let filtering = !query.is_empty();
        let pattern = filtering.then(|| regex::RegexBuilder::new(&query).case_insensitive(true).build());
        let (row_list, notice, columns) = match &self.view().worktree_data {
            Some(data) => {
                let columns = self.table_columns(window, data);
                let (row_list, notice) = if comparing {
                    self.comparison_rows(data, filtering, pattern.as_ref())
                } else {
                    let mut row_list = Vec::new();
                    if !filtering {
                        row_list.push(CommitRow::Unstaged);
                        row_list.push(CommitRow::Staged);
                    }
                    let mut body_has_row = false;
                    for (index, commit) in data.commit_list.iter().enumerate() {
                        if filtering && !commit_matches(pattern.as_ref(), commit) {
                            continue;
                        }
                        body_has_row = true;
                        row_list.push(CommitRow::Commit { index, head_connection: !filtering });
                    }
                    let notice = if data.commit_list.is_empty() {
                        Some("No commits on this worktree (unborn HEAD)")
                    } else if filtering && !body_has_row {
                        Some("No commits match this search")
                    } else {
                        None
                    };
                    (row_list, notice)
                };
                (row_list, notice, columns)
            }
            None => (Vec::new(), Some("Select a worktree to read its history"), TableColumns::default()),
        };
        // Numeric columns use the fixed-width editor face so they align row to row.
        let numeric_font = self.settings.editor.font_family.clone();
        let row_height = self.commit_row_height();
        let row_count = row_list.len();
        let list = gpui::uniform_list(
            "commit-list",
            row_count,
            cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                let mut items = Vec::with_capacity(range.end.saturating_sub(range.start));
                for row in &row_list[range] {
                    items.push(this.render_commit_row(*row, row_height, columns, &numeric_font, cx));
                }
                items
            }),
        )
        .track_scroll(&self.view().commit_scroll)
        .flex_1()
        .min_h_0();
        let mut body = v_flex().flex_1().min_h_0();
        if let Some(notice) = notice {
            body = body.child(self.notice(notice));
        }
        body = body.child(list);
        v_flex().size_full().child(head).child(self.search_bar(SearchPanel::Commits, cx)).child(body).into_any_element()
    }

    fn file_history_commits(&self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let scope = self.view().file_history_path.clone().unwrap_or_default();
        let head = self
            .chrome("HISTORY")
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .pl(px(SPACE_2))
                    .text_color(rgb(MUTED))
                    .child(scope.display().to_string()),
            )
            .child(
                self.icon_button("file-history-close", IconName::X, "Close file history")
                    .on_click(cx.listener(|this, _, _, cx| this.close_file_history(cx))),
            )
            .child(self.refresh_button("refresh-file-history", "Refresh file history", RefreshTarget::FileHistory, cx));
        let query = self.state().commit_query.clone();
        let filtering = !query.is_empty();
        let pattern = filtering.then(|| regex::RegexBuilder::new(&query).case_insensitive(true).build());
        let mut index_list = Vec::new();
        let mut notice = self.view().file_history_error.clone().map(|error| format!("File history failed: {error}"));
        if notice.is_none() {
            if let Some(history) = &self.view().file_history {
                if history.entry_list.is_empty() {
                    notice = Some("No commits for this file".into());
                } else {
                    for (index, entry) in history.entry_list.iter().enumerate() {
                        if !filtering || file_history_matches(pattern.as_ref(), entry) {
                            index_list.push(index);
                        }
                    }
                    if filtering && index_list.is_empty() {
                        notice = Some("No commits match this search".into());
                    }
                }
            } else {
                notice = Some(if self.view().loading { "Reading file history…".into() } else { "No file history loaded".into() });
            }
        }
        let row_height = self.commit_row_height();
        let row_count = index_list.len();
        let list = gpui::uniform_list(
            "file-history-list",
            row_count,
            cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                let mut items = Vec::with_capacity(range.end.saturating_sub(range.start));
                for index in &index_list[range] {
                    items.push(this.file_history_row(*index, row_height, cx));
                }
                items
            }),
        )
        .track_scroll(&self.view().commit_scroll)
        .flex_1()
        .min_h_0();
        let mut body = v_flex().flex_1().min_h_0();
        if let Some(notice) = notice {
            body = body.child(self.notice(notice));
        }
        body = body.child(list);
        v_flex().size_full().child(head).child(self.search_bar(SearchPanel::Commits, cx)).child(body).into_any_element()
    }

    fn file_history_row(&self, entry_index: usize, row_height: f32, cx: &mut Context<Self>) -> AnyElement {
        let Some(entry) = self.view().file_history.as_ref().and_then(|history| history.entry_list.get(entry_index)) else {
            return div().w_full().h(px(row_height)).flex_shrink_0().into_any_element();
        };
        let selected = self.state().history == HistorySelection::FileCommit(entry_index);
        let typography = &self.settings.commits;
        h_flex()
            .id(("file-history-commit", entry_index))
            .w_full()
            .role(Role::ListItem)
            .aria_label(format!("{} · {} · {}", entry.subject, entry.author, entry.date))
            .aria_selected(selected)
            .h(px(row_height))
            .flex_shrink_0()
            .items_center()
            .overflow_hidden()
            .refine_style(&typography.style())
            .line_height(relative(typography.leading()))
            .gap(px(COLUMN_GAP))
            .pl(px(ROW_PADDING))
            .pr(px(ROW_PADDING))
            .border_l_2()
            .border_color(rgb(if selected { ACCENT } else { BG }))
            .when(selected, |this| this.bg(rgb(SELECT)))
            .hover(|this| this.bg(rgb(SURFACE)))
            .cursor_pointer()
            .child(
                h_flex()
                    .w(px(AUTHOR_MAX_WIDTH))
                    .flex_shrink_0()
                    .items_center()
                    .gap(px(AVATAR_GAP))
                    .overflow_hidden()
                    .child(avatar_box(&entry.author, entry_index))
                    .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_color(rgb(MUTED)).child(entry.author.clone())),
            )
            .child(
                div()
                    .w(px(150.))
                    .flex_shrink_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .font_family(self.settings.editor.font_family.clone())
                    .text_color(rgb(META))
                    .child(entry.date.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_color(rgb(FG))
                    .child(entry.subject.clone()),
            )
            .child(div().flex_shrink_0().text_color(rgb(MUTED)).child(entry.status.to_string()))
            .on_click(cx.listener(move |this, _, _, cx| this.select_file_history_commit(entry_index, cx)))
            .into_any_element()
    }
}

fn file_history_matches(pattern: Option<&Result<regex::Regex, regex::Error>>, entry: &grove_core::data::FileHistoryEntry) -> bool {
    pattern
        .and_then(|result| result.as_ref().ok())
        .is_some_and(|re| re.is_match(&entry.subject) || re.is_match(&entry.author) || re.is_match(&entry.oid))
}

/// The comparison boxes at the design width: the source branch and the two target boxes share one
/// width. A narrow commits panel shrinks all three evenly instead of clipping the refresh action,
/// and values changing never resize a box.
const COMPARE_BOX_COUNT: f32 = 3.;
const COMPARE_BOX_WIDTH: f32 = 200.;
const COMPARE_BOX_MIN_WIDTH: f32 = 64.;
/// The comparison row's own spacing: the gap between its children and the arrow between the pairs.
const COMPARE_ROW_GAP: f32 = SPACE_1;
const COMPARE_ARROW_WIDTH: f32 = ICON_SM;
/// Compact comparison menu rows and body padding; long branch lists scroll within one screen.
const COMPARE_MENU_ROW_HEIGHT: f32 = ROW;
const COMPARE_MENU_ROW_PADDING: f32 = SPACE_1_5;
const COMPARE_MENU_BODY_PADDING: f32 = SPACE_0_5;

/// A comparison dropdown: `trigger` opens a text-only panel exactly as wide as the box. A row
/// press runs its action and closes the panel; a press outside, and Escape, close it too.
fn compare_menu(
    id: &'static str,
    box_width: f32,
    style: StyleRefinement,
    trigger: impl FnOnce(MenuRun) -> AnyElement + 'static,
    row_list: Vec<(SharedString, MenuRun)>,
    plain: AnyElement,
) -> AnyElement {
    if row_list.is_empty() {
        return plain;
    }
    Popover::with_opener(
        id,
        move |toggle| trigger(toggle),
        move |close, window, cx| {
            // ely's popover surface pads its body by p_3 and draws a 1px border. Cancel that
            // padding on every side so the menu spans the panel and its scrollbar meets the
            // right border; rows and the small body padding provide the visual inset.
            let rem = window.rem_size();
            let pad = f32::from(rems(0.75).to_pixels(rem));
            let body_width = (box_width - 2.).max(80.);
            let row_count = row_list.len();
            let content_height = row_count as f32 * COMPARE_MENU_ROW_HEIGHT;
            let max_height = f32::from(cx.theme().list_max_height().to_pixels(rem));
            let list_height = content_height.min(max_height);
            let overflowing = content_height > max_height;
            let track = cx.theme().scrollbar_track().to_pixels(rem);
            let key = ElementId::from(id);
            let scroll = window.use_keyed_state((key.clone(), "compare-menu-scroll"), cx, |_, _| ScrollHandle::new()).read(cx).clone();
            let mut rows = v_flex()
                .id((key.clone(), "compare-menu-rows"))
                .flex_1()
                .min_w_0()
                .min_h_0()
                .h(px(list_height))
                .overflow_y_scroll()
                .track_scroll(&scroll);
            for (index, (label, run)) in row_list.into_iter().enumerate() {
                let close = close.clone();
                rows = rows.child(
                    div()
                        .id((id, index))
                        .role(Role::MenuItem)
                        .aria_label(label.clone())
                        .flex()
                        .flex_shrink_0()
                        .items_center()
                        .h(px(COMPARE_MENU_ROW_HEIGHT))
                        .px(px(COMPARE_MENU_ROW_PADDING))
                        .rounded(px(RADIUS_SM))
                        .cursor_pointer()
                        .text_color(rgb(SECONDARY))
                        .hover(|this| this.bg(rgb(SURFACE)))
                        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                            cx.stop_propagation();
                            run(window, cx);
                            close(window, cx);
                        })
                        .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(label)),
                );
            }
            let mut body = h_flex()
                .w(px(body_width))
                .py(px(COMPARE_MENU_BODY_PADDING))
                .mt(px(-pad))
                .mb(px(-pad))
                .ml(px(-pad))
                .mr(px(-pad))
                .refine_style(&style)
                .child(rows);
            if overflowing {
                // The scrollbar gets its own column so it never covers labels or row presses.
                body = body.child(
                    div()
                        .relative()
                        .flex_none()
                        .w(track)
                        .h(px(list_height))
                        .child(Scrollbar::new((key, "compare-menu-scrollbar"), &scroll, Axis::Vertical)),
                );
            }
            body.into_any_element()
        },
    )
    .into_any_element()
}

/// One box of the comparison bar: a value and, for menus, a small chevron.
fn compare_box(label: impl Into<SharedString>, chevron: bool, muted: bool, width: f32) -> gpui::Div {
    let label: SharedString = label.into();
    h_flex()
        .flex_shrink_0()
        .w(px(width))
        .items_center()
        .gap(px(SPACE_1))
        .px(px(SPACE_1_5))
        .h(px(ROW))
        .rounded(px(RADIUS_SM))
        .bg(rgb(BG))
        .border_1()
        .border_color(rgb(BORDER))
        .text_color(rgb(if muted { MUTED } else { SECONDARY }))
        .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(label))
        .when(chevron, |this| this.child(icon_view(IconName::ChevronDown, ICON_SM, MUTED)))
}

/// The graph lanes for one worktree's loaded commit list, from Ely's shared lane algorithm.
pub(super) fn graph_rows(commit_list: &[grove_core::data::CommitSummary]) -> Vec<ely_git::GraphRow> {
    let parent_list: Vec<Vec<&str>> = commit_list.iter().map(|commit| commit.parent_list.iter().map(String::as_str).collect()).collect();
    ely_git::lanes(commit_list.iter().zip(&parent_list).map(|(commit, parents)| (commit.oid.as_str(), parents.as_slice())))
}

/// Whether a commit matches the active search query; a query that fails to compile matches none.
fn commit_matches(pattern: Option<&Result<regex::Regex, regex::Error>>, commit: &grove_core::data::CommitSummary) -> bool {
    pattern
        .and_then(|result| result.as_ref().ok())
        .is_some_and(|re| re.is_match(&commit.subject) || re.is_match(&commit.author) || re.is_match(&commit.oid))
}

/// A compact initials avatar for one author, kept inside the commit row height.
fn avatar_box(name: &str, index: usize) -> AnyElement {
    div()
        .size(px(AVATAR_SIZE))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .overflow_hidden()
        .child(Avatar::new(("commit-author-avatar", index), name.to_owned()).size(AvatarSize::Xxs))
        .into_any_element()
}

/// The shaped width of `text` in one table face, used to size the headerless table's columns.
pub(super) fn text_width(window: &Window, text: &str, font_family: &SharedString, font_size: f32, font_weight: u16) -> f32 {
    let font = Font { family: font_family.clone(), weight: FontWeight(font_weight as f32), ..Font::default() };
    let run = TextRun { len: text.len(), font, color: black(), background_color: None, underline: None, strikethrough: None };
    f32::from(window.text_system().layout_line(text, px(font_size), &[run], None).width)
}

fn branch_name(base: &CompareBase) -> String {
    match &base.remote {
        Some(remote) => base.reference.strip_prefix(&format!("{remote}/")).unwrap_or(&base.reference).to_owned(),
        None => base.reference.clone(),
    }
}

/// One right-aligned line-count cell; an em dash marks counts Git cannot report.
fn stat_cell(value: Option<usize>, sign: char, width: f32, color: u32, numeric_font: &SharedString) -> AnyElement {
    div()
        .w(px(width))
        .flex_shrink_0()
        .text_right()
        .whitespace_nowrap()
        .font_family(numeric_font.clone())
        .text_color(rgb(if value.is_some() { color } else { META }))
        .child(match value {
            Some(count) => format!("{sign}{count}"),
            None => "—".into(),
        })
        .into_any_element()
}

/// The added and deleted line totals of one changed-file list.
fn list_totals(file_list: &[FileChange]) -> (Option<usize>, Option<usize>) {
    let mut additions = Some(0usize);
    let mut deletions = Some(0usize);
    for change in file_list {
        additions = additions.zip(change.additions).map(|(sum, count)| sum + count);
        deletions = deletions.zip(change.deletions).map(|(sum, count)| sum + count);
    }
    (additions, deletions)
}

/// The graph lane of an uncommitted row: a continuous rail ending in a hollow node.
fn history_graph(width: f32, span: usize, height: f32, color: gpui::Hsla) -> AnyElement {
    let span = span.max(1);
    div()
        .w(px(width))
        .h(px(height))
        .flex_shrink_0()
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, _, window, _| {
                    let lane = bounds.size.width / span as f32;
                    let x = bounds.origin.x + lane / 2.;
                    let mid = bounds.origin.y + bounds.size.height / 2.;
                    let dot = lane * 0.45;
                    let mut path = PathBuilder::stroke(px(1.5));
                    path.move_to(point(x, bounds.origin.y));
                    path.line_to(point(x, bounds.bottom()));
                    if let Ok(path) = path.build() {
                        window.paint_path(path, color.opacity(0.45));
                    }
                    window.paint_quad(quad(
                        Bounds::new(point(x - dot / 2., mid - dot / 2.), size(dot, dot)),
                        dot / 2.,
                        rgb(BG),
                        px(1.5),
                        color,
                        BorderStyle::Solid,
                    ));
                },
            )
            .size_full(),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::file_history_matches;
    use grove_core::data::FileHistoryEntry;
    use std::path::PathBuf;

    #[test]
    fn file_history_search_matches_subject_author_and_oid() {
        let entry = FileHistoryEntry {
            oid: "deadbeef".into(),
            author: "Ada".into(),
            date: "2026-12-27 00:00:00".into(),
            subject: "Fix parsing".into(),
            path: PathBuf::from("src/lib.rs"),
            old_path: None,
            status: 'M',
        };
        let pattern = regex::RegexBuilder::new("ada").case_insensitive(true).build();
        assert!(file_history_matches(Some(&pattern), &entry));
        let pattern = regex::RegexBuilder::new("DEAD").case_insensitive(true).build();
        assert!(file_history_matches(Some(&pattern), &entry));
        let pattern = regex::RegexBuilder::new("parsing").case_insensitive(true).build();
        assert!(file_history_matches(Some(&pattern), &entry));
        let pattern = regex::RegexBuilder::new("missing").case_insensitive(true).build();
        assert!(!file_history_matches(Some(&pattern), &entry));
    }
}
