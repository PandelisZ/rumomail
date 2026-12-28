//! What happens when RumoMail cannot start or crashes: a window with the
//! details and a "Send Crash Report" button.
//!
//! A process that is going down cannot be trusted to draw a window, so the
//! screen is a second process: the dying one writes a [`Report`] to a private
//! temporary file and starts `rumomail --crash-report <file> <its arguments>`
//! ([`crate::ui::crash_screen`]). Three ways lead there:
//!
//! * a start-up error ([`launch`], from [`crate::app::run`]);
//! * a panic that ends the app: one that reaches `main` ([`guard`]), or one
//!   inside a callback from the system. The latter becomes an abort, either by
//!   Rust (the panic hook sees a second panic that "cannot unwind") or by the
//!   C++ runtime under AppKit, so the hook leaves its report where the
//!   `SIGABRT` handler finds it. A panic on a background thread, or one that
//!   is caught, does not end the app and shows nothing;
//! * a fatal signal (`native`): everything the handler needs is prepared by
//!   [`install`], because it may not allocate.
//!
//! Nothing leaves the computer by itself. A report never contains mail on
//! purpose, and [`redact`] removes what is known to slip into messages; the
//! user reads it, and sends it, themselves.

use serde::{Deserialize, Serialize};
use std::backtrace::Backtrace;
use std::cell::RefCell;
use std::ffi::OsString;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

/// The argument that makes this binary show a report instead of the app.
pub const FLAG: &str = "--crash-report";
pub const LATEST_RELEASE: &str = "https://github.com/PandelisZ/rumomail/releases/latest";
const NEW_ISSUE: &str = "https://github.com/PandelisZ/rumomail/issues/new";
/// GitHub refuses addresses much longer than 8 KB.
const MAX_URL: usize = 7_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    /// The app never got as far as its window.
    Startup,
    Crash,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    pub kind: Kind,
    pub message: String,
    /// `file:line:column` of a panic.
    pub location: Option<String>,
    pub thread: Option<String>,
    pub backtrace: Option<String>,
    pub version: String,
}

impl Report {
    pub fn new(kind: Kind, message: &str) -> Self {
        Self {
            kind,
            message: redact(message),
            location: None,
            thread: None,
            backtrace: None,
            version: env!("CARGO_PKG_VERSION").to_owned(),
        }
    }

    /// The report as shown, copied and sent: these are the same text.
    pub fn details(&self, system: &str) -> String {
        let mut out = format!(
            "{}\n\nRumoMail {}\n{system}\n",
            self.message.trim(),
            self.version
        );
        if let Some(location) = &self.location {
            out.push_str(&format!("Location: {location}\n"));
        }
        if let Some(thread) = &self.thread {
            out.push_str(&format!("Thread: {thread}\n"));
        }
        if let Some(backtrace) = &self.backtrace {
            out.push_str(&format!("\n{}\n", backtrace.trim_end()));
        }
        out
    }

    /// A new GitHub issue with the report filled in, for the user to submit.
    pub fn issue_url(&self, details: &str) -> String {
        let what = match self.kind {
            Kind::Startup => "Cannot start",
            Kind::Crash => "Crash",
        };
        let first_line = self.message.lines().next().unwrap_or_default();
        let title: String = format!("{what}: {first_line}").chars().take(120).collect();
        let build = |details: &str, note: &str| {
            let body = format!(
                "**What were you doing when this happened?**\n\n\n\
                 **Crash report**\n\n```text\n{}\n```\n{note}",
                details.trim_end().replace("```", "'''")
            );
            url::Url::parse_with_params(NEW_ISSUE, [("title", title.as_str()), ("body", &body)])
                .map_or_else(|_| NEW_ISSUE.to_owned(), String::from)
        };
        let full = build(details, "");
        if full.len() <= MAX_URL {
            return full;
        }
        // How much a character takes depends on its encoding: find the
        // longest beginning that fits.
        let ends: Vec<usize> = details.char_indices().map(|(at, _)| at).collect();
        let shortened = |end: usize| build(&details[..end], "\n(Shortened to fit.)\n");
        let fits = ends.partition_point(|end| shortened(*end).len() <= MAX_URL);
        shortened(ends[fits.saturating_sub(1)])
    }
}

