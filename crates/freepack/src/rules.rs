//! The rules, art settings and other text data of the pack: an invented
//! world of three sides. Every number here is our own.
//!
//! The texts use a few shorthands that [`expand`] fills in: `@ME`, `@KI`
//! and `@VC` are the countries of a side, `@ALL` those of all three, and
//! `@drive`, `@hover`, `@walk`, `@fly`, `@ship` and `@jet` the movement
//! methods.

use std::fmt::Write as _;

use crate::buildings::{Civil, Role, Style};
use crate::{infantry, terrain, text, units};

/// The sides: letters of their types, name, style and countries.
pub const SIDES: [(&str, &str, Style, &[&str]); 3] = [
    (
        "ME",
        "Meridian Compact",
        Style::Meridian,
        &["Averne", "Solhavn", "Tirenne", "Brightwater"],
    ),
    (
        "KI",
        "Kiln Combine",
        Style::Kiln,
        &["Dravik", "Morrowgate", "Cinderholt"],
    ),
    (
        "VC",
        "Verdant Choir",
        Style::Choir,
        &["Lithe", "Vesper", "Umbrel"],
    ),
];

/// The building roles with the endings of their type names and icons.
pub const ROLES: [(Role, &str); 16] = [
    (Role::Yard, "YARD"),
    (Role::Power, "POWR"),
    (Role::Refinery, "REFN"),
    (Role::Barracks, "BARR"),
    (Role::Factory, "FACT"),
    (Role::Radar, "RADR"),
    (Role::Lab, "LABO"),
    (Role::Pad, "PADS"),
    (Role::Dock, "DOCK"),
    (Role::Depot, "DEPO"),
    (Role::Gun, "GUNN"),
    (Role::Flak, "FLAK"),
    (Role::Heavy, "HEVY"),
    (Role::Strike, "STRK"),
    (Role::Support, "SUPP"),
    (Role::Mint, "MINT"),
];

/// The neutral buildings.
pub const CIVILS: [(Civil, &str); 22] = [
    (Civil::Pump, "CVPUMP"),
    (Civil::Infirmary, "CVINFI"),
    (Civil::Workshop, "CVWORX"),
    (Civil::Cottage, "CVCOTT"),
    (Civil::Flats, "CVFLAT"),
    (Civil::Tower, "CVTOWR"),
    (Civil::Terrace, "CVTERR"),
    (Civil::Rotunda, "CVROTU"),
    (Civil::Farm, "CVFARM"),
    (Civil::Cistern, "CVCIST"),
    (Civil::Ruin, "CVRUIN"),
    (Civil::Lamp, "CVLAMP"),
    (Civil::Shop, "CVSHOP"),
    (Civil::Hotel, "CVHOTL"),
    (Civil::Cinema, "CVCINE"),
    (Civil::Store, "CVSTOR"),
    (Civil::Twin(0), "CVFLT2"),
    (Civil::Twin(1), "CVTWR2"),
    (Civil::Twin(2), "CVSHP2"),
    (Civil::Twin(3), "CVHTL2"),
    (Civil::Twin(4), "CVSTR2"),
    (Civil::Twin(5), "CVTER2"),
];

fn style(side: usize) -> Style {
    SIDES[side].2
}

/// Fills in the shorthands.
pub fn expand(text: &str) -> String {
    let all: Vec<&str> = SIDES.iter().flat_map(|s| s.3.iter().copied()).collect();
    let mut t = text.replace("@ALL", &all.join(","));
    for (letters, _, _, countries) in SIDES {
        t = t.replace(&format!("@{letters}"), &countries.join(","));
    }
    for (k, id) in [
        ("@drive", "{4A582741-9839-11d1-B709-00A024DDAFD1}"),
        ("@hover", "{4A582742-9839-11d1-B709-00A024DDAFD1}"),
        ("@walk", "{4A582744-9839-11d1-B709-00A024DDAFD1}"),
        ("@fly", "{4A582746-9839-11d1-B709-00A024DDAFD1}"),
        ("@ship", "{2BEA74E1-7CCA-11d3-BE14-00104B62A16C}"),
        ("@jet", "{92612C46-F71F-11d1-AC9F-006008055BB5}"),
    ] {
        t = t.replace(k, id);
    }
    t
}

/// The section names of a text.
pub fn sections(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|l| Some(l.trim().strip_prefix('[')?.strip_suffix(']')?.to_owned()))
        .collect()
}

/// The value of `key` in `section`.
pub fn value(text: &str, section: &str, key: &str) -> Option<String> {
    let mut on = false;
    for l in text.lines().map(str::trim) {
        if let Some(s) = l.strip_prefix('[') {
            on = s.strip_suffix(']') == Some(section);
        } else if on
            && let Some((k, v)) = l.split_once('=')
            && k == key
        {
            return Some(v.to_owned());
        }
    }
    None
}

/// Soldiers: type, name, line of description, and settings.
const INFANTRY: &str = "
[MEWARD]
Cost=190
Strength=105
Armor=none
Speed=4
Sight=6
Primary=PulseRifle
Prerequisite=MEBARR
Occupier=yes
OccupyWeapon=PulseNest
Owner=@ME
[MEARC]
Cost=330
Strength=95
Armor=none
Speed=4
Sight=8
Primary=ArcTube
Prerequisite=MEBARR
Owner=@ME
[MEWRIGHT]
Cost=520
Strength=80
Armor=none
Speed=4
Sight=5
Engineer=yes
Prerequisite=MEBARR
Owner=@ME
[MEAEGIS]
Cost=560
Strength=265
Armor=plate
Speed=3
Sight=7
Primary=BeamLance
Prerequisite=MEBARR,MERADR
Crushable=no
Owner=@ME
[MEAUREL]
Cost=1450
Strength=240
Armor=flak
Speed=6
Sight=9
Primary=SunLance
Secondary=SunFlare
C4=yes
SelfHealing=yes
BuildLimit=1
Prerequisite=MEBARR,MELABO
Owner=@ME
[KISTOKE]
Cost=130
Strength=120
Armor=none
Speed=4
Sight=5
Primary=StubGun
Prerequisite=KIBARR
Occupier=yes
OccupyWeapon=StubNest
Owner=@KI
[KIBOIL]
Cost=290
Strength=125
Armor=flak
Speed=3
Sight=7
Primary=BoilerRocket
Prerequisite=KIBARR
Owner=@KI
[KIFITTER]
Cost=490
Strength=95
Armor=none
Speed=4
Sight=5
Engineer=yes
Prerequisite=KIBARR
Owner=@KI
[KIBURN]
Cost=470
Strength=230
Armor=flak
Speed=4
Sight=6
Primary=TorchJet
Prerequisite=KIBARR,KIRADR
Explodes=yes
Owner=@KI
DeathWeapon=BoilerBurst
[KIFOREM]
Cost=1550
Strength=380
Armor=plate
Speed=4
Sight=8
Primary=RivetCannon
C4=yes
SelfHealing=yes
BuildLimit=1
Prerequisite=KIBARR,KILABO
Owner=@KI
[VCACOLY]
Cost=150
Strength=90
Armor=none
Speed=5
Sight=6
Primary=ThornRifle
Prerequisite=VCBARR
Occupier=yes
OccupyWeapon=ThornNest
SelfHealing=yes
Owner=@VC
[VCSPIT]
Cost=310
Strength=100
Armor=none
Speed=5
Sight=8
Primary=SeekerSpore
Prerequisite=VCBARR
SelfHealing=yes
Owner=@VC
[VCGRAFT]
Cost=505
Strength=85
Armor=none
Speed=5
Sight=5
Engineer=yes
Prerequisite=VCBARR
Owner=@VC
[VCHOUND]
Cost=240
Strength=150
Armor=none
Speed=9
Sight=8
Primary=HoundBite
Prerequisite=VCBARR
Crushable=yes
DetectDisguise=yes
SelfHealing=yes
Owner=@VC
[VCCANTOR]
Cost=1500
Strength=260
Armor=flak
Speed=5
Sight=9
Primary=ChoirHymn
Secondary=CantorShriek
PipScale=MindControl
SelfHealing=yes
ImmuneToPsionics=yes
BuildLimit=1
Prerequisite=VCBARR,VCLABO
Owner=@VC
Deployer=yes
DeployFire=yes
UndeployDelay=8
[CVMAN]
Cost=45
Strength=40
Armor=none
Speed=3
Sight=2
TechLevel=-1
Fraidycat=yes
Nominal=yes
[CVWOMAN]
Cost=45
Strength=40
Armor=none
Speed=3
Sight=2
TechLevel=-1
Fraidycat=yes
Nominal=yes
[CVWORK]
Cost=45
Strength=55
Armor=none
Speed=3
Sight=2
TechLevel=-1
Fraidycat=yes
Nominal=yes
";

/// Vehicles, ships and hovering craft.
const VEHICLES: &str = "
[MEFOUND]
Cost=2900
Strength=950
Armor=heavy
Speed=4
Sight=6
DeploysInto=MEYARD
Prerequisite=MEFACT,MEDEPO
Weight=5
Owner=@ME
[MEGLEAN]
Cost=1250
Strength=840
Armor=medium
Speed=6
Sight=4
Harvester=yes
Storage=20
Dock=MEREFN
Prerequisite=MEFACT,MEREFN
Weight=4
Owner=@ME
[MESKIFF]
Cost=660
Strength=310
Armor=medium
Speed=8
Sight=7
Primary=SkiffBolt
Prerequisite=MEFACT
Weight=3
Owner=@ME
[MEHALO]
Cost=1280
Strength=610
Armor=heavy
Speed=5
Sight=7
Turret=yes
Primary=HaloBeam
Prerequisite=MEFACT,MELABO
Weight=4
Owner=@ME
[MEVIGIL]
Cost=580
Strength=240
Armor=light
Speed=9
Sight=8
Turret=yes
Primary=VigilPulse
Secondary=VigilFlak
Prerequisite=MEFACT
Weight=2
Owner=@ME
[MELENS]
Cost=1180
Strength=260
Armor=light
Speed=5
Sight=8
Turret=yes
Primary=LensBeam
Prerequisite=MEFACT,MERADR
Weight=3
Owner=@ME
[MEBARGE]
Cost=820
Strength=420
Armor=light
Speed=7
Sight=5
Passengers=8
SizeLimit=6
PipScale=Passengers
Locomotor=@hover
SpeedType=Hover
MovementZone=Amphibious
Naval=yes
Prerequisite=MEDOCK
Weight=4
Owner=@ME
[MEKITE]
Cost=940
Strength=280
Armor=light
Speed=14
Sight=8
Turret=no
Primary=KiteBolts
JumpjetSpeed=17
JumpjetHeight=620
JumpjetTurnRate=6
Prerequisite=MEFACT,MERADR
Owner=@ME
[MEKEEL]
Cost=980
Strength=620
Armor=medium
Speed=8
Sight=7
Turret=yes
Primary=KeelBolt
Secondary=VigilFlak
Prerequisite=MEDOCK
Weight=5
Owner=@ME
[MESPIRE]
Cost=2150
Strength=1150
Armor=heavy
Speed=4
Sight=9
Turret=yes
Primary=SpireBeam
Prerequisite=MEDOCK,MELABO
Weight=7
Owner=@ME
[KIWORKS]
Cost=2900
Strength=1100
Armor=heavy
Speed=3
Sight=6
DeploysInto=KIYARD
Prerequisite=KIFACT,KIDEPO
Weight=6
Owner=@KI
[KIHAUL]
Cost=1200
Strength=1050
Armor=heavy
Speed=4
Sight=4
Harvester=yes
Storage=26
Dock=KIREFN
Prerequisite=KIFACT,KIREFN
Weight=5
Owner=@KI
[KIRIVET]
Cost=720
Strength=430
Armor=heavy
Speed=6
Sight=6
Turret=yes
Primary=RivetShell
Prerequisite=KIFACT
Weight=4
Owner=@KI
[KIANVIL]
Cost=1540
Strength=880
Armor=heavy
Speed=3
Sight=6
Turret=yes
Primary=AnvilTwin
Secondary=AnvilRack
SelfHealing=yes
Prerequisite=KIFACT,KILABO
Weight=6
Owner=@KI
[KIRATTLE]
Cost=520
Strength=290
Armor=light
Speed=7
Sight=8
Turret=yes
Primary=RattleGun
Secondary=RattleFlak
Prerequisite=KIFACT
Weight=3
Owner=@KI
[KITHUMP]
Cost=990
Strength=230
Armor=light
Speed=4
Sight=7
Primary=ThumperMortar
Prerequisite=KIFACT,KIRADR
Weight=4
Owner=@KI
[KICRATE]
Cost=780
Strength=520
Armor=medium
Speed=5
Sight=5
Passengers=10
SizeLimit=6
PipScale=Passengers
Locomotor=@hover
SpeedType=Hover
MovementZone=Amphibious
Naval=yes
Prerequisite=KIDOCK
Weight=5
Owner=@KI
[KIGYRO]
Cost=880
Strength=330
Armor=light
Speed=12
Sight=8
Turret=no
Primary=GyroGun
JumpjetSpeed=13
JumpjetHeight=560
JumpjetTurnRate=5
Prerequisite=KIFACT,KIRADR
Owner=@KI
[KITUG]
Cost=1050
Strength=760
Armor=heavy
Speed=6
Sight=7
Turret=yes
Primary=TugShell
Secondary=RattleFlak
Prerequisite=KIDOCK
Weight=6
Owner=@KI
[KIDREAD]
Cost=2350
Strength=1400
Armor=heavy
Speed=3
Sight=8
Turret=yes
Primary=DreadShell
Prerequisite=KIDOCK,KILABO
Weight=9
Owner=@KI
[VCMOTHER]
Cost=2900
Strength=900
Armor=heavy
Speed=4
Sight=6
DeploysInto=VCYARD
SelfHealing=yes
Prerequisite=VCFACT,VCDEPO
Weight=5
Owner=@VC
[VCGRAZE]
Cost=1150
Strength=780
Armor=medium
Speed=5
Sight=4
Harvester=yes
Storage=22
Dock=VCREFN
SelfHealing=yes
Prerequisite=VCFACT,VCREFN
Weight=4
Owner=@VC
[VCBEETLE]
Cost=610
Strength=330
Armor=medium
Speed=8
Sight=7
Turret=yes
Primary=BeetleSpit
SelfHealing=yes
Prerequisite=VCFACT
Weight=3
Owner=@VC
[VCBEHEM]
Cost=1420
Strength=790
Armor=heavy
Speed=4
Sight=6
Turret=yes
Primary=BehemothBile
Secondary=BehemothGore
SelfHealing=yes
Prerequisite=VCFACT,VCLABO
Weight=6
Owner=@VC
[VCTHORN]
Cost=560
Strength=265
Armor=light
Speed=8
Sight=8
Turret=yes
Primary=ThornBurst
Secondary=ThornQuills
SelfHealing=yes
Prerequisite=VCFACT
Weight=2
Owner=@VC
[VCSNAIL]
Cost=1080
Strength=310
Armor=medium
Speed=3
Sight=7
Primary=SnailLob
SelfHealing=yes
Prerequisite=VCFACT,VCRADR
Weight=4
Owner=@VC
[VCLOUSE]
Cost=760
Strength=460
Armor=light
Speed=7
Sight=5
Passengers=8
SizeLimit=6
PipScale=Passengers
Locomotor=@hover
SpeedType=Hover
MovementZone=Amphibious
Naval=yes
SelfHealing=yes
Prerequisite=VCDOCK
Weight=4
Owner=@VC
[VCWASP]
Cost=900
Strength=255
Armor=light
Speed=15
Sight=8
Turret=no
Primary=WaspSting
JumpjetSpeed=19
JumpjetHeight=590
JumpjetTurnRate=8
SelfHealing=yes
Prerequisite=VCFACT,VCRADR
Owner=@VC
[VCEEL]
Cost=960
Strength=580
Armor=medium
Speed=9
Sight=7
Turret=yes
Primary=EelJolt
Secondary=ThornQuills
SelfHealing=yes
Prerequisite=VCDOCK
Weight=5
Owner=@VC
[VCKRAKEN]
Cost=2250
Strength=1250
Armor=heavy
Speed=4
Sight=8
Turret=yes
Primary=KrakenGush
SelfHealing=yes
Prerequisite=VCDOCK,VCLABO
Weight=8
Owner=@VC
[CVCAR]
Cost=300
Strength=140
Armor=light
Speed=8
Sight=2
TechLevel=-1
Weight=2
[CVLORRY]
Cost=400
Strength=210
Armor=light
Speed=6
Sight=2
TechLevel=-1
Weight=3
";

