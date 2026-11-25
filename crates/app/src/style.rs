//! Design tokens from the Claude Design mockup (`Agent Session Manager.dc.html`).
//!
//! Every hex value here is copied from the mockup so the app can be diffed against it.
//! Colors are exposed as `Hsla` constructors so call sites can stay `.bg(TEXT)`-style.

use gpui_kit::component::ActiveTheme;
use gpui_kit::*;

use crate::model::Kind;

fn hex(v: u32) -> Hsla {
    rgb(v).into()
}

// Text
pub fn text() -> Hsla {
    hex(0x1d1d1f)
}
pub fn text_secondary() -> Hsla {
    hex(0x5c5c61)
}
pub fn muted() -> Hsla {
    hex(0x8a8a90)
}
pub fn muted_light() -> Hsla {
    hex(0x9a9aa0)
}
pub fn label() -> Hsla {
    hex(0x7a7a80)
}
pub fn head_fg() -> Hsla {
    hex(0x6e6e73)
}
pub fn accent() -> Hsla {
    hex(0x2563eb)
}

pub fn conversation_selection() -> Hsla {
    accent().opacity(0.28)
}

// Surfaces & borders
pub fn border() -> Hsla {
    hex(0xdcdce0)
}
pub fn border_soft() -> Hsla {
    hex(0xe3e3e6)
}
pub fn hairline() -> Hsla {
    hex(0xececef)
}
pub fn row_border() -> Hsla {
    hex(0xf0f0f2)
}
pub fn toolbar_bg() -> Hsla {
    hex(0xf9f9fa)
}
pub fn head_bg() -> Hsla {
    hex(0xfafafb)
}
pub fn chrome_bg() -> Hsla {
    hex(0xf3f3f5)
}
pub fn control_border() -> Hsla {
    hex(0xd3d3d8)
}
pub fn control_hover() -> Hsla {
    hex(0xf2f2f4)
}
pub fn hover_bg() -> Hsla {
    hex(0xf3f5f9)
}
pub fn segment_bg() -> Hsla {
    hex(0xececef)
}

// Conversation
pub fn user_bg() -> Hsla {
    hex(0xf1f4fa)
}
pub fn user_border() -> Hsla {
    hex(0xe3e8f2)
}
pub fn user_time() -> Hsla {
    hex(0x7a8aa8)
}
pub fn asst_text() -> Hsla {
    hex(0x2b2b2e)
}
pub fn tool_name() -> Hsla {
    hex(0x6d4fc2)
}
pub fn expanded_bg() -> Hsla {
    hex(0xfbfbfc)
}
pub fn row_hover() -> Hsla {
    hex(0xf7f7f8)
}
pub fn white() -> Hsla {
    hex(0xffffff)
}
/// The `·` between the session id, project and branch in the detail header.
pub fn dot_sep() -> Hsla {
    hex(0xc4c4c8)
}

// Turn cards (M4 mockups 1–4: `project/{Main,Expanded,Search,Special}.dc.html`)
pub fn conversation_bg() -> Hsla {
    hex(0xf3f3f5)
}
pub fn card_border() -> Hsla {
    hex(0xe3e3e6)
}
/// Between a card's head and its steps or reply.
pub fn step_border() -> Hsla {
    hex(0xf0f0f2)
}
/// Between two step rows.
pub fn step_sep() -> Hsla {
    hex(0xf4f4f6)
}
/// Top edge of an open step's input / output box.
pub fn expanded_border() -> Hsla {
    hex(0xf2f2f4)
}
/// The prompt block of an AUTO card (a turn's is `user_bg`).
pub fn auto_bg() -> Hsla {
    hex(0xf6f6f8)
}
/// The step a tick click opened, and its box.
pub fn lit_bg() -> Hsla {
    hex(0xeaf1fe)
}
pub fn lit_box_bg() -> Hsla {
    hex(0xf5f8fe)
}
/// Status lamps: ended with a reply / interrupted or API error / no reply.
pub fn turn_ok() -> Hsla {
    hex(0x16a34a)
}
pub fn turn_err() -> Hsla {
    hex(0xdc2626)
}
pub fn turn_off() -> Hsla {
    hex(0xc4c4c8)
}
/// Text of errors: `1 error`, `interrupted`, a failed tool's result and output.
pub fn error_text() -> Hsla {
    hex(0xc81e1e)
}
pub fn api_error_fg() -> Hsla {
    hex(0xb91c1c)
}
pub fn api_error_bg() -> Hsla {
    hex(0xfef2f2)
}
pub fn api_error_border() -> Hsla {
    hex(0xfbd5d5)
}
/// A tool call's tick (a failed one is `turn_err`); process text is a `muted` dot.
pub fn tick() -> Hsla {
    hex(0xb4b4bb)
}
/// Ring of a thinking's hollow tick.
pub fn tick_thinking() -> Hsla {
    hex(0xa8a8b0)
}
/// The lines either side of `context compacted`.
pub fn compact_rule() -> Hsla {
    hex(0xd6d6db)
}
/// A fenced code block in a prompt, process text or reply (mockup 2's `.block`), framed in
/// `hairline`.
pub fn code_block_bg() -> Hsla {
    hex(0xf7f7f9)
}
/// Under inline code (mockup 2's `.ic`).
pub fn inline_code_bg() -> Hsla {
    hex(0xededf0)
}

