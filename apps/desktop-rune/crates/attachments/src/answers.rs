//! Files on the answer to an agent's question. Each question keeps its own, under a name made
//! from its thread's, so everything that takes a thread takes an answer too.

use rune::{El, Tx};
use t3_core::{App, ThreadRef};

use crate::kind::MAX_FILES;
use crate::model::Attachments;
use crate::{saved, strip};

const ANSWER: &str = "#answer:";

/// Where the answer to a question keeps its files.
pub fn answer_place(thread: &ThreadRef, request: &str, question: &str) -> ThreadRef {
    let name = format!("{}{ANSWER}{request}:{question}", thread.thread);
    ThreadRef { thread: name.into(), ..thread.clone() }
}

/// The thread whose agent asked, when `place` is an answer's.
pub fn asked_in(place: &ThreadRef) -> Option<ThreadRef> {
    let (thread, _) = place.thread.split_once(ANSWER)?;
    Some(ThreadRef { thread: thread.into(), ..place.clone() })
}

/// [`crate::strip`] without room for it while there are no files.
pub fn answer_files(app: &App, place: &ThreadRef) -> Option<El> {
    (crate::count(app, place) > 0).then(|| strip::view(app, place))
}

/// Hands an answer's files to its thread's next message. False when that has no room for them.
pub fn set_aside(app: &mut App, tx: &mut Tx, place: &ThreadRef) -> bool {
    let Some(thread) = asked_in(place) else { return false };
    if crate::count(app, place) + crate::count(app, &thread) > MAX_FILES {
        return false;
    }
    let state = app.get_mut::<Attachments>();
    if let Some(files) = state.drafts.remove(place) {
        state.drafts.entry(thread.clone()).or_default().extend(files);
        saved::save(app, &thread);
        tx.animated();
    }
    true
}

/// Lets go of the files of an answer that was sent.
pub fn answer_sent(app: &mut App, place: &ThreadRef) {
    app.get_mut::<Attachments>().drafts.remove(place);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_leads_back_to_its_thread() {
        let thread = ThreadRef { environment: "e".into(), thread: "t".into() };
        let place = answer_place(&thread, "request", "a:b");
        assert_ne!(place, answer_place(&thread, "request", "c"));
        assert_eq!(asked_in(&place), Some(thread.clone()));
        assert_eq!(asked_in(&thread), None);
    }
}
