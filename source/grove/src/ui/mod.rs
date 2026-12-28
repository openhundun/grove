use crate::AboutGrove;
use crate::MinimizeWindow;
use crate::OpenSettings;
use crate::ZoomWindow;
use crate::fs_watch;
use crate::icon::view as icon_view;
use crate::icon::{self};
use crate::metrics::*;
use crate::settings::DiffContextMode;
use crate::settings::DiffViewMode;
use crate::settings::FontTarget;
use crate::settings::PanelViewMode;
use crate::settings::Typography;
use crate::terminal_session::Session;
use crate::workspace_state::DockMode;
use crate::workspace_state::FileSelection;
use crate::workspace_state::HistorySelection;
use crate::workspace_state::Mode;
use crate::workspace_state::WorkspaceState;
use ely_core::data_display::Avatar;
use ely_core::forms::InputEvent;
use ely_core::forms::TextInput;
use ely_core::menus::Menu;
use ely_core::menus::MenuItem;
use ely_core::overlays::Dialog;
use ely_core::primitives::FocusScope;
use ely_core::theme::ActiveTheme as _;
use ely_core::theme::AvatarSize;
use ely_editor::CodeEditor;
use ely_editor::LineNumbers;
use ely_git::Blame;
use ely_git::BlameAlignment;
use ely_git::BlameAuthor;
use ely_git::BlameColumn;
use ely_git::BlameLayout;
use ely_git::BlameTime;
use ely_git::BlameView;
use ely_git::DiffHighlighter;
use ely_git::DiffLayout;
use ely_git::DiffSide;
use ely_git::DiffViewer;
use ely_git::Stretch;
use gpui::{ScrollStrategy, UniformListScrollHandle};
use gpui_kit::assets::IconName;
use gpui_kit::base::ElementExt as _;
use gpui_kit::base::StyledExt as _;
use gpui_kit::base::h_flex;
use gpui_kit::base::v_flex;
use gpui_kit::component::Selectable;
use gpui_kit::component::Sizable;
use gpui_kit::component::TitleBar;
use gpui_kit::component::button::Button;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::list::ListItem;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use grove_core::data::*;
use grove_runtime::bus;
use jiff::Timestamp;
use std::cell::Cell;
use std::cell::RefCell;
use std::collections::HashMap;
use std::collections::HashSet;
use std::ops::Range;
use std::path::Path;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

mod commit;
mod detail;
mod file;
mod markdown;
mod markdown_theme;
mod repository;
mod settings;
mod terminal;
mod workspace;

const BG: u32 = 0xffffff;
const SURFACE: u32 = 0xf5f5f7;
const FG: u32 = 0x1d1d1f;
const SECONDARY: u32 = 0x424245;
const MUTED: u32 = 0x6e6e73;
const META: u32 = 0x86868b;
const BORDER: u32 = 0xe8e8ed;
const ACCENT: u32 = 0x0071e3;
const SELECT: u32 = 0xeaf2fd;
/// Solid tree guides sit one hairline above the panel surface.
const TREE_GUIDE: u32 = 0xd2d2d7;

actions!(grove, [ChangesMode, FilesMode, TerminalMode, HistoryMode, ToggleDock, NewTerminal, FindInFile]);
#[derive(Clone, Copy, PartialEq)]
enum DragAxis {
    Column,
    Row,
}

#[derive(Clone, Copy)]
enum SearchPanel {
    Repositories,
    Changes,
    Files,
    Sessions,
    Commits,
}

impl SearchPanel {
    fn index(self) -> usize {
        match self {
            Self::Repositories => 0,
            Self::Changes => 1,
            Self::Files => 2,
            Self::Sessions => 3,
            Self::Commits => 4,
        }
    }
}

#[derive(Clone, Copy)]
enum RefreshTarget {
    Repositories,
    Worktree,
    History,
    File,
    FileHistory,
}

type FileKey = (Option<Revision>, PathBuf);
struct FileView {
    data: FileData,
    image_source: Option<gpui_kit::ImageSource>,
    image_zoom: Option<f32>,
    editor: Option<Entity<CodeEditor>>,
    diff: Option<Rc<Vec<Stretch>>>,
    diff_scroll: UniformListScrollHandle,
    diff_open: HashSet<usize>,
    diff_code_folds: Vec<(DiffSide, usize)>,
    diff_rows: RefCell<Option<detail::DiffRowsCache>>,
    diff_change: Option<usize>,
    diff_blame_old: Option<BlameView>,
    diff_blame_new: Option<BlameView>,
    diff_highlighter: Option<DiffHighlighter>,
    blame_column: Option<BlameView>,
    markdown_preview: bool,
    error: Option<String>,
    hydrated: bool,
}
struct WorkspaceView {
    // A tab keeps its identity across Vec removals; a reopened root never reuses an old event target.
    id: usize,
    root: PathBuf,
    state: WorkspaceState,
    snapshot: Option<WorkspaceSnapshot>,
    worktree_data: Option<WorktreeData>,
    graph_list: Vec<ely_git::GraphRow>,
    history_data: Option<HistoryData>,
    /// The last read comparison range, kept while its commits are browsed so the list survives.
    compare_range: Option<CompareRange>,
    /// The selected file whose commit history is shown in the Commits panel, when scoped.
    file_history_path: Option<PathBuf>,
    file_history: Option<FileHistoryData>,
    file_history_error: Option<String>,
    file_history_stale: bool,
    files_tree: file::FileTree,
    changes_tree: file::FileTree,
    file_map: HashMap<FileKey, FileView>,
    file_key: Option<FileKey>,
    pending_file: bool,
    pending_file_history: bool,
    message_editor: Option<Entity<CodeEditor>>,
    selected_worktree: Option<PathBuf>,
    selected_commit: Option<String>,
    selected_file: Option<PathBuf>,
    selected_fs_file: Option<PathBuf>,
    generation: u64,
    loading: bool,
    error: Option<String>,
    task: Option<Task<()>>,
    repo_scroll: UniformListScrollHandle,
    commit_scroll: UniformListScrollHandle,
    file_scroll: UniformListScrollHandle,
    commit_columns: RefCell<Option<commit::TableColumns>>,
    search_input_list: [Option<Entity<TextInput>>; 5],
    search_subscription_list: Vec<Subscription>,
    session_list: Vec<Session>,
    next_session_id: usize,
    terminal_focus: bool,
    /// Native recursive watch of this workspace root; dropping the task stops it.
    _watch_task: Option<Task<()>>,
    /// Shared with the running watcher to skip Git-ignored directories.
    watch_ignored: Option<fs_watch::IgnoreFilter>,
    /// Whether the watcher is running; without it, activation refreshes act as the fallback.
    watching: bool,
    /// A files batch arrived while a read was in flight and still needs one worktree reload.
    watch_dirty: bool,
    /// Git metadata paths skipped while a read was in flight.
    pending_git_paths: Vec<PathBuf>,
    /// A skipped batch could add or remove a repository or worktree, so activation must rediscover.
    repository_dirty: bool,
    /// The selected worktree to reload after a targeted worktree-state read lands.
    reload_selected_after_states: Option<PathBuf>,
    /// True while the explicit `git fetch --all` action is running.
    fetching: bool,
    fetch_error: Option<String>,
    _fetch_task: Option<Task<()>>,
}
impl WorkspaceView {
    fn new(root: PathBuf, next_id: &mut usize, settings: &crate::settings::Settings) -> Self {
        let id = *next_id;
        *next_id = id.checked_add(1).expect("workspace identity exhausted");
        Self {
            id,
            root,
            state: WorkspaceState::from_settings(settings),
            snapshot: None,
            worktree_data: None,
            graph_list: Vec::new(),
            history_data: None,
            compare_range: None,
            file_history_path: None,
            file_history: None,
            file_history_error: None,
            file_history_stale: false,
            files_tree: file::FileTree::default(),
            changes_tree: file::FileTree::default(),
            file_map: HashMap::new(),
            file_key: None,
            pending_file: false,
            pending_file_history: false,
            message_editor: None,
            selected_worktree: None,
            selected_commit: None,
            selected_file: None,
            selected_fs_file: None,
            generation: 0,
            loading: false,
            error: None,
            task: None,
            repo_scroll: UniformListScrollHandle::new(),
            commit_scroll: UniformListScrollHandle::new(),
            file_scroll: UniformListScrollHandle::new(),
            commit_columns: RefCell::new(None),
            search_input_list: [None, None, None, None, None],
            search_subscription_list: Vec::new(),
            session_list: Vec::new(),
            next_session_id: 0,
            terminal_focus: false,
            _watch_task: None,
            watch_ignored: None,
            watching: false,
            watch_dirty: false,
            pending_git_paths: Vec::new(),
            repository_dirty: false,
            reload_selected_after_states: None,
            fetching: false,
            fetch_error: None,
            _fetch_task: None,
        }
    }
    fn worktree(&self) -> Option<&WorktreeSnapshot> {
        self.snapshot.as_ref()?.repository_list.get(self.state.repo)?.worktree_list.get(self.state.worktree)
    }
    fn revision(&self) -> Option<Revision> {
        match self.state.history {
            HistorySelection::Unstaged => Some(Revision::Unstaged),
            HistorySelection::Staged => Some(Revision::Staged),
            HistorySelection::Commit(index) => Some(Revision::Commit(self.worktree_data.as_ref()?.commit_list.get(index)?.oid.clone())),
            HistorySelection::FileCommit(index) => Some(Revision::Commit(self.file_history.as_ref()?.entry_list.get(index)?.oid.clone())),
            HistorySelection::Comparison => Some(Revision::Comparison(self.state.base_ref.clone()?)),
        }
    }
}

fn workspace_index(workspace_list: &[WorkspaceView], id: usize) -> Option<usize> {
    workspace_list.iter().position(|view| view.id == id)
}

/// The deepest checkout in the workspace whose path contains `path`.
fn deepest_worktree_path(snapshot: &WorkspaceSnapshot, path: &Path) -> Option<PathBuf> {
    snapshot
        .repository_list
        .iter()
        .flat_map(|repo| repo.worktree_list.iter())
        .filter(|worktree| path.starts_with(&worktree.path))
        .max_by_key(|worktree| worktree.path.components().count())
        .map(|worktree| worktree.path.clone())
}

/// Worktrees whose branch or cleanliness can change when these Git metadata paths change.
/// `None` means the path cannot be attributed and needs a full discovery.
fn affected_worktree_paths(snapshot: &WorkspaceSnapshot, git_paths: &[PathBuf]) -> Option<Vec<PathBuf>> {
    let mut path_set = HashSet::new();
    for git_path in git_paths {
        let mut matched = false;
        for repo in &snapshot.repository_list {
            if git_path.starts_with(repo.common_dir.join("worktrees")) {
                matched = true;
                path_set.extend(repo.worktree_list.iter().map(|worktree| worktree.path.clone()));
            }
        }
        if matched {
            continue;
        }
        let path = deepest_worktree_path(snapshot, git_path)?;
        path_set.insert(path);
    }
    let mut path_list: Vec<PathBuf> = path_set.into_iter().collect();
    path_list.sort();
    Some(path_list)
}

fn read_event_index(workspace_list: &[WorkspaceView], event: &ReadEvent) -> Option<usize> {
    workspace_index(workspace_list, event.workspace).filter(|&index| workspace_list[index].generation == event.generation)
}

fn gpui_image_format(format: grove_core::data::ImageFormat) -> gpui_kit::ImageFormat {
    match format {
        grove_core::data::ImageFormat::Png => gpui_kit::ImageFormat::Png,
        grove_core::data::ImageFormat::Jpeg => gpui_kit::ImageFormat::Jpeg,
        grove_core::data::ImageFormat::Gif => gpui_kit::ImageFormat::Gif,
        grove_core::data::ImageFormat::WebP => gpui_kit::ImageFormat::Webp,
        grove_core::data::ImageFormat::Svg => gpui_kit::ImageFormat::Svg,
        grove_core::data::ImageFormat::Bmp => gpui_kit::ImageFormat::Bmp,
        grove_core::data::ImageFormat::Tiff => gpui_kit::ImageFormat::Tiff,
        grove_core::data::ImageFormat::Ico => gpui_kit::ImageFormat::Ico,
        grove_core::data::ImageFormat::Pnm => gpui_kit::ImageFormat::Pnm,
    }
}

