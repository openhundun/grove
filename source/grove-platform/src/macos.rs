use crate::ShellLaunch;
use std::borrow::Cow;
use std::ffi::OsStr;
use std::ffi::OsString;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::ffi::OsStringExt;
use std::path::Path;
use std::path::PathBuf;
use std::process::Command;

pub const SYSTEM_FONT: &str = ".AppleSystemUIFont";
pub const MONO_FONT: &str = "Maple Mono NF CN";
pub const QUIT_KEY: &str = "cmd-q";
pub const MODE_KEY_LIST: [&str; 4] = ["cmd-1", "cmd-2", "cmd-3", "cmd-4"];
pub const MODE_LABEL_LIST: [&str; 4] = ["Changes and diff · ⌘1", "Files and preview · ⌘2", "Terminal sessions · ⌘3", "Repositories and commits · ⌘4"];
pub const TOGGLE_DOCK_KEY: &str = "cmd-j";
pub const NEW_TERMINAL_KEY: &str = "cmd-t";
pub const NEW_TERMINAL_ALIAS_KEY: Option<&str> = Some("ctrl-t");
pub const FIND_IN_FILE_KEY: &str = "cmd-f";
pub const SETTINGS_KEY: &str = "cmd-,";
pub const REVEAL_LABEL: &str = "Reveal in Finder";

pub fn canonicalize_path(path: &Path) -> std::io::Result<PathBuf> {
    std::fs::canonicalize(path)
}

pub fn native_path(path: &Path) -> PathBuf {
    path.to_path_buf()
}

pub fn reveal_path(path: &Path) {
    let _ = Command::new("open").arg("-R").arg(path).spawn();
}

pub fn titlebar_traffic_light_position(chrome_height: f32) -> Option<(f32, f32)> {
    Some((9.0, (chrome_height - 16.0) / 2.0))
}

pub fn config_path(home: &Path) -> PathBuf {
    home.join(".config/grove/config.json")
}

pub fn normalize_path_display(text: &str) -> Cow<'_, str> {
    Cow::Borrowed(text)
}

pub fn normalized_program_title(_title: &str) -> Option<&str> {
    None
}

#[derive(Default)]
#[repr(C)]
struct MachTimeValue {
    seconds: i32,
    microseconds: i32,
}

// Matches mach_task_basic_info in the macOS SDK's mach/task_info.h, including its pack(4).
#[derive(Default)]
#[repr(C, packed(4))]
struct MachTaskBasicInfo {
    virtual_size: u64,
    resident_size: u64,
    resident_size_max: u64,
    user_time: MachTimeValue,
    system_time: MachTimeValue,
    policy: i32,
    suspend_count: i32,
}

unsafe extern "C" {
    static mach_task_self_: u32;
    fn task_info(target_task: u32, flavor: u32, task_info_out: *mut i32, task_info_out_count: *mut u32) -> i32;
}

/// Returns the current process's resident memory in bytes, not its historical maximum.
pub fn resident_memory_bytes() -> Option<u64> {
    const MACH_TASK_BASIC_INFO: u32 = 20;
    const KERN_SUCCESS: i32 = 0;
    const INFO_COUNT: u32 = (std::mem::size_of::<MachTaskBasicInfo>() / std::mem::size_of::<u32>()) as u32;
    let mut info = MachTaskBasicInfo::default();
    let mut count = INFO_COUNT;
    // SAFETY: libSystem initializes mach_task_self_ for this process. The SDK-compatible
    // structure is writable for count 32-bit words, and task_info does not retain either pointer.
    let result = unsafe { task_info(mach_task_self_, MACH_TASK_BASIC_INFO, std::ptr::from_mut(&mut info).cast(), &mut count) };
    if result == KERN_SUCCESS && count == INFO_COUNT { Some(info.resident_size) } else { None }
}

fn clear_git_environment(command: &mut Command) {
    for key in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_COMMON_DIR",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_CONFIG",
        "GIT_CONFIG_COUNT",
        "GIT_EXTERNAL_DIFF",
    ] {
        command.env_remove(key);
    }
}

pub fn read_only_git_command(path: &Path) -> Command {
    let mut command = Command::new("/usr/bin/sandbox-exec");
    command.args([
        "-p",
        "(version 1)(allow default)(deny file-write*)(allow file-write* (literal \"/dev/null\"))(deny network*)",
        "/usr/bin/git",
    ]);
    clear_git_environment(&mut command);
    command
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_PAGER", "cat")
        .env("GIT_LITERAL_PATHSPECS", "1")
        .env("LC_ALL", "C")
        .arg("--no-optional-locks")
        .args([
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.untrackedCache=false",
            "-c",
            "core.quotePath=false",
            "-c",
            "color.ui=false",
            "-c",
            "diff.ignoreSubmodules=none",
        ])
        .arg("-C")
        .arg(path);
    command
}

pub fn path_from_git_bytes(bytes: &[u8]) -> PathBuf {
    PathBuf::from(OsString::from_vec(bytes.to_vec()))
}

pub fn git_path_bytes(path: &Path) -> &[u8] {
    path.as_os_str().as_bytes()
}

/// Explicit user-triggered fetch command; ref updates and network access are allowed, unlike read-only git.
pub fn fetch_git_command(path: &Path) -> Command {
    let mut command = Command::new("/usr/bin/git");
    clear_git_environment(&mut command);
    command.env("GIT_TERMINAL_PROMPT", "0").env("LC_ALL", "C").arg("-C").arg(path);
    command
}

/// Whether Launch Services has an installed application registered for this URL scheme.
pub fn url_has_application(url: &str) -> bool {
    use objc2_app_kit::NSWorkspace;
    use objc2_foundation::NSString;
    use objc2_foundation::NSURL;
    let Some(url) = NSURL::URLWithString(&NSString::from_str(url)) else { return false };
    NSWorkspace::sharedWorkspace().URLForApplicationToOpenURL(&url).is_some()
}

/// Opens a URL through Launch Services without invoking an editor CLI.
pub fn open_url(url: &str) -> bool {
    use objc2_app_kit::NSWorkspace;
    use objc2_foundation::NSString;
    use objc2_foundation::NSURL;
    let Some(url) = NSURL::URLWithString(&NSString::from_str(url)) else { return false };
    NSWorkspace::sharedWorkspace().openURL(&url)
}

pub fn shell_launch(cwd: &Path) -> ShellLaunch {
    ShellLaunch {
        program: std::env::var_os("SHELL").filter(|shell| !shell.is_empty()).unwrap_or_else(|| OsStr::new("/bin/zsh").to_owned()),
        argument_list: vec![OsString::from("-l"), OsString::from("-i")],
        cwd: cwd.to_path_buf(),
    }
}

/// Sets the Dock icon of this process from PNG bytes. A bundled app also carries the icon in
/// `Info.plist`; this keeps `cargo run` and a bare binary showing the logo too.
pub fn set_app_icon(png: &[u8]) {
    use objc2::AnyThread;
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSImage};
    use objc2_foundation::NSData;

    let Some(main_thread) = MainThreadMarker::new() else {
        return;
    };
    let data = NSData::with_bytes(png);
    let Some(image) = NSImage::initWithData(NSImage::alloc(), &data) else {
        return;
    };
    // SAFETY: AppKit is initialized on the main thread here, and `image` is a live NSImage.
    unsafe {
        NSApplication::sharedApplication(main_thread).setApplicationIconImage(Some(&image));
    }
}
