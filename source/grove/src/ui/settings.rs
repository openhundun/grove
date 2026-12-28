//! Per-area typography and independent navigation panel spacing controls.
//! Changes update a local snapshot immediately and emit `SettingsChange`; the
//! owner applies and persists them. The page uses Ely's `SettingsSection`,
//! `SettingsRow` and `SettingsSearch`; a local two-column shell keeps the
//! search field aligned with the navigation column and separates it from the
//! page with a visible border. The owner supplies the controls, which are Ely's
//! `NumberInput` and `Combobox`.

use crate::metrics::SPACE_3;
use crate::metrics::SPACE_6;
use crate::settings::FontTarget;
use crate::settings::PanelSettings;
use crate::settings::Settings;
use crate::settings::Typography;
use ely_core::feedback::Alert;
use ely_core::forms::Choice;
use ely_core::forms::Combobox;
use ely_core::forms::NumberInput;
use ely_core::forms::TextInput;
use ely_core::lists::ListItem;
use ely_core::lists::SelectableList;
use ely_core::primitives::Icon;
use ely_core::primitives::IconName;
use ely_core::primitives::Severity;
use ely_core::theme::ActiveTheme as _;
use ely_core::theme::IconSize;
use ely_settings::SettingEntry;
use ely_settings::SettingsRow;
use ely_settings::SettingsSearch;
use ely_settings::SettingsSection;
use gpui_kit::App;
use gpui_kit::AppContext as _;
use gpui_kit::Context;
use gpui_kit::ElementId;
use gpui_kit::Entity;
use gpui_kit::EventEmitter;
use gpui_kit::FocusHandle;
use gpui_kit::Focusable as _;
use gpui_kit::IntoElement;
use gpui_kit::ParentElement as _;
use gpui_kit::Render;
use gpui_kit::SharedString;
use gpui_kit::Styled as _;
use gpui_kit::WeakEntity;
use gpui_kit::Window;
use gpui_kit::base::h_flex;
use gpui_kit::base::v_flex;
use gpui_kit::div;
use gpui_kit::px;
use gpui_kit::rgb;

const SECTION_LIST: [(FontTarget, &str, &str, &str); 9] = [
    (
        FontTarget::Editor,
        "editor",
        "Editor",
        "Typography for source code, commit message source, and diffs. Search placeholders use secondary UI typography.",
    ),
    (FontTarget::Preview, "preview", "Preview", "Typography for rendered Markdown and commit message previews."),
    (
        FontTarget::Terminal,
        "terminal",
        "Terminal",
        "Typography for terminal output, session titles, working directories, and exit status.",
    ),
    (
        FontTarget::Changes,
        "changes",
        "Changes",
        "Typography for file and folder names, change counts, and status values in Changes.",
    ),
    (FontTarget::Files, "files", "Files", "Typography for file and folder names in Files and the selected file path."),
    (
        FontTarget::Repositories,
        "repositories",
        "Repositories",
        "Typography for repository, branch, and worktree names, paths, and counts.",
    ),
    (
        FontTarget::Commits,
        "commits",
        "Commits",
        "Typography for commit subjects, authors, dates, hashes, and history entries.",
    ),
    (
        FontTarget::Ui,
        "ui",
        "UI",
        "Primary UI typography for navigation, headings, buttons, labels, and settings row titles. Defaults to the system font at 12 px and weight 600.",
    ),
    (
        FontTarget::Description,
        "description",
        "Description",
        "Secondary UI typography for placeholders, settings descriptions, control values, and status text. Defaults to the system font at 10 px and weight 400.",
    ),
];

const ROW_LIST: [(&str, &str, &[&str]); 4] = [
    ("font-family", "Font family", &["typeface", "family", "font"]),
    ("font-size", "Font size", &["size", "text", "zoom"]),
    ("font-weight", "Font weight", &["weight", "bold", "thin"]),
    ("line-height", "Line height", &["height", "leading", "spacing"]),
];

const INDENT_ROW: (&str, &str, &[&str]) = ("tree-indent-width", "Tree indentation", &["indent", "tree", "navigation"]);
const NAVIGATION_WIDTH: f32 = 224.0;

