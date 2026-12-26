//! Find in a diff. It looks through every file that has loaded, folded or not, opens the one the
//! next match is in and brings the match into view.
//!
//! ```ignore
//! find::keys(&host, panel)                         // around what should answer Mod+F
//! view.text_highlights(move |app, file, at| find::marks(app, &host, file, at))
//! find::area(app, &host, view.build(app, &app.kit))
//! review.find.files_changed();                     // whenever the lines are not the same ones
//! ```

use std::collections::HashMap;
use std::ops::Range;
use std::time::{Duration, Instant};

use regex::{Regex, RegexBuilder};
use rune::{El, Key, KeyEvent, TextEdit, TextHighlight, Tx, col, el, row};
use rune_kit::diff::{DiffLine, DiffMode, DiffState, Expand, Hunk, LineKind, LineRef, Side};
use t3_core::App;
use t3_prefs::keys::{FIND, OWN_FIND};
use t3_prefs::t;
use t3_thread_find::{ACTIVE, Count, MAX_QUERY, find_bar, mark};

use crate::look::{HEADER_HEIGHT, code_font};

/// The most matches the main app's diff viewer finds.
const MOST: usize = 100_000;
/// How long a search may hold up the window before it lets a frame through.
const SLICE: Duration = Duration::from_millis(4);
const PAUSE: Duration = Duration::from_millis(1);

/// Names a diff that can be searched and says where it is kept.
pub trait Host: Clone + Send + 'static {
    /// The key of the find bar.
    const BAR: &'static str;
    /// The key of the diff view.
    const VIEW: &'static str;

    fn get<'a>(&self, app: &'a App) -> Option<(&'a Find, &'a DiffState)>;
    fn get_mut<'a>(&self, app: &'a mut App) -> Option<(&'a mut Find, &'a mut DiffState)>;
    /// Opens a folded file, as pressing its header does.
    fn unfold(&self, app: &mut App, file: usize);
    /// Find opened: asks for lines that are otherwise not read while their file is folded.
    fn load(&self, _: &mut App) {}
}

/// `start..end` are bytes of the line's text.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Match {
    file: usize,
    at: LineRef,
    start: usize,
    end: usize,
}

impl Match {
    fn at_or_after(&self, state: &DiffState, file: usize, top: usize) -> bool {
        if self.file != file {
            return self.file > file;
        }
        state.collapsed(file)
            || state.row_of_line(file, self.at.side, self.at.line).is_some_and(|row| row >= top)
    }
}

#[derive(Default)]
struct Matches {
    /// From the top of the diff to its end.
    all: Vec<Match>,
    /// Which of them are in a line.
    lines: HashMap<(usize, LineRef), Range<usize>>,
}

/// The find bar of one diff and what it found.
#[derive(Default)]
pub struct Find {
    open: bool,
    query: TextEdit,
    found: Matches,
    active: usize,
    /// The path and match last stood on, to find it again among other files.
    stood: Option<(String, Match)>,
    search: Option<Search>,
    /// Counts searches, so what is left of an earlier one stops.
    turn: u64,
    /// Goes up when the files change.
    version: u64,
    /// What the last search looked through.
    searched: Option<(u64, DiffMode)>,
    came_from: Option<String>,
}

impl Find {
    /// Says the diff has other files or lines than before, so an open find looks again.
    pub fn files_changed(&mut self) {
        self.version += 1;
        // Byte ranges and file indices only belong to the previous contents.
        self.found = Matches::default();
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Puts find away. Returns what had focus before it opened.
    pub fn close(&mut self) -> Option<String> {
        let (turn, version) = (self.turn + 1, self.version);
        std::mem::replace(self, Find { turn, version, ..Find::default() }).came_from
    }

    /// Keep the current match when more files arrive, even if they sort before this one.
    fn stood_on(&self, state: &DiffState) -> Option<usize> {
        let (path, old) = self.stood.as_ref()?;
        let file = state.file_index(path)?;
        let line = self.found.lines.get(&(file, old.at))?;
        line.clone().find(|&i| self.found.all[i].start == old.start)
    }
}

/// A search can pause between any two lines, including inside a large hunk or gap.
struct Search {
    query: Regex,
    file: usize,
    hunk: usize,
    line: usize,
    /// First unsearched line of unchanged text before the next hunk, on each side.
    context: (u32, u32),
    found: Matches,
    first_in_view: Option<usize>,
    /// Whether to go to a match afterwards.
    go: bool,
}

impl Search {
    fn new(query: &str, go: bool) -> Option<Self> {
        let query = RegexBuilder::new(&regex::escape(query)).case_insensitive(true).build().ok()?;
        Some(Self {
            query,
            file: 0,
            hunk: 0,
            line: 0,
            context: (1, 1),
            found: Matches::default(),
            first_in_view: None,
            go,
        })
    }

