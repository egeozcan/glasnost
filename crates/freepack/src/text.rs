//! The string table, the spoken lines, and the sound, speech and music
//! lists of the pack.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use glasnost_fmt::csf::{Csf, CsfLabel, CsfString};

use crate::{audio, rules};

/// What each unit says: when selected, sent somewhere, and told to attack,
/// two lines each.
pub const LINES: &[(&str, [&str; 6])] = &[
    (
        "MEWARD",
        [
            "warden here",
            "eyes open",
            "moving out",
            "on the line",
            "light them up",
            "hold the beam",
        ],
    ),
    (
        "MEARC",
        [
            "arc is charged",
            "sky is clear",
            "carrying the arc",
            "new ground",
            "arc away",
            "bring it down",
        ],
    ),
    (
        "MEWRIGHT",
        [
            "tools ready",
            "what needs fixing",
            "careful steps",
            "on my way",
            "opening the door",
            "this is ours now",
        ],
    ),
    (
        "MEAEGIS",
        [
            "shield up",
            "behind me",
            "steady march",
            "guard moving",
            "break their line",
            "no way through",
        ],
    ),
    (
        "MEAUREL",
        [
            "Aurelie listening",
            "the sun is up",
            "try to keep up",
            "bright and early",
            "good night",
            "one clean beam",
        ],
    ),
    (
        "KISTOKE",
        [
            "what now boss",
            "stoker here",
            "boots on",
            "going going",
            "give them lead",
            "shoot the lot",
        ],
    ),
    (
        "KIBOIL",
        [
            "boiler is hot",
            "tube loaded",
            "heavy load moving",
            "mind the pipe",
            "rocket out",
            "blow the lid",
        ],
    ),
    (
        "KIFITTER",
        [
            "spanner in hand",
            "who broke it",
            "coming through",
            "bring the oil",
            "change the locks",
            "under new management",
        ],
    ),
    (
        "KIBURN",
        [
            "smells like work",
            "tank is full",
            "walking warm",
            "bring the heat",
            "burn it all",
            "more fire",
        ],
    ),
    (
        "KIFOREM",
        [
            "foreman on site",
            "back to work",
            "clear the floor",
            "I will do it myself",
            "you are fired",
            "knock it flat",
        ],
    ),
    (
        "VCACOLY",
        [
            "we are many",
            "the choir hears",
            "as one",
            "we follow the root",
            "thorns out",
            "feed the soil",
        ],
    ),
    (
        "VCSPIT",
        [
            "seeds are ripe",
            "we smell the wind",
            "drifting",
            "roots will follow",
            "spores away",
            "let it bloom",
        ],
    ),
    (
        "VCGRAFT",
        [
            "we mend",
            "every wall has a crack",
            "creeping in",
            "slow and quiet",
            "it will join us",
            "grow over it",
        ],
    ),
    (
        "VCHOUND",
        ["grr", "rrr", "huff", "grr huff", "rrr arr", "arr"],
    ),
    (
        "VCCANTOR",
        [
            "sing with me",
            "I hear your thoughts",
            "the song moves",
            "listen",
            "your mind is mine",
            "join the choir",
        ],
    ),
    (
        "MEFOUND",
        [
            "founder ready",
            "where do we build",
            "finding good ground",
            "rolling the yard",
            "we are not armed",
            "keep us safe",
        ],
    ),
    (
        "MEGLEAN",
        [
            "gleaner here",
            "holds are open",
            "to the field",
            "back to the ore",
            "we only carry ore",
            "that is not ore",
        ],
    ),
    (
        "MESKIFF",
        [
            "skiff ready",
            "riding high",
            "gliding",
            "smooth and fast",
            "bolt away",
            "cut across",
        ],
    ),
    (
        "MEHALO",
        [
            "halo is bright",
            "ring turning",
            "heavy lift",
            "halo moving",
            "burn through",
            "full ring",
        ],
    ),
    (
        "MEVIGIL",
        [
            "vigil watching",
            "sky is ours",
            "keeping watch",
            "new post",
            "tracking",
            "clear the sky",
        ],
    ),
    (
        "MELENS",
        [
            "lens is clean",
            "focus set",
            "easy with the glass",
            "finding an angle",
            "focus and fire",
            "one long beam",
        ],
    ),
    (
        "MEBARGE",
        [
            "barge here",
            "room for more",
            "over land and sea",
            "ferry moving",
            "we have no guns",
            "keep your heads down",
        ],
    ),
    (
        "MEKEEL",
        [
            "keel is steady",
            "crew ready",
            "full sail",
            "cutting water",
            "broad side",
            "bolt them",
        ],
    ),
    (
        "MESPIRE",
        [
            "spire on watch",
            "all lamps lit",
            "slow and tall",
            "spire under way",
            "light the horizon",
            "lower the beam",
        ],
    ),
    (
        "MESWIFT",
        [
            "swift on the ring",
            "wings warm",
            "climbing",
            "on the wind",
            "diving",
            "darts away",
        ],
    ),
    (
        "MEKITE",
        [
            "kite in the air",
            "hanging on",
            "up and over",
            "riding the wind",
            "bolts free",
            "from above",
        ],
    ),
    (
        "KIWORKS",
        [
            "works wagon",
            "need a site",
            "hauling the works",
            "watch the road",
            "we build things",
            "wrong wagon boss",
        ],
    ),
    (
        "KIHAUL",
        [
            "hauler here",
            "what is the load",
            "full steam",
            "to the pit",
            "I could run it over",
            "not my job",
        ],
    ),
    (
        "KIRIVET",
        [
            "rivet tank",
            "gun is loaded",
            "tracks turning",
            "rolling",
            "punch a hole",
            "shell out",
        ],
    ),
    (
        "KIANVIL",
        [
            "anvil is hot",
            "nothing moves us",
            "make some room",
            "slow is fine",
            "hammer down",
            "both barrels",
        ],
    ),
    (
        "KIRATTLE",
        [
            "rattler here",
            "belts are full",
            "bumpy ride",
            "on wheels",
            "make some noise",
            "fill the air",
        ],
    ),
    (
        "KITHUMP",
        [
            "thumper set",
            "who gets a present",
            "packing up",
            "find me a hill",
            "over the wall",
            "drop it on them",
        ],
    ),
    (
        "KICRATE",
        [
            "crate car",
            "plenty of room",
            "she floats honest",
            "wet feet boss",
            "with what",
            "we carry boss",
        ],
    ),
    (
        "KIGYRO",
        [
            "gyro spinning",
            "she shakes a bit",
            "up we go",
            "hold your hat",
            "strafe them",
            "lead rain",
        ],
    ),
    (
        "KITUG",
        [
            "war tug",
            "coal is dry",
            "chugging along",
            "push the water",
            "ram and shoot",
            "fire the big one",
        ],
    ),
    (
        "KIDREAD",
        [
            "iron breaker",
            "all guns boss",
            "turning the wheel",
            "sea is ours",
            "sink the lot",
            "full side",
        ],
    ),
    (
        "KIBOMB",
        [
            "drop forge here",
            "bay is full",
            "heavy in the air",
            "taking off",
            "bombs away",
            "special delivery",
        ],
    ),
    (
        "VCMOTHER",
        [
            "mother is near",
            "where shall we root",
            "carrying the seed",
            "mother moves",
            "mother does not fight",
            "she is too heavy",
        ],
    ),
    (
        "VCGRAZE",
        [
            "hungry",
            "good soil",
            "to the feast",
            "we graze",
            "we do not bite",
            "only ore",
        ],
    ),
    (
        "VCBEETLE",
        [
            "shell is hard",
            "beetle hears",
            "many legs",
            "running",
            "melt them",
            "spit",
        ],
    ),
    (
        "VCBEHEM",
        [
            "the ground knows us",
            "big and calm",
            "make way",
            "heavy steps",
            "drown them in bile",
            "open the maw",
        ],
    ),
    (
        "VCTHORN",
        [
            "quills up",
            "we bristle",
            "quick feet",
            "through the brush",
            "needle them",
            "quills away",
        ],
    ),
    (
        "VCSNAIL",
        [
            "slowly",
            "we are full",
            "sliding",
            "do not rush us",
            "far and sour",
            "bile rain",
        ],
    ),
    (
        "VCLOUSE",
        [
            "climb in",
            "warm inside",
            "crawling",
            "over the water",
            "we only carry",
            "no teeth",
        ],
    ),
    (
        "VCWASP",
        [
            "wings hum",
            "we hover",
            "buzzing",
            "up on the wind",
            "sting",
            "sting and sting",
        ],
    ),
    (
        "VCEEL",
        [
            "we spark",
            "deep and cold",
            "winding",
            "through the dark",
            "shock them",
            "light in the water",
        ],
    ),
    (
        "VCKRAKEN",
        [
            "the deep wakes",
            "arms are long",
            "rising",
            "the tide moves",
            "pull them under",
            "swallow the shore",
        ],
    ),
    (
        "VCMOTH",
        [
            "dust is dry",
            "we see the lamp",
            "flutter",
            "to the light",
            "dust them",
            "fall softly",
        ],
    ),
];

