//! What a framed page's rules are carried out with here.

use std::rc::{Rc, Weak};
use std::sync::atomic::Ordering;

use serde_json::Value;
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    CallDevToolsProtocolMethodCompletedHandler, DevToolsProtocolEventReceivedEventHandler,
    FrameCreatedEventHandler, FrameNavigationStartingEventHandler,
};
use windows::core::{HSTRING, Interface, Result};

use super::{Shared, View, WITHOUT_RULES, input, text};
use crate::Event;
use crate::framed::{Browser, EVENTS};

pub struct Host(Weak<Shared>);

impl Host {
    pub fn new(shared: Weak<Shared>) -> Self {
        Self(shared)
    }
}

impl Browser for Host {
    fn call(&self, session: &str, method: &str, params: Value, answered: Box<dyn FnOnce(Value)>) {
        let view = self.0.upgrade().and_then(|shared| shared.view.borrow().clone());
        let Some(View { web, .. }) = view else { return };
        let done =
            CallDevToolsProtocolMethodCompletedHandler::create(Box::new(|result, answer| {
                let answer = result.ok().and_then(|()| serde_json::from_str(&answer).ok());
                answered(answer.unwrap_or_default());
                Ok(())
            }));
        let (method, params) = (HSTRING::from(method), HSTRING::from(params.to_string()));
        // SAFETY: plain calls on live objects, on their thread.
        let _ = unsafe {
            if session.is_empty() {
                web.CallDevToolsProtocolMethod(&method, &params, &done)
            } else {
                web.cast::<ICoreWebView2_11>().and_then(|web| {
                    let session = HSTRING::from(session);
                    web.CallDevToolsProtocolMethodForSession(&session, &method, &params, &done)
                })
            }
        };
    }

    fn tell(&self, event: Event) {
        if let Some(shared) = self.0.upgrade() {
            shared.tell(event);
        }
    }

    fn pointer(&self) -> (f32, f32) {
        let shared = self.0.upgrade();
        shared.map(|shared| input::pointer(&shared)).unwrap_or_default()
    }

    fn no_rules(&self) {
        WITHOUT_RULES.store(true, Ordering::Relaxed);
    }
}

pub fn listen(shared: &Rc<Shared>, view: &View) -> Result<()> {
    let mut token = 0;
    for name in EVENTS {
        let later = Rc::downgrade(shared);
        let heard = DevToolsProtocolEventReceivedEventHandler::create(Box::new(move |_, args| {
            let (Some(shared), Some(args)) = (later.upgrade(), args) else { return Ok(()) };
            // SAFETY: plain getters on live objects, on their thread.
            let params = text(|out| unsafe { args.ParameterObjectAsJson(out) });
            let session = args.cast::<ICoreWebView2DevToolsProtocolEventReceivedEventArgs2>()?;
            let session = text(|out| unsafe { session.SessionId(out) });
            if let (Some(framed), Ok(params)) = (&shared.framed, serde_json::from_str(&params)) {
                framed.hear(&session, name, &params);
            }
            Ok(())
        }));
        // SAFETY: as above.
        unsafe {
            let receiver = view.web.GetDevToolsProtocolEventReceiver(&HSTRING::from(name))?;
            receiver.add_DevToolsProtocolEventReceived(&heard, &raw mut token)?;
        }
    }
    // An address that is no request, such as `data:`, only shows here.
    let later = Rc::downgrade(shared);
    let framed = FrameCreatedEventHandler::create(Box::new(move |_, args| {
        let Some(args) = args else { return Ok(()) };
        let later = later.clone();
        let leaves = FrameNavigationStartingEventHandler::create(Box::new(move |_, args| {
            let (Some(shared), Some(args)) = (later.upgrade(), args) else { return Ok(()) };
            let url = text(|out| unsafe { args.Uri(out) });
            if !shared.framed.as_ref().is_some_and(|framed| framed.may_show(&url)) {
                unsafe { args.SetCancel(true)? };
            }
            Ok(())
        }));
        // Only frames of our own document are told of here, and it has one.
        unsafe {
            let frame: ICoreWebView2Frame2 = args.Frame()?.cast()?;
            frame.add_NavigationStarting(&leaves, &mut 0)
        }
    }));
    // SAFETY: as above.
    unsafe { view.web.cast::<ICoreWebView2_4>()?.add_FrameCreated(&framed, &raw mut token) }
}
