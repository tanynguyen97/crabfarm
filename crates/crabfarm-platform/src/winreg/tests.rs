use super::*;

#[test]
fn expand_env_replaces_known_variables_and_leaves_unknown_ones() {
    let root = std::env::var("SystemRoot").expect("SystemRoot on Windows");
    assert_eq!(
        expand_env(r"%SystemRoot%\system32"),
        format!(r"{root}\system32")
    );
    assert_eq!(
        expand_env("%CRABFARM_NO_SUCH_VARIABLE%"),
        "%CRABFARM_NO_SUCH_VARIABLE%"
    );
    assert_eq!(expand_env(r"C:\plain"), r"C:\plain");
}
