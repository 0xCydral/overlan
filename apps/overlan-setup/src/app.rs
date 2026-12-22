//! The installer's entry point: parses the command line, asks the user and
//! runs the install or uninstall.

use std::os::windows::process::CommandExt as _;
use std::path::PathBuf;
use std::process::{Command, ExitCode, Stdio};

use anyhow::{Context, Result};

use crate::cli::{Cli, Mode};
use crate::i18n::Lang;
use crate::layout::Layout;
use crate::log::Log;
use crate::payload::{self, Payload};
use crate::win32::console::{self, Stream};
use crate::win32::dialog::{self, Kind};
use crate::win32::{folders, language, restrict_dll_search};
use crate::{install, uninstall};

/// Exit code when everything went as asked (also when the user cancelled).
const EXIT_OK: u8 = 0;
/// Exit code when the operation failed.
const EXIT_FAILED: u8 = 1;
/// Exit code for invalid arguments (the same one `clap` uses).
const EXIT_USAGE: u8 = 2;
/// Do not open a console window for the child.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Runs the installer and returns the process exit code.
pub fn main() -> ExitCode {
    restrict_dll_search();
    let cli = match Cli::parse_args(std::env::args_os()) {
        Ok(cli) => cli,
        Err(error) => {
            let stream = if error.use_stderr() {
                Stream::Err
            } else {
                Stream::Out
            };
            console::print(stream, &error.render().to_string());
            return ExitCode::from(u8::try_from(error.exit_code()).unwrap_or(EXIT_USAGE));
        }
    };
    ExitCode::from(run(&cli, payload::EMBEDDED.as_ref()))
}

/// Dialogs, or nothing at all with `--quiet`.
struct Ui {
    lang: Lang,
    quiet: bool,
}

impl Ui {
    /// A Yes/No question; always yes without dialogs.
    fn confirm(&self, text: &str) -> bool {
        self.quiet || dialog::show(Kind::Question, self.lang.title(), text)
    }

    /// A Yes/No question whose default is No; `fallback` without dialogs.
    fn confirm_default_no(&self, text: &str, fallback: bool) -> bool {
        if self.quiet {
            fallback
        } else {
            dialog::show(Kind::QuestionDefaultNo, self.lang.title(), text)
        }
    }

    fn info(&self, text: &str) {
        if !self.quiet {
            dialog::show(Kind::Info, self.lang.title(), text);
        }
    }

    fn error(&self, text: &str) {
        if self.quiet {
            console::print(Stream::Err, &format!("{text}\n"));
        } else {
            dialog::show(Kind::Error, self.lang.title(), text);
        }
    }
}

fn run(cli: &Cli, payload: Option<&Payload>) -> u8 {
    let ui = Ui {
        lang: Lang::from_langid(language::ui_language()),
        quiet: cli.quiet,
    };
    let layout = match system_layout() {
        Ok(layout) => layout,
        Err(error) => {
            ui.error(&format!("{error:#}"));
            return EXIT_FAILED;
        }
    };
    let log = Log::open(&layout.log_file());
    log.info(&format!(
        "Overlan-Setup {} started ({:?}, quiet: {}, purge: {})",
        install::VERSION,
        cli.mode(),
        cli.quiet,
        cli.purge
    ));
    match cli.mode() {
        Mode::Install => run_install(&ui, &layout, payload, &log),
        Mode::Uninstall => run_uninstall(&ui, cli, &layout, payload, &log),
    }
}

fn system_layout() -> Result<Layout> {
    Ok(Layout::new(&folders::program_files()?, &folders::program_data()?))
}

fn run_install(ui: &Ui, layout: &Layout, payload: Option<&Payload>, log: &Log) -> u8 {
    let Some(payload) = payload else {
        log.error("this installer was built without the payload");
        ui.error(ui.lang.no_payload());
        return EXIT_FAILED;
    };
    let updating = install::is_installed(layout);
    if !ui.confirm(&ui.lang.confirm_install(updating, install::VERSION)) {
        log.info("cancelled by the user");
        return EXIT_OK;
    }
    match install::run(layout, payload, log) {
        Ok(()) => {
            log.info("installation finished");
            ui.info(ui.lang.installed(updating));
            if !ui.quiet {
                open_app(layout, log);
            }
            EXIT_OK
        }
        Err(error) => {
            let reason = format!("{error:#}");
            log.error(&format!("installation failed: {reason}"));
            ui.error(&ui.lang.install_failed(&reason, &log_path(layout)));
            EXIT_FAILED
        }
    }
}

fn run_uninstall(ui: &Ui, cli: &Cli, layout: &Layout, payload: Option<&Payload>, log: &Log) -> u8 {
    if !ui.confirm(ui.lang.confirm_uninstall()) {
        log.info("cancelled by the user");
        return EXIT_OK;
    }
    // Deleting the data cannot be undone: only on request, never by default.
    let purge = cli.purge || ui.confirm_default_no(ui.lang.confirm_purge(), false);
    let code = match uninstall::run(layout, payload, log, purge) {
        Ok(()) => {
            if !purge {
                // After a purge the log directory is gone; do not recreate it.
                log.info("uninstall finished");
            }
            ui.info(ui.lang.uninstalled(purge));
            EXIT_OK
        }
        Err(error) => {
            let reason = format!("{error:#}");
            log.error(&format!("uninstall failed: {reason}"));
            ui.error(&ui.lang.uninstall_failed(&reason, &log_path(layout)));
            EXIT_FAILED
        }
    };
    // A log line after a purge would create the data directory again.
    let log = if purge { &Log::disabled() } else { log };
    uninstall::remove_own_folder(layout, log);
    code
}

fn log_path(layout: &Layout) -> PathBuf {
    layout.log_file()
}

/// Starts the app as the user who is logged in. The installer is elevated,
/// and a child of it would be too; asking Explorer to open the file runs it
/// at the integrity level of the desktop shell instead. Failure only costs
/// the convenience of an automatic start.
fn open_app(layout: &Layout, log: &Log) {
    let result = folders::windows_dir()
        .and_then(|windows| {
            Command::new(windows.join("explorer.exe"))
                .arg(layout.gui_exe())
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .creation_flags(CREATE_NO_WINDOW)
                .spawn()
                .context("starting Explorer")
        })
        .map(|_| ());
    if let Err(error) = result {
        log.warn(&format!("could not open the app: {error:#}"));
    }
}
