//! Typed operational settings and capabilities with the existing status wire adapter.
//! Metrics remain extensible; settings keys and encodings are owned here.
use crate::proto::{NodeId, Status};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BuildMode {
    #[default]
    Automatic,
    PreferRemote,
    PreferLocal,
    Adaptive,
}

impl BuildMode {
    /// Stable operational counter encoding, independent of enum declaration order.
    pub fn code(self) -> u64 {
        match self {
            Self::Automatic => 0,
            Self::PreferRemote => 1,
            Self::PreferLocal => 2,
            Self::Adaptive => 3,
        }
    }
    pub fn from_code(code: u64) -> Option<Self> {
        match code {
            0 => Some(Self::Automatic),
            1 => Some(Self::PreferRemote),
            2 => Some(Self::PreferLocal),
            3 => Some(Self::Adaptive),
            _ => None,
        }
    }
}

impl From<bool> for BuildMode {
    fn from(prefer_remote: bool) -> Self {
        if prefer_remote {
            Self::PreferRemote
        } else {
            Self::Automatic
        }
    }
}

/// How to handle the unverified inputs native proc-macro code may read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProcMacroPolicy {
    /// Existing sandbox behavior; optional outside reads remain a known gap.
    #[default]
    Sandbox,
    /// No remote execution or result reuse for proc-macro consumers.
    Strict,
}

/// Optional local status counter scoped to the node's `timing.instance`.
pub const ACTIVITY_REVISION: &str = "activity.revision";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReportedSettings {
    pub slots: u32,
    pub accepting: bool,
    pub local_slots: Option<u32>,
    pub build_mode: Option<BuildMode>,
    pub proc_macro_policy: Option<ProcMacroPolicy>,
    pub cache: Option<bool>,
    pub retain_blobs: Option<bool>,
    pub cache_worktrees: Option<bool>,
    pub cache_max_gb: Option<u64>,
    pub cache_entries_max_gb: Option<u64>,
    pub cache_max_age_days: Option<u64>,
    pub remote_build: Option<bool>,
}

impl ReportedSettings {
    pub fn from_status(local: &Status, counters: &[(String, u64)]) -> Self {
        Self {
            slots: local.slots_total,
            accepting: local.accepting,
            local_slots: Self::local_slots(counters),
            build_mode: unique_value(counters, "build_mode").and_then(BuildMode::from_code),
            proc_macro_policy: Self::proc_macro_policy(counters),
            cache: flag(counters, "cache_configured"),
            retain_blobs: flag(counters, "retain_blobs"),
            cache_worktrees: flag(counters, "cache_worktrees"),
            cache_max_gb: unique_value(counters, "cache_max_gb"),
            cache_entries_max_gb: unique_value(counters, "cache_entries_max_gb"),
            cache_max_age_days: unique_value(counters, "cache_max_age_days"),
            remote_build: flag(counters, "remote_build"),
        }
    }

    pub fn local_slots(counters: &[(String, u64)]) -> Option<u32> {
        unique_value(counters, "local_slots").and_then(|value| value.try_into().ok())
    }

    pub fn proc_macro_policy(counters: &[(String, u64)]) -> Option<ProcMacroPolicy> {
        flag(counters, "proc_macro_strict").map(|strict| {
            if strict {
                ProcMacroPolicy::Strict
            } else {
                ProcMacroPolicy::Sandbox
            }
        })
    }

    /// Encode only reported values; old nodes' missing fields remain unknown.
    pub fn append_counters(self, counters: &mut Vec<(String, u64)>) {
        append(counters, "local_slots", self.local_slots.map(u64::from));
        append(counters, "build_mode", self.build_mode.map(BuildMode::code));
        append(
            counters,
            "proc_macro_strict",
            self.proc_macro_policy
                .map(|p| u64::from(p == ProcMacroPolicy::Strict)),
        );
        append(counters, "cache_configured", self.cache.map(u64::from));
        append(
            counters,
            "cache_worktrees",
            self.cache_worktrees.map(u64::from),
        );
        append(counters, "retain_blobs", self.retain_blobs.map(u64::from));
        append(counters, "cache_max_gb", self.cache_max_gb);
        append(counters, "cache_entries_max_gb", self.cache_entries_max_gb);
        append(counters, "cache_max_age_days", self.cache_max_age_days);
        append(counters, "remote_build", self.remote_build.map(u64::from));
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Capabilities {
    pub input_reuse: Option<bool>,
    pub cache_available: Option<bool>,
    /// Presence also indicates support for machine diagnostics.
    pub farm_host: Option<bool>,
}

impl Capabilities {
    pub fn from_counters(counters: &[(String, u64)]) -> Self {
        Self {
            input_reuse: flag(counters, "input_reuse_supported"),
            cache_available: flag(counters, "cache_enabled"),
            farm_host: farm_host(counters, None),
        }
    }

    pub fn append_counters(self, counters: &mut Vec<(String, u64)>) {
        append(
            counters,
            "input_reuse_supported",
            self.input_reuse.map(u64::from),
        );
        append(
            counters,
            "cache_enabled",
            self.cache_available.map(u64::from),
        );
        append(counters, "farm_host", self.farm_host.map(u64::from));
    }
}

pub fn farm_host(counters: &[(String, u64)], peer: Option<NodeId>) -> Option<bool> {
    match peer {
        Some(peer) => flag(counters, &format!("farm_host.{}", peer.to_hex())),
        None => flag(counters, "farm_host"),
    }
}

pub fn append_peer_farm_host(counters: &mut Vec<(String, u64)>, peer: NodeId, host: bool) {
    append(
        counters,
        &format!("farm_host.{}", peer.to_hex()),
        Some(u64::from(host)),
    );
}

/// Display metadata carried in the existing IPC status counters. Do not infer
/// the package version from the wire protocol version.
pub fn node_version(counters: &[(String, u64)], peer: Option<NodeId>) -> Option<&str> {
    let prefix = version_prefix(peer);
    let mut values = counters
        .iter()
        .filter_map(|(name, value)| name.strip_prefix(&prefix).map(|version| (version, *value)));
    let (version, value) = values.next()?;
    (value == 1 && valid_node_version(version) && values.next().is_none()).then_some(version)
}

pub fn append_node_version(counters: &mut Vec<(String, u64)>, peer: Option<NodeId>, version: &str) {
    if valid_node_version(version) {
        counters.push((format!("{}{version}", version_prefix(peer)), 1));
    }
}

fn version_prefix(peer: Option<NodeId>) -> String {
    match peer {
        Some(peer) => format!("node_version.{}.", peer.to_hex()),
        None => "node_version.local.".into(),
    }
}

pub fn valid_node_version(version: &str) -> bool {
    !version.is_empty()
        && version.len() <= 96
        && version
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+'))
}

fn append(counters: &mut Vec<(String, u64)>, key: &str, value: Option<u64>) {
    // A settings/capability value has one producer, independent of metrics.
    counters.retain(|(name, _)| name != key);
    if let Some(value) = value {
        counters.push((key.into(), value));
    }
}

fn flag(counters: &[(String, u64)], key: &str) -> Option<bool> {
    match unique_value(counters, key) {
        Some(0) => Some(false),
        Some(1) => Some(true),
        _ => None,
    }
}

fn unique_value(counters: &[(String, u64)], key: &str) -> Option<u64> {
    let mut values = counters.iter().filter(|(name, _)| name == key);
    let value = values.next()?.1;
    values.next().is_none().then_some(value)
}

#[cfg(test)]
mod tests;