/// The announcer's lines: event, words, and how it queues.
pub const NEWS: &[(&str, &str, &str)] = &[
    ("ConstructionComplete", "building ready", "QUEUE"),
    ("UnitReady", "unit ready", "QUEUE"),
    ("NewConstructionOptions", "new plans open", "QUEUE"),
    ("Building", "building", "STANDARD"),
    ("Training", "training", "STANDARD"),
    ("OnHold", "on hold", "STANDARD"),
    ("Canceled", "order dropped", "STANDARD"),
    ("UnableToComply", "work in hand", "STANDARD"),
    ("CannotDeployHere", "no room here", "STANDARD"),
    ("StructureSold", "building sold", "QUEUE"),
    ("UnitSold", "unit sold", "QUEUE"),
    ("UnitRepaired", "unit repaired", "QUEUE"),
    ("UnitPromoted", "unit promoted", "QUEUE"),
    ("InsufficientFunds", "we need more money", "STANDARD"),
    ("UnitLost", "unit lost", "QUEUE"),
    ("LowPower", "power is low", "QUEUE"),
    (
        "OurBaseIsUnderAttack",
        "our base is under attack",
        "INTERRUPT",
    ),
    ("OurAllyIsUnderAttack", "our ally is under attack", "QUEUE"),
    ("OreMinerUnderAttack", "harvester under attack", "INTERRUPT"),
    ("YouHaveLost", "the field is lost", "INTERRUPT"),
    ("PlayerDefeated", "a rival has fallen", "QUEUE"),
    ("YouAreVictorious", "the field is ours", "INTERRUPT"),
    ("PrimaryBuildingSelected", "first building set", "STANDARD"),
    ("NewRallyPointEstablished", "meeting point set", "STANDARD"),
    ("BuildingCaptured", "building taken", "QUEUE"),
    ("TechBuildingLost", "outpost lost", "QUEUE"),
    ("StructureGarrisoned", "building manned", "QUEUE"),
    ("StructureAbandoned", "building left empty", "QUEUE"),
    ("BuildingOnLine", "building switched on", "STANDARD"),
    ("BuildingOffLine", "building switched off", "STANDARD"),
    ("SelectTarget", "pick a target", "STANDARD"),
    ("BridgeRepaired", "bridge repaired", "QUEUE"),
    ("NuclearMissileReady", "furnace rocket ready", "QUEUE"),
    (
        "NuclearMissileLaunched",
        "warning furnace rocket in the air",
        "INTERRUPT",
    ),
    (
        "NuclearSiloDetected",
        "warning rocket furnace found",
        "QUEUE",
    ),
    ("IronCurtainReady", "slag plating ready", "QUEUE"),
    (
        "IronCurtainActivated",
        "warning slag plating in use",
        "QUEUE",
    ),
    (
        "IronCurtainDetected",
        "warning plating works found",
        "QUEUE",
    ),
    ("LightningStormReady", "halo storm ready", "QUEUE"),
    (
        "LightningStormCreated",
        "warning halo storm rising",
        "INTERRUPT",
    ),
    ("WeatherDeviceReady", "warning storm crown found", "QUEUE"),
    ("ChronosphereReady", "gate ready", "QUEUE"),
    ("ChronosphereActivated", "warning gate in use", "QUEUE"),
    ("ChronosphereDetected", "warning gate found", "QUEUE"),
    ("ReinforcementsReady", "more troops ready", "QUEUE"),
    ("PsychicDominatorReady", "grand chorus ready", "QUEUE"),
    (
        "PsychicDominatorActivated",
        "warning grand chorus begins",
        "INTERRUPT",
    ),
    (
        "PsychicDominatorDetected",
        "warning choir loft found",
        "QUEUE",
    ),
    ("SpyPlaneReady", "scout ready", "QUEUE"),
    ("GeneticMutatorReady", "change ready", "QUEUE"),
    ("GeneticMutatorActivated", "warning change begins", "QUEUE"),
    ("GeneticMutatorDetected", "warning change found", "QUEUE"),
    ("ForceShieldReady", "dome ready", "QUEUE"),
    ("PsychicRevealReady", "far whisper ready", "QUEUE"),
];

