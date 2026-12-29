//! The draft owns the comment. Keep its position here only while its chip is present.

use std::ops::Range;

use rune::{El, ScrollSpec, TextEdit, Tx, col, row, text};
use t3_composer::notes;
use t3_core::{App, ThreadRef};
use t3_prefs::t;
use t3_ui::{Button, ButtonKind, ButtonSize, Icon, font};

use crate::{FileKey, Files, TextFile, editor, text as source};

pub struct Comment {
    pub id: String,
    pub thread: ThreadRef,
    pub bytes: Range<usize>,
    pub body: String,
}

impl Comment {
    pub fn shown(&self, app: &App, thread: &ThreadRef) -> bool {
        &self.thread == thread && notes::contains(app, thread, &self.id)
    }
}

/// Anchor both ends to the selected text. Inserting a line immediately before the
/// first character moves the comment, typing at the end stays on the same line.
fn remap(bytes: &Range<usize>, at: usize, removed: usize, inserted: usize) -> Option<Range<usize>> {
    let after = at + removed;
    // Removing complete rows leaves the original quote in the prompt. Never
    // attach it to the unrelated line that took their place.
    if inserted == 0 && at <= bytes.start && after >= bytes.end && removed > bytes.len() {
        return None;
    }
    let start =
        if bytes.start >= after { bytes.start - removed + inserted } else { bytes.start.min(at) };
    let end = if bytes.end <= at {
        bytes.end
    } else if bytes.end >= after {
        bytes.end - removed + inserted
    } else {
        at + inserted
    };
    Some(start..end.max(start))
}

fn lines(edit: &TextEdit, bytes: Range<usize>) -> (u32, u32) {
    let line = |byte| edit.line_of_byte(byte) as u32 + 1;
    (line(bytes.start), line(bytes.end))
}

#[derive(Default)]
pub struct Comments {
    pub entries: Vec<Comment>,
    // A compound edit (including grouped undo) can have no single splice in Rune.
    previous: String,
    revision: u64,
}

impl Comments {
    pub fn add(&mut self, edit: &TextEdit, comment: Comment) {
        if self.entries.is_empty() {
            self.previous.clone_from(&edit.text);
            self.revision = edit.content_revision();
        }
        self.entries.push(comment);
    }

    fn change(&self, edit: &TextEdit) -> (usize, usize, usize) {
        if let Some(delta) = edit.last_edit().filter(|it| it.prev_rev == self.revision) {
            return (delta.at as usize, delta.removed as usize, delta.inserted as usize);
        }
        let old = self.previous.as_bytes();
        let new = edit.text.as_bytes();
        let prefix = old.iter().zip(new).take_while(|(a, b)| a == b).count();
        let suffix = old[prefix..]
            .iter()
            .rev()
            .zip(new[prefix..].iter().rev())
            .take_while(|(a, b)| a == b)
            .count();
        (prefix, old.len() - prefix - suffix, new.len() - prefix - suffix)
    }
}

pub fn edited(app: &mut App, key: &FileKey) {
    let Some(text) = app.get_mut::<Files>().text_mut(key) else { return };
    if text.comments.entries.is_empty() {
        return;
    }
    let mut comments = std::mem::take(&mut text.comments);
    comments.entries.retain(|it| notes::contains(app, &it.thread, &it.id));
    if comments.entries.is_empty() {
        return;
    }
    let Some(text) = app.get_mut::<Files>().text_mut(key) else { return };
    let edit = &text.edit;
    let (at, removed, inserted) = comments.change(edit);
    let mut updates = Vec::new();
    comments.entries.retain_mut(|comment| {
        if at > comment.bytes.end {
            return true;
        }
        let Some(mut mapped) = remap(&comment.bytes, at, removed, inserted) else {
            return false;
        };
        if at + removed > comment.bytes.end
            && mapped.end > mapped.start
            && edit.text.as_bytes()[mapped.end - 1] == b'\n'
        {
            mapped.end -= 1;
        }
        let lines = lines(edit, mapped);
        let bytes = source::line_bytes(&edit.text, lines.0, lines.1);
        let code = &edit.text[bytes.clone()];
        comment.bytes = bytes;
        let label = format!("{} {}", key.name(), source::range_label(lines));
        let language = editor::language(key).unwrap_or_default();
        let body = source::review_comment(&key.path, lines, language, code, &comment.body);
        updates.push((comment.thread.clone(), comment.id.clone(), label, body));
        true
    });
    if comments.entries.is_empty() {
        return;
    }
    comments.previous.clone_from(&edit.text);
    comments.revision = edit.content_revision();
    text.comments = comments;
    for (thread, id, label, body) in updates {
        notes::update(app, &thread, &id, &label, &body);
    }
}