fn release_image_source(image_source: Option<gpui_kit::ImageSource>, cx: &mut App) {
    if let Some(image_source) = image_source {
        image_source.remove_asset(cx);
    }
}

fn remove_file_view(file_map: &mut HashMap<FileKey, FileView>, key: &FileKey, cx: &mut App) {
    if let Some(file) = file_map.remove(key) {
        release_image_source(file.image_source, cx);
    }
}

fn clear_file_views(file_map: &mut HashMap<FileKey, FileView>, cx: &mut App) {
    for (_, file) in file_map.drain() {
        release_image_source(file.image_source, cx);
    }
}
/// Compares a Git path entry with a relative path regardless of separator spelling.
fn same_git_path(candidate: &Path, relative: &Path, absolute: &Path) -> bool {
    candidate.components().eq(relative.components()) || candidate == absolute
}

/// Whether a Git path entry lives below the given directory row.
fn under_git_directory(candidate: &Path, relative: &Path) -> bool {
    let mut components = candidate.components();
    relative.components().all(|component| components.next() == Some(component)) && components.next().is_some()
}

/// The status bar caret readout; notifying it repaints only this label instead of the workspace root.
pub struct CursorMeter {
    label: Option<String>,
    watched: Option<Entity<CodeEditor>>,
    _observations: Vec<Subscription>,
}

fn cursor_position_label(line: usize, column: usize) -> String {
    format!("{line}:{column}")
}

impl CursorMeter {
    fn new() -> Self {
        Self { label: None, watched: None, _observations: Vec::new() }
    }

    fn set_editor(&mut self, editor: Option<Entity<CodeEditor>>, cx: &mut Context<Self>) {
        if self.watched == editor {
            return;
        }
        self._observations.clear();
        self.watched = editor;
        let label = self.watched.as_ref().map(|editor| {
            let (line, column) = editor.read(cx).position();
            cursor_position_label(line, column)
        });
        if self.label != label {
            self.label = label;
            cx.notify();
        }
        if let Some(editor) = self.watched.clone() {
            let subscription = cx.observe(&editor, |this, editor, cx| {
                let (line, column) = editor.read(cx).position();
                let label = Some(cursor_position_label(line, column));
                if this.label != label {
                    this.label = label;
                    cx.notify();
                }
            });
            self._observations.push(subscription);
        }
    }
}

impl Render for CursorMeter {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        if let Some(label) = self.label.clone() {
            div()
                .id("cursor-position")
                .role(Role::Label)
                .aria_label(label.clone())
                .pl(px(SPACE_1))
                .text_color(rgb(MUTED))
                .child(label)
                .into_any_element()
        } else {
            div().into_any_element()
        }
    }
}

/// The status bar's resident-memory readout; notifying it repaints only this line.
pub struct MemoryMeter {
    bytes: Option<u64>,
}

impl Render for MemoryMeter {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let (label, accessibility_label) = match self.bytes {
            Some(bytes) => {
                let label = format!("{:.1} MiB", bytes as f64 / (1024. * 1024.));
                let accessibility_label = format!("Current process resident memory: {label}");
                (label, accessibility_label)
            }
            None => ("— MiB".to_owned(), "Current process resident memory unavailable".to_owned()),
        };
        div().id("process-memory").role(Role::Label).aria_label(accessibility_label).text_color(rgb(META)).child(label)
    }
}

/// Which surface the find box searches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FindTarget {
    Preview,
    Diff,
    Terminal,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct DiffFindHit {
    side: DiffSide,
    line: usize,
    range: Range<usize>,
}

/// One hit in the detail surface.
#[derive(Clone, Debug)]
enum FindMatch {
    Preview(Range<usize>),
    Diff { stretch: usize, hits: Vec<DiffFindHit> },
}

#[derive(Default)]
struct FindState {
    visible: bool,
    target: Option<FindTarget>,
    input: Option<Entity<TextInput>>,
    subscription: Option<Subscription>,
    query: String,
    matches: Vec<FindMatch>,
    current: usize,
    /// The terminal's own search holds its matches; the box only mirrors its count.
    terminal_matches: usize,
    terminal_current: Option<usize>,
    error: Option<String>,
}