/// Take out of a message what must not be in a report: the user's name (in
/// paths), mail addresses, and the text a failed string slice quotes, which
/// in this app is most likely mail.
pub fn redact(message: &str) -> String {
    let mut text = hide_home(message);
    let slicing = ["byte index", "char boundary", "when slicing"];
    if slicing.iter().any(|sign| text.contains(sign)) {
        let quote = |c| c == '`' || c == '\'';
        if let (Some(first), Some(last)) = (text.find(quote), text.rfind(quote)) {
            text.replace_range(first..=last, "<text>");
        }
    }
    let ends_word = |c: char| c.is_whitespace() || "\"'`<>()[]{},;:=/\\|".contains(c);
    text.split_inclusive(ends_word)
        .map(|piece| {
            let word = piece.trim_end_matches(ends_word);
            if word.contains('@') {
                format!("<email>{}", &piece[word.len()..])
            } else {
                piece.to_owned()
            }
        })
        .collect()
}

fn hide_home(text: &str) -> String {
    let home = std::env::var(if cfg!(windows) { "USERPROFILE" } else { "HOME" });
    match home {
        Ok(home) if home.len() > 1 => text.replace(&home, "~"),
        _ => text.to_owned(),
    }
}

/// How to start the crash screen; set once by [`install`].
struct Reporter {
    exe: PathBuf,
    file: PathBuf,
    args: Vec<OsString>,
}

static REPORTER: OnceLock<Reporter> = OnceLock::new();
/// One screen per crash, whoever gets there first.
static LAUNCHED: AtomicBool = AtomicBool::new(false);

thread_local! {
    /// The latest panic on this thread, which may yet be caught.
    static LAST_PANIC: RefCell<Option<Report>> = const { RefCell::new(None) };
}

/// Show the crash screen for whatever ends this process from here on.
pub fn install() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let started = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let file = std::env::temp_dir().join(format!(
        "rumomail-crash-{}-{started}.json",
        std::process::id()
    ));
    let args = std::env::args_os().skip(1).collect();
    if REPORTER.set(Reporter { exe, file, args }).is_err() {
        return;
    }
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        previous(info);
        let message = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| (*s).to_owned())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "panic without a message".to_owned());
        // Rust's second panic when the first may not unwind any further; the
        // process aborts right after this hook.
        let fatal = message.starts_with("panic in a function that cannot unwind")
            || message.starts_with("panic in a destructor during cleanup");
        if fatal {
            launch(&take_panic(Kind::Crash));
            // Not the abort: the system would show a crash dialog of its own
            // on top of ours, which knows more.
            #[cfg(unix)]
            // SAFETY: `_exit` is always safe to call.
            unsafe {
                libc::_exit(101)
            };
            #[cfg(not(unix))]
            std::process::exit(101);
        }
        // Release builds carry no symbols: a list of `<unknown>` helps nobody.
        let backtrace = Backtrace::force_capture().to_string();
        let useful = backtrace.contains("rumomail");
        let report = Report {
            location: info.location().map(|at| hide_home(&at.to_string())),
            thread: std::thread::current().name().map(str::to_owned),
            backtrace: useful.then(|| hide_home(&backtrace)),
            ..Report::new(Kind::Crash, &message)
        };
        #[cfg(unix)]
        native::expect_abort(&report);
        LAST_PANIC
            .try_with(|last| {
                if let Ok(mut last) = last.try_borrow_mut() {
                    *last = Some(report);
                }
            })
            .ok();
    }));
    #[cfg(unix)]
    native::install();
}