    fn run(&mut self, state: &DiffState, until: Instant) -> bool {
        let split = state.mode() == DiffMode::Split;
        let top = state.visible_rows().start;
        let visible = state.row_meta(top).map_or(0, |row| row.file);
        while let Some(file) = state.files().get(self.file) {
            let first = self.found.all.len();
            let hunk = file.hunks.get(self.hunk);
            let (old, new) = self.context;
            let at = LineRef::new(Side::New, new);
            if self.line == 0
                && !file.hunks.is_empty()
                && hunk.is_none_or(|h| new < h.first(Side::New))
                && let Some(text) = state.line_text(self.file, at)
            {
                if split && state.single_column(self.file).is_none() {
                    self.look(LineRef::new(Side::Old, old), text);
                }
                self.look(at, text);
                self.context = (old + 1, new + 1);
            } else if let Some(hunk) = hunk {
                self.visit(hunk, split);
            } else {
                self.file += 1;
                self.hunk = 0;
                self.context = (1, 1);
            }
            // Check once per matching row, within the time budget of this slice.
            if self.first_in_view.is_none()
                && let Some(hit) = self.found.all.get(first)
                && hit.at_or_after(state, visible, top)
            {
                self.first_in_view = Some(first);
            }
            if self.found.all.len() >= MOST {
                break;
            }
            if Instant::now() >= until && self.file < state.files().len() {
                return false;
            }
        }
        true
    }

    fn visit(&mut self, hunk: &Hunk, split: bool) {
        let Some(line) = hunk.lines.get(self.line) else {
            self.context = (hunk.end_u64(Side::Old) as u32, hunk.end_u64(Side::New) as u32);
            self.hunk += 1;
            self.line = 0;
            return;
        };
        self.line += 1;
        // In split view a paired addition is read beside its deletion, once.
        let pair = line.pair.and_then(|index| hunk.lines.get(index)).filter(|_| split);
        if let Some(old) = line.old.filter(|_| split || line.new.is_none()) {
            self.look(LineRef::new(Side::Old, old), &line.text);
        }
        if pair.is_some() && line.kind == LineKind::Added {
            return;
        }
        let right = pair.unwrap_or(line);
        if let Some(new) = right.new {
            self.look(LineRef::new(Side::New, new), &right.text);
        }
    }

