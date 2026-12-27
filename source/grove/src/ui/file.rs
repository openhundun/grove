use super::*;
use crate::workspace_state::ListPanelState;
use ely_core::menus::ContextMenu;
use ely_core::menus::MenuItem;
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::Path;

/// Sorted, compact tree projection built on data arrival for Changes and Files.
/// Single-child directory chains share a row; real paths identify icons, accessibility
/// and folding, displayed depth drives indentation, and file indices retain input order.
#[derive(Default)]
pub(super) struct FileTree {
    scope: PathBuf,
    node_list: Vec<FileTreeNode>,
    flat_index_list: Vec<usize>,
}

struct FileTreeNode {
    path: PathBuf,
    name: SharedString,
    display: SharedString,
    depth: usize,
    directory_depth: usize,
    kind: FileTreeNodeKind,
}

#[derive(Clone, Copy)]
enum FileTreeNodeKind {
    Directory { subtree_end: usize },
    File { original_index: usize },
}

fn relative_text(path: &Path) -> String {
    let text = path.to_string_lossy();
    grove_platform::normalize_path_display(&text).into_owned()
}

impl FileTreeNode {
    fn new(path: PathBuf, parent: &Path, depth: usize, directory_depth: usize, kind: FileTreeNodeKind) -> Self {
        let name = relative_text(path.strip_prefix(parent).unwrap_or(&path)).into();
        let display = relative_text(&path).into();
        Self { path, name, display, depth, directory_depth, kind }
    }

    fn is_collapsed(&self, scope: &Path, panel: &ListPanelState) -> bool {
        self.path.ancestors().take(self.directory_depth).any(|path| panel.is_collapsed(scope, path))
    }

    fn set_collapsed(&self, scope: &Path, panel: &mut ListPanelState, collapsed: bool) {
        // A compact row represents several logical directories. Closing its head preserves
        // deeper choices; opening it exposes the whole chain, even after a later split.
        if collapsed {
            if let Some(path) = self.path.ancestors().take(self.directory_depth).last() {
                panel.set_collapsed(scope, path, true);
            }
        } else {
            for path in self.path.ancestors().take(self.directory_depth) {
                panel.set_collapsed(scope, path, false);
            }
            // A fold copied from the sibling tree may sit on an ancestor outside this compact row.
            for ancestor in self.path.ancestors().skip(1) {
                panel.set_collapsed(scope, ancestor, false);
            }
        }
    }
}

#[derive(Default)]
struct FileTreeBuilder {
    directory_map: BTreeMap<OsString, FileTreeBuilder>,
    file_list: Vec<(usize, PathBuf)>,
}

impl FileTreeBuilder {
    fn append_to(mut self, parent: &Path, depth: usize, node_list: &mut Vec<FileTreeNode>) {
        for (name, mut directory) in self.directory_map {
            let mut path = parent.join(name);
            let mut directory_depth = 1;
            while directory.file_list.is_empty() && directory.directory_map.len() == 1 {
                let (name, child) = directory.directory_map.pop_first().unwrap();
                path.push(name);
                directory = child;
                directory_depth += 1;
            }
            let index = node_list.len();
            node_list.push(FileTreeNode::new(path.clone(), parent, depth, directory_depth, FileTreeNodeKind::Directory { subtree_end: 0 }));
            directory.append_to(&path, depth + 1, node_list);
            let subtree_end = node_list.len();
            node_list[index].kind = FileTreeNodeKind::Directory { subtree_end };
        }
        self.file_list.sort_unstable_by(|left, right| left.1.cmp(&right.1).then(left.0.cmp(&right.0)));
        for (original_index, path) in self.file_list {
            node_list.push(FileTreeNode::new(path, parent, depth, 0, FileTreeNodeKind::File { original_index }));
        }
    }
}