pub(super) enum SettingsChange {
    Typography { target: FontTarget, value: Typography },
    Navigation { target: FontTarget, value: PanelSettings },
}

struct NumberSpec {
    field: &'static str,
    label: String,
    value: f64,
    min: f64,
    max: f64,
    step: f64,
    precision: usize,
    suffix: Option<&'static str>,
    set: fn(&mut Typography, f64),
}

pub(super) struct SettingsPanel {
    settings: Settings,
    selected: SharedString,
    family_input_list: [Entity<TextInput>; SECTION_LIST.len()],
    family_choice_list: Vec<Choice>,
    search: Entity<TextInput>,
    error: Option<String>,
}

impl EventEmitter<SettingsChange> for SettingsPanel {}

impl SettingsPanel {
    pub(super) fn new(settings: &Settings, error: Option<String>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut family_list: Vec<SharedString> = cx.text_system().all_font_names().into_iter().filter(|family| !family.starts_with('.')).map(Into::into).collect();
        // Keep saved families, including the system family, even when unlisted.
        for (target, _, _, _) in SECTION_LIST {
            let family = &settings.typography(target).font_family;
            if !family_list.contains(family) {
                family_list.push(family.clone());
            }
        }
        let family_choice_list = family_list.into_iter().map(|family| Choice::new(family.clone(), family)).collect();
        let family_input_list = SECTION_LIST.map(|_| cx.new(|cx| TextInput::new(window, cx)));
        let search = cx.new(|cx| TextInput::new(window, cx).placeholder("Search settings"));
        Self {
            settings: settings.clone(),
            selected: "editor".into(),
            family_input_list,
            family_choice_list,
            search,
            error,
        }
    }

