//! macOS IOKit sleep/wake observer (`IORegisterForSystemPower`).
//!
//! Runs on a dedicated CFRunLoop thread only when enabled by real desktop launches (`HubOptions::power_monitor`).
//! On `kIOMessageSystemWillSleep`, forwards `HubMsg::SystemWillSleep(Some(ack))` to the hub actor,
//! waits up to [`WILL_SLEEP_ACK_TIMEOUT`] (3 s) for graceful interrupt + atomic `SleepCheckpoint`
//! persistence, and always calls `IOAllowPowerChange` so macOS sleep is never blocked.

use super::HubMsg;
use std::sync::mpsc::Sender;

/// Handle to a running OS power-event observer; stopped cleanly on hub shutdown.
pub(crate) struct PowerMonitor {
    #[cfg(target_os = "macos")]
    run_loop: std::sync::Arc<std::sync::Mutex<Option<usize>>>,
    #[cfg(target_os = "macos")]
    join: Option<std::thread::JoinHandle<()>>,
}

impl PowerMonitor {
    #[cfg(target_os = "macos")]
    pub(crate) fn spawn(hub_tx: Sender<HubMsg>) -> Option<Self> {
        let run_loop = std::sync::Arc::new(std::sync::Mutex::new(None::<usize>));
        let rl_slot = std::sync::Arc::clone(&run_loop);
        let join = std::thread::Builder::new()
            .name("loom-power".into())
            .spawn(move || macos::run_loop(hub_tx, rl_slot))
            .ok()?;
        Some(Self { run_loop, join: Some(join) })
    }

    #[cfg(not(target_os = "macos"))]
    pub(crate) fn spawn(_hub_tx: Sender<HubMsg>) -> Option<Self> {
        None
    }

    pub(crate) fn shutdown(mut self) {
        #[cfg(target_os = "macos")]
        {
            if let Some(ptr) = self.run_loop.lock().unwrap_or_else(|e| e.into_inner()).take() {
                macos::stop_run_loop(ptr);
            }
            if let Some(j) = self.join.take() {
                let _ = j.join();
            }
        }
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use super::HubMsg;
    use std::ffi::c_void;
    use std::sync::mpsc::{self, Sender};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    const K_IO_MESSAGE_CAN_SYSTEM_SLEEP: u32 = 0xe000_0270;
    const K_IO_MESSAGE_SYSTEM_WILL_SLEEP: u32 = 0xe000_0280;
    const K_IO_MESSAGE_SYSTEM_HAS_POWERED_ON: u32 = 0xe000_0300;
    /// Bounded wait for Hub graceful interrupt + `SleepCheckpoint` write (well under IOKit's 30 s limit).
    const WILL_SLEEP_ACK_TIMEOUT: Duration = Duration::from_secs(3);

    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        fn IORegisterForSystemPower(
            refcon: *mut c_void,
            notify_port_ref: *mut *mut c_void,
            callback: extern "C" fn(*mut c_void, u32, u32, *mut c_void),
            notifier: *mut u32,
        ) -> u32;
        fn IONotificationPortGetRunLoopSource(notify: *mut c_void) -> *mut c_void;
        fn IONotificationPortDestroy(notify: *mut c_void);
        fn IOAllowPowerChange(kernel_port: u32, notification_id: isize) -> i32;
        fn IODeregisterForSystemPower(notifier: *mut u32) -> i32;
        fn IOServiceClose(connect: u32) -> i32;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        static kCFRunLoopDefaultMode: *const c_void;
        fn CFRunLoopGetCurrent() -> *mut c_void;
        fn CFRunLoopAddSource(rl: *mut c_void, source: *mut c_void, mode: *const c_void);
        fn CFRunLoopRun();
        fn CFRunLoopStop(rl: *mut c_void);
    }

    struct PowerCtx {
        root_port: u32,
        tx: Sender<HubMsg>,
    }

    extern "C" fn power_callback(refcon: *mut c_void, _service: u32, msg_type: u32, msg_arg: *mut c_void) {
        if refcon.is_null() {
            return;
        }
        // SAFETY: `refcon` points to the heap-allocated `PowerCtx` that lives until after
        // `CFRunLoopRun` returns and `IODeregisterForSystemPower` completes.
        let ctx = unsafe { &*(refcon as *const PowerCtx) };
        match msg_type {
            K_IO_MESSAGE_CAN_SYSTEM_SLEEP => {
                // SAFETY: `root_port` is valid for the lifetime of this power registration.
                unsafe {
                    IOAllowPowerChange(ctx.root_port, msg_arg as isize);
                }
            }
            K_IO_MESSAGE_SYSTEM_WILL_SLEEP => {
                let (ack_tx, ack_rx) = mpsc::channel();
                if ctx.tx.send(HubMsg::SystemWillSleep(Some(ack_tx))).is_ok() {
                    let _ = ack_rx.recv_timeout(WILL_SLEEP_ACK_TIMEOUT);
                }
                // SAFETY: Always acknowledge so macOS sleep is never stalled past IOKit's timeout.
                unsafe {
                    IOAllowPowerChange(ctx.root_port, msg_arg as isize);
                }
            }
            K_IO_MESSAGE_SYSTEM_HAS_POWERED_ON => {
                let _ = ctx.tx.send(HubMsg::SystemDidWake);
            }
            _ => {}
        }
    }

    pub(super) fn run_loop(tx: Sender<HubMsg>, rl_slot: Arc<Mutex<Option<usize>>>) {
        let mut notify_port: *mut c_void = std::ptr::null_mut();
        let mut notifier: u32 = 0;
        let ctx = Box::new(PowerCtx { root_port: 0, tx });
        let ctx_ptr = Box::into_raw(ctx);
        // SAFETY: `ctx_ptr`, `notify_port`, and `notifier` are valid owned pointers; `root_port`
        // is initialized before entering `CFRunLoopRun`, so the callback always sees it initialized.
        let root_port = unsafe { IORegisterForSystemPower(ctx_ptr as *mut c_void, &mut notify_port, power_callback, &mut notifier) };
        if root_port == 0 || notify_port.is_null() {
            // SAFETY: Registration failed; reclaim `ctx_ptr` immediately.
            let _ = unsafe { Box::from_raw(ctx_ptr) };
            return;
        }
        // SAFETY: `ctx_ptr` is uniquely owned here before the run loop starts dispatching callbacks.
        unsafe {
            (*ctx_ptr).root_port = root_port;
            let rl = CFRunLoopGetCurrent();
            let source = IONotificationPortGetRunLoopSource(notify_port);
            if !rl.is_null() && !source.is_null() {
                CFRunLoopAddSource(rl, source, kCFRunLoopDefaultMode);
                *rl_slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(rl as usize);
                CFRunLoopRun();
            }
            *rl_slot.lock().unwrap_or_else(|e| e.into_inner()) = None;
            IODeregisterForSystemPower(&mut notifier);
            IOServiceClose(root_port);
            IONotificationPortDestroy(notify_port);
            let _ = Box::from_raw(ctx_ptr);
        }
    }

    pub(super) fn stop_run_loop(ptr: usize) {
        let rl = ptr as *mut c_void;
        if !rl.is_null() {
            // SAFETY: `CFRunLoopStop` is explicitly thread-safe in CoreFoundation; `rl` stays valid
            // until after `CFRunLoopRun` exits on the `loom-power` thread.
            unsafe {
                CFRunLoopStop(rl);
            }
        }
    }
}
