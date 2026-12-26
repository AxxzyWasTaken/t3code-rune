//! The pointer, the wheel and the keyboard's focus, which the page has no window of its own to
//! get. The app's window hands them over while the pointer is on the page.

use std::cell::Cell;
use std::ffi::c_void;
use std::rc::Rc;
use std::sync::{Arc, OnceLock};
use std::time::Instant;

use rune::{Key, KeyEvent, Mods};
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{FocusChangedEventHandler, MoveFocusRequestedEventHandler};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Result, w};

use super::{Shared, View, value};
use crate::Event;

/// How often a new page looks for its place on screen, in milliseconds.
const LOOK_AGAIN: u32 = 250;

#[derive(Default)]
pub struct Input {
    /// Which watcher of the window this is. Zero is none.
    id: Cell<usize>,
    over: Cell<bool>,
    focused: Cell<bool>,
    /// The page had the focus when the window stopped being the one in front.
    returns: Cell<bool>,
    /// The buttons that went down on the page and are still held, as `MK_` bits.
    held: Cell<usize>,
    last_press: Cell<Option<(u32, Instant, POINT)>>,
}

impl Input {
    pub fn has_focus(&self) -> bool {
        self.focused.get() || self.returns.get()
    }

    pub fn focus(&self, shared: &Shared) {
        (shared.blur)();
        grab(shared);
    }

    pub fn set_over(&self, shared: &Shared, over: bool) {
        if self.over.replace(over) == over {
            return;
        }
        if !over && self.held.get() == 0 {
            send(shared, WM_MOUSELEAVE, 0, 0, POINT::default());
        }
        shared.tell(Event::Hovered(over));
    }

    /// The page is no longer on screen.
    pub fn leave(&self, shared: &Shared) {
        self.held.set(0);
        self.returns.set(false);
        self.set_over(shared, false);
        if self.focused.get() {
            let _ = unsafe { SetFocus(Some(shared.window)) };
        }
    }

    /// The web view is gone, and with it what it had of these.
    pub fn forget(&self) {
        if self.held.replace(0) != 0 {
            let _ = unsafe { ReleaseCapture() };
        }
        self.focused.set(false);
        self.returns.set(false);
    }

    pub fn start_waiting(&self, window: HWND) {
        if self.id.get() != 0 {
            unsafe { SetTimer(Some(window), self.id.get(), LOOK_AGAIN, None) };
        }
    }

    pub fn stop_waiting(&self, window: HWND) {
        let _ = unsafe { KillTimer(Some(window), self.id.get()) };
    }
}

fn grab(shared: &Shared) {
    let Some(View { controller, .. }) = shared.view.borrow().clone() else { return };
    // SAFETY: plain call on a live object, on its thread. So are all below without a note.
    let _ = unsafe { controller.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC) };
}

pub fn listen(shared: &Rc<Shared>, view: &View) -> Result<()> {
    let focus = |has: bool| {
        let later = Rc::downgrade(shared);
        FocusChangedEventHandler::create(Box::new(move |_, _| {
            if let Some(shared) = later.upgrade() {
                shared.input.focused.set(has);
            }
            Ok(())
        }))
    };
    let window = shared.window;
    let out = MoveFocusRequestedEventHandler::create(Box::new(move |_, args| {
        // Tab went past the page's last field, so the app has the keys again.
        unsafe {
            let _ = SetFocus(Some(window));
            args.map_or(Ok(()), |args| args.SetHandled(true))
        }
    }));
    unsafe {
        view.controller.add_GotFocus(&focus(true), &mut 0)?;
        view.controller.add_LostFocus(&focus(false), &mut 0)?;
        view.controller.add_MoveFocusRequested(&out, &mut 0)
    }
}

/// The pointer in the window's points.
pub fn pointer(shared: &Shared) -> (f32, f32) {
    let mut at = POINT::default();
    unsafe {
        let _ = GetCursorPos(&raw mut at);
        let _ = ScreenToClient(shared.window, &raw mut at);
    }
    (at.x as f32 / shared.scale.get(), at.y as f32 / shared.scale.get())
}

/// The message that says something came from another thread.
fn news() -> u32 {
    static NEWS: OnceLock<u32> = OnceLock::new();
    *NEWS.get_or_init(|| unsafe { RegisterWindowMessageW(w!("T3PageNews")) })
}

pub fn waker(window: HWND) -> Arc<dyn Fn() + Send + Sync> {
    let window = window.0 as usize;
    Arc::new(move || {
        let window = HWND(window as *mut c_void);
        let _ = unsafe { PostMessageW(Some(window), news(), WPARAM(0), LPARAM(0)) };
    })
}

