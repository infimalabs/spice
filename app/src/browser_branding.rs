//! Browser title and favicon state.
//!
//! The project comes first in the title and gives the icon its initial,
//! colour and tile pattern. The lower-right badge shows open execution work
//! in green, otherwise open Design work in plum. The icon shows `99+` beyond
//! its two-digit budget while the title keeps the exact count.

use crate::work::{WorkCounts, WorkMark};

/// Fallback before authenticated bootstrap supplies a project label.
const BRAND: &str = "spice";
const MAX_EXACT_BADGE_COUNT: usize = 99;
const MINUTE_MILLIS: i64 = 60_000;
const HOUR_MILLIS: i64 = 60 * MINUTE_MILLIS;
const DAY_MILLIS: i64 = 24 * HOUR_MILLIS;
/// Badge rectangle width in icon units; every label must fit inside it.
const BADGE_WIDTH: usize = 49;
/// Font size and baseline in icon units for one-, two-, and three-character labels.
const LABEL_METRICS: [(usize, usize); 3] = [(42, 57), (34, 54), (24, 51)];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ConnectionState {
    Starting,
    Connecting,
    Online,
    Offline,
}

/// The journal cursor the connection label presents while that connection
/// proves the retained app runtime is current: the integer position first,
/// then its condensed sequence code in parentheses, the one place the console
/// leads with the integer because it is what resident and CLI readers report.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct JournalCursor {
    pub(crate) value: Option<String>,
    pub(crate) accessible: String,
}

impl JournalCursor {
    #[must_use]
    pub(crate) fn resolve(connection: ConnectionState, cursor: Option<wire::Seq>) -> Option<Self> {
        if connection != ConnectionState::Online {
            return None;
        }
        let value = cursor.map(|cursor| {
            format!(
                "{} ({})",
                cursor.get(),
                wire::SequenceCode::new(cursor.get())
            )
        });
        Some(Self {
            accessible: value.as_ref().map_or_else(
                || "journal cursor not yet admitted".to_owned(),
                |cursor| format!("journal cursor {cursor}"),
            ),
            value,
        })
    }
}

/// Compact elapsed connection time for the resident status tooltip.
#[must_use]
pub(crate) fn connection_uptime(elapsed_millis: i64) -> String {
    let elapsed = elapsed_millis.max(0);
    let minutes = elapsed / MINUTE_MILLIS;
    if minutes == 0 {
        return "under a minute".to_owned();
    }
    if elapsed < HOUR_MILLIS {
        return format!("{minutes}m");
    }
    if elapsed < DAY_MILLIS {
        return format!(
            "{}h {}m",
            elapsed / HOUR_MILLIS,
            minutes % (HOUR_MILLIS / MINUTE_MILLIS)
        );
    }
    format!(
        "{}d {}h",
        elapsed / DAY_MILLIS,
        (elapsed % DAY_MILLIS) / HOUR_MILLIS
    )
}

/// One global Work rail's total as its command-bar tab shows it: the open
/// count and the mark dot, if any.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct RailTotal {
    pub(crate) open: usize,
    pub(crate) mark: Option<WorkMark>,
}

impl From<WorkCounts> for RailTotal {
    fn from(counts: WorkCounts) -> Self {
        Self {
            open: counts.open(),
            mark: counts.mark().map(|(mark, _)| mark),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum WorkKind {
    Execution,
    Design,
}

/// The small dot riding the badge's upper-right rim: the shown rail's own
/// mark, or the Spice button's waiting-message dot.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Dot {
    Mark(WorkMark),
    Inbox,
}

impl Dot {
    /// The dark theme's colour for the same dot on the rail tab or the Spice
    /// button; the icon always draws on the dark ground.
    #[cfg(any(test, target_arch = "wasm32", rust_analyzer))]
    const fn color(self) -> &'static str {
        match self {
            Self::Mark(WorkMark::Blocked) => "#ee8f88",
            Self::Mark(WorkMark::Decision | WorkMark::Deferred) => "#e6b44e",
            Self::Mark(WorkMark::Pass) => "#74c69d",
            Self::Inbox => "#a8b4a8",
        }
    }
}

/// What the tab counts: one kind of work and its dot.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct TabWork {
    kind: WorkKind,
    count: usize,
    dot: Option<Dot>,
}

