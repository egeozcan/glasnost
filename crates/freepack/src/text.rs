//! The string table, the spoken lines, and the sound, speech and music
//! lists of the pack.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use glasnost_fmt::csf::{Csf, CsfLabel, CsfString};

use crate::{audio, rules};

/// Selection, movement and attack, each with three short takes.
const LINES: &[(&str, [[&str; 3]; 3])] = &[
    (
        "MEWARD",
        [
            ["warden here", "eyes open", "on watch"],
            ["moving out", "on the line", "right away"],
            ["light them up", "hold the beam", "beam on"],
        ],
    ),
    (
        "MEARC",
        [
            ["arc is charged", "sky is clear", "arc ready"],
            ["arc moving", "new ground", "new angle"],
            ["arc away", "bring it down", "sky fire"],
        ],
    ),
    (
        "MEWRIGHT",
        [
            ["tools ready", "what needs fixing", "what broke"],
            ["careful steps", "on my way", "coming over"],
            ["door is open", "this is ours now", "locks off"],
        ],
    ),
    (
        "MEAEGIS",
        [
            ["shield up", "behind me", "on point"],
            ["steady march", "guard moving", "with me"],
            ["break their line", "no way through", "push through"],
        ],
    ),
    (
        "MEAUREL",
        [
            ["Aurelie here", "the sun is up", "I hear you"],
            ["try to keep up", "bright and early", "keep up"],
            ["good night", "one clean beam", "lights out"],
        ],
    ),
    (
        "KISTOKE",
        [
            ["what now boss", "stoker here", "loaded boss"],
            ["boots on", "going going", "on the march"],
            ["give them lead", "shoot the lot", "open fire"],
        ],
    ),
    (
        "KIBOIL",
        [
            ["boiler is hot", "tube loaded", "mind the heat"],
            ["heavy load", "mind the pipe", "clear a way"],
            ["rocket out", "blow the lid", "rocket away"],
        ],
    ),
    (
        "KIFITTER",
        [
            ["spanner in hand", "who broke it", "need a hand"],
            ["coming through", "bring the oil", "on the job"],
            ["change the locks", "new boss now", "door is mine"],
        ],
    ),
    (
        "KIBURN",
        [
            ["smells like work", "tank is full", "all lit"],
            ["walking warm", "bring the heat", "warm steps"],
            ["burn it all", "more fire", "light it up"],
        ],
    ),
    (
        "KIFOREM",
        [
            ["foreman on site", "back to work", "who is next"],
            ["clear the floor", "on my way", "make a hole"],
            ["you are fired", "knock it flat", "break it down"],
        ],
    ),
    (
        "VCACOLY",
        [
            ["we are many", "the choir hears", "we listen"],
            ["we follow", "along the root", "we drift"],
            ["thorns out", "feed the soil", "let them fall"],
        ],
    ),
    (
        "VCSPIT",
        [
            ["seeds are ripe", "we smell the wind", "pods full"],
            ["drifting", "roots will follow", "on the breeze"],
            ["spores away", "let it bloom", "let go"],
        ],
    ),
    (
        "VCGRAFT",
        [
            ["we mend", "walls can break", "where is the crack"],
            ["creeping in", "slow and quiet", "we creep"],
            ["it will join us", "grow over it", "take root"],
        ],
    ),
    (
        "VCHOUND",
        [
            ["grr", "rrr", "huff rrr"],
            ["huff", "grr huff", "huff huff"],
            ["rrr arr", "arr", "grr arr"],
        ],
    ),
    (
        "VCCANTOR",
        [
            ["sing with me", "I hear your thoughts", "I am here"],
            ["the song moves", "listen", "we draw near"],
            ["your mind is mine", "join the choir", "hear me"],
        ],
    ),
    (
        "MEFOUND",
        [
            ["founder ready", "where to build", "plans ready"],
            ["good ground", "yard moving", "site in view"],
            ["we are not armed", "keep us safe", "no guns here"],
        ],
    ),
    (
        "MEGLEAN",
        [
            ["gleaner here", "holds are open", "field in sight"],
            ["on my way", "gliding out", "smooth ride"],
            ["just ore here", "that is not ore", "ore only"],
        ],
    ),
    (
        "MESKIFF",
        [
            ["skiff ready", "riding high", "ready to glide"],
            ["gliding", "smooth and fast", "across the field"],
            ["bolt away", "cut across", "bolts out"],
        ],
    ),
    (
        "MEHALO",
        [
            ["halo is bright", "ring turning", "ring is hot"],
            ["heavy lift", "halo moving", "full lift"],
            ["burn through", "full ring", "beam away"],
        ],
    ),
    (
        "MEVIGIL",
        [
            ["vigil watching", "sky is ours", "eyes high"],
            ["keeping watch", "new post", "on patrol"],
            ["tracking", "bolts away", "target locked"],
        ],
    ),
    (
        "MELENS",
        [
            ["lens is clean", "focus set", "all in focus"],
            ["steady glass", "finding an angle", "keep it steady"],
            ["focus and fire", "one long beam", "burn a hole"],
        ],
    ),
    (
        "MEBARGE",
        [
            ["barge here", "room for more", "ferry ready"],
            ["land and sea", "ferry moving", "under way"],
            ["we have no guns", "heads down", "hold on"],
        ],
    ),
    (
        "MEKEEL",
        [
            ["keel is steady", "crew ready", "standing by"],
            ["full sail", "cutting water", "turning now"],
            ["broad side", "bolt them", "fire at will"],
        ],
    ),
    (
        "MESPIRE",
        [
            ["spire on watch", "all lamps lit", "lamps ready"],
            ["slow and tall", "spire under way", "slow ahead"],
            ["light the shore", "lower the beam", "full power"],
        ],
    ),
    (
        "MESWIFT",
        [
            ["swift on the ring", "wings warm", "swift ready"],
            ["climbing", "on the wind", "wings up"],
            ["diving", "darts away", "on target"],
        ],
    ),
    (
        "MEKITE",
        [
            ["kite in the air", "hanging on", "high and clear"],
            ["up and over", "riding the wind", "sweeping in"],
            ["bolts free", "from above", "bolt rain"],
        ],
    ),
    (
        "KIWORKS",
        [
            ["works wagon", "need a site", "ready to build"],
            ["hauling the works", "watch the road", "wagons rolling"],
            ["we build things", "wrong wagon boss", "just tools boss"],
        ],
    ),
    (
        "KIHAUL",
        [
            ["hauler here", "what is the load", "room for ore"],
            ["full steam", "to the pit", "tracks turning"],
            ["run it over", "not my job", "wrong job"],
        ],
    ),
    (
        "KIRIVET",
        [
            ["rivet trike", "gun is loaded", "steam up"],
            ["wheels turning", "rolling", "full speed"],
            ["punch a hole", "shell out", "let it rip"],
        ],
    ),
    (
        "KIANVIL",
        [
            ["anvil is hot", "nothing moves us", "hammer ready"],
            ["make some room", "slow is fine", "iron on the road"],
            ["hammer down", "both barrels", "crack them"],
        ],
    ),
    (
        "KIRATTLE",
        [
            ["rattler here", "belts are full", "belts in"],
            ["bumpy ride", "on wheels", "let it roll"],
            ["make some noise", "fill the air", "give them both"],
        ],
    ),
    (
        "KITHUMP",
        [
            ["thumper set", "who is next", "tube ready"],
            ["packing up", "find me a hill", "watch the bumps"],
            ["over the wall", "drop it on them", "here it comes"],
        ],
    ),
    (
        "KICRATE",
        [
            ["crate car", "plenty of room", "doors open"],
            ["she floats", "wet feet boss", "away we go"],
            ["with what", "we carry boss", "no guns boss"],
        ],
    ),
    (
        "KIGYRO",
        [
            ["gyro spinning", "she shakes a bit", "still in the air"],
            ["up we go", "hold your hat", "full spin"],
            ["strafe them", "lead rain", "give them lead"],
        ],
    ),
    (
        "KITUG",
        [
            ["war tug", "coal is dry", "full of steam"],
            ["chugging on", "push the water", "all ahead"],
            ["ram and shoot", "big gun out", "gun away"],
        ],
    ),
    (
        "KIDREAD",
        [
            ["iron breaker", "all guns boss", "iron afloat"],
            ["turning the wheel", "sea is ours", "slow turn"],
            ["sink the lot", "full side", "all guns fire"],
        ],
    ),
    (
        "KIBOMB",
        [
            ["drop forge here", "bay is full", "bombs set"],
            ["heavy wings", "taking off", "coming around"],
            ["bombs away", "let them fall", "open the bay"],
        ],
    ),
    (
        "VCMOTHER",
        [
            ["mother is near", "where shall we root", "we carry life"],
            ["seed in hand", "mother moves", "find the soil"],
            ["no fight in us", "she is too heavy", "keep her safe"],
        ],
    ),
    (
        "VCGRAZE",
        [
            ["hungry", "good soil", "we smell ore"],
            ["to the feast", "we graze", "legs moving"],
            ["we do not bite", "only ore", "no bite"],
        ],
    ),
    (
        "VCBEETLE",
        [
            ["shell is hard", "beetle hears", "we wait"],
            ["many legs", "running", "off we go"],
            ["melt them", "spit", "shell to dust"],
        ],
    ),
    (
        "VCBEHEM",
        [
            ["the ground knows us", "big and calm", "the maw waits"],
            ["make way", "heavy steps", "ground shakes"],
            ["drown them", "open the maw", "bile away"],
        ],
    ),
    (
        "VCTHORN",
        [
            ["quills up", "we bristle", "we see"],
            ["quick feet", "through the brush", "into the wind"],
            ["needle them", "quills away", "let fly"],
        ],
    ),
    (
        "VCSNAIL",
        [
            ["slowly", "we are full", "shell full"],
            ["sliding", "do not rush us", "we slide"],
            ["far and sour", "bile rain", "a long spit"],
        ],
    ),
    (
        "VCLOUSE",
        [
            ["climb in", "warm inside", "room inside"],
            ["crawling", "over the water", "many steps"],
            ["we only carry", "no teeth", "keep us whole"],
        ],
    ),
    (
        "VCWASP",
        [
            ["wings hum", "we hover", "sting ready"],
            ["buzzing", "up on the wind", "we rise"],
            ["sting", "sting and sting", "dive in"],
        ],
    ),
    (
        "VCEEL",
        [
            ["we spark", "deep and cold", "under the tide"],
            ["winding", "through the dark", "we turn"],
            ["shock them", "water burns", "spark away"],
        ],
    ),
    (
        "VCKRAKEN",
        [
            ["the deep wakes", "arms are long", "we are near"],
            ["rising", "the tide moves", "from the deep"],
            ["pull them under", "swallow the shore", "drag them down"],
        ],
    ),
    (
        "VCMOTH",
        [
            ["dust is dry", "we see the lamp", "near the light"],
            ["flutter", "to the light", "wings open"],
            ["dust them", "fall softly", "soft rain"],
        ],
    ),
];

