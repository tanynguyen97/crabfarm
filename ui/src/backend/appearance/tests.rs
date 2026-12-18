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
            for minimize_to_tray in [false, true] {
                for auto_install_updates in [false, true] {
                    let value = Appearance {
                        theme,
                        accent,
                        minimize_to_tray,
                        auto_install_updates,
                    };
                    save(&dir, value).unwrap();
                    let loaded = load(&dir);
                    assert!(
                        loaded == value,
                        "saved UI preferences must survive a restart"
                    );
                }
            }
        }
    }
    std::fs::remove_file(dir.join("ui-appearance.conf")).unwrap();
    assert!(load(&dir) == Appearance::default());
    std::fs::remove_dir(dir).unwrap();
}

#[test]
fn minimize_to_tray_is_opt_in_for_existing_and_invalid_preferences() {
    for text in [
        "",
        "theme=dark\naccent=blue",
        "minimize_to_tray=false",
        "minimize_to_tray=unknown",
    ] {
        assert!(!decode(text).minimize_to_tray);
    }
    assert!(decode("minimize_to_tray=true").minimize_to_tray);
}

#[test]
fn automatic_update_installation_is_opt_in() {
    for text in [
        "theme=dark\naccent=blue\nminimize_to_tray=true",
        "auto_install_updates=false",
        "auto_install_updates=unknown",
    ] {
        assert!(!decode(text).auto_install_updates);
    }
    assert!(decode("auto_install_updates=true").auto_install_updates);
}