impl TabWork {
    /// Execution work while any is open, else Design work, even when that is
    /// none; the shown rail's mark outranks a waiting message for the dot.
    #[must_use]
    pub(crate) fn select(execution: RailTotal, design: RailTotal, inbox_waiting: bool) -> Self {
        let (kind, rail) = if execution.open > 0 {
            (WorkKind::Execution, execution)
        } else {
            (WorkKind::Design, design)
        };
        Self {
            kind,
            count: rail.open,
            dot: rail
                .mark
                .map(Dot::Mark)
                .or(inbox_waiting.then_some(Dot::Inbox)),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CountState {
    Loading,
    Current(TabWork),
    Stale(TabWork),
    Disconnected,
}

impl CountState {
    #[must_use]
    pub(crate) const fn resolve(connection: ConnectionState, work: Option<TabWork>) -> Self {
        match (connection, work) {
            (ConnectionState::Online, Some(work)) => Self::Current(work),
            (ConnectionState::Online, None)
            | (ConnectionState::Starting, None)
            | (ConnectionState::Connecting, None) => Self::Loading,
            (ConnectionState::Offline, None) => Self::Disconnected,
            (
                ConnectionState::Starting | ConnectionState::Connecting | ConnectionState::Offline,
                Some(work),
            ) => Self::Stale(work),
        }
    }
}

/// Badge colour: the shown kind's rail tint while current, amber stale, red
/// disconnected, grey loading.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Tone {
    Loading,
    Execution,
    Design,
    Stale,
    Disconnected,
}

impl Tone {
    #[cfg(any(test, target_arch = "wasm32", rust_analyzer))]
    const fn color(self) -> &'static str {
        match self {
            Self::Loading => "#9aa29b",
            // The dark theme's execution `--accent` green and Design
            // `--accent-5` plum, as the global Work rails wear them.
            Self::Execution => "#74c69d",
            Self::Design => "#d1a3ff",
            Self::Stale => "#e8b84e",
            Self::Disconnected => "#ef7358",
        }
    }
}

/// The lower-right badge: its label and colour.
#[derive(Clone, Debug, Eq, PartialEq)]
struct Badge {
    label: String,
    tone: Tone,
}

impl Badge {
    fn new(label: impl Into<String>, tone: Tone) -> Self {
        Self {
            label: label.into(),
            tone,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct BrowserBranding {
    title: String,
    /// Absent when a current connection shows no open work.
    badge: Option<Badge>,
    dot: Option<Dot>,
}

impl BrowserBranding {
    #[must_use]
    pub(crate) fn for_state(state: CountState, project: Option<&str>) -> Self {
        let (title, badge, dot) = match state {
            CountState::Loading => (
                tab_title(project, format_args!("Loading")),
                Some(Badge::new("…", Tone::Loading)),
                None,
            ),
            CountState::Disconnected => (
                tab_title(project, format_args!("Disconnected")),
                Some(Badge::new("!", Tone::Disconnected)),
                None,
            ),
            CountState::Current(work) if work.count == 0 => (
                tab_title(project, format_args!("No open work")),
                None,
                work.dot,
            ),
            CountState::Current(work) => (
                remaining_title(project, work, false),
                Some(Badge::new(
                    badge_count(work.count),
                    match work.kind {
                        WorkKind::Execution => Tone::Execution,
                        WorkKind::Design => Tone::Design,
                    },
                )),
                work.dot,
            ),
            CountState::Stale(work) => (
                remaining_title(project, work, true),
                Some(Badge::new(badge_count(work.count), Tone::Stale)),
                work.dot,
            ),
        };
        Self { title, badge, dot }
    }

    #[must_use]
    pub(crate) fn title(&self) -> &str {
        &self.title
    }

    /// Standalone SVG document for the favicon.
    #[cfg(any(test, target_arch = "wasm32", rust_analyzer))]
    fn icon(&self, project: Option<&str>) -> String {
        use std::fmt::Write as _;

        let hash = project.map(project_hash);
        let ground = hash.map_or("#101411", project_color);
        let mut glyph = [0; 4];
        let mark = project.map_or("🌶️", |name| {
            project_initial(name).encode_utf8(&mut glyph)
        });
        let (x, y, size) = match (self.badge.is_some(), project.is_some()) {
            (true, true) => (14, 23, 26),
            (true, false) => (16, 29, 28),
            (false, _) => (32, 47, 44),
        };
        let mut svg = format!(
            concat!(
                "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 64 64\">",
                "<rect width=\"64\" height=\"64\" rx=\"14\" fill=\"{ground}\"/>",
                "<text x=\"{x}\" y=\"{y}\" text-anchor=\"middle\" font-family=\"system-ui,Apple Color Emoji,Segoe UI Emoji,sans-serif\" font-size=\"{size}\" font-weight=\"800\" fill=\"white\">{mark}</text>"
            ),
            ground = ground,
            x = x,
            y = y,
            size = size,
            mark = mark,
        );
        if let Some(hash) = hash {
            draw_project_pattern(&mut svg, hash.to_be_bytes()[0], self.badge.is_some());
        }
        if let Some(badge) = &self.badge {
            let (font_size, baseline) = label_metrics(&badge.label);
            let _ = write!(
                svg,
                concat!(
                    "<rect x=\"13.5\" y=\"21.5\" width=\"{width}\" height=\"41\" rx=\"13\" fill=\"{color}\" stroke=\"#101411\" stroke-width=\"3\"/>",
                    "<text x=\"38\" y=\"{baseline}\" text-anchor=\"middle\" font-family=\"ui-monospace,SFMono-Regular,Menlo,monospace\" font-size=\"{font_size}\" font-weight=\"800\" fill=\"#101411\">{label}</text>"
                ),
                width = BADGE_WIDTH,
                color = badge.tone.color(),
                baseline = baseline,
                font_size = font_size,
                label = badge.label,
            );
        }
        if let Some(dot) = self.dot {
            let (x, y) = if self.badge.is_some() {
                (55, 24)
            } else {
                (52, 12)
            };
            let _ = write!(
                svg,
                "<circle cx=\"{x}\" cy=\"{y}\" r=\"7.5\" fill=\"{}\" stroke=\"#101411\" stroke-width=\"3\"/>",
                dot.color()
            );
        }
        svg.push_str("</svg>");
        svg
    }
}

#[cfg(any(test, target_arch = "wasm32", rust_analyzer))]
fn project_initial(name: &str) -> char {
    name.chars()
        .find(|ch| ch.is_alphanumeric())
        .and_then(|ch| ch.to_uppercase().next())
        .unwrap_or('◆')
}

#[cfg(any(test, target_arch = "wasm32", rust_analyzer))]
fn project_color(hash: u32) -> &'static str {
    const PALETTE: &[&str] = &[
        "#9c342e", "#8a4c19", "#766016", "#4e6e25", "#206849", "#16706f", "#205f83", "#384e9e",
        "#644697", "#844576", "#985075", "#635752",
    ];
    PALETTE[hash as usize % PALETTE.len()]
}

#[cfg(any(test, target_arch = "wasm32", rust_analyzer))]
fn project_hash(name: &str) -> u32 {
    const FNV_OFFSET: u32 = 2_166_136_261;
    const FNV_PRIME: u32 = 16_777_619;
    name.bytes().fold(FNV_OFFSET, |hash, byte| {
        (hash ^ u32::from(byte)).wrapping_mul(FNV_PRIME)
    })
}

#[cfg(any(test, target_arch = "wasm32", rust_analyzer))]
fn draw_project_pattern(svg: &mut String, pattern: u8, badged: bool) {
    use std::fmt::Write as _;

    // Keep the tiles above the badge or below the large unbadged initial.
    let (left, top) = if badged { (24, 2) } else { (17, 48) };
    for tile in 0..u8::BITS {
        if pattern & (1 << tile) == 0 {
            continue;
        }
        let x = left + tile % 4 * 8;
        let y = top + tile / 4 * 8;
        let _ = write!(
            svg,
            "<rect x=\"{x}\" y=\"{y}\" width=\"6\" height=\"6\" fill=\"white\"/>"
        );
    }
}

/// The shown kind and its exact count, so the tab never rests on colour.
fn remaining_title(project: Option<&str>, work: TabWork, stale: bool) -> String {
    let count = work.count;
    let noun = match (work.kind, count) {
        (WorkKind::Execution, 1) => "task",
        (WorkKind::Execution, _) => "tasks",
        (WorkKind::Design, 1) => "design",
        (WorkKind::Design, _) => "designs",
    };
    let suffix = if stale { " (stale)" } else { "" };
    tab_title(project, format_args!("{count} {noun}{suffix}"))
}

fn tab_title(project: Option<&str>, status: std::fmt::Arguments<'_>) -> String {
    match project {
        Some(project) => format!("{project} - {status}"),
        None => format!("{status} - {BRAND}"),
    }
}

fn badge_count(count: usize) -> String {
    if count > MAX_EXACT_BADGE_COUNT {
        format!("{MAX_EXACT_BADGE_COUNT}+")
    } else {
        count.to_string()
    }
}

/// Largest font and its baseline for a badge label of this many characters.
fn label_metrics(label: &str) -> (usize, usize) {
    let characters = label.chars().count().clamp(1, LABEL_METRICS.len());
    LABEL_METRICS[characters - 1]
}

#[cfg(any(target_arch = "wasm32", rust_analyzer))]
#[yew::hook]
pub(crate) fn use_browser_branding(state: CountState, project: Option<std::rc::Rc<str>>) {
    use yew::prelude::use_effect_with;

    use_effect_with((state, project), |(state, project)| {
        let project = project.as_deref();
        apply(&BrowserBranding::for_state(*state, project), project);
    });
}

#[cfg(any(target_arch = "wasm32", rust_analyzer))]
fn apply(branding: &BrowserBranding, project: Option<&str>) {
    use base64::Engine as _;

    let Some(document) = web_sys::window().and_then(|window| window.document()) else {
        return;
    };
    document.set_title(branding.title());
    let icon = document
        .query_selector("link[data-spice-app-icon]")
        .ok()
        .flatten()
        .or_else(|| {
            let icon = document.create_element("link").ok()?;
            icon.set_attribute("data-spice-app-icon", "").ok()?;
            document
                .query_selector("head")
                .ok()
                .flatten()?
                .append_child(&icon)
                .ok()?;
            Some(icon)
        });
    let Some(icon) = icon else {
        return;
    };
    let encoded = base64::engine::general_purpose::STANDARD.encode(branding.icon(project));
    let _ = icon.set_attribute("rel", "icon");
    let _ = icon.set_attribute("type", "image/svg+xml");
    let _ = icon.set_attribute("href", &format!("data:image/svg+xml;base64,{encoded}"));
}

#[cfg(test)]
mod tests {
    use super::*;
    const KNOWN_COUNT: usize = 7;
    const LARGE_TITLE_COUNT: usize = 1_234;
    /// Monospace advance as a percentage of the font size.
    const MONOSPACE_ADVANCE_PERCENT: usize = 60;
    const PERCENT: usize = 100;

    const fn rail(open: usize, mark: Option<WorkMark>) -> RailTotal {
        RailTotal { open, mark }
    }

    const fn execution(count: usize) -> TabWork {
        TabWork {
            kind: WorkKind::Execution,
            count,
            dot: None,
        }
    }

    const fn design(count: usize) -> TabWork {
        TabWork {
            kind: WorkKind::Design,
            count,
            dot: None,
        }
    }

    fn badge(branding: &BrowserBranding) -> Option<(&str, Tone)> {
        branding
            .badge
            .as_ref()
            .map(|badge| (badge.label.as_str(), badge.tone))
    }

    #[test]
    fn connection_and_snapshot_state_define_freshness() {
        let work = execution(KNOWN_COUNT);
        assert_eq!(
            CountState::resolve(ConnectionState::Starting, None),
            CountState::Loading
        );
        assert_eq!(
            CountState::resolve(ConnectionState::Connecting, Some(work)),
            CountState::Stale(work)
        );
        assert_eq!(
            CountState::resolve(ConnectionState::Online, Some(work)),
            CountState::Current(work)
        );
        assert_eq!(
            CountState::resolve(ConnectionState::Offline, Some(work)),
            CountState::Stale(work)
        );
        assert_eq!(
            CountState::resolve(ConnectionState::Offline, None),
            CountState::Disconnected
        );
    }

    #[test]
    fn the_tab_counts_open_execution_work_and_else_design_work_never_their_sum() {
        let running = TabWork::select(rail(3, None), rail(5, None), false);
        assert_eq!(running, execution(3), "execution wins; Design is not added");
        let branding = BrowserBranding::for_state(CountState::Current(running), None);
        assert_eq!(badge(&branding), Some(("3", Tone::Execution)));

        let planning = TabWork::select(rail(0, None), rail(5, None), false);
        assert_eq!(planning, design(5));
        let branding = BrowserBranding::for_state(CountState::Current(planning), None);
        assert_eq!(badge(&branding), Some(("5", Tone::Design)));
    }

    #[test]
    fn only_a_current_empty_board_drops_the_badge() {
        let idle = TabWork::select(rail(0, None), rail(0, None), true);
        let branding = BrowserBranding::for_state(CountState::Current(idle), None);
        assert_eq!(badge(&branding), None);
        assert_eq!(
            branding.dot,
            Some(Dot::Inbox),
            "a waiting message still shows"
        );
        assert_eq!(
            badge(&BrowserBranding::for_state(CountState::Stale(idle), None)),
            Some(("0", Tone::Stale)),
            "a stale empty count keeps reporting its freshness"
        );
    }

    #[test]
    fn the_badge_dot_follows_the_shown_rails_mark_before_a_waiting_message() {
        let blocked_execution = rail(2, Some(WorkMark::Blocked));
        let deciding_design = rail(4, Some(WorkMark::Decision));
        for (execution, design, inbox, dot) in [
            (
                blocked_execution,
                deciding_design,
                true,
                Some(Dot::Mark(WorkMark::Blocked)),
            ),
            // A hidden rail's mark never leaks onto the shown count.
            (rail(2, None), deciding_design, false, None),
            (rail(2, None), deciding_design, true, Some(Dot::Inbox)),
            (
                rail(0, None),
                deciding_design,
                true,
                Some(Dot::Mark(WorkMark::Decision)),
            ),
            (rail(0, None), rail(0, None), true, Some(Dot::Inbox)),
            (rail(0, None), rail(0, None), false, None),
        ] {
            let work = TabWork::select(execution, design, inbox);
            assert_eq!(work.dot, dot, "{work:?}");
            assert_eq!(
                BrowserBranding::for_state(CountState::Current(work), None).dot,
                dot
            );
            assert_eq!(
                BrowserBranding::for_state(CountState::Stale(work), None).dot,
                dot
            );
        }
    }

    #[test]
    fn journal_cursor_is_current_only_on_an_online_connection() {
        let cursor = wire::Seq::new(42).expect("positive cursor");
        assert_eq!(
            JournalCursor::resolve(ConnectionState::Online, Some(cursor)),
            Some(JournalCursor {
                value: Some("42 (p)".to_owned()),
                accessible: "journal cursor 42 (p)".to_owned(),
            })
        );
        assert_eq!(
            JournalCursor::resolve(ConnectionState::Online, None),
            Some(JournalCursor {
                value: None,
                accessible: "journal cursor not yet admitted".to_owned(),
            })
        );
        for connection in [
            ConnectionState::Starting,
            ConnectionState::Connecting,
            ConnectionState::Offline,
        ] {
            assert_eq!(JournalCursor::resolve(connection, Some(cursor)), None);
        }
    }

    #[test]
    fn connection_uptime_stays_compact_across_time_scales() {
        assert_eq!(connection_uptime(0), "under a minute");
        assert_eq!(connection_uptime(MINUTE_MILLIS), "1m");
        assert_eq!(connection_uptime(HOUR_MILLIS + MINUTE_MILLIS), "1h 1m");
        assert_eq!(connection_uptime(DAY_MILLIS + 2 * HOUR_MILLIS), "1d 2h");
    }

    #[test]
    fn titles_keep_the_project_first_without_losing_live_or_stale_counts() {
        let project = Some("Atlas");
        for (state, expected) in [
            (CountState::Loading, "Atlas - Loading"),
            (CountState::Disconnected, "Atlas - Disconnected"),
            (CountState::Current(design(2)), "Atlas - 2 designs"),
            (CountState::Current(design(1)), "Atlas - 1 design"),
            (CountState::Current(execution(1)), "Atlas - 1 task"),
            (
                CountState::Current(execution(LARGE_TITLE_COUNT)),
                "Atlas - 1234 tasks",
            ),
            (
                CountState::Stale(design(KNOWN_COUNT)),
                "Atlas - 7 designs (stale)",
            ),
        ] {
            assert_eq!(BrowserBranding::for_state(state, project).title(), expected);
        }
        assert_eq!(
            BrowserBranding::for_state(CountState::Loading, None).title(),
            "Loading - spice"
        );
    }

    #[test]
    fn project_icons_distinguish_an_initial_and_colour_collision() {
        for state in [
            CountState::Current(execution(0)),
            CountState::Current(execution(1)),
            CountState::Stale(execution(1)),
        ] {
            let icon =
                |project| BrowserBranding::for_state(state, Some(project)).icon(Some(project));
            let aa = icon("Aa");
            let am = icon("Am");
            assert_ne!(aa, am);
            for icon in [aa, am] {
                assert!(icon.contains(">A</text>"));
                if state != CountState::Current(execution(0)) {
                    assert!(icon.contains(">1</text>"));
                }
            }
        }
        let state = CountState::Current(execution(1));
        let name = "<équipe>";
        let icon = BrowserBranding::for_state(state, Some(name)).icon(Some(name));
        assert!(icon.contains(">É</text>"));
        assert!(
            !icon.contains(name),
            "project names must not introduce SVG markup"
        );
    }

    #[test]
    fn badges_bound_large_counts_mark_freshness_and_fit_the_icon() {
        for (state, badge_label, tone) in [
            (CountState::Loading, "…", Tone::Loading),
            (CountState::Disconnected, "!", Tone::Disconnected),
            (CountState::Stale(execution(1)), "1", Tone::Stale),
            (
                CountState::Current(execution(MAX_EXACT_BADGE_COUNT)),
                "99",
                Tone::Execution,
            ),
            (
                CountState::Current(design(MAX_EXACT_BADGE_COUNT + 1)),
                "99+",
                Tone::Design,
            ),
            (
                CountState::Current(execution(LARGE_TITLE_COUNT)),
                "99+",
                Tone::Execution,
            ),
        ] {
            let branding = BrowserBranding::for_state(state, None);
            assert_eq!(badge(&branding), Some((badge_label, tone)));
            let (font_size, _) = label_metrics(badge_label);
            let advance =
                badge_label.chars().count() * font_size * MONOSPACE_ADVANCE_PERCENT / PERCENT;
            assert!(advance < BADGE_WIDTH, "{badge_label:?} overflows the badge");
        }
    }
}
