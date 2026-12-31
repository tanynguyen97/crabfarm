//! Wire protocol: the single source of truth for messages between nodes and
//! between a wrapper and its local node (docs/DESIGN.md section 11).
//!
//! Frames are `u32` little-endian length + postcard-encoded [`Message`]
//! (see the networking crate's framing). Default max frame size is [`MAX_FRAME`].

use serde::{Deserialize, Serialize};

/// Bump on any incompatible change to these types.
pub const PROTO_VERSION: u16 = 20;
/// Continuous node inactivity required before an automatic desktop update.
pub const AUTO_UPDATE_IDLE_SECS: u64 = 5 * 60;
/// Oldest audited peer execution contract (result ownership and diagnostics).
pub const MIN_PEER_PROTO_VERSION: u16 = 12;

/// Unknown future versions are not assumed to preserve execution semantics.
pub fn supports_peer_protocol(version: u16) -> bool {
    (MIN_PEER_PROTO_VERSION..=PROTO_VERSION).contains(&version)
}

/// Audited protocol-12 through -14 job layout. Never discard a link binding
/// when converting a current job to this layout.
#[derive(Serialize, Deserialize)]
pub struct LegacyJobSpec {
    pub job_id: JobId,
    pub toolchain: ToolchainId,
    pub target: String,
    pub args: Vec<Arg>,
    pub cwd: ClientPath,
    pub env: Vec<(String, EnvValue)>,
    pub extra_env: Vec<String>,
    pub build_env: Vec<String>,
    pub inputs: Vec<InputFile>,
    pub dirs: Vec<ClientPath>,
    pub out_dir: ClientPath,
    pub crate_name: String,
    pub no_retain: bool,
    pub needs_host: bool,
    pub cache_paths: Vec<(ClientPath, ClientPath)>,
    pub shared_cache: bool,
}

impl From<LegacyJobSpec> for JobSpec {
    fn from(s: LegacyJobSpec) -> Self {
        Self {
            job_id: s.job_id,
            toolchain: s.toolchain,
            target: s.target,
            args: s.args,
            cwd: s.cwd,
            env: s.env,
            extra_env: s.extra_env,
            build_env: s.build_env,
            inputs: s.inputs,
            dirs: s.dirs,
            out_dir: s.out_dir,
            crate_name: s.crate_name,
            no_retain: s.no_retain,
            needs_host: s.needs_host,
            cache_paths: s.cache_paths,
            shared_cache: s.shared_cache,
            link_profile: None,
        }
    }
}

impl JobSpec {
    /// Borrowed encoding of the audited legacy layout, only when lossless.
    /// Postcard tuples and structs have the same positional field encoding.
    pub fn legacy_wire(&self) -> Option<impl Serialize + '_> {
        self.link_profile.is_none().then_some((
            &self.job_id,
            &self.toolchain,
            &self.target,
            &self.args,
            &self.cwd,
            &self.env,
            &self.extra_env,
            &self.build_env,
            &self.inputs,
            &self.dirs,
            &self.out_dir,
            &self.crate_name,
            self.no_retain,
            self.needs_host,
            &self.cache_paths,
            self.shared_cache,
        ))
    }
}
/// Maximum encoded frame size in bytes.
pub const MAX_FRAME: usize = 16 * 1024 * 1024;
/// Blob transfer chunk size (plaintext bytes before compression).
pub const CHUNK_SIZE: usize = 1024 * 1024;
/// Default TCP port for peer connections.
pub const DEFAULT_PORT: u16 = 47070;

/// Maximum Cargo wrapper concurrency, also covered by the IPC authentication cap.
pub const MAX_JOBS: u32 = 128;

/// 32-byte BLAKE3 hash of a blob's plaintext.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct BlobHash(pub [u8; 32]);

impl BlobHash {
    pub fn of(data: &[u8]) -> Self {
        BlobHash(*blake3::hash(data).as_bytes())
    }
    pub fn to_hex(&self) -> String {
        self.0.iter().map(|b| format!("{b:02x}")).collect()
    }
}

impl std::fmt::Debug for BlobHash {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "BlobHash({})", &self.to_hex()[..16])
    }
}

/// Random 128-bit node id.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, Debug)]
pub struct NodeId(pub [u8; 16]);

impl NodeId {
    pub fn to_hex(&self) -> String {
        self.0.iter().map(|b| format!("{b:02x}")).collect()
    }
}

/// Random 128-bit job id, chosen by the submitting node.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Debug)]
pub struct JobId(pub [u8; 16]);

/// Path syntax of the submitting machine.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, Debug)]
pub enum PathStyle {
    Windows,
    Posix,
}

/// An absolute, normalized path on the submitting machine (DESIGN section 6).
/// Windows: drive letter uppercased, no `\\?\` prefix, `\` separators.
/// Construct only through `paths::ClientPath::parse` (package A), which
/// normalizes; the fields are public for serialization.
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, Debug)]
pub struct ClientPath {
    pub style: PathStyle,
    pub path: String,
}

/// Identity of a rustc toolchain, from `rustc -vV` (DESIGN section 7).
#[derive(Clone, PartialEq, Eq, Hash, Serialize, Deserialize, Debug)]
pub struct ToolchainId {
    /// `release:` line, e.g. `1.100.0` or `1.101.0-nightly`.
    pub release: String,
    /// `commit-hash:` line.
    pub commit_hash: String,
    /// `commit-date:` line, e.g. `2026-11-10` (used to derive nightly specs).
    pub commit_date: String,
    /// `host:` line of the machine that produced this id.
    pub host: String,
}

