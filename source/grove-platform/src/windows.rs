use crate::ShellLaunch;
use std::borrow::Cow;
use std::ffi::OsString;
use std::io;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::path::PathBuf;
use std::process::Command;
use std::process::Stdio;
use sysinfo::Pid;
use sysinfo::ProcessRefreshKind;
use sysinfo::ProcessesToUpdate;
use sysinfo::System;
use sysinfo::UpdateKind;

pub const SYSTEM_FONT: &str = "Segoe UI";
pub const MONO_FONT: &str = "Consolas";
pub const QUIT_KEY: &str = "ctrl-q";
pub const MODE_KEY_LIST: [&str; 4] = ["ctrl-1", "ctrl-2", "ctrl-3", "ctrl-4"];
pub const MODE_LABEL_LIST: [&str; 4] = [
    "Changes and diff · Ctrl+1",
    "Files and preview · Ctrl+2",
    "Terminal sessions · Ctrl+3",
    "Repositories and commits · Ctrl+4",
];
pub const TOGGLE_DOCK_KEY: &str = "ctrl-j";
pub const NEW_TERMINAL_KEY: &str = "ctrl-t";
pub const NEW_TERMINAL_ALIAS_KEY: Option<&str> = None;
pub const FIND_IN_FILE_KEY: &str = "ctrl-f";
pub const SETTINGS_KEY: &str = "ctrl-,";
pub const REVEAL_LABEL: &str = "Reveal in File Explorer";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn valid_pid(pid: u32) -> io::Result<Pid> {
    if pid == 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid process ID"));
    }
    Ok(Pid::from_u32(pid))
}

fn refresh_process(pid: Pid, kind: ProcessRefreshKind) -> io::Result<System> {
    let mut system = System::new();
    system.refresh_processes_specifics(ProcessesToUpdate::Some(&[pid]), kind);
    if system.process(pid).is_none() {
        return Err(io::Error::new(io::ErrorKind::NotFound, "process not found"));
    }
    Ok(system)
}

