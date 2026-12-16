use gpui::{AnyElement, Context, Hsla, InteractiveElement, IntoElement, MouseButton, ParentElement, Pixels, SharedString, Styled, div, prelude::*};

use super::{
    decor::{Blame, GitMark},
    state::{CodeEditor, LineNumbers},
};
use crate::{
    primitives::{Disclosure, Icon, Severity},
    theme::{ActiveTheme, IconSize},
};

/// Widest author name the attribution column keeps, in character cells.
const BLAME_MAX_AUTHOR: usize = 24;

/// What a gutter cell shows beside a row.
pub(crate) enum Cell {
    Line(usize),
    /// A removed line of a diff.
    Removed,
    Blank,
}

impl CodeEditor {
    /// Columns the gutter spans: attribution when shown, the breakpoint slot, the number, the fold chevron and the git bar.
    pub(crate) fn gutter_columns(&self) -> usize {
        let blame = self.blame_columns();
        if blame > 0 {
            let digits = self.digits();
            let chevron = if self.frame.folds.is_empty() { 0 } else { 2 };
            return blame + 1 + digits + 1 + chevron;
        }
        let base = match self.options.numbers {
            LineNumbers::Hidden => 5,
            _ => self.digits() + 6,
        };
        let hidden_breakpoint = if self.options.read_only { 2 } else { 0 };
        base.saturating_sub(hidden_breakpoint)
    }

    /// Columns attribution takes: the longest author, one space and the date; none without blame.
    fn blame_columns(&self) -> usize {
        let author = self.blame_author_columns();
        if author == 0 {
            return 0;
        }
        let date = self.blame_date_columns();
        author + if date > 0 { 1 + date } else { 0 }
    }

    /// Cells the author column holds: the longest actual name, so names are never clipped short.
    fn blame_author_columns(&self) -> usize {
        self.marks.blame.iter().flatten().map(|blame| display_width(&blame.author)).max().unwrap_or(0).min(BLAME_MAX_AUTHOR)
    }

    /// Cells the date column holds; zero when no line carries a date.
    fn blame_date_columns(&self) -> usize {
        self.marks
            .blame
            .iter()
            .flatten()
            .filter_map(|blame| blame.date.as_ref())
            .map(|date| display_width(date))
            .max()
            .unwrap_or(0)
    }

    /// One line's attribution, when the owner provided it.
    fn blame_label(&self, line: usize) -> Option<&Blame> {
        self.marks.blame.get(line).and_then(Option::as_ref)
    }

    /// Columns the numbers take: none when hidden.
    fn digits(&self) -> usize {
        match self.options.numbers {
            LineNumbers::Hidden => 0,
            _ => self.buffer.lines().to_string().len().max(2),
        }
    }

    fn number(&self, line: usize) -> SharedString {
        let current = self.buffer.line_of(self.primary().head);
        match self.options.numbers {
            LineNumbers::Hidden => SharedString::default(),
            LineNumbers::Relative if line != current => line.abs_diff(current).to_string().into(),
            _ => (line + 1).to_string().into(),
        }
    }

