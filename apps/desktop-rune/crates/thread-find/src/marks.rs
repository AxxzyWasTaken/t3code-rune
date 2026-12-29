use std::cell::Cell;
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::sync::Arc;

use rune::{Color, TextHighlight};
use rune_kit::markdown::{self, Case, Dialect, Highlight};
use t3_core::{App, ThreadRef};

use crate::matcher::ranges;

/// The key of the match find stands on, for `Tx::scroll_center_highlight_unless_visible_in`.
pub const ACTIVE: &str = "thread-find-active";

/// The matches to mark in one timeline item. Equal marks draw the same, so it can key a memo.
#[derive(Clone, Debug)]
pub struct Marks {
    pub query: Arc<str>,
    /// Which match in this item find stands on, counting from its first text.
    pub active: Option<usize>,
    case: Case,
    colors: [Color; 3],
    seen: Cell<usize>,
}

impl PartialEq for Marks {
    fn eq(&self, other: &Self) -> bool {
        (&self.query, self.active, self.case, self.colors)
            == (&other.query, other.active, other.case, other.colors)
    }
}

impl Hash for Marks {
    fn hash<H: Hasher>(&self, state: &mut H) {
        (&self.query, self.active, self.case).hash(state);
    }
}

impl Marks {
    /// A jump to quoted text marks just the selected occurrence, without opening find.
    pub fn passage(app: &App, query: Arc<str>, index: usize) -> Self {
        let mut colors = colors(app);
        colors[0] = Color::TRANSPARENT;
        Self { query, active: Some(index), case: Case::Sensitive, colors, seen: Cell::new(0) }
    }

    /// Match ranges in the item's next text, and whether each is the active one. Call it once per
    /// text in reading order: matches are numbered through the whole item.
    pub fn ranges(&self, text: &str) -> Vec<(Range<usize>, bool)> {
        let first = self.seen.get();
        let found = ranges(text, &self.query);
        self.seen.set(first + found.len());
        let numbered = found.into_iter().enumerate();
        numbered.map(|(index, range)| (range, self.active == Some(first + index))).collect()
    }

    /// [`Marks::ranges`] as paint, for `El::highlight_texts`.
    pub fn highlight(&self, text: &str) -> Vec<TextHighlight> {
        let found = self.ranges(text).into_iter();
        found.map(|(range, active)| paint(self.colors, range, active)).collect()
    }

    /// The same for the item's next run of Markdown, as `Markdown::highlights` takes them. Its text
    /// is out of reach of `El::highlight_texts`, which skips what the renderer keeps.
    pub fn markdown(&self, source: &str, dialect: Dialect) -> Vec<(Vec<Range<usize>>, Highlight)> {
        let [mark, active, ink] = self.colors;
        let first = self.seen.get();
        let found = markdown::find_with(source, &self.query, self.case, dialect);
        self.seen.set(first + found.len());
        let paint = |(index, ranges)| {
            let paint = if self.active == Some(first + index) {
                Highlight::new().bg(active).fg(ink).key(ACTIVE)
            } else {
                Highlight::new().bg(mark)
            };
            (ranges, paint)
        };
        found.into_iter().enumerate().map(paint).collect()
    }
}

/// What to mark in an item of `thread`. None while find is closed or has no query.
pub fn marks(app: &App, thread: &ThreadRef, item: &str) -> Option<Marks> {
    let (query, active) = crate::find::shown_in(app, thread, item)?;
    Some(Marks { query, active, case: Case::Insensitive, colors: colors(app), seen: Cell::new(0) })
}

/// The paint of one match in text that has a find of its own.
pub fn mark(app: &App, range: Range<usize>, active: bool) -> TextHighlight {
    paint(colors(app), range, active)
}

/// Behind a match, behind the one find stands on, and the letters of that one.
fn colors(app: &App) -> [Color; 3] {
    let c = &app.colors;
    [c.attention.alpha(0.28), c.attention, c.canvas]
}

fn paint([mark, current, ink]: [Color; 3], range: Range<usize>, active: bool) -> TextHighlight {
    if active {
        TextHighlight::new(range, current).color(ink).key(ACTIVE)
    } else {
        TextHighlight::new(range, mark)
    }
}