/// Returns the current process's resident memory in bytes.
pub fn resident_memory_bytes() -> Option<u64> {
    let pid = Pid::from_u32(std::process::id());
    let mut system = System::new();
    system.refresh_processes_specifics(ProcessesToUpdate::Some(&[pid]), ProcessRefreshKind::new().with_memory());
    system.process(pid).map(|process| process.memory()).filter(|bytes| *bytes > 0)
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

fn git_program() -> OsString {
    for root in [std::env::var_os("ProgramFiles"), std::env::var_os("ProgramFiles(x86)"), std::env::var_os("LOCALAPPDATA")] {
        let Some(root) = root else { continue };
        for relative in ["Git/cmd/git.exe", "Git/bin/git.exe", "Programs/Git/cmd/git.exe"] {
            let path = Path::new(&root).join(relative);
            if path.is_file() {
                return path.into_os_string();
            }
        }
    }
    OsString::from("git")
}

fn git_command() -> Command {
    let mut command = Command::new(git_program());
    clear_git_environment(&mut command);
    command
        .creation_flags(CREATE_NO_WINDOW)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_PAGER", "cat")
        .env("GIT_LITERAL_PATHSPECS", "1")
        .env("LC_ALL", "C");
    command
}

pub fn read_only_git_command(path: &Path) -> Command {
    let mut command = git_command();
    command.arg("--no-optional-locks").args([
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
        "-c",
        "core.longpaths=true",
    ]);
    command.arg("-C").arg(native_path(path));
    command
}

/// Explicit user-triggered fetch command; ref updates and network access are allowed, unlike read-only git.
pub fn fetch_git_command(path: &Path) -> Command {
    let mut command = git_command();
    command.args(["-c", "core.longpaths=true"]).arg("-C").arg(native_path(path));
    command
}

pub fn path_from_git_bytes(bytes: &[u8]) -> PathBuf {
    PathBuf::from(String::from_utf8_lossy(bytes).into_owned())
}

pub fn git_path_bytes(path: &Path) -> &[u8] {
    path.to_str().map(str::as_bytes).unwrap_or(&[])
}

const ASSOCF_IS_PROTOCOL: u32 = 4;
const ASSOCSTR_EXECUTABLE: u32 = 2;
const SW_SHOWNORMAL: i32 = 1;

#[link(name = "shell32")]
unsafe extern "system" {
    fn ShellExecuteW(hwnd: *mut std::ffi::c_void, operation: *const u16, file: *const u16, parameters: *const u16, directory: *const u16, show_cmd: i32) -> *mut std::ffi::c_void;
}

#[link(name = "shlwapi")]
unsafe extern "system" {
    fn AssocQueryStringW(flags: u32, str: u32, assoc: *const u16, extra: *const u16, out: *mut u16, out_len: *mut u32) -> i32;
}

fn wide_null(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn url_scheme(url: &str) -> Option<&str> {
    let (scheme, _) = url.split_once(':')?;
    let mut characters = scheme.chars();
    if !characters.next()?.is_ascii_alphabetic() {
        return None;
    }
    if !characters.all(|character| character.is_ascii_alphanumeric() || matches!(character, '+' | '-' | '.')) {
        return None;
    }
    Some(scheme)
}

/// Whether the shell has an application registered for this URL scheme.
pub fn url_has_application(url: &str) -> bool {
    let Some(scheme) = url_scheme(url) else { return false };
    let scheme = wide_null(scheme);
    let mut required: u32 = 0;
    // SAFETY: `scheme` is a live NUL-terminated UTF-16 string. A null output buffer with a
    // non-null length pointer asks AssocQueryStringW for the required size; no pointer is retained.
    unsafe { AssocQueryStringW(ASSOCF_IS_PROTOCOL, ASSOCSTR_EXECUTABLE, scheme.as_ptr(), std::ptr::null(), std::ptr::null_mut(), &mut required) };
    if required == 0 {
        return false;
    }
    let mut capacity = required as usize;
    for _ in 0..3 {
        let mut buffer = vec![0u16; capacity];
        let mut written = capacity as u32;
        // SAFETY: `buffer` is writable for `written` UTF-16 code units, `scheme` is NUL-terminated,
        // and AssocQueryStringW only writes into the provided buffer and length pointer.
        let result = unsafe { AssocQueryStringW(ASSOCF_IS_PROTOCOL, ASSOCSTR_EXECUTABLE, scheme.as_ptr(), std::ptr::null(), buffer.as_mut_ptr(), &mut written) };
        if result == 0 {
            return buffer.first().is_some_and(|&unit| unit != 0);
        }
        // S_FALSE (1) and E_POINTER (negative) still report the needed size in `written`.
        if (result == 1 || result < 0) && written as usize > capacity {
            capacity = written as usize;
            continue;
        }
        return false;
    }
    false
}

/// Opens a URL through the Windows shell without invoking an editor CLI.
pub fn open_url(url: &str) -> bool {
    if url.is_empty() || url.chars().any(|character| matches!(character, '\0' | '\r' | '\n')) {
        return false;
    }
    let operation = wide_null("open");
    let file = wide_null(url);
    // SAFETY: `operation` and `file` are live NUL-terminated UTF-16 strings; the remaining arguments
    // are null pointers and ShellExecuteW does not retain any of them.
    let result = unsafe { ShellExecuteW(std::ptr::null_mut(), operation.as_ptr(), file.as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL) };
    result as isize > 32
}

pub fn canonicalize_path(path: &Path) -> io::Result<PathBuf> {
    std::fs::canonicalize(path).map(|path| native_path(&path))
}

pub fn native_path(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    let stripped = if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{rest}"))
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        path.to_path_buf()
    };
    stripped.components().collect()
}

pub fn reveal_path(path: &Path) {
    let native = native_path(path);
    let mut selection = OsString::from("/select,\"");
    selection.push(native.as_os_str());
    selection.push("\"");
    let mut command = Command::new("explorer.exe");
    command.raw_arg(selection).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    let _ = command.spawn();
}

const POWERSHELL_SYNC_CWD: &str = r"try { $p = (Get-Location).ProviderPath; if ($p) { [Environment]::CurrentDirectory = $p } } catch {}";
const POWERSHELL_PROMPT: &str =
    r#"function prompt { try { $p = (Get-Location).ProviderPath; if ($p) { [Environment]::CurrentDirectory = $p } } catch {}; $l = (Get-Location).Path; "PS $l$('>' * ($nestedPromptLevel + 1)) " }"#;

fn base64_encode(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut output = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let first = chunk[0] as u32;
        let second = chunk.get(1).copied().unwrap_or(0) as u32;
        let third = chunk.get(2).copied().unwrap_or(0) as u32;
        let triple = (first << 16) | (second << 8) | third;
        output.push(ALPHABET[((triple >> 18) & 0x3f) as usize] as char);
        output.push(ALPHABET[((triple >> 12) & 0x3f) as usize] as char);
        output.push(if chunk.len() > 1 { ALPHABET[((triple >> 6) & 0x3f) as usize] as char } else { '=' });
        output.push(if chunk.len() > 2 { ALPHABET[(triple & 0x3f) as usize] as char } else { '=' });
    }
    output
}