/// Fixed texts of the interface.
const WORDS: &[(&str, &str)] = &[
    ("TXT_READY", "Ready"),
    ("TXT_HOLD", "On hold"),
    ("TXT_CHARGING", "Charging"),
    ("TXT_FIRESTORM_ON", "Active"),
    ("TXT_MONEY_FORMAT_2", "%hs - $%d"),
    ("TXT_POWER_DRAIN", "Power %d / %d"),
    ("TXT_REPAIR_MODE", "Repair"),
    ("TXT_SELL_MODE", "Sell"),
    ("TXT_SHADOW", "Unexplored"),
    ("TXT_TECHNICIAN", "Technician"),
    ("Tip:Tab1", "Buildings"),
    ("Tip:Tab2", "Defences"),
    ("Tip:Tab3", "Infantry"),
    ("Tip:Tab4", "Vehicles"),
    ("Tip:ScrollUp", "Scroll up"),
    ("Tip:ScrollDown", "Scroll down"),
    ("Tip:Disabled", "Not available"),
    ("Tip:OptionsButton", "Options"),
    ("Tip:DiplomacyButton", "Players"),
    ("Tip:Rocket", "Rockets"),
    ("Tip:MachineGun", "Guns"),
    ("Tip:Repair", "Repair"),
    ("MSG:SelAcrossMap", "Selected across the map"),
    ("MSG:SelAcrossScreen", "Selected across the screen"),
    ("MSG:NothingSelected", "Nothing selected"),
    ("MSG:PlanningModeNoStop", "Stop cannot be part of a plan"),
    (
        "MSG:PlanningModeNoScatter",
        "Scatter cannot be part of a plan",
    ),
    (
        "MSG:PlanningModeNoGuardArea",
        "Guard cannot be part of a plan",
    ),
    (
        "MSG:PlanningModeNoDeploy",
        "Deploy cannot be part of a plan",
    ),
    (
        "MSG:PlanningModeLoopHelp",
        "Click the first point to close the loop",
    ),
    (
        "MSG:PlanningModeInvalidNodeX",
        "That point cannot be reached",
    ),
    (
        "MSG:PlanningModeDeleteHelp",
        "Press Delete to remove a point",
    ),
    ("MODE:Battle", "Battle"),
    ("TIP:Battle", "The last side standing wins"),
    ("MODE:Free", "Free for all"),
    ("TIP:Free", "No alliances: everyone for themselves"),
    ("MODE:Skirmish", "Skirmish"),
];

