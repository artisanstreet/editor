use super::Path;
use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2::{rc::Retained, runtime::AnyObject};
use std::cell::RefCell;
use std::ffi::c_void;

#[link(name = "Network", kind = "framework")]
unsafe extern "C" {
    fn nw_path_monitor_create() -> *mut AnyObject;
    fn nw_path_monitor_set_update_handler(monitor: *const AnyObject, handler: *mut c_void);
    fn nw_path_monitor_set_queue(monitor: *const AnyObject, queue: *const c_void);
    fn nw_path_monitor_start(monitor: *const AnyObject);
    fn nw_path_monitor_cancel(monitor: *const AnyObject);
    fn nw_path_get_status(path: *const AnyObject) -> i32;
    fn nw_path_is_equal(first: *const AnyObject, second: *const AnyObject) -> bool;
}

pub(super) fn hidden() -> bool {
    false
}

pub(super) struct Listener(Retained<AnyObject>);

impl Listener {
    pub(super) fn new(path: Path) -> Self {
        let current = RefCell::new(None::<Retained<AnyObject>>);
        let handler = RcBlock::new(move |next: *mut AnyObject| {
            let mut previous = current.borrow_mut();
            if previous
                .as_ref()
                .is_some_and(|last| unsafe { nw_path_is_equal(Retained::as_ptr(last), next) })
            {
                return;
            }
            *previous = unsafe { Retained::retain(next) };
            let status = unsafe { nw_path_get_status(next) };
            path.update(matches!(status, 1 | 3));
        });
        let monitor = unsafe { nw_path_monitor_create() };
        let owner = unsafe { Retained::from_raw(monitor) }
            .expect("invariant: Network.framework creates a default path monitor");
        unsafe {
            nw_path_monitor_set_queue(monitor, std::ptr::from_ref(DispatchQueue::main()).cast());
            nw_path_monitor_set_update_handler(monitor, RcBlock::as_ptr(&handler).cast());
            nw_path_monitor_start(monitor);
        }
        Self(owner)
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        unsafe { nw_path_monitor_cancel(Retained::as_ptr(&self.0)) };
    }
}