pub struct Grove {
    workspace_list: Vec<WorkspaceView>,
    active: usize,
    next_workspace_id: usize,
    focus: FocusHandle,
    body_bounds: Rc<Cell<Bounds<Pixels>>>,
    drag_axis: Option<DragAxis>,
    tab_drag: Option<usize>,
    tab_bounds: Rc<RefCell<HashMap<usize, Bounds<Pixels>>>>,
    settings: crate::settings::Settings,
    settings_panel: Entity<settings::SettingsPanel>,
    _settings_subscription: Subscription,
    settings_open: bool,
    cursor_meter: Entity<CursorMeter>,
    memory_meter: Entity<MemoryMeter>,
    find: FindState,
    _memory_task: Option<Task<()>>,
    _activation_subscription: Option<Subscription>,
}
impl Grove {
    pub fn new(root_list: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let (settings, error) = crate::settings::Settings::load(cx);
        let settings_panel = cx.new(|cx| settings::SettingsPanel::new(&settings, error, window, cx));
        let settings_subscription = cx.subscribe(&settings_panel, |this, _, event: &settings::SettingsChange, cx| match event {
            settings::SettingsChange::Typography { target, value } => this.set_typography(*target, value.clone(), cx),
            settings::SettingsChange::Navigation { target, value } => {
                match target {
                    FontTarget::Repositories => this.settings.repository_panel = *value,
                    FontTarget::Changes => this.settings.changes_panel = *value,
                    FontTarget::Files => this.settings.file_panel = *value,
                    _ => return,
                }
                this.persist_settings(cx);
            }
        });
        let mut next_workspace_id = 0;
        let workspace_list = root_list.into_iter().map(|root| WorkspaceView::new(root, &mut next_workspace_id, &settings)).collect();
        let cursor_meter = cx.new(|_| CursorMeter::new());
        let memory_meter = cx.new(|_| MemoryMeter { bytes: grove_platform::resident_memory_bytes() });
        let mut this = Self {
            workspace_list,
            active: 0,
            next_workspace_id,
            focus,
            body_bounds: Rc::new(Cell::new(Bounds::default())),
            drag_axis: None,
            tab_drag: None,
            tab_bounds: Rc::new(RefCell::new(HashMap::new())),
            settings,
            settings_panel,
            _settings_subscription: settings_subscription,
            settings_open: false,
            cursor_meter,
            memory_meter,
            find: FindState::default(),
            _memory_task: None,
            _activation_subscription: None,
        };
        this.apply_ui_theme(cx);
        let executor = cx.background_executor().clone();
        let meter = this.memory_meter.downgrade();
        this._memory_task = Some(cx.spawn(async move |_, cx| {
            loop {
                executor.timer(std::time::Duration::from_secs(2)).await;
                let memory_bytes = grove_platform::resident_memory_bytes();
                if meter
                    .update(cx, |meter, cx| {
                        if meter.bytes != memory_bytes {
                            meter.bytes = memory_bytes;
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        }));
        for index in 0..this.workspace_list.len() {
            this.refresh(index, cx);
        }
        for index in 0..this.workspace_list.len() {
            this.watch_workspace(index, cx);
        }
        // Watchers can miss events across sleep or network volumes; one activation check covers both.
        this._activation_subscription = Some(cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                this.refresh_on_activation(cx);
            }
        }));
        this
    }
    fn view(&self) -> &WorkspaceView {
        &self.workspace_list[self.active]
    }
    fn state(&self) -> &WorkspaceState {
        &self.view().state
    }
    fn state_mut(&mut self) -> &mut WorkspaceState {
        &mut self.workspace_list[self.active].state
    }

    fn set_typography(&mut self, target: FontTarget, value: Typography, cx: &mut Context<Self>) {
        self.settings.set_typography(target, value.clone());
        match target {
            FontTarget::Editor => {
                for view in &self.workspace_list {
                    if let Some(editor) = &view.message_editor {
                        editor.update(cx, |editor, cx| {
                            editor.set_typography(value.font_family.clone(), value.font_size, FontWeight(value.font_weight as f32), value.leading(), cx)
                        });
                    }
                    for file in view.file_map.values() {
                        if let Some(editor) = &file.editor {
                            editor.update(cx, |editor, cx| {
                                editor.set_typography(value.font_family.clone(), value.font_size, FontWeight(value.font_weight as f32), value.leading(), cx)
                            });
                        }
                    }
                }
            }
            FontTarget::Terminal => {
                for view in &self.workspace_list {
                    for session in &view.session_list {
                        if let Some(terminal) = &session.terminal {
                            terminal.update(cx, |terminal, cx| {
                                terminal.set_typography(value.font_family.clone(), value.font_size, FontWeight(value.font_weight as f32), value.leading(), cx)
                            });
                        }
                    }
                }
            }
            FontTarget::Ui | FontTarget::Description => self.apply_ui_theme(cx),
            FontTarget::Preview | FontTarget::Repositories | FontTarget::Changes | FontTarget::Files | FontTarget::Commits => {}
        }
        for view in &mut self.workspace_list {
            view.commit_columns.get_mut().take();
        }
        self.persist_settings(cx);
    }

    fn persist_settings(&mut self, cx: &mut Context<Self>) {
        let error = self.settings.save().err();
        self.settings_panel.update(cx, |panel, cx| panel.sync_panel_preferences(&self.settings, cx));
        self.settings_panel.update(cx, |panel, cx| panel.set_error(error, cx));
        cx.notify();
    }

    fn apply_ui_theme(&self, cx: &mut Context<Self>) {
        let ui = &self.settings.ui;
        {
            let theme = cx.global_mut::<ely_core::theme::Theme>();
            theme.font_family = ui.font_family.clone();
            // ELY fields use 16px rems while the root rem follows the primary UI size.
            theme.font_scale = 16. * self.settings.description.font_size / (13. * ui.font_size);
        }
        gpui_kit::component::Theme::update(cx, |theme| {
            theme.font_family = ui.font_family.clone();
            theme.font_size = px(ui.font_size);
        });
    }

    fn set_panel_layout(&mut self, workspace: usize, target: FontTarget, tree: bool, cx: &mut Context<Self>) {
        let state = &mut self.workspace_list[workspace].state;
        let (panel, preference) = match target {
            FontTarget::Repositories => (&mut state.repository_panel, &mut self.settings.repository_panel),
            FontTarget::Changes => (&mut state.changes_panel, &mut self.settings.changes_panel),
            FontTarget::Files => (&mut state.files_panel, &mut self.settings.file_panel),
            _ => return,
        };
        panel.tree = tree;
        preference.view_mode = if tree { PanelViewMode::Tree } else { PanelViewMode::Flat };
        self.reveal_initial_tree(workspace, cx);
        self.persist_settings(cx);
    }

    fn set_diff_layout(&mut self, workspace: usize, split: bool, cx: &mut Context<Self>) {
        self.workspace_list[workspace].state.split = split;
        self.settings.diff_panel.view_mode = if split { DiffViewMode::Split } else { DiffViewMode::Unified };
        self.persist_settings(cx);
    }

    fn set_diff_split_ratio(&mut self, workspace: usize, ratio: f32, cx: &mut Context<Self>) {
        let Some(workspace) = self.workspace_list.get_mut(workspace) else {
            return;
        };
        workspace.state.diff_split_ratio = ratio;
        cx.notify();
    }

    fn set_diff_context(&mut self, workspace: usize, full: bool, cx: &mut Context<Self>) {
        let view = &mut self.workspace_list[workspace];
        view.state.diff_full = full;
        if !full {
            for file in view.file_map.values_mut() {
                file.diff_open.clear();
            }
        }
        self.settings.diff_panel.context_mode = if full { DiffContextMode::Full } else { DiffContextMode::Collapsed };
        self.persist_settings(cx);
    }

    fn set_diff_blame(&mut self, workspace: usize, blame: bool, cx: &mut Context<Self>) {
        let Some(workspace) = self.workspace_list.get_mut(workspace) else {
            return;
        };
        workspace.state.diff_blame = blame;
        cx.notify();
    }

    fn set_file_blame(&mut self, workspace_id: usize, blame: bool, cx: &mut Context<Self>) {
        let Some(workspace) = self.workspace_list.iter_mut().find(|workspace| workspace.id == workspace_id) else {
            return;
        };
        workspace.state.file_blame = blame;
        let (editor, column) = match workspace.file_key.as_ref().and_then(|key| workspace.file_map.get(key)) {
            Some(file) => (file.editor.clone(), blame.then(|| file.blame_column.clone()).flatten()),
            None => (None, None),
        };
        if let Some(editor) = editor {
            match column {
                Some(column) => editor.update(cx, |editor, cx| editor.set_gutter_column(Some(Box::new(column)), cx)),
                None => editor.update(cx, |editor, cx| editor.set_gutter_column(None, cx)),
            }
        }
        cx.notify();
    }

    fn open_diff_context(&mut self, workspace_id: usize, key: &FileKey, stretch: usize, cx: &mut Context<Self>) {
        let Some(workspace) = workspace_index(&self.workspace_list, workspace_id) else {
            return;
        };
        let Some(file) = self.workspace_list[workspace].file_map.get_mut(key) else {
            return;
        };
        if matches!(file.diff.as_ref().and_then(|diff| diff.get(stretch)), Some(Stretch::Folded(_))) && file.diff_open.insert(stretch) {
            cx.notify();
        }
    }

    fn toggle_diff_code_fold(&mut self, workspace_id: usize, key: &FileKey, side: DiffSide, line: usize, cx: &mut Context<Self>) {
        let Some(workspace) = self.workspace_list.iter_mut().find(|workspace| workspace.id == workspace_id) else {
            return;
        };
        let Some(file) = workspace.file_map.get_mut(key) else {
            return;
        };
        if let Some(index) = file.diff_code_folds.iter().position(|target| *target == (side, line)) {
            file.diff_code_folds.remove(index);
        } else {
            file.diff_code_folds.push((side, line));
        }
        cx.notify();
    }

    fn close_diff_context(&mut self, workspace_id: usize, key: &FileKey, stretch: usize, cx: &mut Context<Self>) {
        let Some(workspace) = workspace_index(&self.workspace_list, workspace_id) else {
            return;
        };
        let view = &mut self.workspace_list[workspace];
        if !matches!(view.file_map.get(key).and_then(|file| file.diff.as_ref()).and_then(|diff| diff.get(stretch)), Some(Stretch::Folded(_))) {
            return;
        }
        if view.state.diff_full {
            for file in view.file_map.values_mut() {
                if let Some(diff) = &file.diff {
                    file.diff_open
                        .extend(diff.iter().enumerate().filter_map(|(index, part)| matches!(part, Stretch::Folded(_)).then_some(index)));
                }
            }
            view.state.diff_full = false;
        }
        if let Some(file) = view.file_map.get_mut(key) {
            file.diff_open.remove(&stretch);
        }
        cx.notify();
    }

    fn open_settings(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if self.settings_open {
            return;
        }
        self.settings_open = true;
        self.drag_axis = None;
        cx.notify();
    }

    fn close_settings(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.settings_open = false;
        cx.notify();
    }

    fn settings_dialog(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity().downgrade();
        let search_focus = self.settings_panel.read(cx).focus_handle(cx);
        Dialog::new("grove-settings", "Settings", move |_, cx| {
            let Some(entity) = entity.upgrade() else {
                return;
            };
            entity.update(cx, |this, cx| {
                this.settings_open = false;
                cx.notify();
            });
        })
        .width(px(960.))
        .height(px(680.))
        .close_button(true)
        .focus_first(search_focus)
        .child(self.settings_panel.clone())
    }

    fn request(&mut self, index: usize, request: ReadRequest, cx: &mut Context<Self>) {
        let view = &mut self.workspace_list[index];
        view.generation += 1;
        let generation = view.generation;
        let workspace_id = view.id;
        view.loading = true;
        view.error = None;
        view.reload_selected_after_states = None;
        view.pending_file = matches!(request, ReadRequest::File { .. });
        view.pending_file_history = matches!(request, ReadRequest::FileHistory { .. });
        view.task = Some(cx.spawn(async move |this, cx| {
            let event = cx.background_spawn(async move { bus::execute(workspace_id, generation, request) }).await;
            let _ = this.update(cx, |this, cx| this.receive(event, cx));
        }));
        cx.notify();
    }
    fn refresh(&mut self, index: usize, cx: &mut Context<Self>) {
        let view = &mut self.workspace_list[index];
        view.fetch_error = None;
        let root = view.root.clone();
        self.request(index, ReadRequest::Discover { root }, cx);
    }
    fn fetch_repository(&mut self, workspace: usize, path: PathBuf, cx: &mut Context<Self>) {
        let Some(workspace_id) = self.workspace_list.get(workspace).map(|view| view.id) else {
            return;
        };
        let view = &mut self.workspace_list[workspace];
        if view.fetching {
            return;
        }
        view.fetching = true;
        view.fetch_error = None;
        view._fetch_task = Some(cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move { grove_runtime::fetch_all(&path) }).await;
            let _ = this.update(cx, |this, cx| {
                let Some(index) = workspace_index(&this.workspace_list, workspace_id) else {
                    return;
                };
                this.workspace_list[index].fetching = false;
                match result {
                    Ok(()) => this.refresh(index, cx),
                    Err(error) => {
                        this.workspace_list[index].fetch_error = Some(error);
                        cx.notify();
                    }
                }
            });
        }));
        cx.notify();
    }
    fn refresh_panel(&mut self, target: RefreshTarget, _: &mut Window, cx: &mut Context<Self>) {
        let index = self.active;
        match target {
            RefreshTarget::Repositories => {
                let view = &mut self.workspace_list[index];
                view.watch_dirty = false;
                view.repository_dirty = false;
                self.refresh(index, cx);
            }
            RefreshTarget::Worktree => {
                let view = &mut self.workspace_list[index];
                clear_file_views(&mut view.file_map, cx);
                view.message_editor = None;
                if let Some(path) = view.selected_worktree.clone() {
                    let root = view.root.clone();
                    self.request(index, ReadRequest::Worktree { root, path }, cx);
                } else {
                    self.refresh(index, cx);
                }
            }
            RefreshTarget::History => {
                let view = &mut self.workspace_list[index];
                let revision = view.revision();
                view.file_map.retain(|(key, _), file| {
                    if key == &revision {
                        release_image_source(file.image_source.take(), cx);
                        false
                    } else {
                        true
                    }
                });
                view.message_editor = None;
                self.load_history(index, cx);
            }
            RefreshTarget::File => {
                let view = &mut self.workspace_list[index];
                if let Some(key) = &view.file_key {
                    remove_file_view(&mut view.file_map, key, cx);
                }
                self.load_file(index, cx);
            }
            RefreshTarget::FileHistory => {
                self.workspace_list[index].file_history_error = None;
                self.request_file_history(index, cx);
            }
        }
        cx.notify();
    }

    /// Starts the native recursive watch for one workspace root; the task owns it until the app quits.
    fn watch_workspace(&mut self, index: usize, cx: &mut Context<Self>) {
        let root = self.workspace_list[index].root.clone();
        let workspace_id = self.workspace_list[index].id;
        let ignored_path_list = grove_runtime::ignored_directories(&root);
        let Some(watch) = fs_watch::start(&root, ignored_path_list) else { return };
        self.workspace_list[index].watch_ignored = Some(watch.ignored.clone());
        let executor = cx.background_executor().clone();
        let task = cx.spawn(async move |this, cx| {
            let _watcher = watch.watcher;
            let receiver = watch.receiver;
            loop {
                let Ok(change) = receiver.recv().await else { break };
                // The event that woke the loop is the first of the batch, not a discard: a single
                // delete or save is the common case and must still reach the refresh.
                let mut batch = fs_watch::Batch::default();
                batch.push(change);
                loop {
                    // One quiet window after the last event turns a save burst or one Git command into one refresh.
                    executor.timer(fs_watch::QUIET).await;
                    match receiver.try_recv() {
                        Ok(change) => batch.push(change),
                        Err(smol::channel::TryRecvError::Empty) => break,
                        Err(smol::channel::TryRecvError::Closed) => return,
                    }
                }
                if this.update(cx, |this, cx| this.apply_watch_batch(workspace_id, batch, cx)).is_err() {
                    break;
                }
            }
        });
        self.workspace_list[index]._watch_task = Some(task);
        self.workspace_list[index].watching = true;
    }

    /// Re-reads the selected worktree without discarding folds, scroll positions or the open file.
    fn reload_worktree(&mut self, index: usize, cx: &mut Context<Self>) {
        let view = &self.workspace_list[index];
        if view.loading {
            return;
        }
        let Some(path) = view.selected_worktree.clone() else { return };
        let root = view.root.clone();
        self.request(index, ReadRequest::Worktree { root, path }, cx);
    }

    /// Applies one debounced filesystem batch: refresh exactly the panels the change can reach.
    fn apply_watch_batch(&mut self, workspace_id: usize, batch: fs_watch::Batch, cx: &mut Context<Self>) {
        let Some(index) = workspace_index(&self.workspace_list, workspace_id) else {
            return;
        };
        // An in-flight read already observes the current tree when it lands, but activation must
        // catch up on a batch that arrived meanwhile.
        let new_worktree = batch.git.is_empty() && !batch.repositories && batch.files.iter().any(|path| fs_watch::holds_repository(path));
        if self.workspace_list[index].loading {
            let view = &mut self.workspace_list[index];
            view.watch_dirty |= batch.has_files();
            view.pending_git_paths.extend(batch.git);
            view.repository_dirty |= batch.repositories || new_worktree;
            return;
        }
        self.workspace_list[index].watch_dirty = false;
        self.workspace_list[index].repository_dirty = false;
        if batch.repositories || new_worktree {
            self.refresh(index, cx);
            return;
        }
        let selected_path = self.workspace_list[index].selected_worktree.clone();
        let files_hit_selected = batch.has_files()
            && (batch.truncated
                || match self.workspace_list[index].snapshot.as_ref() {
                    Some(snapshot) => batch.files.iter().any(|path| deepest_worktree_path(snapshot, path).as_deref() == selected_path.as_deref()),
                    None => selected_path.is_some(),
                });
        if batch.has_files() {
            self.mark_watch_dirty(index, &batch.files, cx);
            let view = &mut self.workspace_list[index];
            if let Some(key) = view.file_key.clone()
                && key.0.as_ref().is_none_or(|revision| matches!(revision, Revision::Unstaged | Revision::Staged))
            {
                let changed = batch.truncated
                    || view.selected_worktree.as_ref().is_some_and(|worktree| {
                        let absolute = worktree.join(&key.1);
                        batch.files.iter().any(|path| path == &absolute || absolute.starts_with(path))
                    });
                if changed {
                    remove_file_view(&mut view.file_map, &key, cx);
                }
            }
        }
        if !batch.git.is_empty() {
            self.apply_git_watch(index, &batch.git, files_hit_selected, cx);
            return;
        }
        if files_hit_selected {
            self.reload_worktree(index, cx);
        }
    }

    /// Checks only the checkouts a Git metadata write can reach; unrelated worktrees keep their state.
    fn apply_git_watch(&mut self, index: usize, git_paths: &[PathBuf], reload_selected: bool, cx: &mut Context<Self>) {
        let root = self.workspace_list[index].root.clone();
        let affected = self.workspace_list[index].snapshot.as_ref().and_then(|snapshot| affected_worktree_paths(snapshot, git_paths));
        let Some(affected) = affected else {
            self.refresh(index, cx);
            return;
        };
        let selected_path = self.workspace_list[index].selected_worktree.clone();
        let selected_affected = selected_path.as_ref().is_some_and(|path| affected.iter().any(|candidate| candidate == path));
        if selected_affected {
            clear_file_views(&mut self.workspace_list[index].file_map, cx);
        }
        let reload_selected = reload_selected || selected_affected;
        if !affected.is_empty() {
            self.request(index, ReadRequest::Worktrees { root, path_list: affected }, cx);
            if reload_selected {
                self.workspace_list[index].reload_selected_after_states = selected_path;
            }
        } else if reload_selected {
            self.reload_worktree(index, cx);
        }
    }

    /// Marks the checkout a working-tree write landed in dirty without running Git for every worktree.
    fn mark_watch_dirty(&mut self, index: usize, path_list: &[PathBuf], cx: &mut Context<Self>) {
        let Some(snapshot) = self.workspace_list[index].snapshot.as_mut() else { return };
        let mut changed = false;
        for absolute in path_list {
            // Finder and editor metadata files do not make a checkout dirty; Git sees them as ignored.
            if absolute.file_name().is_some_and(|name| name.to_string_lossy().starts_with('.')) {
                continue;
            }
            let Some(owner) = deepest_worktree_path(snapshot, absolute) else { continue };
            if let Some(worktree) = snapshot
                .repository_list
                .iter_mut()
                .flat_map(|repo| repo.worktree_list.iter_mut())
                .find(|worktree| worktree.path == owner)
                && !worktree.dirty
            {
                worktree.dirty = true;
                changed = true;
            }
        }
        if changed {
            cx.notify();
        }
    }

    /// Re-reads the active worktree when the window regains focus. A healthy watcher keeps the
    /// data current while the window is inactive, so only gaps (batches skipped while loading, or
    /// a watcher that never started) need this fallback.
    fn refresh_on_activation(&mut self, cx: &mut Context<Self>) {
        let index = self.active;
        let (loading, watching, watch_dirty, repository_dirty, pending_git) = {
            let view = &self.workspace_list[index];
            (view.loading, view.watching, view.watch_dirty, view.repository_dirty, !view.pending_git_paths.is_empty())
        };
        if loading {
            return;
        }
        if watching && !watch_dirty && !repository_dirty && !pending_git {
            return;
        }
        if pending_git && !repository_dirty && watching {
            self.flush_pending_watch(index, cx);
            return;
        }
        let discover = repository_dirty || !watching;
        self.workspace_list[index].watch_dirty = false;
        self.workspace_list[index].pending_git_paths.clear();
        self.workspace_list[index].repository_dirty = false;
        if discover {
            self.refresh(index, cx);
        } else {
            if let Some(key) = self.workspace_list[index].file_key.clone() {
                remove_file_view(&mut self.workspace_list[index].file_map, &key, cx);
            }
            self.reload_worktree(index, cx);
        }
    }

    fn receive(&mut self, event: ReadEvent, cx: &mut Context<Self>) {
        let Some(index) = read_event_index(&self.workspace_list, &event) else {
            return;
        };
        let file_history_request = self.workspace_list[index].pending_file_history;
        self.workspace_list[index].loading = false;
        self.workspace_list[index].pending_file = false;
        self.workspace_list[index].pending_file_history = false;
        let result = event.result;
        if file_history_request {
            match result {
                Ok(result) => self.apply_read_result(index, Ok(result), cx),
                Err(error) => {
                    if self.workspace_list[index].file_history_path.is_some() {
                        self.workspace_list[index].file_history_error = Some(error);
                        cx.notify();
                    }
                }
            }
        } else {
            self.apply_read_result(index, result, cx);
        }
        self.flush_pending_watch(index, cx);
        if !self.workspace_list[index].loading && self.workspace_list[index].file_history_stale {
            self.workspace_list[index].file_history_stale = false;
            if self.workspace_list[index].file_history_path.is_some() {
                self.request_file_history(index, cx);
            }
        }
    }

    /// Applies one completed read, preserving each result's follow-up request chain.
    fn apply_read_result(&mut self, index: usize, result: Result<ReadResult, String>, cx: &mut Context<Self>) {
        let result = match result {
            Ok(result) => result,
            Err(error) => {
                self.workspace_list[index].error = Some(error);
                cx.notify();
                return;
            }
        };
        match result {
            ReadResult::Workspace(snapshot) => {
                let view = &mut self.workspace_list[index];
                let previous_worktree = view.selected_worktree.clone();
                if let Some(selected) = &view.selected_worktree {
                    if let Some((repo, worktree)) = snapshot
                        .repository_list
                        .iter()
                        .enumerate()
                        .find_map(|(repo, data)| data.worktree_list.iter().position(|worktree| &worktree.path == selected).map(|worktree| (repo, worktree)))
                    {
                        view.state.repo = repo;
                        view.state.worktree = worktree;
                    } else {
                        view.state.repo = 0;
                        view.state.worktree = 0;
                    }
                }
                if let Some(filter) = &view.watch_ignored {
                    filter.set(snapshot.ignored_path_list.clone());
                }
                view.snapshot = Some(snapshot);
                view.root = view.snapshot.as_ref().unwrap().root.clone();
                let next_worktree = view.worktree().map(|worktree| worktree.path.clone());
                if previous_worktree.is_none() || previous_worktree != next_worktree {
                    clear_file_views(&mut view.file_map, cx);
                    let had_file_commit = matches!(view.state.history, HistorySelection::FileCommit(_));
                    view.file_history_path = None;
                    view.file_history = None;
                    view.file_history_error = None;
                    view.file_history_stale = false;
                    if had_file_commit {
                        view.state.select_history(HistorySelection::Unstaged);
                    }
                }
                cx.notify();
                if let Some(path) = next_worktree {
                    view.selected_worktree = Some(path.clone());
                    let root = view.root.clone();
                    self.request(index, ReadRequest::Worktree { root, path }, cx);
                }
            }
            ReadResult::Worktrees(state_list) => {
                if let Some(snapshot) = self.workspace_list[index].snapshot.as_mut() {
                    for state in state_list {
                        let WorktreeSnapshot { path, branch, head, ahead, behind, upstream, dirty, .. } = state;
                        if let Some(worktree) = snapshot
                            .repository_list
                            .iter_mut()
                            .flat_map(|repo| repo.worktree_list.iter_mut())
                            .find(|worktree| worktree.path == path)
                        {
                            worktree.branch = branch;
                            worktree.head = head;
                            worktree.ahead = ahead;
                            worktree.behind = behind;
                            worktree.upstream = upstream;
                            worktree.dirty = dirty;
                        }
                    }
                }
                let reload_selected = self.workspace_list[index].reload_selected_after_states.take();
                cx.notify();
                if let Some(path) = reload_selected
                    && self.workspace_list[index].selected_worktree.as_ref() == Some(&path)
                {
                    self.reload_worktree(index, cx);
                }
            }
            ReadResult::Worktree(data) => {
                let view = &mut self.workspace_list[index];
                if view.selected_worktree.as_ref() != Some(&data.path) {
                    return;
                }
                // A target removed outside Grove (branch deleted, remote pruned) or no longer a
                // remote branch falls back to the local view instead of holding a stale comparison.
                let target_exists = view
                    .state
                    .base_ref
                    .as_ref()
                    .is_none_or(|reference| data.base_ref_list.iter().any(|base| &base.reference == reference && base.remote.is_some()));
                if !target_exists {
                    view.state.base_ref = None;
                    view.compare_range = None;
                }
                // The target remote starts at `origin`; a user choice that this read no longer
                // publishes (remote removed), or no choice when a remote appears, falls back to
                // that default.
                if !view.state.target_remote_chosen {
                    view.state.target_remote = data.default_compare_repository();
                    view.state.target_remote_chosen = true;
                } else if !data.has_compare_repository(&view.state.target_remote) {
                    view.state.target_remote = data.default_compare_repository();
                }
                if view.state.base_ref.is_none() && matches!(view.state.history, HistorySelection::Comparison) {
                    view.state.history = HistorySelection::Unstaged;
                }
                if let Some(oid) = &view.selected_commit {
                    if let Some(commit) = data.commit_list.iter().position(|commit| &commit.oid == oid) {
                        view.state.history = HistorySelection::Commit(commit);
                    } else {
                        view.state.select_history(HistorySelection::Unstaged);
                        view.selected_commit = None;
                    }
                }
                // The repository tree shows this checkout's badges; keep them in step with the read.
                if let Some(snapshot) = view.snapshot.as_mut()
                    && let Some(worktree) = snapshot
                        .repository_list
                        .iter_mut()
                        .flat_map(|repo| repo.worktree_list.iter_mut())
                        .find(|worktree| worktree.path == data.path)
                {
                    worktree.branch = data.branch.clone();
                    worktree.head = data.head.clone();
                    worktree.ahead = data.ahead;
                    worktree.behind = data.behind;
                    worktree.upstream = data.upstream.clone();
                    worktree.dirty = !data.unstaged_list.is_empty() || !data.staged_list.is_empty();
                }
                view.files_tree = file::FileTree::from_paths(&data.path, data.file_list.iter().map(|path| path.as_path()));
                if view.state.mode == Mode::Files {
                    // A file removed outside Grove must not keep the tree or the preview on it.
                    let selected = view.selected_fs_file.as_ref().and_then(|path| data.file_list.iter().position(|file| file == path));
                    let selected = selected.unwrap_or_else(|| view.state.fs_file.min(data.file_list.len().saturating_sub(1)));
                    view.state.fs_file = selected;
                    view.selected_fs_file = data.file_list.get(selected).cloned();
                    if view.selected_fs_file.is_none() {
                        view.file_key = None;
                    }
                }
                let graph_list = commit::graph_rows(&data.commit_list);
                let history = match view.state.history {
                    HistorySelection::Unstaged => Some(HistoryData {
                        revision: Revision::Unstaged,
                        message: String::new(),
                        file_list: data.unstaged_list.clone(),
                        compare: None,
                    }),
                    HistorySelection::Staged => Some(HistoryData {
                        revision: Revision::Staged,
                        message: String::new(),
                        file_list: data.staged_list.clone(),
                        compare: None,
                    }),
                    _ => None,
                };
                let previous_head = view.worktree_data.as_ref().and_then(|data| data.head.clone());
                let file_history_head_changed = view.file_history_path.is_some() && previous_head.as_deref() != data.head.as_deref();
                view.worktree_data = Some(data);
                view.graph_list = graph_list;
                view.commit_columns.get_mut().take();
                if file_history_head_changed {
                    view.file_history_stale = true;
                }
                if let Some(history) = history {
                    if !self.apply_history_data(index, history, cx) {
                        return;
                    }
                } else {
                    self.load_history(index, cx);
                }
                self.reveal_initial_tree(index, cx);
            }
            ReadResult::History(data) => {
                if !self.apply_history_data(index, data, cx) {
                    return;
                }
            }
            ReadResult::FileHistory(data) => {
                let view = &mut self.workspace_list[index];
                if view.file_history_path.as_ref() != Some(&data.path) {
                    return;
                }
                let selected_oid = match view.state.history {
                    HistorySelection::FileCommit(entry_index) => view.file_history.as_ref().and_then(|history| history.entry_list.get(entry_index)).map(|entry| entry.oid.clone()),
                    _ => None,
                };
                view.file_history = Some(data);
                view.file_history_error = None;
                let mut reload_history = false;
                if let Some(oid) = selected_oid {
                    if let Some(entry_index) = view.file_history.as_ref().and_then(|history| history.entry_list.iter().position(|entry| entry.oid == oid)) {
                        view.state.history = HistorySelection::FileCommit(entry_index);
                    } else {
                        view.state.select_history(HistorySelection::Unstaged);
                        view.selected_commit = None;
                        view.selected_file = None;
                        view.history_data = None;
                        view.changes_tree = file::FileTree::default();
                        view.file_key = None;
                        reload_history = true;
                    }
                }
                cx.notify();
                if reload_history {
                    self.load_history(index, cx);
                }
            }
            ReadResult::File(mut data) => {
                let image_source = match &mut data.content {
                    FileContent::Image(image) => Some(gpui_kit::ImageSource::Image(Arc::new(gpui_kit::Image::from_bytes(
                        gpui_image_format(image.format),
                        std::mem::take(&mut image.bytes),
                    )))),
                    _ => None,
                };
                let view = &mut self.workspace_list[index];
                if let Some(key) = &view.file_key {
                    remove_file_view(&mut view.file_map, key, cx);
                    view.file_map.insert(
                        key.clone(),
                        FileView {
                            data,
                            image_source,
                            image_zoom: None,
                            editor: None,
                            diff: None,
                            diff_scroll: UniformListScrollHandle::new(),
                            diff_open: HashSet::new(),
                            diff_code_folds: Vec::new(),
                            diff_rows: RefCell::new(None),
                            diff_change: None,
                            diff_blame_old: None,
                            diff_blame_new: None,
                            diff_highlighter: None,
                            blame_column: None,
                            markdown_preview: false,
                            error: None,
                            hydrated: false,
                        },
                    );
                }
            }
        }
        cx.notify();
    }

    /// Auto-reveals the selected file, or the first file, once for the active tree panel of a worktree.
    fn reveal_initial_tree(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(view) = self.workspace_list.get_mut(index) else {
            return;
        };
        let mode = view.state.mode;
        let selected = match mode {
            Mode::Files => view.selected_fs_file.clone(),
            Mode::Changes => {
                if matches!(view.state.file, FileSelection::Message) {
                    None
                } else {
                    view.selected_file.clone()
                }
            }
        };
        let revealed = match mode {
            Mode::Files => view.files_tree.reveal_initial(selected.as_deref(), &mut view.state.files_panel),
            Mode::Changes => view.changes_tree.reveal_initial(selected.as_deref(), &mut view.state.changes_panel),
        };
        if revealed {
            let row = match mode {
                Mode::Files => view.files_tree.row_position(&view.state.files_panel, view.state.fs_file),
                Mode::Changes => view.state.file.file_index().and_then(|index| view.changes_tree.row_position(&view.state.changes_panel, index)),
            };
            if let Some(row) = row {
                let offset = usize::from(mode == Mode::Changes && matches!(view.state.history, HistorySelection::Commit(_)) && view.state.changes_panel.matches_query("COMMIT_MSG"));
                view.file_scroll.scroll_to_item(row + offset, ScrollStrategy::Nearest);
            }
            cx.notify();
        }
    }

    /// Applies history data to the workspace; returns whether it matched the current selection.
    fn apply_history_data(&mut self, index: usize, data: HistoryData, cx: &mut Context<Self>) -> bool {
        let view = &mut self.workspace_list[index];
        if view.revision().as_ref() != Some(&data.revision) {
            return false;
        }
        // A status/tree refresh must not remount an unchanged message editor.
        if view.history_data.as_ref().is_none_or(|history| history.message != data.message) {
            view.message_editor = None;
        }
        if let Some(compare) = data.compare.clone() {
            view.compare_range = Some(compare);
        }
        let previous_selected = view.selected_file.clone();
        let history_changed = view.history_data.as_ref().is_none_or(|history| history.revision != data.revision);
        let selected = view
            .selected_file
            .as_ref()
            .and_then(|path| data.file_list.iter().position(|file| &file.path == path))
            .unwrap_or_else(|| view.state.file.file_index().unwrap_or(0).min(data.file_list.len().saturating_sub(1)));
        if !matches!(view.state.file, FileSelection::Message) {
            // A change that vanished outside Grove (reverted or deleted) hands the selection
            // to its nearest surviving row instead of leaving a stale preview behind.
            view.state.file = FileSelection::File(selected);
            view.selected_file = data.file_list.get(selected).map(|file| file.path.clone());
        }
        if history_changed || view.selected_file != previous_selected {
            view.state.changes_panel.reset_auto_reveal();
        }
        let Some(worktree) = view.selected_worktree.as_deref() else {
            return false;
        };
        view.changes_tree = file::FileTree::from_paths(worktree, data.file_list.iter().map(|file| file.path.as_path()));
        view.history_data = Some(data);
        self.load_file(index, cx);
        self.reveal_initial_tree(index, cx);
        true
    }

    /// Replays watcher batches queued while a read was loading once the request chain is idle.
    fn flush_pending_watch(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.workspace_list.get(index).is_none_or(|view| view.loading) {
            return;
        }
        let (repository_dirty, watch_dirty, git_paths) = {
            let view = &mut self.workspace_list[index];
            let repository_dirty = std::mem::take(&mut view.repository_dirty);
            let watch_dirty = std::mem::take(&mut view.watch_dirty);
            let git_paths = std::mem::take(&mut view.pending_git_paths);
            (repository_dirty, watch_dirty, git_paths)
        };
        if !repository_dirty && !watch_dirty && git_paths.is_empty() {
            return;
        }
        if repository_dirty {
            self.refresh(index, cx);
            return;
        }
        if watch_dirty && let Some(key) = self.workspace_list[index].file_key.clone() {
            remove_file_view(&mut self.workspace_list[index].file_map, &key, cx);
        }
        if !git_paths.is_empty() {
            self.apply_git_watch(index, &git_paths, watch_dirty, cx);
        } else if watch_dirty {
            self.reload_worktree(index, cx);
        }
    }
    fn load_history(&mut self, index: usize, cx: &mut Context<Self>) {
        let view = &self.workspace_list[index];
        let (Some(revision), Some(path)) = (view.revision(), view.selected_worktree.clone()) else {
            return;
        };
        let root = view.root.clone();
        self.request(index, ReadRequest::History { root, path, revision }, cx);
    }
    fn load_file(&mut self, index: usize, cx: &mut Context<Self>) {
        let view = &mut self.workspace_list[index];
        if view.loading && !view.pending_file {
            return;
        }
        let (revision, file) = if view.state.mode == Mode::Files {
            let Some(data) = &view.worktree_data else {
                return;
            };
            let selected = view
                .selected_fs_file
                .as_ref()
                .and_then(|path| data.file_list.iter().position(|file| file == path))
                .unwrap_or(view.state.fs_file);
            view.state.fs_file = selected;
            (None, data.file_list.get(selected).cloned())
        } else {
            let FileSelection::File(selected) = view.state.file else {
                return;
            };
            (view.revision(), view.history_data.as_ref().and_then(|data| data.file_list.get(selected)).map(|file| file.path.clone()))
        };
        let Some(file) = file else {
            view.file_key = None;
            return;
        };
        let key = (revision.clone(), file.clone());
        view.file_key = Some(key.clone());
        if view.loading && view.pending_file {
            view.generation += 1;
            view.task = None;
            view.loading = false;
            view.pending_file = false;
        }
        if view.file_map.contains_key(&key) {
            return;
        }
        let Some(path) = view.selected_worktree.clone() else {
            return;
        };
        let root = view.root.clone();
        self.request(index, ReadRequest::File { root, path, revision, file }, cx);
    }
    fn set_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        if self.find.visible {
            self.close_find(cx);
        }
        self.state_mut().set_mode(mode);
        self.workspace_list[self.active].terminal_focus = false;
        self.load_file(self.active, cx);
        self.reveal_initial_tree(self.active, cx);
        cx.notify();
    }

    fn toggle_dock(&mut self, mode: DockMode, cx: &mut Context<Self>) {
        self.forget_terminal_find();
        self.state_mut().toggle_dock(mode);
        self.workspace_list[self.active].terminal_focus = self.state().terminal_visible();
        self.drag_axis = None;
        cx.notify();
    }

    fn toggle_dock_visibility(&mut self, cx: &mut Context<Self>) {
        self.forget_terminal_find();
        self.state_mut().toggle_dock_visibility();
        self.workspace_list[self.active].terminal_focus = self.state().terminal_visible();
        self.drag_axis = None;
        cx.notify();
    }
    fn select_worktree(&mut self, repo: usize, worktree: usize, cx: &mut Context<Self>) {
        let view = &mut self.workspace_list[self.active];
        view.state.repo = repo;
        view.state.worktree = worktree;
        let Some(path) = view.worktree().map(|worktree| worktree.path.clone()) else {
            return;
        };
        view.selected_worktree = Some(path.clone());
        view.selected_commit = None;
        view.selected_file = None;
        view.selected_fs_file = None;
        let mode = view.state.mode;
        view.state.select_history(HistorySelection::Unstaged);
        view.state.set_mode(mode);
        view.terminal_focus = view.state.terminal_visible();
        // Another checkout gets its own pull-request default; a stale group name never carries over.
        view.state.base_ref = None;
        view.state.target_remote = None;
        view.state.target_remote_chosen = false;
        view.state.fs_file = 0;
        view.worktree_data = None;
        view.commit_columns.get_mut().take();
        view.history_data = None;
        view.compare_range = None;
        view.file_history_path = None;
        view.file_history = None;
        view.file_history_error = None;
        view.file_history_stale = false;
        view.files_tree = file::FileTree::default();
        view.changes_tree = file::FileTree::default();
        view.file_key = None;
        clear_file_views(&mut view.file_map, cx);
        let root = view.root.clone();
        self.request(self.active, ReadRequest::Worktree { root, path }, cx);
    }
    fn open_worktree_changes(&mut self, repo: usize, worktree: usize, cx: &mut Context<Self>) {
        if self.state().repo != repo || self.state().worktree != worktree {
            self.select_worktree(repo, worktree, cx);
        }
        self.set_mode(Mode::Changes, cx);
    }

    /// Opens a known file in the Files or Changes view and brings its row into view.
    fn open_path_in_mode(&mut self, path: PathBuf, files: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.set_mode(if files { Mode::Files } else { Mode::Changes }, cx);
        let active = self.active;
        let search_index = if files { SearchPanel::Files.index() } else { SearchPanel::Changes.index() };
        if files {
            self.workspace_list[active].state.files_panel.query.clear();
        } else {
            self.workspace_list[active].state.changes_panel.query.clear();
        }
        if let Some(input) = self.workspace_list[active].search_input_list[search_index].clone()
            && !input.read(cx).text().is_empty()
        {
            input.update(cx, |input, cx| input.set_text("", cx));
        }
        let view = &self.workspace_list[active];
        let root = view.selected_worktree.as_deref().map(grove_platform::native_path);
        let target = grove_platform::native_path(&path);
        let relative = root.as_deref().and_then(|root| target.strip_prefix(root).ok()).map(Path::to_path_buf).unwrap_or_else(|| target.clone());
        let index = if files {
            view.worktree_data.as_ref().and_then(|data| {
                data.file_list
                    .iter()
                    .position(|file| same_git_path(file, &relative, &path))
                    .or_else(|| data.file_list.iter().position(|file| under_git_directory(file, &relative)))
            })
        } else {
            view.history_data.as_ref().and_then(|data| {
                data.file_list
                    .iter()
                    .position(|file| same_git_path(&file.path, &relative, &path))
                    .or_else(|| data.file_list.iter().position(|file| under_git_directory(&file.path, &relative)))
            })
        };
        let Some(index) = index else { return };
        self.select_file(index, cx);
        let view = &self.workspace_list[active];
        let (file_tree, panel) = if files {
            (&view.files_tree, &view.state.files_panel)
        } else {
            (&view.changes_tree, &view.state.changes_panel)
        };
        if let Some(row) = file_tree.row_position(panel, index) {
            let commit_message_offset = usize::from(!files && matches!(view.state.history, HistorySelection::Commit(_)) && view.state.changes_panel.matches_query("COMMIT_MSG"));
            view.file_scroll.scroll_to_item(row + commit_message_offset, ScrollStrategy::Nearest);
        }
        window.focus(&self.focus, cx);
    }

    fn open_worktree_files(&mut self, repo: usize, worktree: usize, cx: &mut Context<Self>) {
        if self.state().repo != repo || self.state().worktree != worktree {
            self.select_worktree(repo, worktree, cx);
        }
        self.set_mode(Mode::Files, cx);
    }
    fn request_file_history(&mut self, index: usize, cx: &mut Context<Self>) {
        let view = &self.workspace_list[index];
        let Some(file) = view.file_history_path.clone() else {
            return;
        };
        let Some(path) = view.selected_worktree.clone() else {
            return;
        };
        let root = view.root.clone();
        self.request(index, ReadRequest::FileHistory { root, path, file }, cx);
    }

    fn open_file_history(&mut self, file: PathBuf, cx: &mut Context<Self>) {
        let index = self.active;
        let view = &mut self.workspace_list[index];
        let same_scope = view.file_history_path.as_ref() == Some(&file);
        if !same_scope {
            if matches!(view.state.history, HistorySelection::FileCommit(_)) {
                view.state.select_history(HistorySelection::Unstaged);
                view.selected_commit = None;
                view.selected_file = None;
                view.history_data = None;
                view.changes_tree = file::FileTree::default();
                view.file_key = None;
            }
            view.file_history_path = Some(file);
            view.file_history = None;
            view.file_history_stale = false;
        }
        view.file_history_error = None;
        view.state.dock_visible = true;
        view.state.dock_mode = DockMode::History;
        view.terminal_focus = false;
        view.state.commit_query.clear();
        let query_input = view.search_input_list[SearchPanel::Commits.index()].clone();
        if let Some(input) = query_input
            && !input.read(cx).text().is_empty()
        {
            input.update(cx, |input, cx| input.set_text("", cx));
        }
        self.request_file_history(index, cx);
    }

    fn close_file_history(&mut self, cx: &mut Context<Self>) {
        let index = self.active;
        let selected_file_commit = matches!(self.workspace_list[index].state.history, HistorySelection::FileCommit(_));
        {
            let view = &mut self.workspace_list[index];
            view.file_history_path = None;
            view.file_history = None;
            view.file_history_error = None;
            view.file_history_stale = false;
            if view.pending_file_history {
                view.pending_file_history = false;
                view.loading = false;
                view.generation += 1;
                view.task = None;
            }
        }
        if selected_file_commit {
            self.select_history(HistorySelection::Unstaged, cx);
        } else {
            cx.notify();
        }
    }

    fn select_file_history_commit(&mut self, entry_index: usize, cx: &mut Context<Self>) {
        let index = self.active;
        let Some(entry) = self.workspace_list[index].file_history.as_ref().and_then(|history| history.entry_list.get(entry_index)).cloned() else {
            return;
        };
        let view = &mut self.workspace_list[index];
        view.state.history = HistorySelection::FileCommit(entry_index);
        view.state.mode = Mode::Changes;
        view.state.file = FileSelection::File(0);
        view.selected_commit = None;
        view.selected_file = Some(entry.path);
        view.history_data = None;
        view.changes_tree = file::FileTree::default();
        view.file_key = None;
        self.load_history(index, cx);
        cx.notify();
    }

    fn select_history(&mut self, selection: HistorySelection, cx: &mut Context<Self>) {
        let view = &mut self.workspace_list[self.active];
        view.file_history_path = None;
        view.file_history = None;
        view.file_history_error = None;
        view.file_history_stale = false;
        view.state.select_history(selection);
        view.selected_commit = if let HistorySelection::Commit(index) = selection {
            view.worktree_data.as_ref().and_then(|data| data.commit_list.get(index)).map(|commit| commit.oid.clone())
        } else {
            None
        };
        view.selected_file = None;
        view.history_data = None;
        view.changes_tree = file::FileTree::default();
        view.file_key = None;
        self.load_history(self.active, cx);
        cx.notify();
    }
    fn select_file(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.find.visible {
            self.close_find(cx);
        }
        let view = &mut self.workspace_list[self.active];
        if view.state.mode == Mode::Files {
            view.state.fs_file = index;
            view.selected_fs_file = view.worktree_data.as_ref().and_then(|data| data.file_list.get(index)).cloned();
            if let Some(path) = &view.selected_fs_file {
                view.files_tree.reveal_file(path, &mut view.state.files_panel);
                view.changes_tree.reveal_file(path, &mut view.state.changes_panel);
            }
        } else {
            view.state.file = FileSelection::File(index);
            view.selected_file = view.history_data.as_ref().and_then(|data| data.file_list.get(index)).map(|file| file.path.clone());
            if let Some(path) = &view.selected_file {
                view.changes_tree.reveal_file(path, &mut view.state.changes_panel);
                view.files_tree.reveal_file(path, &mut view.state.files_panel);
            }
        }
        self.load_file(self.active, cx);
        cx.notify();
    }
    /// Chooses the editor whose caret the status bar reports without re-rendering the workspace on caret moves.
    fn active_cursor_editor(&self) -> Option<Entity<CodeEditor>> {
        let view = self.view();
        match view.state.mode {
            Mode::Files => view.file_key.as_ref().and_then(|key| view.file_map.get(key)).and_then(|file| file.editor.clone()),
            Mode::Changes => match view.state.file {
                FileSelection::Message => view.message_editor.clone(),
                FileSelection::File(_) => None,
            },
        }
    }

    fn sync_cursor_meter(&mut self, cx: &mut Context<Self>) {
        let editor = self.active_cursor_editor();
        self.cursor_meter.update(cx, |meter, cx| meter.set_editor(editor, cx));
    }

    fn hydrate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for (panel, label) in [
            (SearchPanel::Repositories, "Search Repositories"),
            (SearchPanel::Changes, "Search Changes"),
            (SearchPanel::Files, "Search Files"),
            (SearchPanel::Sessions, "Search Sessions"),
            (SearchPanel::Commits, "Search Commits"),
        ] {
            if self.view().search_input_list[panel.index()].is_some() {
                continue;
            }
            let workspace_id = self.view().id;
            let input = cx.new(|cx| TextInput::new(window, cx).placeholder(label).label(label));
            let subscription = cx.subscribe(&input, move |this, input, event, cx| {
                if *event != InputEvent::Changed {
                    return;
                }
                let Some(index) = workspace_index(&this.workspace_list, workspace_id) else {
                    return;
                };
                let query = input.read(cx).text().trim().to_string();
                let is_files_or_changes = matches!(panel, SearchPanel::Changes | SearchPanel::Files);
                let query_empty = query.is_empty();
                let state = &mut this.workspace_list[index].state;
                let panel = match panel {
                    SearchPanel::Repositories => &mut state.repository_panel,
                    SearchPanel::Changes => &mut state.changes_panel,
                    SearchPanel::Files => &mut state.files_panel,
                    SearchPanel::Sessions => &mut state.sessions_panel,
                    SearchPanel::Commits => {
                        state.commit_query = query;
                        cx.notify();
                        return;
                    }
                };
                panel.query = query;
                if query_empty && is_files_or_changes {
                    this.reveal_initial_tree(index, cx);
                }
                cx.notify();
            });
            let view = &mut self.workspace_list[self.active];
            view.search_input_list[panel.index()] = Some(input);
            view.search_subscription_list.push(subscription);
        }
        self.hydrate_terminals(window, cx);
        let view = &mut self.workspace_list[self.active];
        if view.message_editor.is_none()
            && let Some(history) = &view.history_data
        {
            let typography = &self.settings.editor;
            // Preserve literal Markdown source and line numbers while coloring its syntax.
            view.message_editor = Some(cx.new(|cx| {
                CodeEditor::new(history.message.clone(), window, cx)
                    .language("markdown")
                    .line_numbers(LineNumbers::Absolute)
                    .highlighter(markdown::highlighter(&history.message))
                    .font_family(typography.font_family.clone())
                    .font_size(typography.font_size)
                    .font_weight(FontWeight(typography.font_weight as f32))
                    .line_height(typography.leading())
                    .gutter_strip(true)
                    .adaptive_gutter(true)
                    .read_only()
                    .read_only_notice(false)
                    .show_caret(false)
            }));
        }
        let file_blame = view.state.file_blame;
        let Some(file) = view.file_key.as_ref().and_then(|key| view.file_map.get_mut(key)) else {
            return;
        };
        if file.hydrated {
            return;
        }
        file.hydrated = true;
        let is_markdown = markdown::is_markdown(&file.data.path);
        if let FileContent::Text(source) = &file.data.content {
            let language = if is_markdown {
                "markdown"
            } else {
                match file.data.path.extension().and_then(|extension| extension.to_str()) {
                    Some("rs") => "rust",
                    Some("json") => "json",
                    Some("js" | "ts" | "tsx") => "typescript",
                    Some("py") => "python",
                    Some("java") => "java",
                    _ => "text",
                }
            };
            let syntax = ely_core::forms::syntax_of(&file.data.path.to_string_lossy());
            file.editor = Some(cx.new(|cx| {
                let editor = CodeEditor::new(source.to_string(), window, cx)
                    .language(language)
                    .font_family(self.settings.editor.font_family.clone())
                    .font_size(self.settings.editor.font_size)
                    .font_weight(FontWeight(self.settings.editor.font_weight as f32))
                    .line_height(self.settings.editor.leading())
                    .gutter_strip(true)
                    .adaptive_gutter(true)
                    .read_only()
                    .read_only_notice(false)
                    .show_caret(false);
                if is_markdown {
                    editor.highlighter(markdown::highlighter(source))
                } else if let Some(syntax) = syntax {
                    editor.highlighter(move |text, cx| ely_core::forms::code_highlights_with(text, syntax, cx))
                } else {
                    editor.highlighter(|_, _| Vec::new())
                }
            }));
            let column = blame_view("grove-blame", source, &file.data.blame, cx);
            file.blame_column = column;
            if let Some(editor) = &file.editor {
                // Preview attribution is the reusable upstream blame view in its own gutter column.
                if file_blame && let Some(column) = file.blame_column.clone() {
                    editor.update(cx, |editor, cx| editor.set_gutter_column(Some(Box::new(column)), cx));
                }
            }
        }
        if let Some(patch) = &file.data.patch {
            match crate::patch_view::parse(patch) {
                Ok(stretches) if stretches.is_empty() => {
                    let unchanged_metadata = patch.contains("similarity index 100%\n") || patch.contains("\nold mode ");
                    let binary = patch.contains("\nBinary files ") || patch.contains("\nGIT binary patch\n");
                    if unchanged_metadata
                        && !binary
                        && let FileContent::Text(source) = &file.data.content
                    {
                        file.diff = Some(crate::patch_view::unchanged(source));
                    }
                }
                Ok(stretches) => file.diff = Some(stretches),
                Err(error) => file.error = Some(format!("Unable to display this patch: {error}")),
            }
        }
        if is_markdown || file.data.diff_blame.is_some() {
            let side_texts = file.diff.as_ref().map(|stretches| crate::patch_view::side_texts(stretches));
            if is_markdown && let Some((old_text, new_text)) = &side_texts {
                file.diff_highlighter = Some(markdown::diff_highlighter(old_text, new_text));
            }
            if let Some((old_text, new_text)) = &side_texts
                && let Some(blame) = file.data.diff_blame.as_ref()
            {
                let old = blame_view("grove-diff-blame-old", old_text, &blame.old, cx);
                let new = blame_view("grove-diff-blame-new", new_text, &blame.new, cx);
                file.diff_blame_old = old;
                file.diff_blame_new = new;
            }
        }
    }
    fn chrome(&self, title: &'static str) -> Div {
        h_flex()
            .h(px(CHROME))
            .flex_shrink_0()
            .min_w_0()
            .overflow_hidden()
            .pl(px(SPACE_2))
            .items_center()
            .bg(rgb(SURFACE))
            .border_b_1()
            .border_color(rgb(BORDER))
            .refine_style(&self.settings.ui.style())
            .text_color(rgb(SECONDARY))
            .child(div().flex_shrink_0().whitespace_nowrap().child(title))
    }
    fn icon_button(&self, id: impl Into<ElementId>, icon: IconName, label: impl Into<SharedString>) -> Button {
        Button::new(id)
            .child(icon_view(icon, ICON_SM, SECONDARY))
            .accessibility_label(label)
            .ghost()
            .xsmall()
            .w(px(SPACE_6))
            .h(px(CHROME))
            .p_0()
            .rounded_none()
            .flex_shrink_0()
            .refine_style(&self.settings.ui.style())
    }

    fn text_button(&self, id: impl Into<ElementId>, label: impl Into<SharedString>, accessibility_label: impl Into<SharedString>) -> Button {
        Button::new(id)
            .label(label)
            .accessibility_label(accessibility_label)
            .ghost()
            .xsmall()
            .h(px(CHROME))
            .px(px(SPACE_1_5))
            .rounded_none()
            .flex_shrink_0()
            .refine_style(&self.settings.ui.style())
    }

    fn refresh_button(&self, id: &'static str, label: impl Into<SharedString>, target: RefreshTarget, cx: &mut Context<Self>) -> Button {
        self.icon_button(id, IconName::RefreshCw, label)
            .on_click(cx.listener(move |this, _, window, cx| this.refresh_panel(target, window, cx)))
    }

    fn search_bar(&self, panel: SearchPanel, cx: &mut Context<Self>) -> AnyElement {
        let input = self.view().search_input_list[panel.index()].as_ref().expect("search inputs hydrate before rendering").clone();
        let focus = input.read(cx).focus_handle(cx);
        h_flex()
            .h(px(CHROME))
            .flex_shrink_0()
            .min_w_0()
            .overflow_hidden()
            .border_b_1()
            .border_color(rgb(BORDER))
            .refine_style(&self.settings.secondary_ui_style())
            .child(
                div()
                    .size(px(CHROME))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon_view(IconName::Search, ICON_SM, MUTED)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .refine_style(&if input.read(cx).is_empty() {
                        self.settings.secondary_ui_style()
                    } else {
                        self.settings.editor.style()
                    })
                    .child(input.clone()),
            )
            .child(self.icon_button(("clear-search", panel.index()), IconName::X, "Clear search").on_click(move |_, window, cx| {
                input.update(cx, |input, cx| input.set_text("", cx));
                window.focus(&focus, cx);
            }))
            .into_any_element()
    }
    fn notice(&self, message: impl Into<SharedString>) -> AnyElement {
        div()
            .p(px(SPACE_4))
            .refine_style(&self.settings.secondary_ui_style())
            .text_color(rgb(MUTED))
            .child(message.into())
            .into_any_element()
    }
    fn splitter(&self, axis: DragAxis, position: f32, cx: &mut Context<Self>) -> AnyElement {
        let column = matches!(axis, DragAxis::Column);
        let dragging = self.drag_axis == Some(axis);
        div()
            .id(if column { "column-divider" } else { "row-divider" })
            .role(Role::Splitter)
            .absolute()
            .when(column, |this| this.left(px(position - SPLITTER_GUTTER)).top_0().w(px(SPLITTER_HIT)).h_full().cursor_col_resize())
            .when(!column, |this| this.top(px(position - SPLITTER_GUTTER)).left_0().h(px(SPLITTER_HIT)).w_full().cursor_row_resize())
            .child(
                div()
                    .absolute()
                    .bg(rgb(BORDER))
                    .when(column, |this| this.left(px(SPLITTER_GUTTER)).top_0().w(px(HAIRLINE)).h_full())
                    .when(!column, |this| this.top(px(SPLITTER_GUTTER)).left_0().h(px(HAIRLINE)).w_full()),
            )
            .hover(|this| this.bg(rgba(SPLITTER_GLOW)))
            .when(dragging, |this| this.bg(rgba(SPLITTER_GLOW)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    if event.click_count == 2 {
                        if column {
                            this.state_mut().col_ratio = 0.2;
                        } else {
                            this.state_mut().row_ratio = 0.5;
                        }
                        this.drag_axis = None;
                    } else {
                        this.drag_axis = Some(axis);
                    }
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .into_any_element()
    }
}
/// Solid indent guides: one per ancestor level at that level's icon centre.
///
/// Every guide spans the full row; `stub_x` draws an expanded directory's own line from its icon
/// centre down to the first child row. Guides are children of the row so they paint above its
/// background and below its icons.
fn tree_guide(guide_list: Vec<f32>, stub_x: Option<f32>, content_left: f32, row_height: f32) -> AnyElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let height = bounds.size.height;
            let gap = px(row_height) - height;
            let pad = if gap > px(0.) { gap / 2. } else { px(0.) };
            let top = bounds.origin.y - pad;
            let middle = bounds.origin.y + height / 2.;
            let bottom = bounds.origin.y + height + pad;
            let mut path = PathBuilder::stroke(px(HAIRLINE));
            for x in &guide_list {
                path.move_to(point(bounds.origin.x + px(*x), top));
                path.line_to(point(bounds.origin.x + px(*x), bottom));
            }
            if let Some(x) = stub_x {
                path.move_to(point(bounds.origin.x + px(x), middle));
                path.line_to(point(bounds.origin.x + px(x), bottom));
            }
            if let Ok(path) = path.build() {
                window.paint_path(path, rgb(TREE_GUIDE));
            }
        },
    )
    .absolute()
    .top_0()
    .bottom_0()
    .left(px(-content_left))
    .right_0()
    .into_any_element()
}