/// Aircraft that fly from a pad.
/// The Swift's wing mounts limit its bank, the Moth's nose guns its
/// pitch. The Dropforge releases from the centre, so it can turn harder.
/// The ring heights clear the raised wing and tail at full bank.
// spec: S-0105 claim 42, S-0313 claims 1-3 (only the drawing tilts)
// spec: S-0601 claim 18 (mobile control rings)
const AIRCRAFT: &str = "
[MESWIFT]
Cost=1150
Strength=170
Armor=light
Speed=32
ROT=10
Sight=8
Ammo=2
Primary=SwiftDart
PitchAngle=4
RollAngle=5
MindControlRingOffset=321
Fighter=yes
Dock=MEPADS
Prerequisite=MEPADS
Owner=@ME
[KIBOMB]
Cost=1300
Strength=290
Armor=light
Speed=22
ROT=8
Sight=7
Ammo=3
Primary=DropBomb
MindControlRingOffset=385
Fighter=yes
Dock=KIPADS
Prerequisite=KIPADS
Owner=@KI
[VCMOTH]
Cost=1100
Strength=210
Armor=light
Speed=27
ROT=8
Sight=8
Ammo=2
Primary=MothDust
PitchAngle=2
RollAngle=10
MindControlRingOffset=320
Dock=VCPADS
SelfHealing=yes
Prerequisite=VCPADS
Owner=@VC
";

/// What differs between the sides' buildings of a role: cost, strength and
/// power for the three sides, and the settings they share, where `#` stands
/// for the side's letters.
const BUILDINGS: [(Role, [[i32; 3]; 3], &str); 16] = [
    (
        // spec: S-0415 claim 9 (the pack-up sound belongs to the building)
        Role::Yard,
        [[2900, 1300, 0], [2900, 1600, 0], [2900, 1200, 0]],
        "TechLevel=-1\nFactory=BuildingType\nUndeploysInto=%\nPackupSound=SndPackUp\nConstructionYard=yes\nArmor=concrete\nSight=8\nBaseNormal=yes\nPrerequisite=\n",
    ),
    (
        Role::Power,
        [[640, 640, 130], [560, 760, 100], [600, 600, 115]],
        "Armor=wood\nSight=4\nBuildCat=Power\n",
    ),
    (
        Role::Refinery,
        [[1750, 940, -45], [1700, 1150, -40], [1650, 900, -35]],
        "Armor=wood\nSight=6\nRefinery=yes\nDockUnload=yes\nStorage=200\nFreeUnit=%\nPrerequisite=POWER\nBuildCat=Resource\n",
    ),
    (
        Role::Barracks,
        [[480, 560, -12], [420, 720, -10], [450, 520, -10]],
        "Armor=steel\nSight=5\nFactory=InfantryType\nPrerequisite=POWER\nExitCoord=128,256,0\n",
    ),
    (
        Role::Factory,
        [[1850, 1050, -35], [1900, 1350, -30], [1800, 980, -30]],
        "Armor=steel\nSight=5\nFactory=UnitType\nWeaponsFactory=yes\nPrerequisite=PROC,BARRACKS\nExitCoord=512,256,0\n",
    ),
    (
        Role::Radar,
        [[950, 620, -55], [1000, 800, -50], [900, 600, -45]],
        "Armor=wood\nSight=11\nRadar=yes\nPowered=yes\nPrerequisite=PROC\n",
    ),
    (
        Role::Lab,
        [[1900, 560, -95], [2000, 720, -90], [1850, 540, -85]],
        "Armor=wood\nSight=6\nPrerequisite=FACTORY,RADAR\n",
    ),
    (
        Role::Pad,
        [[880, 620, -30], [840, 760, -25], [860, 590, -25]],
        "Armor=wood\nSight=5\nFactory=AircraftType\nHelipad=yes\nUnitReload=yes\nNumberOfDocks=1\nPrerequisite=RADAR\n",
    ),
    (
        Role::Dock,
        [[1050, 1080, -28], [1100, 1300, -25], [1000, 1000, -22]],
        "Armor=concrete\nSight=8\nFactory=UnitType\nNaval=yes\nWaterBound=yes\nWeaponsFactory=yes\nPrerequisite=PROC\n",
    ),
    (
        Role::Depot,
        [[780, 1020, -30], [740, 1200, -25], [760, 960, -25]],
        "Armor=wood\nSight=5\nUnitRepair=yes\nNumberOfDocks=1\nPrerequisite=FACTORY\n",
    ),
    (
        Role::Gun,
        [[620, 470, -18], [580, 620, -12], [600, 450, -12]],
        "Armor=steel\nSight=7\nBuildCat=Combat\nTurret=yes\nTurretAnimIsVoxel=yes\nTurretAnimY=15\nTurretAnimZAdjust=-16\nPowered=yes\nPrerequisite=BARRACKS\nGuardRange=9\nIsBaseDefense=yes\n",
    ),
    (
        Role::Flak,
        [[760, 480, -28], [700, 640, -22], [720, 460, -20]],
        "Armor=steel\nSight=9\nBuildCat=Combat\nTurret=yes\nTurretAnimIsVoxel=yes\nTurretAnimY=15\nTurretAnimZAdjust=-16\nPowered=yes\nPrerequisite=BARRACKS\nGuardRange=11\nIsBaseDefense=yes\nLandTargeting=1\nNavalTargeting=6\n",
    ),
    (
        Role::Heavy,
        [[1450, 640, -80], [1550, 860, -65], [1500, 620, -70]],
        "Armor=steel\nSight=9\nBuildCat=Combat\nPowered=yes\nPrerequisite=RADAR\nGuardRange=11\nIsBaseDefense=yes\n",
    ),
    (
        Role::Strike,
        [[4700, 1050, -190], [4900, 1300, -180], [4600, 980, -175]],
        "Armor=concrete\nSight=5\nPowered=yes\nBuildLimit=1\nPrerequisite=TECH\n",
    ),
    (
        Role::Support,
        [[2300, 780, -95], [2400, 950, -90], [2200, 740, -85]],
        "Armor=wood\nSight=6\nPowered=yes\nBuildLimit=1\nPrerequisite=TECH\n",
    ),
    (
        Role::Mint,
        [[2450, 840, -140], [2350, 1000, -130], [2300, 800, -125]],
        "Armor=wood\nSight=5\nOrePurifier=yes\nPowered=yes\nBuildLimit=1\nPrerequisite=TECH\n",
    ),
];

/// What a single side's building adds.
const BUILDING_EXTRAS: &str = "
[MEGUNN]
Primary=TowerBolt
TurretAnim=METURR
[MEFLAK]
Primary=TowerDart
TurretAnim=MEFLAKT
[MEHEVY]
Primary=PrismLance
[KIGUNN]
Primary=TowerShell
TurretAnim=KITURR
[KIFLAK]
Primary=TowerFlak
TurretAnim=KIFLAKT
[KIHEVY]
Primary=SlagMortar
[VCGUNN]
Primary=TowerSpit
TurretAnim=VCTURR
[VCFLAK]
Primary=TowerQuills
TurretAnim=VCFLAKT
[VCHEVY]
Primary=Screamer
[MESTRK]
SuperWeapon=HaloStorm
[KISTRK]
SuperWeapon=FurnaceRocket
NukeSilo=yes
[VCSTRK]
SuperWeapon=GrandChorus
[MESUPP]
SuperWeapon=AegisDome
[KISUPP]
SuperWeapon=SlagPlating
[VCSUPP]
SuperWeapon=FarWhisper
PsychicDetectionRadius=12
[VCPOWR]
SelfHealing=yes
[MEPOWR]
Powered=no
";

/// Neutral buildings.
const CIVIL: &str = "
[CVPUMP]
Strength=620
Armor=steel
Sight=6
Capturable=yes
NeedsEngineer=yes
ProduceCashStartup=800
ProduceCashAmount=25
ProduceCashDelay=110
Unsellable=yes
Explodes=yes
[CVINFI]
Strength=560
Armor=wood
Sight=6
Capturable=yes
NeedsEngineer=yes
InfantryGainSelfHeal=1
Unsellable=yes
[CVWORX]
Strength=640
Armor=wood
Sight=6
Capturable=yes
NeedsEngineer=yes
UnitsGainSelfHeal=1
Unsellable=yes
[CVCOTT]
Strength=260
Armor=wood
Sight=4
CanBeOccupied=yes
MaxNumberOccupants=4
CanOccupyFire=yes
[CVFLAT]
Strength=520
Armor=concrete
Sight=5
CanBeOccupied=yes
MaxNumberOccupants=8
CanOccupyFire=yes
[CVTOWR]
Strength=640
Armor=concrete
Sight=6
CanBeOccupied=yes
MaxNumberOccupants=10
CanOccupyFire=yes
[CVTERR]
Strength=480
Armor=concrete
Sight=5
CanBeOccupied=yes
MaxNumberOccupants=8
CanOccupyFire=yes
[CVROTU]
Strength=600
Armor=concrete
Sight=6
CanBeOccupied=yes
MaxNumberOccupants=10
CanOccupyFire=yes
[CVSHOP]
Strength=420
Armor=concrete
Sight=5
CanBeOccupied=yes
MaxNumberOccupants=6
CanOccupyFire=yes
[CVHOTL]
Strength=560
Armor=concrete
Sight=5
CanBeOccupied=yes
MaxNumberOccupants=8
CanOccupyFire=yes
[CVCINE]
Strength=480
Armor=concrete
Sight=5
CanBeOccupied=yes
MaxNumberOccupants=6
CanOccupyFire=yes
[CVSTOR]
Strength=520
Armor=concrete
Sight=5
CanBeOccupied=yes
MaxNumberOccupants=8
CanOccupyFire=yes
[CVFARM]
Strength=300
Armor=wood
Sight=4
CanBeOccupied=yes
MaxNumberOccupants=5
CanOccupyFire=yes
[CVCIST]
Strength=240
Armor=steel
Sight=3
[CVRUIN]
Strength=420
Armor=concrete
Sight=3
CanBeOccupied=yes
MaxNumberOccupants=6
CanOccupyFire=yes
[CVLAMP]
Strength=30
Armor=none
Sight=1
Insignificant=yes
[CVFLT2]
Strength=520
Armor=concrete
Sight=5
CanBeOccupied=yes
MaxNumberOccupants=8
CanOccupyFire=yes
[CVTWR2]
Strength=640
Armor=concrete
Sight=6
CanBeOccupied=yes
MaxNumberOccupants=10
CanOccupyFire=yes
[CVSHP2]
Strength=420
Armor=concrete
Sight=5
CanBeOccupied=yes
MaxNumberOccupants=6
CanOccupyFire=yes
[CVHTL2]
Strength=560
Armor=concrete
Sight=5
CanBeOccupied=yes
MaxNumberOccupants=8
CanOccupyFire=yes
[CVSTR2]
Strength=520
Armor=concrete
Sight=5
CanBeOccupied=yes
MaxNumberOccupants=8
CanOccupyFire=yes
[CVTER2]
Strength=480
Armor=concrete
Sight=5
CanBeOccupied=yes
MaxNumberOccupants=8
CanOccupyFire=yes
";

