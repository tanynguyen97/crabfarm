use super::*;
use crate::{dashboard::tab_icon, model::Tab};

#[test]
fn every_tab_icon_is_embedded() {
    for tab in Tab::ALL {
        let path = tab_icon(tab).path();
        let bytes = AppAssets
            .load(&path)
            .unwrap_or_else(|error| panic!("tab icon {path} does not load: {error}"))
            .unwrap_or_else(|| panic!("tab icon {path} is not embedded"));
        assert!(!bytes.is_empty(), "tab icon {path} is empty");
    }
}

#[test]
fn tab_icons_are_distinct() {
    let mut paths: Vec<_> = Tab::ALL
        .into_iter()
        .map(|tab| tab_icon(tab).path())
        .collect();
    let count = paths.len();
    paths.sort();
    paths.dedup();
    assert_eq!(paths.len(), count, "tabs share an icon: {paths:?}");
}