fn encode_powershell_command(script: &str) -> String {
    let mut bytes = Vec::with_capacity(script.len() * 2);
    for unit in script.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    base64_encode(&bytes)
}

pub fn shell_launch(cwd: &Path) -> ShellLaunch {
    let script = format!("{POWERSHELL_SYNC_CWD}\n{POWERSHELL_PROMPT}");
    ShellLaunch {
        program: OsString::from("powershell.exe"),
        argument_list: vec![
            OsString::from("-NoLogo"),
            OsString::from("-NoProfile"),
            OsString::from("-NoExit"),
            OsString::from("-EncodedCommand"),
            OsString::from(encode_powershell_command(&script)),
        ],
        cwd: native_path(cwd),
    }
}

/// Sets the application icon from PNG bytes. Windows uses the executable's embedded icon.
pub fn set_app_icon(png: &[u8]) {
    let _ = png;
}

pub fn titlebar_traffic_light_position(_chrome_height: f32) -> Option<(f32, f32)> {
    None
}

pub fn config_path(home: &Path) -> PathBuf {
    let appdata = std::env::var_os("APPDATA").filter(|value| !value.is_empty()).map(PathBuf::from);
    config_path_for_appdata(appdata.as_deref(), home)
}

pub fn normalize_path_display(text: &str) -> Cow<'_, str> {
    if text.contains('\\') { Cow::Owned(text.replace('\\', "/")) } else { Cow::Borrowed(text) }
}

fn config_path_for_appdata(appdata: Option<&Path>, home: &Path) -> PathBuf {
    appdata
        .filter(|base| base.is_absolute())
        .map(|base| base.join("Grove").join("config.json"))
        .unwrap_or_else(|| home.join(".config/grove/config.json"))
}

pub fn normalized_program_title(title: &str) -> Option<&str> {
    if title.to_ascii_lowercase().ends_with(".exe")
        && let Some((_, name)) = title.rsplit_once('\\')
        && !name.is_empty()
    {
        return Some(name);
    }
    None
}

pub fn process_name(pid: u32) -> io::Result<String> {
    let pid = valid_pid(pid)?;
    let system = refresh_process(pid, ProcessRefreshKind::new().with_exe(UpdateKind::Always))?;
    let process = system.process(pid).ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "process not found"))?;
    if let Some(name) = process.exe().and_then(Path::file_name).map(|name| name.to_string_lossy()).filter(|name| !name.is_empty()) {
        return Ok(name.into_owned());
    }
    let name = process.name().to_string_lossy();
    if name.is_empty() {
        Err(io::Error::new(io::ErrorKind::NotFound, "process has no executable name"))
    } else {
        Ok(name.into_owned())
    }
}