/// The three arsenals, then weapons used by the silo and the Burner.
// spec: S-0301 claims 20-22 (shot animations), S-0306 claims 1, 23,
// S-0312 (DeathWeapon), S-0215 (DeployFire)
const WEAPONS: &str = "
[PulseRifle]
Damage=17
ROF=22
Range=4.75
Speed=100
Projectile=PulseShot
Warhead=Pulse
Report=SndPulse
Anim=IONJET
[PulseNest]
Damage=20
ROF=20
Range=6
Speed=100
Projectile=Unseen
Warhead=Pulse
Report=SndPulse
OccupantAnim=FLASHC
[ArcTube]
Damage=40
ROF=62
Range=7.5
Speed=80
Projectile=ArcDart
Warhead=Lance
Report=SndArc
Anim=FLASHC
[BeamLance]
Damage=46
ROF=52
Range=5.25
Speed=100
Projectile=Unseen
Warhead=Beam
Report=SndBeam
IsLaser=yes
LaserInnerColor=205,255,255
LaserOuterColor=0,200,255
LaserOuterSpread=0,30,0
LaserDuration=11
Anim=FLASHC
[SunLance]
Damage=125
ROF=46
Range=7.5
Speed=100
Projectile=Unseen
Warhead=Beam
Report=SndSun
IsLaser=yes
LaserInnerColor=255,240,190
LaserOuterColor=255,170,60
LaserOuterSpread=0,30,20
LaserDuration=14
Anim=FLASHX
[SunFlare]
Damage=70
ROF=50
Range=9
Speed=80
Projectile=AirDart
Warhead=IonBurst
Report=SndArc
Anim=FLASHX
[SkiffBolt]
Damage=44
ROF=46
Range=5.75
Speed=70
Projectile=Bolt
Warhead=Lance
Report=SndBolt
Anim=IONJET
[HaloBeam]
Damage=84
ROF=62
Range=6.25
Speed=100
Projectile=Unseen
Warhead=Beam
Report=SndBeam
IsLaser=yes
LaserInnerColor=205,255,255
LaserOuterColor=0,200,255
LaserOuterSpread=0,30,0
LaserDuration=15
Anim=FLASHX
[VigilPulse]
Damage=16
ROF=18
Range=5
Speed=100
Projectile=PulseShot
Warhead=Pulse
Report=SndPulse
Anim=IONJET
[VigilFlak]
Damage=32
ROF=22
Range=9.5
Speed=92
Projectile=AirBolt
Warhead=IonBurst
Report=SndArc
Anim=IONJET
[LensBeam]
Damage=135
ROF=128
Range=11.5
MinimumRange=3
Speed=100
Projectile=Unseen
Warhead=SplitBeam
Report=SndLens
IsLaser=yes
LaserInnerColor=205,255,255
LaserOuterColor=0,200,255
LaserOuterSpread=0,30,0
LaserDuration=22
Anim=FLASHX
[KiteBolts]
Damage=21
ROF=15
Range=5.5
Speed=90
Projectile=KiteBolt
Warhead=Lance
Report=SndPulse
Burst=2
Anim=IONJET
[KeelBolt]
Damage=54
ROF=42
Range=7.5
Speed=96
Projectile=DeckBolt
Warhead=Lance
Report=SndBolt
Anim=IONJET
[SpireBeam]
Damage=205
ROF=118
Range=14.5
MinimumRange=2
Speed=100
Projectile=Unseen
Warhead=SplitBeam
Report=SndLens
IsLaser=yes
LaserInnerColor=205,255,255
LaserOuterColor=0,200,255
LaserOuterSpread=0,30,0
LaserDuration=26
Anim=FLASHX
[SwiftDart]
Damage=110
ROF=26
Range=6
Speed=72
Projectile=StrikeDart
Warhead=Lance
Report=SndArc
Burst=2
Anim=FLASHC
[TowerBolt]
Damage=62
ROF=38
Range=7.75
Speed=80
Projectile=Bolt
Warhead=Lance
Report=SndBolt
Anim=IONJET
[TowerDart]
Damage=48
ROF=30
Range=10.5
Speed=82
Projectile=WatchDart
Warhead=IonBurst
Report=SndArc
Anim=FLASHC
[PrismLance]
Damage=170
ROF=92
Range=9.5
Speed=100
Projectile=Unseen
Warhead=Beam
Report=SndLens
IsLaser=yes
LaserInnerColor=255,255,255
LaserOuterColor=40,220,255
LaserOuterSpread=30,30,0
LaserDuration=20
Anim=FLASHX
[StubGun]
Damage=15
ROF=17
Range=4.25
Speed=100
Projectile=Tracer
Warhead=Slug
Report=SndStub
Anim=GUNJET
[StubNest]
Damage=18
ROF=15
Range=5.5
Speed=100
Projectile=Unseen
Warhead=Slug
Report=SndStub
OccupantAnim=FLASHO
[BoilerRocket]
Damage=46
ROF=74
Range=6.75
Speed=73
Projectile=Rocket
Warhead=Pierce
Report=SndMissile
Anim=FLASHO
[TorchJet]
Damage=36
ROF=28
Range=3.25
Speed=30
Projectile=FireGout
Warhead=Torch
Report=SndTorch
Anim=FLASHO
[RivetCannon]
Damage=98
ROF=34
Range=6.25
Speed=88
Projectile=Shell
Warhead=Pierce
Report=SndRivet
Anim=BIGJET
[RivetShell]
Damage=52
ROF=54
Range=5.5
Speed=94
Projectile=Shell
Warhead=Pierce
Report=SndShell
Anim=BIGJET
[AnvilTwin]
Damage=74
ROF=88
Range=6
Speed=90
Projectile=Shell
Warhead=Pierce
Report=SndHeavy
Anim=BIGJET
Burst=2
[AnvilRack]
Damage=40
ROF=80
Range=8
Speed=70
Projectile=AirRocket
Warhead=RackBurst
Report=SndMissile
Burst=2
Anim=FLASHO
[RattleGun]
Damage=14
ROF=11
Range=5
Speed=100
Projectile=Tracer
Warhead=Slug
Report=SndRattle
Anim=GUNJET
[RattleFlak]
Damage=30
ROF=19
Range=9
Speed=94
Projectile=FlakShell
Warhead=Burst
Report=SndFlak
Anim=GUNJET
[ThumperMortar]
Damage=125
ROF=136
Range=12.5
MinimumRange=4
Speed=30
Projectile=Mortar
Warhead=Blast
Report=SndMortar
Anim=FLASHB
[GyroGun]
Damage=25
ROF=13
Range=5
Speed=100
Projectile=GunRun
Warhead=Slug
Report=SndRattle
Anim=GUNJET
[TugShell]
Damage=62
ROF=56
Range=7
Speed=92
Projectile=Shell
Warhead=Pierce
Report=SndShell
Anim=BIGJET
[DreadShell]
Damage=130
ROF=150
Range=15.5
MinimumRange=4
Speed=34
Projectile=Mortar
Warhead=BigBlast
Report=SndHeavy
Anim=BIGJET
Burst=2
[DropBomb]
Damage=155
ROF=14
Range=4.75
Speed=45
Projectile=Bomb
Warhead=BigBlast
Report=SndBomb
Anim=RELEASE
[TowerShell]
Damage=78
ROF=52
Range=7.25
Speed=70
Projectile=GuardShell
Warhead=Pierce
Report=SndShell
Anim=BIGJET
[TowerFlak]
Damage=44
ROF=24
Range=10
Speed=96
Projectile=WatchFlak
Warhead=Burst
Report=SndFlak
Anim=GUNJET
[SlagMortar]
Damage=165
ROF=104
Range=9
MinimumRange=1.5
Speed=32
Projectile=SlagGob
Warhead=Torch
Report=SndMortar
Anim=FLASHB
[ThornRifle]
Damage=14
ROF=16
Range=4.5
Speed=80
Projectile=Thorn
Warhead=Barb
Report=SndThorn
Anim=SAPJET
[ThornNest]
Damage=17
ROF=14
Range=5.75
Speed=100
Projectile=Unseen
Warhead=Barb
Report=SndThorn
OccupantAnim=FLASHG
[SeekerSpore]
Damage=39
ROF=64
Range=7.25
Speed=61
Projectile=Spore
Warhead=Acid
Report=SndSpore
Anim=FLASHG
[HoundBite]
Damage=78
ROF=24
Range=1.5
Speed=100
Projectile=Unseen
Warhead=Bite
Report=SndBite
Anim=CHOMP
[ChoirHymn]
Damage=2
ROF=95
Range=7
Speed=100
Projectile=Unseen
Warhead=Hymn
Report=SndChant
Anim=CHIME
[CantorShriek]
Damage=85
ROF=70
Range=2.5
Speed=100
Projectile=Unseen
Warhead=Shriek
Report=SndShriek
AreaFire=yes
Anim=CHIME
[BeetleSpit]
Damage=47
ROF=48
Range=5.5
Speed=60
Projectile=Spit
Warhead=Acid
Report=SndSpit
Anim=SAPJET
[BehemothBile]
Damage=108
ROF=74
Range=5.75
Speed=50
Projectile=BigSpit
Warhead=Bile
Report=SndSpitBig
Anim=VENT
[BehemothGore]
Damage=52
ROF=52
Range=8
Speed=76
Projectile=Quill
Warhead=QuillBurst
Report=SndThorn
Burst=2
Anim=SAPJET
[ThornBurst]
Damage=15
ROF=13
Range=5
Speed=90
Projectile=ThornDart
Warhead=Barb
Report=SndThorn
Anim=SAPJET
[ThornQuills]
Damage=31
ROF=20
Range=9.25
Speed=82
Projectile=Quill
Warhead=QuillBurst
Report=SndThorn
Anim=FLASHG
[SnailLob]
Damage=118
ROF=132
Range=12
MinimumRange=3.5
Speed=26
Projectile=BileLob
Warhead=Bile
Report=SndSpitBig
Anim=VENT
[WaspSting]
Damage=34
ROF=24
Range=5
Speed=75
Projectile=Sting
Warhead=Barb
Report=SndThorn
Burst=2
Anim=SAPJET
[EelJolt]
Damage=58
ROF=46
Range=6.75
Speed=100
Projectile=Unseen
Warhead=Shock
Report=SndJolt
IsElectricBolt=yes
Anim=COIL
[KrakenGush]
Damage=225
ROF=134
Range=14
MinimumRange=3
Speed=30
Projectile=BileLob
Warhead=Bile
Report=SndSpitBig
Anim=VENT
[MothDust]
Damage=115
ROF=22
Range=5
Speed=63
Projectile=StrikeSpore
Warhead=Bile
Report=SndSpore
Burst=2
Anim=FLASHG
[TowerSpit]
Damage=68
ROF=44
Range=7.5
Speed=58
Projectile=Spit
Warhead=Acid
Report=SndSpit
Anim=SAPJET
[TowerQuills]
Damage=46
ROF=26
Range=10.25
Speed=86
Projectile=WatchQuill
Warhead=QuillBurst
Report=SndThorn
Anim=FLASHG
[Screamer]
Damage=175
ROF=98
Range=9.25
Speed=100
Projectile=Unseen
Warhead=Shock
Report=SndJolt
IsElectricBolt=yes
Anim=COIL
[FurnaceLift]
Damage=100
ROF=10
Range=20
Speed=255
Projectile=FurnaceUp
Warhead=FurnaceMaker
Report=SndHeavy
[NukePayload]
Damage=420
ROF=10
Range=20
Speed=40
Projectile=FurnaceDown
Warhead=NUKE
RadLevel=300
[BoilerBurst]
Damage=70
ROF=1
Range=1
Speed=100
Projectile=Unseen
Warhead=Torch
";

/// The distinct sounds used when weapons fire, in sound-name order.
// spec: S-0701 claim 21 (weapon reports)
pub fn weapon_reports() -> std::collections::BTreeSet<&'static str> {
    WEAPONS
        .lines()
        .filter_map(|line| line.strip_prefix("Report="))
        .flat_map(|names| names.split(',').map(str::trim))
        .collect()
}

/// Projectiles. Use distinct ground, interceptor and fixed-wing profiles
/// even where they share art. Strike aircraft release airborne targets,
/// and an AG=no first slot blocks *all* manual building attacks. The
/// three flak emplacements exclude land and sea on their own types.
/// Allow room for the first pitch correction on a ramp. The Skiff and
/// slow tower shells need a shorter first step than the long guns.
/// The Acolyte needs a little lift to clear a ramp. The higher Thornback
/// can fire flat out to the full extent of its range (VeryHigh).
/// Ranged lobs burst as they pass the lead point. Only the high Slag
/// Thrower needs reduced gravity to clear a drop at close range.
// spec: S-0501 claim 32, S-0214 table B row B7, S-0306 claims 1, 3,
// 12-15, 23 and T1 (arrival and passing the target)
const PROJECTILES: &str = "
[Unseen]
Inviso=yes
Image=none
Shadow=no
[PulseShot]
Image=PRPULSE
ROT=42
Acceleration=116
Shadow=no
VeryHigh=yes
[Tracer]
Image=PRTRAC
ROT=42
Acceleration=104
VeryHigh=yes
Shadow=no
[GunRun]
Image=PRTRAC
ROT=46
Acceleration=90
AA=yes
Shadow=no
VeryHigh=yes
[Bolt]
Image=PRBOLT
Acceleration=60
ROT=56
Shadow=no
SubjectToCliffs=yes
[DeckBolt]
Image=PRBOLT
Acceleration=84
ROT=56
Shadow=no
SubjectToCliffs=yes
[KiteBolt]
Image=PRBOLT
ROT=42
Acceleration=74
AA=yes
Shadow=no
VeryHigh=yes
[AirBolt]
Image=PRBOLT
ROT=42
Acceleration=72
AA=yes
AG=no
Shadow=no
[ArcDart]
Image=PRDART
ROT=22
AA=yes
Acceleration=22
[StrikeDart]
Image=PRDART
ROT=36
Acceleration=36
Arm=5
[AirDart]
Image=PRDART
ROT=30
AA=yes
AG=no
Acceleration=39
[WatchDart]
Image=PRDART
ROT=30
AA=yes
Acceleration=39
[GuardShell]
Image=PRSHELL
Acceleration=60
ROT=56
SubjectToCliffs=yes
SubjectToWalls=yes
Shadow=no
[Shell]
Image=PRSHELL
Acceleration=84
ROT=56
SubjectToCliffs=yes
SubjectToWalls=yes
Shadow=no
[FlakShell]
Image=PRFLAK
ROT=42
Acceleration=85
AA=yes
AG=no
Shadow=no
[WatchFlak]
Image=PRFLAK
ROT=42
Acceleration=85
AA=yes
Shadow=no
[Rocket]
Image=PRROCK
ROT=20
AA=yes
Acceleration=16
[AirRocket]
Image=PRROCK
ROT=27
AA=yes
AG=no
Acceleration=36
[Mortar]
Image=PRBALL
Ranged=yes
Arcing=yes
Shadow=yes
[SlagGob]
Image=PRSLAG
Ranged=yes
Floater=yes
Arcing=yes
[FireGout]
Image=PRFIRE
ROT=16
Acceleration=11
Shadow=no
[Bomb]
Image=PRBOMB
ROT=16
Acceleration=12
[Thorn]
Image=PRTHRN
ROT=56
Acceleration=58
Shadow=no
[ThornDart]
Image=PRTHRN
ROT=56
Acceleration=58
VeryHigh=yes
Shadow=no
[Quill]
Image=PRQUIL
ROT=38
Acceleration=52
AA=yes
AG=no
Shadow=no
[WatchQuill]
Image=PRQUIL
ROT=38
Acceleration=52
AA=yes
Shadow=no
[Sting]
Image=PRQUIL
ROT=32
Acceleration=45
AA=yes
Shadow=no
VeryHigh=yes
[Spit]
Image=PRSPIT
ROT=25
Acceleration=33
Shadow=yes
[BigSpit]
Image=PRGLOB
ROT=20
Acceleration=20
Shadow=yes
[Spore]
Image=PRSPOR
ROT=23
AA=yes
Acceleration=20
[StrikeSpore]
Image=PRSPOR
ROT=19
Acceleration=15
[BileLob]
Image=PRGLOB
Ranged=yes
Arcing=yes
[FurnaceUp]
Image=PRFURN
Vertical=yes
DetonationAltitude=20000
Shadow=no
[FurnaceDown]
Image=PRFURD
Vertical=yes
DetonationAltitude=20000
Shadow=no
";

