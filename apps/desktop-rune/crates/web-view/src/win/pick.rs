//! Asks a page of the browser about itself.

use std::rc::Rc;
use std::sync::Arc;

use webview2_com::ExecuteScriptCompletedHandler;
use windows::core::HSTRING;

use super::Page;
use crate::picked;

impl Page {
    /// Runs a script that gives back text. The answer comes as JSON, so the text is read out of it.
    pub fn evaluate(&self, request: Arc<str>, script: &str) {
        let (shared, script) = (Rc::clone(&self.shared), HSTRING::from(script));
        let done = ExecuteScriptCompletedHandler::create(Box::new(move |_, answer| {
            shared.tell(picked(request, serde_json::from_str(&answer).ok()));
            Ok(())
        }));
        self.shared.with(move |view| {
            // SAFETY: plain call on a live object, on its thread.
            let _ = unsafe { view.web.ExecuteScript(&script, &done) };
        });
    }
}
