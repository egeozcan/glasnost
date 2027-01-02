//! Synthetic inputs shared by the tournament and snapshot tools (design #636).

use std::fs;
use std::path::PathBuf;

use glasnost_app::game::mod_package::pack::pack;
use sha2::{Digest, Sha256};

const CLIENT: &str = r#"{
    "schema":1, "name":"Players",
    "dependencies":[{"id":"helpers","version":"1"}],
    "modules":[{"name":"strategy","file":"strategy.lua"}],
    "imports":{"modules":[
        {"from":"helpers","name":"legacy","as":"bot"},
        {"from":"helpers","name":"scout","as":"other"},
        {"from":"helpers","name":"opening","as":"bonus"}
    ]},
    "ai":"ai.lua", "ais":[{"name":"Scout","file":"named.lua"}],
    "scripts":[{"file":"start.lua","events":["start"]}]
}"#;

pub struct Mods {
    pub root: PathBuf,
    pub library: PathBuf,
    client: PathBuf,
}

impl Mods {
    pub fn new(tool: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("glasnost-linked-{tool}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let library = root.join("library");
        let client = root.join("players");
        fs::create_dir_all(&library).unwrap();
        fs::create_dir(&client).unwrap();
        fs::write(
            library.join("mod.json"),
            r#"{
            "schema":1, "name":"Helpers", "id":"helpers", "version":"1",
            "modules":[
                {"name":"legacy","file":"legacy.lua"},
                {"name":"scout","file":"scout.lua"},
                {"name":"opening","file":"opening.lua"},
                {"name":"unused","file":"unused.lua"}
            ],
            "exports":{"modules":["legacy","scout","opening"]}
        }"#,
        )
        .unwrap();
        for file in ["legacy.lua", "scout.lua", "opening.lua", "unused.lua"] {
            fs::write(library.join(file), "return 1").unwrap();
        }
        fs::write(client.join("mod.json"), CLIENT).unwrap();
        fs::write(client.join("strategy.lua"), "return require('other')").unwrap();
        for (file, alias) in [
            ("ai.lua", "bot"),
            ("named.lua", "strategy"),
            ("start.lua", "bonus"),
        ] {
            fs::write(
                client.join(file),
                format!("memory.n = (memory.n or 0) + require('{alias}')"),
            )
            .unwrap();
        }
        pack(&library, &root.join("library.zip")).unwrap();
        pack(&client, &root.join("players.zip")).unwrap();
        Self {
            root,
            library,
            client,
        }
    }

    // Record with a packed provider and restore with a packed consumer.
    pub fn record(&self) -> [String; 4] {
        [
            "--mod".into(),
            self.root.join("library.zip").display().to_string(),
            "--mod-dir".into(),
            self.client.display().to_string(),
        ]
    }

    pub fn restore(&self) -> [String; 4] {
        [
            "--mod-dir".into(),
            self.library.display().to_string(),
            "--mod".into(),
            self.root.join("players.zip").display().to_string(),
        ]
    }

    pub fn pinned(&self) -> [String; 4] {
        let digest = Sha256::digest(fs::read(self.root.join("library.zip")).unwrap());
        let hash = glasnost_net::sim::hex(&digest.into());
        let pinned = CLIENT.replace(
            r#""version":"1""#,
            &format!(r#""version":"1","sha256":"{hash}""#),
        );
        fs::write(self.client.join("mod.json"), pinned).unwrap();
        let zip = self.root.join("pinned.zip");
        pack(&self.client, &zip).unwrap();
        fs::write(self.client.join("mod.json"), CLIENT).unwrap();
        let mut args = self.restore();
        args[3] = zip.display().to_string();
        args
    }
}

impl Drop for Mods {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}