/// AnimList grades are 25 damage apart. Conventional hits splash on
/// open water, keeping their own effect when they strike a ship.
// spec: S-0303 claim 21 and F5
/// The eleven values are for the armour classes none, flak,
/// plate, light, medium, heavy, wood, steel, concrete and two special ones.
const WARHEADS: &str = "
[Pulse]
Verses=100%,85%,75%,60%,38%,28%,50%,36%,24%,60%,50%
InfDeath=1
AnimList=PIFFC
Conventional=yes
[Slug]
Verses=100%,90%,68%,58%,34%,24%,55%,34%,22%,60%,50%
InfDeath=1
AnimList=PIFF,PIFF2
Conventional=yes
[Barb]
Verses=105%,88%,72%,58%,36%,24%,46%,32%,22%,60%,50%
InfDeath=2
AnimList=PIFFG,QUILLHIT
Conventional=yes
[Lance]
Verses=38%,42%,50%,100%,94%,84%,62%,68%,50%,80%,70%
InfDeath=2
CellSpread=.3
PercentAtMax=.5
Wall=yes
AnimList=ZAPS,ZAPS,ZAPM,ZAPM,ZAPL
Conventional=yes
[Beam]
Verses=72%,70%,66%,88%,92%,94%,66%,72%,56%,80%,70%
InfDeath=5
CellSpread=.3
PercentAtMax=.5
Wall=yes
AnimList=ZAPS,ZAPS,ZAPM,ZAPM,ZAPM,SUNHIT,ZAPL
[SplitBeam]
Verses=95%,90%,84%,80%,70%,62%,95%,90%,82%,80%,70%
InfDeath=5
CellSpread=1.2
PercentAtMax=.35
Wall=yes
Wood=yes
AnimList=ZAPM,ZAPL
Bright=yes
[Burst]
Verses=95%,95%,80%,85%,62%,42%,30%,26%,20%,70%,60%
InfDeath=2
CellSpread=1
PercentAtMax=.4
AnimList=BOOMAIR
[IonBurst]
Verses=95%,95%,80%,85%,62%,42%,30%,26%,20%,70%,60%
InfDeath=2
CellSpread=1
PercentAtMax=.4
AnimList=IONAIR
[QuillBurst]
Verses=95%,95%,80%,85%,62%,42%,30%,26%,20%,70%,60%
InfDeath=2
CellSpread=1
PercentAtMax=.4
AnimList=SAPAIR
[Pierce]
Verses=30%,36%,44%,100%,96%,92%,64%,66%,48%,80%,70%
InfDeath=3
CellSpread=.3
PercentAtMax=.5
Wall=yes
Wood=yes
Rocker=yes
AnimList=PIERCES,PIERCES,PIERCEM,PIERCEL
Conventional=yes
[RackBurst]
Verses=105%,95%,84%,82%,66%,54%,96%,88%,74%,80%,70%
InfDeath=3
CellSpread=1.3
PercentAtMax=.3
Wall=yes
Wood=yes
Rocker=yes
AnimList=BOOMAIR
Bright=yes
[Blast]
Verses=105%,95%,84%,82%,66%,54%,96%,88%,74%,80%,70%
InfDeath=3
CellSpread=1.3
PercentAtMax=.3
Wall=yes
Wood=yes
Rocker=yes
AnimList=BOOMS,BOOMS,BOOMM,BOOMM,BOOMM,BOOML
Bright=yes
Conventional=yes
[BigBlast]
Verses=100%,95%,88%,85%,76%,68%,100%,94%,86%,80%,70%
InfDeath=3
CellSpread=1.7
PercentAtMax=.3
Wall=yes
Wood=yes
Rocker=yes
AnimList=BOOML
Bright=yes
Conventional=yes
[Torch]
Verses=140%,120%,96%,72%,44%,34%,125%,66%,40%,70%,60%
InfDeath=4
CellSpread=.8
PercentAtMax=.4
Wood=yes
AnimList=BLAZE,BLAZE,BURNPOP,BURNPOP,SLAGHIT
Bright=yes
Conventional=yes
[Acid]
Verses=62%,64%,62%,96%,92%,82%,72%,74%,58%,80%,70%
InfDeath=8
CellSpread=.4
PercentAtMax=.5
Wall=yes
AnimList=SPLATS
Conventional=yes
[Bile]
Verses=110%,96%,86%,84%,74%,64%,98%,86%,74%,80%,70%
InfDeath=8
CellSpread=1.4
PercentAtMax=.35
Wall=yes
Wood=yes
AnimList=SPLATL,SPLATL,SPLATL,SPLATL,SPLATL,GUSH
Conventional=yes
[Shock]
Verses=110%,100%,96%,90%,88%,80%,64%,60%,52%,80%,70%
InfDeath=5
CellSpread=.3
PercentAtMax=.5
AnimList=ZAPG,ZAPG,ZAPG,COILHIT
Conventional=yes
[Bite]
Verses=130%,110%,80%,0%,0%,0%,0%,0%,0%,0%,0%
InfDeath=1
AnimList=FANGS
[Hymn]
Verses=100%,100%,100%,100%,100%,100%,0%,0%,0%,0%,0%
MindControl=yes
InfDeath=0
AnimList=PSYRING
[Shriek]
Verses=140%,120%,90%,55%,40%,30%,40%,30%,20%,50%,50%
InfDeath=6
CellSpread=2.5
PercentAtMax=.5
AffectsAllies=no
AnimList=HOWL
[Crush]
Verses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%
InfDeath=1
[Demolish]
Verses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%
InfDeath=3
CellSpread=1
PercentAtMax=.4
Wall=yes
Wood=yes
AnimList=BOOML
[Flames]
Verses=110%,90%,70%,50%,30%,20%,100%,50%,20%,50%,50%
InfDeath=4
CellSpread=.5
PercentAtMax=.5
Wood=yes
AnimList=BLAZE
[Storm]
Verses=100%,100%,95%,90%,85%,80%,90%,85%,75%,80%,70%
InfDeath=5
CellSpread=1.5
PercentAtMax=.4
Wall=yes
Wood=yes
AnimList=ZAPL
Bright=yes
[NUKE]
Verses=100%,100%,100%,95%,90%,85%,100%,95%,90%,80%,70%
InfDeath=7
CellSpread=8
PercentAtMax=.25
Wall=yes
Wood=yes
Rocker=yes
AnimList=NUKECLD
Bright=yes
[FurnaceMaker]
NukeMaker=yes
Verses=100%,100%,100%,100%,100%,100%,100%,100%,100%,100%,100%
[Glow]
Verses=100%,80%,60%,30%,15%,10%,0%,0%,0%,0%,0%
InfDeath=7
[GAS]
Verses=100%,90%,60%,15%,10%,5%,0%,0%,0%,0%,0%
InfDeath=8
CellSpread=.6
PercentAtMax=1
[Chorus]
Verses=100%,100%,95%,90%,85%,80%,100%,95%,90%,80%,70%
InfDeath=6
CellSpread=4
PercentAtMax=.3
Wall=yes
AnimList=SPLATL
[Mutate]
Verses=100%,100%,100%,0%,0%,0%,0%,0%,0%,0%,0%
InfDeath=9
";

/// Superweapons. The payload is registered by a weapon reference.
// spec: S-0004 claim 13
const SUPERS: &str = "
[FurnaceRocket]
Type=MultiMissile
Action=Nuke
RechargeTime=11
WeaponType=FurnaceLift
SidebarImage=SWFURNI
ShowTimer=yes
DisableableFromShell=yes
Range=8
[HaloStorm]
Type=LightningStorm
Action=LightningStorm
RechargeTime=10
SidebarImage=SWSTORMI
ShowTimer=yes
DisableableFromShell=yes
Range=10
[GrandChorus]
Type=PsychicDominator
Action=PsychicDominator
RechargeTime=10.5
SidebarImage=SWCHORI
ShowTimer=yes
DisableableFromShell=yes
Range=6
[AegisDome]
Type=ForceShield
Action=ForceShield
RechargeTime=6
SidebarImage=SWAEGII
ShowTimer=no
Range=4
[SlagPlating]
Type=IronCurtain
WeaponType=NukePayload
Action=IronCurtain
RechargeTime=5.5
SidebarImage=SWSLAGI
ShowTimer=no
Range=2
[FarWhisper]
Type=PsychicReveal
Action=PsychicReveal
RechargeTime=3
SidebarImage=SWWHISI
ShowTimer=no
Range=6
";

/// The silo looks up its launcher by kind number. Radar offers and
/// cursors use the same positions. Reserve the unused kinds without
/// giving them types, actions, icons or a building that grants them.
// spec: S-0410 claim 12 table C1, S-0512 claim 24, S-0513 claim 8 and Edge cases
fn superweapon_types() -> Vec<String> {
    use glasnost_rules::sim_econ::{SUPERWEAPON_KIND_WORDS, superweapon_kind_number};
    let mut list: Vec<_> = (0..SUPERWEAPON_KIND_WORDS.len())
        .map(|i| format!("ReservedSW{i}"))
        .collect();
    for name in sections(SUPERS) {
        let kind = value(SUPERS, &name, "Type").unwrap();
        let slot = superweapon_kind_number(&kind).unwrap();
        list[slot] = name;
    }
    list
}

/// The game-wide settings.
// spec: S-0701 claims 19 and 24 (command and refusal sounds)
const GLOBAL: &str = "
[General]
Name=Glasnost free pack
BaseUnit=MEFOUND,KIWORKS,VCMOTHER
HarvesterUnit=MEGLEAN,KIHAUL,VCGRAZE
PadAircraft=MESWIFT,KIBOMB,VCMOTH
BuildSpeed=.72
BuildupTime=.055
RefundPercent=50%
RepairPercent=22%
RepairRate=.016
RepairStep=7
URepairRate=.016
IRepairRate=.012
IRepairStep=6
ReloadRate=.28
SelfHealInfantryFrames=80
SelfHealInfantryAmount=6
SelfHealUnitFrames=90
SelfHealUnitAmount=5
SeparateAircraft=yes
CurleyShuffle=yes
FlightLevel=1350
HoverHeight=110
HoverBob=26
MissileSafetyAltitude=700
VeteranRatio=3
VeteranCombat=1.2
VeteranArmor=1.35
VeteranSpeed=1.15
VeteranROF=.78
VeteranSight=1.3
VeteranCap=2
MultipleFactory=.8
LowPowerPenaltyModifier=1.1
MinLowPowerProductionSpeed=.4
MaxLowPowerProductionSpeed=.85
WallBuildSpeedCoefficient=1.4
HarvesterLoadRate=3
HarvesterDumpRate=.017
TiberiumShortScan=7
TiberiumLongScan=52
PurifierBonus=.24
CrewEscape=.45
AlliedSurvivorDivisor=520
SovietSurvivorDivisor=260
ThirdSurvivorDivisor=620
AlliedCrew=MEWARD
SovietCrew=KISTOKE
ThirdCrew=VCACOLY
Technician=CVWORK
Engineer=MEWRIGHT
Pilot=CVMAN
PrerequisitePower=MEPOWR,KIPOWR,VCPOWR
PrerequisiteFactory=MEFACT,KIFACT,VCFACT
PrerequisiteBarracks=MEBARR,KIBARR,VCBARR
PrerequisiteRadar=MERADR,KIRADR,VCRADR
PrerequisiteTech=MELABO,KILABO,VCLABO
PrerequisiteProc=MEREFN,KIREFN,VCREFN
RepairBay=MEDEPO,KIDEPO,VCDEPO
Shipyard=MEDOCK,KIDOCK,VCDOCK
GDIPowerPlant=MEPOWR
NodRegularPower=KIPOWR
ThirdPowerPlant=VCPOWR
DamageFireTypes=FIRE1,FIRE2,FIRE3
DeadBodies=
MetallicDebris=DEBRIS1,DEBRIS2,DEBRIS3
InfantryExplode=POPMAN
FlamingInfantry=BURNMAN
InfantryHeadPop=PSYMAN
InfantryNuked=ASHMAN
InfantryVirus=MELTMAN
WindDirection=2
GuardModeStray=5
BridgeExplosions=BOOMM,BOOMS
InfantryMutate=PSYMAN
InfantryBrute=POPMAN
MoveFlash=ORDER
OreTwinkle=SPARKLE
Parachute=PARACH
Wake=WAKE
WarpOut=ZAPL
WarpIn=ZAPL
WarpAway=ZAPL
ChronoPlacement=ZAPL
ChronoBlast=ZAPL
ChronoBlastDest=ZAPL
IronCurtainInvokeAnim=SLAGUP
ForceShieldInvokeAnim=DOMEUP
ForceShieldRadius=4
ForceShieldDuration=420
ForceShieldBlackoutDuration=900
NukeTakeOff=LIFTOFF
WeatherConClouds=CLOUD1,CLOUD2
WeatherConBolts=BOLT1,BOLT2
WeatherConBoltExplosion=BOLTHIT
DominatorFirstAnim=CHORUS1
DominatorSecondAnim=CHORUS2
DominatorWarhead=Chorus
DominatorDamage=130
DominatorCaptureRange=2
DominatorFireAtPercentage=65
LightningWarhead=Storm
LightningDamage=230
LightningStormDuration=340
LightningDeferment=260
LightningHitDelay=26
LightningScatterDelay=13
LightningCellSpread=8
LightningSeparation=3
LightningPrintText=yes
MissileROTVar=.2
SpyPowerBlackout=900
CloakDelay=.03
AttackingAircraftSightRange=4
GuardAreaTargetingDelay=22
NormalTargetingDelay=18
MyEffectivenessCoefficientDefault=100
TargetEffectivenessCoefficientDefault=-100
TargetSpecialThreatCoefficientDefault=100
TargetStrengthCoefficientDefault=0
TargetDistanceCoefficientDefault=-8
EnemyHouseThreatBonus=300
ShipSinkingWeight=3
GapRadiusInCells=8
SpyMoneyStealPercent=.4
ConditionRedSparkingProbability=.03
ConditionYellowSparkingProbability=.01
RefinerySmokeFrames=30

[MultiplayerDialogSettings]
MinMoney=3000
Money=9000
MaxMoney=24000
MoneyIncrement=500
MinUnitCount=0
UnitCount=4
MaxUnitCount=10
TechLevel=10
GameSpeed=1
Crates=yes
Bases=yes
ShortGame=yes
MCVRedeploys=yes
SuperWeaponsAllowed=yes
BuildOffAlly=yes
AlliesAllowed=yes
AllyChangeAllowed=yes
BridgeDestruction=yes
FogOfWar=no

[AudioVisual]
ConditionRed=25%
ConditionYellow=50%
Gravity=5
ScrollMultiplier=.07
AllyReveal=yes
ShroudGrow=no
SavourDelay=.05
PoseDir=2
DeployDir=4
SmallFire=FIRE1
LargeFire=FIRE2
OnFire=FIRE1,FIRE2,FIRE3
TreeFire=FIRE1,FIRE2
Smoke=SMOKE1
OreTwinkleChance=40
IronCurtainColor=1
ForceShieldColor=2
BerserkColor=3
LaserTargetColor=1
ExtraUnitLight=.32
ExtraInfantryLight=.34
ExtraAircraftLight=.32
BuildingSlam=SndPlace
SellSound=SndSell
GenericClick=SndClick
GenericBeep=SndClick
GUIBuildSound=SndClick
GUITabSound=SndTab
GUIOpenSound=SndTab
GUICloseSound=SndTab
GUIMainButtonSound=SndClick
GUICheckboxSound=SndClick
GUIComboOpenSound=SndTab
GUIComboCloseSound=SndTab
GuardSound=SndGuard
StopSound=SndStop
ScatterSound=SndScatter
ScoldSound=SndScold
CreditTicks=SndMoneyUp,SndMoneyDown
RadarOn=SndRadarOn
RadarOff=SndRadarOff
UpgradeVeteranSound=SndPromote
UpgradeEliteSound=SndPromote
BaseUnderAttackSound=SndAlarm
BuildingDamageSound=BoomS
BuildingDieSound=Collapse
BuildingGarrisonedSound=SndPlace
BuildingRepairedSound=SndRepair
CreateUnitSound=SndDoor
CreateInfantrySound=SndDoor
CreateAircraftSound=SndDoor
DeploySound=SndDeploy
CrushSound=SndCrush
StormSound=SndStorm
LightningSounds=SndThunder
DigSound=SndSiren
CloakSound=SndHymn
CrateMoneySound=SndMoneyUp
CrateRevealSound=SndRadarOn
CrateFireSound=SndPromote
CrateArmourSound=SndPromote
CrateSpeedSound=SndPromote
CrateUnitSound=SndDoor
CratePromoteSound=SndPromote
PsychicDominatorActivateSound=SndChorus
PsychicRevealActivateSound=SndHymn
PlaceBeaconSound=SndTab
ChuteSound=SndDrop
EnterWaterSound=SndSplash
LeaveWaterSound=SndSplash

[CombatDamage]
AmmoCrateDamage=130
BallisticScatter=.8
BridgeStrength=900
C4Delay=.028
C4Warhead=Demolish
CrushWarhead=Crush
FlameDamage=Flames
FlameDamage2=Flames
V3Warhead=BigBlast
V3EliteWarhead=BigBlast
DMislWarhead=BigBlast
DMislEliteWarhead=BigBlast
CMislWarhead=BigBlast
CMislEliteWarhead=BigBlast
IonCannonWarhead=Storm
IvanWarhead=Demolish
DeathWeapon=BoilerBurst
IronCurtainDuration=640
MaxDamage=9000
OccupyWeaponRange=6
OccupyDamageMultiplier=1.15
OccupyROFMultiplier=1.2
PlayerAutoCrush=no
PlayerReturnFire=yes
PlayerScatter=no
PsychicRevealRadius=8
SplashList=SPLASH1,SPLASH2
TiberiumExplosionDamage=60
TreeStrength=220
ControlledAnimationType=PSYLINK
PermaControlledAnimationType=PSYLINK
Scorches=SCORCH1
Scorches1=SCORCH1
Scorches2=SCORCH2
Scorches3=SCORCH3
Scorches4=SCORCH4
DefaultSparkSystem=SparkSys
DefaultSmallGreySmokeSystem=SmokeSys
DefaultLargeGreySmokeSystem=SmokeSys

[Radiation]
RadDurationMultiple=1
RadApplicationDelay=18
RadLevelMax=420
RadLevelDelay=90
RadLightDelay=90
RadLevelFactor=.18
RadLightFactor=.11
RadTintFactor=1
RadColor=255,150,40
RadSiteWarhead=Glow

[SpecialWeapons]
NukeProjectile=FurnaceUp
NukeDown=FurnaceDown
NukeWarhead=NUKE
MutateWarhead=Mutate
MutateExplosionWarhead=Mutate

[ElevationModel]
ElevationIncrement=4
ElevationIncrementBonus=1
ElevationBonusCap=2