impl FileTree {
    pub(super) fn from_paths<'a>(worktree: &Path, path_list: impl IntoIterator<Item = &'a Path>) -> Self {
        let mut root = FileTreeBuilder::default();
        for (original_index, path) in path_list.into_iter().enumerate() {
            let mut directory = &mut root;
            if let Some(parent) = path.parent() {
                for component in parent.components() {
                    directory = directory.directory_map.entry(component.as_os_str().to_owned()).or_default();
                }
            }
            directory.file_list.push((original_index, path.to_owned()));
        }
        let mut node_list = Vec::new();
        root.append_to(Path::new(""), 0, &mut node_list);
        let mut flat_index_list: Vec<usize> = node_list
            .iter()
            .enumerate()
            .filter_map(|(index, node)| matches!(node.kind, FileTreeNodeKind::File { .. }).then_some(index))
            .collect();
        flat_index_list.sort_unstable_by(|left, right| node_list[*left].path.cmp(&node_list[*right].path).then(left.cmp(right)));
        Self { scope: worktree.to_owned(), node_list, flat_index_list }
    }

    /// Only explicit file selection reveals ancestors; refreshes retain the user's folds.
    pub(super) fn reveal_file(&self, path: &Path, panel: &mut ListPanelState) {
        if !panel.query.is_empty() {
            return;
        }
        for directory in path.ancestors().skip(1).take_while(|directory| !directory.as_os_str().is_empty()) {
            panel.set_collapsed(&self.scope, directory, false);
        }
    }

    /// Reveals the selected file, or the first file in tree order, once for a worktree and panel.
    pub(super) fn reveal_initial(&self, selected: Option<&Path>, panel: &mut ListPanelState) -> bool {
        if !panel.tree || !panel.query.is_empty() {
            return false;
        }
        let target = selected
            .and_then(|path| {
                self.node_list
                    .iter()
                    .find(|node| matches!(node.kind, FileTreeNodeKind::File { .. }) && node.path.as_path() == path)
                    .map(|node| node.path.as_path())
            })
            .or_else(|| self.node_list.iter().find(|node| matches!(node.kind, FileTreeNodeKind::File { .. })).map(|node| node.path.as_path()));
        let Some(target) = target else {
            return false;
        };
        if !panel.claim_auto_reveal(&self.scope) {
            return false;
        }
        self.reveal_file(target, panel);
        true
    }

    /// Whether every visible directory row is folded; hidden descendants keep their own state
    /// without confusing the toolbar's expand/collapse icon.
    pub(super) fn all_collapsed(&self, panel: &ListPanelState) -> bool {
        for (_, node) in self.rows(panel) {
            if matches!(node.kind, FileTreeNodeKind::Directory { .. }) && !panel.is_collapsed(&self.scope, &node.path) {
                return false;
            }
        }
        true
    }

    /// Folds or unfolds every directory in the tree.
    pub(super) fn set_all_collapsed(&self, panel: &mut ListPanelState, collapsed: bool) {
        for node in &self.node_list {
            if matches!(node.kind, FileTreeNodeKind::Directory { .. }) {
                panel.set_collapsed(&self.scope, &node.path, collapsed);
                if !collapsed {
                    for ancestor in node.path.ancestors().skip(1) {
                        panel.set_collapsed(&self.scope, ancestor, false);
                    }
                }
            }
        }
    }

    fn rows<'a>(&'a self, panel: &'a ListPanelState) -> FileTreeRows<'a> {
        FileTreeRows { tree: self, panel, next: 0, match_index: None }
    }

    /// The visible row position of the file with the given original index, when it is shown.
    pub(super) fn row_position(&self, panel: &ListPanelState, original_index: usize) -> Option<usize> {
        self.rows(panel).enumerate().find_map(|(position, (_, node))| match node.kind {
            FileTreeNodeKind::File { original_index: index } if index == original_index => Some(position),
            _ => None,
        })
    }
}

struct FileTreeRows<'a> {
    tree: &'a FileTree,
    panel: &'a ListPanelState,
    next: usize,
    match_index: Option<usize>,
}

impl<'a> Iterator for FileTreeRows<'a> {
    type Item = (usize, &'a FileTreeNode);

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if !self.panel.tree {
                let index = *self.tree.flat_index_list.get(self.next)?;
                self.next += 1;
                let node = &self.tree.node_list[index];
                if self.panel.matches_query(node.display.as_ref()) {
                    return Some((index, node));
                }
                continue;
            }
            let index = self.next;
            let node = self.tree.node_list.get(index)?;
            if !self.panel.query.is_empty() {
                if self.match_index.is_none_or(|match_index| match_index < index) {
                    self.match_index = self.tree.node_list[index..]
                        .iter()
                        .position(|node| matches!(node.kind, FileTreeNodeKind::File { .. }) && self.panel.matches_query(node.display.as_ref()))
                        .map(|offset| index + offset);
                }
                let match_index = self.match_index?;
                self.next = index + 1;
                match node.kind {
                    FileTreeNodeKind::Directory { subtree_end } if match_index >= subtree_end => {
                        self.next = subtree_end;
                        continue;
                    }
                    FileTreeNodeKind::File { .. } if match_index != index => continue,
                    _ => {}
                }
            } else {
                self.next = match node.kind {
                    FileTreeNodeKind::Directory { subtree_end } if node.is_collapsed(&self.tree.scope, self.panel) => subtree_end,
                    _ => index + 1,
                };
            }
            return Some((index, node));
        }
    }
}

/// One row in the virtualized Files/Changes list. Keeping entries lightweight lets
/// uniform_list look up the current tree and history data only for visible rows.
#[derive(Clone, Copy)]
enum FileListEntry {
    CommitMessage,
    Node { node_index: usize, next_depth: Option<usize> },
}

