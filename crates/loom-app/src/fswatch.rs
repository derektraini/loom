//! Which folders may have changed, from macOS file system events (FSEvents), so the Files tab
//! reads only those again. An event comes when the writer closes the file, so a file that a process
//! of this user holds open for writing counts as changed too. A write through a memory map whose
//! file is closed can go unseen: callers keep a slower check of their own.

/// A file's size and time of change in Unix seconds, through links; zeros when it is not there.
pub fn stamp(file: &std::path::Path) -> (u64, i64) {
    file.metadata().map_or((0, 0), |m| (m.len(), m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64)))
}

/// No events off macOS: the caller reads every folder.
#[cfg(not(target_os = "macos"))]
pub struct Watch;
#[cfg(not(target_os = "macos"))]
impl Watch {
    pub fn new(_: &[std::path::PathBuf]) -> Option<Watch> { None }
    pub fn take_changed(&self) -> Vec<bool> { Vec::new() }
}
#[cfg(target_os = "macos")]
pub use mac::Watch;

#[cfg(target_os = "macos")]
mod mac {
    use objc2_foundation::{NSArray, NSString};
    use std::ffi::{CStr, CString, OsStr, c_char, c_void};
    use std::os::unix::ffi::OsStrExt;
    use std::path::{Path, PathBuf};
    use std::ptr::null;
    use std::sync::atomic::{AtomicBool, Ordering};

    type Callback = extern "C" fn(*const c_void, *const Shared, usize, *const *const c_char, *const u32, *const u64);
    #[link(name = "CoreServices", kind = "framework")]
    unsafe extern "C" {
        fn FSEventStreamCreate(alloc: *const c_void, cb: Callback, cx: *const [*const c_void; 5], paths: *const c_void, since: u64, latency: f64, flags: u32) -> *mut c_void;
        fn FSEventStreamSetDispatchQueue(stream: *mut c_void, queue: *mut c_void);
        fn FSEventStreamStart(stream: *mut c_void) -> u8;
        fn FSEventStreamFlushSync(stream: *mut c_void);
        fn FSEventStreamStop(stream: *mut c_void);
        fn FSEventStreamInvalidate(stream: *mut c_void);
        fn FSEventStreamRelease(stream: *mut c_void);
        fn dispatch_queue_create(label: *const c_char, attr: *const c_void) -> *mut c_void;
        fn dispatch_sync_f(queue: *mut c_void, cx: *mut c_void, work: unsafe extern "C" fn(*mut c_void));
        fn dispatch_release(queue: *mut c_void);
    }
    /// Flags of an event whose path does not say all that changed (dropped events, a moved root).
    const LOST: u32 = 0x1 | 0x2 | 0x4 | 0x8 | 0x20 | 0x40 | 0x80;

    /// The folders whose changes can change what git says about `cwd`: the folder, and for a linked
    /// worktree its git folder (the index) and the repository's `info` (`exclude`). None where
    /// events cannot be trusted: a `.git` that does not read, or a network volume, where other
    /// computers write.
    fn folders(cwd: &Path) -> Option<Vec<PathBuf>> {
        let mut out = vec![cwd.canonicalize().ok()?];
        let mut volumes = out.clone();
        if let Ok(link) = std::fs::read_to_string(cwd.join(".git")) {
            let git = cwd.join(link.trim().strip_prefix("gitdir: ")?).canonicalize().ok()?;
            let common = std::fs::read_to_string(git.join("commondir")).map_or_else(|_| git.clone(), |c| git.join(c.trim())).canonicalize().ok()?;
            out.extend([common.join("info"), git.clone()]);
            volumes.extend([common, git]);
        }
        let local = volumes.iter().all(|p| CString::new(p.as_os_str().as_bytes()).is_ok_and(|c| {
            // SAFETY: `statfs` fills the zeroed struct it is given, which plain integers make valid.
            unsafe {
                let mut fs = std::mem::zeroed::<libc::statfs>();
                libc::statfs(c.as_ptr(), &raw mut fs) == 0 && fs.f_flags & libc::MNT_LOCAL as u32 != 0
            }
        }));
        local.then_some(out)
    }

    struct Shared {
        /// Each watched folder, and the place in [`Watch::new`]'s list it is for.
        roots: Vec<(usize, PathBuf)>,
        changed: Vec<AtomicBool>,
    }

    impl Shared {
        /// Marks what `path` is in; false when it is in none of the folders.
        fn mark(&self, path: &CStr) -> bool {
            let path = Path::new(OsStr::from_bytes(path.to_bytes()));
            self.roots.iter().filter(|(_, r)| path.starts_with(r)).map(|(i, _)| self.changed[*i].store(true, Ordering::Release)).count() > 0
        }
    }

