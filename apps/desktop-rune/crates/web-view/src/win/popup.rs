//! Windows a page opens. The page keeps its hold on each, which is how a sign-in reports back, and
//! the app shows it as a tab.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::Ordering;

use rune::NativeView;
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use windows::core::{BOOL, Result};

use super::{CANNOT_DRAW, Page, Shared, View, begin, events, input, make_in, text, value};
use crate::{Emit, Event, Popup};

thread_local! {
    /// The ones that are not shown yet, by the number of their [`Popup`].
    static WAITING: RefCell<HashMap<u64, Page>> = RefCell::default();
}

/// Holds the page's `window.open` until it is dropped, whichever way that happens.
struct Held(ICoreWebView2Deferral);

impl Drop for Held {
    fn drop(&mut self) {
        // SAFETY: plain call on a live object, on its thread. So is every call below.
        let _ = unsafe { self.0.Complete() };
    }
}

/// Makes the window a page asks for. Without one the page is told that nothing opened.
pub fn open(shared: &Rc<Shared>, args: &ICoreWebView2NewWindowRequestedEventArgs) -> Result<()> {
    // Otherwise the browser would put up a window of its own.
    unsafe { args.SetHandled(true)? };
    // A page cannot open one by itself. WebView2 leaves that to the app.
    let pressed = value::<BOOL>(|out| unsafe { args.IsUserInitiated(out) }).as_bool();
    if shared.framed.is_some() || !pressed {
        return Ok(());
    }
    // A sign-in often opens an empty window first and gives it an address after.
    let url = text(|out| unsafe { args.Uri(out) });
    if !url.is_empty() && !events::shows(&url) {
        events::leaves(shared, url, true);
        return Ok(());
    }
    let Some(View { environment, .. }) = shared.view.borrow().clone() else { return Ok(()) };
    let held = Held(unsafe { args.GetDeferral()? });
    let (opener, args) = (Rc::downgrade(shared), args.clone());
    make_in(environment, shared.home.clone(), move |made| {
        // Lets go last, after the page has its window or there is none.
        let _held = held;
        let Ok(view) = made else { return };
        let page = opener.upgrade().map(|opener| (Page::linked(&opener, &url), opener));
        let Some((page, opener)) = page else {
            let _ = unsafe { view.controller.Close() };
            return;
        };
        // What the app wants of it comes before the page moves in, what it wants of the page after.
        let given =
            begin(&page.shared, &view).and_then(|()| unsafe { args.SetNewWindow(&view.web) });
        page.shared.became(view);
        if given.is_ok() {
            let popup = Popup::next();
            WAITING.with_borrow_mut(|waiting| waiting.insert(popup.0.0, page));
            opener.tell(Event::Popup(popup));
        }
    });
    Ok(())
}

pub fn forget_popup(id: u64) {
    // Ending the page runs the browser's code, which must not find this borrowed.
    let page = WAITING.with_borrow_mut(|waiting| waiting.remove(&id));
    drop(page);
}

impl Page {
    /// The window a page opened, now shown.
    pub fn popup(slot: &NativeView, id: u64, emit: Emit) -> Option<Self> {
        if CANNOT_DRAW.load(Ordering::Relaxed) {
            return None;
        }
        let page = WAITING.with_borrow_mut(|waiting| waiting.remove(&id))?;
        page.shared.slot.replace(slot.clone());
        page.shared.follow_visual();
        page.shared.listen(emit);
        Some(page)
    }

    /// A page beside `opener`, which shares its profile. It is not shown yet, and has no web view.
    fn linked(opener: &Shared, url: &str) -> Self {
        let blur = Rc::clone(&opener.blur);
        let shared = Rc::new(Shared::new(NativeView::new(), opener.home.clone(), blur, None));
        shared.last_opened.replace(url.to_owned());
        input::watch(&shared);
        Self { shared }
    }
}
