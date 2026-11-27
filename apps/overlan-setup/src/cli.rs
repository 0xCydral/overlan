//! Command line.

use clap::Parser;

/// What the user asked for.
#[derive(Debug, Clone, PartialEq, Eq, Parser)]
#[command(
    name = "Overlan-Setup",
    version,
    about = "Installs, updates or removes Overlan on this PC.",
    long_about = "Installs, updates or removes Overlan on this PC.\n\n\
        Without options it installs Overlan (or updates an existing installation) \
        and asks for confirmation. Run it as administrator; Windows asks for it.\n\n\
        Exit codes: 0 done (or cancelled by the user), 1 failed, 2 invalid arguments."
)]
pub struct Cli {
    /// Remove Overlan instead of installing it.
    #[arg(long)]
    pub uninstall: bool,

    /// Show no dialogs; report the result through the exit code only.
    #[arg(long)]
    pub quiet: bool,

    /// With --uninstall: also delete the network data (identity, settings,
    /// logs) without asking. Without it the data is kept.
    #[arg(long, requires = "uninstall")]
    pub purge: bool,
}

/// The operation selected by [`Cli`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Install, or update an existing installation.
    Install,
    /// Remove the installation.
    Uninstall,
}

impl Cli {
    /// Parses `args` (the first item is the program name).
    ///
    /// # Errors
    ///
    /// Invalid arguments, `--help` and `--version` (see
    /// [`clap::Error::exit_code`] and [`clap::Error::use_stderr`]).
    pub fn parse_args<I, T>(args: I) -> Result<Self, clap::Error>
    where
        I: IntoIterator<Item = T>,
        T: Into<std::ffi::OsString> + Clone,
    {
        Self::try_parse_from(args)
    }

    /// The selected operation.
    pub fn mode(&self) -> Mode {
        if self.uninstall {
            Mode::Uninstall
        } else {
            Mode::Install
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)] // panicking is how tests fail
mod tests {
    use clap::error::ErrorKind;

    use super::*;

    fn parse(args: &[&str]) -> Result<Cli, clap::Error> {
        Cli::parse_args(std::iter::once("setup").chain(args.iter().copied()))
    }

    #[test]
    fn no_arguments_install_interactively() {
        let cli = parse(&[]).unwrap();
        assert_eq!(cli.mode(), Mode::Install);
        assert!(!cli.quiet && !cli.purge);
    }

    #[test]
    fn quiet_install() {
        let cli = parse(&["--quiet"]).unwrap();
        assert_eq!(cli.mode(), Mode::Install);
        assert!(cli.quiet);
    }

    #[test]
    fn uninstall_variants() {
        let cli = parse(&["--uninstall"]).unwrap();
        assert_eq!(cli.mode(), Mode::Uninstall);
        assert!(!cli.quiet && !cli.purge);

        let cli = parse(&["--uninstall", "--quiet", "--purge"]).unwrap();
        assert_eq!(cli.mode(), Mode::Uninstall);
        assert!(cli.quiet && cli.purge);
    }

    #[test]
    fn purge_needs_uninstall() {
        let error = parse(&["--purge"]).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::MissingRequiredArgument);
        assert_eq!(error.exit_code(), 2);
    }

    #[test]
    fn unknown_arguments_are_refused() {
        let error = parse(&["--repair"]).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::UnknownArgument);
    }

    #[test]
    fn help_and_version_are_reported_as_successful() {
        let help = parse(&["--help"]).unwrap_err();
        assert_eq!(help.kind(), ErrorKind::DisplayHelp);
        assert_eq!(help.exit_code(), 0);
        let version = parse(&["--version"]).unwrap_err();
        assert_eq!(version.kind(), ErrorKind::DisplayVersion);
        assert!(version.to_string().contains(env!("CARGO_PKG_VERSION")));
    }
}