    fn look(&mut self, at: LineRef, text: &str) {
        let first = self.found.all.len();
        for hit in self.query.find_iter(text).take(MOST - first) {
            let (start, end) = (hit.start(), hit.end());
            self.found.all.push(Match { file: self.file, at, start, end });
        }
        if self.found.all.len() > first {
            self.found.lines.insert((self.file, at), first..self.found.all.len());
        }
    }
}

/// Opens find with the text selected in one line, or puts the cursor back in its field.
fn open<H: Host>(app: &mut App, tx: &mut Tx, host: &H) {
    let chosen = tx.text_selection().map(|selection| selection.text());
    let chosen =
        chosen.filter(|text| text.chars().nth(MAX_QUERY).is_none() && !text.contains('\n'));
    let chosen = chosen.unwrap_or_default().to_owned();
    let came_from = tx.focused_path().map(str::to_owned);
    let Some((find, _)) = host.get_mut(app) else { return };
    tx.focus_when_shown(format!("{}-field", H::BAR), false);
    if find.open {
        return;
    }
    (find.open, find.came_from) = (true, came_from);
    find.query = TextEdit::new(chosen);
    host.load(app);
    search(app, tx, host, true);
}

fn close<H: Host>(app: &mut App, tx: &mut Tx, host: &H) {
    let came_from = host.get_mut(app).and_then(|(find, _)| find.close());
    if let Some(path) = came_from.filter(|_| tx.focus_within(H::BAR)) {
        tx.return_focus(path, false);
    }
}

/// Looks for the query. `go` moves to a match on or after what is on screen, and without it the
/// reader stays where they are.
fn search<H: Host>(app: &mut App, tx: &mut Tx, host: &H, go: bool) {
    let Some((find, state)) = host.get_mut(app) else { return };
    find.turn += 1;
    find.searched = Some((find.version, state.mode()));
    if go {
        (find.found, find.stood) = (Matches::default(), None);
    }
    // Files that arrive while a search runs start it again, and it still has to go somewhere.
    let go = go || find.search.as_ref().is_some_and(|search| search.go);
    let query = Some(&find.query.text).filter(|query| !query.is_empty());
    find.search = query.and_then(|query| Search::new(query, go));
    go_on(app, tx, host);
}

/// Searches for a moment, and again after the next frame until all files have had their turn.
fn go_on<H: Host>(app: &mut App, tx: &mut Tx, host: &H) {
    let Some((find, state)) = host.get_mut(app) else { return };
    if find.searched != Some((find.version, state.mode())) {
        return;
    }
    let Some(search) = &mut find.search else { return };
    if !search.run(state, Instant::now() + SLICE) {
        let (host, turn) = (host.clone(), find.turn);
        return t3_ui::after(app, PAUSE, move |app, tx| {
            if host.get(app).is_some_and(|(find, _)| find.turn == turn) {
                go_on(app, tx, &host);
            }
        });
    }
    let Some(search) = find.search.take() else { return };
    find.found = search.found;
    find.active = find.stood_on(state).unwrap_or_else(|| {
        find.stood = None;
        search.first_in_view.unwrap_or(0)
    });
    if search.go {
        show(app, tx, host);
    }
}

fn step<H: Host>(app: &mut App, tx: &mut Tx, host: &H, delta: isize) {
    let Some((find, _)) = host.get_mut(app) else { return };
    let count = find.found.all.len() as isize;
    if count > 0 {
        // Matches that came with lines read later have not been gone to: the next is the first.
        let from = find.active as isize - isize::from(find.stood.is_none() && delta > 0);
        find.active = (from + delta).rem_euclid(count) as usize;
        show(app, tx, host);
    }
}

/// Opens what hides the match find stands on, and scrolls to it unless it is in plain sight.
fn show<H: Host>(app: &mut App, tx: &mut Tx, host: &H) {
    let covered = (HEADER_HEIGHT / code_font(app).line_height).ceil() as usize;
    let Some((find, state)) = host.get_mut(app) else { return };
    let Some(&hit) = find.found.all.get(find.active) else { return };
    let Some(file) = state.files().get(hit.file) else { return };
    find.stood = Some((file.path().to_owned(), hit));
    if state.collapsed(hit.file) {
        host.unfold(app, hit.file);
    }

    let Some((_, state)) = host.get_mut(app) else { return };
    let row_of = |state: &DiffState| state.row_of_line(hit.file, hit.at.side, hit.at.line);
    if row_of(state).is_none() {
        let ends = |hunk: &Hunk| hunk.end_u64(hit.at.side) <= u64::from(hit.at.line);
        let gap = state.files()[hit.file].hunks.partition_point(ends);
        state.expand(hit.file, gap, Expand::All);
    }
    let (Some(row), Some(key)) = (row_of(state), row_key(state, hit)) else { return };
    let seen = state.visible_rows();
    if (seen.start + covered..seen.end.saturating_sub(1)).contains(&row) {
        tx.scroll_center_highlight_unless_visible_in_instant(H::VIEW, key, ACTIVE);
    } else {
        tx.scroll_center_highlight_in_instant(H::VIEW, key, ACTIVE);
    }
}

/// The key of the row a match is in. The view only gives it for the line its cursor is on.
fn row_key(state: &mut DiffState, hit: Match) -> Option<String> {
    let cursor = state.cursor();
    state.set_cursor(Some(DiffLine { file: hit.file, at: hit.at }));
    let key = state.cursor_key();
    state.set_cursor(cursor);
    // After a slash comes the half of the row.
    key.map(|key| key.split('/').next().unwrap_or_default().to_owned())
}

/// The marks in a line, for `DiffView::text_highlights`.
pub fn marks<H: Host>(app: &App, host: &H, file: usize, at: LineRef) -> Vec<TextHighlight> {
    let Some((find, _)) = host.get(app) else { return Vec::new() };
    let Some(here) = find.found.lines.get(&(file, at)) else { return Vec::new() };
    let hits = here.clone().zip(&find.found.all[here.clone()]);
    hits.map(|(index, hit)| mark(app, hit.start..hit.end, index == find.active)).collect()
}

/// Reserve space above the diff so even the first line can never hide behind the bar.
pub fn area<H: Host>(app: &App, host: &H, view: El) -> El {
    let keys = host.clone();
    col()
        .w_full()
        .h_full()
        .min_h(0.0)
        .children(bar(app, host))
        .child(view.min_h(0.0).shrink())
        .on_key(move |app: &mut App, event: &KeyEvent, tx: &mut Tx| {
            keys.get_mut(app).is_some_and(|(_, state)| state.key(event, tx))
        })
}

fn bar<H: Host>(app: &App, host: &H) -> Option<El> {
    let (find, state) = host.get(app).filter(|(find, _)| find.open)?;
    let total = find.found.all.len();
    let count = match &find.search {
        _ if find.query.text.is_empty() => Count::Idle,
        Some(_) if total == 0 => Count::Searching,
        _ => Count::Matches { active: find.active, total },
    };
    let [edited, changed, stepped, closed, refreshed] = std::array::from_fn(|_| host.clone());
    let bar = find_bar(H::BAR, t(app, "Find", &[]), &find.query)
        .on_edit(move |app| {
            let (find, _) = edited.get_mut(app).expect("the bar shows only with its diff");
            &mut find.query
        })
        .on_change(move |app, tx| search(app, tx, &changed, true))
        .on_step(move |app, tx, delta| step(app, tx, &stepped, delta))
        .on_close(move |app, tx| close(app, tx, &closed))
        .count(count)
        .build(app);
    // Mounts anew when there is something else to look through, wherever the change came from.
    let now = (find.version, state.mode());
    let watch = el().key(format!("{}-{}-{:?}", H::BAR, now.0, now.1)).on_mount(
        move |app: &mut App, tx: &mut Tx| {
            if refreshed.get(app).is_some_and(|(find, _)| find.searched != Some(now)) {
                search(app, tx, &refreshed, false);
            }
        },
    );
    let bar = el().grow(1.0).shrink().max_w(352.0).child(bar);
    Some(row().w_full().px(12.0).py(6.0).justify_end().child(watch).child(bar))
}

/// Puts find's keys on `panel`, so that inside it Mod+F is about its diff and not the thread.
pub fn keys<H: Host>(host: &H, panel: El) -> El {
    let host = host.clone();
    col().key(OWN_FIND).w_full().h_full().min_h(0.0).child(panel).on_key_preview(
        move |app: &mut App, event: &KeyEvent, tx: &mut Tx| on_key(app, event, tx, &host),
    )
}

fn on_key<H: Host>(app: &mut App, event: &KeyEvent, tx: &mut Tx, host: &H) -> bool {
    let is_open = host.get(app).is_some_and(|(find, _)| find.open);
    if FIND.matches_tx(event, tx) {
        if host.get(app).is_none_or(|(_, state)| state.files().is_empty()) {
            return app.run_command("chat.find", tx);
        }
        open(app, tx, host);
    } else if is_open && event.key == Key::Escape {
        close(app, tx, host);
    } else {
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use rune::{AppSpec, Env, Mods, Runtime};
    use rune_kit::diff::parse;
    use t3_core::{Route, ThreadRef};

    use super::*;
    use crate::look::{DiffId, view};

    #[derive(Default)]
    struct Shown {
        id: DiffId,
        find: Find,
        diff: DiffState,
    }

    #[derive(Clone)]
    struct Only;

    impl Host for Only {
        const BAR: &'static str = "find";
        const VIEW: &'static str = "code";

        fn get<'a>(&self, app: &'a App) -> Option<(&'a Find, &'a DiffState)> {
            let shown = app.get::<Shown>();
            Some((&shown.find, &shown.diff))
        }

        fn get_mut<'a>(&self, app: &'a mut App) -> Option<(&'a mut Find, &'a mut DiffState)> {
            let shown = app.get_mut::<Shown>();
            Some((&mut shown.find, &mut shown.diff))
        }

        fn unfold(&self, app: &mut App, file: usize) {
            app.get_mut::<Shown>().diff.set_collapsed(file, false);
        }
    }