// Search (not in the mockup): hits are marked like a text marker, the hit the detail panel is
// parked on gets the stronger one; toggled toolbar buttons carry the accent. Hit badges and the
// rings of ticks with hits use the same two colors.
pub fn hit_bg() -> Hsla {
    hex(0xfde68a)
}
pub fn hit_current_bg() -> Hsla {
    hex(0xfdba74)
}
pub fn hit_highlight() -> HighlightStyle {
    HighlightStyle { background_color: Some(hit_bg()), color: Some(text()), ..Default::default() }
}
pub fn hit_current_highlight() -> HighlightStyle {
    HighlightStyle { background_color: Some(hit_current_bg()), color: Some(text()), ..Default::default() }
}
pub fn toggle_on_bg() -> Hsla {
    hex(0xe3ecfb)
}
pub fn toggle_on_fg() -> Hsla {
    hex(0x1d4fb8)
}

/// Monospace font family (the theme picks `Menlo` on macOS and falls back if missing).
pub fn mono(cx: &App) -> SharedString {
    cx.theme().mono_font_family.clone()
}

/// The UI font, for text inside a monospace row (thinking rows, links in mono lines).
pub fn sans(cx: &App) -> SharedString {
    cx.theme().font_family.clone()
}

/// Kind badge: 9px uppercase mono, filled for SDK / BG, outlined for History.
pub fn kind_badge(kind: Kind, cx: &App) -> Option<AnyElement> {
    let (label, bg, fg, outlined) = match kind {
        Kind::Cli => return None,
        Kind::Sdk => ("SDK", hex(0xe3ecfb), hex(0x1d4fb8), false),
        Kind::Background => ("BG", hex(0xececef), hex(0x5c5c61), false),
        Kind::History => ("HIST", white(), muted_light(), true),
        // Codex's own kinds: SUB and EXEC fit the Kind column, APP and OTH say the rest
        Kind::Subagent => ("SUB", hex(0xf1eafb), hex(0x6b3fb3), false),
        Kind::Exec => ("EXEC", hex(0xe6f4ea), hex(0x1f7a3a), false),
        Kind::AppServer => ("APP", hex(0xfdf0e1), hex(0x9a5b0f), false),
        Kind::Other => ("OTH", hex(0xececef), hex(0x5c5c61), false),
    };
    Some(badge(label, bg, fg, outlined, cx))
}

/// The mark of a Codex session before its title (Claude's carry none, the table's default):
/// black on white like Codex's own mark, so it reads apart from the Kind badges.
pub fn codex_badge(cx: &App) -> AnyElement {
    badge("CODEX", hex(0x1f1f23), white(), false, cx)
}

/// The mark of an Antigravity CLI (`agy`) conversation before its title: white on navy, apart
/// from Codex's black and from the Kind badges.
pub fn agy_badge(cx: &App) -> AnyElement {
    badge("AGY", hex(0x1e3a8a), white(), false, cx)
}

/// The mark of a thread Codex archived, next to its source: outlined, apart from Kind.
pub fn archived_badge(cx: &App) -> AnyElement {
    badge("ARCHIVED", white(), hex(0x8a6d1c), true, cx)
}

/// The status bar's note that a source's records (Codex's, Antigravity's) were not all read.
pub fn source_notice() -> Hsla {
    hex(0xa16207)
}

fn badge(label: &'static str, bg: Hsla, fg: Hsla, outlined: bool, cx: &App) -> AnyElement {
    div()
        .flex_none()
        .font_family(mono(cx))
        .text_size(px(9.))
        .font_weight(FontWeight::SEMIBOLD)
        .line_height(px(14.))
        .h(px(14.))
        .px(px(4.))
        .rounded(px(3.))
        .bg(bg)
        .text_color(fg)
        .when(outlined, |el| el.border_1().border_color(hairline()))
        .child(label)
        .into_any_element()
}

