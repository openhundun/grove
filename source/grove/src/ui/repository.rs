//! Tree roots and worktrees share control columns; nesting offsets the entire child node.

use super::*;
use ely_core::menus::ContextMenu;
use ely_core::menus::MenuItem;
use gpui_kit::component::Disableable as _;
use std::path::Path;

/// Upstream distance colors: additions ahead read as progress, commits behind as a pull.
const AHEAD_COLOR: u32 = 0x1a7f37;
const BEHIND_COLOR: u32 = 0xb42318;
/// Uncommitted working-tree content: a warning, not an error.
const DIRTY_COLOR: u32 = 0xb45309;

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
    if part_list.is_empty() { "clean".to_owned() } else { part_list.join(", ") }
}

impl Grove {
    pub(super) fn repositories(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let workspace = self.active;
        let panel = &self.state().repository_panel;
        let tree = panel.tree;
        let fetching = self.view().fetching;
        let typography = &self.settings.repositories;
        let row_height = typography.row_height().max(18.);
        let workspace_root = self.view().root.clone();
        let owner = cx.weak_entity();
        let head = self.chrome("Repositories").child(div().flex_1()).child(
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
                .child(
                    Button::new("fetch-repositories")
                        .label(if fetching { "Fetching…" } else { "Fetch All" })
                        .ghost()
                        .xsmall()
                        .h(px(CHROME))
                        .px(px(6.))
                        .rounded_none()
                        .flex_shrink_0()
                        .disabled(fetching)
                        .accessibility_label(if fetching { "Fetching all repositories" } else { "Fetch all repositories" })
                        .refine_style(&self.settings.ui.style())
                        .on_click(cx.listener(move |this, _, _, cx| this.fetch_repositories(workspace, cx))),
                )
                .child(self.refresh_button("refresh-repositories", "Refresh Repositories", RefreshTarget::Repositories, cx)),
        );
        let mut row_list = Vec::new();
        if let Some(error) = self.view().fetch_error.clone() {
            row_list.push(self.notice(format!("Fetch All failed: {error}")));
        }
        if let Some(snapshot) = &self.view().snapshot {
            for (repo_index, repo) in snapshot.repository_list.iter().enumerate() {
                let repo_matches = panel.matches_query(&repo.name) || panel.matches_query(repo.path.to_string_lossy().as_ref());
                if !repo_matches
                    && !repo
                        .worktree_list
                        .iter()
                        .any(|worktree| panel.matches_query(worktree.path.to_string_lossy().as_ref()) || panel.matches_query(&worktree.label()))
                {
                    continue;
                }
                let visible_worktree_list: Vec<(usize, &WorktreeSnapshot)> = repo
                    .worktree_list
                    .iter()
                    .enumerate()
                    .filter(|(_, worktree)| repo_matches || panel.matches_query(worktree.path.to_string_lossy().as_ref()) || panel.matches_query(&worktree.label()))
                    .collect();
                let ahead_sum: usize = repo.worktree_list.iter().filter_map(|worktree| worktree.ahead).sum();
                let unknown_count = repo.worktree_list.iter().filter(|worktree| worktree_unpushed_unknown(worktree)).count();
                if tree {
                    let collapsed = panel.is_collapsed(Path::new(""), &repo.common_dir);
                    let expand_menu = owner.clone();
                    let collapse_menu = owner.clone();
                    let repo_file_name = repo.path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| repo.name.clone());
                    let mut repo_group = Vec::new();
                    if !repo.worktree_list.is_empty() {
                        repo_group.push(MenuItem::new("Open in Files").on_click({
                            let owner = cx.weak_entity();
                            move |_, cx| {
                                let _ = owner.update(cx, |this, cx| this.open_worktree_files(repo_index, 0, cx));
                            }
                        }));
                        repo_group.push(MenuItem::new("Open in Changes").on_click({
                            let owner = cx.weak_entity();
                            move |_, cx| {
                                let _ = owner.update(cx, |this, cx| this.open_worktree_changes(repo_index, 0, cx));
                            }
                        }));
                    }
                    repo_group.push(MenuItem::new("Open in Terminal").on_click({
                        let owner = cx.weak_entity();
                        let path = repo.path.clone();
                        move |window, cx| {
                            let _ = owner.update(cx, |this, cx| this.spawn_terminal(path.clone(), window, cx));
                        }
                    }));
                    let repo_menu = grouped_menu([
                        navigation_copy_items(&repo.path, &workspace_root, &repo.path, Some(repo_file_name)),
                        repo_group,
                        navigation_reveal_group(&repo.path),
                        vec![
                            MenuItem::new("Expand Every Repository").on_click(move |_, cx| {
                                let _ = expand_menu.update(cx, |this, cx| this.set_all_repositories_collapsed(workspace, false, cx));
                            }),
                            MenuItem::new("Collapse Every Repository").on_click(move |_, cx| {
                                let _ = collapse_menu.update(cx, |this, cx| this.set_all_repositories_collapsed(workspace, true, cx));
                            }),
                        ],
                    ]);
                    row_list.push(
                        ContextMenu::new(("repo-menu", repo_index), repo_menu)
                            .w_full()
                            .flex_shrink_0()
                            .child(
                                div().w_full().flex_shrink_0().child(
                                    ListItem::new(("repo", repo_index))
                                        .accessibility_label(format!("{} · {} · {ahead_sum} unpushed commits", repo.path.display(), repo.common_dir.display()))
                                        .role(Role::TreeItem)
                                        .aria_level(1)
                                        .aria_expanded(!collapsed)
                                        .tab_index(0)
                                        .h(px(row_height))
                                        .flex_shrink_0()
                                        .px(px(8.))
                                        .py_0()
                                        .rounded_none()
                                        .overflow_hidden()
                                        .border_l_2()
                                        .border_color(rgba(0x00000000))
                                        // Guides sit between the row background and its icons.
                                        .child(if tree {
                                            tree_guide(Vec::new(), (!collapsed && !visible_worktree_list.is_empty()).then_some(2. + 8. + 6.), 2. + 8.)
                                        } else {
                                            div().into_any_element()
                                        })
                                        .child(
                                            h_flex()
                                                .w_full()
                                                .min_w_0()
                                                .gap(px(4.))
                                                .items_center()
                                                .refine_style(&typography.style())
                                                .child(div().flex_shrink_0().child(icon::folder(!collapsed, 12.)))
                                                .child(div().flex_shrink_0().whitespace_nowrap().child(repo.name.clone()))
                                                .when(ahead_sum > 0, |this| this.child(state_badge(AHEAD_COLOR, format!("↑{ahead_sum}"))))
                                                .when(unknown_count > 0, |this| this.child(state_badge(META, "↑?")))
                                                .when(repo.workspace_root, |this| {
                                                    this.child(
                                                        div()
                                                            .flex_shrink_0()
                                                            .whitespace_nowrap()
                                                            .px(px(4.))
                                                            .border_1()
                                                            .border_color(rgb(BORDER))
                                                            .text_color(rgb(META))
                                                            .child("Workspace"),
                                                    )
                                                }),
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
                                ),
                            )
                            .into_any_element(),
                    );
                    if collapsed {
                        continue;
                    }
                }
                for (position, (worktree_index, worktree)) in visible_worktree_list.iter().enumerate() {
                    let (worktree_index, worktree) = (*worktree_index, *worktree);
                    let label = worktree.label();
                    let selected = self.state().repo == repo_index && self.state().worktree == worktree_index;
                    let guide_list = vec![(2. + 8. + 6., position + 1 < visible_worktree_list.len())];
                    let (ahead, behind) = worktree_track(worktree);
                    let branch = label.clone();
                    let worktree_file_name = worktree.path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| label.clone());
                    let files_menu = owner.clone();
                    let open_index = repo_index * 100000 + worktree_index;
                    let menu = grouped_menu([
                        navigation_copy_items(&worktree.path, &workspace_root, &worktree.path, Some(worktree_file_name)),
                        navigation_branch_group(Some(branch)),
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
                    row_list.push(
                        ContextMenu::new(("worktree-menu", open_index), menu)
                            .w_full()
                            .flex_shrink_0()
                            .child(
                                div().w_full().flex_shrink_0().child(
                                    ListItem::new(("worktree", open_index))
                                        .accessibility_label(format!("{} · {label} · {} · {}", repo.name, worktree.path.display(), worktree_state_label(worktree)))
                                        .role(if tree { Role::TreeItem } else { Role::ListBoxOption })
                                        .aria_level(if tree { 2 } else { 1 })
                                        .aria_selected(selected)
                                        .tab_index(0)
                                        .selected(selected)
                                        .h(px(row_height))
                                        .flex_shrink_0()
                                        .px(px(8.))
                                        .py_0()
                                        .rounded_none()
                                        .overflow_hidden()
                                        .border_l_2()
                                        .border_color(rgb(if selected { ACCENT } else { BG }))
                                        // Guides sit between the row background and its icons.
                                        .child(if tree { tree_guide(guide_list, None, 2. + 8.) } else { div().into_any_element() })
                                        .child(
                                            h_flex()
                                                .w_full()
                                                .min_w_0()
                                                .gap(px(4.))
                                                .items_center()
                                                .refine_style(&typography.style())
                                                .when(tree, |this| this.pl(px(self.settings.repository_panel.indent_size)))
                                                .child(
                                                    h_flex().flex_shrink_0().gap(px(2.)).child(
                                                        self.icon_button(
                                                            ("open-worktree-files", open_index),
                                                            IconName::GitBranch,
                                                            format!("Open Files for {label} · {}", worktree.path.display()),
                                                        )
                                                        .tab_index(0)
                                                        .w(px(16.))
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
                                                        .gap(px(4.))
                                                        .when(!tree, |this| this.child(div().flex_shrink_0().whitespace_nowrap().text_color(rgb(MUTED)).child(repo.name.clone())))
                                                        .child(div().flex_shrink_0().whitespace_nowrap().child(label)),
                                                )
                                                .when(worktree.locked, |this| this.child(div().flex_shrink_0().whitespace_nowrap().text_color(rgb(META)).child("locked")))
                                                .when(worktree.dirty, |this| this.child(state_badge(DIRTY_COLOR, "●")))
                                                .when_some(ahead, |this, ahead| this.child(state_badge(AHEAD_COLOR, format!("↑{ahead}"))))
                                                .when_some(behind, |this, behind| this.child(state_badge(BEHIND_COLOR, format!("↓{behind}"))))
                                                .when(worktree_unpushed_unknown(worktree), |this| this.child(state_badge(META, "↑?"))),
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
                            .into_any_element(),
                    );
                }
            }
            if row_list.is_empty() {
                row_list.push(self.notice(if panel.query.is_empty() {
                    "No repositories found within this workspace"
                } else {
                    "No repositories or worktrees match this search"
                }));
            }
        } else {
            row_list.push(self.notice("Discovering repositories and worktrees…"));
        }
        v_flex().size_full().child(head).child(self.search_bar(SearchPanel::Repositories, cx)).child(
            v_flex()
                .id("repository-list")
                .role(if tree { Role::Tree } else { Role::ListBox })
                .aria_label("Repositories")
                .tab_group()
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&self.view().repo_scroll)
                .children(row_list),
        )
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