pub fn cards(
    app: &App,
    text_file: &TextFile,
    shown: &[&Comment],
    [left, origin, width, height]: [f32; 4],
) -> Vec<El> {
    const STEP: f32 = 46.0;
    let visible: Vec<_> = shown
        .iter()
        .filter_map(|comment| {
            let [_, y] = text_file.layout.position_for_byte(comment.bytes.end)?;
            let y = origin + y + 18.0;
            (0.0..=height).contains(&y).then_some((comment, y))
        })
        .collect();
    let mut cards = Vec::new();
    let mut bottom = 0.0_f32;
    let mut limit = height - STEP * visible.len() as f32;
    let overflow = limit < 0.0;
    for (comment, y) in visible {
        let y = y.min(limit).max(bottom);
        limit += STEP;
        let (thread, id) = (comment.thread.clone(), comment.id.clone());
        let remove = Button::icon(Icon::X, t(app, "Remove comment", &[]))
            .key(format!("remove-{id}"))
            .kind(ButtonKind::GhostMuted)
            .size(ButtonSize::Xs)
            .on_press(move |app, tx: &mut Tx| notes::remove(app, tx, &thread, &id))
            .build(app);
        let words = text(comment.body.clone())
            .font(font::SMALL)
            .color(app.colors.text)
            .wrap_anywhere()
            .max_lines(2)
            .grow(1.0)
            .min_w(0.0)
            .help(comment.body.clone());
        let card = row()
            .key(format!("note-{}", comment.id))
            .items_center()
            .gap(4.0)
            .h(STEP - 4.0)
            .pl(8.0)
            .pr(3.0)
            .radius(7.0)
            .fill(app.colors.overlay)
            .border(1.0, app.colors.overlay_border)
            .child(words)
            .child(remove);
        let card = card.w((width - 12.0).max(0.0));
        cards.push(if overflow { card } else { card.absolute(left + 4.0, y) });
        bottom = y + STEP;
    }
    if overflow {
        let list = col().gap(4.0).pl(4.0).children(cards);
        return vec![
            col()
                .key("file-comments")
                .w(width)
                .h(height)
                .absolute(left, 0.0)
                .scroll(ScrollSpec::default())
                .child(list),
        ];
    }
    cards
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn insert_above_and_edit_inside_follow_the_original_lines() {
        let mut edit = TextEdit::new("one\ntwo\nthree");
        let mut bytes = 4..7;
        for (range, value) in [(4..4, "new\n"), (9..10, "é\n")] {
            edit.set_selection(range.start, range.end);
            edit.insert(value);
            let change = edit.last_edit().unwrap();
            bytes = remap(
                &bytes,
                change.at as usize,
                change.removed as usize,
                change.inserted as usize,
            )
            .unwrap();
        }
        assert_eq!(lines(&edit, bytes.clone()), (3, 4));
        assert_eq!(&edit.text[bytes], "té\no");
    }

    #[test]
    fn deleting_a_row_does_not_quote_the_next_one() {
        assert_eq!(remap(&(4..7), 4, 4, 0), None);
        assert_eq!(remap(&(4..7), 3, 4, 0), None);
        assert_eq!(remap(&(4..7), 4, 3, 0), Some(4..4));
    }

    #[test]
    fn multiple_edits_before_a_change_notification_move_the_quote_once() {
        let mut edit = TextEdit::new("one\ntwo\nthree");
        let comments = Comments {
            previous: edit.text.clone(),
            revision: edit.content_revision(),
            ..Default::default()
        };
        edit.set_caret(0);
        edit.insert("é");
        edit.insert("\n");
        let (at, removed, inserted) = comments.change(&edit);
        let bytes = remap(&(4..7), at, removed, inserted).unwrap();
        assert_eq!(lines(&edit, bytes.clone()), (3, 3));
        assert_eq!(&edit.text[bytes], "two");
    }
}