[WallModel]
AlliedWallTransparency=yes
WallPenetratorThreshold=0%

[CrateRules]
CrateMaximum=40
CrateMinimum=2
CrateRadius=3
CrateRegen=3
UnitCrateType=none
WoodCrateImg=CRATEW
CrateImg=CRATE
WaterCrateImg=CRATES
HealCrateSound=SndPromote

[Powerups]
Armor=10,PWARMOR,yes,1.4
Firepower=10,PWPOWER,yes,1.5
HealBase=8,PWHEAL,yes
Money=30,PWMONEY,yes,1700
Reveal=8,PWEYE,yes
Speed=10,PWSPEED,yes,1.2
Veteran=14,PWRANK,yes,1
Unit=16,none,no
Invulnerability=0,none,no
IonStorm=0,none,no
Gas=0,none,no
Tiberium=0,none,no
Pod=0,none,no
Cloak=0,none,no
Darkness=0,none,no
Explosion=0,none,no
ICBM=0,none,no
Napalm=0,none,no
Squad=0,none,no

[IQ]
MaxIQLevels=5
SuperWeapons=4
Production=5
GuardArea=4
RepairSell=1
AutoCrush=2
Scatter=3
ContentScan=4
Aircraft=4
Harvester=2
SellBack=2

[Easy]
Firepower=.9
Armor=1
ROF=1.15
BuildSpeed=1
[Normal]
Firepower=1
Armor=1
ROF=1
BuildSpeed=1
[Difficult]
Firepower=1.1
Armor=1
ROF=.92
BuildSpeed=1

[AI]
BuildConst=MEYARD,KIYARD,VCYARD
BuildPower=MEPOWR,KIPOWR,VCPOWR
BuildRefinery=MEREFN,KIREFN,VCREFN
BuildBarracks=MEBARR,KIBARR,VCBARR
BuildWeapons=MEFACT,KIFACT,VCFACT
BuildRadar=MERADR,KIRADR,VCRADR
BuildTech=MELABO,KILABO,VCLABO
BuildNavalYard=MEDOCK,KIDOCK,VCDOCK
BuildHelipad=MEPADS,KIPADS,VCPADS
BuildDefense=MEGUNN,KIGUNN,VCGUNN,MEHEVY,KIHEVY,VCHEVY
BuildPDefense=MEGUNN,KIGUNN,VCGUNN
BuildAA=MEFLAK,KIFLAK,VCFLAK
ConcreteWalls=MEWALL,KIWALL,VCWALL
AlliedBaseDefenses=MEGUNN,MEFLAK,MEHEVY
SovietBaseDefenses=KIGUNN,KIFLAK,KIHEVY
ThirdBaseDefenses=VCGUNN,VCFLAK,VCHEVY
NeutralTechBuildings=CVPUMP,CVINFI,CVWORX
CreditReserve=400
PathDelay=.012
BlockagePathDelay=50

[Clear]
Foot=100%
Track=100%
Wheel=100%
Hover=100%
Float=0%
Amphibious=100%
FloatBeach=0%
Buildable=yes
[Rough]
Foot=92%
Track=78%
Wheel=62%
Hover=96%
Float=0%
Amphibious=78%
FloatBeach=0%
Buildable=yes
[Road]
Foot=100%
Track=112%
Wheel=125%
Hover=105%
Float=0%
Amphibious=110%
FloatBeach=0%
Buildable=yes
[Water]
Foot=0%
Track=0%
Wheel=0%
Hover=100%
Float=100%
Amphibious=90%
FloatBeach=100%
Buildable=no
[Beach]
Foot=88%
Track=76%
Wheel=60%
Hover=100%
Float=0%
Amphibious=80%
FloatBeach=60%
Buildable=no
[Rock]
Foot=0%
Track=0%
Wheel=0%
Hover=0%
Float=0%
Amphibious=0%
FloatBeach=0%
Buildable=no
[Wall]
Foot=0%
Track=0%
Wheel=0%
Hover=0%
Float=0%
Amphibious=0%
FloatBeach=0%
Buildable=no
[Tiberium]
Foot=90%
Track=74%
Wheel=60%
Hover=92%
Float=0%
Amphibious=72%
FloatBeach=0%
Buildable=no
[Ice]
Foot=80%
Track=80%
Wheel=60%
Hover=100%
Float=0%
Amphibious=80%
FloatBeach=0%
Buildable=no
[Railroad]
Foot=95%
Track=90%
Wheel=70%
Hover=100%
Float=0%
Amphibious=90%
FloatBeach=0%
Buildable=no
[Tunnel]
Foot=100%
Track=100%
Wheel=100%
Hover=100%
Float=0%
Amphibious=100%
FloatBeach=0%
Buildable=no
[Weeds]
Foot=80%
Track=70%
Wheel=60%
Hover=90%
Float=0%
Amphibious=70%
FloatBeach=0%
Buildable=no

[ORE]
Name=Ore
UIName=Name:ORE
Image=1
Value=28
Growth=2100
GrowthPercentage=.055
Spread=2100
SpreadPercentage=.05
[GEMS]
Name=Crystal
UIName=Name:GEMS
Image=2
Value=52
Growth=9500
GrowthPercentage=.02
Spread=9500
SpreadPercentage=.02
";

/// The behaviour sections: name, whether it ignores threats, may be
/// recruited, strikes back and scatters, and its two delays in minutes.
const BEHAVIOURS: &[(&str, [bool; 4], f32, f32)] = &[
    ("Sleep", [true, false, false, false], 0.08, 0.08),
    ("Harmless", [true, false, false, false], 0.08, 0.08),
    ("Ambush", [false, false, true, true], 0.03, 0.03),
    ("Attack", [false, false, true, true], 0.016, 0.016),
    ("Capture", [false, false, false, false], 0.016, 0.016),
    ("Eaten", [false, false, false, false], 0.016, 0.016),
    ("Guard", [false, true, true, true], 0.016, 0.011),
    ("Area Guard", [false, true, true, true], 0.016, 0.011),
    ("Harvest", [false, false, false, false], 0.016, 0.016),
    ("Hunt", [false, true, true, true], 0.016, 0.016),
    ("Move", [false, false, false, false], 0.016, 0.016),
    ("Retreat", [false, false, false, false], 0.016, 0.016),
    ("Return", [false, false, false, false], 0.016, 0.016),
    ("Stop", [false, true, true, true], 0.016, 0.016),
    ("Unload", [false, false, false, false], 0.016, 0.016),
    ("Enter", [false, false, false, false], 0.016, 0.016),
    ("Construction", [true, false, false, false], 0.003, 0.003),
    ("Selling", [true, false, false, false], 0.003, 0.003),
    ("Repair", [true, false, false, false], 0.016, 0.016),
    ("Missile", [true, false, false, false], 0.016, 0.016),
    ("Open", [true, false, false, false], 0.016, 0.016),
    ("Rescue", [false, false, true, true], 0.016, 0.016),
    ("Patrol", [false, false, true, true], 0.016, 0.016),
    ("Sticky", [false, false, true, false], 0.016, 0.016),
    ("QMove", [false, false, false, false], 0.016, 0.016),
    ("Sabotage", [false, false, false, false], 0.016, 0.016),
];

/// The colour definitions, in the order the lobby's slots pick from: hue,
/// saturation and brightness.
// spec: S-0103 (the lobby colours stand at fixed positions of the list)
pub const COLOURS: [(&str, [u8; 3]); 16] = [
    ("LightGrey", [0, 0, 200]),
    ("Amber", [37, 235, 248]),
    ("Charcoal", [0, 0, 90]),
    ("Slate", [150, 60, 150]),
    ("Brick", [6, 170, 170]),
    ("Scarlet", [0, 255, 232]),
    ("Tangerine", [16, 246, 245]),
    ("Rose", [237, 199, 205]),
    ("Violet", [202, 205, 226]),
    ("Olive", [50, 160, 140]),
    ("Cobalt", [155, 248, 231]),
    ("Teal", [122, 170, 165]),
    ("Sky", [132, 218, 227]),
    ("Sand", [30, 135, 200]),
    ("Leaf", [82, 237, 193]),
    ("White", [0, 0, 240]),
];

/// The animation types with their art settings. A rate is in frames a game
/// minute of 900 ticks.
// spec: S-0109 claim 2 (rate)
pub const ANIMATIONS: &[(&str, &str)] = &[
    (
        "BOOMS",
        "Rate=900\nTranslucent=yes\nReport=BoomS\nScorch=yes",
    ),
    // spec: S-0615 (the second animation of the list is the electric death)
    ("SHOCKED", "Report=SndZap"),
    (
        "BOOMM",
        "Rate=600\nTranslucent=yes\nReport=BoomM\nCrater=yes",
    ),
    (
        "BOOML",
        "Rate=600\nTranslucent=yes\nReport=BoomL\nCrater=yes",
    ),
    ("BURSTME", "Translucent=yes\nReport=BoomM\nScorch=yes"),
    ("BURSTVC", "Translucent=yes\nReport=BoomM\nScorch=yes"),
    (
        "BOOMAIR",
        "Layer=top\nRate=900\nTranslucent=yes\nReport=AirCrack",
    ),
    (
        "IONAIR",
        "Layer=top\nRate=900\nTranslucent=yes\nReport=HitZap",
    ),
    (
        "SAPAIR",
        "Layer=top\nRate=900\nTranslucent=yes\nReport=HitQuill",
    ),
    ("PIERCES", "Rate=900\nTranslucent=yes\nReport=HitSteel"),
    ("PIERCEM", "Rate=900\nTranslucent=yes\nReport=HitSteel"),
    (
        "PIERCEL",
        "Rate=900\nTranslucent=yes\nReport=BoomS\nScorch=yes",
    ),
    (
        "BURNPOP",
        "Rate=900\nTranslucent=yes\nReport=BoomS\nScorch=yes",
    ),
    (
        "SLAGHIT",
        "Rate=600\nTranslucent=yes\nReport=HitSlag\nScorch=yes",
    ),
    ("COILHIT", "Rate=900\nTranslucent=yes\nReport=HitZap"),
    ("SUNHIT", "Rate=900\nTranslucent=yes\nReport=HitZap"),
    ("QUILLHIT", "Rate=900\nTranslucent=yes\nReport=HitQuill"),
    ("FANGS", "Rate=900\nTranslucent=yes\nReport=HitBite"),
    ("HOWL", "Rate=900\nTranslucent=yes\nReport=HitHowl"),
    ("GUSH", "Rate=600\nTranslucent=yes\nReport=HitBile"),
    ("BLAZE", "Rate=900\nReport=SndFlame\nScorch=yes"),
    ("PIFF", "Rate=900\nTranslucent=yes\nReport=HitPing"),
    ("PIFF2", "Rate=900\nTranslucent=yes\nReport=HitPing"),
    ("PIFFC", "Rate=900\nTranslucent=yes\nReport=HitPulse"),
    ("PIFFG", "Rate=900\nTranslucent=yes\nReport=HitQuill"),
    ("ZAPS", "Rate=900\nTranslucent=yes\nReport=HitZap"),
    (
        "ZAPM",
        "Rate=900\nTranslucent=yes\nReport=HitZap\nScorch=yes",
    ),
    (
        "ZAPL",
        "Rate=900\nTranslucent=yes\nReport=HitZap\nScorch=yes",
    ),
    ("ZAPG", "Rate=900\nTranslucent=yes\nReport=HitZap"),
    ("SPLATS", "Rate=900\nTranslucent=yes\nReport=HitAcid"),
    (
        "SPLATL",
        "Rate=600\nTranslucent=yes\nReport=HitBile\nScorch=yes",
    ),
    ("FLASHO", "Rate=900"),
    ("FLASHB", "Rate=900"),
    ("FLASHC", "Rate=900"),
    ("FLASHX", "Rate=900"),
    ("RELEASE", "Rate=900"),
    ("CHOMP", "Rate=900"),
    ("CHIME", "Rate=900"),
    ("COIL", "Rate=900"),
    ("VENT", "Rate=900"),
    ("DRIP", "Rate=900"),
    ("VAPOUR", "Rate=900\nTranslucent=yes"),
    ("SPORES", "Rate=900\nTranslucent=yes"),
    ("FUMES", "Rate=900\nTranslucent=yes"),
    ("EMBERS", "Rate=900\nTranslucent=yes"),
    ("FLASHG", "Rate=900"),
    ("FIRE1", "LoopStart=0\nLoopCount=-1"),
    ("FIRE2", "LoopStart=0\nLoopCount=-1"),
    ("FIRE3", "LoopStart=0\nLoopCount=-1"),
    ("SMOKE1", "Translucent=yes\nRate=300"),
    ("SGRYSMK1", "Translucent=yes\nRate=450"),
    ("TRAIL", "Translucent=yes\nRate=450"),
    ("PLUMEUP", "Translucent=yes\nRate=900"),
    ("PLUMEDN", "Translucent=yes\nRate=900"),
    ("SPLASH1", "Translucent=yes\nReport=SndSplash"),
    ("SPLASH2", "Translucent=yes\nReport=SndSplash"),
    // spec: S-0102 claim 3 (surface draws before the hull), S-0109 claim 20 (fade)
    ("WAKE", "Translucent=yes\nRate=225\nFlat=yes\nLayer=surface"),
    ("ORDER", "Rate=450\nFlat=yes"),
    ("SPARKLE", "Rate=300"),
    // spec: S-0522 claim 18 (draw the canopy cords behind the trooper)
    ("PARACH", "LoopCount=-1\nYSortAdjust=-1"),
    ("PSYLINK", "LoopCount=-1"),
    (
        "PSYRING",
        "Layer=top\nTranslucent=yes\nRate=900\nReport=HitChime",
    ),
    (
        "BURNMAN",
        "Rate=450\nReport=SndFlame\nIsFlamingGuy=yes\nRunningFrames=6",
    ),
    ("POPMAN", ""),
    ("PSYMAN", ""),
    ("ASHMAN", ""),
    (
        "MELTMAN",
        "Report=HitAcid\nSpawnsParticle=Smoke\nNumParticles=2",
    ),
    (
        "DEBRIS1",
        "Bouncer=yes\nElasticity=.4\nMaxXYVel=16\nMinZVel=14\nLoopCount=-1",
    ),
    (
        "DEBRIS2",
        "Bouncer=yes\nElasticity=.4\nMaxXYVel=14\nMinZVel=12\nLoopCount=-1",
    ),
    (
        "DEBRIS3",
        "Bouncer=yes\nElasticity=.4\nMaxXYVel=18\nMinZVel=11\nLoopCount=-1",
    ),
    ("SLAGUP", "Translucency=50\nReport=SndPlace"),
    ("DOMEUP", "Translucency=50\nReport=SndDome"),
    ("LIFTOFF", "Report=SndRocket"),
    // spec: S-0306 claim 25 (fixed name of the nuclear fireball)
    ("NUKEBALL", "Rate=900\nReport=AirCrack"),
    (
        "NUKECLD",
        "Rate=450\nReport=BoomNuke\nForceBigCraters=yes\nCrater=yes",
    ),
    ("PSIWARN", "LoopCount=-1\nRate=3"),
    ("CLOUD1", "Translucency=25\nRate=300"),
    ("CLOUD2", "Translucency=25\nRate=300"),
    ("BOLT1", "Rate=900"),
    ("BOLT2", "Rate=900"),
    // spec: S-0701 claim 25 (the strike and activation already
    // request their own sounds at the event point)
    ("BOLTHIT", "Scorch=yes"),
    ("CHORUS1", "Translucency=25\nRate=300"),
    ("CHORUS2", "Translucency=25\nRate=450\nReport=BoomL"),
    ("PWARMOR", "Rate=450"),
    ("PWPOWER", "Rate=450"),
    ("PWHEAL", "Rate=450"),
    ("PWMONEY", "Rate=450"),
    ("PWEYE", "Rate=450"),
    ("PWSPEED", "Rate=450"),
    ("PWRANK", "Rate=450"),
];

