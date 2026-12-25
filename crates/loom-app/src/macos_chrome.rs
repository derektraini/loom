//! macOS traffic-light placement for Loom's sidebar modes: standard horizontal at `(16, 25)`
//! for Expanded, Hidden, and full-window Settings pages, and stacked vertically centered on
//! the 56 pt slim icon-only sidebar rail (matching Search Browser).
//!
//! AppKit resets standard window button positions on titlebar `-layout` (window resize,
//! appearance change, zoom, fullscreen exit). On macOS, this module hooks `-layout` on the
//! titlebar views' own AppKit classes (below any `NSKVONotifying_` KVO subclass) and reapplies
//! the active [`TrafficLightLayout`] after AppKit finishes laying out.

/// Standard horizontal Close-button top-left in points from the window's top-left.
pub const HORIZONTAL_ORIGIN: (f32, f32) = (16.0, 25.0);
/// Top inset of the vertical Close (red) button in points from the window's top edge.
pub const VERTICAL_TOP_Y: f32 = 14.0;
/// Vertical gap between traffic-light discs in points when stacked in the slim rail.
pub const VERTICAL_GAP: f32 = 7.0;
/// Extra clearance below the vertical Zoom (green) button so the titlebar container never clips
/// it and first rail icons sit cleanly below.
pub const VERTICAL_BOTTOM_PAD: f32 = 10.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrafficLightLayout {
    /// Standard horizontal row at [`HORIZONTAL_ORIGIN`].
    Horizontal,
    /// Vertically stacked (Close, Miniaturize, Zoom top-to-bottom), centered in `rail_width` pt.
    Vertical { rail_width: u16 },
}

/// Geometry `[x, y, w, h]` of `[Close, Miniaturize, Zoom]` in window points when stacked
/// vertically inside a `rail_width`-pt slim sidebar rail.
pub fn vertical_rects(rail_width: f32, btn_size: f32) -> [[f32; 4]; 3] {
    let x = ((rail_width - btn_size) * 0.5).round();
    let pitch = btn_size + VERTICAL_GAP;
    std::array::from_fn(|i| [x, VERTICAL_TOP_Y + i as f32 * pitch, btn_size, btn_size])
}

/// Required titlebar container height in points for the vertical stack.
pub fn vertical_container_height(btn_size: f32) -> f32 {
    let rects = vertical_rects(crate::rail::SIDEBAR_COLLAPSED, btn_size);
    rects[2][1] + rects[2][3] + VERTICAL_BOTTOM_PAD
}

/// AppKit `[x, y, w, h]` frame (bottom-up window coordinates) for `NSTitlebarContainerView`.
///
/// In `Vertical` mode, width is strictly bounded to `rail_width` (56 pt) so the taller 80 pt
/// titlebar container covers only the slim sidebar rail and never intercepts hit-testing,
/// clicks, or titlebar double-click zoom over the main toolbar (`x >= 56 pt`) or content pane.
pub fn container_frame(win_size: (f32, f32), btn_size: f32, layout: TrafficLightLayout) -> [f32; 4] {
    let (win_w, win_h) = win_size;
    match layout {
        TrafficLightLayout::Horizontal => {
            let h = btn_size + 2.0 * HORIZONTAL_ORIGIN.1;
            [0.0, win_h - h, win_w, h]
        }
        TrafficLightLayout::Vertical { rail_width } => {
            let h = vertical_container_height(btn_size);
            [0.0, win_h - h, f32::from(rail_width), h]
        }
    }
}

/// Pure sync state transition for [`sync`]: returns whether AppKit placement should run now,
/// and clears any recorded layout while `full_screen` so exiting fullscreen always re-places
/// and installs `-layout` hooks.
pub(crate) fn should_place(recorded: &mut Option<TrafficLightLayout>, desired: TrafficLightLayout, full_screen: bool) -> bool {
    if full_screen {
        *recorded = None;
        return false;
    }
    *recorded != Some(desired)
}