pub fn process_cwd(pid: u32) -> io::Result<PathBuf> {
    let pid = valid_pid(pid)?;
    let system = refresh_process(pid, ProcessRefreshKind::new().with_cwd(UpdateKind::Always))?;
    let process = system.process(pid).ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "process not found"))?;
    let cwd = process.cwd().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "process has no working directory"))?;
    Ok(canonicalize_path(cwd).unwrap_or_else(|_| native_path(cwd)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_path_for_appdata_requires_an_absolute_base() {
        let home = Path::new(r"C:\Users\Example");
        let appdata = Path::new(r"C:\Users\Example\AppData\Roaming");
        assert_eq!(config_path_for_appdata(Some(appdata), home), appdata.join("Grove").join("config.json"));
        assert_eq!(config_path_for_appdata(Some(Path::new("relative")), home), home.join(".config/grove/config.json"));
        assert_eq!(config_path_for_appdata(None, home), home.join(".config/grove/config.json"));
    }

    #[test]
    fn normalize_path_display_converts_windows_separators() {
        assert_eq!(normalize_path_display(r"C:\repo\dir\file.txt").as_ref(), "C:/repo/dir/file.txt");
        assert_eq!(normalize_path_display(r"relative\dir\file.txt").as_ref(), "relative/dir/file.txt");
        assert_eq!(normalize_path_display("dir/file.txt").as_ref(), "dir/file.txt");
        assert!(matches!(normalize_path_display("dir/file.txt"), Cow::Borrowed(_)));
    }

    #[test]
    fn normalized_program_title_extracts_executable_basename() {
        assert_eq!(normalized_program_title(r"C:\Program Files\Grove\grove.exe"), Some("grove.exe"));
        assert_eq!(normalized_program_title(r"C:\Program Files\Grove\GROVE.EXE"), Some("GROVE.EXE"));
        assert_eq!(normalized_program_title(".exe"), None);
        assert_eq!(normalized_program_title("grove.exe"), None);
        assert_eq!(normalized_program_title(r"C:\Program Files\Grove\grove"), None);
        assert_eq!(normalized_program_title(""), None);
    }

    #[test]
    fn native_path_strips_verbatim_prefixes_and_normalizes_separators() {
        assert_eq!(native_path(Path::new(r"\\?\C:\repo\file.txt")), PathBuf::from(r"C:\repo\file.txt"));
        assert_eq!(native_path(Path::new(r"\\?\UNC\server\share\dir")), PathBuf::from(r"\\server\share\dir"));
        assert_eq!(native_path(Path::new(r"C:\repo\file.txt")), PathBuf::from(r"C:\repo\file.txt"));
        assert_eq!(native_path(Path::new(r"\\server\share\dir")), PathBuf::from(r"\\server\share\dir"));
        assert_eq!(native_path(Path::new(r"\\?\C:/repo\file.txt")), PathBuf::from(r"C:\repo\file.txt"));
        assert_eq!(native_path(Path::new("C:/repo/file.txt")), PathBuf::from(r"C:\repo\file.txt"));
    }

    #[test]
    fn canonicalize_path_matches_simplified_standard_canonicalization() {
        let cwd = std::env::current_dir().expect("current dir");
        let canonical = canonicalize_path(&cwd).expect("canonicalize current dir");
        let expected = native_path(&std::fs::canonicalize(&cwd).expect("standard canonical current dir"));
        assert_eq!(canonical, expected);
        assert!(!canonical.to_string_lossy().starts_with(r"\\?\"));
    }

    #[test]
    fn powershell_command_uses_utf16le_base64() {
        assert_eq!(encode_powershell_command(""), "");
        assert_eq!(encode_powershell_command("A"), "QQA=");
        assert_eq!(encode_powershell_command("hi"), "aABpAA==");
        assert_eq!(encode_powershell_command("AB"), "QQBCAA==");
        let launch = shell_launch(Path::new(r"\\?\C:\repo"));
        assert_eq!(launch.program, OsString::from("powershell.exe"));
        assert_eq!(launch.cwd, PathBuf::from(r"C:\repo"));
        let arguments: Vec<String> = launch.argument_list.iter().map(|argument| argument.to_string_lossy().into_owned()).collect();
        assert_eq!(&arguments[..4], ["-NoLogo", "-NoProfile", "-NoExit", "-EncodedCommand"]);
        assert_eq!(arguments[4], encode_powershell_command(&format!("{POWERSHELL_SYNC_CWD}\n{POWERSHELL_PROMPT}")));
        assert!(arguments[4].chars().all(|character| character.is_ascii_alphanumeric() || matches!(character, '+' | '/' | '=')));
    }

    #[test]
    fn url_scheme_parsing_rejects_invalid_schemes() {
        assert_eq!(url_scheme("https://example.com/path"), Some("https"));
        assert_eq!(url_scheme("mailto:user@example.com"), Some("mailto"));
        assert_eq!(url_scheme("Git+SSH://example.com"), Some("Git+SSH"));
        assert_eq!(url_scheme("vscode-insiders://x"), Some("vscode-insiders"));
        assert_eq!(url_scheme("custom.scheme:x"), Some("custom.scheme"));
        assert_eq!(url_scheme("1http://example.com"), None);
        assert_eq!(url_scheme("://example.com"), None);
        assert_eq!(url_scheme("http"), None);
        assert_eq!(url_scheme("bad_scheme:x"), None);
        assert_eq!(url_scheme(""), None);
        assert_eq!(url_scheme(":x"), None);
    }

    #[test]
    fn registered_protocol_probe_finds_https() {
        assert!(url_has_application("https://example.com"));
        assert!(!url_has_application("grove-unregistered-protocol://example"));
    }

    #[test]
    fn process_helpers_work_for_current_process() {
        let pid = std::process::id();
        let cwd = process_cwd(pid).expect("current process cwd");
        let expected = canonicalize_path(&std::env::current_dir().expect("current dir")).expect("canonical current dir");
        assert_eq!(cwd, expected);
        assert!(!process_name(pid).expect("current process name").is_empty());
    }

    #[test]
    fn read_only_git_command_arguments_and_environment() {
        let path = Path::new(r"C:\repo");
        let command = read_only_git_command(path);
        let arguments: Vec<String> = command.get_args().map(|argument| argument.to_string_lossy().into_owned()).collect();
        assert!(arguments.iter().any(|argument| argument == "--no-optional-locks"));
        assert!(arguments.windows(2).any(|pair| pair[0] == "-c" && pair[1] == "core.longpaths=true"));
        assert!(arguments.windows(2).any(|pair| pair[0] == "-C" && pair[1] == r"C:\repo"));
        let environment: Vec<(String, Option<String>)> = command
            .get_envs()
            .map(|(key, value)| (key.to_string_lossy().into_owned(), value.map(|value| value.to_string_lossy().into_owned())))
            .collect();
        let get = |name: &str| environment.iter().find(|(key, _)| key.eq_ignore_ascii_case(name)).map(|(_, value)| value.clone());
        assert_eq!(get("GIT_OPTIONAL_LOCKS"), Some(Some("0".to_owned())));
        assert_eq!(get("GIT_TERMINAL_PROMPT"), Some(Some("0".to_owned())));
        assert_eq!(get("GIT_NO_LAZY_FETCH"), Some(Some("1".to_owned())));
        assert_eq!(get("GIT_PAGER"), Some(Some("cat".to_owned())));
        assert_eq!(get("GIT_LITERAL_PATHSPECS"), Some(Some("1".to_owned())));
        assert_eq!(get("LC_ALL"), Some(Some("C".to_owned())));
        assert_eq!(get("GIT_DIR"), Some(None));
    }
}