    pub(super) fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.search.read(cx).focus_handle(cx)
    }

    pub(super) fn set_error(&mut self, error: Option<String>, cx: &mut Context<Self>) {
        self.error = error;
        cx.notify();
    }

    pub(super) fn sync_panel_preferences(&mut self, settings: &Settings, cx: &mut Context<Self>) {
        if self.settings.repository_panel != settings.repository_panel || self.settings.changes_panel != settings.changes_panel || self.settings.file_panel != settings.file_panel {
            self.settings.repository_panel = settings.repository_panel;
            self.settings.changes_panel = settings.changes_panel;
            self.settings.file_panel = settings.file_panel;
            cx.notify();
        }
    }

    fn set_typography(&mut self, target: FontTarget, value: Typography, cx: &mut Context<Self>) {
        self.settings.set_typography(target, value.clone());
        cx.emit(SettingsChange::Typography { target, value });
        cx.notify();
    }

    fn set_selected(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some((_, section_key, _, _)) = SECTION_LIST.iter().find(|(_, section_key, _, _)| *section_key == key) {
            self.selected = (*section_key).into();
            cx.notify();
        }
    }

    fn family_combobox(&self, entity: WeakEntity<Self>, index: usize, target: FontTarget, key: &'static str, selected: &SharedString) -> Combobox {
        Combobox::new((ElementId::from(key), "font-family"), &self.family_input_list[index], self.family_choice_list.clone())
            .selected(selected.clone())
            .on_change(move |family, _, cx| {
                let Some(entity) = entity.upgrade() else {
                    return;
                };
                entity.update(cx, |this, cx| {
                    let mut value = this.settings.typography(target).clone();
                    value.font_family = family.clone();
                    this.set_typography(target, value, cx);
                });
            })
    }

    fn number_input(&self, cx: &mut Context<Self>, target: FontTarget, key: &'static str, spec: NumberSpec) -> NumberInput {
        let NumberSpec { field, label, value, min, max, step, precision, suffix, set } = spec;
        let input = NumberInput::new((ElementId::from(key), field), value)
            .label(label)
            .range(min, max)
            .step(step)
            .precision(precision)
            .on_change(cx.processor(move |this, number: f64, _, cx| {
                let mut value = this.settings.typography(target).clone();
                set(&mut value, number);
                this.set_typography(target, value, cx);
            }));
        match suffix {
            Some(suffix) => input.suffix(div().child(suffix)),
            None => input,
        }
    }

    fn indent_input(&self, cx: &mut Context<Self>, target: FontTarget, key: &'static str) -> NumberInput {
        let indent = panel_settings(&self.settings, target).map(|panel| f64::from(panel.indent_size)).unwrap_or(16.);
        NumberInput::new((ElementId::from(key), "tree-indent-width"), indent)
            .label("Tree indentation in pixels")
            .range(0., 48.)
            .step(1.)
            .precision(0)
            .suffix(div().child("px"))
            .on_change(cx.processor(move |this, number: f64, _, cx| {
                let Some(panel) = panel_settings_mut(&mut this.settings, target) else {
                    return;
                };
                panel.indent_size = number as f32;
                let value = *panel;
                cx.emit(SettingsChange::Navigation { target, value });
                cx.notify();
            }))
    }

    fn section(&self, entity: WeakEntity<Self>, target: FontTarget, key: &'static str, title: &'static str, description: &'static str, cx: &mut Context<Self>) -> SettingsSection {
        let typography = self.settings.typography(target).clone();
        let mut section = SettingsSection::new(title)
            .description(description)
            .row(
                SettingsRow::new("Font family")
                    .description("Search installed font families.")
                    .control(
                        div()
                            .w(px(240.))
                            .child(self.family_combobox(entity.clone(), section_index(target), target, key, &typography.font_family)),
                    ),
            )
            .row(SettingsRow::new("Font size").description("Text size in pixels, from 6 to 72.").control(self.number_input(
                cx,
                target,
                key,
                NumberSpec {
                    field: "font-size",
                    label: format!("{title} font size in pixels"),
                    value: f64::from(typography.font_size),
                    min: 6.,
                    max: 72.,
                    step: 0.1,
                    precision: 1,
                    suffix: Some("px"),
                    set: |typography, number| typography.font_size = number as f32,
                },
            )))
            .row(SettingsRow::new("Font weight").description("Weight from 100 (thin) to 900 (black).").control(self.number_input(
                cx,
                target,
                key,
                NumberSpec {
                    field: "font-weight",
                    label: format!("{title} font weight"),
                    value: f64::from(typography.font_weight),
                    min: 100.,
                    max: 900.,
                    step: 1.,
                    precision: 0,
                    suffix: None,
                    set: |typography, number| typography.font_weight = number as u16,
                },
            )))
            .row(
                SettingsRow::new("Line height")
                    .description("Line height as a font-size ratio, from 0.8 to 3.0.")
                    .control(self.number_input(
                        cx,
                        target,
                        key,
                        NumberSpec {
                            field: "line-height",
                            label: format!("{title} line height ratio"),
                            value: f64::from(typography.line_height),
                            min: 0.8,
                            max: 3.,
                            step: 0.1,
                            precision: 1,
                            suffix: None,
                            set: |typography, number| typography.line_height = number as f32,
                        },
                    )),
            );
        if panel_settings(&self.settings, target).is_some() {
            section = section.row(
                SettingsRow::new("Tree indentation")
                    .description("Pixels per nesting level in this panel's navigation tree, from 0 to 48.")
                    .control(self.indent_input(cx, target, key)),
            );
        }
        section
    }

    fn search_entries() -> Vec<SettingEntry> {
        let mut entries = Vec::new();
        for (target, key, title, _) in SECTION_LIST {
            for (slug, name, words) in ROW_LIST {
                entries.push(search_entry(key, title, slug, name, words));
            }
            if panel_settings_target(target) {
                entries.push(search_entry(key, title, INDENT_ROW.0, INDENT_ROW.1, INDENT_ROW.2));
            }
        }
        entries
    }
}

fn search_entry(section_key: &str, section: &str, slug: &str, name: &str, words: &[&str]) -> SettingEntry {
    let mut all_words: Vec<SharedString> = words.iter().map(|word| (*word).into()).collect();
    all_words.push(section.into());
    SettingEntry {
        key: format!("{section_key}:{slug}").into(),
        section: section.into(),
        name: name.into(),
        words: all_words,
    }
}

fn section_index(target: FontTarget) -> usize {
    SECTION_LIST.iter().position(|(candidate, _, _, _)| *candidate == target).unwrap_or(0)
}