/// Sees the window's messages before the window does, until [`unwatch`] or the window's end.
pub fn watch(shared: &Rc<Shared>) {
    thread_local! {
        static LAST: Cell<usize> = const { Cell::new(0x7433_0000) };
    }
    let id = LAST.get() + 1;
    LAST.set(id);
    let kept = Rc::into_raw(Rc::clone(shared));
    // SAFETY: the window is on this thread, and `kept` lives until `unwatch` takes it back.
    let set = unsafe { SetWindowSubclass(shared.window, Some(hear), id, kept as usize) };
    if set.as_bool() {
        shared.input.id.set(id);
    } else {
        // SAFETY: nobody got it.
        drop(unsafe { Rc::from_raw(kept) });
    }
}

pub fn unwatch(shared: &Rc<Shared>) {
    let id = shared.input.id.replace(0);
    if id == 0 {
        return;
    }
    // SAFETY: `id` is only set while `watch`'s count of `shared` is out, which comes back here.
    unsafe {
        let _ = KillTimer(Some(shared.window), id);
        let _ = RemoveWindowSubclass(shared.window, Some(hear), id);
        drop(Rc::from_raw(Rc::as_ptr(shared)));
    }
}

unsafe extern "system" fn hear(
    window: HWND,
    message: u32,
    w: WPARAM,
    l: LPARAM,
    _: usize,
    kept: usize,
) -> LRESULT {
    let kept = kept as *const Shared;
    // SAFETY: `watch` handed out `kept`. This count is our own, so the page may end during the call.
    let shared = unsafe {
        Rc::increment_strong_count(kept);
        Rc::from_raw(kept)
    };
    shared.follow_visual();
    let answer = take(&shared, message, w, l);
    // SAFETY: the message is the window's own.
    answer.unwrap_or_else(|| unsafe { DefSubclassProc(window, message, w, l) })
}

/// Gives the page what is its. `None` leaves the message to the window.
fn take(shared: &Rc<Shared>, message: u32, w: WPARAM, l: LPARAM) -> Option<LRESULT> {
    /// Asks who scrolls with a touchpad. Left alone, it turns the wheel.
    const DM_POINTERHITTEST: u32 = 0x0250;
    let input = &shared.input;
    let over = input.over.get();
    match message {
        WM_MOUSEMOVE if over || input.held.get() != 0 => {
            // The window follows the pointer too, to know when something else is under it.
            send(shared, message, w.0 & 0xffff, 0, point(l));
            None
        }
        WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN if over => {
            press(shared, message, w, l);
            Some(LRESULT((message == WM_XBUTTONDOWN).into()))
        }
        WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN => {
            if input.focused.get() {
                let _ = unsafe { SetFocus(Some(shared.window)) };
            }
            None
        }
        WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP | WM_XBUTTONUP => {
            let button = button(message, w);
            if input.held.get() & button == 0 {
                return None;
            }
            input.held.set(input.held.get() & !button);
            send(shared, message, w.0 & 0xffff, w.0 >> 16 & 0xffff, point(l));
            if input.held.get() == 0 {
                let _ = unsafe { ReleaseCapture() };
                if !input.over.get() {
                    send(shared, WM_MOUSELEAVE, 0, 0, POINT::default());
                }
            }
            Some(LRESULT((message == WM_XBUTTONUP).into()))
        }
        WM_CAPTURECHANGED if input.held.get() != 0 && l.0 != shared.window.0 as isize => {
            input.held.set(0);
            send(shared, WM_MOUSELEAVE, 0, 0, POINT::default());
            None
        }
        WM_MOUSEWHEEL | WM_MOUSEHWHEEL if over && takes_wheel(shared, message) => {
            let mut at = point(l);
            let _ = unsafe { ScreenToClient(shared.window, &raw mut at) };
            // The turn has a sign.
            let turn = i32::from((w.0 >> 16) as u16 as i16) as u32;
            send(shared, message, w.0 & 0xffff, turn as usize, at);
            Some(LRESULT(0))
        }
        DM_POINTERHITTEST if over && takes_wheel(shared, WM_MOUSEWHEEL) => {
            Some(unsafe { DefWindowProcW(shared.window, message, w, l) })
        }
        WM_SETCURSOR if over && l.0 as u32 & 0xffff == HTCLIENT => {
            let View { composition, .. } = shared.view.borrow().clone()?;
            let cursor = value(|out| unsafe { composition.Cursor(out) });
            unsafe { SetCursor(Some(cursor)) };
            Some(LRESULT(1))
        }
        // The focus stays in the window when it goes to the page.
        WM_KILLFOCUS if unsafe { IsChild(shared.window, HWND(w.0 as *mut c_void)) }.as_bool() => {
            Some(LRESULT(0))
        }
        WM_ACTIVATE => {
            if w.0 as u32 & 0xffff == WA_INACTIVE {
                input.returns.set(input.has_focus());
                return None;
            }
            if !input.returns.take() {
                return None;
            }
            let answer = unsafe { DefSubclassProc(shared.window, message, w, l) };
            grab(shared);
            Some(answer)
        }
        WM_WINDOWPOSCHANGED => {
            // Its lists and menus are windows, which go where the page is.
            if let Some(View { controller, .. }) = shared.view.borrow().clone() {
                let _ = unsafe { controller.NotifyParentWindowPositionChanged() };
            }
            None
        }
        WM_TIMER if w.0 == input.id.get() => {
            shared.wait_for_visual();
            Some(LRESULT(0))
        }
        WM_NCDESTROY => {
            let answer = unsafe { DefSubclassProc(shared.window, message, w, l) };
            unwatch(shared);
            Some(answer)
        }
        _ if message == news() => {
            if let Some(framed) = &shared.framed {
                framed.settle();
            }
            // Other pages in the window hear it too.
            None
        }
        _ => None,
    }
}