    /// Lines 41 to 43 of a longer file: `kept`, one changed, `kept`.
    fn changed(path: &str, old: &str, new: &str) -> String {
        format!(
            "diff --git a/{path} b/{path}\n--- a/{path}\n+++ b/{path}\n@@ -41,3 +41,3 @@\n \
             kept\n-{old}\n+{new}\n kept\n"
        )
    }

    fn added(path: &str, lines: usize) -> String {
        let text: String = (1..=lines).map(|n| format!("+line {n}\n")).collect();
        format!(
            "diff --git a/{path} b/{path}\nnew file mode 100644\n--- /dev/null\n+++ b/{path}\n\
             @@ -0,0 +1,{lines} @@\n{text}"
        )
    }

    fn look(state: &DiffState, query: &str) -> Vec<Match> {
        let mut search = Search::new(query, false).unwrap();
        while !search.run(state, Instant::now()) {}
        search.found.all
    }

    fn numbers(found: &[Match]) -> Vec<(usize, Side, u32)> {
        found.iter().map(|hit| (hit.file, hit.at.side, hit.at.line)).collect()
    }

    #[test]
    fn finds_any_case_in_every_file_and_takes_signs_as_they_are() {
        let patch = changed("a.rs", "let Foo = f(x);", "let foo = foo.bar(x);") + &added("b.rs", 3);
        let mut state = DiffState::new(parse(&patch));
        state.set_collapsed(0, true);
        let found = look(&state, "FOO");
        let ends: Vec<_> = found.iter().map(|hit| (hit.at.side, hit.start, hit.end)).collect();
        assert_eq!(ends, [(Side::Old, 4, 7), (Side::New, 4, 7), (Side::New, 10, 13)]);
        assert_eq!(look(&state, "f(x)").len(), 1);
        assert_eq!(look(&state, "o.b").len(), 1);
        assert_eq!(numbers(&look(&state, "line")).last(), Some(&(1, Side::New, 3)));
        assert!(look(&state, " foo ").len() < found.len(), "spaces count");
    }

