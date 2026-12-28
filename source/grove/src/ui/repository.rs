//! Tree roots and worktrees share control columns; nesting offsets the entire child node.

use super::*;
use crate::workspace_state::ListPanelState;
use ely_core::menus::ContextMenu;
use ely_core::menus::MenuItem;
use std::ops::Range;
use std::path::Path;

/// Upstream distance colors: additions ahead read as progress, commits behind as a pull.
const AHEAD_COLOR: u32 = 0x1a7f37;
const BEHIND_COLOR: u32 = 0xb42318;
/// Uncommitted working-tree content: a warning, not an error.
const DIRTY_COLOR: u32 = 0xb45309;

/// One virtualized row in the repository panel.
#[derive(Clone, Copy)]
enum RepositoryRow {
    Repository { repo_index: usize, stub: bool },
    Worktree { repo_index: usize, worktree_index: usize },
}

fn matches_worktree(panel: &ListPanelState, worktree: &WorktreeSnapshot) -> bool {
    panel.matches_query(&worktree.label()) || worktree.path.file_name().is_some_and(|name| panel.matches_query(name.to_string_lossy().as_ref()))
}

fn worktree_track(worktree: &WorktreeSnapshot) -> (Option<usize>, Option<usize>) {
    (worktree.ahead.filter(|ahead| *ahead > 0), worktree.behind.filter(|behind| *behind > 0))
}

/// Whether the checkout has a branch with no upstream, so "unpushed" cannot be counted.
fn worktree_unpushed_unknown(worktree: &WorktreeSnapshot) -> bool {
    worktree.branch.is_some() && worktree.upstream.is_none()
}

/// One compact state badge on a repository or checkout row.
fn state_badge(color: u32, text: impl Into<SharedString>) -> Div {
    div().flex_shrink_0().whitespace_nowrap().text_color(rgb(color)).child(text.into())
}

/// One compact letter icon such as the workspace root or primary worktree marker.
fn letter_icon(letter: &'static str) -> Div {
    div()
        .flex_shrink_0()
        .whitespace_nowrap()
        .size(px(ICON_MD))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(RADIUS_SM))
        .border_1()
        .border_color(rgb(BORDER))
        .text_color(rgb(META))
        .child(letter)
}

/// The state words a row announces to assistive technology.
fn worktree_state_label(worktree: &WorktreeSnapshot) -> String {
    let mut part_list = Vec::new();
    if worktree.dirty {
        part_list.push("uncommitted changes".to_owned());
    }
    if let Some(ahead) = worktree.ahead.filter(|ahead| *ahead > 0) {
        part_list.push(format!("{ahead} commits ahead"));
    }
    if let Some(behind) = worktree.behind.filter(|behind| *behind > 0) {
        part_list.push(format!("{behind} commits behind"));
    }
    if worktree_unpushed_unknown(worktree) {
        part_list.push("no upstream branch".to_owned());
    }
    if part_list.is_empty() {
        part_list.push("clean".to_owned());
    }
    if worktree.primary {
        part_list.insert(0, "primary worktree".to_owned());
    }
    part_list.join(", ")
}

