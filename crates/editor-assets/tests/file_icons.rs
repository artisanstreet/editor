use super::*;

#[test]
fn names_compound_extensions_and_modes_follow_the_theme() {
    assert_eq!(
        file(Path::new("Cargo.toml"), false),
        AssetId::JETBRAINS_2023_CARGO
    );
    assert_eq!(
        file(Path::new("Cargo.toml"), true),
        AssetId::JETBRAINS_2023_CARGO_DARK
    );
    assert_eq!(
        file(Path::new("src/main.rs"), false),
        AssetId::JETBRAINS_2023_RUSTFILE
    );
    assert_eq!(
        file(Path::new("component.test.ts"), true),
        AssetId::JETBRAINS_2023_TSTEST_DARK
    );
    assert_eq!(
        file(Path::new("component.ts"), true),
        AssetId::JETBRAINS_2023_TYPESCRIPT_DARK
    );
    assert_eq!(file(Path::new("unknown.zzz"), false), LIGHT_FILE);
}