/// Synchronize live macOS window traffic lights with `layout`. No-op on non-macOS and in
/// headless runs.
pub fn sync(layout: TrafficLightLayout) {
    #[cfg(target_os = "macos")]
    mac::sync(layout);
    #[cfg(not(target_os = "macos"))]
    let _ = layout;
}

/// Measured trailing edge of the horizontal Zoom button on live macOS (for zero-jump layout
/// when transitioning from Vertical back to Horizontal), or `None` in headless / non-macOS runs.
pub fn horizontal_inset() -> Option<f32> {
    #[cfg(target_os = "macos")]
    {
        mac::horizontal_inset()
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use super::{HORIZONTAL_ORIGIN, TrafficLightLayout, container_frame, should_place, vertical_rects};
    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, AnyObject, Bool, Sel};
    use objc2::{MainThreadMarker, msg_send, sel};
    use objc2_app_kit::{NSApplication, NSView, NSWindow, NSWindowButton, NSWindowStyleMask};
    use objc2_foundation::NSPoint;
    use std::cell::{Cell, RefCell};
    use std::collections::{HashMap, HashSet};
    use std::ffi::{c_char, c_void};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    unsafe extern "C" {
        fn class_getInstanceMethod(class: *const AnyClass, selector: Sel) -> *const c_void;
        fn method_getImplementation(method: *const c_void) -> *const c_void;
        fn method_getTypeEncoding(method: *const c_void) -> *const c_char;
        fn method_setImplementation(method: *const c_void, imp: *const c_void) -> *const c_void;
        fn class_addMethod(class: *const AnyClass, selector: Sel, imp: *const c_void, types: *const c_char) -> Bool;
        fn imp_implementationWithBlock(block: *const c_void) -> *const c_void;
        fn imp_removeBlock(imp: *const c_void) -> Bool;
    }

    thread_local! {
        static LAYOUTS: RefCell<HashMap<usize, TrafficLightLayout>> = RefCell::default();
        static PLACING: Cell<bool> = const { Cell::new(false) };
        static HORIZONTAL_PITCH: Cell<Option<f64>> = const { Cell::new(None) };
        static HORIZONTAL_INSET: Cell<Option<f32>> = const { Cell::new(None) };
    }

    static HOOKED: Mutex<Option<HashSet<usize>>> = Mutex::new(None);

    pub(super) fn horizontal_inset() -> Option<f32> {
        HORIZONTAL_INSET.with(Cell::get)
    }

    pub(super) fn sync(layout: TrafficLightLayout) {
        if rune::tooling::headless_run().is_some() {
            return;
        }
        let Some(mtm) = MainThreadMarker::new() else { return };
        let app = NSApplication::sharedApplication(mtm);
        let windows = app.windows();
        let wanted = NSWindowStyleMask::Titled | NSWindowStyleMask::FullSizeContentView;
        for win in windows.iter() {
            if !win.styleMask().contains(wanted) {
                continue;
            }
            let ptr = Retained::as_ptr(&win) as usize;
            let full_screen = win.styleMask().contains(NSWindowStyleMask::FullScreen);
            let mut recorded = LAYOUTS.with(|m| m.borrow().get(&ptr).copied());
            let run = should_place(&mut recorded, layout, full_screen);
            if full_screen {
                LAYOUTS.with(|m| m.borrow_mut().remove(&ptr));
                continue;
            }
            if run && place_in(&win, layout) {
                LAYOUTS.with(|m| m.borrow_mut().insert(ptr, layout));
            }
        }
    }

    fn place_in(win: &NSWindow, layout: TrafficLightLayout) -> bool {
        if win.styleMask().contains(NSWindowStyleMask::FullScreen) {
            return false;
        }
        let buttons = [NSWindowButton::CloseButton, NSWindowButton::MiniaturizeButton, NSWindowButton::ZoomButton]
            .map(|b| win.standardWindowButton(b));
        let [Some(close), Some(mini), Some(zoom)] = buttons else { return false };
        // SAFETY: AppKit's standard window buttons live in the main-thread view hierarchy.
        let Some(parent) = (unsafe { close.superview() }) else { return false };
        // SAFETY: `parent` is a live `NSView` in AppKit's titlebar hierarchy on the main thread.
        let Some(container) = (unsafe { parent.superview() }) else { return false };
        // SAFETY: `parent` and `container` are live main-thread `NSView`s.
        unsafe {
            hold(&parent);
            hold(&container);
        }
        if PLACING.with(|p| p.replace(true)) {
            return false;
        }
        let btn_w = close.frame().size.width;
        let btn_h = close.frame().size.height;
        let measured_pitch = (mini.frame().origin.x - close.frame().origin.x).abs();
        let pitch = if measured_pitch > 1.0 {
            HORIZONTAL_PITCH.with(|p| p.set(Some(measured_pitch)));
            measured_pitch
        } else {
            HORIZONTAL_PITCH.with(Cell::get).unwrap_or(if btn_w >= 13.5 { 23.0 } else { 20.0 })
        };
        let inset = f64::from(HORIZONTAL_ORIGIN.0) + 2.0 * pitch + btn_w;
        HORIZONTAL_INSET.with(|h| h.set(Some(inset as f32)));

        let win_size = (win.frame().size.width as f32, win.frame().size.height as f32);
        let [cx, cy, cw, ch] = container_frame(win_size, btn_h as f32, layout);
        let mut frame = container.frame();
        frame.origin.x = f64::from(cx);
        frame.origin.y = f64::from(cy);
        frame.size.width = f64::from(cw);
        frame.size.height = f64::from(ch);
        container.setFrame(frame);
        let bounds = container.bounds();
        parent.setFrame(bounds);
        match layout {
            TrafficLightLayout::Horizontal => {
                let (x, y) = (f64::from(HORIZONTAL_ORIGIN.0), f64::from(HORIZONTAL_ORIGIN.1));
                for (i, b) in [close, mini, zoom].iter().enumerate() {
                    b.setFrameOrigin(NSPoint::new(x + i as f64 * pitch, y));
                }
            }
            TrafficLightLayout::Vertical { rail_width } => {
                let rects = vertical_rects(f32::from(rail_width), btn_h as f32);
                let parent_h = parent.bounds().size.height;
                let flipped = parent.isFlipped();
                for (i, b) in [close, mini, zoom].iter().enumerate() {
                    let bx = f64::from(rects[i][0]);
                    let top_y = f64::from(rects[i][1]);
                    let by = if flipped { top_y } else { parent_h - top_y - b.frame().size.height };
                    b.setFrameOrigin(NSPoint::new(bx, by));
                }
            }
        }
        PLACING.with(|p| p.set(false));
        true
    }

    unsafe fn after_layout(this: *mut AnyObject) {
        if this.is_null() || PLACING.try_with(Cell::get).unwrap_or(true) {
            return;
        }
        if LAYOUTS.try_with(|m| m.borrow().is_empty()).unwrap_or(true) {
            return;
        }
        // SAFETY: `after_layout` is invoked by AppKit on a live main-thread titlebar `NSView`.
        let view = unsafe { &*(this.cast::<NSView>()) };
        let Some(win) = view.window() else { return };
        let ptr = Retained::as_ptr(&win) as usize;
        let Some(layout) = LAYOUTS.try_with(|m| m.borrow().get(&ptr).copied()).ok().flatten() else { return };
        let _ = place_in(&win, layout);
    }

    fn own_class(object: &AnyObject) -> Option<&'static AnyClass> {
        std::iter::successors(Some(object.class()), |c| c.superclass())
            .find(|c| !c.name().to_bytes().starts_with(b"NSKVONotifying_"))
    }

    unsafe fn hold(view: &NSView) {
        let Some(class) = own_class(view) else { return };
        let key = class as *const AnyClass as usize;
        let mut guard = HOOKED.lock().unwrap_or_else(|e| e.into_inner());
        let hooked = guard.get_or_insert_with(HashSet::new);
        if hooked.contains(&key) {
            return;
        }
        let selector = sel!(layout);
        // SAFETY: `class` is a registered Objective-C class, `HOOKED` serializes installation,
        // and each block matches `-(void)layout`'s ABI (`void (^)(id)`).
        unsafe {
            let method = class_getInstanceMethod(class, selector);
            if method.is_null() {
                return;
            }
            let parent = class.superclass();
            let parent_method = parent.map_or(std::ptr::null(), |p| class_getInstanceMethod(p, selector));
            if method != parent_method {
                let original = Arc::new(AtomicUsize::new(method_getImplementation(method) as usize));
                let call = original.clone();
                let block = block2::RcBlock::new(move |this: *mut AnyObject| {
                    let imp: unsafe extern "C" fn(*mut AnyObject, Sel) = std::mem::transmute(call.load(Ordering::Acquire));
                    imp(this, sel!(layout));
                    after_layout(this);
                });
                let imp = imp_implementationWithBlock(block2::RcBlock::as_ptr(&block).cast());
                if imp.is_null() {
                    return;
                }
                let prev = method_setImplementation(method, imp);
                original.store(prev as usize, Ordering::Release);
                hooked.insert(key);
            } else if let Some(parent) = parent {
                let types = method_getTypeEncoding(method);
                let block = block2::RcBlock::new(move |this: *mut AnyObject| {
                    if !this.is_null() {
                        let _: () = msg_send![super(&*this, parent), layout];
                        after_layout(this);
                    }
                });
                let imp = imp_implementationWithBlock(block2::RcBlock::as_ptr(&block).cast());
                if imp.is_null() {
                    return;
                }
                if class_addMethod(class, selector, imp, types).as_bool() {
                    hooked.insert(key);
                } else {
                    imp_removeBlock(imp);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vertical_stack_centers_on_slim_rail_spine_without_border_overlap() {
        let rail_w = crate::rail::SIDEBAR_COLLAPSED;
        for btn_size in [12.0_f32, 14.0_f32] {
            let rects = vertical_rects(rail_w, btn_size);
            for (i, r) in rects.iter().enumerate() {
                let center_x = r[0] + r[2] * 0.5;
                assert!((center_x - 28.0).abs() <= 0.5, "button {i} center {center_x} != 28.0");
                assert!(r[0] >= 16.0, "button {i} has clean left margin: {}", r[0]);
                assert!(r[0] + r[2] <= rail_w - 16.0, "button {i} stays well inside {rail_w} pt rail");
            }
            assert!(rects[1][1] > rects[0][1] + rects[0][3], "mini sits cleanly below close");
            assert!(rects[2][1] > rects[1][1] + rects[1][3], "zoom sits cleanly below mini");
        }
    }

    #[test]
    fn vertical_container_clips_to_rail_width_so_toolbar_is_never_covered() {
        let vert = container_frame((1280.0, 800.0), 14.0, TrafficLightLayout::Vertical { rail_width: 56 });
        assert_eq!(vert[0], 0.0);
        assert_eq!(vert[2], 56.0, "vertical titlebar container must never extend over the main toolbar (x >= 56)");
        assert_eq!(vert[3], vertical_container_height(14.0));
        assert_eq!(vert[1], 800.0 - vert[3]);

        let horiz = container_frame((1280.0, 800.0), 14.0, TrafficLightLayout::Horizontal);
        assert_eq!(horiz[0], 0.0);
        assert_eq!(horiz[2], 1280.0, "horizontal mode restores full window width");
        assert_eq!(horiz[3], 64.0);
    }

    #[test]
    fn fullscreen_launch_and_exit_always_replaces_vertical_lights() {
        let slim = TrafficLightLayout::Vertical { rail_width: 56 };
        let mut recorded = None;
        // Launching in fullscreen must not record the layout or place.
        assert!(!should_place(&mut recorded, slim, true));
        assert_eq!(recorded, None);
        // Exiting fullscreen immediately triggers placement.
        assert!(should_place(&mut recorded, slim, false));
        recorded = Some(slim);
        // Steady state does not re-place redundantly.
        assert!(!should_place(&mut recorded, slim, false));
        // Entering fullscreen clears recorded state so exiting later re-places Slim.
        assert!(!should_place(&mut recorded, slim, true));
        assert_eq!(recorded, None);
        assert!(should_place(&mut recorded, slim, false));
    }
}