/// Orders for which the unit has a particular job to do. Engineers
/// can enter a friendly building to mend it as well as take a rival's.
// spec: S-0701 claim 18 and F6
const ORDERS: &[(&str, &str, [&str; 2])] = &[
    ("MEWRIGHT", "Capture", ["tools out", "on the job"]),
    ("KIFITTER", "Capture", ["locks first", "spanner ready"]),
    ("VCGRAFT", "Capture", ["we join", "roots in"]),
    ("MEGLEAN", "Harvest", ["ore in sight", "filling up"]),
    ("KIHAUL", "Harvest", ["dig in", "load it up"]),
    ("VCGRAZE", "Harvest", ["we feed", "good ore"]),
    ("MEFOUND", "Deploy", ["yard going up", "site set"]),
    ("KIWORKS", "Deploy", ["break ground", "set the works"]),
    ("VCMOTHER", "Deploy", ["take root", "we grow here"]),
    ("MEBARGE", "Deploy", ["all ashore", "ramp down"]),
    ("KICRATE", "Deploy", ["out you go", "doors wide"]),
    ("VCLOUSE", "Deploy", ["step out", "go free"]),
    ("VCCANTOR", "Deploy", ["sing out", "voices rise"]),
    ("VCCANTOR", "Undeploy", ["fall quiet", "hush now"]),
    (
        "MEAUREL",
        "SecondaryWeaponAttack",
        ["flare away", "sun high"],
    ),
    (
        "MEVIGIL",
        "SecondaryWeaponAttack",
        ["eyes on wings", "sky target"],
    ),
    (
        "MEKEEL",
        "SecondaryWeaponAttack",
        ["air contact", "guns high"],
    ),
    (
        "KIANVIL",
        "SecondaryWeaponAttack",
        ["rockets up", "clip their wings"],
    ),
    (
        "KIRATTLE",
        "SecondaryWeaponAttack",
        ["flak up", "bring it down"],
    ),
    (
        "KITUG",
        "SecondaryWeaponAttack",
        ["flak away", "watch the sky"],
    ),
    (
        "VCBEHEM",
        "SecondaryWeaponAttack",
        ["pull them down", "wings fall"],
    ),
    (
        "VCTHORN",
        "SecondaryWeaponAttack",
        ["thorns high", "pierce the sky"],
    ),
    (
        "VCEEL",
        "SecondaryWeaponAttack",
        ["out of the deep", "upward strike"],
    ),
];