impl ToolchainId {
    /// Same compiler build (host may differ).
    pub fn same_compiler(&self, other: &ToolchainId) -> bool {
        self.release == other.release && self.commit_hash == other.commit_hash
    }
}

/// One argument of a remote rustc command line. Paths are kept structured so
/// the executing peer can map them into its sandbox (DESIGN section 6).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Debug)]
pub enum Arg {
    /// Passed verbatim.
    Plain(String),
    /// An absolute client path, mapped to the sandbox.
    Path(ClientPath),
    /// `prefix` immediately followed by a mapped absolute path, e.g.
    /// `-Ldependency=` + path, `--out-dir=` + path, `name=` + path for
    /// `--extern` values, `kind=` + path for `--emit` values.
    PrefixedPath { prefix: String, path: ClientPath },
    /// `--remap-path-prefix` value whose FROM part is a client path.
    RemapFrom { from: ClientPath, to: String },
}

/// One file the job needs in its sandbox.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Debug)]
pub struct InputFile {
    pub path: ClientPath,
    pub hash: BlobHash,
    pub size: u64,
    pub executable: bool,
}

/// Everything a peer needs to run one rustc invocation.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobSpec {
    pub job_id: JobId,
    pub toolchain: ToolchainId,
    /// Explicit target triple (the wrapper adds `--target` when cargo did not).
    pub target: String,
    /// Full argument list after argfile expansion, without the rustc path.
    /// Contains `--target`; does NOT contain the remap flags the peer adds.
    pub args: Vec<Arg>,
    pub cwd: ClientPath,
    /// Forwarded environment (DESIGN section 9). Values that are client
    /// paths are sent as `EnvValue::Path`.
    pub env: Vec<(String, EnvValue)>,
    /// Names in `env` beyond the fixed list of DESIGN section 9: the
    /// submitter's `forward_env` and the names it learned per crate. The
    /// executor accepts only the fixed list plus these (and never `PATH`,
    /// loader or wrapper variables, even when listed). Added with CF-8.
    pub extra_env: Vec<String>,
    /// Added in protocol 4 (CF-21): names in `env` that the crate's own build
    /// script emitted as `cargo:rustc-env=NAME=VALUE` (read by the wrapper from
    /// the build-script output cargo wrote locally; values are cargo's own,
    /// taken from the wrapper's environment). The executor accepts them without
    /// `accept_env` because their source is stamped, but never on the
    /// never-list (`guard::build_env_name_ok`).
    pub build_env: Vec<String>,
    pub inputs: Vec<InputFile>,
    /// Directories that must exist (out-dir, OUT_DIR, -L dirs).
    pub dirs: Vec<ClientPath>,
    /// The `--out-dir` (outputs are collected from here).
    pub out_dir: ClientPath,
    /// Crate name, for logs and status.
    pub crate_name: String,
    /// Delete this job's blobs after the job (sensitive prefix or retain off).
    pub no_retain: bool,
    /// Requires a peer with the same host triple (proc macros, until P3).
    pub needs_host: bool,
    /// Physical -> stable logical roots for the compiler path policy v1.
    pub cache_paths: Vec<(ClientPath, ClientPath)>,
    /// The node verified eligibility for cross-worktree result sharing.
    pub shared_cache: bool,
    /// Protocol 15: independently verified MSVC link environment. No remote paths.
    pub link_profile: Option<BlobHash>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Debug)]
pub enum EnvValue {
    Plain(String),
    Path(ClientPath),
}

/// Live state a node advertises to peers (DESIGN section 4).
#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
pub struct Status {
    pub node_id: NodeId,
    pub node_name: String,
    pub host_triple: String,
    pub slots_total: u32,
    pub slots_busy: u32,
    pub queue_len: u32,
    /// Relative per-slot throughput, reference core = 100.
    pub speed: u32,
    pub toolchains: Vec<ToolchainId>,
    /// Installed targets per toolchain, parallel to `toolchains`.
    pub targets: Vec<Vec<String>>,
    pub accepting: bool,
}

impl Status {
    /// A compiler installed on both nodes that can build this node's host
    /// target on the worker. This describes ordinary rustc jobs only; it says
    /// nothing about proc macros, native linking, or whether a slot is free.
    pub fn compiler_for_host_target_on(&self, worker: &Status) -> Option<&ToolchainId> {
        let target = &self.host_triple;
        self.toolchains
            .iter()
            .zip(&self.targets)
            .find_map(|(id, targets)| {
                (id.host == *target
                    && targets.contains(target)
                    && worker
                        .toolchains
                        .iter()
                        .zip(&worker.targets)
                        .any(|(other, targets)| {
                            id.same_compiler(other) && targets.contains(target)
                        }))
                .then_some(id)
            })
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Debug)]
pub struct PeerInfo {
    pub node_id: NodeId,
    pub node_name: String,
    /// `host:port` strings the peer can be reached at.
    pub addrs: Vec<String>,
    /// Unix seconds.
    pub last_seen: u64,
}

