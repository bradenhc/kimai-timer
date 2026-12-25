// Copyright (c) 2026 Braden Hitchcock - MIT License (see LICENSE file for details)

//! Kimai Timer (kt) - Seriously Simple Time Tracker
//!
//! The `kt` application tracks how much time you spend on your work, organized as Local Customers,
//! Local Projects and Local Activities. You "punch in" to a Local Activity using `kt in` and "punch
//! out" using `kt out`. Kimai Timer records every change in an append-only event log and uses it to
//! report on how much time was spent on each Local Activity.
//!
//! See the repo README for more details.

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::Result;
use clap::builder::styling::{Style, Styles};
use clap::{Parser, Subcommand};
use tracing::error;

mod cmd;
mod report;
mod store;
mod time_ext;
mod trace;

use store::{Store, StoreRoot};

/// Removes all styles from the command-line help text to keep things simple.
const STYLES: Styles = Styles::styled().usage(Style::new());

/// Defines a template that shows options and arguments.
const HELP_TEMPLATE_OPT_ARG: &str = "\
{about}

USAGE
  {usage}

ARGUMENTS
{positionals}

OPTIONS
{options}
";

/// Defines a template that shows only options.
const HELP_TEMPLATE_OPT: &str = "\
{about}

USAGE
  {usage}

OPTIONS
{options}
";

/// Defines a template that shows subcommands.
const HELP_TEMPLATE_CMD: &str = "\
{about}

USAGE
  {usage}

COMMANDS
{subcommands}

OPTIONS
{options}
";

/// The max width of help text in the terminal.
const TERM_WIDTH: usize = 80;

/// kt - Seriously Simple Time Tracker
///
/// Punch in and out of activities (customer/project/activity) to track time you spend on them.
///
#[derive(Debug, Parser)]
#[clap(
    about,
    help_template = HELP_TEMPLATE_CMD,
    styles = STYLES,
    term_width = TERM_WIDTH,
    version
)]
pub(crate) struct CliConfig {
    /// Override the directory used to store kt data files. Also configurable via `KT_DATA_DIR`.
    #[arg(long, global = true, env = "KT_DATA_DIR")]
    data_dir: Option<PathBuf>,

    /// The subcommand to execute.
    #[clap(subcommand)]
    command: Command,
}

/// Defines the subcommands you can execute.
///
#[derive(Debug, Subcommand)]
pub(crate) enum Command {
    /// Add a new time interval for an activity
    #[clap(visible_alias = "a")]
    Add(cmd::CommandAdd),

    /// Correct an interval or the open session
    Amend(cmd::CommandAmend),

    /// Hide an activity, project or customer going forward
    Archive(cmd::CommandArchive),

    /// Delete an interval or discard the open session
    Delete(cmd::CommandDelete),

    /// List every activity by its full path
    #[clap(visible_alias = "ls")]
    List(cmd::CommandList),

    /// Display a table of activity durations by day
    #[clap(visible_alias = "l")]
    Log(cmd::CommandLog),

    /// Punch in to an activity (start)
    #[clap(visible_alias = "i")]
    In(cmd::CommandIn),

    /// Create an activity, project or customer
    #[clap(visible_alias = "n")]
    New(cmd::CommandNew),

    /// Punch out of the current activity (stop)
    #[clap(visible_alias = "o")]
    Out(cmd::CommandOut),

    /// Rename an activity, project or customer
    Rename(cmd::CommandRename),

    /// Switch between the current and last activity
    #[clap(visible_alias = "s")]
    Switch(cmd::CommandSwitch),

    /// Show an archived activity, project or customer again
    Unarchive(cmd::CommandUnarchive),
}

/// Entry point: runs the application and maps any error to a non-zero exit code.
///
fn main() -> ExitCode {
    if let Err(e) = run_main() {
        error!("{e}");
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

/// Parses CLI arguments, builds the store, and dispatches to the appropriate subcommand handler.
///
fn run_main() -> Result<()> {
    let config = CliConfig::parse();

    trace::init();

    let root = match config.data_dir {
        Some(dir) => StoreRoot::specified(dir),
        None => StoreRoot::derived(),
    };

    let mut store = Store::open(&root)?;

    // Commands that only read borrow the store immutably; the rest need to append to the log.
    match config.command {
        Command::Add(cmd) => cmd.execute(&mut store),
        Command::Amend(cmd) => cmd.execute(&mut store),
        Command::Archive(cmd) => cmd.execute(&mut store),
        Command::Delete(cmd) => cmd.execute(&mut store),
        Command::List(cmd) => cmd.execute(&store),
        Command::Log(cmd) => cmd.execute(&store),
        Command::In(cmd) => cmd.execute(&mut store),
        Command::New(cmd) => cmd.execute(&mut store),
        Command::Out(cmd) => cmd.execute(&mut store),
        Command::Rename(cmd) => cmd.execute(&mut store),
        Command::Switch(cmd) => cmd.execute(&mut store),
        Command::Unarchive(cmd) => cmd.execute(&mut store),
    }
}