fn press(shared: &Shared, message: u32, w: WPARAM, l: LPARAM) {
    let input = &shared.input;
    let at = point(l);
    // A framed page has a script of ours that tells.
    shared.last_used.set(Some(Instant::now()));
    input.held.set(input.held.get() | button(message, w));
    unsafe { SetCapture(shared.window) };
    if !input.focused.get() {
        input.focus(shared);
    }
    // The window does not ask Windows for double presses, so they are counted here.
    let is_second = input.last_press.get().is_some_and(|(before, when, from)| {
        let near = |a: i32, b: i32, most| (a - b).abs() <= unsafe { GetSystemMetrics(most) } / 2;
        before == message
            && when.elapsed().as_millis() <= unsafe { GetDoubleClickTime() }.into()
            && near(at.x, from.x, SM_CXDOUBLECLK)
            && near(at.y, from.y, SM_CYDOUBLECLK)
    });
    input.last_press.set((!is_second).then(|| (message, Instant::now(), at)));
    // Each button's second press comes two numbers after its first.
    let kind = if is_second { message + 2 } else { message };
    send(shared, kind, w.0 & 0xffff, w.0 >> 16 & 0xffff, at);
}

/// A page in the chat gives the wheel to the conversation, except sideways or over something of
/// its own that scrolls.
fn takes_wheel(shared: &Shared, message: u32) -> bool {
    message == WM_MOUSEHWHEEL || shared.framed.as_ref().is_none_or(|framed| framed.takes_wheel())
}

/// `at` is in the window. WebView2 names the kinds and the keys by Windows' own numbers.
fn send(shared: &Shared, message: u32, keys: usize, data: usize, at: POINT) {
    let Some(View { composition, .. }) = shared.view.borrow().clone() else { return };
    let place = shared.place.get();
    let at = if message == WM_MOUSELEAVE {
        at
    } else {
        POINT { x: at.x - place.left, y: at.y - place.top }
    };
    let kind = COREWEBVIEW2_MOUSE_EVENT_KIND(message as i32);
    let keys = COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS(keys as i32);
    let _ = unsafe { composition.SendMouseInput(kind, keys, data as u32, at) };
}

fn point(l: LPARAM) -> POINT {
    let part = |bits: isize| i32::from(bits as u16 as i16);
    POINT { x: part(l.0), y: part(l.0 >> 16) }
}

/// The `MK_` bit of the button a message is about.
fn button(message: u32, w: WPARAM) -> usize {
    match message {
        WM_LBUTTONDOWN | WM_LBUTTONUP => 0x01,
        WM_RBUTTONDOWN | WM_RBUTTONUP => 0x02,
        WM_MBUTTONDOWN | WM_MBUTTONUP => 0x10,
        _ if w.0 >> 16 & 0xffff == 1 => 0x20,
        _ => 0x40,
    }
}

/// The key as the rest of the app gets it from Rune.
pub fn key_event(code: u32) -> Option<KeyEvent> {
    let held = |key: VIRTUAL_KEY| unsafe { GetKeyState(key.0.into()) } < 0;
    let ctrl = held(VK_CONTROL);
    let mods = Mods {
        shift: held(VK_SHIFT),
        cmd: ctrl,
        alt: held(VK_MENU),
        ctrl,
        logo: held(VK_LWIN) || held(VK_RWIN),
    };
    let key = match VIRTUAL_KEY(code as u16) {
        VK_RETURN => Key::Enter,
        VK_TAB => Key::Tab,
        VK_BACK => Key::Backspace,
        VK_ESCAPE => Key::Escape,
        VK_DELETE => Key::Delete,
        VK_LEFT => Key::Left,
        VK_RIGHT => Key::Right,
        VK_UP => Key::Up,
        VK_DOWN => Key::Down,
        _ => {
            // The letter the key types on its own. The top bit marks a dead key.
            let letter = unsafe { MapVirtualKeyW(code, MAPVK_VK_TO_CHAR) } & 0xffff;
            let letter = char::from_u32(letter).filter(|letter| !letter.is_control())?;
            let letter = letter.to_lowercase().next()?;
            if ctrl { Key::Command(letter) } else { Key::Text(letter.to_string()) }
        }
    };
    Some(KeyEvent { key, mods })
}
