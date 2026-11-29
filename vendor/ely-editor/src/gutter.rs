use super::decor::GitMark;
use super::state::CodeEditor;
use super::state::LineNumbers;
use crate::primitives::Icon;
use crate::primitives::IconName;
use crate::primitives::Severity;
use crate::theme::ActiveTheme;
use crate::theme::IconSize;
use gpui::AnyElement;
use gpui::Context;
use gpui::Hsla;
use gpui::InteractiveElement;
use gpui::IntoElement;
use gpui::MouseButton;
use gpui::ParentElement;
use gpui::SharedString;
use gpui::Styled;
use gpui::Transformation;
use gpui::div;
use gpui::prelude::*;
use gpui::px;
use gpui::radians;
use gpui::svg;
use std::f32::consts::FRAC_PI_2;

/// What a gutter cell shows beside a row.
pub(crate) enum Cell {
    Line(usize),
    /// A removed line of a diff.
    Removed,
    Blank,
}

/// Minimum attribution width, enough for `yyyy-MM-dd` plus a short name.
const BLAME_MIN_COLUMNS: usize = 16;

impl CodeEditor {
    /// Columns the gutter spans: attribution, a breakpoint slot, the number, a fold chevron and the git bar.
    pub(crate) fn gutter_columns(&self) -> usize {
        if self.blame_columns() > 0 {
            // Attribution, one space, the number, one space and the fold control. The editor adds
            // the final one-space gap between gutter and code, so no slack may remain inside here.
            return self.blame_columns() + 1 + self.digits() + 1 + 1;
        }
        let numbers = match self.options.numbers {
            LineNumbers::Hidden => 5,
            _ => self.digits() + 6,
        };
        numbers + self.blame_columns()
    }

    /// Columns attribution takes; none unless the owner set blame labels. The width follows the
    /// longest actual label so dates and names are never clipped, and every cell ends on the same
    /// right edge so the following one-space gap stays visually equal on every row.
    fn blame_columns(&self) -> usize {
        if self.marks.blame.is_empty() {
            return 0;
        }
        self.marks.blame.iter().flatten().map(|label| label.chars().count()).max().unwrap_or(0).max(BLAME_MIN_COLUMNS).min(48)
    }

    /// One line's attribution, when the owner provided it.
    fn blame_label(&self, line: usize) -> Option<SharedString> {
        self.marks.blame.get(line).cloned().flatten()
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

    /// The gutter cell for a row.
    pub(crate) fn gutter(&self, cell: Cell, row: usize, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let colors = theme.colors.clone();
        let advance = self.frame.advance;
        let digits = self.digits();
        let frame = || div().flex_none().h_full().flex().items_center().justify_center();
        let base = div()
            .id(("gutter", row))
            .flex_none()
            .w(advance * self.gutter_columns() as f32)
            .h_full()
            .flex()
            .items_center()
            .bg(colors.sunken)
            .text_color(colors.fg_subtle);
        let line = match cell {
            Cell::Line(line) => line,
            Cell::Removed => {
                return base
                    .bg(colors.danger.opacity(0.08))
                    .child(frame().w(advance * 2.0))
                    .child(div().w(advance * digits.max(1) as f32).text_right().text_color(colors.danger).child("−"))
                    .into_any_element();
            }
            Cell::Blank => return base.into_any_element(),
        };
        let current = self.buffer.line_of(self.primary().head) == line;
        let breakpoint = self.marks.breakpoints.contains(&line);
        let blame = self.blame_columns().gt(&0).then(|| {
            div()
                .flex_none()
                .h_full()
                .w(advance * self.blame_columns() as f32)
                .pl(advance)
                .pr(advance)
                .overflow_hidden()
                .whitespace_nowrap()
                .text_color(colors.fg_subtle)
                .children(self.blame_label(line))
        });
        let slot = match (breakpoint, self.worst(line)) {
            (true, _) => div().size(advance * 1.1).rounded_full().bg(colors.danger).into_any_element(),
            (false, Some(severity)) => Icon::new(severity.icon()).size(IconSize::Xs).color(severity.color(&colors)).into_any_element(),
            (false, None) => div().into_any_element(),
        };
        let opens = self.frame.folds.iter().any(|(header, _)| *header == line);
        let folded = self.folded.contains(&line);
        // In the blame layout the fold control owns exactly one digit, so its glyph must fit there.
        let chevron_size = if self.blame_columns() > 0 { advance } else { px(10.) };
        let chevron = opens.then(|| {
            svg()
                .data(IconName::ChevronRight.svg())
                .size(chevron_size)
                .flex_none()
                .text_color(colors.fg_subtle)
                .when(!folded, |chevron| chevron.with_transformation(Transformation::rotate(radians(FRAC_PI_2))))
                .into_any_element()
        });
        let entity = cx.entity();
        let toggle = entity.clone();
        let git = self.git_color(line, cx);
        let number = self.number(line);
        if self.blame_columns() > 0 {
            let blame_width = advance * self.blame_columns() as f32;
            let blame = blame.map(|blame| blame.w(blame_width).pl_0().pr_0().text_right());
            let chevron_slot = frame()
                .id(("chevron", line))
                .w(advance)
                .justify_center()
                .when(opens, |slot| {
                    let toggle = entity.clone();
                    slot.cursor_pointer().on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        window.prevent_default();
                        toggle.update(cx, |editor, cx| editor.toggle_fold(line, cx));
                    })
                })
                .children(chevron);
            return base
                .children(blame)
                .child(div().flex_none().w(advance))
                .child(
                    div()
                        .flex_none()
                        .w(advance * self.digits() as f32)
                        .text_right()
                        .whitespace_nowrap()
                        .when(current, |number| number.text_color(colors.fg))
                        .child(number),
                )
                .child(div().flex_none().w(advance))
                .child(chevron_slot)
                .child(div().flex_none().w_0p5().h_full().when_some(git, |bar, color| bar.bg(color)))
                .into_any_element();
        }
        base.children(blame)
            .child(
                frame()
                    .id(("breakpoint", line))
                    .w(advance * 2.0)
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        window.prevent_default();
                        entity.update(cx, |editor, cx| editor.toggle_breakpoint(line, cx));
                    })
                    .child(slot),
            )
            .when(digits > 0, |gutter| {
                gutter.child(
                    div()
                        .w(advance * digits as f32)
                        .text_right()
                        // Snapped to device pixels, the box can run short.
                        .whitespace_nowrap()
                        .when(current, |number| number.text_color(colors.fg))
                        .child(number),
                )
            })
            .child(
                frame()
                    .id(("chevron", line))
                    .w(advance * 2.0)
                    .when(opens, |slot| {
                        slot.cursor_pointer().on_mouse_down(MouseButton::Left, move |_, window, cx| {
                            window.prevent_default();
                            toggle.update(cx, |editor, cx| editor.toggle_fold(line, cx));
                        })
                    })
                    .children(chevron),
            )
            .child(div().flex_none().w_0p5().h_full().when_some(git, |bar, color| bar.bg(color)))
            .into_any_element()
    }
}