/// The report of the panic this thread just had.
pub fn take_panic(kind: Kind) -> Report {
    let last = LAST_PANIC
        .try_with(|last| last.try_borrow_mut().ok().and_then(|mut last| last.take()))
        .ok()
        .flatten();
    match last {
        Some(report) => Report { kind, ..report },
        None => Report::new(kind, "RumoMail stopped because of an internal error"),
    }
}

/// Run the app; a panic that gets this far shows the crash screen.
pub fn guard(run: impl FnOnce()) {
    if std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).is_err() {
        launch(&take_panic(Kind::Crash));
        std::process::exit(101);
    }
}

/// Start the crash screen with `report`. Does nothing where [`install`] was
/// not called (automation, tests) or a screen is already up.
pub fn launch(report: &Report) {
    let Some(reporter) = REPORTER.get() else {
        return;
    };
    if LAUNCHED.swap(true, Ordering::SeqCst) {
        return;
    }
    let started = write_private(&reporter.file, report).and_then(|()| {
        let mut command = Command::new(&reporter.exe);
        command
            .arg(FLAG)
            .arg(&reporter.file)
            .args(&reporter.args)
            // Whoever reads this process's output must not wait for the window.
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // Its own process group: it has to outlive this process.
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        command.spawn().map(drop)
    });
    if let Err(error) = started {
        eprintln!("rumomail: cannot show the crash report: {error}");
    }
}

fn write_private(path: &Path, report: &Report) -> std::io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options
        .open(path)?
        .write_all(&serde_json::to_vec(report).map_err(std::io::Error::other)?)
}

/// Read a report left by [`launch`] or the signal handler.
pub fn read(path: &Path) -> Report {
    std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_else(|| Report::new(Kind::Crash, "RumoMail stopped; the details were lost"))
}

/// Debug builds only: `RUMOMAIL_TEST_CRASH=startup|panic|segv` crashes in that
/// way, to try the screen out.
pub fn test_crash(stage: &str) {
    #[cfg(debug_assertions)]
    if rumomail_core::config::env::var("RUMOMAIL_TEST_CRASH").as_deref() == Some(stage) {
        #[cfg(unix)]
        if stage == "segv" {
            // SAFETY: none; crashing is the point.
            unsafe { std::ptr::without_provenance_mut::<u8>(16).write_volatile(1) };
        }
        panic!("test crash ({stage})");
    }
    #[cfg(not(debug_assertions))]
    let _ = stage;
}

/// Fatal signals: memory errors, and aborts from code that is not Rust (an
/// Objective-C exception). The handler only opens, writes and spawns, with
/// arguments made beforehand, then lets the signal do what it does by default: end
/// the process, with the system's own report of the native stack.
#[cfg(unix)]
mod native {
    use super::{FLAG, Kind, LAUNCHED, REPORTER, Report};
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt as _;
    use std::ptr::null_mut;
    use std::sync::atomic::{AtomicPtr, Ordering};

    const SIGNALS: [(libc::c_int, &str); 6] = [
        (libc::SIGABRT, "SIGABRT: the app was aborted"),
        (libc::SIGSEGV, "SIGSEGV: invalid memory access"),
        (libc::SIGBUS, "SIGBUS: invalid memory access"),
        (libc::SIGILL, "SIGILL: illegal instruction"),
        (libc::SIGTRAP, "SIGTRAP: the app stopped itself"),
        (libc::SIGFPE, "SIGFPE: arithmetic error"),
    ];

    struct Prepared {
        exe: CString,
        file: CString,
        argv: Vec<*mut libc::c_char>,
        envp: Vec<*mut libc::c_char>,
        attributes: libc::posix_spawnattr_t,
        /// Output to /dev/null, as in `launch`.
        files: libc::posix_spawn_file_actions_t,
        /// Signal, and its report as JSON.
        signals: Vec<(libc::c_int, Vec<u8>)>,
    }

    /// Leaked: a crash can come at any time.
    static PREPARED: AtomicPtr<Prepared> = AtomicPtr::new(null_mut());

    /// The latest panic: its thread, and its report as JSON.
    struct Panic(libc::pthread_t, Vec<u8>);