/// Install the mockup palette into the gpui-kit theme. Must run after `gpui_kit::init`.
pub fn install_theme(cx: &mut App) {
    use gpui_kit::component::{Theme, ThemeTokens};

    {
        let theme = Theme::global_mut(cx);
        theme.font_size = px(12.);
        theme.mono_font_size = px(11.);
        theme.radius = px(5.);
        theme.radius_lg = px(6.);
        // Notices stay up for seconds: at the top right they covered the toolbar's right end,
        // the Usage view's Sessions card `↗` and the detail panel's buttons, all likely the next
        // click. Bottom right, above the status bar, they sit on content.
        theme.notification.placement = Anchor::BottomRight;
        theme.notification.margins.bottom = px(STATUS_BAR_H + 12.);

        let transparent = theme.transparent;
        let c = &mut theme.colors;
        c.background = white();
        c.foreground = text();
        c.border = border();
        c.muted_foreground = muted();
        c.popover = white();
        c.popover_foreground = text();
        c.accent = accent();
        c.accent_foreground = white();
        // Selection is painted as an overlay above the cells, so it must stay translucent
        // (accent at 16% over white ≈ the mockup's #dde8fa).
        c.list_active = accent().opacity(0.16);
        c.list_active_border = transparent;
        c.list_hover = hover_bg();
        c.table = white();
        c.table_even = white();
        c.table_head = head_bg();
        c.table_head_foreground = head_fg();
        c.table_active = accent().opacity(0.16);
        c.table_active_border = transparent;
        c.table_hover = hover_bg();
        c.table_row_border = row_border();
        c.status_bar = chrome_bg();
        c.status_bar_border = border();
        c.title_bar = chrome_bg();
        c.title_bar_border = border();
        c.tab_bar_segmented = segment_bg();
        c.tab_active = white();
        c.tab_active_foreground = text();
        c.tab_foreground = head_fg();
        c.input = control_border();
        c.ring = accent();
        theme.tokens = ThemeTokens::from(&theme.colors);
    }
    Theme::sync_base(cx);
}

/// The status bar's height.
pub const STATUS_BAR_H: f32 = 22.;

/// `FluentBuilder` re-export so callers only need `use crate::style::*`.
pub use gpui_kit::prelude::FluentBuilder;

pub fn favorite() -> gpui_kit::Hsla { gpui_kit::rgb(0xb58116).into() }

/// A turn card's note that the prompt cache was lost and written again.
pub fn cache_note() -> gpui_kit::Hsla { gpui_kit::rgb(0xa16207).into() }

/// Cost tab: a model that would cost more / less than the one the session ran on.
pub fn cost_up() -> Hsla {
    hex(0xc2410c)
}
pub fn cost_down() -> Hsla {
    hex(0x15803d)
}

/// Usage view: the chart's model colors by `usage::model_slot` (Opus 5.5, Sonnet 5.5, Fable 5.2,
/// Haiku 5.5, earlier models), also the swatches of the legend and the model table.
pub fn model_color(slot: usize) -> Hsla {
    const COLORS: [u32; 7] = [0x2a78d6, 0xeb6834, 0x1baf7a, 0xeda100, 0xa3a3ab, 0x8b5bc8, 0x626977];
    hex(COLORS[slot % COLORS.len()])
}
/// Usage view, "Where the money goes": a kind of token.
pub fn token_cache_read() -> Hsla {
    hex(0x6250d6)
}
pub fn token_cache_write() -> Hsla {
    hex(0xe87ba4)
}
pub fn token_output() -> Hsla {
    hex(0x008300)
}
pub fn token_input() -> Hsla {
    hex(0xb8b8be)
}
pub fn token_web_search() -> Hsla {
    hex(0x0e7490)
}
/// Usage view's chart: the dashed box of the day before behind an hour's bar.
pub fn chart_ghost() -> Hsla {
    hex(0xa9a9b0)
}
/// Usage view's chart: the axis under the bars (the grid lines are `row_border`).
pub fn chart_axis() -> Hsla {
    hex(0xd8d8dd)
}
/// Usage view's chart: the label of a Saturday or Sunday.
pub fn chart_weekend() -> Hsla {
    hex(0xb0b0b6)
}
/// Usage view's chart: the dashed 7-day moving average, dark so it reads over every model color.
pub fn chart_average() -> Hsla {
    text().opacity(0.75)
}
/// Usage view: a project's share bar on its track (`row_border`).
pub fn share_bar() -> Hsla {
    hex(0x9a9ca6)
}
/// Usage view: a card's note that some calls have no price.
pub fn warn() -> Hsla {
    hex(0xa16207)
}
