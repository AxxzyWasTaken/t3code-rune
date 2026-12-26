use std::ptr::NonNull;

use rune_objc::app_kit::NSRunningApplication;
use rune_objc::foundation::{NSNotification, NSNotificationCenter};
use rune_objc::{NSString, RcBlock};

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn DisableSecureEventInput() -> i32;
}

fn release() {
    // Carbon removes one claim by this process per success and returns -50 when none remain.
    // SAFETY: The call takes no pointers and cannot release another process's claims.
    while unsafe { DisableSecureEventInput() } == 0 {}
}

pub(super) fn window_blurred() {
    // Rune may deliver the blur after deactivation or while another T3 window takes focus.
    if !rune::is_headless() && !NSRunningApplication::current_application().is_active() {
        release();
    }
}

/// The last window can lose focus or close while the app is still active. In that case
/// only the app gets a notification when the user switches away.
pub(super) fn watch_deactivation() {
    let center = NSNotificationCenter::default_center();
    let name = NSString::from_str("NSApplicationDidResignActiveNotification");
    let block = RcBlock::new(|_: NonNull<NSNotification>| release());
    // SAFETY: The center copies this capture-free block. It stays registered for the app's lifetime.
    unsafe { center.add_observer_for_name(Some(&name), None, None, &block) };
}
