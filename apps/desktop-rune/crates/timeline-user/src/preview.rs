//! Files on messages, opened beside the conversation, and pages read for other features.

use rune::Tx;
use t3_core::intent::{AttachedFile, OpenPanel, Panel};
use t3_core::{App, ThreadRef};
use t3_store::Attachment;

use crate::media::{self, Source};

pub fn fetch_html(
    app: &App,
    source: &Source,
    then: impl FnOnce(&mut App, &mut Tx, Option<t3_documents::Html>) + Send + 'static,
) {
    media::fetch(app, source, move |app, _, bytes| {
        media::away(app, move || t3_documents::Html::read(&bytes.ok()?), then);
    });
}

pub(crate) fn open_file(app: &mut App, tx: &mut Tx, thread: &ThreadRef, file: &Attachment) {
    let file = AttachedFile {
        id: file.id.clone(),
        name: file.name.clone(),
        mime_type: file.mime_type.clone(),
        size: file.full_size_bytes.unwrap_or(file.size_bytes),
    };
    app.emit(tx, OpenPanel { thread: thread.clone(), panel: Panel::Attachment(file) });
}
