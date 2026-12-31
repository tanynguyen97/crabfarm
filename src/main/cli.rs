//! Clap command schema.
use clap::{Args, Parser, Subcommand, ValueEnum};
use crabfarm::config::{BuildMode, ProcMacroPolicy};
use crabfarm::status;
use std::path::PathBuf;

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
    #[command(hide = true, trailing_var_arg = true, allow_hyphen_values = true)]
    Remote { _args: Vec<std::ffi::OsString> },
    /// Open the desktop companion in a detached process (one instance per install/home).
    Ui {
        /// Ask the running companion to quit and wait until it has released its
        /// files (used by the installer and uninstaller).
        #[arg(long)]
        quit: bool,
    },
    /// Route plain Cargo for opted-in Git repositories and all their worktrees.
    Route {
        /// Target repository directory (defaults to the current directory).
        #[arg(long, global = true)]
        path: Option<PathBuf>,
        #[command(subcommand)]
        cmd: RouteCmd,
    },
    /// Local JavaScript/TypeScript tools (experimental; runs on this machine only).
    Js {
        #[command(subcommand)]
        cmd: JsCmd,
    },
    /// Run the node daemon (serves peers and local builds).
    Node {
        /// Ask the running node to shut down cleanly, then exit.
        #[arg(long)]
        stop: bool,
        /// Start the sibling daemon in the background without enabling autostart.
        #[arg(long, conflicts_with_all = ["stop", "restart"])]
        start: bool,
        /// Stop the node cleanly and start it in the background.
        #[arg(long, conflicts_with = "stop")]
        restart: bool,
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
        /// Print a single machine-readable status snapshot.
        #[arg(long, conflicts_with = "watch")]
        json: bool,
    },
    /// Search and filter recent build activity from the local node.
    Activity(ActivityArgs),
    /// List farm peers and run directed diagnostics.
    Machines {
        #[command(subcommand)]
        cmd: MachinesCmd,
    },
    /// Inspect saved and live node settings or apply changes without a restart.
    Settings {
        #[command(subcommand)]
        cmd: SettingsCmd,
    },
    /// Check this machine's crabfarm setup, repair safe issues, or write a diagnostic dump.
    Doctor {
        /// Also repair what is safe to repair here: start the node, point
        /// autostart at this install. Never edits PATH, the environment or
        /// project files.
        #[arg(long)]
        fix: bool,
        /// Run setup maintenance; with --path, may install the Cargo dispatcher and enable routing.
        #[arg(long, conflicts_with_all = ["fix", "dump"])]
        maintain: bool,
        /// Inspect a specific project, or opt it into routing with --maintain.
        #[arg(long, conflicts_with_all = ["fix", "dump"])]
        path: Option<PathBuf>,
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

#[derive(Subcommand)]
pub(super) enum RouteCmd {
    #[command(hide = true)]
    Remote {
        #[arg(long)]
        peer: String,
    },
    /// Preview migration of a retired Remote Build route to wrapper routing.
    Migrate {
        /// Confirm that subsequent builds may run locally in all worktrees.
        #[arg(long)]
        yes: bool,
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
    Status {
        /// Print machine-readable route status.
        #[arg(long)]
        json: bool,
    },
    /// List known repositories and their routing modes.
    List {
        #[arg(long)]
        json: bool,
    },
    /// Remember a Git repository without enabling routing.
    Remember,
    /// Check an enabled repository with Cargo or its local npm check/test script.
    Test {
        /// Check a fixed sample in a temporary Git worktree instead of project code.
        #[arg(long)]
        demo: bool,
    },
}

#[derive(Subcommand)]
pub(super) enum CacheCmd {
    /// Entries and size on disk, and the hit counters of the running node.
    Stats,
    /// Delete every cached result on this machine.
    Clear,
    /// Print the current compile cache path.
    Path,
    /// Open the cache folder in the system file manager.
    Open,
    /// Switch to an empty folder while the node is stopped; keep the original.
    #[command(group(clap::ArgGroup::new("mode").required(true).args(["migrate", "empty"])))]
    Relocate {
        path: PathBuf,
        /// Copy and verify existing cache contents before switching.
        #[arg(long)]
        migrate: bool,
        /// Start with an empty cache at the destination.
        #[arg(long)]
        empty: bool,
    },
}

#[derive(Args)]
pub(super) struct ActivityArgs {
    /// Match a crate or repository name (case insensitive).
    #[arg(long)]
    pub(super) search: Option<String>,
    /// Limit results to one execution destination.
    #[arg(long, value_enum)]
    pub(super) destination: Option<Destination>,
    /// Show only queued and running jobs.
    #[arg(long)]
    pub(super) active: bool,
    /// Maximum number of rows after filtering (newest first).
    #[arg(long, default_value_t = 50)]
    pub(super) limit: usize,
    /// Print only a JSON array of activity records.
    #[arg(long)]
    pub(super) json: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(super) enum Destination {
    Local,
    Remote,
    Serving,
    Cache,
    Unassigned,
}

#[derive(Subcommand)]
pub(super) enum MachinesCmd {
    /// List known peers, including offline machines, with their node IDs.
    List {
        #[arg(long)]
        json: bool,
    },
    /// Run the built-in compiler diagnostic against a peer name or node ID.
    Test {
        peer: String,
        /// Ask the peer to test compilation in the opposite direction.
        #[arg(long)]
        reverse: bool,
    },
    #[command(hide = true, trailing_var_arg = true, allow_hyphen_values = true)]
    TestRemoteBuild { _args: Vec<std::ffi::OsString> },
    #[command(hide = true, trailing_var_arg = true, allow_hyphen_values = true)]
    CheckCoordinator { _args: Vec<std::ffi::OsString> },
}

#[derive(Subcommand)]
pub(super) enum SettingsCmd {
    /// Show saved values and independently reported live values.
    Show {
        #[arg(long)]
        json: bool,
    },
    /// Set the distributed compilation scheduling preference.
    BuildMode {
        #[arg(value_enum)]
        mode: Mode,
    },
    /// Set the policy for crates that consume procedural macros.
    ProcMacroPolicy {
        #[arg(value_enum)]
        policy: MacroPolicy,
    },
    #[command(hide = true, trailing_var_arg = true, allow_hyphen_values = true)]
    RemoteBuild { _args: Vec<std::ffi::OsString> },
    /// Replace the node's capacity settings as a group.
    Capacity {
        #[arg(long)]
        slots: u32,
        #[arg(long)]
        local_slots: u32,
        #[arg(long, action = clap::ArgAction::Set)]
        accept_remote: bool,
    },
    /// Replace the local compile cache policy as a group.
    Cache {
        #[arg(long, action = clap::ArgAction::Set)]
        enabled: bool,
        #[arg(long, action = clap::ArgAction::Set)]
        retain_blobs: bool,
        #[arg(long, action = clap::ArgAction::Set)]
        worktrees: bool,
        #[arg(long)]
        entries_max_gb: u64,
        #[arg(long)]
        max_gb: u64,
        #[arg(long)]
        max_age_days: u64,
    },
}

#[derive(Clone, Copy, ValueEnum)]
pub(super) enum Mode {
    Automatic,
    PreferRemote,
    PreferLocal,
    Adaptive,
}

impl From<Mode> for BuildMode {
    fn from(mode: Mode) -> Self {
        match mode {
            Mode::Automatic => Self::Automatic,
            Mode::PreferRemote => Self::PreferRemote,
            Mode::PreferLocal => Self::PreferLocal,
            Mode::Adaptive => Self::Adaptive,
        }
    }
}

#[derive(Clone, Copy, ValueEnum)]
pub(super) enum MacroPolicy {
    Sandbox,
    Strict,
}

impl From<MacroPolicy> for ProcMacroPolicy {
    fn from(policy: MacroPolicy) -> Self {
        match policy {
            MacroPolicy::Sandbox => Self::Sandbox,
            MacroPolicy::Strict => Self::Strict,
        }
    }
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
    /// List candidate addresses for invitations without generating a join code.
    Addresses,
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

#[derive(Subcommand)]
pub(super) enum JsCmd {
    /// Print the version and BLAKE3 identity of an esbuild binary, to pin it.
    Pin {
        /// The esbuild executable (made absolute against the current directory).
        esbuild: PathBuf,
        /// Save this pin to config.toml (`[[esbuild_tools]]`) and reload the running node.
        #[arg(long)]
        save: bool,
    },
    /// Manage pinned esbuild binaries configured in config.toml (`[[esbuild_tools]]`).
    Worker {
        #[command(subcommand)]
        cmd: JsWorkerCmd,
    },
    /// Transform one source file with a pinned esbuild binary (no bundling).
    ///
    /// When `--esbuild-version` and `--esbuild-blake3` are omitted, Crabfarm looks
    /// up the saved pin from config.toml (`[[esbuild_tools]]`).
    ///
    /// Exit status: 0 published; esbuild's own status when it fails (nothing
    /// is published, the previous output stays); 2 for a usage, pin, input or
    /// I/O error; 3 when esbuild timed out and was killed.
    Transform {
        /// Trusted esbuild executable (defaults to the saved pin when unambiguous).
        #[arg(long)]
        esbuild: Option<PathBuf>,
        /// Exact version the executable must report, from `js pin`.
        #[arg(long)]
        esbuild_version: Option<String>,
        /// Exact BLAKE3 hash of the executable, from `js pin`.
        #[arg(long)]
        esbuild_blake3: Option<String>,
        /// How the source is parsed.
        #[arg(long, value_parser = ["js", "jsx", "ts", "tsx"])]
        loader: String,
        /// `esnext` or `es2015` to `es2024`.
        #[arg(long)]
        target: String,
        /// Append the source map to the output file.
        #[arg(long, value_parser = ["inline"])]
        sourcemap: Option<String>,
        /// The single JavaScript output file (replaced atomically on success).
        #[arg(long)]
        out: PathBuf,
        /// Seconds before esbuild is killed.
        #[arg(long, default_value_t = 60, value_parser = clap::value_parser!(u64).range(1..=3600))]
        timeout_secs: u64,
        /// Offload this transform to a compatible peer node with a pinned matching
        /// esbuild version, falling back locally if unavailable or on transfer error.
        #[arg(long)]
        farm: bool,
        /// The source file.
        source: PathBuf,
    },
}

#[derive(Subcommand)]
pub(super) enum JsWorkerCmd {
    /// Pin a trusted local esbuild binary, save it to config.toml, and reload the running node.
    Add {
        /// The esbuild executable (made absolute against the current directory).
        esbuild: PathBuf,
    },
    /// List configured pinned esbuild binaries and verify each on disk.
    List,
    /// Remove a pinned esbuild version from config.toml and reload the running node.
    Remove {
        /// Exact version string to remove.
        version: String,
    },
}