/// One path menu entry that hands `text` to the clipboard.
pub(super) fn copy_path_item(label: &'static str, text: String) -> MenuItem {
    MenuItem::new(label).on_click(move |_, cx: &mut App| {
        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
    })
}

/// Navigation copy entries: the file name when known, then repository, workspace and absolute paths.
pub(super) fn navigation_copy_items(repository_root: &Path, workspace_root: &Path, absolute: &Path, file_name: Option<String>) -> Vec<MenuItem> {
    let mut item_list = Vec::with_capacity(4);
    if let Some(file_name) = file_name {
        item_list.push(copy_path_item("Copy File Name", file_name));
    }
    if let Some(repository_relative) = crate::paths::repository_relative(repository_root, absolute) {
        item_list.push(copy_path_item("Copy Repository Path", repository_relative));
    }
    if let Some(workspace_relative) = crate::paths::workspace_relative(workspace_root, absolute) {
        item_list.push(copy_path_item("Copy Workspace Path", workspace_relative));
    }
    item_list.push(copy_path_item("Copy Absolute Path", grove_platform::native_path(absolute).display().to_string()));
    item_list
}

/// The git group shared by navigation rows: the current branch name when one is known.
pub(super) fn navigation_branch_group(branch: Option<String>) -> Vec<MenuItem> {
    branch.into_iter().map(|branch| copy_path_item("Copy Branch Name", branch)).collect()
}

