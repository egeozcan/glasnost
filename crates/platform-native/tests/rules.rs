//! The desktop rules commands must fail before opening a window, with
//! a useful local error even when no game is installed.
#![cfg(not(target_arch = "wasm32"))]

use std::process::Command;

fn rejected(args: &[&str], reason: &str) {
    let output = Command::new(env!("CARGO_BIN_EXE_glasnost"))
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .args(args)
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success() && err.contains(reason), "{err}");
}

#[test]
fn rules_require_an_explicit_game_install_and_exclude_the_benchmark() {
    rejected(&["--viewer", "--rules", "r"], "--game");
    rejected(&["--game", "--check-rules"], "--game-dir");
    rejected(
        &[
            "--game",
            "--game-dir",
            ".",
            "--check-rules",
            "--lua-map",
            "recipe.lua",
        ],
        "--lua-map",
    );
    rejected(
        &[
            "--game",
            "--game-dir",
            ".",
            "--rules",
            "r",
            "--bench",
            "default",
        ],
        "--bench",
    );
    rejected(
        &["--game", "--game-dir", ".", "--export-rules"],
        "needs a value",
    );
    // A single dash still makes a valid substring for a map search.
    rejected(&["--game", "--map", "-", "--check-rules"], "--game-dir");
    for flag in [
        "--rules",
        "--export-rules",
        "--map",
        "--game-dir",
        "--lua-map",
    ] {
        for next in [
            "--check-rules",
            "--rules",
            "--export-rules",
            "--map",
            "-h",
            "",
        ] {
            rejected(
                &["--game", "--game-dir", ".", flag, next],
                &format!("{flag} needs a value"),
            );
        }
    }
    rejected(
        &["--game", "--game-dir", ".", "--rules", ".", "--check-rules"],
        "regular file",
    );
}

#[test]
fn reports_invalid_inputs_by_name_without_exposing_the_directory() {
    let dir = std::env::temp_dir().join(format!("glasnost-rules-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("bad.jsonc");
    for (bytes, why) in [
        (&b"\xff\xfe"[..], "UTF-8"),
        (b"{\n  \"schema\": 8\n}", "bad.jsonc:2:"),
    ] {
        std::fs::write(&path, bytes).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_glasnost"))
            .args(["--game", "--game-dir", ".", "--check-rules", "--rules"])
            .arg(&path)
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success());
        assert!(err.contains("bad.jsonc") && err.contains(why), "{err}");
        assert!(!err.contains("glasnost-rules-"));
    }
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

#[test]
fn local_mods_require_gameplay_and_report_failures_in_argument_order() {
    rejected(&["--game", "--mod", "m.zip"], "--game-dir");
    rejected(&["--viewer", "--game-dir", ".", "--mod", "m.zip"], "--game");
    rejected(&["--mod", "--game"], "--mod needs a value");
    rejected(&["--mod", "a.zip", "--mod", "b.zip"], "--game");
    let demo = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../site/mods/Frost-and-Ember.zip"
    );
    let ordered = |first, second| ["--game", "--game-dir", ".", "--mod", first, "--mod", second];
    rejected(&ordered(demo, "."), "ZIP 2: Choose a regular ZIP");
    rejected(&ordered(".", demo), "ZIP 1: Choose a regular ZIP");
    rejected(&ordered(demo, demo), "already in the list");
    for extra in [
        &["--rules", "a.jsonc"][..],
        &["--check-rules"],
        &["--export-rules", "a.jsonc"],
        &["--map", "test"],
        &["--lua-ai", "b.lua"],
        &["--bench", "default"],
        &["--viewer"],
        &["--offscreen"],
    ] {
        rejected(
            &[&["--game", "--game-dir", ".", "--mod", "m.zip"][..], extra].concat(),
            "--mod",
        );
    }
    // Gameplay mod combined with --lua-map is rejected with the cosmetic-only diagnostic.
    rejected(
        &[
            "--game",
            "--game-dir",
            ".",
            "--mod",
            demo,
            "--lua-map",
            "a.lua",
        ],
        "--lua-map only allows client-only cosmetic --mod/--mod-dir packages",
    );
    // Client-only cosmetic --mod-dir combined with --lua-map passes CLI validation.
    let cosmetic_dir =
        std::env::temp_dir().join(format!("glasnost-cosmetic-lua-map-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&cosmetic_dir);
    std::fs::create_dir_all(&cosmetic_dir).unwrap();
    std::fs::write(
        cosmetic_dir.join("mod.json"),
        r#"{"schema":1,"name":"Cosmetic Tiles","client_only":true,"tilesets":"tilesets.json"}"#,
    )
    .unwrap();
    std::fs::write(
        cosmetic_dir.join("tilesets.json"),
        r#"{"schema":1,"biomes":[{"id":"ash","name":"Ash"}]}"#,
    )
    .unwrap();
    let cosmetic_out = Command::new(env!("CARGO_BIN_EXE_glasnost"))
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .args([
            "--game",
            "--game-dir",
            ".",
            "--frames",
            "1",
            "--lua-map",
            "a.lua",
            "--mod-dir",
        ])
        .arg(&cosmetic_dir)
        .output()
        .unwrap();
    let cosmetic_err = String::from_utf8_lossy(&cosmetic_out.stderr);
    let _ = std::fs::remove_dir_all(&cosmetic_dir);
    assert_ne!(
        cosmetic_out.status.code(),
        Some(2),
        "client-only cosmetic mod should pass --lua-map CLI validation: {cosmetic_err}"
    );
    assert!(
        !cosmetic_err.contains("only allows client-only cosmetic"),
        "{cosmetic_err}"
    );
    rejected(&["--game", "--game-dir", ".", "--mod", "."], "regular ZIP");
    rejected(&["--game", "--game-dir", ".", "--mod", file!()], "ZIP");
}