/// The buildings' animations of their moving parts. An animation that is not
/// in the list of animations never starts.
// spec: S-0108 claim 11 (what an unknown name starts is left open there; the engine starts nothing)
fn working_parts() -> impl Iterator<Item = String> {
    let ours = SIDES
        .into_iter()
        .flat_map(|s| ["A", "AD", "B", "BD", "C", "CD"].map(|k| (s.0, k)))
        .flat_map(|(side, k)| ROLES.map(|(_, end)| format!("{side}{end}{k}")));
    let pump = CIVILS
        .into_iter()
        .filter(|c| c.0 == Civil::Pump)
        .map(|c| format!("{}A", c.1));
    ours.chain(pump)
}

/// Names expanded to the eight compass directions in both INI files
/// and the sprite archive. A garrison uses its single OccupantAnim.
// spec: S-0301 claim 20, F7
const DIRECTED: [&str; 4] = ["IONJET", "GUNJET", "BIGJET", "SAPJET"];

fn directions(name: &str) -> [String; 8] {
    std::array::from_fn(|i| format!("{name}{i}"))
}

pub(crate) fn discharge(name: &str) -> Option<(&str, u8)> {
    let (kind, facing) = name.split_at_checked(name.len().checked_sub(1)?)?;
    let facing = facing.parse::<u8>().ok()?;
    (DIRECTED.contains(&kind) && facing < 8).then_some((kind, facing))
}

/// The complete animation list in registration order.
pub fn animations() -> impl Iterator<Item = (String, &'static str)> {
    ANIMATIONS
        .iter()
        .map(|&(name, keys)| (name.to_owned(), keys))
        .chain(
            DIRECTED
                .into_iter()
                .flat_map(directions)
                .map(|name| (name, "Rate=900")),
        )
}

/// The impact sounds carried by the warheads' animation lists and by
/// the two splashes used for misses on water.
// spec: S-0303 F5, S-0109 Import mapping (Report)
pub fn impact_reports() -> std::collections::BTreeSet<&'static str> {
    let hits: std::collections::BTreeSet<_> = WARHEADS
        .lines()
        .filter_map(|line| line.strip_prefix("AnimList="))
        .flat_map(|list| list.split(',').map(str::trim))
        .chain(["SPLASH1", "SPLASH2"])
        .collect();
    ANIMATIONS
        .iter()
        .filter(|(name, _)| hits.contains(name))
        .flat_map(|(_, text)| text.lines())
        .filter_map(|line| line.strip_prefix("Report="))
        .collect()
}

/// Projectile pictures, and whether they turn with their flight.
pub const SHOTS: [(&str, bool); 16] = [
    ("PRPULSE", true),
    ("PRTRAC", true),
    ("PRQUIL", true),
    ("PRBOLT", true),
    ("PRDART", true),
    ("PRSHELL", true),
    ("PRFLAK", false),
    ("PRROCK", true),
    ("PRBALL", false),
    ("PRSLAG", false),
    ("PRFIRE", false),
    ("PRBOMB", true),
    ("PRTHRN", true),
    ("PRSPIT", false),
    ("PRGLOB", false),
    ("PRSPOR", false),
];

fn list(out: &mut String, name: &str, items: &[String]) {
    let _ = writeln!(out, "\n[{name}]");
    for (i, v) in items.iter().enumerate() {
        let _ = writeln!(out, "{}={v}", i + 1);
    }
}

/// The building types of the three sides: name, side, role.
pub fn side_buildings() -> Vec<(String, usize, Role)> {
    (0..3)
        .flat_map(|s| ROLES.map(|(r, end)| (format!("{}{end}", SIDES[s].0), s, r)))
        .collect()
}

/// A side's vehicle for a role: base unit or harvester.
fn special(side: usize, role: Role) -> &'static str {
    match (role, side) {
        (Role::Yard, 0) => "MEFOUND",
        (Role::Yard, 1) => "KIWORKS",
        (Role::Yard, _) => "VCMOTHER",
        (_, 0) => "MEGLEAN",
        (_, 1) => "KIHAUL",
        (_, _) => "VCGRAZE",
    }
}

/// The name an overlay has at each position of the engine's list.
// spec: S-0112 (ore, crates, veins and wall connections), S-0306 T1,
// S-0307 claim 11 (wall-damaging weapons recognise these three positions)
pub fn overlays() -> Vec<String> {
    let mut v: Vec<String> = (0..=243).map(|i| format!("BLANK{i:03}")).collect();
    v[2] = "WALLVC".into();
    v[26] = "WALLKI".into();
    v[243] = "WALLME".into();
    v[4] = "CRATE".into();
    v[5] = "CRATEW".into();
    v[6] = "CRATES".into();
    for k in 0..20 {
        v[102 + k] = format!("ORA{:02}", k + 1);
        v[27 + k] = format!("ORB{:02}", k + 1);
    }
    v
}

/// The rules file.
pub fn rules_ini() -> String {
    let mut out =
        String::from("; Rules of the Glasnost free pack: an invented game, no stock values.\n");
    let countries: Vec<String> = SIDES
        .iter()
        .flat_map(|s| s.3.iter().map(|c| (*c).to_owned()))
        .chain(["Neutral".to_owned(), "Special".to_owned()])
        .collect();
    list(&mut out, "Countries", &countries);
    out += "\n[Sides]\n";
    for s in SIDES {
        let _ = writeln!(out, "{}={}", s.1.replace(' ', ""), s.3.join(","));
    }
    out += "Civilian=Neutral\nMutant=Special\n";
    // Each country has one leaning.
    let leanings = [
        ("Averne", "ROF=.94"),
        ("Solhavn", "CostAircraftMult=.88"),
        ("Tirenne", "SpeedUnitsMult=1.08"),
        ("Brightwater", "IncomeMult=1.07"),
        ("Dravik", "ArmorUnitsMult=.93"),
        ("Morrowgate", "BuildTimeUnitsMult=.9"),
        ("Cinderholt", "Firepower=1.06"),
        ("Lithe", "SpeedInfantryMult=1.15"),
        ("Vesper", "CostInfantryMult=.86"),
        ("Umbrel", "CostDefensesMult=.86"),
    ];
    let colours = [
        "Cobalt",
        "Sky",
        "Teal",
        "Amber",
        "Scarlet",
        "Tangerine",
        "Brick",
        "Leaf",
        "Violet",
        "Rose",
    ];
    for (i, (c, key)) in leanings.iter().enumerate() {
        let side = SIDES.iter().find(|s| s.3.contains(c)).map_or("", |s| s.1);
        let _ = writeln!(
            out,
            "\n[{c}]\nUIName=Name:{c}\nName={c}\nSuffix={}\nPrefix={}\nColor={}\nMultiplay=yes\nMultiplayPassive=no\nSide={}\nSmartAI=yes\n{key}",
            &c[..3],
            &c[..1],
            colours[i],
            side.replace(' ', ""),
        );
    }
    for (c, side) in [("Neutral", "Civilian"), ("Special", "Mutant")] {
        let _ = writeln!(
            out,
            "\n[{c}]\nUIName=Name:{c}\nName={c}\nSuffix={}\nPrefix=N\nColor=LightGrey\nMultiplay=no\nMultiplayPassive=yes\nSide={side}",
            &c[..3]
        );
    }
    out += "\n[Colors]\n";
    for (n, [h, s, v]) in COLOURS {
        let _ = writeln!(out, "{n}={h},{s},{v}");
    }
    out += "\n[ColorAdd]\nNone=0,0,0\nSlag=90,30,0\nDome=0,60,90\nHymn=60,0,70\n";
    for (n, k, rate, aa) in BEHAVIOURS {
        let yes = |b: bool| if b { "yes" } else { "no" };
        let _ = writeln!(
            out,
            "\n[{n}]\nNoThreat={}\nZombie=no\nRecruitable={}\nParalyzed=no\nRetaliate={}\nScatter={}\nRate={rate}\nAARate={aa}",
            yes(k[0]),
            yes(k[1]),
            yes(k[2]),
            yes(k[3]),
        );
    }

    let mut buildings: Vec<String> = side_buildings().into_iter().map(|b| b.0).collect();
    buildings.extend(SIDES.map(|s| format!("{}WALL", s.0)));
    buildings.extend(CIVILS.map(|c| c.1.to_owned()));
    list(&mut out, "BuildingTypes", &buildings);
    list(&mut out, "InfantryTypes", &sections(INFANTRY));
    list(&mut out, "VehicleTypes", &sections(VEHICLES));
    list(&mut out, "AircraftTypes", &sections(AIRCRAFT));
    list(&mut out, "WeaponTypes", &sections(WEAPONS));
    list(&mut out, "Projectiles", &sections(PROJECTILES));
    list(&mut out, "Warheads", &sections(WARHEADS));
    list(&mut out, "SuperWeaponTypes", &superweapon_types());
    list(
        &mut out,
        "Animations",
        &animations()
            .map(|a| a.0)
            .chain(working_parts())
            .collect::<Vec<_>>(),
    );
    list(
        &mut out,
        "Tiberiums",
        &["ORE".to_owned(), "GEMS".to_owned()],
    );
    let overlays = overlays();
    out += "\n[OverlayTypes]\n";
    for (i, v) in overlays.iter().enumerate() {
        let _ = writeln!(out, "{i}={v}");
    }
    let mut plants: Vec<String> = (1..=terrain::PLANTS)
        .map(|i| format!("TREE{i:02}"))
        .collect();
    plants.extend((1..=3).map(|i| format!("ROCK{i:02}")));
    plants.push("LODE".into());
    list(&mut out, "TerrainTypes", &plants);
    let smudges: Vec<String> = ["CRATER", "SCORCH"]
        .iter()
        .flat_map(|s| (1..=4).map(move |i| format!("{s}{i}")))
        .collect();
    list(&mut out, "SmudgeTypes", &smudges);
    list(
        &mut out,
        "Particles",
        &["Spark".to_owned(), "Smoke".to_owned()],
    );
    list(
        &mut out,
        "ParticleSystems",
        &[
            "SparkSys".to_owned(),
            "SmokeSys".to_owned(),
            "GasCloudSys".to_owned(),
        ],
    );
    out += GLOBAL;
    out += "
[Spark]
BehavesLike=Spark
MaxEC=26
XVelocity=14
YVelocity=14
MinZVelocity=9
ZVelocityRange=14
ColorList=(255,240,190),(255,170,50),(160,60,10)
StartColor1=255,255,220
StartColor2=255,190,90
ColorSpeed=.12
[Smoke]
Image=SMOKE1
BehavesLike=Smoke
MaxEC=60
Velocity=2
Deacc=.02
WindEffect=2
StateAIAdvance=5
StartStateAI=0
EndStateAI=9
DeleteOnStateLimit=yes
[SparkSys]
BehavesLike=Spark
HoldsWhat=Spark
Lifetime=20
SpawnFrames=1
ParticleCap=12
SparkSpawnFrames=6
SpawnSparkPercentage=.4
[SmokeSys]
BehavesLike=Smoke
HoldsWhat=Smoke
Lifetime=40
SpawnFrames=6
SpawnRadius=20
[GasCloudSys]
BehavesLike=Gas
HoldsWhat=Smoke
Lifetime=-1
";

    for (side, (letters, _, _, countries)) in SIDES.iter().enumerate() {
        for (role, per, common) in BUILDINGS {
            let id = format!(
                "{letters}{}",
                ROLES.iter().find(|r| r.0 == role).map_or("", |r| r.1)
            );
            let [cost, strength, power] = per[side];
            let common = common.replace('%', special(side, role));
            let level = if common.contains("TechLevel=") {
                ""
            } else {
                "TechLevel=1\n"
            };
            let _ = write!(
                out,
                "\n[{id}]\nUIName=Name:{id}\nName={id}\nCost={cost}\nStrength={strength}\nPower={power}\n{level}{common}Owner={}\nAIBasePlanningSide={side}\nRepairable=yes\nCapturable=yes\nCrewed=yes\nExplosion={}\nDebrisAnims=DEBRIS1,DEBRIS2,DEBRIS3\nMinDebris=3\nMaxDebris=7\nLeaveRubble=no\nThreatPosed={}\nAdjacent=4\nBombable=yes\nWorkingSound={}\nDieSound=Collapse\n",
                countries.join(","),
                // What a side is driven by burns in its houses as well.
                ["BOOML,BURSTME", "BOOML,BOOMM", "BOOML,BURSTVC"][side],
                match role {
                    Role::Gun | Role::Flak => 25,
                    Role::Heavy => 40,
                    Role::Strike => 30,
                    _ => 0,
                },
                match (role, side) {
                    (Role::Power, 0) => "AmbHum",
                    (Role::Power, 1) => "AmbEngine",
                    (Role::Power, _) => "AmbBreath",
                    _ => "",
                },
            );
            let _ = writeln!(out, "{}", section_body(BUILDING_EXTRAS, &id));
        }
        let _ = write!(
            out,
            "\n[{letters}WALL]\nUIName=Name:{letters}WALL\nName={letters}WALL\nCost={}\nStrength={}\nArmor=concrete\nTechLevel=1\nOwner={}\nWall=yes\nToOverlay=WALL{letters}\nPrerequisite=BARRACKS\nAdjacent=5\nGuardRange=5\nBuildCat=Combat\nBaseNormal=no\nRepairable=no\nSelectable=no\nNominal=yes\nSight=1\n",
            [95, 80, 75][side],
            [160, 210, 150][side],
            countries.join(","),
        );
        let _ = write!(
            out,
            "\n[WALL{letters}]\nName={letters} wall\nWall=yes\nLand=Wall\nArmor=concrete\nStrength={}\nCrushable=no\nLegalTarget=yes\n",
            [160, 210, 150][side]
        );
    }
    for id in sections(CIVIL) {
        let _ = writeln!(
            out,
            "\n[{id}]\nUIName=Name:{id}\nName={id}\nCost=500\nTechLevel=-1\nPower=0\nRepairable=yes\nBaseNormal=no\nExplosion=BOOMM,BOOML\nDebrisAnims=DEBRIS1,DEBRIS2\nMinDebris=1\nMaxDebris=4\nLeaveRubble=no\nDieSound=Collapse\n{}",
            section_body(CIVIL, &id)
        );
    }
    for id in sections(INFANTRY) {
        let body = section_body(INFANTRY, &id);
        let level = if body.contains("TechLevel=") {
            ""
        } else {
            "TechLevel=1\n"
        };
        let who = if id.starts_with("CV") { "" } else { &id };
        let voice = voices(who);
        // spec: S-0701 claim 23 (infantry get the same movement lifecycle)
        let steps = match id.as_str() {
            "VCHOUND" => "MovPaws",
            _ if id.starts_with("VC") => "MovBrush",
            _ if id.starts_with("KI") => "MovMarch",
            _ => "MovBoot",
        };
        let _ = writeln!(
            out,
            "\n[{id}]\nUIName=Name:{id}\nName={id}\n{level}Locomotor=@walk\nMovementZone=Infantry\nSpeedType=Foot\nCategory=Soldier\nPip={}\nSize=1\nThreatPosed=10\nSuppressionThreshold=60\n{}VeteranAbilities=STRONGER,FIREPOWER,SIGHT\nEliteAbilities=SELF_HEAL,STRONGER,FIREPOWER,ROF\nMoveSound={steps}\nDieSound={}\n{voice}{body}",
            if body.contains("Engineer") {
                "yellow"
            } else if body.contains("BuildLimit") {
                "red"
            } else {
                "green"
            },
            if body.contains("Crushable") {
                ""
            } else {
                "Crushable=yes\n"
            },
            match &id[..2] {
                "VC" => "DieChoir",
                "KI" => "DieKiln",
                _ => "DieMan",
            },
        );
        let height = infantry::ring_poses(&id)
            .iter()
            .map(|m| ring_height(m, 0))
            .max()
            .unwrap();
        let _ = writeln!(out, "MindControlRingOffset={height}");
    }
    for id in sections(VEHICLES) {
        // The turret setting follows the model.
        let mut body = section_body(VEHICLES, &id)
            .replace("Turret=yes\n", "")
            .replace("Turret=no\n", "");
        let craft = units::craft(&id);
        if craft.turret.is_some() {
            // spec: S-0701 claim 23 (the attached sound while turning)
            body += "Turret=yes\nTurretRotateSound=MovTurn\n";
        }
        if craft.barrel.is_some() {
            // Pitch is built into the barrel. Raising it again after
            // placement would leave the shot below the bore.
            // spec: S-0105 claim 6, S-0313 claim 11d
            body += "FireAngle=0\n";
        }
        // spec: S-0415 claim 6 (the deploy sound belongs to the vehicle)
        if body.contains("DeploysInto=") {
            body += "DeploySound=SndDeploy\n";
        }
        let level = if body.contains("TechLevel=") {
            ""
        } else {
            "TechLevel=1\n"
        };
        let motion = if body.contains("JumpjetSpeed") {
            "Locomotor=@jet\nJumpJet=yes\nBalloonHover=yes\nMovementZone=Fly\nSpeedType=Hover\nConsideredAircraft=yes\nHoverAttack=yes\nCrashable=yes\nJumpjetClimb=12\nJumpjetCrash=16\nJumpjetAccel=2\nJumpjetWobbles=.06\nJumpjetDeviation=30\nWeight=1\n"
        } else if body.contains("Locomotor=") {
            ""
        } else if naval(&id) {
            "Locomotor=@ship\nSpeedType=Float\nMovementZone=Water\nNaval=yes\n"
        } else if id.starts_with("CV") {
            "Locomotor=@drive\nSpeedType=Wheel\nMovementZone=Normal\n"
        } else {
            "Locomotor=@drive\nSpeedType=Track\nMovementZone=Crusher\nCrusher=yes\n"
        };
        // Dock-built vessels and amphibious barges require a shipyard; do not
        // spawn them as starting units in ponds with no docks (S-0009 claim 45).
        let explicit_start = body.lines().any(|l| {
            l.trim()
                .to_ascii_lowercase()
                .starts_with("allowedtostartinmultiplayer=")
        });
        let start_pool = if !explicit_start
            && (naval(&id)
                || body
                    .lines()
                    .any(|l| l.trim().eq_ignore_ascii_case("Naval=yes")))
        {
            "AllowedToStartInMultiplayer=no\n"
        } else {
            ""
        };
        // The Anvil and Behemoth carry longer-range interceptors.
        // Give them time to swing the turret on a rear crossing pass
        // while keeping the pickets a little quicker to turn.
        // spec: S-0206 claim 7 (ROT), S-0301 (firing alignment)
        let rotation = match id.as_str() {
            "MESKIFF" | "MEVIGIL" | "VCBEETLE" | "VCTHORN" | "KIRATTLE" | "MEKEEL" | "KITUG"
            | "VCEEL" | "MEKITE" | "KIGYRO" | "VCWASP" => 8,
            "KIANVIL" | "VCBEHEM" => 7,
            _ => 5,
        };
        let who = if id.starts_with("CV") { "" } else { &id };
        let _ = writeln!(
            out,
            "\n[{id}]\nUIName=Name:{id}\nName={id}\n{level}{motion}{start_pool}ROT={}\nCategory=AFV\nSize=3\nThreatPosed=15\nCrewed=no\nExplosion={}\nDebrisAnims=DEBRIS1,DEBRIS2\nMinDebris=2\nMaxDebris=5\nBombable=yes\nVeteranAbilities=STRONGER,FIREPOWER,SIGHT\nEliteAbilities=SELF_HEAL,STRONGER,FIREPOWER,ROF\nMoveSound={}\nDieSound=Wreck\n{}{}",
            rotation,
            burst(&id),
            move_sound(&id),
            voices(who),
            body,
        );
        let hull = craft.body.iter().map(|s| ring_height(&s.model, 0));
        let guns = craft
            .turret
            .iter()
            .chain(&craft.barrel)
            .map(|m| ring_height(m, craft.turret_offset));
        let height = hull.chain(guns).max().unwrap_or_default();
        let _ = writeln!(out, "MindControlRingOffset={height}");
    }
    for id in sections(AIRCRAFT) {
        let _ = writeln!(
            out,
            "\n[{id}]\nUIName=Name:{id}\nName={id}\nTechLevel=1\nLocomotor=@fly\nMovementZone=Fly\nSpeedType=Winged\nLandable=yes\nAirportBound=yes\nCrashable=yes\nCategory=AirPower\nPipScale=Ammo\nThreatPosed=20\nConsideredAircraft=yes\nExplosion={}\nVeteranAbilities=STRONGER,FIREPOWER\nEliteAbilities=STRONGER,FIREPOWER,ROF\nMoveSound={}\nDieSound=Wreck\n{}{}",
            burst(&id),
            move_sound(&id),
            voices(&id),
            section_body(AIRCRAFT, &id)
        );
    }
    for line in WEAPONS.lines() {
        if let Some(name) = line.strip_prefix("Anim=")
            && DIRECTED.contains(&name)
        {
            let _ = writeln!(out, "Anim={}", directions(name).join(","));
        } else {
            let _ = writeln!(out, "{line}");
        }
    }
    out += PROJECTILES;
    out += WARHEADS;
    for id in sections(SUPERS) {
        let _ = writeln!(
            out,
            "\n[{id}]\nUIName=Name:{id}\nName={id}\nIsPowered=yes\n{}",
            section_body(SUPERS, &id)
        );
    }
    for v in &overlays {
        if v.starts_with("OR") {
            let _ = writeln!(
                out,
                "\n[{v}]\nName={v}\nTiberium=yes\nLand=Tiberium\nLegalTarget=no\nRadarInvisible=no"
            );
        } else if v.starts_with("CRATE") {
            let _ = writeln!(
                out,
                "\n[{v}]\nName={v}\nCrate=yes\nLegalTarget=no\nRadarInvisible=yes"
            );
        }
    }
    for p in &plants {
        let extra = if p == "LODE" {
            "SpawnsTiberium=yes\nIsAnimated=yes\nAnimationRate=3\nAnimationProbability=.003\nImmune=yes\nLightVisibility=2500\nLightIntensity=.02"
        } else if p.starts_with("ROCK") {
            "Immune=yes"
        } else {
            "Strength=220\nArmor=wood"
        };
        let _ = writeln!(
            out,
            "\n[{p}]\nName={p}\nUIName=Name:{}\nTheater=yes\nRadarInvisible=no\nTemperateOccupationBits=7\nSnowOccupationBits=7\n{extra}",
            &p[..4]
        );
    }
    for s in &smudges {
        let big = s.ends_with('3') || s.ends_with('4');
        let _ = writeln!(
            out,
            "\n[{s}]\nTheater=yes\n{}=yes\nWidth={n}\nHeight={n}",
            if s.starts_with("CR") {
                "Crater"
            } else {
                "Burn"
            },
            n = 1 + i32::from(big),
        );
    }
    // Each building lights the ground about it.
    // spec: S-0007 claim 23 (`AlphaImage`)
    let ours = side_buildings().into_iter().map(|b| b.0);
    for name in ours.chain(CIVILS.map(|c| c.1.to_owned())) {
        let head = format!("\n[{name}]\n");
        // A side's own fire colours the ground: slag, cold coils, sap.
        // spec: S-0104 claims 9 and 11 (a light's level and tint, falling off to its radius)
        let (far, level, [red, green, blue]) = match &name[..2] {
            "ME" => (1300, 0.02, [0.0, 0.04, 0.07]),
            "KI" => (1200, 0.04, [0.18, 0.06, 0.0]),
            "VC" => (1200, 0.03, [0.01, 0.09, 0.0]),
            _ => (900, 0.03, [0.12, 0.08, 0.0]),
        };
        out = out.replacen(&head, &format!("{head}AlphaImage={name}GL\nLightVisibility={far}\nLightIntensity={level}\nLightRedTint={red}\nLightGreenTint={green}\nLightBlueTint={blue}\n"), 1);
    }
    expand(&out)
}