    static PANIC: AtomicPtr<Panic> = AtomicPtr::new(null_mut());

    /// If this thread aborts next, `report` is why. Leaks the one before (a
    /// handler may be reading it); panics are rare.
    pub(super) fn expect_abort(report: &Report) {
        if let Ok(json) = serde_json::to_vec(report) {
            // SAFETY: always safe to call.
            let thread = unsafe { libc::pthread_self() };
            PANIC.store(
                Box::into_raw(Box::new(Panic(thread, json))),
                Ordering::SeqCst,
            );
        }
    }

    pub(super) fn install() {
        let Some(prepared) = prepare() else { return };
        let signals: Vec<libc::c_int> = prepared.signals.iter().map(|s| s.0).collect();
        PREPARED.store(Box::into_raw(Box::new(prepared)), Ordering::SeqCst);
        for signal in signals {
            // SAFETY: a zeroed sigaction is valid, and the handler keeps to
            // async-signal-safe calls. SA_ONSTACK: a stack overflow leaves no
            // room on the thread's own stack.
            unsafe {
                let mut action: libc::sigaction = std::mem::zeroed();
                action.sa_sigaction = on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t;
                action.sa_flags = libc::SA_ONSTACK;
                libc::sigemptyset(&mut action.sa_mask);
                libc::sigaction(signal, &action, null_mut());
            }
        }
    }

