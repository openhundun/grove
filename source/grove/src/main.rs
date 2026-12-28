#![cfg_attr(all(target_os = "windows", not(debug_assertions)), windows_subsystem = "windows")]

use std::path::PathBuf;

mod fs_watch;
mod icon;
mod metrics;
mod patch_view;
mod paths;
mod settings;
mod terminal_session;
mod ui;
mod workspace_state;

use crate::metrics::CHROME;
use gpui_kit::component::Theme;
use gpui_kit::component::ThemeMode;
use gpui_kit::component::TitleBar;
use gpui_kit::*;
use ui::ChangesMode;
use ui::FilesMode;
use ui::FindInFile;
use ui::Grove;
use ui::HistoryMode;
use ui::NewTerminal;
use ui::TerminalMode;
use ui::ToggleDock;

actions!(grove, [Quit, OpenSettings, AboutGrove, HideGrove, HideOthers, ShowAllApps, MinimizeWindow, ZoomWindow]);

fn main() {
    let root_list = match workspace_root_list() {
        Ok(root_list) => root_list,
        Err(error) => {
            eprintln!("Grove: {error}");
            std::process::exit(2);
        }
    };
    gpui_kit::application().with_assets(ely_core::Assets::before(icon::Assets)).run(move |cx| {
        grove_platform::set_app_icon(include_bytes!("../assets/app-icon.png"));
        gpui_kit::init(cx);
        ely_core::init(cx).expect("failed to initialize ELY components");
        ely_editor::bind_keys(cx);
        ely_terminal::bind_keys(cx);
        configure_ely(cx);
        Theme::change(ThemeMode::Light, None, cx);
        Theme::update(cx, |theme| {
            theme.font_family = grove_platform::SYSTEM_FONT.into();
            theme.font_size = px(12.);
            theme.mono_font_family = grove_platform::MONO_FONT.into();
            theme.mono_font_size = px(10.);
        });
        cx.on_action(|_: &Quit, cx| cx.quit());
        cx.on_action(|_: &HideGrove, cx| cx.hide());
        cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
        cx.on_action(|_: &ShowAllApps, cx| cx.unhide_other_apps());
        let mut key_binding_list = vec![
            KeyBinding::new(grove_platform::QUIT_KEY, Quit, None),
            KeyBinding::new(grove_platform::SETTINGS_KEY, OpenSettings, Some("Grove")),
            KeyBinding::new(grove_platform::MODE_KEY_LIST[0], ChangesMode, Some("Grove")),
            KeyBinding::new(grove_platform::MODE_KEY_LIST[1], FilesMode, Some("Grove")),
            KeyBinding::new(grove_platform::MODE_KEY_LIST[2], TerminalMode, Some("Grove")),
            KeyBinding::new(grove_platform::MODE_KEY_LIST[3], HistoryMode, Some("Grove")),
            KeyBinding::new(grove_platform::TOGGLE_DOCK_KEY, ToggleDock, Some("Grove")),
            KeyBinding::new("ctrl-`", TerminalMode, Some("Grove")),
            // Ghostty's new-tab key opens another terminal session here; ctrl-t stays for parity.
            KeyBinding::new(grove_platform::NEW_TERMINAL_KEY, NewTerminal, Some("Grove")),
        ];
        if let Some(key) = grove_platform::NEW_TERMINAL_ALIAS_KEY {
            key_binding_list.push(KeyBinding::new(key, NewTerminal, Some("Grove")));
        }
        key_binding_list.push(KeyBinding::new(grove_platform::FIND_IN_FILE_KEY, FindInFile, Some("Grove")));
        cx.bind_keys(key_binding_list);
        configure_menus(cx);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let mut options = TitleBar::window_options();
        options.window_bounds = Some(WindowBounds::centered(None, size(px(1440.), px(960.)), cx));
        options.window_min_size = Some(size(px(960.), px(620.)));
        if let Some(titlebar) = options.titlebar.as_mut() {
            titlebar.title = Some("Grove".into());
            if let Some((x, y)) = grove_platform::titlebar_traffic_light_position(CHROME) {
                titlebar.traffic_light_position = Some(point(px(x), px(y)));
            }
        }
        gpui_kit::open_window(options, cx, move |window, cx| cx.new(|cx| Grove::new(root_list, window, cx))).detach_and_log_err(cx);
        cx.activate(true);
    });
}

fn configure_menus(cx: &mut App) {
    cx.set_menus([
        Menu::new("Grove").items([
            MenuItem::action("About Grove", AboutGrove),
            MenuItem::separator(),
            MenuItem::action("Settings…", OpenSettings),
            MenuItem::separator(),
            MenuItem::os_submenu("Services", SystemMenuType::Services),
            MenuItem::separator(),
            MenuItem::action("Hide Grove", HideGrove),
            MenuItem::action("Hide Others", HideOthers),
            MenuItem::action("Show All", ShowAllApps),
            MenuItem::separator(),
            MenuItem::action("Quit Grove", Quit),
        ]),
        Menu::new("File").items([MenuItem::action("New Terminal", NewTerminal)]),
        Menu::new("View").items([
            MenuItem::action("Changes and diff", ChangesMode),
            MenuItem::action("Files and preview", FilesMode),
            MenuItem::action("Terminal sessions", TerminalMode),
            MenuItem::action("Repositories and commits", HistoryMode),
            MenuItem::separator(),
            MenuItem::action("Toggle bottom panel", ToggleDock),
            MenuItem::action("Find in file", FindInFile),
        ]),
        Menu::new("Window").items([MenuItem::action("Minimize", MinimizeWindow), MenuItem::action("Zoom", ZoomWindow)]),
    ]);
}

fn configure_ely(cx: &mut App) {
    use ely_core::theme::Density;
    use ely_core::theme::Mode;
    use ely_core::theme::Palette;
    use ely_core::theme::Theme as ElyTheme;
    let mut palette = Palette::light(false);
    palette.bg = rgb(0xffffff).into();
    palette.surface = rgb(0xffffff).into();
    palette.sunken = rgb(0xf5f5f7).into();
    palette.border = rgb(0xe8e8ed).into();
    palette.fg = rgb(0x1d1d1f).into();
    palette.fg_muted = rgb(0x6e6e73).into();
    palette.accent = rgb(0x0071e3).into();
    palette.focus = rgb(0x0071e3).into();
    ElyTheme::set_palette(Mode::Light, Some(palette), cx);
    ElyTheme::set_mode_now(Mode::Light, cx);
    let theme = cx.global_mut::<ElyTheme>();
    theme.font_family = grove_platform::SYSTEM_FONT.into();
    theme.mono_family = grove_platform::MONO_FONT.into();
    theme.font_scale = 160. / (13. * 12.);
    theme.radius_scale = 0.5;
    theme.density = Density::Compact;
    theme.reduced_motion = true;
}

fn workspace_root_list() -> Result<Vec<PathBuf>, String> {
    let mut root_list: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    if root_list.is_empty() {
        root_list.push(std::env::current_dir().map_err(|error| error.to_string())?);
    }
    for root in &mut root_list {
        *root = grove_platform::canonicalize_path(root).map_err(|error| format!("{}: {error}", root.display()))?;
        if !root.is_dir() {
            return Err(format!("{} is not a directory", root.display()));
        }
    }
    root_list.dedup();
    Ok(root_list)
}