/// Whether a vehicle is a ship.
pub fn naval(id: &str) -> bool {
    ["MEKEEL", "MESPIRE", "KITUG", "KIDREAD", "VCEEL", "VCKRAKEN"].contains(&id)
}

/// What a unit's end looks like.
fn burst(id: &str) -> &'static str {
    match &id[..2] {
        "ME" => "BURSTME",
        "VC" => "BURSTVC",
        _ => "BOOMM,BOOML",
    }
}

// spec: S-0701 claim 23 (MoveSound)
fn move_sound(id: &str) -> &'static str {
    match id {
        "MESWIFT" => "MovJet",
        "MEKITE" | "MEBARGE" => "MovFan",
        "KIRIVET" => "MovTrike",
        "KIBOMB" => "MovProp",
        "KIGYRO" => "MovRotor",
        "VCMOTH" | "VCWASP" => "MovWing",
        _ if naval(id) => match &id[..2] {
            "ME" => "MovWake",
            "VC" => "MovSwim",
            _ => "MovShip",
        },
        _ if id.starts_with("ME") => "MovHover",
        _ if id.starts_with("VC") => "MovLegs",
        _ if id.starts_with("KI") => "MovTrack",
        _ => "MovCar",
    }
}

/// The voice settings of a unit that has a voice.
// spec: S-0701 claims 16 to 18 and F6 (the elite secondary has its own key)
fn voices(id: &str) -> String {
    let mut out = String::new();
    for r in text::responses().filter(|r| r.unit == id) {
        let _ = writeln!(out, "Voice{}={}", r.action, r.name());
        if r.action == "SecondaryWeaponAttack" {
            let _ = writeln!(out, "VoiceSecondaryEliteWeaponAttack={}", r.name());
        }
    }
    out
}

/// The settings a text gives in a section.
fn section_body(text: &str, section: &str) -> String {
    let mut on = false;
    let mut out = String::new();
    for l in text.lines() {
        if let Some(s) = l.trim().strip_prefix('[') {
            on = s.strip_suffix(']') == Some(section);
        } else if on && !l.trim().is_empty() {
            out += l.trim();
            out.push('\n');
        }
    }
    out
}

/// Clear the silhouette in any facing. A part reaches highest on screen
/// when it points straight away from us, along the map diagonal. Use
/// each part's own reach, so a long hull doesn't also lift a short mast.
/// A turret can turn independently, adding its reach from the pivot to
/// the distance from the pivot to the centre of the hull.
// spec: S-0601 claim 18 (mobile ring height), S-0101 F2 (height projection)
// spec: S-0105 claims 3, 4, 8 (turret pivot)
fn ring_height(model: &crate::solid::Model, pivot: i32) -> i32 {
    let pivot = pivot as f32 / 256.0;
    let top = model
        .part_bounds()
        .into_iter()
        .map(|(lo, hi)| {
            let x = (lo.0 - pivot).abs().max((hi.0 - pivot).abs());
            let y = lo.1.abs().max(hi.1.abs());
            let r = pivot.abs() + x.hypot(y);
            (hi.2 * 256.0 + r * std::f32::consts::SQRT_2 * 104.0).ceil() as i32
        })
        .max()
        .unwrap_or_default();
    // The lower half of PSYLINK is six pixels deep. Allow eight.
    top + 56
}

/// Muzzles measured at the discharge pose shared by both stances,
/// in leptons along the gun, to the soldier's left and above the ground.
// spec: S-0313 claims 1-3, S-0107 (FireUp)
fn muzzle(id: &str) -> [i32; 3] {
    match id {
        "MEWARD" => [138, 1, 133],
        "MEARC" => [128, -24, 174],
        "MEAEGIS" => [70, -9, 132],
        "MEAUREL" => [233, 12, 161],
        "KISTOKE" => [155, 1, 133],
        "KIBOIL" => [133, -27, 176],
        "KIBURN" => [127, -3, 132],
        "KIFOREM" => [141, -3, 198],
        "VCACOLY" => [189, 9, 128],
        "VCSPIT" => [137, -7, 183],
        "VCHOUND" => [183, 0, 89],
        "VCCANTOR" => [157, 2, 219],
        _ => [0; 3],
    }
}

