//! Clap command schema.
use clap::{Parser, Subcommand};
use crabfarm::status;

#[derive(Parser)]
#[command(
    name = "crabfarm",
    version,
    about = "Distributed rustc over a peer-to-peer farm"
)]
pub(super) struct Cli {
    #[command(subcommand)]
    pub(super) cmd: Cmd,
}

#[derive(Subcommand)]
pub(super) enum Cmd {
    /// Run Cargo exclusively on an opted-in coordinator using approved workspace files.
    Remote {
        #[arg(long)]
        peer: String,
        #[arg(value_enum)]
        action: RemoteAction,
        /// Build ID for status or cancel.
        id: Option<String>,
        #[arg(long)]
        json: bool,
        /// Include PDB and send the local source root for debug path mapping.
        #[arg(long)]
        symbols: bool,
        /// Include a named DLL from the coordinator's profile directory.
        #[arg(long)]
        runtime: Vec<String>,
        #[arg(long)]
        release: bool,
        #[arg(long)]
        bin: Option<String>,
    },
    /// Open the desktop companion in a detached process (one instance per install/home).
    Ui {
        /// Ask the running companion to quit and wait until it has released its
        /// files (used by the installer and uninstaller).
        #[arg(long)]
        quit: bool,
    },
    /// Route plain Cargo for opted-in Git repositories and all their worktrees.
    Route {
        #[command(subcommand)]
        cmd: RouteCmd,
    },
    /// Run the node daemon (serves peers and local builds).
    Node {
        /// Ask the running node to shut down cleanly, then exit.
        #[arg(long)]
        stop: bool,
    },
    /// Start the node when you sign in (per user, no admin rights).
    Service {
        #[command(subcommand)]
        cmd: ServiceCmd,
    },
    /// Put crabfarm on your PATH (Windows; elsewhere prints the line to add).
    Path {
        #[command(subcommand)]
        cmd: PathCmd,
    },
    /// Make plain `cargo build` use the farm in this project (or everywhere).
    Enable {
        /// Write to `$CARGO_HOME/config.toml` instead of this project.
        #[arg(long)]
        global: bool,
        /// `build.jobs` to write (default: local slots plus free remote slots).
        #[arg(long)]
        jobs: Option<u32>,
        /// Write into the project's `.cargo/config.toml` even when git tracks
        /// it (it then holds this machine's crabfarm path; do not commit it).
        #[arg(long)]
        force: bool,
    },
    /// Undo `crabfarm enable`.
    Disable {
        #[arg(long)]
        global: bool,
        /// Only when the entry points at THIS crabfarm executable (the
        /// uninstaller uses it so another install's entry stays).
        #[arg(long)]
        this_install_only: bool,
    },
    /// Create, join or invite to a farm.
    Farm {
        #[command(subcommand)]
        cmd: FarmCmd,
    },
    /// Run cargo with crabfarm as rustc wrapper and a farm-sized -j.
    #[command(trailing_var_arg = true, allow_hyphen_values = true)]
    Cargo { args: Vec<std::ffi::OsString> },
    /// Show peers, slots, running jobs and counters.
    Status {
        /// Refresh the status view continuously until Ctrl+C.
        #[arg(short, long)]
        watch: bool,
        /// Refresh interval in seconds for `--watch` (default: 1, range: 0.1..=3600).
        #[arg(
            short = 'n',
            long,
            value_name = "SECS",
            value_parser = status::parse_watch_interval,
            requires = "watch"
        )]
        interval: Option<std::time::Duration>,
    },
    /// Check this machine's crabfarm setup, repair safe issues, or write a diagnostic dump.
    Doctor {
        /// Also repair what is safe to repair here: start the node, point
        /// autostart at this install. Never edits PATH, the environment or
        /// project files.
        #[arg(long)]
        fix: bool,
        /// Print a safe-to-share diagnostic dump (config, toolchains, peers,
        /// counters, recent node.log) to help debug build/routing issues.
        #[arg(long, conflicts_with = "fix")]
        dump: bool,
        /// Write `--dump` output to a file instead of stdout.
        #[arg(long, value_name = "PATH", requires = "dump")]
        out: Option<std::path::PathBuf>,
        /// Number of trailing lines of `node.log` to include in `--dump` (default: 200).
        #[arg(long, value_name = "N", requires = "dump")]
        log_lines: Option<usize>,
    },
    /// Download the newest crabfarm release from GitHub and install it.
    Update {
        /// Only say whether a newer release exists.
        #[arg(long)]
        check: bool,
        /// Take prereleases (release candidates) too.
        #[arg(long)]
        pre: bool,
        /// Install the newest release even when it is not newer than this one.
        #[arg(long)]
        force: bool,
    },
    /// The compile cache: what it holds, and how to empty it.
    Cache {
        #[command(subcommand)]
        cmd: CacheCmd,
    },
}

#[derive(Clone, Copy, clap::ValueEnum)]
pub(super) enum RemoteAction {
    Check,
    Build,
    Test,
    Clippy,
    Status,
    Cancel,
}

#[derive(Subcommand)]
pub(super) enum RouteCmd {
    /// Require Remote Build for this repository and its worktrees. No local fallback.
    Remote {
        #[arg(long)]
        peer: String,
    },
    /// Install the dispatcher (Windows: prepend user PATH; Unix: print setup line).
    Install,
    /// Remove the dispatcher, retaining repository registrations.
    Uninstall,
    /// Opt this repository and all its current/future worktrees into routing.
    Enable,
    /// Disable routing for this repository and all its worktrees.
    Disable,
    /// Check dispatcher resolution and repository registration without changes.
    Status,
}

#[derive(Subcommand)]
pub(super) enum CacheCmd {
    /// Entries and size on disk, and the hit counters of the running node.
    Stats,
    /// Delete every cached result on this machine.
    Clear,
}

#[derive(Subcommand)]
pub(super) enum ServiceCmd {
    /// Turn autostart on (and start the node now if it is not running).
    Install,
    /// Turn autostart off.
    Uninstall,
    /// Show whether autostart is on and the node is running.
    Status,
}

#[derive(Subcommand)]
pub(super) enum PathCmd {
    /// Add the crabfarm folder to your PATH.
    Add,
    /// Remove it again.
    Remove,
}

#[derive(Subcommand)]
pub(super) enum FarmCmd {
    /// Create a new farm on this machine.
    Create {
        #[arg(long)]
        name: Option<String>,
    },
    /// Print a one-time join code (10 minutes, single use).
    Invite {
        /// Address other machines reach this node at, `host:port`
        /// (default: first LAN IPv4 of this machine and the listen port).
        #[arg(long)]
        addr: Option<String>,
    },
    /// Join a farm with a code from `crabfarm farm invite`.
    Join {
        code: String,
        /// Name of this node in the farm (default: host name).
        #[arg(long)]
        name: Option<String>,
    },
    /// Take this machine out of its farm, so it can join or create another.
    /// Stops the node; the old identity is moved aside, not deleted.
    Leave {
        /// Needed on the machine that created the farm: machines that joined
        /// it can then no longer be invited and must join a new farm.
        #[arg(long)]
        yes: bool,
    },
}