fn icon(target: FontTarget) -> IconName {
    match target {
        FontTarget::Editor => IconName::Code,
        FontTarget::Preview => IconName::Eye,
        FontTarget::Terminal => IconName::Terminal,
        FontTarget::Changes => IconName::List,
        FontTarget::Files => IconName::Folder,
        FontTarget::Repositories => IconName::GitBranch,
        FontTarget::Commits => IconName::History,
        FontTarget::Ui => IconName::Palette,
        FontTarget::Description => IconName::Type,
    }
}

fn panel_settings_target(target: FontTarget) -> bool {
    matches!(target, FontTarget::Repositories | FontTarget::Changes | FontTarget::Files)
}

fn panel_settings(settings: &Settings, target: FontTarget) -> Option<&PanelSettings> {
    match target {
        FontTarget::Repositories => Some(&settings.repository_panel),
        FontTarget::Changes => Some(&settings.changes_panel),
        FontTarget::Files => Some(&settings.file_panel),
        _ => None,
    }
}

fn panel_settings_mut(settings: &mut Settings, target: FontTarget) -> Option<&mut PanelSettings> {
    match target {
        FontTarget::Repositories => Some(&mut settings.repository_panel),
        FontTarget::Changes => Some(&mut settings.changes_panel),
        FontTarget::Files => Some(&mut settings.file_panel),
        _ => None,
    }
}

impl Render for SettingsPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity().downgrade();
        let selected = self.selected.clone();
        let page = SECTION_LIST
            .iter()
            .find(|(_, key, _, _)| self.selected == *key)
            .map(|(target, key, title, description)| self.section(entity.clone(), *target, key, title, description, cx));
        let muted = cx.theme().colors.fg_muted;
        let picked = entity.clone();
        let picked_activate = entity.clone();
        let nav_list = SECTION_LIST
            .iter()
            .fold(SelectableList::new("grove-settings-sections").selected([selected]), |list, (target, key, title, _)| {
                list.row(
                    *key,
                    ListItem::new((ElementId::from("grove-settings-section"), *key), *title).leading(Icon::new(icon(*target)).size(IconSize::Sm).color(muted)),
                )
            })
            .on_change(move |keys, _, cx| {
                let Some(key) = keys.first() else {
                    return;
                };
                let Some(entity) = picked.upgrade() else {
                    return;
                };
                entity.update(cx, |this, cx| this.set_selected(key.as_ref(), cx));
            })
            .on_activate(move |key, _, cx| {
                let Some(entity) = picked_activate.upgrade() else {
                    return;
                };
                entity.update(cx, |this, cx| this.set_selected(key.as_ref(), cx));
            });
        let picked = entity.clone();
        let search = SettingsSearch::new("grove-settings-search", Self::search_entries(), &self.search, move |key, _, cx| {
            let Some(entity) = picked.upgrade() else {
                return;
            };
            let section = key.split(':').next().unwrap_or_default();
            entity.update(cx, |this, cx| this.set_selected(section, cx));
        });
        v_flex()
            .w_full()
            .flex()
            .flex_col()
            .gap_5()
            .children(
                self.error
                    .as_ref()
                    .map(|error| div().child(Alert::new("grove-settings-error", Severity::Danger, "Settings could not be loaded").body(error.clone()))),
            )
            .child(
                h_flex()
                    .w_full()
                    .max_w(px(880.))
                    .child(
                        v_flex()
                            .w(px(NAVIGATION_WIDTH))
                            .flex_shrink_0()
                            .gap_4()
                            .p(px(SPACE_3))
                            .bg(rgb(super::SURFACE))
                            .border_r_1()
                            .border_color(rgb(super::BORDER))
                            .child(search)
                            .child(nav_list),
                    )
                    .child(div().flex_1().min_w_0().pl(px(SPACE_6)).children(page)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::search_entry;
    #[test]
    fn search_entries_name_their_section() {
        let entry = search_entry("editor", "Editor", "font-size", "Font size", &["zoom"]);
        assert_eq!(entry.key.as_ref(), "editor:font-size");
        assert_eq!(entry.section.as_ref(), "Editor");
        assert!(entry.words.iter().any(|word| word.as_ref() == "Editor"));
    }
}
