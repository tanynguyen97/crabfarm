use super::*;

#[test]
fn appearance_round_trips_and_unknown_values_keep_defaults() {
    let dir = std::env::temp_dir().join(format!("crabfarm-appearance-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    assert_eq!(
        decode("theme=unknown\naccent=unknown").theme,
        ThemeChoice::System
    );
    assert_eq!(
        decode("theme=unknown\naccent=unknown").accent,
        AccentChoice::Orange
    );
    for theme in [ThemeChoice::System, ThemeChoice::Light, ThemeChoice::Dark] {
        for accent in AccentChoice::ALL {
            let value = Appearance { theme, accent };
            save(&dir, value).unwrap();
            let loaded = load(&dir);
            assert!(loaded == value, "saved appearance must survive a restart");
        }
    }
    std::fs::remove_file(dir.join("ui-appearance.conf")).unwrap();
    assert!(load(&dir) == Appearance::default());
    std::fs::remove_dir(dir).unwrap();
}