    #[test]
    fn marks_use_original_bytes_even_when_case_changes_the_length() {
        let text = "🦀 İstanbul KÉ kÉ";
        let state = DiffState::new(parse(&changed("a.rs", "old", text)));
        let found = look(&state, "ké");
        let words: Vec<_> = found.iter().map(|hit| &text[hit.start..hit.end]).collect();
        assert_eq!(words, ["KÉ", "kÉ"]);
    }

    #[test]
    fn an_unchanged_line_counts_once_stacked_and_twice_side_by_side() {
        let mut state = DiffState::new(parse(&changed("a.rs", "old", "new")));
        let (old, new) = (Side::Old, Side::New);
        assert_eq!(numbers(&look(&state, "kept")), [(0, new, 41), (0, new, 43)]);
        state.set_mode(DiffMode::Split);
        let both = [(0, old, 41), (0, new, 41), (0, old, 43), (0, new, 43)];
        assert_eq!(numbers(&look(&state, "kept")), both);
    }

    /// Once the whole file is here, its unchanged lines can be opened, so they are looked in too.
    #[test]
    fn looks_between_the_changes_of_a_file_read_in_full() {
        let mut state = DiffState::new(parse(&changed("a.rs", "old", "new")));
        assert!(look(&state, "far").is_empty());
        let text: Vec<String> = (1..=60).map(|n| format!("far {n}")).collect();
        state.attach_file_text(0, text.join("\n"));
        let found = look(&state, "far");
        assert_eq!(found.len(), 57, "all but the three lines of the change");
        assert_eq!(found[39].at.line, 40);
        assert_eq!(found[40].at.line, 44);
    }

