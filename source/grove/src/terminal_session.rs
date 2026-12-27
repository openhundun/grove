//! Workspace-owned PTYs with stable identities and cached automatic titles.
use crate::settings::Typography;
use ely_core::forms::TextInput;
use ely_terminal::Launch;
use ely_terminal::Terminal;
use gpui_kit::*;
use std::path::Path;
use std::path::PathBuf;

pub struct Session {
    pub id: usize,
    pub launch_cwd: PathBuf,
    pub terminal: Option<Entity<Terminal>>,
    pub error: Option<String>,
    pub subscription: Option<Subscription>,
    pub process_task: Option<Task<()>>,
    pub rename_input: Option<Entity<TextInput>>,
    pub rename_subscription: Option<Subscription>,
    pub rename_return_focus: Option<FocusHandle>,
    title: SessionTitle,
}

struct SessionTitle {
    shell: String,
    custom: Option<SharedString>,
    osc: Option<SharedString>,
}

impl SessionTitle {
    fn new(shell: String) -> Self {
        Self { shell, custom: None, osc: None }
    }

    fn display(&self) -> &str {
        self.custom.as_deref().or(self.osc.as_deref()).unwrap_or(&self.shell)
    }
}

impl Session {
    pub fn display_title(&self) -> &str {
        self.title.display()
    }

    pub fn has_custom_title(&self) -> bool {
        self.title.custom.is_some()
    }

    pub fn rename(&mut self, name: &str) -> bool {
        let name = name.trim();
        if name.is_empty() {
            return false;
        }
        self.title.custom = Some(name.to_owned().into());
        true
    }

    pub fn reset_title(&mut self) {
        self.title.custom = None;
    }

    pub fn observe_title(&mut self, title: Option<SharedString>, _cx: &App) -> bool {
        let previous = self.display_title().to_owned();
        self.title.osc = title.map(normalize_program_title);
        previous != self.display_title()
    }

    /// Called by the session's cancellable timer and title events, never by rendering.
    pub fn poll_process(&mut self, _cx: &App) -> bool {
        false
    }

    pub fn is_live(&self, cx: &App) -> bool {
        self.terminal.as_ref().is_some_and(|terminal| terminal.read(cx).exit_status().is_none())
    }

    /// Unsubscribe and cancel metadata collection before stopping the PTY.
    pub fn dispose(&mut self, cx: &mut App) {
        self.subscription = None;
        self.process_task = None;
        self.rename_subscription = None;
        self.rename_input = None;
        self.rename_return_focus = None;
        if let Some(terminal) = self.terminal.take() {
            terminal.update(cx, |terminal, _| terminal.shutdown());
        }
    }

    pub fn spawn(id: usize, cwd: PathBuf, typography: &Typography, cx: &mut App) -> Self {
        let config = grove_platform::shell_launch(&cwd);
        let shell = Path::new(&config.program)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| "Shell".into());
        let mut session = Self {
            id,
            launch_cwd: cwd,
            terminal: None,
            error: None,
            subscription: None,
            process_task: None,
            rename_input: None,
            rename_subscription: None,
            rename_return_focus: None,
            title: SessionTitle::new(shell),
        };
        let program = match config.program.into_string() {
            Ok(program) => program,
            Err(_) => {
                session.error = Some("Shell path is not valid UTF-8".into());
                return session;
            }
        };
        let argument_list = match config.argument_list.into_iter().map(|argument| argument.into_string()).collect::<Result<Vec<_>, _>>() {
            Ok(argument_list) => argument_list,
            Err(_) => {
                session.error = Some("Shell argument is not valid UTF-8".into());
                return session;
            }
        };
        let launch = Launch { cwd: Some(config.cwd), program: Some((program, argument_list)), env: Vec::new() };
        let spawn_error = std::rc::Rc::new(std::cell::RefCell::new(None));
        let error_slot = spawn_error.clone();
        let terminal = cx.new(|cx| match Terminal::spawn(launch, cx) {
            Ok(terminal) => terminal,
            Err(reason) => {
                *error_slot.borrow_mut() = Some(format!("Unable to start terminal: {reason:#}"));
                Terminal::replay(b"Unable to start terminal", 80, 24, cx)
            }
        });
        if let Some(reason) = spawn_error.borrow_mut().take() {
            session.error = Some(reason);
            return session;
        }
        terminal.update(cx, |terminal, cx| {
            terminal.set_typography(
                typography.font_family.clone(),
                typography.font_size,
                FontWeight(typography.font_weight as f32),
                typography.leading(),
                cx,
            )
        });
        session.terminal = Some(terminal);
        let title = session.terminal.as_ref().and_then(|terminal| terminal.read(cx).program_title().cloned());
        session.observe_title(title, cx);
        session
    }
}

#[cfg(target_os = "windows")]
fn normalize_program_title(title: SharedString) -> SharedString {
    let text: &str = title.as_ref();
    if text.to_ascii_lowercase().ends_with(".exe") {
        if let Some((_, name)) = text.rsplit_once('\\') {
            if !name.is_empty() {
                return name.to_owned().into();
            }
        }
    }
    title
}

#[cfg(not(target_os = "windows"))]
fn normalize_program_title(title: SharedString) -> SharedString {
    title
}

#[cfg(test)]
mod tests {
    use super::SessionTitle;

    #[test]
    fn custom_title_wins_over_program_title_and_reset_restores_it() {
        let mut title = SessionTitle::new("zsh".into());
        assert_eq!(title.display(), "zsh");
        title.osc = Some("workspace".into());
        assert_eq!(title.display(), "workspace");
        title.custom = Some("my shell".into());
        title.osc = Some("updated build".into());
        assert_eq!(title.display(), "my shell");
        title.custom = None;
        assert_eq!(title.display(), "updated build");
        title.osc = None;
        assert_eq!(title.display(), "zsh");
    }
}