    extern "C" fn on_events(_: *const c_void, shared: *const Shared, n: usize, paths: *const *const c_char, flags: *const u32, _: *const u64) {
        for i in 0..n {
            // SAFETY: `Watch` keeps `shared` until no callback can run, and FSEvents passes `n` C
            // strings and `n` flags.
            let (shared, path, flags) = unsafe { (&*shared, CStr::from_ptr(*paths.add(i)), *flags.add(i)) };
            if flags & LOST != 0 || !shared.mark(path) {
                shared.changed.iter().for_each(|c| c.store(true, Ordering::Release));
            }
        }
    }

    /// `vnode_fdinfowithpath` of `<sys/proc_info.h>`, which `libc` does not have.
    #[repr(C)]
    struct OpenFile { flags: u32, status: u32, offset: i64, kind: i32, guard: u32, node: libc::vnode_info_path }
    const FWRITE: u32 = 2;

    /// Marks the folders of every file that a process of this user holds open for writing.
    fn mark_open_files(shared: &Shared) {
        let (mut pids, one) = (vec![0_i32; 16_384], size_of::<OpenFile>() as i32);
        // SAFETY: each call writes at most the size it is given into a live buffer of plain
        // integers, and the kernel ends `vip_path` with a NUL.
        unsafe {
            let n = libc::proc_listallpids(pids.as_mut_ptr().cast(), size_of_val(&pids[..]) as i32);
            let mut fds = vec![std::mem::zeroed::<libc::proc_fdinfo>(); 8_192];
            let mut file = std::mem::zeroed::<OpenFile>();
            for &pid in pids.iter().take(n.max(0) as usize) {
                let n = libc::proc_pidinfo(pid, libc::PROC_PIDLISTFDS, 0, fds.as_mut_ptr().cast(), size_of_val(&fds[..]) as i32);
                for fd in fds.iter().take(n.max(0) as usize / size_of::<libc::proc_fdinfo>()).filter(|f| f.proc_fdtype == libc::PROX_FDTYPE_VNODE as u32) {
                    if libc::proc_pidfdinfo(pid, fd.proc_fd, 2 /* PROC_PIDFDVNODEPATHINFO */, (&raw mut file).cast(), one) == one && file.flags & FWRITE != 0 {
                        shared.mark(CStr::from_ptr(file.node.vip_path.as_ptr().cast()));
                    }
                }
            }
        }
    }

    /// Watches a list of folders until dropped.
    pub struct Watch { stream: *mut c_void, queue: *mut c_void, shared: Box<Shared> }

    // SAFETY: the FSEvents and dispatch calls used here may come from any thread, and `Shared`
    // changes only through atomics.
    unsafe impl Send for Watch {}

    impl Watch {
        /// None when one of the folders cannot be watched.
        pub fn new(paths: &[PathBuf]) -> Option<Watch> {
            let found = paths.iter().map(|p| folders(p)).collect::<Option<Vec<_>>>()?;
            let roots: Vec<(usize, PathBuf)> = found.into_iter().enumerate().flat_map(|(i, f)| f.into_iter().map(move |p| (i, p))).collect();
            let names = roots.iter().map(|(_, p)| p.to_str().map(NSString::from_str)).collect::<Option<Vec<_>>>().filter(|n| !n.is_empty())?;
            let names = NSArray::from_retained_slice(&names);
            let shared = Box::new(Shared { roots, changed: paths.iter().map(|_| AtomicBool::new(false)).collect() });
            // SAFETY: an `NSArray` of `NSString` is a `CFArray` of `CFString`; the context is copied;
            // `shared` is boxed, so its address holds until `drop` has ended the stream.
            unsafe {
                let cx = [null(), (&raw const *shared).cast(), null(), null(), null()];
                let stream = FSEventStreamCreate(null(), on_events, &raw const cx, (&raw const *names).cast(), u64::MAX /* since now */, 2.0, 0x4 /* watch root */);
                if stream.is_null() { return None; }
                let queue = dispatch_queue_create(c"loom-fswatch".as_ptr(), null());
                FSEventStreamSetDispatchQueue(stream, queue);
                let watch = Watch { stream, queue, shared };
                (FSEventStreamStart(stream) != 0).then_some(watch)
            }
        }

        /// By folder: whether it may have changed since the last call. An event comes some
        /// milliseconds after its change, so the newest changes may count for the next call.
        pub fn take_changed(&self) -> Vec<bool> {
            // Before the events: a file closed between the two has sent its event.
            mark_open_files(&self.shared);
            // SAFETY: the stream is started, and this is never its own queue.
            unsafe { FSEventStreamFlushSync(self.stream) };
            self.shared.changed.iter().map(|c| c.swap(false, Ordering::AcqRel)).collect()
        }
    }

    impl Drop for Watch {
        fn drop(&mut self) {
            // SAFETY: the stream and queue are live and released once. The queue releases the stream
            // after a callback that is still running, so none can read `shared` after this.
            unsafe {
                FSEventStreamStop(self.stream);
                FSEventStreamInvalidate(self.stream);
                dispatch_sync_f(self.queue, self.stream, FSEventStreamRelease);
                dispatch_release(self.queue);
            }
        }
    }
}