    #[test]
    fn stops_at_the_limit() {
        let line = "a".repeat(MOST + 10);
        let state = DiffState::new(parse(&changed("a.rs", &line, &line)));
        assert_eq!(look(&state, "a").len(), MOST);
    }

    const FRAME: f64 = 0.016;

    fn window(patch: &str) -> Runtime<App> {
        let size = (700.0, 500.0);
        let app = rune::App::new(AppSpec::new("Find", size, App::default, |app: &App, _| {
            let id = app.get::<Shown>().id;
            let diff = view(
                app,
                id,
                |app| &app.get::<Shown>().diff,
                |app| &mut app.get_mut::<Shown>().diff,
            );
            let diff = diff
                .key(Only::VIEW)
                .text_highlights(|app, file, at| marks(app, &Only, file, at))
                .build(app, &app.kit);
            keys(&Only, area(app, &Only, diff))
        }));
        let app = app.on_key_capture(t3_prefs::keys::on_key);
        let handle = app.handle();
        let mut rt = app.headless_runtime(size, Env::default());
        rt.state.handle = Some(handle);
        t3_ui::register(&mut rt.state);
        let prefs = std::env::temp_dir().join(format!("diff-find-{}", std::process::id()));
        t3_prefs::register_in(&mut rt.state, &prefs);
        t3_store::register(&mut rt.state);
        t3_thread_find::register(&mut rt.state);
        rt.state.insert(Shown { diff: DiffState::new(parse(patch)), ..Shown::default() });
        rt.update(|_, tx| tx.focus(Only::VIEW, false));
        frames(&mut rt);
        rt
    }

    fn frames(rt: &mut Runtime<App>) {
        (0..8).for_each(|_| _ = rt.frame(FRAME));
    }

    fn press(rt: &mut Runtime<App>, key: Key, mods: Mods) {
        rt.key(KeyEvent { key, mods });
        frames(rt);
    }

    fn find_key(rt: &mut Runtime<App>) {
        let ctrl = cfg!(not(target_os = "macos"));
        press(rt, Key::Command('f'), Mods { cmd: true, ctrl, ..Mods::NONE });
    }

    fn write(rt: &mut Runtime<App>, text: &str) {
        text.chars().for_each(|c| press(rt, Key::Text(c.to_string()), Mods::NONE));
    }

    fn at(rt: &Runtime<App>) -> (usize, usize) {
        let find = &rt.state.get::<Shown>().find;
        (find.active, find.found.all.len())
    }

    /// The top and bottom of the mark find stands on, when it is drawn.
    fn active_mark(rt: &Runtime<App>) -> Option<(f32, f32)> {
        let marks = rt.elements().into_iter();
        let active =
            marks.filter(|it| it.role == "mark").find(|it| it.key.as_deref() == Some(ACTIVE));
        active.map(|it| (it.rect[1], it.rect[1] + it.rect[3]))
    }

    fn focused(rt: &mut Runtime<App>) -> String {
        let mut path = String::new();
        rt.update(|_, tx| path = tx.focused_path().unwrap_or_default().to_owned());
        path
    }

    #[test]
    fn the_bar_does_not_cover_the_first_match_at_the_top() {
        let mut rt = window(&added("one.rs", 100));
        find_key(&mut rt);
        write(&mut rt, "line 1");
        let bar = rt.elements().into_iter().find(|e| e.key.as_deref() == Some(Only::BAR)).unwrap();
        let (top, _) = active_mark(&rt).unwrap();
        assert!(top >= bar.rect[1] + bar.rect[3]);
    }