/// The interaction group: reveal a path in the system file manager or an installed editor.
pub(super) fn navigation_reveal_group(path: &Path) -> Vec<MenuItem> {
    let mut item_list = vec![MenuItem::new(grove_platform::REVEAL_LABEL).on_click({
        let path = path.to_path_buf();
        move |_, _| reveal_path(&path)
    })];
    for editor in EXTERNAL_EDITOR_LIST {
        let available = external_editor_available(editor);
        item_list.push(MenuItem::new(editor.label()).disabled(!available).on_click({
            let path = path.to_path_buf();
            move |_, _| reveal_in_editor(editor, &path)
        }));
    }
    item_list
}

/// Joins non-empty navigation menu groups with the standard hairline separator.
pub(super) fn grouped_menu(groups: impl IntoIterator<Item = Vec<MenuItem>>) -> Menu {
    let mut menu = Menu::new();
    let mut separated = false;
    for group in groups {
        if group.is_empty() {
            continue;
        }
        if separated {
            menu = menu.separator();
        }
        for item in group {
            menu = menu.item(item);
        }
        separated = true;
    }
    menu
}

/// Upstream BlameView mounted as a gutter column, showing author and absolute date.
fn blame_view(id: impl Into<gpui_kit::ElementId>, source: &str, blame: &[BlameLine], cx: &App) -> Option<BlameView> {
    let line_count = source.lines().count();
    let mut owners = vec![None; line_count];
    let mut blames = Vec::new();
    for line in blame {
        if line.uncommitted {
            continue;
        }
        let Some(slot) = owners.get_mut(line.line.saturating_sub(1)) else { continue };
        let entry = Blame {
            commit: line.oid.clone().into(),
            author: line.author.clone().into(),
            when: String::new().into(),
            subject: line.summary.clone().into(),
            age: 0.0,
            avatar: None,
            timestamp: Timestamp::from_second(line.time).ok(),
            offset_minutes: line.timezone,
        };
        blames.push(entry);
        *slot = Some(blames.len() - 1);
    }
    if blames.is_empty() {
        return None;
    }
    let layout = BlameLayout::new()
        .columns([BlameColumn::Author, BlameColumn::Date])
        .time(BlameTime::Absolute)
        .author(BlameAuthor::Name)
        .alignment(BlameAlignment::Columns);
    Some(BlameView::sparse(id, source.to_string(), owners, blames).layout(layout).font_family(cx.theme().mono_family.clone()))
}