/// Why a job ran locally instead of remotely (stats and logs).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Debug)]
pub enum LocalReason {
    NotEligible,
    NoPeer,
    PeersBusy,
    UnknownDependency,
    TooLarge,
    LocalOnlyPath,
    RemoteFailed,
    RemoteCompileErrorRetry,
    EnvDependency,
    LocalSlotFree,
    /// The peer found its sandbox path inside an output (`env!("CARGO_MANIFEST_DIR")`
    /// and the like), which a local build would not contain. Appended in CF-10.
    SandboxPathInOutput,
    /// Local-only compiler classification, preserved by Adaptive IPC admission.
    Incremental,
    TestHarness,
    Linking,
    NonRustcDriver,
    NativeCpu,
    CustomTarget,
    /// Other unsupported arguments or invalid invocation/path shape. No raw
    /// compiler arguments or classifier diagnostics are sent in activity.
    UnsupportedInvocation,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub enum Message {
    // ---- every connection ----
    Hello {
        proto: u16,
        node_id: NodeId,
        node_name: String,
        host_triple: String,
        crabfarm_version: String,
    },
    Error {
        message: String,
    },

    // ---- farm join (DESIGN section 3) ----
    JoinRequest {
        token: [u8; 16],
        node_name: String,
        /// Ed25519 public key (raw 32 bytes) the CA certifies. The node id is
        /// chosen by the CA, never by the joiner (protocol 2).
        public_key: Vec<u8>,
    },
    JoinAccepted {
        /// The node id the CA put into the certificate.
        node_id: NodeId,
        node_cert_der: Vec<u8>,
        ca_cert_der: Vec<u8>,
        known_peers: Vec<PeerInfo>,
        /// Added in protocol 6 (CF-28): the farm's compile-cache secret,
        /// generated once at `farm create`. Every member derives the key that
        /// encrypts cache entries from it (DESIGN section 16).
        cache_key: [u8; 32],
    },

    // ---- control connection between peers ----
    PeerList {
        peers: Vec<PeerInfo>,
    },
    StatusUpdate(Status),
    /// Ask a peer to hold one slot for a job about to be sent.
    Reserve {
        job_id: JobId,
    },
    Reserved {
        job_id: JobId,
    },
    Busy {
        job_id: JobId,
    },

    // ---- job connection (submitter -> executor) ----
    JobRequest {
        spec: JobSpec,
        /// Submitter's blob key (encrypts this job's blobs at rest).
        blob_key: [u8; 32],
        /// Display-only basename of the repository that launched the build.
        repo_name: Option<String>,
    },
    /// Executor -> submitter: blobs it does not have.
    NeedBlobs {
        hashes: Vec<BlobHash>,
    },
    /// Either direction. `data` is zstd-compressed plaintext of
    /// `[offset, offset + CHUNK_SIZE)`.
    BlobChunk {
        hash: BlobHash,
        offset: u64,
        last: bool,
        data: Vec<u8>,
    },
    /// Executor -> submitter: rustc started.
    Started,
    /// Executor -> submitter: one stderr line, already rewritten to client
    /// paths, without the trailing newline.
    Stderr {
        line: String,
    },
    /// Executor -> submitter: one stdout line (rare for rustc).
    Stdout {
        line: String,
    },
    /// Executor -> submitter: an output file follows as `BlobChunk`s (or is
    /// already known to the submitter when `hash` matches a local file).
    Output {
        path: ClientPath,
        hash: BlobHash,
        size: u64,
    },
    Exit {
        code: i32,
    },
    Cancel,

    // ---- IPC (wrapper <-> local node) ----
    IpcAuth {
        token: [u8; 32],
        /// [`PROTO_VERSION`] of the wrapper or command (added in protocol 6,
        /// CF-28): the node refuses another version with a clear error
        /// instead of misreading its frames.
        proto: u16,
    },
    /// Wrapper -> node: a classified invocation. The node fills in inputs
    /// from `spec.args` and decides where it runs.
    Submit {
        spec: JobSpec,
        /// Path of the rustc cargo asked for (for local runs and -vV).
        rustc: String,
        /// The library files this invocation will produce and its
        /// `--extern` files, for the dependency graph (DESIGN section 8).
        produces: Vec<ClientPath>,
        /// All recognized output destinations, including explicit dep-info.
        outputs: Vec<ClientPath>,
        externs: Vec<ClientPath>,
        /// Added in package D: what the node needs to collect the inputs
        /// (DESIGN section 8): the primary input file, `-L` dirs with their
        /// kind, and `-l` libraries (kind, name).
        input: ClientPath,
        search_dirs: Vec<(String, ClientPath)>,
        link_libs: Vec<(String, String)>,
        /// Added in protocol 3 (CF-18): the wrapper already knows this crate
        /// depends on a variable that is not forwarded (recorded from its own
        /// local build), so the node must not try a peer: it answers
        /// `RunLocal` once a local slot is free, and still records the job in
        /// the dependency graph so dependents stay eligible.
        force_local: bool,
        /// Protocol 16: short repository display name (basename only, never a
        /// path) for activity metadata. `None` when it cannot be derived.
        repo_name: Option<String>,
    },
    /// Node -> wrapper: run rustc yourself; keep the IPC connection open
    /// until rustc exits (it holds a local slot), then send `LocalDone`.
    RunLocal {
        reason: LocalReason,
    },
    LocalDone {
        code: i32,
        produces: Vec<ClientPath>,
        /// Added in protocol 6 (CF-28): what the wrapper saw rustc print, sent
        /// only when this run may enter the compile cache (exit 0, nothing
        /// outside the key was read, output complete and valid text).
        capture: Option<LocalCapture>,
    },
    /// Wrapper -> node: request `Status` of all peers (crabfarm status).
    QueryStatus,
    FarmStatus {
        local: Status,
        peers: Vec<(PeerInfo, Option<Status>)>,
        counters: Vec<(String, u64)>,
    },
    /// Wrapper -> node (added in package D, appended so older variants keep
    /// their encoding): the remote result is not accepted (compile error of a
    /// non-registry crate, `# env-dep:` mismatch). The node answers
    /// `RunLocal { reason }` once a local slot is free.
    RetryLocal {
        reason: LocalReason,
    },
    /// Executor -> submitter (appended in CF-10): the output `path` contains the
    /// executor's sandbox path. The submitter discards every output of the job
    /// without writing it and reruns the job locally; the executor stops rustc.
    Tainted {
        path: ClientPath,
    },
    /// Node -> wrapper (appended in protocol 3, CF-19): sent every
    /// `ipc::KEEPALIVE_INTERVAL` while a `Submit` is in flight, so a wrapper can
    /// tell a busy node from a dead one. The wrapper runs rustc itself after
    /// `ipc::NODE_SILENCE_LIMIT` without any frame.
    ///
    /// Protocol 5 (CF-25): the executor also sends it every 5 s on a job
    /// connection while a job is on its slot; the submitter treats 30 s
    /// without any frame as a vanished peer.
    Keepalive,
    /// CLI -> node over authenticated local IPC only (appended in CF-22, the
    /// encoding of every earlier variant is unchanged): shut down cleanly.
    /// `crabfarm node --stop` sends it; the node ignores it from any peer.
    Shutdown,

    // ---- compile cache (protocol 6, CF-28) ----
    /// Peer -> peer on the authenticated CONTROL connection (a few may be in
    /// flight at once; answers are matched by `key`): does the receiver hold
    /// a cache entry for `key`? Answered with `CacheHave` or `CacheMiss`.
    CacheQuery {
        key: [u8; 32],
    },
    CacheHave {
        key: [u8; 32],
        /// Total size of the entry's output files.
        bytes: u64,
    },
    CacheMiss {
        key: [u8; 32],
    },
    /// Asker -> holder, first frame of a fresh connection opened after a
    /// `CacheHave`: send the entry. The holder answers like an executor:
    /// `Started`, `Output` + `BlobChunk`s and the recorded `Stderr`/`Stdout`
    /// lines, then `Exit { code: 0 }`; or `Error`.
    CacheFetch {
        key: [u8; 32],
        /// Requester bindings for an authenticated shared-result replay.
        cache_paths: Vec<(ClientPath, ClientPath)>,
    },

    // ---- dial-back (protocol 7, CF-34) ----
    /// Peer -> peer on the authenticated CONTROL connection: "a connection
    /// from me to you does not get through; open one to me". The receiver
    /// connects to the sender's own known addresses (the message carries
    /// none), proves it is the expected farm member with mutual TLS as usual
    /// and sends `Dialed { token }` first. The sender then uses that
    /// connection as if it had opened it: `Reserve` or `CacheFetch` next.
    DialBack {
        token: [u8; 16],
    },
    /// First frame on a connection opened because of a `DialBack`.
    Dialed {
        token: [u8; 16],
    },
    /// Authenticated local IPC only; appended without changing existing frames.
    QueryActivity,
    RecentActivity {
        jobs: Vec<JobActivity>,
    },
    /// Authenticated local IPC only: admission for a non-distributable compiler.
    /// Protocol 8 adds the classification reason; the message tag stays stable.
    QueueLocal {
        job_id: JobId,
        crate_name: String,
        reason: LocalReason,
        /// Protocol 16: short repository display name (basename only).
        repo_name: Option<String>,
    },
    /// Authenticated local IPC only: reload supported settings from config.toml.
    ReloadSettings,
    SettingsReloaded,

    // Optional machine diagnostics on dedicated authenticated connections.
    // Appended tags preserve all existing protocol-9 encodings.
    QueryMachineInfo,
    MachineInfo {
        farm_host: bool,
    },
    /// Local IPC only: exercise this node -> peer, or peer -> this node.
    RunMachineTest {
        peer: NodeId,
        reverse: bool,
    },
    /// Peer connection only: compile the fixed fixture back to the authenticated requester.
    RequestPeerTest,
    MachineTestResult {
        outcome: MachineTestOutcome,
        elapsed_ms: u64,
    },
    /// Executor -> submitter on a job connection (protocol 11).
    Timing {
        stage: TimingStage,
        elapsed_ms: u64,
    },
    /// Local IPC: the waiting wrapper alone can publish this verified staged file.
    PublishOutput {
        path: ClientPath,
        staged: ClientPath,
        early: bool,
    },
    /// Local IPC: the wrapper checked and published a successful result.
    ResultAccepted,
    /// Local IPC: the wrapper consumed an early publication frame.
    OutputPublished,
    /// Peer diagnostic job. Uses normal execution but only installed toolchains.
    DiagnosticJob {
        spec: JobSpec,
        blob_key: [u8; 32],
    },
    /// Local IPC only: an incremental library stays local but its announced
    /// artifacts can satisfy the dependency graph of later jobs.
    TrackLocalLibrary {
        job_id: JobId,
        crate_name: String,
        produces: Vec<ClientPath>,
        externs: Vec<ClientPath>,
        /// Protocol 16: short repository display name (basename only).
        repo_name: Option<String>,
    },
    /// The wrapper pauses this Cargo artifact notice until the node checks it.
    LocalArtifact {
        path: ClientPath,
    },
    LocalArtifactChecked,
    /// Authenticated local IPC: stop only after the automatic-update idle period.
    ShutdownIfIdle,
    /// Dedicated mutually authenticated connection. No workspace metadata until Ready.
    RemoteBuildProbe {
        profile: u16,
    },
    RemoteBuildReady {
        profile: u16,
        environment: BlobHash,
    },
    RemoteBuildFile {
        relative: String,
        contents: Vec<u8>,
    },
    RemoteBuildRun {
        dir: String,
        build: bool,
        release: bool,
        bin: Option<String>,
    },
    RemoteBuildBinary {
        hash: BlobHash,
        contents: Vec<u8>,
    },
    /// Profile 2 only. The worktree digest is scoped by the authenticated peer ID.
    RemoteBuildManifest {
        worktree: BlobHash,
        files: Vec<(String, BlobHash, u32)>,
    },
    RemoteBuildMissing {
        hashes: Vec<BlobHash>,
    },
    RemoteBuildBlob {
        hash: BlobHash,
        contents: Vec<u8>,
    },
    RemoteCargo(CargoRequest),
    RemoteStarted {
        id: u128,
    },
    RemoteQuery {
        id: u128,
        cancel: bool,
    },
    RemoteState {
        state: BuildState,
    },
    RemoteOutput {
        name: String,
        hash: BlobHash,
        contents: Vec<u8>,
    },
    RemoteAffinity {
        worktree: BlobHash,
        registry: bool,
    },
    RemoteAffinityReply {
        warm: bool,
    },
    /// IPC prefix for a single Submit from a coordinator's Cargo tree.
    CoordinatorSubmit {
        id: u128,
    },

    // ---- remote pinned esbuild transform (protocol 20, ROADMAP section 2) ----
    /// Peer -> peer on a dedicated authenticated connection (proto >= 20 only):
    /// list this worker's verified pinned esbuild versions.
    QueryEsbuildTools,
    EsbuildTools {
        tools: Vec<EsbuildToolId>,
    },
    /// Submitter -> executor after `Reserve` -> `Reserved` (proto >= 20 only).
    /// Source bytes follow immediately as `BlobChunk` frames for `spec.source_hash`.
    EsbuildRequest {
        spec: EsbuildTaskSpec,
        repo_name: Option<String>,
    },
    /// Executor -> submitter: transform outcome. When `Ok` and `output_size > 0`,
    /// output bytes follow immediately as `BlobChunk` frames before `Exit`.
    EsbuildResult {
        outcome: EsbuildOutcome,
        worker_blake3: [u8; 32],
    },
    /// Local IPC (CLI -> daemon, proto == 20): request remote esbuild offload.
    /// Source bytes follow immediately as `BlobChunk` frames for `spec.source_hash`.
    SubmitEsbuild {
        spec: EsbuildTaskSpec,
        repo_name: Option<String>,
    },
    /// Local IPC (daemon -> CLI): final remote result. When `Ok` and
    /// `output_size > 0`, output bytes follow immediately as `BlobChunk` frames.
    EsbuildDone {
        outcome: EsbuildOutcome,
        stderr: String,
        remote_peer: Option<NodeId>,
        worker_blake3: Option<[u8; 32]>,
    },
}

/// Bounds for remote pinned esbuild transforms (protocol 20).
pub const MAX_ESBUILD_SOURCE_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_ESBUILD_OUTPUT_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_ESBUILD_STDERR_BYTES: usize = 1024 * 1024;
pub const MAX_ESBUILD_TOOLS: usize = 32;
pub const MAX_ESBUILD_TIMEOUT_SECS: u64 = 300;

/// Verified identity of a worker's pinned local esbuild binary.
#[derive(Clone, PartialEq, Eq, Hash, Serialize, Deserialize, Debug)]
pub struct EsbuildToolId {
    pub version: String,
    pub blake3: [u8; 32],
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug)]
pub enum JsLoader {
    Js,
    Jsx,
    Ts,
    Tsx,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug)]
