//! Speaking and sending a note made on a page. The browser cannot name the features that do it.

use std::rc::Rc;

use rune::{El, TextEdit, Tx, row, text};
use t3_core::{App, ThreadRef};
use t3_prefs::t;
use t3_preview::{NoteTools, Written};
use t3_settings_system::voice::{self, Draft, Phase, Target};
use t3_store::{Id, Store};
use t3_ui::{Button, ButtonKind, ButtonSize, Icon, font};

pub fn register(app: &mut App) {
    let tools = NoteTools {
        microphone,
        recording,
        after_words: |app, tx, note, then| voice::submit_after(app, tx, &owner(note), then),
        hush: |app, note| {
            let is_on = voice::phase(app, &owner(note)) != Phase::Idle;
            if is_on {
                voice::cancel(app);
            }
            is_on
        },
        send: |app, tx, thread, Written { label, body, picture }| {
            t3_composer::send_apart(app, tx, thread, label, body, picture);
        },
    };
    t3_preview::connect_notes(app, tools);
}

fn owner(note: &Id) -> String {
    format!("page-note/{note}")
}

fn microphone(app: &App, thread: &ThreadRef, note: &Id) -> Option<El> {
    let of = owner(note);
    let phase = voice::phase(app, &of);
    let is_idle = matches!(phase, Phase::Idle | Phase::Error);
    let available = voice::available(app, &of);
    if is_idle && !available {
        return None;
    }
    let is_recording = phase == Phase::Recording;
    let label = match phase {
        Phase::Error if voice::retries(app, &of) => "Retry transcription",
        Phase::Idle | Phase::Error => "Start voice input",
        Phase::Recording => "Stop voice input",
        Phase::Preparing => "Starting…",
        Phase::Transcribing => "Transcribing…",
        Phase::PostProcessing => "Cleaning up…",
    };
    let label = t(app, label, &[]);
    let glyph = if is_recording { Icon::Square } else { Icon::Mic };
    let (thread, note) = (thread.clone(), note.clone());
    let button = Button::icon(glyph, label.clone())
        .key("note-microphone")
        .kind(if is_recording { ButtonKind::GhostDanger } else { ButtonKind::GhostMuted })
        .size(ButtonSize::Sm)
        .disabled(!is_idle && !is_recording)
        .tooltip(label)
        .on_press(move |app, tx| match voice::phase(app, &owner(&note)) {
            Phase::Recording => voice::stop(app),
            _ => voice::start(app, tx, target(app, &thread, &note)),
        });
    Some(button.build(app))
}

fn target(app: &App, thread: &ThreadRef, note: &Id) -> Target {
    let store = app.get::<Store>();
    let project = store.thread(thread).map(|row| row.project_id.clone());
    let name = project.as_ref().and_then(|id| store.project(&thread.environment, id));
    let (read, write) = (note.clone(), note.clone());
    Target {
        owner: owner(note),
        environment: thread.environment.clone(),
        project: project.as_ref().map(ToString::to_string),
        project_name: name.map(|project| project.title.clone()),
        read_draft: Rc::new(move |app: &App| {
            let edit = t3_preview::comment(app, &read)?;
            let (start, end) = edit.range();
            Some(Draft { text: edit.text.to_string(), selection: start..end })
        }),
        commit_draft: Rc::new(move |app: &mut App, _: &mut Tx, text, selection| {
            if let Some(edit) = t3_preview::comment_mut(app, &write) {
                let focused = edit.focused;
                *edit = TextEdit::new(text);
                edit.set_selection(selection.start, selection.end);
                edit.focused = focused;
            }
        }),
        attach: None,
        cleanup: true,
    }
}

fn recording(app: &App, note: &Id) -> Option<El> {
    let of = owner(note);
    let line = row().key("note-recording").w_full().min_h(20.0).items_center().justify_center();
    match voice::phase(app, &of) {
        Phase::Idle | Phase::Preparing => None,
        Phase::Recording => Some(line.child(voice::meter(app, 46))),
        // The bars hold their last shape until the words take their place.
        Phase::Transcribing | Phase::PostProcessing => {
            Some(line.opacity(0.5).child(voice::meter(app, 46)))
        }
        Phase::Error => {
            let why = voice::error(app, &of).unwrap_or_default();
            let why = if why.is_empty() { "Voice input failed" } else { why };
            let why = text(t(app, why, &[])).font(font::SMALL).color(app.colors.error);
            Some(line.child(why.wrap().w_full().role("alert")))
        }
    }
}