/// Reveals a path in the system file manager.
fn reveal_path(path: &Path) {
    grove_platform::reveal_path(path);
}

#[derive(Clone, Copy)]
enum ExternalEditor {
    Idea,
    VSCode,
    Zed,
}

const EXTERNAL_EDITOR_LIST: [ExternalEditor; 3] = [ExternalEditor::Idea, ExternalEditor::VSCode, ExternalEditor::Zed];

impl ExternalEditor {
    fn index(self) -> usize {
        match self {
            Self::Idea => 0,
            Self::VSCode => 1,
            Self::Zed => 2,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Idea => "Reveal in IDEA",
            Self::VSCode => "Reveal in VSCode",
            Self::Zed => "Reveal in Zed",
        }
    }

    fn probe_url(self) -> &'static str {
        match self {
            Self::Idea => "idea://open?file=/",
            Self::VSCode => "vscode://file/",
            Self::Zed => "zed://file/",
        }
    }

    fn url(self, path: &Path) -> String {
        let mut encoded = percent_encode_url_path(path);
        if path.is_dir() && !encoded.ends_with('/') {
            encoded.push('/');
        }
        match self {
            Self::Idea => format!("idea://open?file={encoded}"),
            Self::VSCode => format!("vscode://file{encoded}"),
            Self::Zed => format!("zed://file{encoded}"),
        }
    }
}

