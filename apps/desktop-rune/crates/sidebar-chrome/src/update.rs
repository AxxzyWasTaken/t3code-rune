//! Updating the app itself: a line above the footer while there is a new version, and a small
//! button to look for one otherwise. `desktop` knows about updates and puts an [`AppUpdate`] in
//! the app; without one there is neither.

use rune::{El, LiveRegion, Side, el, row, text};
use t3_core::{App, Command};
use t3_ui::{Button, ButtonKind, ButtonSize, Icon, font, icon, motion};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum UpdateStage {
    /// Up to date. A press looks for one.
    Idle,
    Checking,
    Available,
    /// From 0 to 1.
    Downloading(f32),
    /// Downloaded. A press installs it.
    Ready,
}

/// `app.insert(AppUpdate { .. })` once in `register`, then change it with `get_mut`.
pub struct AppUpdate {
    pub stage: UpdateStage,
    /// What the line says: "Restart to update".
    pub label: String,
    /// The last download or install did not work. `tooltip` says why.
    pub failed: bool,
    /// What a press does, or how far it is: "Download version 1.4".
    pub tooltip: String,
    pub press: Command,
    /// A title and text shown above the footer until fixed, such as an Intel build on an Apple
    /// chip.
    pub warning: Option<(String, String)>,
}

/// What the line above the footer shows instead of the app's own update, while it has something.
/// `update-everything` puts it in the app.
pub struct UpdateLine(pub fn(&App) -> Option<El>);

/// What there is to update, for above the footer's buttons.
pub fn line(app: &App) -> Option<El> {
    let own = || {
        let update = app.try_get::<AppUpdate>()?;
        let is_quiet = matches!(update.stage, UpdateStage::Idle | UpdateStage::Checking);
        (!is_quiet).then(|| update_line(app, update))
    };
    app.try_get::<UpdateLine>().and_then(|line| (line.0)(app)).or_else(own)
}

/// Looks for an update, while there is no [`line`] about one.
pub fn button(app: &App) -> Option<El> {
    let update = app.try_get::<AppUpdate>()?;
    let button = Button::icon(Icon::RefreshCw, update.tooltip.clone())
        .key("sidebar-app-update")
        .kind(ButtonKind::GhostMuted)
        .size(ButtonSize::Sm)
        .pill()
        .tooltip_side(Side::Top)
        .disabled(update.stage == UpdateStage::Checking)
        .on_press(update.press);
    Some(button.build(app))
}

/// Opens and closes with the line it holds.
pub fn notice(line: Option<El>) -> El {
    // Keeps its distance from the buttons only while it is there.
    let line = line.map(|line| row().w_full().pb(6.0).child(line));
    motion::expand("sidebar-app-update-line", line.is_some(), line.unwrap_or_else(el))
}

/// The line that says there is a new version, as wide as the sidebar.
pub fn update_line(app: &App, update: &AppUpdate) -> El {
    let c = &app.colors;
    let is_ready = update.stage == UpdateStage::Ready;
    let (mark, tint) = match update.stage {
        _ if update.failed => (Icon::TriangleAlert, c.attention),
        UpdateStage::Downloading(_) => (Icon::Download, c.text_muted),
        _ => (Icon::CircleArrowUp, c.accent),
    };
    let label = text(update.label.clone()).font(font::TINY_MEDIUM).color(c.text);
    let line = row()
        .key("sidebar-app-update")
        .w_full()
        .h(32.0)
        .px(10.0)
        .gap(8.0)
        .center_y()
        .clip_rounded(8.0)
        .radius(8.0)
        .fill(if is_ready { c.accent_soft() } else { c.raised })
        .live_region(LiveRegion::Polite)
        .child(icon(mark, 14.0).color(tint))
        .child(label.truncate().shrink());
    let line = if update.tooltip == update.label {
        line
    } else {
        line.help(update.tooltip.clone()).help_side(Side::Top)
    };
    match update.stage {
        UpdateStage::Downloading(done) => {
            let bar = el().h_full().w_frac(done.clamp(0.0, 1.0)).fill(c.accent);
            line.child(row().absolute(0.0, 30.0).w_full().h(2.0).child(bar))
        }
        _ => line
            .role("button")
            .label(update.label.clone())
            .focusable(true)
            .press_on_return()
            .focus_ring(1.5, -1.5, c.focus)
            .hover_fill(if is_ready { c.accent_faint() } else { c.hover() })
            .on_press(update.press),
    }
}