/// The music: file, title, and whether it plays in battle.
pub const TUNES: [(&str, &str, bool); 9] = [
    ("fpintro", "Three Banners", false),
    ("fpscore", "After the Field", false),
    ("fpload", "Laying Tables", false),
    ("fpmus1", "Glass and Light", true),
    ("fpmus2", "Foundry Shift", true),
    ("fpmus3", "Root Hymn", true),
    ("fpmus4", "Long Convoy", true),
    ("fpmus5", "Slag Parade", true),
    ("fpmus6", "Night Bloom", true),
];

/// The string table.
pub fn strings() -> Vec<u8> {
    let mut all: BTreeMap<String, String> = BTreeMap::new();
    for (k, v) in WORDS {
        all.insert((*k).to_owned(), (*v).to_owned());
    }
    for (k, v) in rules::NAMES {
        all.insert(format!("Name:{k}"), (*v).to_owned());
    }
    for t in TUNES {
        all.insert(format!("THEME:{}", t.0), t.1.to_owned());
    }
    Csf {
        version: 3,
        language: 0,
        unused: 0,
        labels: all
            .into_iter()
            .map(|(k, v)| CsfLabel {
                name: k.into_bytes(),
                strings: vec![CsfString {
                    units: v.encode_utf16().collect(),
                    extra: None,
                }],
            })
            .collect(),
    }
    .write()
}