fn external_editor_available(editor: ExternalEditor) -> bool {
    static AVAILABLE: std::sync::OnceLock<[bool; 3]> = std::sync::OnceLock::new();
    let available = AVAILABLE.get_or_init(|| EXTERNAL_EDITOR_LIST.map(|editor| grove_platform::url_has_application(editor.probe_url())));
    available[editor.index()]
}

fn external_editor_path(path: &Path) -> String {
    let native = grove_platform::native_path(path);
    let slash = native.to_string_lossy().replace('\\', "/");
    let path_text = if let Some(rest) = slash.strip_prefix("//?/UNC/") {
        format!("//{rest}")
    } else if let Some(rest) = slash.strip_prefix("//?/") {
        rest.to_owned()
    } else {
        slash
    };
    if path_text.starts_with('/') { path_text } else { format!("/{path_text}") }
}

fn percent_encode_url_path(path: &Path) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let normalized = external_editor_path(path);
    let bytes = normalized.as_bytes();
    let mut encoded = String::with_capacity(normalized.len());
    for (index, &byte) in bytes.iter().enumerate() {
        let drive_colon = byte == b':' && index == 2 && bytes.first() == Some(&b'/') && bytes.get(1).is_some_and(|prefix| prefix.is_ascii_alphabetic());
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~' | b'/') || drive_colon {
            encoded.push(byte as char);
        } else {
            encoded.push('%');
            encoded.push(HEX[(byte >> 4) as usize] as char);
            encoded.push(HEX[(byte & 0x0f) as usize] as char);
        }
    }
    encoded
}

/// Opens a path through the editor's registered URL protocol without invoking an editor CLI.
fn reveal_in_editor(editor: ExternalEditor, path: &Path) {
    let _ = grove_platform::open_url(&editor.url(path));
}