impl Grove {
    pub(super) fn repositories(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let workspace = self.active;
        let panel = &self.state().repository_panel;
        let tree = panel.tree;
        let typography = &self.settings.repositories;
        let row_height = typography.row_height().max(ROW);
        let repository_column_width = if tree { 0. } else { self.repository_column_width(window) };
        let head = self.chrome("REPOSITORY").child(div().flex_1()).child(
            h_flex()
                .tab_group()
                .flex_shrink_0()
                .when(tree, |tab_group| {
                    // One slot, two looks: unfold when every repository is folded, fold otherwise.
                    let all_collapsed = self.repositories_all_collapsed();
                    tab_group.child(
                        self.icon_button(
                            "repositories-fold-all",
                            if all_collapsed { IconName::ChevronsUpDown } else { IconName::ChevronsDownUp },
                            if all_collapsed { "Expand every repository" } else { "Collapse every repository" },
                        )
                        .toggled(!all_collapsed)
                        .on_click(cx.listener(move |this, _, _, cx| this.toggle_repositories_collapsed(workspace, cx))),
                    )
                })
                .child(
                    self.icon_button(
                        "repositories-layout",
                        if tree { IconName::ListTree } else { IconName::List },
                        if tree {
                            "Repositories: repository tree; switch to flat worktree list"
                        } else {
                            "Repositories: flat worktree list; switch to repository tree"
                        },
                    )
                    .toggled(tree)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_panel_layout(workspace, FontTarget::Repositories, !tree, cx);
                    })),
                )
                .child(self.refresh_button("refresh-repositories", "Refresh Repositories", RefreshTarget::Repositories, cx)),
        );
        let row_list = self.repository_row_list();
        let row_count = row_list.len();
        let mut notice_list = Vec::new();
        if let Some(error) = self.view().fetch_error.as_deref() {
            notice_list.push(self.notice(format!("Fetch All failed: {error}")));
        }
        if self.view().snapshot.is_none() {
            notice_list.push(self.notice("Discovering repositories and worktrees…"));
        } else if row_list.is_empty() && self.view().fetch_error.is_none() {
            notice_list.push(self.notice(if panel.query.is_empty() {
                "No repositories found within this workspace"
            } else {
                "No repositories or worktrees match this search"
            }));
        }
        v_flex().size_full().child(head).child(self.search_bar(SearchPanel::Repositories, cx)).children(notice_list).child(
            v_flex()
                .id("repository-list")
                .role(if tree { Role::Tree } else { Role::ListBox })
                .aria_label("Repositories")
                .tab_group()
                .flex_1()
                .min_h_0()
                .child(
                    gpui::uniform_list(
                        "repository-rows",
                        row_count,
                        cx.processor(move |this, range: Range<usize>, _window, cx| -> Vec<AnyElement> {
                            range.map(|row_index| this.repository_row(row_list[row_index], row_height, repository_column_width, cx)).collect()
                        }),
                    )
                    .track_scroll(&self.view().repo_scroll)
                    .size_full(),
                ),
        )
    }

    fn repository_column_width(&self, window: &Window) -> f32 {
        let Some(snapshot) = self.view().snapshot.as_ref() else {
            return 0.;
        };
        let typography = &self.settings.repositories;
        snapshot
            .repository_list
            .iter()
            .map(|repo| super::commit::text_width(window, &repo.name, &typography.font_family, typography.font_size, typography.font_weight))
            .fold(0.0, f32::max)
    }

    /// Lightweight row model: keeps tree/flat, search and collapse decisions out of row rendering.
    fn repository_row_list(&self) -> Vec<RepositoryRow> {
        let panel = &self.state().repository_panel;
        let tree = panel.tree;
        let Some(snapshot) = self.view().snapshot.as_ref() else {
            return Vec::new();
        };
        let mut row_list = Vec::new();
        for (repo_index, repo) in snapshot.repository_list.iter().enumerate() {
            let repo_matches = panel.matches_query(&repo.name);
            let has_visible_worktree = repo.worktree_list.iter().any(|worktree| repo_matches || matches_worktree(panel, worktree));
            if !repo_matches && !has_visible_worktree {
                continue;
            }
            if tree {
                let collapsed = panel.is_collapsed(Path::new(""), &repo.common_dir);
                row_list.push(RepositoryRow::Repository { repo_index, stub: !collapsed && has_visible_worktree });
                if collapsed {
                    continue;
                }
            }
            for (worktree_index, worktree) in repo.worktree_list.iter().enumerate() {
                if repo_matches || matches_worktree(panel, worktree) {
                    row_list.push(RepositoryRow::Worktree { repo_index, worktree_index });
                }
            }
        }
        row_list
    }

    fn repository_row(&self, row: RepositoryRow, row_height: f32, repository_column_width: f32, cx: &mut Context<Self>) -> AnyElement {
        let typography = &self.settings.repositories;
        let tree = self.state().repository_panel.tree;
        let workspace = self.active;
        let empty_row = move || div().w_full().h(px(row_height)).flex_shrink_0().into_any_element();
        match row {
            RepositoryRow::Repository { repo_index, stub } => {
                let Some(repo) = self.view().snapshot.as_ref().and_then(|snapshot| snapshot.repository_list.get(repo_index)) else {
                    return empty_row();
                };
                let collapsed = self.state().repository_panel.is_collapsed(Path::new(""), &repo.common_dir);
                let ahead_sum: usize = repo.worktree_list.iter().filter_map(|worktree| worktree.ahead).sum();
                let unknown_count = repo.worktree_list.iter().filter(|worktree| worktree_unpushed_unknown(worktree)).count();
                div()
                    .w_full()
                    .h(px(row_height))
                    .flex_shrink_0()
                    .child(
                        ListItem::new(("repo", repo_index))
                            .accessibility_label(format!(
                                "{} · {} · {ahead_sum} unpushed commits{}",
                                repo.path.display(),
                                repo.common_dir.display(),
                                if repo.workspace_root { " · workspace root" } else { "" }
                            ))
                            .role(Role::TreeItem)
                            .aria_level(1)
                            .aria_expanded(!collapsed)
                            .tab_index(0)
                            .h(px(row_height))
                            .flex_shrink_0()
                            .px(px(SPACE_2))
                            .py_0()
                            .rounded_none()
                            .overflow_hidden()
                            .border_l_2()
                            .border_color(rgba(0x00000000))
                            // Guides sit between the row background and its icons.
                            .child(if tree {
                                tree_guide(Vec::new(), stub.then_some(SELECTION_BAR + SPACE_2 + ICON_SM / 2.), SELECTION_BAR + SPACE_2, row_height)
                            } else {
                                div().into_any_element()
                            })
                            .child(
                                h_flex()
                                    .w_full()
                                    .min_w_0()
                                    .gap(px(SPACE_1))
                                    .items_center()
                                    .refine_style(&typography.style())
                                    .child(div().flex_shrink_0().child(icon::folder(!collapsed, ICON_SM)))
                                    .child(div().flex_shrink_0().whitespace_nowrap().child(repo.name.clone()))
                                    .when(ahead_sum > 0, |this| this.child(state_badge(AHEAD_COLOR, format!("↑{ahead_sum}"))))
                                    .when(unknown_count > 0, |this| this.child(state_badge(META, "↑?")))
                                    .when(repo.workspace_root, |this| this.child(letter_icon("W"))),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| this.fold_repository(workspace, repo_index, None, cx)))
                            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                                let collapsed = match event.keystroke.key.as_str() {
                                    "enter" | "space" => None,
                                    "left" => Some(true),
                                    "right" => Some(false),
                                    _ => return,
                                };
                                this.fold_repository(workspace, repo_index, collapsed, cx);
                                cx.stop_propagation();
                            })),
                    )
                    .into_any_element()
            }
            RepositoryRow::Worktree { repo_index, worktree_index } => {
                let Some(snapshot) = self.view().snapshot.as_ref() else {
                    return empty_row();
                };
                let Some(repo) = snapshot.repository_list.get(repo_index) else {
                    return empty_row();
                };
                let Some(worktree) = repo.worktree_list.get(worktree_index) else {
                    return empty_row();
                };
                let label = worktree.label();
                let selected = self.state().repo == repo_index && self.state().worktree == worktree_index;
                let guide_list = vec![SELECTION_BAR + SPACE_2 + ICON_SM / 2.];
                let (ahead, behind) = worktree_track(worktree);
                let branch = label.clone();
                let worktree_file_name = worktree.path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| label.clone());
                let owner = cx.weak_entity();
                let files_menu = owner.clone();
                let open_index = repo_index * 100000 + worktree_index;
                let mut git_menu = navigation_branch_group(Some(branch));
                let fetch_owner = owner.clone();
                let fetch_path = worktree.path.clone();
                let fetching = self.view().fetching;
                git_menu.push(MenuItem::new("Fetch All").disabled(fetching).on_click(move |_, cx| {
                    let path = fetch_path.clone();
                    let _ = fetch_owner.update(cx, |this, cx| this.fetch_repository(workspace, path, cx));
                }));
                let menu = grouped_menu([
                    navigation_copy_items(&worktree.path, &self.view().root, &worktree.path, Some(worktree_file_name)),
                    git_menu,
                    vec![
                        MenuItem::new("Open in Files").on_click(move |_, cx| {
                            let _ = files_menu.update(cx, |this, cx| this.open_worktree_files(repo_index, worktree_index, cx));
                        }),
                        MenuItem::new("Open in Changes").on_click({
                            let owner = cx.weak_entity();
                            move |_, cx| {
                                let _ = owner.update(cx, |this, cx| this.open_worktree_changes(repo_index, worktree_index, cx));
                            }
                        }),
                        MenuItem::new("Open in Terminal").on_click({
                            let owner = cx.weak_entity();
                            let path = worktree.path.clone();
                            move |window, cx| {
                                let _ = owner.update(cx, |this, cx| this.spawn_terminal(path.clone(), window, cx));
                            }
                        }),
                    ],
                    navigation_reveal_group(&worktree.path),
                ]);
                ContextMenu::new(("worktree-menu", open_index), menu)
                    .w_full()
                    .h(px(row_height))
                    .flex_shrink_0()
                    .child(
                        div().w_full().h(px(row_height)).flex_shrink_0().child(
                            ListItem::new(("worktree", open_index))
                                .accessibility_label(format!("{} · {label} · {} · {}", repo.name, worktree.path.display(), worktree_state_label(worktree)))
                                .role(if tree { Role::TreeItem } else { Role::ListBoxOption })
                                .aria_level(if tree { 2 } else { 1 })
                                .aria_selected(selected)
                                .tab_index(0)
                                .selected(selected)
                                .h(px(row_height))
                                .flex_shrink_0()
                                .px(px(SPACE_2))
                                .py_0()
                                .rounded_none()
                                .overflow_hidden()
                                .border_l_2()
                                .border_color(rgb(if selected { ACCENT } else { BG }))
                                // Guides sit between the row background and its icons.
                                .child(if tree {
                                    tree_guide(guide_list, None, SELECTION_BAR + SPACE_2, row_height)
                                } else {
                                    div().into_any_element()
                                })
                                .child(
                                    h_flex()
                                        .w_full()
                                        .min_w_0()
                                        .gap(px(SPACE_1))
                                        .items_center()
                                        .refine_style(&typography.style())
                                        .when(tree, |this| this.pl(px(self.settings.repository_panel.indent_size)))
                                        .child(
                                            h_flex().flex_shrink_0().gap(px(SPACE_0_5)).child(
                                                self.icon_button(
                                                    ("open-worktree-files", open_index),
                                                    IconName::GitBranch,
                                                    format!("Open Files for {label} · {}", worktree.path.display()),
                                                )
                                                .tab_index(0)
                                                .w(px(SPACE_4))
                                                .h(px(row_height))
                                                .text_color(rgb(0x1a7f6b))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    cx.stop_propagation();
                                                    this.open_worktree_files(repo_index, worktree_index, cx);
                                                }))
                                                .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                                                    if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                                                        cx.stop_propagation();
                                                        this.open_worktree_files(repo_index, worktree_index, cx);
                                                    }
                                                })),
                                            ),
                                        )
                                        .child(
                                            h_flex()
                                                .flex_shrink_0()
                                                .whitespace_nowrap()
                                                .gap(px(SPACE_1))
                                                .when(!tree, |this| {
                                                    this.child(div().w(px(repository_column_width)).flex_shrink_0().whitespace_nowrap().text_color(rgb(MUTED)).child(repo.name.clone()))
                                                })
                                                .child(div().flex_shrink_0().whitespace_nowrap().child(label)),
                                        )
                                        .when(!tree && repo.workspace_root, |this| this.child(letter_icon("W")))
                                        .when(!tree && worktree.primary, |this| this.child(letter_icon("P")))
                                        .when(worktree.locked, |this| this.child(div().flex_shrink_0().whitespace_nowrap().text_color(rgb(META)).child("locked")))
                                        .when(worktree.dirty, |this| this.child(state_badge(DIRTY_COLOR, "●")))
                                        .when_some(ahead, |this, ahead| this.child(state_badge(AHEAD_COLOR, format!("↑{ahead}"))))
                                        .when_some(behind, |this, behind| this.child(state_badge(BEHIND_COLOR, format!("↓{behind}"))))
                                        .when(worktree_unpushed_unknown(worktree), |this| this.child(state_badge(META, "↑?")))
                                        .when(tree && worktree.primary, |this| this.child(letter_icon("P"))),
                                )
                                .on_click(cx.listener(move |this, _, _, cx| this.select_worktree(repo_index, worktree_index, cx)))
                                .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                                    if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                                        this.select_worktree(repo_index, worktree_index, cx);
                                        cx.stop_propagation();
                                    }
                                })),
                        ),
                    )
                    .into_any_element()
            }
        }
    }

    fn repositories_all_collapsed(&self) -> bool {
        let view = self.view();
        let panel = &view.state.repository_panel;
        view.snapshot
            .as_ref()
            .is_none_or(|snapshot| snapshot.repository_list.iter().all(|repo| panel.is_collapsed(Path::new(""), &repo.common_dir)))
    }

    fn toggle_repositories_collapsed(&mut self, workspace: usize, cx: &mut Context<Self>) {
        let collapse = !self.repositories_all_collapsed();
        self.set_all_repositories_collapsed(workspace, collapse, cx);
    }

    fn set_all_repositories_collapsed(&mut self, workspace: usize, collapsed: bool, cx: &mut Context<Self>) {
        let view = &mut self.workspace_list[workspace];
        let Some(snapshot) = &view.snapshot else { return };
        let common_dir_list: Vec<PathBuf> = snapshot.repository_list.iter().map(|repo| repo.common_dir.clone()).collect();
        let panel = &mut view.state.repository_panel;
        for common_dir in common_dir_list {
            panel.set_collapsed(Path::new(""), &common_dir, collapsed);
        }
        cx.notify();
    }

    fn fold_repository(&mut self, workspace: usize, repo_index: usize, collapsed: Option<bool>, cx: &mut Context<Self>) {
        let view = &mut self.workspace_list[workspace];
        let Some(repo) = view.snapshot.as_ref().and_then(|snapshot| snapshot.repository_list.get(repo_index)) else {
            return;
        };
        let panel = &mut view.state.repository_panel;
        let scope = Path::new("");
        let collapsed = collapsed.unwrap_or_else(|| !panel.is_collapsed(scope, &repo.common_dir));
        panel.set_collapsed(scope, &repo.common_dir, collapsed);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::matches_worktree;
    use crate::workspace_state::ListPanelState;
    use grove_core::data::WorktreeSnapshot;

    #[test]
    fn repository_search_matches_labels_basenames_and_repo_names_not_paths() {
        let mut panel = ListPanelState::new(true, true);
        let worktree = |path: &str, branch: &str| WorktreeSnapshot {
            path: path.into(),
            primary: false,
            branch: Some(branch.into()),
            head: None,
            locked: false,
            ahead: None,
            behind: None,
            upstream: None,
            dirty: false,
        };
        panel.query = "(ruijie-workspace|classify-audit)".into();
        assert!(matches_worktree(
            &panel,
            &worktree("/opt/code/ruijie-workspace/.agents/__worktree__/worktree-1", "feature-classify-audit")
        ));
        assert!(matches_worktree(&panel, &worktree("/opt/code/other/ruijie-workspace", "other-branch")));
        assert!(!matches_worktree(&panel, &worktree("/opt/code/ruijie-workspace/.agents/__worktree__/other-branch", "other-branch")));
        assert!(panel.matches_query("ruijie-workspace"));
        panel.query = ".agents/__worktree__".into();
        assert!(!matches_worktree(
            &panel,
            &worktree("/opt/code/ruijie-workspace/.agents/__worktree__/feature-classify-audit", "feature-classify-audit")
        ));
    }
}