    #[test]
    fn keys_open_step_through_folded_files_and_close() {
        for mode in [DiffMode::Unified, DiffMode::Split] {
            let patch = added("a.rs", 200) + &changed("b.rs", "x", "a line") + &added("c.rs", 200);
            let mut rt = window(&patch);
            let thread = ThreadRef { environment: "local".into(), thread: "one".into() };
            rt.state.route = Route::Thread(thread.clone());
            rt.update(|app, _| {
                let diff = &mut app.get_mut::<Shown>().diff;
                diff.set_mode(mode);
                diff.set_collapsed(1, true);
                diff.set_collapsed(2, true);
            });
            frames(&mut rt);
            let before = focused(&mut rt);

            find_key(&mut rt);
            assert!(focused(&mut rt).contains("/find-field/"));
            assert!(!t3_thread_find::is_open(&rt.state, &thread));
            write(&mut rt, "LINE 150");
            assert_eq!(at(&rt), (0, 2));
            let (top, bottom) = active_mark(&rt).expect("far down, and scrolled to");
            assert!(top > HEADER_HEIGHT && bottom < 500.0, "{top} {bottom}");
            assert!(rt.state.get::<Shown>().diff.collapsed(2));

            press(&mut rt, Key::Enter, Mods::NONE);
            assert_eq!(at(&rt), (1, 2));
            let diff = &rt.state.get::<Shown>().diff;
            assert!(!diff.collapsed(2) && diff.collapsed(1), "only the file with the match opens");
            assert!(active_mark(&rt).is_some());

            press(&mut rt, Key::Enter, Mods::NONE);
            assert_eq!(at(&rt), (0, 2), "round to the first");
            press(&mut rt, Key::Enter, Mods { shift: true, ..Mods::NONE });
            assert_eq!(at(&rt), (1, 2), "and back");

            press(&mut rt, Key::Escape, Mods::NONE);
            assert_eq!(at(&rt), (0, 0));
            assert!(active_mark(&rt).is_none());
            assert_eq!(focused(&mut rt), before);

            rt.update(|_, tx| tx.blur());
            frames(&mut rt);
            find_key(&mut rt);
            assert!(t3_thread_find::is_open(&rt.state, &thread));
            assert!(!rt.state.get::<Shown>().find.is_open());
        }
    }

    /// Files arrive while someone reads. The count follows and the reader stays put.
    #[test]
    fn a_file_that_arrives_is_counted_without_moving() {
        let mut rt = window(&added("b.rs", 200));
        find_key(&mut rt);
        write(&mut rt, "line 15");
        press(&mut rt, Key::Enter, Mods::NONE);
        assert_eq!(at(&rt), (1, 11));
        let before = active_mark(&rt);
        rt.update(|app, _| {
            let Shown { find, diff, .. } = app.get_mut::<Shown>();
            diff.set_files(parse(&(added("b.rs", 200) + &added("c.rs", 20))));
            find.files_changed();
        });
        frames(&mut rt);
        assert_eq!(at(&rt), (1, 12));
        assert_eq!(active_mark(&rt), before);

        rt.update(|app, _| {
            let Shown { find, diff, .. } = app.get_mut::<Shown>();
            diff.set_files(parse(&(added("a.rs", 20) + &added("b.rs", 200))));
            find.files_changed();
        });
        frames(&mut rt);
        assert_eq!(at(&rt), (2, 12), "the same match, now after one more");
    }

    #[test]
    fn enter_goes_to_the_first_match_of_lines_that_came_late() {
        let mut rt = window(&added("a.rs", 5));
        find_key(&mut rt);
        write(&mut rt, "150");
        assert_eq!(at(&rt), (0, 0));
        rt.update(|app, _| {
            let Shown { find, diff, .. } = app.get_mut::<Shown>();
            diff.set_files(parse(&(added("a.rs", 200) + &added("b.rs", 200))));
            find.files_changed();
        });
        frames(&mut rt);
        assert!(at(&rt) == (0, 2) && active_mark(&rt).is_none());
        press(&mut rt, Key::Enter, Mods::NONE);
        assert!(at(&rt) == (0, 2) && active_mark(&rt).is_some());
    }

    #[test]
    fn a_long_search_lets_frames_through_and_ends() {
        let files: String = (0..40).map(|n| added(&format!("{n:02}.rs"), 40)).collect();
        let state = DiffState::new(parse(&files));
        let mut search = Search::new("line 7", false).unwrap();
        let mut stops = 0;
        while !search.run(&state, Instant::now()) {
            stops += 1;
        }
        assert!(stops > 40, "yields within files too");
        assert_eq!(search.found.all.len(), 40);
    }
}