impl Render for Grove {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.hydrate(window, cx);
        self.sync_cursor_meter(cx);
        let body = {
            let viewport = window.viewport_size();
            let width = (f32::from(viewport.width) - CHROME).max(600.);
            let height = (f32::from(viewport.height) - CHROME - CHROME).max(300.);
            let col = (width * self.state().col_ratio).clamp(200., width - 360.);
            let dock_visible = self.state().dock_visible;
            let row = if dock_visible { (height * self.state().row_ratio).clamp(90., height - 90.) } else { height };
            let bounds = self.body_bounds.clone();
            let lower = dock_visible.then(|| match self.state().dock_mode {
                DockMode::History => (self.repositories(window, cx).into_any_element(), self.commits(window, cx).into_any_element()),
                DockMode::Terminal => (self.sessions(cx), self.terminal_detail(cx)),
            });
            let (lower_left, lower_right) = lower.unzip();
            let main = h_flex()
                .relative()
                .flex_1()
                .min_w_0()
                .h_full()
                .overflow_hidden()
                .on_prepaint(move |value, _, _| bounds.set(value))
                .child(
                    v_flex()
                        .w(px(col))
                        .h_full()
                        .flex_shrink_0()
                        .min_w_0()
                        .overflow_hidden()
                        .child(
                            div()
                                .id("upper-navigation")
                                .role(Role::Group)
                                .aria_label("Editor navigation")
                                .h(px(row))
                                .flex_shrink_0()
                                .overflow_hidden()
                                .child(self.files(cx)),
                        )
                        .children(lower_left.map(|panel| {
                            div()
                                .id("lower-navigation")
                                .role(Role::Group)
                                .aria_label("Bottom panel navigation")
                                .flex_1()
                                .min_h_0()
                                .overflow_hidden()
                                .child(panel)
                        })),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .overflow_hidden()
                        .child(
                            div()
                                .id("upper-detail")
                                .role(Role::Group)
                                .aria_label("Editor content")
                                .h(px(row))
                                .flex_shrink_0()
                                .overflow_hidden()
                                .child(self.detail(window, cx)),
                        )
                        .children(lower_right.map(|panel| {
                            div()
                                .id("lower-detail")
                                .role(Role::Group)
                                .aria_label("Bottom panel content")
                                .flex_1()
                                .min_h_0()
                                .overflow_hidden()
                                .child(panel)
                        })),
                )
                .child(self.splitter(DragAxis::Column, col, cx))
                .children(dock_visible.then(|| self.splitter(DragAxis::Row, row, cx)));
            h_flex().flex_1().min_h_0().overflow_hidden().child(self.rail(row, cx)).child(main).into_any_element()
        };
        div()
            .relative()
            .size_full()
            .key_context("Grove")
            // 全局禁用连字: 代码和终端按字符读取, 字形合体会让相邻字符难以分辨.
            .font_features(FontFeatures::disable_ligatures())
            .on_action(cx.listener(|this, _: &ChangesMode, window, cx| {
                if !this.settings_open {
                    window.focus(&this.focus, cx);
                    this.set_mode(Mode::Changes, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &FilesMode, window, cx| {
                if !this.settings_open {
                    window.focus(&this.focus, cx);
                    this.set_mode(Mode::Files, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &TerminalMode, window, cx| {
                if !this.settings_open {
                    window.focus(&this.focus, cx);
                    this.toggle_dock(DockMode::Terminal, cx);
                    if this.state().terminal_visible() {
                        this.ensure_terminal(window, cx);
                    }
                }
            }))
            .on_action(cx.listener(|this, _: &HistoryMode, window, cx| {
                if !this.settings_open {
                    window.focus(&this.focus, cx);
                    this.toggle_dock(DockMode::History, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleDock, window, cx| {
                if !this.settings_open {
                    window.focus(&this.focus, cx);
                    this.toggle_dock_visibility(cx);
                    if this.state().terminal_visible() {
                        this.ensure_terminal(window, cx);
                    }
                }
            }))
            .on_action(cx.listener(|this, _: &NewTerminal, window, cx| {
                if !this.settings_open {
                    this.new_terminal(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &FindInFile, window, cx| {
                if !this.settings_open {
                    this.open_find(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &OpenSettings, window, cx| {
                if !this.settings_open {
                    this.open_settings(window, cx);
                }
            }))
            .on_action(cx.listener(|_, _: &MinimizeWindow, window, _| window.minimize_window()))
            .on_action(cx.listener(|_, _: &ZoomWindow, window, _| window.zoom_window()))
            .on_action(cx.listener(|_, _: &AboutGrove, window, cx| {
                let detail = format!("Version {}", env!("CARGO_PKG_VERSION"));
                let prompt = window.prompt(PromptLevel::Info, "Grove", Some(&detail), &[PromptButton::ok("OK")], cx);
                cx.spawn_in(window, async move |_, _| {
                    let _ = prompt.await;
                })
                .detach();
            }))
            .child(
                FocusScope::new(&self.focus).root().size_full().child(
                    v_flex()
                        .id("grove")
                        .role(Role::Application)
                        .aria_label("Grove browser and terminal")
                        .size_full()
                        .bg(rgb(BG))
                        .text_color(rgb(FG))
                        .refine_style(&self.settings.secondary_ui_style())
                        .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                            if let Some(workspace_id) = this.tab_drag {
                                let x = f32::from(event.position.x);
                                this.drag_workspace_tab(workspace_id, x, cx);
                                cx.stop_propagation();
                                return;
                            }
                            let Some(axis) = this.drag_axis else {
                                return;
                            };
                            let bounds = this.body_bounds.get();
                            match axis {
                                DragAxis::Column => {
                                    let width = f32::from(bounds.size.width);
                                    this.state_mut().col_ratio = f32::from(event.position.x - bounds.origin.x).clamp(200., width - 360.) / width;
                                }
                                DragAxis::Row => {
                                    let height = f32::from(bounds.size.height);
                                    this.state_mut().row_ratio = f32::from(event.position.y - bounds.origin.y).clamp(90., height - 90.) / height;
                                }
                            }
                            cx.stop_propagation();
                            cx.notify();
                        }))
                        .on_mouse_up(
                            MouseButton::Left,
                            cx.listener(|this, _, _, _| {
                                this.drag_axis = None;
                                this.tab_drag = None;
                            }),
                        )
                        .on_mouse_up_out(
                            MouseButton::Left,
                            cx.listener(|this, _, _, _| {
                                this.drag_axis = None;
                                this.tab_drag = None;
                            }),
                        )
                        .child(self.title_bar(cx))
                        .child(body)
                        .child(self.status_bar(cx)),
                ),
            )
            .children(self.settings_open.then(|| self.settings_dialog(cx)))
    }
}

#[cfg(test)]
mod tests {
    use super::WorkspaceView;
    use super::affected_worktree_paths;
    use super::cursor_position_label;
    use super::deepest_worktree_path;
    use super::read_event_index;
    use crate::workspace_state::HistorySelection;
    use grove_core::data::{ReadEvent, RepositorySnapshot, Revision, WorkspaceSnapshot, WorktreeSnapshot};
    use std::path::{Path, PathBuf};

    #[test]
    fn formats_cursor_position_with_colon_separator() {
        assert_eq!(cursor_position_label(4, 14), "4:14");
        assert_eq!(cursor_position_label(1, 1), "1:1");
    }

    #[test]
    fn read_events_follow_identity_after_preceding_tab_closes() {
        let mut next_id = 0;
        let settings = crate::settings::Settings::default();
        let mut workspace_list = vec![
            WorkspaceView::new(PathBuf::from("first"), &mut next_id, &settings),
            WorkspaceView::new(PathBuf::from("second"), &mut next_id, &settings),
        ];
        let mut event = ReadEvent { workspace: workspace_list[1].id, generation: 0, result: Err("read failed".into()) };
        assert_eq!(read_event_index(&workspace_list, &event), Some(1));
        workspace_list.remove(0);
        assert_eq!(read_event_index(&workspace_list, &event), Some(0));
        workspace_list[0].generation = 1;
        assert_eq!(read_event_index(&workspace_list, &event), None);
        event.generation = 1;
        assert_eq!(read_event_index(&workspace_list, &event), Some(0));
    }

    #[test]
    fn deepest_worktree_owns_nested_paths_and_rejects_unknown_roots() {
        let snapshot = WorkspaceSnapshot {
            root: "/ws".into(),
            ignored_path_list: vec![],
            repository_list: vec![
                RepositorySnapshot {
                    common_dir: "/ws/.git".into(),
                    path: "/ws".into(),
                    name: "root".into(),
                    workspace_root: true,
                    worktree_list: vec![worktree("/ws"), worktree("/ws/.worktrees/root-feature")],
                },
                RepositorySnapshot {
                    common_dir: "/ws/.agents/repo/.git".into(),
                    path: "/ws/.agents/repo".into(),
                    name: "repo".into(),
                    workspace_root: false,
                    worktree_list: vec![worktree("/ws/.agents/repo"), worktree("/ws/.agents/repo--feature"), worktree("/ws/.agents/repo--other")],
                },
            ],
            warning_list: vec![],
        };
        assert_eq!(deepest_worktree_path(&snapshot, Path::new("/ws/src/main.rs")), Some(PathBuf::from("/ws")));
        assert_eq!(
            deepest_worktree_path(&snapshot, Path::new("/ws/.worktrees/root-feature/src/main.rs")),
            Some(PathBuf::from("/ws/.worktrees/root-feature"))
        );
        assert_eq!(
            deepest_worktree_path(&snapshot, Path::new("/ws/.agents/repo--feature/src/main.rs")),
            Some(PathBuf::from("/ws/.agents/repo--feature"))
        );
        assert_eq!(deepest_worktree_path(&snapshot, Path::new("/other/file")), None);
        assert_eq!(deepest_worktree_path(&snapshot, Path::new("/ws/.agents/repo-other/src/main.rs")), Some(PathBuf::from("/ws")));
    }

    #[test]
    fn affected_worktrees_map_git_paths_to_their_checkouts() {
        let snapshot = WorkspaceSnapshot {
            root: "/ws".into(),
            ignored_path_list: vec![],
            repository_list: vec![RepositorySnapshot {
                common_dir: "/ws/.git".into(),
                path: "/ws".into(),
                name: "root".into(),
                workspace_root: true,
                worktree_list: vec![worktree("/ws"), worktree("/ws/.worktrees/feature")],
            }],
            warning_list: vec![],
        };
        assert_eq!(affected_worktree_paths(&snapshot, &[PathBuf::from("/ws/.git/index")]), Some(vec![PathBuf::from("/ws")]));
        assert_eq!(
            affected_worktree_paths(&snapshot, &[PathBuf::from("/ws/.git/worktrees/feature/index")]),
            Some(vec![PathBuf::from("/ws"), PathBuf::from("/ws/.worktrees/feature")])
        );
        assert_eq!(
            affected_worktree_paths(&snapshot, &[PathBuf::from("/ws/.git/HEAD"), PathBuf::from("/ws/.git/index")]),
            Some(vec![PathBuf::from("/ws")])
        );
        assert_eq!(affected_worktree_paths(&snapshot, &[]), Some(vec![]));
        assert_eq!(affected_worktree_paths(&snapshot, &[PathBuf::from("/other/.git/index")]), None);
    }

    fn worktree(path: &str) -> WorktreeSnapshot {
        WorktreeSnapshot {
            path: path.into(),
            primary: false,
            branch: None,
            head: None,
            locked: false,
            ahead: None,
            behind: None,
            upstream: None,
            dirty: false,
        }
    }

    #[test]
    fn file_commit_selection_maps_its_entry_oid_to_a_commit_revision() {
        let mut next_id = 0;
        let settings = crate::settings::Settings::default();
        let mut view = WorkspaceView::new(PathBuf::from("workspace"), &mut next_id, &settings);
        view.file_history = Some(grove_core::data::FileHistoryData {
            path: PathBuf::from("src/lib.rs"),
            entry_list: vec![grove_core::data::FileHistoryEntry {
                oid: "abc123".into(),
                author: "Author".into(),
                date: "2026-12-27 00:00:00".into(),
                subject: "subject".into(),
                path: PathBuf::from("src/lib.rs"),
                old_path: None,
                status: 'M',
            }],
        });
        view.state.history = HistorySelection::FileCommit(0);
        assert_eq!(view.revision(), Some(Revision::Commit("abc123".into())));
        view.state.history = HistorySelection::FileCommit(1);
        assert_eq!(view.revision(), None);
    }

    #[test]
    fn reopening_same_root_never_accepts_closed_tabs_events() {
        let root = PathBuf::from("workspace");
        let mut next_id = 0;
        let settings = crate::settings::Settings::default();
        let mut workspace_list = vec![WorkspaceView::new(root.clone(), &mut next_id, &settings)];
        let event = ReadEvent { workspace: workspace_list[0].id, generation: 0, result: Err("late read failed".into()) };
        workspace_list.remove(0);
        assert_eq!(read_event_index(&workspace_list, &event), None);
        workspace_list.push(WorkspaceView::new(root, &mut next_id, &settings));
        assert_ne!(workspace_list[0].id, event.workspace);
        assert_eq!(read_event_index(&workspace_list, &event), None);
        let reopened_event = ReadEvent { workspace: workspace_list[0].id, generation: 0, result: Err("current read failed".into()) };
        assert_eq!(read_event_index(&workspace_list, &reopened_event), Some(0));
    }
}