/// The art file.
pub fn art_ini() -> String {
    let mut out = String::from("; Art settings of the Glasnost free pack.\n");
    let mut anims = String::new();
    for (name, _, role) in side_buildings() {
        let (w, h) = role.size();
        let _ = writeln!(
            out,
            "\n[{name}]\nImage={name}\nCameo={name}IC\nFoundation={w}x{h}\nHeight={}\nBuildup={name}MK\nActiveAnim={name}A\nActiveAnimDamaged={name}AD\nActiveAnimPowered=yes\nActiveAnimZAdjust=-12\nTheater=no\nNewTheater=no",
            height_of(role),
        );
        // A building fires from the top of its foundation. TurretAnimY
        // already centres the rotating guns. Centre the fixed emitters
        // and the silo with the dual shift, keeping their actual height.
        // spec: S-0313 claims 7-8, S-0105 Terms (turret anchor)
        if matches!(role, Role::Gun | Role::Flak | Role::Heavy) || name == "KISTRK" {
            let [f, l, u] = gun(&name);
            let _ = writeln!(out, "PrimaryFireFLH={f},{l},{u}");
            match role {
                Role::Heavy => out += "PrimaryFirePixelOffset=0,15\nPrimaryFireDualOffset=yes\n",
                Role::Strike => out += "PrimaryFirePixelOffset=0,31\nPrimaryFireDualOffset=yes\n",
                _ => {}
            }
        }
        match role {
            Role::Refinery => out += "QueueingCell=3,1\nDockingOffset0=256,0,0\n",
            Role::Pad => out += "DockingOffset0=0,0,40\n",
            Role::Depot => out += "DockingOffset0=0,0,20\n",
            _ => {}
        }
        // What moves lies before the body it belongs to.
        // spec: S-0102 claims 13, 17 (a slot's depth adjustment; less is nearer)
        // Smoke is seen through: a dense core within a thin veil.
        // spec: S-0109 claim 20 (translucency codes)
        for (slot, k, code) in [("Two", "B", 25), ("Three", "C", 50)] {
            let _ = writeln!(
                out,
                "ActiveAnim{slot}={name}{k}\nActiveAnim{slot}Damaged={name}{k}D\nActiveAnim{slot}Powered=yes\nActiveAnim{slot}ZAdjust=-12"
            );
            for (end, rate) in [("", 300), ("D", 500)] {
                let _ = writeln!(
                    anims,
                    "\n[{name}{k}{end}]\nImage={name}{k}{end}\nLoopStart=0\nLoopCount=-1\nRate={rate}\nNormalized=yes\nTranslucency={code}"
                );
            }
        }
        let _ = writeln!(
            out,
            "\n[{name}A]\nImage={name}A\nLoopStart=0\nLoopCount=-1\nRate=300\nNormalized=yes"
        );
        // spec: S-0108 (a slot's damaged name)
        let _ = writeln!(
            out,
            "\n[{name}AD]\nImage={name}AD\nLoopStart=0\nLoopCount=-1\nRate=500\nNormalized=yes"
        );
    }
    out += &anims;
    for (c, name) in CIVILS {
        let (w, h) = c.size();
        let _ = writeln!(
            out,
            "\n[{name}]\nImage={name}\nFoundation={w}x{h}\nHeight=3\nTheater=no\nNewTheater=no"
        );
        for (n, (x, y)) in c.firing_points().iter().enumerate() {
            let _ = writeln!(out, "MuzzleFlash{n}={x},{y}");
        }
        if c == Civil::Pump {
            let _ = writeln!(
                out,
                "ActiveAnim={name}A\nActiveAnimZAdjust=-12\n\n[{name}A]\nImage={name}A\nLoopStart=0\nLoopCount=-1\nRate=300\nNormalized=yes"
            );
        }
    }
    for s in SIDES {
        let _ = writeln!(
            out,
            "\n[{0}WALL]\nImage={0}WALL\nCameo={0}WALLIC\nFoundation=1x1\nHeight=1\nTheater=no\n\n[WALL{0}]\nImage=WALL{0}\nTheater=no\nDamageLevels=3",
            s.0
        );
    }
    for id in infantry::IDS {
        let [f, l, u] = muzzle(id);
        let shot = infantry::FIRE_FRAME;
        let _ = writeln!(
            out,
            "\n[{id}]\nImage={id}\nCameo={id}IC\nSequence={id}Sequence\nCrawls=yes\nRemapable=yes\nFireUp={shot}\nFireProne={shot}\nPrimaryFireFLH={f},{l},{u}\nSecondaryFireFLH={f},{l},{u}"
        );
        if id == "VCCANTOR" {
            // Fan out from the chest. The pipe tips swing away from
            // these fixed anchors when the Cantor goes prone.
            // spec: S-0601 claim 17, F5 (alternate link anchors)
            for (i, [x, y, z]) in [
                [0, 0, 128],
                [0, -12, 120],
                [0, 12, 120],
                [0, -24, 112],
                [0, 24, 112],
            ]
            .into_iter()
            .enumerate()
            {
                let _ = writeln!(out, "AlternateFLH{i}={x},{y},{z}");
            }
        }
        let _ = writeln!(out, "\n[{id}Sequence]");
        for (k, v) in infantry::sequence() {
            let _ = writeln!(out, "{k}={v}");
        }
    }
    for id in units::IDS {
        let turret = matches!(
            id,
            "METURR" | "MEFLAKT" | "KITURR" | "KIFLAKT" | "VCTURR" | "VCFLAKT"
        );
        let _ = writeln!(
            out,
            "\n[{id}]\nImage={id}\nVoxel=yes\nRemapable=yes\nShadowIndex={}",
            crate::voxels::SHADOW_SECTION
        );
        if !turret && !id.starts_with("CV") {
            let _ = writeln!(out, "Cameo={id}IC");
        }
        if !turret {
            let offset = units::turret_offset(id);
            if offset != 0 {
                let _ = writeln!(out, "TurretOffset={offset}");
            }
            let [f, l, u] = gun(id);
            let [f2, l2, u2] = match id {
                "KIANVIL" => [34, 36, 179],
                "KIRATTLE" => [132, 114, 300],
                "VCBEHEM" => [198, 22, 158],
                "VCTHORN" => [35, 0, 333], // steeper rear quill
                _ => [f, l, u],
            };
            let _ = writeln!(
                out,
                "PrimaryFireFLH={f},{l},{u}\nSecondaryFireFLH={f2},{l2},{u2}",
            );
        }
    }
    for (name, keys) in animations() {
        let _ = writeln!(
            out,
            "\n[{name}]\nImage={name}\n{keys}{}",
            if keys.contains("Rate=") || keys.is_empty() {
                ""
            } else {
                "\nRate=450"
            }
        );
    }
    for (name, turns) in SHOTS {
        let _ = writeln!(
            out,
            "\n[{name}]\nImage={name}\nRotates={}\nAnimPalette=yes",
            if turns { "yes" } else { "no" }
        );
        if !turns {
            out += "AnimLow=0\nAnimHigh=3\nAnimRate=2\n";
        }
        // spec: S-0306 claim 16 (the trail is left at the old position)
        match name {
            "PRSPIT" | "PRGLOB" => out += "Trailer=DRIP\nSpawnDelay=1\n",
            "PRDART" => out += "Trailer=VAPOUR\nSpawnDelay=1\n",
            "PRSPOR" => out += "Trailer=SPORES\nSpawnDelay=1\n",
            "PRROCK" => out += "Trailer=FUMES\nSpawnDelay=1\n",
            "PRFIRE" | "PRSLAG" => out += "Trailer=EMBERS\nSpawnDelay=1\n",
            "PRBALL" => out += "Trailer=TRAIL\nSpawnDelay=2\n",
            _ => {}
        }
    }
    for (name, trail) in [("PRFURN", "PLUMEUP"), ("PRFURD", "PLUMEDN")] {
        let _ = writeln!(
            out,
            "\n[{name}]\nImage={name}\nAnimPalette=yes\nTrailer={trail}\nSpawnDelay=1"
        );
    }
    for v in overlays() {
        if v.starts_with("OR") || v.starts_with("CRATE") {
            let _ = writeln!(out, "\n[{v}]\nImage={v}\nTheater=no");
        }
    }
    for i in 1..=terrain::PLANTS {
        let _ = writeln!(out, "\n[TREE{i:02}]\nImage=TREE{i:02}\nTheater=yes");
    }
    for i in 1..=3 {
        let _ = writeln!(out, "\n[ROCK{i:02}]\nImage=ROCK{i:02}\nTheater=yes");
    }
    out += "\n[LODE]\nImage=LODE\nTheater=yes\n";
    for i in 1..=4 {
        let _ = writeln!(
            out,
            "\n[CRATER{i}]\nImage=CRATER{i}\nTheater=yes\n\n[SCORCH{i}]\nImage=SCORCH{i}\nTheater=yes"
        );
    }
    out
}

/// A building's height in levels.
pub fn height_of(role: Role) -> i32 {
    match role {
        Role::Gun | Role::Flak => 2,
        Role::Pad | Role::Depot => 2,
        Role::Heavy | Role::Radar | Role::Strike => 6,
        _ => 4,
    }
}

/// Muzzle positions in the scaled models of `units`, relative to the
/// pivot. On paired barrels the other round uses the opposite side.
// spec: S-0313 claims 1-3 (lateral sign on successive rounds)
pub(crate) fn gun(id: &str) -> [i32; 3] {
    match id {
        "MEGUNN" => [146, 0, 136],
        "MEFLAK" => [55, 44, 203],
        "MEHEVY" => [0, 0, 358],
        "KIGUNN" => [180, 0, 131],
        "KIFLAK" => [71, 20, 227],
        "KIHEVY" => [0, 0, 374],
        "KISTRK" => [0, 0, 444],
        "VCGUNN" => [147, 0, 133],
        "VCFLAK" => [47, 0, 238],
        "VCHEVY" => [0, 0, 348],
        "MESKIFF" => [177, 72, 131],
        "MEHALO" => [275, 32, 126],
        "MEVIGIL" => [119, 74, 282],
        "MELENS" => [69, 0, 168],
        "MEKEEL" => [144, 0, 142],
        "MESPIRE" => [0, 0, 348],
        "MEKITE" => [135, 31, 9],
        "MESWIFT" => [42, 103, 29],
        "KIRIVET" => [172, 0, 203],
        "KIANVIL" => [285, 35, 165],
        "KIRATTLE" => [132, 74, 276],
        "KITHUMP" => [55, 0, 246],
        "KITUG" => [161, 0, 145],
        "KIDREAD" => [133, 28, 97],
        "KIGYRO" => [178, 0, -5],
        "KIBOMB" => [0, 0, -8],
        "VCBEETLE" => [100, 0, 138],
        "VCBEHEM" => [202, 0, 155],
        "VCTHORN" => [139, 0, 307],
        "VCSNAIL" => [129, 0, 327],
        "VCEEL" => [0, 0, 167],
        "VCKRAKEN" => [0, 0, 251],
        "VCWASP" => [152, 38, 15],
        "VCMOTH" => [185, 29, 33],
        _ => [0; 3],
    }
}

/// The names shown in the game: type and display name, and a line about it.
pub const NAMES: &[(&str, &str)] = &[
    ("MEWARD", "Warden"),
    ("MEARC", "Arcbearer"),
    ("MEWRIGHT", "Wright"),
    ("MEAEGIS", "Aegis Guard"),
    ("MEAUREL", "Aurelie"),
    ("KISTOKE", "Stoker"),
    ("KIBOIL", "Boilermaker"),
    ("KIFITTER", "Fitter"),
    ("KIBURN", "Burner"),
    ("KIFOREM", "The Foreman"),
    ("VCACOLY", "Acolyte"),
    ("VCSPIT", "Spitter"),
    ("VCGRAFT", "Grafter"),
    ("VCHOUND", "Briar Hound"),
    ("VCCANTOR", "The Cantor"),
    ("CVMAN", "Civilian"),
    ("CVWOMAN", "Civilian"),
    ("CVWORK", "Technician"),
    ("MEFOUND", "Founder"),
    ("MEGLEAN", "Gleaner"),
    ("MESKIFF", "Skiff"),
    ("MEHALO", "Halo Tank"),
    ("MEVIGIL", "Vigil"),
    ("MELENS", "Lens Carriage"),
    ("MEBARGE", "Air Barge"),
    ("MEKITE", "Kite"),
    ("MEKEEL", "Keelboat"),
    ("MESPIRE", "Spireship"),
    ("MESWIFT", "Swift"),
    ("KIWORKS", "Works Wagon"),
    ("KIHAUL", "Hauler"),
    ("KIRIVET", "Rivet Trike"),
    ("KIANVIL", "Anvil"),
    ("KIRATTLE", "Rattler"),
    ("KITHUMP", "Thumper"),
    ("KICRATE", "Shift Wagon"),
    ("KIGYRO", "Gyro"),
    ("KITUG", "War Tug"),
    ("KIDREAD", "Ironbreaker"),
    ("KIBOMB", "Dropforge"),
    ("VCMOTHER", "Mother Pod"),
    ("VCGRAZE", "Grazer"),
    ("VCBEETLE", "Beetle"),
    ("VCBEHEM", "Behemoth"),
    ("VCTHORN", "Thornback"),
    ("VCSNAIL", "Bile Snail"),
    ("VCLOUSE", "Carrier Louse"),
    ("VCWASP", "Wasp"),
    ("VCEEL", "Volt Eel"),
    ("VCKRAKEN", "Deep One"),
    ("VCMOTH", "Dust Moth"),
    ("CVCAR", "Motor Car"),
    ("CVLORRY", "Lorry"),
    ("MEYARD", "Compact Yard"),
    ("MEPOWR", "Sun Dome"),
    ("MEREFN", "Ore Lock"),
    ("MEBARR", "Warden Hall"),
    ("MEFACT", "Assembly Bay"),
    ("MERADR", "Listening Dish"),
    ("MELABO", "Observatory"),
    ("MEPADS", "Landing Ring"),
    ("MEDOCK", "Harbour Ring"),
    ("MEDEPO", "Service Bay"),
    ("MEGUNN", "Bolt Post"),
    ("MEFLAK", "Dart Post"),
    ("MEHEVY", "Prism Column"),
    ("MESTRK", "Storm Crown"),
    ("MESUPP", "Aegis Dome"),
    ("MEMINT", "Ore Mint"),
    ("MEWALL", "Light Fence"),
    ("KIYARD", "Works Yard"),
    ("KIPOWR", "Boiler House"),
    ("KIREFN", "Smelter"),
    ("KIBARR", "Muster Shed"),
    ("KIFACT", "Tank Foundry"),
    ("KIRADR", "Signal Mast"),
    ("KILABO", "Drawing Office"),
    ("KIPADS", "Air Deck"),
    ("KIDOCK", "Slipway"),
    ("KIDEPO", "Repair Pit"),
    ("KIGUNN", "Gun Pit"),
    ("KIFLAK", "Flak Nest"),
    ("KIHEVY", "Slag Thrower"),
    ("KISTRK", "Rocket Furnace"),
    ("KISUPP", "Plating Works"),
    ("KIMINT", "Ingot Mill"),
    ("KIWALL", "Brick Wall"),
    ("VCYARD", "Mother House"),
    ("VCPOWR", "Acid Cell"),
    ("VCREFN", "Retort House"),
    ("VCBARR", "Vat House"),
    ("VCFACT", "Shell Works"),
    ("VCRADR", "Listening Horn"),
    ("VCLABO", "Coil Chamber"),
    ("VCPADS", "Moth Perch"),
    ("VCDOCK", "Tide Works"),
    ("VCDEPO", "Mending Frame"),
    ("VCGUNN", "Spit Gun"),
    ("VCFLAK", "Quill Gun"),
    ("VCHEVY", "Screamer"),
    ("VCSTRK", "Choir Loft"),
    ("VCSUPP", "Far Bell"),
    ("VCMINT", "Ore Garden"),
    ("VCWALL", "Thorn Wall"),
    ("CVPUMP", "Oil Pump"),
    ("CVINFI", "Infirmary"),
    ("CVWORX", "Workshop"),
    ("CVCOTT", "Cottage"),
    ("CVFLAT", "Flats"),
    ("CVTOWR", "Office Tower"),
    ("CVTERR", "Terrace"),
    ("CVROTU", "Round House"),
    ("CVFARM", "Farmhouse"),
    ("CVCIST", "Cistern"),
    ("CVRUIN", "Ruin"),
    ("CVLAMP", "Street Lamp"),
    ("CVSHOP", "Shops"),
    ("CVHOTL", "Hotel"),
    ("CVCINE", "Picture House"),
    ("CVSTOR", "Warehouse"),
    ("CVFLT2", "Mansions"),
    ("CVTWR2", "Insurance Tower"),
    ("CVSHP2", "Arcade"),
    ("CVHTL2", "Grand Hotel"),
    ("CVSTR2", "Bonded Store"),
    ("CVTER2", "Garden Block"),
    ("HaloStorm", "Halo Storm"),
    ("FurnaceRocket", "Furnace Rocket"),
    ("GrandChorus", "Grand Chorus"),
    ("AegisDome", "Aegis Field"),
    ("SlagPlating", "Slag Plating"),
    ("FarWhisper", "Far Whisper"),
    ("ORE", "Ore"),
    ("GEMS", "Crystal"),
    ("TREE", "Plant"),
    ("ROCK", "Rock"),
    ("LODE", "Ore Lode"),
    ("Averne", "Averne"),
    ("Solhavn", "Solhavn"),
    ("Tirenne", "Tirenne"),
    ("Brightwater", "Brightwater"),
    ("Dravik", "Dravik"),
    ("Morrowgate", "Morrowgate"),
    ("Cinderholt", "Cinderholt"),
    ("Lithe", "Lithe"),
    ("Vesper", "Vesper"),
    ("Umbrel", "Umbrel"),
    ("Neutral", "Neutral"),
    ("Special", "Special"),
];

/// The display name of a type.
pub fn name_of(id: &str) -> &'static str {
    NAMES.iter().find(|n| n.0 == id).map_or("?", |n| n.1)
}

/// The names of the units that speak.
pub fn speakers() -> Vec<String> {
    [INFANTRY, VEHICLES, AIRCRAFT]
        .iter()
        .flat_map(|t| sections(t))
        .filter(|s| !s.starts_with("CV"))
        .collect()
}

/// The superweapons and their icons' names.
pub fn super_icons() -> Vec<(String, String)> {
    sections(SUPERS)
        .into_iter()
        .map(|s| {
            let icon = value(SUPERS, &s, "SidebarImage").unwrap_or_default();
            (s, icon)
        })
        .collect()
}

/// A side's style by its number.
pub fn style_of(side: usize) -> Style {
    style(side)
}

/// The skirmish modes.
pub fn modes_ini() -> String {
    "[Battle]\n1=MODE:Battle,TIP:Battle,FPBATTLE.INI,standard\n[FreeForAll]\n2=MODE:Free,TIP:Free,FPFREE.INI,standard\n[ManBattle]\n[Siege]\n[Unholy]\n[Cooperative]\n".into()
}
