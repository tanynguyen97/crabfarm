//! Value interpretation shared by the classifier and the untrusted-peer guard.
//! This does not decide whether either policy accepts a value.

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Emit<'a> {
    pub kind: &'a str,
    pub path: Option<&'a str>,
}

pub(crate) fn emits(value: &str) -> impl Iterator<Item = Emit<'_>> {
    value.split(',').map(|item| {
        let (kind, path) = item
            .split_once('=')
            .map_or((item, None), |(k, p)| (k, Some(p)));
        Emit { kind, path }
    })
}

pub(crate) fn crate_types(value: &str) -> impl Iterator<Item = &str> {
    value.split(',').map(str::trim).filter(|t| !t.is_empty())
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Codegen<'a> {
    pub key: &'a str,
    pub value: &'a str,
}

pub(crate) fn codegen(value: &str) -> Codegen<'_> {
    let (key, value) = value.split_once('=').unwrap_or((value, ""));
    Codegen { key, value }
}

pub(crate) fn custom_target(value: &str) -> bool {
    value.ends_with(".json") || value.contains(['/', '\\'])
}