pub enum JsTarget {
    Esnext,
    Es(u16),
}

/// Wire specification for one single-file pinned esbuild stdin transform.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Debug)]
pub struct EsbuildTaskSpec {
    pub job_id: JobId,
    /// Exact esbuild version string; matched against each worker's pinned list.
    pub version: String,
    pub loader: JsLoader,
    pub target: JsTarget,
    /// Basename only (no directories, drive letters or control chars).
    pub sourcefile: String,
    pub inline_sourcemap: bool,
    pub source_hash: BlobHash,
    pub source_size: u64,
    pub timeout_secs: u64,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Debug)]
pub enum EsbuildOutcome {
    /// Output bytes follow as `BlobChunk` frames for `output_hash` (may be 0).
    Ok {
        output_hash: BlobHash,
        output_size: u64,
    },
    /// Genuine tool failure; diagnostics returned and no local retry runs.
    ToolFailed { code: Option<i32> },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BuildState {
    Running,
    Cancelled,
    Interrupted,
    Finished(i32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CargoAction {
    Check,
    Build,
    Test,
    Clippy,
    Nextest,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CargoRequest {
    pub dir: String,
    pub project: String,
    pub action: CargoAction,
    pub release: bool,
    pub bin: Option<String>,
    pub json: bool,
    pub registry: bool,
    pub symbol_root: Option<String>,
    pub runtime: Vec<String>,
    /// Bounded Cargo verification arguments, independently validated by both peers.
    pub args: Vec<String>,
}

/// Historical Remote Build Cargo profile identifier (retained for legacy refusal tests).
pub const REMOTE_CARGO: u16 = 3;

/// Limits for metadata sent by the local-only library wrapper.
pub const MAX_TRACKED_LOCAL_OUTPUTS: usize = 2;
pub const MAX_TRACKED_LOCAL_EXTERNS: usize = 256;
pub const MAX_TRACKED_LOCAL_PATH: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TimingStage {
    SandboxPreparation,
    Compiler,
}

/// Classified diagnostic results; no compiler output or arbitrary error text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MachineTestOutcome {
    Passed,
    Offline,
    Incompatible,
    NoToolchain,
    NotAccepting,
    BusyOrUnreachable,
    Failed,
    TimedOut,
    Unsupported,
}

/// Metadata only: never includes arguments, paths, environment or diagnostics.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct JobActivity {
    pub job_id: JobId,
    pub crate_name: String,
    pub started_unix_ms: u64,
    pub elapsed_ms: u64,
    pub destination: Option<JobDestination>,
    pub state: JobState,
    pub local_reason: Option<LocalReason>,
    /// Protocol 16: short repository display name (a single path component,
    /// never a full path). `#[serde(default)]` keeps pre-16 `activity.json`
    /// records loading with `None`.
    #[serde(default)]
    pub repo_name: Option<String>,
}

/// Pre-protocol-16 activity layout, decoded only for the read-only observer
/// downgrade to audited older nodes.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct LegacyJobActivity {
    pub job_id: JobId,
    pub crate_name: String,
    pub started_unix_ms: u64,
    pub elapsed_ms: u64,
    pub destination: Option<JobDestination>,
    pub state: JobState,
    pub local_reason: Option<LocalReason>,
}

impl From<LegacyJobActivity> for JobActivity {
    fn from(s: LegacyJobActivity) -> Self {
        Self {
            job_id: s.job_id,
            crate_name: s.crate_name,
            started_unix_ms: s.started_unix_ms,
            elapsed_ms: s.elapsed_ms,
            destination: s.destination,
            state: s.state,
            local_reason: s.local_reason,
            repo_name: None,
        }
    }
}

impl From<JobActivity> for LegacyJobActivity {
    fn from(s: JobActivity) -> Self {
        Self {
            job_id: s.job_id,
            crate_name: s.crate_name,
            started_unix_ms: s.started_unix_ms,
            elapsed_ms: s.elapsed_ms,
            destination: s.destination,
            state: s.state,
            local_reason: s.local_reason,
        }
    }
}

impl From<&JobActivity> for LegacyJobActivity {
    fn from(s: &JobActivity) -> Self {
        s.clone().into()
    }
}

/// Maximum length (in characters) of a repository display name in activity.
pub const MAX_REPO_NAME_CHARS: usize = 64;

/// Keep a repository display name metadata-only: a single trimmed path
/// component, no separators or control characters, bounded length.
pub fn sanitize_repo_name(name: Option<String>) -> Option<String> {
    let name = name?.trim().to_owned();
    if name.is_empty()
        || name
            .chars()
            .any(|c| c == '/' || c == '\\' || c.is_control())
    {
        return None;
    }
    Some(name.chars().take(MAX_REPO_NAME_CHARS).collect())
}

/// Basename of a path string (either separator style), sanitized. `None`
/// for empty/root-only paths.
pub fn repo_name_from_path(path: &str) -> Option<String> {
    let last = path
        .rsplit(['/', '\\'])
        .find(|component| !component.is_empty())?;
    sanitize_repo_name(Some(last.to_owned()))
}

/// Best-effort repository name for a job whose wrapper did not send one:
/// the basename of the working directory, else of `CARGO_MANIFEST_DIR`.
pub fn repo_name_for_spec(spec: &JobSpec) -> Option<String> {
    repo_name_from_path(&spec.cwd.path).or_else(|| {
        spec.env.iter().find_map(|(key, value)| {
            (key == "CARGO_MANIFEST_DIR").then(|| match value {
                EnvValue::Path(path) => repo_name_from_path(&path.path),
                EnvValue::Plain(value) => repo_name_from_path(value),
            })?
        })
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum JobDestination {
    Local,
    Remote(NodeId),
    Cache,
    /// Executed here for the requesting peer (protocol 9, local IPC only).
    Serving(NodeId),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum JobState {
    Queued,
    Running,
    Succeeded,
    Failed,
    Disconnected,
}

/// The output of a local rustc run, for the compile cache: lines in the order
/// rustc printed them (`true` = stdout).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalCapture {
    pub lines: Vec<(bool, String)>,
}

/// Escape and truncate (200 characters) a string that came from a peer before
/// it goes into a log line or an error text: control characters such as
/// newlines or ANSI escapes must not forge log lines or garble a terminal.
pub fn log_safe(s: &str) -> String {
    const MAX: usize = 200;
    let mut out: String = s.chars().take(MAX).flat_map(char::escape_debug).collect();
    if s.chars().nth(MAX).is_some() {
        out.push_str("...");
    }
    out
}

struct Redacted;

impl std::fmt::Debug for Redacted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("<redacted>")
    }
}

/// Byte buffers print as their length only.
struct Len(usize);

impl std::fmt::Debug for Len {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "<{} bytes>", self.0)
    }
}

