//! What a program leaves behind when it dies (Windows).
//!
//! [`install`] makes the program write a report with a small minidump
//! (threads, stacks, loaded modules: a few hundred KiB, no memory of the
//! game) into the [`Outbox`] when it takes an unhandled exception, and a
//! report with the panic's message and backtrace when it panics (release
//! builds abort on a panic, which skips the exception filter, so the panic
//! hook has to write its own).
//!
//! The crashed thread must do as little as possible: its heap or its stack
//! may be what is broken. It only hands the exception to a helper thread
//! that was started (and given its stack) beforehand, and waits for it. The
//! helper writes the dump first and the report after it.

#![allow(unsafe_code)]

use std::backtrace::Backtrace;
use std::fs::File;
use std::os::windows::io::AsRawHandle;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicPtr, AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
use windows_sys::Win32::System::Diagnostics::Debug::{
    EXCEPTION_POINTERS, MINIDUMP_EXCEPTION_INFORMATION, MiniDumpNormal, MiniDumpWithThreadInfo,
    MiniDumpWriteDump, SetUnhandledExceptionFilter,
};
use windows_sys::Win32::System::LibraryLoader::{
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, GetModuleFileNameW,
    GetModuleHandleExW,
};
use windows_sys::Win32::System::Threading::{
    CreateEventW, GetCurrentProcess, GetCurrentProcessId, GetCurrentThreadId, SetEvent, WaitForSingleObject,
};

use crate::{Crash, Kind, Outbox, Report, scrub};

/// How long a crashed thread waits for the helper before letting the
/// program die anyway.
const PATIENCE: Duration = Duration::from_secs(15);
/// How much of the log the report keeps.
const LOG_TAIL: u64 = 16 * 1024;
/// `EXCEPTION_CONTINUE_SEARCH`: the system handles the crash as it would
/// have without this program.
const CONTINUE_SEARCH: i32 = 0;

/// What the program tells the handler about itself. The function runs on
/// the helper thread, only when something went wrong.
#[derive(Debug)]
pub struct Setup {
    /// Where reports are queued.
    pub outbox: Outbox,
    /// The program's log, for the report's tail.
    pub log: Option<PathBuf>,
    /// A report with what the program knows (versions, machine, game);
    /// the handler adds the crash itself.
    pub context: fn() -> Report,
    /// What the program was doing inside a driver when it died, if it
    /// knows (the encoder test notes), for the report's `in_driver`.
    pub in_driver: fn() -> Option<String>,
}

/// Handler state, set once.
static SETUP: OnceLock<Setup> = OnceLock::new();
/// The helper's "something happened" and "done" events.
static REQUEST: AtomicIsize = AtomicIsize::new(0);
static DONE: AtomicIsize = AtomicIsize::new(0);
/// Only the first crash is reported.
static TAKEN: AtomicBool = AtomicBool::new(false);
/// The exception being reported (null for a panic) and the thread it hit.
static EXCEPTION: AtomicPtr<EXCEPTION_POINTERS> = AtomicPtr::new(std::ptr::null_mut());
static THREAD: AtomicU32 = AtomicU32::new(0);
/// A panic's text and backtrace.
static PANIC: Mutex<Option<(String, String)>> = Mutex::new(None);
static STARTED: OnceLock<Instant> = OnceLock::new();

/// Installs the handler and the panic hook; call it once, early.
pub fn install(setup: Setup) {
    if SETUP.set(setup).is_err() {
        return;
    }
    let _ = STARTED.set(Instant::now());
    // SAFETY: plain event creation.
    let (request, done) = unsafe {
        (
            CreateEventW(std::ptr::null(), 0, 0, std::ptr::null()),
            CreateEventW(std::ptr::null(), 0, 0, std::ptr::null()),
        )
    };
    if request.is_null() || done.is_null() {
        return;
    }
    REQUEST.store(request as isize, Ordering::Release);
    DONE.store(done as isize, Ordering::Release);
    let spawned = std::thread::Builder::new()
        .name("overlan-crash".to_owned())
        .stack_size(1024 * 1024)
        .spawn(helper);
    if spawned.is_err() {
        return;
    }
    // SAFETY: the filter lives as long as the program.
    unsafe { SetUnhandledExceptionFilter(Some(filter)) };
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        previous(info);
        let text = info.to_string();
        let backtrace = Backtrace::force_capture().to_string();
        if let Ok(mut slot) = PANIC.lock() {
            *slot = Some((text, backtrace));
        }
        hand_over(std::ptr::null_mut());
    }));
}

/// Asks the helper to report (`exception` is null for a panic) and waits
/// until it has.
fn hand_over(exception: *mut EXCEPTION_POINTERS) {
    if TAKEN.swap(true, Ordering::AcqRel) {
        return;
    }
    let (request, done) = (
        REQUEST.load(Ordering::Acquire) as HANDLE,
        DONE.load(Ordering::Acquire) as HANDLE,
    );
    EXCEPTION.store(exception, Ordering::Release);
    // SAFETY: plain calls on the handles made by `install`.
    unsafe {
        THREAD.store(GetCurrentThreadId(), Ordering::Release);
        SetEvent(request);
        let wait = u32::try_from(PATIENCE.as_millis()).unwrap_or(u32::MAX);
        WaitForSingleObject(done, wait);
    }
}

/// The unhandled exception filter.
unsafe extern "system" fn filter(info: *const EXCEPTION_POINTERS) -> i32 {
    hand_over(info.cast_mut());
    CONTINUE_SEARCH
}