    /// The worst problem on a line, if any.
    fn worst(&self, line: usize) -> Option<Severity> {
        let range = self.buffer.line_range(line);
        self.marks
            .diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.range.start <= range.end && range.start <= diagnostic.range.end)
            .map(|diagnostic| diagnostic.severity)
            .max_by_key(|severity| match severity {
                Severity::Danger => 3,
                Severity::Warning => 2,
                Severity::Info => 1,
                Severity::Success => 0,
            })
    }

    fn git_color(&self, line: usize, cx: &Context<Self>) -> Option<Hsla> {
        let colors = &cx.theme().colors;
        let added = self.marks.hunks.iter().any(|hunk| (hunk.line..hunk.line + hunk.added).contains(&line));
        if added {
            return Some(colors.success);
        }
        self.marks.git.iter().find(|(at, _)| *at == line).map(|(_, mark)| match mark {
            GitMark::Added => colors.success,
            GitMark::Modified => colors.info,
            GitMark::Deleted => colors.danger,
        })
    }

    /// The owner's bar on a line: the first span reaching it.
    pub(crate) fn bar(&self, line: usize) -> Option<Hsla> {
        let range = self.buffer.line_range(line);
        (self.marks.bars.iter()).find(|(span, _)| span.start <= range.end && range.start <= span.end).map(|(_, color)| *color)
    }

    /// The gutter cell for a row.
    pub(crate) fn gutter(&self, cell: Cell, row: usize, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let colors = theme.colors.clone();
        let advance = self.frame.advance;
        let digits = self.digits();
        let blame_columns = self.blame_columns();
        let frame = || div().flex_none().h_full().flex().items_center().justify_center();
        let base = div()
            .id(("gutter", row))
            .flex_none()
            .w(advance * self.gutter_columns() as f32)
            .h_full()
            .flex()
            .items_center()
            .text_color(colors.fg_subtle);
        let line = match cell {
            Cell::Line(line) => line,
            Cell::Removed => {
                let mut removed = base.bg(colors.danger.opacity(0.08));
                if blame_columns > 0 {
                    removed = removed.child(div().flex_none().w(advance * (blame_columns + 1) as f32));
                } else if !self.options.read_only {
                    removed = removed.child(frame().w(advance * 2.0));
                }
                return removed
                    .child(div().w(advance * digits.max(1) as f32).text_right().text_color(colors.danger).child("−"))
                    .into_any_element();
            }
            Cell::Blank => return base.into_any_element(),
        };
        let current = self.buffer.line_of(self.primary().head) == line;
        let opens = self.frame.folds.iter().any(|(header, _)| *header == line);
        let folded = self.folded.contains(&line);
        let chevron = opens.then(|| Disclosure::new(("fold", line), !folded).into_any_element());
        let entity = cx.entity();
        let toggle = entity.clone();
        let git = self.git_color(line, cx).or_else(|| self.bar(line));
        let number = self.number(line);
        let shown = number.clone();
        let fold_slot = move |width: Pixels| {
            frame()
                .id(("chevron", line))
                .w(width)
                .when(opens, |slot| {
                    slot.cursor_pointer().on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        window.prevent_default();
                        toggle.update(cx, |editor, cx| editor.toggle_fold(line, cx));
                    })
                })
                .children(chevron)
        };
        if blame_columns > 0 {
            let author_columns = self.blame_author_columns();
            let date_columns = self.blame_date_columns();
            let blame_width = advance * blame_columns as f32;
            let label = self.blame_label(line);
            let author = div()
                .flex_none()
                .w(advance * author_columns as f32)
                .overflow_hidden()
                .whitespace_nowrap()
                .text_color(colors.fg_subtle)
                .children(label.map(|blame| fit_cells(&blame.author, author_columns)));
            let date = (date_columns > 0).then(|| {
                div()
                    .flex_none()
                    .h_full()
                    .w(advance * date_columns as f32)
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_color(colors.fg_subtle)
                    .children(label.and_then(|blame| blame.date.as_ref()).map(|date| fit_cells(date, date_columns)))
            });
            let attribution = div()
                .flex_none()
                .h_full()
                .w(blame_width)
                .flex()
                .items_center()
                .overflow_hidden()
                .child(author)
                .children((date_columns > 0).then(|| div().flex_none().w(advance)))
                .children(date);
            let mut gutter = base.child(attribution).child(div().flex_none().w(advance));
            if digits > 0 {
                gutter = gutter.child(
                    div()
                        .debug_selector(move || format!("editor-number-{row}-{shown}"))
                        .flex_none()
                        .w(advance * digits as f32)
                        .text_right()
                        .whitespace_nowrap()
                        .when(current, |number| number.text_color(colors.fg))
                        .child(number),
                );
            }
            return gutter
                .child(div().flex_none().w(advance))
                .children((!self.frame.folds.is_empty()).then(|| fold_slot(advance * 2.0)))
                .child(div().flex_none().w_0p5().h_full().when_some(git, |bar, color| bar.bg(color)))
                .into_any_element();
        }
        let breakpoint = self.marks.breakpoints.contains(&line);
        let slot = match (breakpoint, self.worst(line)) {
            (true, _) => div().size(advance * 1.1).rounded_full().bg(colors.danger).into_any_element(),
            (false, Some(severity)) => Icon::new(severity.icon()).size(IconSize::Xs).color(severity.color(&colors)).into_any_element(),
            (false, None) => div().into_any_element(),
        };
        let mut gutter = base;
        if !self.options.read_only {
            gutter = gutter.child(
                frame()
                    .id(("breakpoint", line))
                    .w(advance * 2.0)
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        window.prevent_default();
                        entity.update(cx, |editor, cx| editor.toggle_breakpoint(line, cx));
                    })
                    .child(slot),
            );
        }
        gutter
            .when(digits > 0, |gutter| {
                gutter.child(
                    div()
                        .debug_selector(move || format!("editor-number-{row}-{shown}"))
                        .w(advance * digits as f32)
                        .text_right()
                        // Snapped to device pixels, the box can run short.
                        .whitespace_nowrap()
                        .when(current, |number| number.text_color(colors.fg))
                        .child(number),
                )
            })
            .child(fold_slot(advance * 2.0))
            .child(div().flex_none().w_0p5().h_full().when_some(git, |bar, color| bar.bg(color)))
            .into_any_element()
    }
}

/// Cells a character occupies in the code font: East Asian wide characters take two.
fn char_cells(character: char) -> usize {
    let code = character as u32;
    let wide = matches!(
        code,
        0x1100..=0x115f
            | 0x2e80..=0xa4cf
            | 0xac00..=0xd7a3
            | 0xf900..=0xfaff
            | 0xfe10..=0xfe19
            | 0xfe30..=0xfe6f
            | 0xff00..=0xff60
            | 0xffe0..=0xffe6
            | 0x1f300..=0x1faff
            | 0x20000..=0x3fffd
    );
    if wide { 2 } else { 1 }
}

/// Cells a string occupies in the code font.
fn display_width(text: &str) -> usize {
    text.chars().map(char_cells).sum()
}

/// `text` cut to at most `cells` cells, its tail replaced by an ellipsis when it does not fit.
fn fit_cells(text: &str, cells: usize) -> SharedString {
    if display_width(text) <= cells {
        return text.into();
    }
    let mut fitted = String::new();
    let mut used = 0;
    for character in text.chars() {
        let width = char_cells(character);
        if used + width + 1 > cells {
            break;
        }
        fitted.push(character);
        used += width;
    }
    fitted.push('…');
    fitted.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_characters_take_two_cells_and_names_cut_before_the_ellipsis() {
        assert_eq!(display_width("openhundun-admin"), 16);
        assert_eq!(display_width("开源混沌"), 8);
        assert_eq!(display_width("混沌 admin"), 10);
        assert_eq!(fit_cells("openhundun-admin", 16), "openhundun-admin");
        assert_eq!(fit_cells("openhundun-admin", 12), "openhundun-…");
        assert_eq!(fit_cells("开源混沌", 8), "开源混沌");
        assert_eq!(fit_cells("开源混沌", 5), "开源…");
    }
}