/// One response in the rules and sound list, with its bank samples.
#[derive(Clone, Copy, Debug)]
pub struct Response {
    /// Unit type name.
    pub unit: &'static str,
    /// The part of the rules key after `Voice`.
    pub action: &'static str,
    /// Alternatives for the sound player's random draw.
    pub lines: &'static [&'static str],
}

impl Response {
    /// Keep the names short enough for the bank and preserve the original
    /// Select, Move and Attack entries.
    pub fn name(self) -> String {
        format!("{}{}", self.unit, &self.action[..3])
    }

    /// The file name in the bank.
    pub fn file(self, i: usize) -> String {
        format!("v{}{i}", self.name().to_ascii_lowercase())
    }

    /// Render exactly the same take for the pack and for auditioning.
    pub fn take(self, i: usize) -> glasnost_fmt::pcm::Pcm {
        crate::speech::response(self.unit, self.action, self.lines[i], i)
    }
}

/// Spoken selection, movement and attack quotes for a playable unit type.
pub fn unit_quotes(id: &str) -> Option<[[&'static str; 3]; 3]> {
    LINES.iter().find(|(u, _)| *u == id).map(|(_, q)| *q)
}

/// Keep rules, sample lists and bank in step. The general acknowledgement
/// also covers orders without a more specific voice key.
// spec: S-0701 claims 16 to 18 and F6
pub fn responses() -> impl Iterator<Item = Response> {
    let common = LINES.iter().flat_map(|(unit, lines)| {
        let order: &[&str] = match *unit {
            "VCHOUND" => &["rrr huff", "arr huff"],
            _ if unit.starts_with("ME") => &["copy", "on it"],
            _ if unit.starts_with("KI") => &["right boss", "will do"],
            _ => &["we hear", "as one"],
        };
        let enter: &[&str] = match *unit {
            "VCHOUND" => &["huff grr", "rrr grr"],
            "MESWIFT" => &["on approach", "coming in"],
            "KIBOMB" => &["coming home", "wheels down"],
            "VCMOTH" => &["wings fold", "we land"],
            "MEGLEAN" => &["to the yard", "ore coming in"],
            "KIHAUL" => &["load coming in", "back to base"],
            "VCGRAZE" => &["we bring ore", "we return"],
            _ if unit.starts_with("ME") => &["going in", "all aboard"],
            _ if unit.starts_with("KI") => &["climb in", "inside boss"],
            _ => &["we enter", "gather in"],
        };
        [
            ("Select", lines[0].as_slice()),
            ("Move", &lines[1]),
            ("Attack", &lines[2]),
            ("SpecialAttack", order),
            ("Enter", enter),
        ]
        .map(|(action, lines)| Response {
            unit,
            action,
            lines,
        })
    });
    common.chain(ORDERS.iter().map(|(unit, action, lines)| Response {
        unit,
        action,
        lines,
    }))
}

/// Dialog key, file prefix and speaking voice for each side.
// spec: S-0701 claims 26 and 34
pub const ANNOUNCERS: [(&str, &str, &str); 3] = [
    ("Allied", "nm", "NME"),
    ("Russian", "nk", "NKI"),
    ("Yuri", "nv", "NVC"),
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
    // spec: S-0411 claims 20 and 23: %s takes the name, each space starts a new line.
    ("TXT_MONEY_FORMAT_2", "%s $%d"),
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
    ("fpintro", "Signal Corps", false),
    ("fpscore", "Stand Down", false),
    ("fpload", "Spool Up", false),
    ("fpmus1", "Track Marks", true),
    ("fpmus2", "Phase Relay", true),
    ("fpmus3", "Graveyard Shift", true),
    ("fpmus4", "Numbers Station", true),
    ("fpmus5", "Overcrank", true),
    ("fpmus6", "Copperhead", true),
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
    names.extend(responses().map(Response::name));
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
    for r in responses() {
        let files: Vec<_> = (0..r.lines.len()).map(|i| r.file(i)).collect();
        let _ = writeln!(
            out,
            "\n[{}]\nSounds={}\nControl=RANDOM\nType=GLOBAL\nPriority=HIGH\nVolume=81\nLimit=1",
            r.name(),
            files.join(" "),
        );
    }
    out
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
        let priority = if *kind == "INTERRUPT" {
            "CRITICAL"
        } else {
            "NORMAL"
        };
        let _ = writeln!(
            out,
            "\n[EVA_{name}]\nText={text}.\nType={kind}\nPriority={priority}"
        );
        for (key, prefix, _) in ANNOUNCERS {
            let _ = writeln!(out, "{key}={prefix}{i:02}");
        }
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
