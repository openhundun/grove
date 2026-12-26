//! Shared density scale for Grove's interface: one hairline rule, a 4 px spacing grid and the
//! row, chrome, icon and radius sizes derived from it.

/// Every border, separator, tree guide and splitter line is one hairline.
pub const HAIRLINE: f32 = 1.0;

/// Spacing grid: one step is four hairlines, matching Ely's quarter-rem at a 16 px root.
pub const SPACE_0_5: f32 = 2.0;
pub const SPACE_1: f32 = 4.0;
pub const SPACE_1_5: f32 = 6.0;
pub const SPACE_2: f32 = 8.0;
pub const SPACE_3: f32 = 12.0;
pub const SPACE_4: f32 = 16.0;
pub const SPACE_5: f32 = 20.0;
pub const SPACE_6: f32 = 24.0;
pub const SPACE_8: f32 = 32.0;

/// Dense list row height (Ely Compact is 20 px for the smallest control).
pub const ROW: f32 = SPACE_5;
/// Shared strip for the title bar, rail, panel headers, search bars and status bar.
pub const CHROME: f32 = 28.0;

/// Inline icons and the rail's larger glyph.
pub const ICON_SM: f32 = 12.0;
pub const ICON_MD: f32 = 16.0;

/// Corner radii matching Ely `Radius` at `radius_scale = 0.5` (Md, Lg, Xl).
pub const RADIUS_SM: f32 = 3.0;
pub const RADIUS_MD: f32 = 4.0;
pub const RADIUS_LG: f32 = 6.0;

/// Status dots beside workspace tabs and notices.
pub const DOT: f32 = 6.0;

/// Accent bar on the left edge of a selected row.
pub const SELECTION_BAR: f32 = 2.0;

/// A splitter's grab strip: one grid step plus the hairline on each side.
pub const SPLITTER_HIT: f32 = SPACE_1 * 2.0 + HAIRLINE;
pub const SPLITTER_GUTTER: f32 = SPACE_1;

/// Accent wash shown behind a hovered or dragged splitter.
pub const SPLITTER_GLOW: u32 = 0x0071e318;

/// Minimum leading for list text so glyph descenders are never clipped.
pub const LEADING_MIN: f32 = 1.25;

/// Commit author avatar slot, matching Ely's compact `AvatarSize::Xxs`.
pub const AVATAR: f32 = ICON_MD;