/// A job spec without its environment values and argument contents.
struct SpecSummary<'a>(&'a JobSpec);

impl std::fmt::Debug for SpecSummary<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let s = self.0;
        f.debug_struct("JobSpec")
            .field("job_id", &s.job_id)
            .field("crate_name", &s.crate_name)
            .field("toolchain", &s.toolchain)
            .field("target", &s.target)
            .field("args", &s.args.len())
            .field(
                "env",
                &s.env.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(),
            )
            .field("inputs", &s.inputs.len())
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for JobSpec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        SpecSummary(self).fmt(f)
    }
}
impl std::fmt::Debug for LocalCapture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LocalCapture")
            .field("lines", &self.lines.len())
            .finish()
    }
}

/// Hand-written so that tokens, keys and environment values can never reach a
/// log line through `{:?}`; every other variant stays readable. Peer-supplied
/// text is escaped and truncated.
impl std::fmt::Debug for Message {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Message::Hello {
                proto,
                node_id,
                node_name,
                host_triple,
                crabfarm_version,
            } => f
                .debug_struct("Hello")
                .field("proto", proto)
                .field("node_id", node_id)
                .field("node_name", &log_safe(node_name))
                .field("host_triple", &log_safe(host_triple))
                .field("crabfarm_version", &log_safe(crabfarm_version))
                .finish(),
            Message::Error { message } => f
                .debug_struct("Error")
                .field("message", &Len(message.len()))
                .finish(),
            Message::JoinRequest {
                node_name,
                public_key,
                ..
            } => f
                .debug_struct("JoinRequest")
                .field("token", &Redacted)
                .field("node_name", &log_safe(node_name))
                .field("public_key", &Len(public_key.len()))
                .finish(),
            Message::JoinAccepted {
                node_id,
                node_cert_der,
                ca_cert_der,
                known_peers,
                cache_key: _,
            } => f
                .debug_struct("JoinAccepted")
                .field("node_id", node_id)
                .field("node_cert_der", &Len(node_cert_der.len()))
                .field("ca_cert_der", &Len(ca_cert_der.len()))
                .field("known_peers", &known_peers.len())
                .field("cache_key", &Redacted)
                .finish(),
            Message::PeerList { peers } => f
                .debug_struct("PeerList")
                .field("peers", &peers.len())
                .finish(),
            Message::StatusUpdate(s) => f.debug_tuple("StatusUpdate").field(&s.node_id).finish(),
            Message::Reserve { job_id } => {
                f.debug_struct("Reserve").field("job_id", job_id).finish()
            }
            Message::Reserved { job_id } => {
                f.debug_struct("Reserved").field("job_id", job_id).finish()
            }
            Message::Busy { job_id } => f.debug_struct("Busy").field("job_id", job_id).finish(),
            Message::JobRequest { spec, .. } => f
                .debug_struct("JobRequest")
                .field("spec", &SpecSummary(spec))
                .field("blob_key", &Redacted)
                .finish(),
            Message::NeedBlobs { hashes } => f
                .debug_struct("NeedBlobs")
                .field("hashes", &hashes.len())
                .finish(),
            Message::BlobChunk {
                hash,
                offset,
                last,
                data,
            } => f
                .debug_struct("BlobChunk")
                .field("hash", hash)
                .field("offset", offset)
                .field("last", last)
                .field("data", &Len(data.len()))
                .finish(),
            Message::Started => f.write_str("Started"),
            Message::Stderr { line } => f
                .debug_struct("Stderr")
                .field("line", &Len(line.len()))
                .finish(),
            Message::Stdout { line } => f
                .debug_struct("Stdout")
                .field("line", &Len(line.len()))
                .finish(),
            Message::Output { hash, size, .. } => f
                .debug_struct("Output")
                .field("hash", hash)
                .field("size", size)
                .finish(),
            Message::Exit { code } => f.debug_struct("Exit").field("code", code).finish(),
            Message::Cancel => f.write_str("Cancel"),
            Message::Tainted { .. } => f.write_str("Tainted"),
            Message::Keepalive => f.write_str("Keepalive"),
            Message::Shutdown => f.write_str("Shutdown"),
            Message::IpcAuth { proto, .. } => f
                .debug_struct("IpcAuth")
                .field("token", &Redacted)
                .field("proto", proto)
                .finish(),
            Message::Submit {
                spec,
                produces,
                externs,
                search_dirs,
                link_libs,
                force_local,
                ..
            } => f
                .debug_struct("Submit")
                .field("force_local", force_local)
                .field("spec", &SpecSummary(spec))
                .field("produces", &produces.len())
                .field("externs", &externs.len())
                .field("search_dirs", &search_dirs.len())
                .field("link_libs", &link_libs.len())
                .finish(),
            Message::RunLocal { reason } => {
                f.debug_struct("RunLocal").field("reason", reason).finish()
            }
            Message::LocalDone {
                code,
                produces,
                capture,
            } => f
                .debug_struct("LocalDone")
                .field("code", code)
                .field("produces", &produces.len())
                .field("capture", &capture.as_ref().map(|c| c.lines.len()))
                .finish(),
            Message::CacheQuery { .. } => f.write_str("CacheQuery"),
            Message::CacheHave { bytes, .. } => {
                f.debug_struct("CacheHave").field("bytes", bytes).finish()
            }
            Message::CacheMiss { .. } => f.write_str("CacheMiss"),
            Message::CacheFetch { .. } => f.write_str("CacheFetch"),
            Message::DialBack { .. } => f
                .debug_struct("DialBack")
                .field("token", &Redacted)
                .finish(),
            Message::Dialed { .. } => f.debug_struct("Dialed").field("token", &Redacted).finish(),
            Message::QueryActivity => f.write_str("QueryActivity"),
            Message::QueueLocal {
                job_id,
                crate_name,
                reason,
                repo_name,
            } => f
                .debug_struct("QueueLocal")
                .field("job_id", job_id)
                .field("crate_name", &log_safe(crate_name))
                .field("repo_name", &repo_name.as_deref().map(log_safe))
                .field("reason", reason)
                .finish(),
            Message::RecentActivity { jobs } => f
                .debug_struct("RecentActivity")
                .field("jobs", &jobs.len())
                .finish(),
            Message::ReloadSettings => f.write_str("ReloadSettings"),
            Message::SettingsReloaded => f.write_str("SettingsReloaded"),
            Message::QueryMachineInfo => f.write_str("QueryMachineInfo"),
            Message::MachineInfo { farm_host } => f
                .debug_struct("MachineInfo")
                .field("farm_host", farm_host)
                .finish(),
            Message::RunMachineTest { peer, reverse } => f
                .debug_struct("RunMachineTest")
                .field("peer", peer)
                .field("reverse", reverse)
                .finish(),
            Message::RequestPeerTest => f.write_str("RequestPeerTest"),
            Message::MachineTestResult {
                outcome,
                elapsed_ms,
            } => f
                .debug_struct("MachineTestResult")
                .field("outcome", outcome)
                .field("elapsed_ms", elapsed_ms)
                .finish(),
            Message::Timing { stage, elapsed_ms } => f
                .debug_struct("Timing")
                .field("stage", stage)
                .field("elapsed_ms", elapsed_ms)
                .finish(),
            Message::PublishOutput { .. } => f.write_str("PublishOutput"),
            Message::ResultAccepted => f.write_str("ResultAccepted"),
            Message::OutputPublished => f.write_str("OutputPublished"),
            Message::DiagnosticJob { spec, .. } => {
                f.debug_struct("DiagnosticJob").field("spec", spec).finish()
            }
            Message::TrackLocalLibrary {
                job_id,
                crate_name,
                produces,
                externs,
                repo_name,
            } => f
                .debug_struct("TrackLocalLibrary")
                .field("job_id", job_id)
                .field("crate_name", &log_safe(crate_name))
                .field("repo_name", &repo_name.as_deref().map(log_safe))
                .field("produces", &produces.len())
                .field("externs", &externs.len())
                .finish(),
            Message::LocalArtifact { .. } => f.write_str("LocalArtifact"),
            Message::LocalArtifactChecked => f.write_str("LocalArtifactChecked"),
            Message::ShutdownIfIdle => f.write_str("ShutdownIfIdle"),
            Message::RemoteBuildProbe { .. } => f.write_str("RemoteBuildProbe"),
            Message::RemoteBuildReady { .. } => f.write_str("RemoteBuildReady"),
            Message::RemoteBuildFile { .. } => f.write_str("RemoteBuildFile"),
            Message::RemoteBuildRun { .. } => f.write_str("RemoteBuildRun"),
            Message::RemoteBuildBinary { .. } => f.write_str("RemoteBuildBinary"),
            Message::RemoteBuildManifest { .. } => f.write_str("RemoteBuildManifest"),
            Message::RemoteBuildMissing { .. } => f.write_str("RemoteBuildMissing"),
            Message::RemoteBuildBlob { .. } => f.write_str("RemoteBuildBlob"),
            Message::RemoteCargo(_) => f.write_str("RemoteCargo"),
            Message::RemoteStarted { .. } => f.write_str("RemoteStarted"),
            Message::RemoteQuery { .. } => f.write_str("RemoteQuery"),
            Message::RemoteState { .. } => f.write_str("RemoteState"),
            Message::RemoteOutput { .. } => f.write_str("RemoteOutput"),
            Message::RemoteAffinity { .. } => f.write_str("RemoteAffinity"),
            Message::RemoteAffinityReply { .. } => f.write_str("RemoteAffinityReply"),
            Message::CoordinatorSubmit { .. } => f.write_str("CoordinatorSubmit"),
            Message::QueryStatus => f.write_str("QueryStatus"),
            Message::FarmStatus {
                local,
                peers,
                counters,
            } => f
                .debug_struct("FarmStatus")
                .field("local", &local.node_id)
                .field("peers", &peers.len())
                .field("counters", &counters.len())
                .finish(),
            Message::RetryLocal { reason } => f
                .debug_struct("RetryLocal")
                .field("reason", reason)
                .finish(),
            Message::QueryEsbuildTools => f.write_str("QueryEsbuildTools"),
            Message::EsbuildTools { tools } => f
                .debug_struct("EsbuildTools")
                .field("tools", &tools.len())
                .finish(),
            Message::EsbuildRequest { spec, .. } => f
                .debug_struct("EsbuildRequest")
                .field("job_id", &spec.job_id)
                .field("version", &spec.version)
                .finish(),
            Message::EsbuildResult { outcome, .. } => f
                .debug_struct("EsbuildResult")
                .field("outcome", outcome)
                .finish(),
            Message::SubmitEsbuild { spec, .. } => f
                .debug_struct("SubmitEsbuild")
                .field("job_id", &spec.job_id)
                .field("version", &spec.version)
                .finish(),
            Message::EsbuildDone {
                outcome,
                remote_peer,
                ..
            } => f
                .debug_struct("EsbuildDone")
                .field("outcome", outcome)
                .field("remote_peer", remote_peer)
                .finish(),
        }
    }
}

#[cfg(test)]
mod tests;