    fn prepare() -> Option<Prepared> {
        let reporter = REPORTER.get()?;
        let c = |s: &std::ffi::OsStr| CString::new(s.as_bytes()).ok();
        let exe = c(reporter.exe.as_os_str())?;
        let file = c(reporter.file.as_os_str())?;
        let mut argv = vec![
            exe.clone().into_raw(),
            CString::new(FLAG).ok()?.into_raw(),
            file.clone().into_raw(),
        ];
        argv.extend(
            reporter
                .args
                .iter()
                .filter_map(|a| c(a))
                .map(CString::into_raw),
        );
        argv.push(null_mut());
        let mut envp: Vec<_> = std::env::vars_os()
            .filter_map(|(name, value)| {
                let mut entry = name;
                entry.push("=");
                entry.push(value);
                c(&entry).map(CString::into_raw)
            })
            .collect();
        envp.push(null_mut());
        let mut signals = Vec::new();
        for (signal, what) in SIGNALS {
            let report = serde_json::to_vec(&Report::new(Kind::Crash, what)).ok()?;
            signals.push((signal, report));
        }
        // SAFETY: the attributes are initialised before they are used. Its own
        // process group (it outlives this process) and no blocked signals (the
        // handler runs with the fatal one blocked).
        let attributes = unsafe {
            let mut attributes: libc::posix_spawnattr_t = std::mem::zeroed();
            let mut none: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut none);
            libc::posix_spawnattr_init(&mut attributes);
            libc::posix_spawnattr_setpgroup(&mut attributes, 0);
            libc::posix_spawnattr_setsigmask(&mut attributes, &none);
            libc::posix_spawnattr_setflags(
                &mut attributes,
                (libc::POSIX_SPAWN_SETPGROUP | libc::POSIX_SPAWN_SETSIGMASK) as libc::c_short,
            );
            attributes
        };
        // SAFETY: initialised before use; the path is copied.
        let files = unsafe {
            let mut files: libc::posix_spawn_file_actions_t = std::mem::zeroed();
            libc::posix_spawn_file_actions_init(&mut files);
            for fd in [libc::STDOUT_FILENO, libc::STDERR_FILENO] {
                let null = c"/dev/null".as_ptr();
                libc::posix_spawn_file_actions_addopen(&mut files, fd, null, libc::O_WRONLY, 0);
            }
            files
        };
        Some(Prepared {
            exe,
            file,
            argv,
            envp,
            attributes,
            files,
            signals,
        })
    }

    extern "C" fn on_signal(signal: libc::c_int) {
        // SAFETY: null or a leaked, never changed `Prepared`.
        let Some(prepared) = (unsafe { PREPARED.load(Ordering::SeqCst).as_ref() }) else {
            return;
        };
        let Some((_, report)) = prepared.signals.iter().find(|s| s.0 == signal) else {
            return;
        };
        // SAFETY: null or a leaked, never changed `Panic`; `pthread_self` only
        // reads a register.
        let panic = unsafe { PANIC.load(Ordering::SeqCst).as_ref() }
            .filter(|p| signal == libc::SIGABRT && p.0 == unsafe { libc::pthread_self() });
        let report = panic.map_or(report, |p| &p.1);
        // SAFETY: valid pointers made by `prepare`; open, write, close,
        // sigaction and raise are async-signal-safe, and posix_spawn is a
        // system call on macOS.
        unsafe {
            if !LAUNCHED.swap(true, Ordering::SeqCst) {
                let flags = libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_CLOEXEC;
                let fd = libc::open(prepared.file.as_ptr(), flags, 0o600 as libc::c_uint);
                if fd >= 0 {
                    libc::write(fd, report.as_ptr().cast(), report.len());
                    libc::close(fd);
                }
                let mut pid: libc::pid_t = 0;
                libc::posix_spawn(
                    &mut pid,
                    prepared.exe.as_ptr(),
                    &prepared.files,
                    &prepared.attributes,
                    prepared.argv.as_ptr(),
                    prepared.envp.as_ptr(),
                );
            }
            if panic.is_some() {
                // As in the panic hook: no second dialog from the system.
                libc::_exit(101);
            }
            // Delivered again as soon as this returns. Not to the handler
            // before ours: Rust's returns from a signal it cannot place and
            // relies on the fault repeating, which one that was sent does not.
            libc::signal(signal, libc::SIG_DFL);
            libc::raise(signal);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_text_is_taken_out_and_the_error_stays() {
        let kept = "migration to v7 failed: storage error: no such table: identities";
        assert_eq!(redact(kept), kept);
        assert_eq!(
            redact("no account <ada@example.com>, (bob@b.co)"),
            "no account <<email>>, (<email>)"
        );
        assert_eq!(
            redact(
                "byte index 3 is not a char boundary; it is inside 'é' (bytes 2..4) of `my `é` secret`"
            ),
            "byte index 3 is not a char boundary; it is inside <text>"
        );
        let home = std::env::var(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).unwrap();
        assert_eq!(
            redact(&format!("cannot open {home}/x.db")),
            "cannot open ~/x.db"
        );
    }

    #[test]
    fn a_report_survives_the_file_between_the_processes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("report.json");
        let report = Report {
            location: Some("src/a.rs:1:2".into()),
            ..Report::new(Kind::Startup, "no such table: identities")
        };
        write_private(&path, &report).unwrap();
        assert_eq!(read(&path), report);
        // Never follows or replaces what is already there.
        assert!(write_private(&path, &report).is_err());
        assert_eq!(read(&dir.path().join("missing")).kind, Kind::Crash);
    }

    #[test]
    fn the_issue_holds_the_report_and_stays_short_enough() {
        let body = |url: &str| {
            let url = url::Url::parse(url).unwrap();
            assert_eq!(url.host_str(), Some("github.com"));
            let (_, body) = url.query_pairs().find(|(k, _)| k == "body").unwrap();
            body.into_owned()
        };
        let mut report = Report::new(Kind::Startup, "no such table: identities");
        let details = report.details("macOS 27.2");
        assert!(body(&report.issue_url(&details)).contains(details.trim_end()));

        report.backtrace = Some("frame é ```\n".repeat(5_000));
        let url = report.issue_url(&report.details("macOS 27.2"));
        assert!(
            url.len() <= MAX_URL && url.len() > MAX_URL - 100,
            "{}",
            url.len()
        );
        let body = body(&url);
        assert!(body.contains("no such table: identities") && body.contains("Shortened"));
        assert_eq!(
            body.matches("```").count(),
            2,
            "the block is closed, once: {body}"
        );
    }
}
