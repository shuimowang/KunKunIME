//! Demand-driven UI Automation. The provider never calls the application from
//! a COM thread or passes action pointers through HWND messages.
use super::*;
use accesskit::{ActionHandler, ActionRequest, ActivationHandler, TreeUpdate};
use accesskit_windows::{QueuedEvents, SubclassingAdapter};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};

pub(super) const WM_ACCESS: u32 = WM_APP + 3;

struct Wake(isize);
impl Wake {
    fn post(&self) {
        unsafe {
            let _ = PostMessageW(Some(HWND(self.0 as _)), WM_ACCESS, WPARAM(0), LPARAM(0));
        }
    }
}

impl ActivationHandler for Wake {
    fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
        // WM_GETOBJECT may arrive during layout. A placeholder lets the first
        // completed paint deliver a consistent tree, including focus and DPI.
        self.post();
        None
    }
}

struct Queue {
    wake: Wake,
    sender: SyncSender<ActionRequest>,
}

impl ActionHandler for Queue {
    fn do_action(&mut self, request: ActionRequest) {
        if self.sender.try_send(request).is_ok() {
            self.wake.post();
        }
    }
}

pub(super) struct WindowAccess {
    provider: SubclassingAdapter,
    receiver: Receiver<ActionRequest>,
}

impl WindowAccess {
    pub(super) fn new(hwnd: HWND) -> Self {
        let (sender, receiver) = sync_channel(32);
        let wake = || Wake(hwnd.0 as isize);
        Self {
            provider: SubclassingAdapter::new(
                hwnd,
                wake(),
                Queue {
                    wake: wake(),
                    sender,
                },
            ),
            receiver,
        }
    }

    pub(super) fn update(&mut self, handler: &dyn AppHandler) -> Option<QueuedEvents> {
        self.provider
            .update_if_active(|| handler.accessibility_tree())
    }
}

pub(super) unsafe fn dispatch(hwnd: HWND) {
    let close = {
        let Some(state) = state_from(hwnd) else {
            return;
        };
        let Some(provider) = state.accessibility.as_ref() else {
            return;
        };
        if let Ok(request) = provider.receiver.try_recv() {
            let _guard = super::super::EventDispatchGuard::enter();
            state.handler.on_accessibility(request);
        }
        state.handler.wants_close()
    };
    let _ = InvalidateRect(Some(hwnd), None, false);
    sync_ime(hwnd, false);
    apply_window_op(hwnd);
    apply_dialog_request(hwnd);
    if close {
        destroy_window(hwnd);
    }
}