impl Grove {
    pub(super) fn files(&self, cx: &mut Context<Self>) -> AnyElement {
        let workspace = self.active;
        let is_files = self.state().mode == Mode::Files;
        let panel = if is_files { &self.state().files_panel } else { &self.state().changes_panel };
        let tree = panel.tree;
        let file_tree = if is_files { &self.view().files_tree } else { &self.view().changes_tree };
        let (title, panel_name) = if is_files { ("FILE", "Files") } else { ("CHANGE", "Changes") };
        let head = self.chrome(title).child(div().flex_1()).child(
            h_flex()
                .tab_group()
                .flex_shrink_0()
                .when(tree, |tab_group| {
                    // One slot, two looks: unfold when everything is folded, fold otherwise.
                    let all_collapsed = file_tree.all_collapsed(panel);
                    tab_group.child(
                        self.icon_button(
                            if is_files { "files-fold-all" } else { "changes-fold-all" },
                            if all_collapsed { IconName::ChevronsUpDown } else { IconName::ChevronsDownUp },
                            if all_collapsed {
                                format!("Expand every directory in {panel_name}")
                            } else {
                                format!("Collapse every directory in {panel_name}")
                            },
                        )
                        .toggled(!all_collapsed)
                        .on_click(cx.listener(move |this, _, _, cx| this.toggle_file_tree_collapsed(workspace, is_files, cx))),
                    )
                })
                .child(
                    self.icon_button(
                        if is_files { "files-layout" } else { "changes-layout" },
                        if tree { IconName::ListTree } else { IconName::List },
                        format!(
                            "{panel_name}: {}; switch to {}",
                            if tree { "path tree" } else { "flat list" },
                            if tree { "flat list" } else { "path tree" }
                        ),
                    )
                    .toggled(tree)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_panel_layout(workspace, if is_files { FontTarget::Files } else { FontTarget::Changes }, !tree, cx);
                    })),
                )
                .child(self.refresh_button(
                    if is_files { "refresh-files" } else { "refresh-changes" },
                    if is_files { "Refresh Files" } else { "Refresh Changes" },
                    RefreshTarget::Worktree,
                    cx,
                )),
        );
        let mut entry_list = Vec::new();
        if !is_files && matches!(self.state().history, HistorySelection::Commit(_)) && panel.matches_query("COMMIT_MSG") {
            // Commit messages are virtual files and share the ordinary file-row presentation.
            entry_list.push(FileListEntry::CommitMessage);
        }
        let mut row_iter = file_tree.rows(panel).peekable();
        while let Some((node_index, _)) = row_iter.next() {
            let next_depth = row_iter.peek().map(|(_, node)| node.depth);
            entry_list.push(FileListEntry::Node { node_index, next_depth });
        }
        let body = if entry_list.is_empty() {
            self.notice(if self.view().loading {
                "Reading files…"
            } else if !panel.query.is_empty() {
                "No files match this search"
            } else {
                "No files in this selection"
            })
        } else {
            let item_count = entry_list.len();
            let item_list = cx.processor(move |this, range: Range<usize>, _window, cx| {
                range
                    .map(|position| {
                        let entry = entry_list[position];
                        this.file_list_row(workspace, is_files, entry, cx)
                    })
                    .collect::<Vec<AnyElement>>()
            });
            uniform_list("files-rows", item_count, item_list).track_scroll(&self.view().file_scroll).size_full().into_any_element()
        };
        v_flex()
            .size_full()
            .child(head)
            .child(self.search_bar(if is_files { SearchPanel::Files } else { SearchPanel::Changes }, cx))
            .child(
                v_flex()
                    .id("files-list")
                    .role(if tree { Role::Tree } else { Role::ListBox })
                    .aria_label(panel_name)
                    .tab_group()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .child(body),
            )
            .into_any_element()
    }

    fn file_list_row(&self, workspace: usize, is_files: bool, entry: FileListEntry, cx: &mut Context<Self>) -> AnyElement {
        let view = self.view();
        let panel = if is_files { &view.state.files_panel } else { &view.state.changes_panel };
        let tree = panel.tree;
        let file_tree = if is_files { &view.files_tree } else { &view.changes_tree };
        let typography = if is_files { &self.settings.files } else { &self.settings.changes };
        let indent_size = if is_files {
            self.settings.file_panel.indent_size
        } else {
            self.settings.changes_panel.indent_size
        };
        let row_height = typography.row_height().max(ROW);
        let (node_index, next_depth) = match entry {
            FileListEntry::CommitMessage => {
                // Commit messages are virtual files and share the ordinary file-row presentation.
                let selected = view.state.file == FileSelection::Message;
                return ListItem::new("commit-message")
                    .w_full()
                    .accessibility_label("COMMIT_MSG")
                    .role(if tree { Role::TreeItem } else { Role::ListBoxOption })
                    .aria_level(1)
                    .aria_selected(selected)
                    .tab_index(0)
                    .selected(selected)
                    .h(px(row_height))
                    .flex_shrink_0()
                    .pl(px(SPACE_2))
                    .pr(px(SPACE_2))
                    .py_0()
                    .rounded_none()
                    .overflow_hidden()
                    .border_l_2()
                    .border_color(rgb(if selected { ACCENT } else { BG }))
                    .child(
                        h_flex()
                            .w_full()
                            .h_full()
                            .min_w_0()
                            .gap(px(SPACE_1))
                            .refine_style(&typography.style())
                            .child(div().flex_shrink_0().child(icon::file(Path::new("COMMIT_MSG"), ICON_SM)))
                            .child(div().flex_shrink_0().whitespace_nowrap().child("COMMIT_MSG")),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.state_mut().file = FileSelection::Message;
                        cx.notify();
                    }))
                    .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                        if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                            this.state_mut().file = FileSelection::Message;
                            cx.stop_propagation();
                            cx.notify();
                        }
                    }))
                    .into_any_element();
            }
            FileListEntry::Node { node_index, next_depth } => (node_index, next_depth),
        };
        let Some(node) = file_tree.node_list.get(node_index) else {
            return div().w_full().h(px(row_height)).flex_shrink_0().into_any_element();
        };
        // Row-local icon grid: 2px selection border + 8px inset + icon centre.
        let icon_centre = |level: usize| SELECTION_BAR + SPACE_2 + level as f32 * indent_size + ICON_SM / 2.;
        let guide_list: Vec<f32> = (0..node.depth).map(icon_centre).collect();
        let stub_x = matches!(node.kind, FileTreeNodeKind::Directory { .. })
            .then(|| next_depth.filter(|next| *next > node.depth))
            .flatten()
            .map(|_| icon_centre(node.depth));
        let guide = if tree {
            tree_guide(guide_list, stub_x, SELECTION_BAR + SPACE_2 + node.depth as f32 * indent_size, row_height)
        } else {
            div().into_any_element()
        };
        let branch = view
            .worktree()
            .map(|worktree| worktree.label())
            .or_else(|| view.worktree_data.as_ref().and_then(|data| data.branch.clone()));
        match node.kind {
            FileTreeNodeKind::Directory { .. } => {
                let collapsed = node.is_collapsed(&file_tree.scope, panel);
                let absolute_path = file_tree.scope.join(&node.path);
                let file_name = Some(absolute_path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| node.name.to_string()));
                let dir_menu = grouped_menu([
                    navigation_copy_items(&file_tree.scope, &view.root, &absolute_path, file_name),
                    navigation_branch_group(branch.clone()),
                    vec![
                        MenuItem::new("Open in Files").on_click({
                            let owner = cx.weak_entity();
                            let path = absolute_path.clone();
                            move |window, cx| {
                                let _ = owner.update(cx, |this, cx| this.open_path_in_mode(path.clone(), true, window, cx));
                            }
                        }),
                        MenuItem::new("Open in Changes").on_click({
                            let owner = cx.weak_entity();
                            let path = absolute_path.clone();
                            move |window, cx| {
                                let _ = owner.update(cx, |this, cx| this.open_path_in_mode(path.clone(), false, window, cx));
                            }
                        }),
                        MenuItem::new("Open in Terminal").on_click({
                            let owner = cx.weak_entity();
                            let path = absolute_path.clone();
                            move |window, cx| {
                                let _ = owner.update(cx, |this, cx| this.spawn_terminal(path.clone(), window, cx));
                            }
                        }),
                    ],
                    navigation_reveal_group(&absolute_path),
                ]);
                ContextMenu::new(("dir-menu", node_index), dir_menu)
                    .w_full()
                    .flex_shrink_0()
                    .child(
                        div().w_full().flex_shrink_0().child(
                            ListItem::new(("dir", node_index))
                                .accessibility_label(node.display.clone())
                                .role(Role::TreeItem)
                                .aria_level(node.depth + 1)
                                .aria_expanded(!collapsed)
                                .tab_index(0)
                                .h(px(row_height))
                                .flex_shrink_0()
                                .pl(px(SPACE_2 + node.depth as f32 * indent_size))
                                .pr(px(SPACE_2))
                                .py_0()
                                .rounded_none()
                                .overflow_hidden()
                                .border_l_2()
                                .border_color(rgba(0x00000000))
                                // Guides sit between the row background and its icons.
                                .child(guide)
                                .child(
                                    h_flex()
                                        .min_w_0()
                                        .gap(px(SPACE_1))
                                        .refine_style(&typography.style())
                                        .child(div().flex_shrink_0().child(icon::folder(!collapsed, ICON_SM)))
                                        .child(div().flex_shrink_0().whitespace_nowrap().child(node.name.clone())),
                                )
                                .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                                    // The second event of a double click must not undo the first toggle.
                                    let single = !matches!(event, ClickEvent::Mouse(mouse) if mouse.down.click_count > 1);
                                    if single {
                                        this.fold_directory(workspace, is_files, node_index, None, cx);
                                    }
                                }))
                                .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                                    let collapsed = match event.keystroke.key.as_str() {
                                        "enter" | "space" => None,
                                        "left" => Some(true),
                                        "right" => Some(false),
                                        _ => return,
                                    };
                                    this.fold_directory(workspace, is_files, node_index, collapsed, cx);
                                    cx.stop_propagation();
                                })),
                        ),
                    )
                    .into_any_element()
            }
            FileTreeNodeKind::File { original_index: index } => {
                let selected = if is_files { view.state.fs_file == index } else { view.state.file == FileSelection::File(index) };
                let mut content = h_flex()
                    .w_full()
                    .h_full()
                    .min_w_0()
                    .gap(px(SPACE_1))
                    .refine_style(&typography.style())
                    .child(div().flex_shrink_0().child(icon::file(&node.path, ICON_SM)))
                    .child(div().flex_shrink_0().whitespace_nowrap().child(if tree { node.name.clone() } else { node.display.clone() }));
                if !is_files && let Some(change) = view.history_data.as_ref().and_then(|data| data.file_list.get(index)) {
                    if let Some(additions) = change.additions {
                        content = content.child(div().flex_shrink_0().whitespace_nowrap().text_color(rgb(0x1a7f37)).child(format!("+{additions}")));
                    }
                    if let Some(deletions) = change.deletions {
                        content = content.child(div().flex_shrink_0().whitespace_nowrap().text_color(rgb(0xb42318)).child(format!("−{deletions}")));
                    }
                    content = content.child(div().flex_shrink_0().whitespace_nowrap().text_color(rgb(0x8a4b00)).child(change.status.to_string()));
                }
                let absolute_path = file_tree.scope.join(&node.path);
                let file_name = Some(absolute_path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| node.name.to_string()));
                let file_menu = grouped_menu([
                    navigation_copy_items(&file_tree.scope, &view.root, &absolute_path, file_name),
                    navigation_branch_group(branch.clone()),
                    vec![
                        MenuItem::new("Open in Files").on_click({
                            let owner = cx.weak_entity();
                            let path = absolute_path.clone();
                            move |window, cx| {
                                let _ = owner.update(cx, |this, cx| this.open_path_in_mode(path.clone(), true, window, cx));
                            }
                        }),
                        MenuItem::new("Open in Changes").on_click({
                            let owner = cx.weak_entity();
                            let path = absolute_path.clone();
                            move |window, cx| {
                                let _ = owner.update(cx, |this, cx| this.open_path_in_mode(path.clone(), false, window, cx));
                            }
                        }),
                        MenuItem::new("Open in Terminal").on_click({
                            let owner = cx.weak_entity();
                            let path = absolute_path.parent().map(Path::to_path_buf).unwrap_or_else(|| absolute_path.clone());
                            move |window, cx| {
                                let _ = owner.update(cx, |this, cx| this.spawn_terminal(path.clone(), window, cx));
                            }
                        }),
                        MenuItem::new("Show File History").on_click({
                            let owner = cx.weak_entity();
                            let path = node.path.clone();
                            move |_, cx| {
                                let _ = owner.update(cx, |this, cx| this.open_file_history(path.clone(), cx));
                            }
                        }),
                    ],
                    navigation_reveal_group(&absolute_path),
                ]);
                ContextMenu::new(("file-menu", index), file_menu)
                    .w_full()
                    .flex_shrink_0()
                    .child(
                        div().w_full().flex_shrink_0().child(
                            ListItem::new(("file", index))
                                .accessibility_label(node.display.clone())
                                .role(if tree { Role::TreeItem } else { Role::ListBoxOption })
                                .aria_level(if tree { node.depth + 1 } else { 1 })
                                .aria_selected(selected)
                                .tab_index(0)
                                .selected(selected)
                                .h(px(row_height))
                                .flex_shrink_0()
                                .py_0()
                                .rounded_none()
                                .overflow_hidden()
                                .pl(px(if tree { SPACE_2 + node.depth as f32 * indent_size } else { SPACE_2 }))
                                .pr(px(SPACE_2))
                                .border_l_2()
                                .border_color(rgb(if selected { ACCENT } else { BG }))
                                // Guides sit between the row background and its icons.
                                .child(guide)
                                .child(content)
                                .on_click(cx.listener(move |this, _, _, cx| this.select_file(index, cx)))
                                .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                                    if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                                        this.select_file(index, cx);
                                        cx.stop_propagation();
                                    }
                                })),
                        ),
                    )
                    .into_any_element()
            }
        }
    }

    fn toggle_file_tree_collapsed(&mut self, workspace: usize, is_files: bool, cx: &mut Context<Self>) {
        let view = &mut self.workspace_list[workspace];
        let (file_tree, panel) = if is_files {
            (&view.files_tree, &view.state.files_panel)
        } else {
            (&view.changes_tree, &view.state.changes_panel)
        };
        let collapse = !file_tree.all_collapsed(panel);
        view.files_tree.set_all_collapsed(&mut view.state.files_panel, collapse);
        view.changes_tree.set_all_collapsed(&mut view.state.changes_panel, collapse);
        cx.notify();
    }

    fn fold_directory(&mut self, workspace: usize, is_files: bool, node_index: usize, collapsed: Option<bool>, cx: &mut Context<Self>) {
        let view = &mut self.workspace_list[workspace];
        let file_tree = if is_files { &view.files_tree } else { &view.changes_tree };
        let Some(node) = file_tree.node_list.get(node_index) else {
            return;
        };
        let collapsed = collapsed.unwrap_or_else(|| {
            let panel = if is_files { &view.state.files_panel } else { &view.state.changes_panel };
            !node.is_collapsed(&file_tree.scope, panel)
        });
        let scope = file_tree.scope.clone();
        node.set_collapsed(&scope, &mut view.state.files_panel, collapsed);
        node.set_collapsed(&scope, &mut view.state.changes_panel, collapsed);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace_state::WorkspaceState;
    use core::prelude::v1::test;

    const WORKTREE: &str = "/workspace/worktree";

    fn visible_path_list(tree: &FileTree, panel: &ListPanelState) -> Vec<PathBuf> {
        tree.rows(panel).map(|(_, node)| node.path.clone()).collect()
    }

    #[test]
    fn single_child_chain_joins_labels_and_uses_displayed_depth() {
        let tree = FileTree::from_paths(Path::new(WORKTREE), ["src/components/目录/file.rs"].into_iter().map(Path::new));
        let row_list = tree
            .rows(&ListPanelState::new(true, true))
            .map(|(_, node)| (node.path.clone(), node.name.as_ref().to_owned(), node.depth))
            .collect::<Vec<_>>();
        assert_eq!(
            row_list,
            [
                (PathBuf::from("src/components/目录"), "src/components/目录".to_owned(), 0),
                (PathBuf::from("src/components/目录/file.rs"), "file.rs".to_owned(), 1),
            ]
        );
        assert_eq!(tree.node_list[0].display.as_ref(), "src/components/目录");
    }

    #[test]
    fn compaction_stops_at_branches_and_directories_with_files() {
        let tree = FileTree::from_paths(Path::new(WORKTREE), ["src/left/deep/a.rs", "src/right/deep/b.rs", "src/right/own.rs"].into_iter().map(Path::new));
        let row_list = tree
            .rows(&ListPanelState::new(true, true))
            .map(|(_, node)| (node.name.as_ref().to_owned(), node.depth))
            .collect::<Vec<_>>();
        assert_eq!(
            row_list,
            [
                ("src".to_owned(), 0),
                ("left/deep".to_owned(), 1),
                ("a.rs".to_owned(), 2),
                ("right".to_owned(), 1),
                ("deep".to_owned(), 2),
                ("b.rs".to_owned(), 3),
                ("own.rs".to_owned(), 2),
            ]
        );
    }

    #[test]
    fn folding_parent_hides_every_descendant_and_preserves_child_fold() {
        let tree = FileTree::from_paths(Path::new(WORKTREE), ["src/deep/nested/file.rs", "src/top.rs", "README.md"].into_iter().map(Path::new));
        let mut panel = ListPanelState::new(true, true);
        tree.node_list[1].set_collapsed(&tree.scope, &mut panel, true);
        tree.node_list[0].set_collapsed(&tree.scope, &mut panel, true);
        assert_eq!(visible_path_list(&tree, &panel), [PathBuf::from("src"), PathBuf::from("README.md")]);

        tree.node_list[0].set_collapsed(&tree.scope, &mut panel, false);
        assert_eq!(
            visible_path_list(&tree, &panel),
            [PathBuf::from("src"), PathBuf::from("src/deep/nested"), PathBuf::from("src/top.rs"), PathBuf::from("README.md")]
        );
    }

    #[test]
    fn sorted_flat_and_tree_rows_keep_original_file_indices() {
        let path_list = ["z.rs", "src/z.rs", "src/nested/deeper/b.rs", "src/a.rs", "Cargo.toml"];
        let tree = FileTree::from_paths(Path::new(WORKTREE), path_list.iter().map(Path::new));
        let file_index_list = |panel: &ListPanelState| {
            tree.rows(panel)
                .filter_map(|(_, node)| match node.kind {
                    FileTreeNodeKind::File { original_index } => {
                        assert_eq!(node.path, Path::new(path_list[original_index]));
                        Some(original_index)
                    }
                    FileTreeNodeKind::Directory { .. } => None,
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(file_index_list(&ListPanelState::new(false, true)), [4, 3, 2, 1, 0]);
        assert_eq!(file_index_list(&ListPanelState::new(true, true)), [2, 3, 1, 4, 0]);
    }

    #[test]
    fn folding_and_layout_belong_to_one_panel_in_one_workspace() {
        let tree = FileTree::from_paths(Path::new(WORKTREE), ["src/components/file.rs"].into_iter().map(Path::new));
        let mut first = WorkspaceState::default();
        let second = WorkspaceState::default();
        first.changes_panel.tree = true;
        tree.node_list[0].set_collapsed(&tree.scope, &mut first.changes_panel, false);
        first.repository_panel.tree = false;

        let expanded_path_list = [PathBuf::from("src/components"), PathBuf::from("src/components/file.rs")];
        assert_eq!(visible_path_list(&tree, &first.changes_panel), expanded_path_list);
        assert_eq!(visible_path_list(&tree, &first.files_panel), [PathBuf::from("src/components")]);
        assert_eq!(visible_path_list(&tree, &second.files_panel), [PathBuf::from("src/components")]);
        assert!(!second.changes_panel.tree);
        assert!(second.repository_panel.tree);
        assert!(!first.repository_panel.is_collapsed(Path::new(""), Path::new(WORKTREE)));

        first.changes_panel.tree = false;
        assert_eq!(visible_path_list(&tree, &first.changes_panel), [PathBuf::from("src/components/file.rs")]);
        first.changes_panel.tree = true;
        assert_eq!(visible_path_list(&tree, &first.changes_panel), expanded_path_list);
    }

    #[test]
    fn search_keeps_only_matching_ancestors_and_original_file_indices() {
        let path_list = ["src/sibling/skip.rs", "src/Target/deep/Needle.rs", "src/Target/keep.rs", "docs/guide.md", "zNEEDLE.txt"];
        let tree = FileTree::from_paths(Path::new(WORKTREE), path_list.iter().map(Path::new));
        let mut panel = ListPanelState::new(true, false);
        panel.query = "needle".into();
        assert_eq!(
            visible_path_list(&tree, &panel),
            [
                PathBuf::from("src"),
                PathBuf::from("src/Target"),
                PathBuf::from("src/Target/deep"),
                PathBuf::from("src/Target/deep/Needle.rs"),
                PathBuf::from("zNEEDLE.txt")
            ]
        );
        for tree_layout in [true, false] {
            panel.tree = tree_layout;
            let index_list = tree
                .rows(&panel)
                .filter_map(|(_, node)| match node.kind {
                    FileTreeNodeKind::File { original_index } => {
                        assert_eq!(node.path, Path::new(path_list[original_index]));
                        Some(original_index)
                    }
                    FileTreeNodeKind::Directory { .. } => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(index_list, [1, 4]);
        }
        panel.tree = true;
        panel.query = "target".into();
        assert_eq!(
            visible_path_list(&tree, &panel),
            [
                PathBuf::from("src"),
                PathBuf::from("src/Target"),
                PathBuf::from("src/Target/deep"),
                PathBuf::from("src/Target/deep/Needle.rs"),
                PathBuf::from("src/Target/keep.rs")
            ]
        );
    }

    #[test]
    fn search_temporarily_exposes_collapsed_matches_and_restores_panel_boundaries() {
        let tree = FileTree::from_paths(Path::new(WORKTREE), ["src/deep/nested/Needle.rs", "src/top.rs", "README.md"].into_iter().map(Path::new));
        let mut first = WorkspaceState::default();
        let second = WorkspaceState::default();
        tree.node_list[0].set_collapsed(&tree.scope, &mut first.files_panel, false);
        let folded_path_list = visible_path_list(&tree, &first.files_panel);
        first.files_panel.query = "needle".into();
        assert_eq!(
            visible_path_list(&tree, &first.files_panel),
            [PathBuf::from("src"), PathBuf::from("src/deep/nested"), PathBuf::from("src/deep/nested/Needle.rs")]
        );
        // Search-time click, Left/Right, and file selection cannot alter the saved folds.
        tree.node_list[0].set_collapsed(&tree.scope, &mut first.files_panel, true);
        tree.node_list[1].set_collapsed(&tree.scope, &mut first.files_panel, false);
        tree.reveal_file(Path::new("src/deep/nested/Needle.rs"), &mut first.files_panel);
        assert!(first.changes_panel.query.is_empty());
        assert!(first.repository_panel.query.is_empty());
        assert!(second.files_panel.query.is_empty());
        assert_eq!(visible_path_list(&tree, &second.files_panel), [PathBuf::from("src"), PathBuf::from("README.md")]);
        first.files_panel.tree = false;
        assert_eq!(visible_path_list(&tree, &first.files_panel), [PathBuf::from("src/deep/nested/Needle.rs")]);
        first.files_panel.tree = true;
        first.files_panel.query.clear();
        assert_eq!(visible_path_list(&tree, &first.files_panel), folded_path_list);
        first.files_panel.query = "absent".into();
        assert!(visible_path_list(&tree, &first.files_panel).is_empty());
        first.files_panel.tree = false;
        assert!(visible_path_list(&tree, &first.files_panel).is_empty());
    }

    #[test]
    fn newly_arriving_directories_stay_collapsed_and_compact_choices_survive_topology_changes() {
        let mut panel = ListPanelState::new(true, false);
        let original = FileTree::from_paths(Path::new(WORKTREE), ["src/components/deep/file.rs", "README.md"].into_iter().map(Path::new));
        assert_eq!(visible_path_list(&original, &panel), [PathBuf::from("src/components/deep"), PathBuf::from("README.md")]);
        original.node_list[0].set_collapsed(&original.scope, &mut panel, false);

        let refreshed = FileTree::from_paths(
            Path::new(WORKTREE),
            ["src/components/deep/file.rs", "src/other/file.rs", "src/own.rs", "README.md"].into_iter().map(Path::new),
        );
        assert_eq!(
            visible_path_list(&refreshed, &panel),
            [
                PathBuf::from("src"),
                PathBuf::from("src/components/deep"),
                PathBuf::from("src/components/deep/file.rs"),
                PathBuf::from("src/other"),
                PathBuf::from("src/own.rs"),
                PathBuf::from("README.md"),
            ]
        );
        refreshed.node_list[0].set_collapsed(&refreshed.scope, &mut panel, true);
        assert_eq!(visible_path_list(&original, &panel), [PathBuf::from("src/components/deep"), PathBuf::from("README.md")]);
        original.node_list[0].set_collapsed(&original.scope, &mut panel, false);
        assert_eq!(visible_path_list(&original, &panel).len(), 3);

        let other = FileTree::from_paths(Path::new("/workspace/other"), ["src/components/deep/file.rs"].into_iter().map(Path::new));
        assert_eq!(visible_path_list(&other, &panel), [PathBuf::from("src/components/deep")]);
        assert_eq!(visible_path_list(&original, &panel).len(), 3);
    }

    #[test]
    fn explicit_file_selection_reveals_only_its_ancestors_without_changing_selection() {
        let tree = FileTree::from_paths(Path::new(WORKTREE), ["src/deep/selected.rs", "src/sibling/other.rs", "src/own.rs"].into_iter().map(Path::new));
        let mut state = WorkspaceState { fs_file: 0, file: FileSelection::File(1), ..WorkspaceState::default() };
        tree.reveal_file(Path::new("src/deep/selected.rs"), &mut state.files_panel);
        assert_eq!(
            visible_path_list(&tree, &state.files_panel),
            [
                PathBuf::from("src"),
                PathBuf::from("src/deep"),
                PathBuf::from("src/deep/selected.rs"),
                PathBuf::from("src/sibling"),
                PathBuf::from("src/own.rs")
            ]
        );
        tree.node_list[0].set_collapsed(&tree.scope, &mut state.files_panel, true);
        assert_eq!(visible_path_list(&tree, &state.files_panel), [PathBuf::from("src")]);
        assert_eq!(state.fs_file, 0);
        assert_eq!(state.file, FileSelection::File(1));
    }

    #[test]
    fn initial_tree_reveal_opens_only_target_ancestors_and_remembers_scope() {
        let tree = FileTree::from_paths(Path::new(WORKTREE), ["src/deep/selected.rs", "src/other.rs", "zz/last.rs", "README.md"].into_iter().map(Path::new));
        let mut panel = ListPanelState::new(true, false);
        assert!(tree.reveal_initial(None, &mut panel));
        assert_eq!(
            visible_path_list(&tree, &panel),
            [
                PathBuf::from("src"),
                PathBuf::from("src/deep"),
                PathBuf::from("src/deep/selected.rs"),
                PathBuf::from("src/other.rs"),
                PathBuf::from("zz"),
                PathBuf::from("README.md")
            ]
        );
        assert!(panel.is_collapsed(&tree.scope, Path::new("zz")));
        panel.set_collapsed(&tree.scope, Path::new("src"), true);
        assert!(!tree.reveal_initial(Some(Path::new("src/deep/selected.rs")), &mut panel));
        assert_eq!(visible_path_list(&tree, &panel), [PathBuf::from("src"), PathBuf::from("zz"), PathBuf::from("README.md")]);
    }

    #[test]
    fn initial_tree_reveal_prefers_selected_file_and_waits_for_tree_and_empty_search() {
        let tree = FileTree::from_paths(Path::new(WORKTREE), ["src/deep/selected.rs", "src/other.rs", "zz/last.rs"].into_iter().map(Path::new));
        let mut panel = ListPanelState::new(false, false);
        assert!(!tree.reveal_initial(Some(Path::new("src/other.rs")), &mut panel));
        panel.tree = true;
        panel.query = "needle".into();
        assert!(!tree.reveal_initial(Some(Path::new("src/other.rs")), &mut panel));
        panel.query.clear();
        assert!(tree.reveal_initial(Some(Path::new("src/other.rs")), &mut panel));
        assert_eq!(
            visible_path_list(&tree, &panel),
            [PathBuf::from("src"), PathBuf::from("src/deep"), PathBuf::from("src/other.rs"), PathBuf::from("zz")]
        );
        assert!(panel.is_collapsed(&tree.scope, Path::new("src/deep")));
        assert!(!panel.is_collapsed(&tree.scope, Path::new("src")));
    }

    #[test]
    fn initial_tree_reveal_falls_back_to_first_file_without_claiming_an_empty_tree() {
        let tree = FileTree::from_paths(Path::new(WORKTREE), ["src/deep/selected.rs", "src/other.rs", "zz/last.rs"].into_iter().map(Path::new));
        let mut panel = ListPanelState::new(true, false);
        assert!(tree.reveal_initial(Some(Path::new("missing.rs")), &mut panel));
        assert_eq!(
            visible_path_list(&tree, &panel),
            [
                PathBuf::from("src"),
                PathBuf::from("src/deep"),
                PathBuf::from("src/deep/selected.rs"),
                PathBuf::from("src/other.rs"),
                PathBuf::from("zz")
            ]
        );
        let empty = FileTree::from_paths(Path::new(WORKTREE), std::iter::empty::<&Path>());
        let mut fresh = ListPanelState::new(true, false);
        assert!(!empty.reveal_initial(None, &mut fresh));
        let nonempty = FileTree::from_paths(Path::new(WORKTREE), ["only.rs"].into_iter().map(Path::new));
        assert!(nonempty.reveal_initial(None, &mut fresh));
        assert_eq!(visible_path_list(&nonempty, &fresh), [PathBuf::from("only.rs")]);
    }
}