/// The sound list.
// spec: S-0701 Import mapping (sound entries)
pub fn sound_ini() -> String {
    let mut out = String::from("; Sounds of the Glasnost free pack.\n[SoundList]\n");
    let mut names: Vec<String> = audio::SOUNDS.iter().map(|s| s.name.to_owned()).collect();
    for (id, _) in LINES {
        names.extend(["Sel", "Mov", "Att"].map(|k| format!("{id}{k}")));
    }
    for (i, n) in names.iter().enumerate() {
        let _ = writeln!(out, "{}={n}", i + 1);
    }
    out += "\n[Defaults]\nVolume=70\nMinVolume=12\nPriority=NORMAL\nControl=\nType=LOCAL SHROUD\nLimit=4\nRange=12\n";
    for s in audio::SOUNDS {
        let files: Vec<String> = (0..s.takes).map(|i| audio::file(s.name, i)).collect();
        let _ = writeln!(
            out,
            "\n[{}]\nSounds={}\n{}",
            s.name,
            files.join(" "),
            s.keys.replace(';', "\n")
        );
    }
    for (id, _) in LINES {
        for (k, key) in ["Sel", "Mov", "Att"].iter().enumerate() {
            let _ = writeln!(
                out,
                "\n[{id}{key}]\nSounds={} {}\nControl=RANDOM\nType=GLOBAL\nPriority=HIGH\nVolume=88\nLimit=1",
                voice_file(id, 2 * k),
                voice_file(id, 2 * k + 1),
            );
        }
    }
    out
}

/// The file of a unit's line.
pub fn voice_file(id: &str, line: usize) -> String {
    format!("v{}{line}", id.to_lowercase())
}

/// The announcer's list.
// spec: S-0701 Import mapping (announcement entries)
pub fn news_ini() -> String {
    let mut out = String::from("; Announcements of the Glasnost free pack.\n[DialogList]\n");
    for (i, n) in NEWS.iter().enumerate() {
        let _ = writeln!(out, "{}=EVA_{}", i + 1, n.0);
    }
    for (i, (name, words, kind)) in NEWS.iter().enumerate() {
        let mut c = words.chars();
        let text = c.next().map_or(String::new(), |f| {
            f.to_uppercase().collect::<String>() + c.as_str()
        });
        let _ = writeln!(
            out,
            "\n[EVA_{name}]\nText={text}.\nType={kind}\nPriority={}\nAllied=nm{i:02}\nRussian=nk{i:02}\nYuri=nv{i:02}",
            if *kind == "INTERRUPT" {
                "CRITICAL"
            } else {
                "NORMAL"
            },
        );
    }
    out
}

/// The music list.
// spec: S-0703 Import mapping (themes)
pub fn theme_ini() -> String {
    let mut out = String::from("; Music of the Glasnost free pack.\n[Themes]\n");
    let name = |i: usize| {
        ["INTRO", "SCORE", "LOADING"]
            .get(i)
            .map_or_else(|| format!("FPMUS{}", i - 2), |s| (*s).to_owned())
    };
    for i in 0..TUNES.len() {
        let _ = writeln!(out, "{}={}", i + 1, name(i));
    }
    for (i, (file, _, play)) in TUNES.iter().enumerate() {
        let _ = writeln!(
            out,
            "\n[{}]\nName=THEME:{file}\nSound={file}\nNormal={}\nRepeat={}",
            name(i),
            if *play { "yes" } else { "no" },
            if *play { "no" } else { "yes" }
        );
    }
    out
}