/// Writes the dump and the report when asked, then says it is done.
fn helper() {
    let (request, done) = (
        REQUEST.load(Ordering::Acquire) as HANDLE,
        DONE.load(Ordering::Acquire) as HANDLE,
    );
    // SAFETY: waits on a handle that is never closed.
    if unsafe { WaitForSingleObject(request, u32::MAX) } != WAIT_OBJECT_0 {
        return;
    }
    if let Some(setup) = SETUP.get() {
        write(setup);
    }
    // SAFETY: as above.
    unsafe { SetEvent(done) };
}

fn write(setup: &Setup) {
    let exception = EXCEPTION.load(Ordering::Acquire);
    let dump = minidump(exception);
    let mut report = (setup.context)();
    report.kind = Kind::Crash;
    report.id = rand::random::<u64>().max(1);
    report.created = crate::now_unix();
    let panic = PANIC.lock().ok().and_then(|mut slot| slot.take());
    let mut crash = report.crash.take().unwrap_or_default();
    crash.uptime_secs = STARTED.get().map_or(0, |at| at.elapsed().as_secs());
    crash.in_driver = (setup.in_driver)();
    match panic {
        Some((message, backtrace)) => {
            "panic".clone_into(&mut crash.cause);
            crash.message = Some(scrub::text(&message));
            crash.backtrace = Some(scrub::text(&backtrace));
        }
        None => describe(exception, &mut crash),
    }
    report.crash = Some(crash);
    report.log_tail = setup
        .log
        .as_deref()
        .and_then(|log| tail(log))
        .map(|t| scrub::text(&t));
    let _ = setup.outbox.push(&report, dump.as_deref());
}

/// Names the exception: its kind, code and where (module and offset).
fn describe(exception: *mut EXCEPTION_POINTERS, crash: &mut Crash) {
    if exception.is_null() {
        "exception".clone_into(&mut crash.cause);
        return;
    }
    // SAFETY: Windows gave the pointers to the filter, which is still waiting.
    let record = unsafe { &*(*exception).ExceptionRecord };
    let code = record.ExceptionCode as u32;
    crash.cause = match code {
        0xC000_0005 => "access violation",
        0xC000_00FD => "stack overflow",
        0xC000_0094 => "integer division by zero",
        0xC000_001D => "illegal instruction",
        0xC000_0374 => "heap corruption",
        0xC000_0409 => "fast fail (stack buffer overrun)",
        0xC000_0602 | 0xC000_0603 => "native exception",
        _ => "exception",
    }
    .to_owned();
    crash.code = Some(format!("{code:#010x}"));
    crash.at = Some(module_offset(record.ExceptionAddress as usize));
}

/// `module.dll+0x1234` for an address inside a loaded module.
fn module_offset(address: usize) -> String {
    let mut module = std::ptr::null_mut();
    // SAFETY: looks the module up by address without keeping a reference.
    let found = unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            address as *const u16,
            &raw mut module,
        )
    };
    if found == 0 {
        return format!("{address:#x}");
    }
    let mut name = [0u16; 260];
    // SAFETY: the buffer's length is given.
    let len = unsafe { GetModuleFileNameW(module, name.as_mut_ptr(), 260) } as usize;
    let file = String::from_utf16_lossy(&name[..len.min(name.len())]);
    let file = file.rsplit(['\\', '/']).next().unwrap_or_default();
    format!("{file}+{:#x}", address - module as usize)
}

/// A minidump of this process, small: no memory but what the stacks need.
fn minidump(exception: *mut EXCEPTION_POINTERS) -> Option<Vec<u8>> {
    let path = SETUP
        .get()?
        .outbox
        .dir()
        .join(format!("crash-{}.tmp", std::process::id()));
    std::fs::create_dir_all(path.parent()?).ok()?;
    let file = File::create(&path).ok()?;
    let info = MINIDUMP_EXCEPTION_INFORMATION {
        ThreadId: THREAD.load(Ordering::Acquire),
        ExceptionPointers: exception,
        // The exception is in this same process.
        ClientPointers: 0,
    };
    let kind = MiniDumpNormal | MiniDumpWithThreadInfo;
    // SAFETY: writes to a file this function owns; `info` outlives the call.
    let written = unsafe {
        MiniDumpWriteDump(
            GetCurrentProcess(),
            GetCurrentProcessId(),
            file.as_raw_handle() as HANDLE,
            kind,
            if exception.is_null() {
                std::ptr::null()
            } else {
                &raw const info
            },
            std::ptr::null(),
            std::ptr::null(),
        )
    };
    drop(file);
    let bytes = (written != 0).then(|| std::fs::read(&path).ok()).flatten();
    let _ = std::fs::remove_file(&path);
    bytes
}

/// The end of a log file, from a line start.
fn tail(path: &std::path::Path) -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    file.seek(SeekFrom::Start(len.saturating_sub(LOG_TAIL))).ok()?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    let text = if len > LOG_TAIL {
        text.split_once('\n').map_or("", |(_, rest)| rest)
    } else {
        &text
    };
    Some(text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_exception_is_named_and_a_log_is_cut_from_a_line_start() {
        let dir = std::env::temp_dir().join(format!("overlan-diag-crash-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("log.txt");
        let lines: String = (0..4000).map(|n| format!("line number {n}\n")).collect();
        std::fs::write(&log, &lines).unwrap();
        let cut = tail(&log).unwrap();
        assert!(cut.len() <= LOG_TAIL as usize);
        assert!(cut.starts_with("line number"));
        assert!(cut.ends_with("3999\n"));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(module_offset(1).starts_with("0x"));
        let here = module_offset(tail as fn(&std::path::Path) -> Option<String> as usize);
        assert!(here.contains("+0x"), "{here}");
    }
}
