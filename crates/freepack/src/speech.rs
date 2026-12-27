//! The three sides' radio sound, recorded unit replies and a small formant
//! synthesiser for the announcers, combat cries and the Hound.

use crate::audio::{Dice, RATE, balanced, band, commands, crush, echo, level, low};
use glasnost_fmt::pcm::Pcm;

mod recordings;

/// One side's announcement. Its own channel skips the effects volume
/// and master level, so leave space for the unit responding underneath.
// spec: S-0701 claim 35
pub fn announcement(who: &str, i: usize) -> Pcm {
    let words = crate::text::NEWS[i].1;
    balanced(line(words, voice_of(who), i as u32 + 1), 0.14, 0.60)
}

/// The formant synthesiser varies its inflection by order. Recorded
/// replies keep the delivery of the original performance.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Delivery {
    Select,
    Move,
    Attack,
    Order,
    Statement,
}

pub(crate) fn response(unit: &str, action: &str, words: &str, take: usize) -> Pcm {
    let (delivery, hz, bend) = match action {
        "Select" => (Delivery::Select, 1040.0, -0.46),
        "Move" => (Delivery::Move, 730.0, -0.16),
        "Attack" | "SecondaryWeaponAttack" => (Delivery::Attack, 490.0, 0.95),
        _ => (Delivery::Order, 870.0, 0.24),
    };
    let mut v = voice_of(unit);
    let seed = unit
        .bytes()
        .chain(action.bytes())
        .fold(take as u32 + 1, |a, b| {
            a.wrapping_mul(31).wrapping_add(u32::from(b))
        });
    let receiver = match v.path {
        Path::Clear => 1.0,
        Path::Radio => 0.73,
        Path::Many => 1.21,
    };
    let mut out = if let Some(samples) = recordings::take(unit, words) {
        transmit(samples, v.path, seed)
    } else {
        let mut dice = Dice::new(seed);
        v.pitch *= 0.965 + dice.roll() * 0.07;
        v.pace = 0.82 + v.pace * 0.36 + dice.roll() * 0.09;
        render(words, v, seed, delivery)
    };
    // Overlap the receiver click with the first word to answer immediately.
    let click = commands::contact(hz * receiver, bend, seed);
    for (sample, mark) in out.iter_mut().zip(click) {
        *sample += 0.26 * mark;
    }
    balanced(out, 0.17, 0.72)
}

/// Keep the principal voice clear, with the faction's equipment around it.
fn transmit(samples: &[i16], path: Path, seed: u32) -> Vec<f32> {
    let signal: Vec<_> = samples.iter().map(|&s| f32::from(s) / 32768.0).collect();
    let out = match path {
        Path::Clear => band(&signal, 105.0, 7700.0),
        Path::Radio => radio(signal, seed),
        Path::Many => {
            // Two quieter voices drift in and out of tune behind the lead.
            // Vary their delay smoothly to keep consonants in step.
            let mut lead = band(&signal, 85.0, 6800.0);
            let voices = low(&lead, 3000.0);
            lead.resize(lead.len() + (0.030 * RATE) as usize, 0.0);
            for (lag, depth, hz, gain) in [(0.011, 0.003, 1.65, 0.35), (0.023, 0.004, -1.32, 0.28)]
            {
                for (i, sample) in lead.iter_mut().enumerate() {
                    let phase = std::f32::consts::TAU * hz * i as f32 / RATE;
                    let src = i as f32 - RATE * (lag + depth * phase.sin());
                    if src >= 0.0 && src < (voices.len() - 1) as f32 {
                        let k = src as usize;
                        *sample += gain * (voices[k] + (voices[k + 1] - voices[k]) * src.fract());
                    }
                }
            }
            lead
        }
    };
    finish(out)
}

/// A compressed, narrow-band radio and a little carrier noise gated by speech.
fn radio(mut out: Vec<f32>, seed: u32) -> Vec<f32> {
    level(&mut out, 0.9);
    crush(&mut out, 1.85);
    out = band(&out, 240.0, 3900.0);
    let mut d = Dice::new(seed ^ 77);
    let mut gate = 0.0f32;
    for x in &mut out {
        gate = (gate * 0.997).max(x.abs());
        *x += (d.roll() - 0.5) * 0.061 * gate;
    }
    out
}

/// How each word is said.
const SAY: &str = "\
a AH|above AH B AH V|across AH K R AO S|air EH R|all AO L|ally AE L AY|along AH L AO NG|an AE N|and AE N D|angle AE NG G AH L|anvil AE N V IH L|\
arc AA R K|are AA R|armed AA R M D|arms AA R M Z|arr AA R R R|as AE Z|attack AH T AE K|aurelie AO R EH L IY|away AH W EY|back B AE K|barge B AA R JH|\
barrels B AE R AH L Z|base B EY S|bay B EY|beam B IY M|beetle B IY T AH L|begins B IH G IH N Z|behind B IH HH AY N D|belts B EH L T S|big B IH G|bile B AY L|\
bit B IH T|bite B AY T|bloom B L UW M|blow B L OW|boiler B OY L ER|bolt B OW L T|bolts B OW L T S|bombs B AA M Z|boots B UW T S|boss B AO S|both B OW TH|\
break B R EY K|breaker B R EY K ER|bridge B R IH JH|bright B R AY T|bring B R IH NG|bristle B R IH S AH L|broad B R AO D|broke B R OW K|brush B R AH SH|\
build B IH L D|building B IH L D IH NG|bumpy B AH M P IY|burn B ER N|buzzing B AH Z IH NG|calm K AA M|car K AA R|careful K EH R F AH L|carry K AE R IY|\
carrying K AE R IY IH NG|change CH EY N JH|charged CH AA R JH D|choir K W AY ER|chorus K AO R AH S|chugging CH AH G IH NG|clean K L IY N|clear K L IH R|\
climb K L AY M|climbing K L AY M IH NG|coal K OW L|cold K OW L D|coming K AH M IH NG|could K UH D|crack K R AE K|crate K R EY T|crawling K R AO L IH NG|\
creeping K R IY P IH NG|crew K R UW|crown K R AW N|cut K AH T|cutting K AH T IH NG|dark D AA R K|darts D AA R T S|deep D IY P|delivery D IH L IH V ER IY|\
diving D AY V IH NG|do D UW|does D AH Z|dome D OW M|door D AO R|down D AW N|drifting D R IH F T IH NG|drop D R AA P|dropped D R AA P T|drown D R AW N|\
dry D R AY|dust D AH S T|early ER L IY|easy IY Z IY|empty EH M P T IY|every EH V R IY|eyes AY Z|fall F AO L|fallen F AO L AH N|far F AA R|fast F AE S T|\
feast F IY S T|feed F IY D|feet F IY T|ferry F EH R IY|field F IY L D|fight F AY T|fill F IH L|find F AY N D|finding F AY N D IH NG|fine F AY N|fire F AY ER|\
fired F AY ER D|first F ER S T|fixing F IH K S IH NG|flat F L AE T|floats F L OW T S|floor F L AO R|flutter F L AH T ER|focus F OW K AH S|follow F AA L OW|\
for F AO R|foreman F AO R M AH N|forge F AO R JH|found F AW N D|founder F AW N D ER|free F R IY|from F R AH M|full F UH L|furnace F ER N AH S|gate G EY T|\
gets G EH T S|give G IH V|glass G L AE S|gleaner G L IY N ER|gliding G L AY D IH NG|go G OW|going G OW IH NG|good G UH D|grand G R AE N D|graze G R EY Z|\
ground G R AW N D|grow G R OW|grr G ER R R|guard G AA R D|gun G AH N|guns G AH N Z|gyro JH AY R OW|halo HH EY L OW|hammer HH AE M ER|hand HH AE N D|\
hanging HH AE NG IH NG|hard HH AA R D|harvester HH AA R V EH S T ER|has HH AE Z|hat HH AE T|hauler HH AO L ER|hauling HH AO L IH NG|have HH AE V|\
heads HH EH D Z|hear HH IH R|hears HH IH R Z|heat HH IY T|heavy HH EH V IY|here HH IH R|high HH AY|hill HH IH L|hold HH OW L D|holds HH OW L D Z|hole HH OW L|\
honest AA N EH S T|horizon HH AO R AY Z AH N|hot HH AA T|hover HH AA V ER|huff HH AH F F|hum HH AH M|hungry HH AH NG G R IY|i AY|in IH N|inside IH N S AY D|\
iron AY ER N|is IH Z|it IH T|job JH AA B|join JH OY N|keel K IY L|keep K IY P|keeping K IY P IH NG|kite K AY T|knock N AA K|knows N OW Z|lamp L AE M P|\
lamps L AE M P S|land L AE N D|lead L EH D|left L EH F T|legs L EH G Z|lens L EH N Z|let L EH T|lid L IH D|lift L IH F T|light L AY T|like L AY K|line L AY N|\
listen L IH S AH N|listening L IH S AH N IH NG|lit L IH T|load L OW D|loaded L OW D AH D|locks L AA K S|loft L AO F T|long L AO NG|lost L AO S T|lot L AA T|\
low L OW|lower L OW ER|make M EY K|management M AE N IH JH M EH N T|manned M AE N D|many M EH N IY|march M AA R CH|maw M AO|me M IY|meeting M IY T IH NG|\
melt M EH L T|mend M EH N D|mind M AY N D|mine M AY N|money M AH N IY|more M AO R|mother M AH DH ER|moves M UW V Z|moving M UW V IH NG|my M AY|\
myself M AY S EH L F|near N IH R|need N IY D|needle N IY D AH L|needs N IY D Z|new N UW|night N AY T|no N OW|noise N OY Z|not N AA T|nothing N AH TH IH NG|\
now N AW|of AH V|off AO F|oil OY L|on AA N|one W AH N|only OW N L IY|open OW P AH N|opening OW P AH N IH NG|order AO R D ER|ore AO R|our AW ER|ours AW ER Z|\
out AW T|outpost AW T P OW S T|over OW V ER|packing P AE K IH NG|pick P IH K|pipe P AY P|pit P IH T|plans P L AE N Z|plating P L EY T IH NG|plenty P L EH N T IY|\
point P OY N T|post P OW S T|power P AW ER|present P R EH Z AH N T|promoted P R AH M OW T AH D|pull P UH L|punch P AH N CH|push P UH SH|quick K W IH K|\
quiet K W AY AH T|quills K W IH L Z|rain R EY N|ram R AE M|rattler R AE T L ER|ready R EH D IY|repaired R IY P EH R D|ride R AY D|riding R AY D IH NG|\
ring R IH NG|ripe R AY P|rising R AY Z IH NG|rival R AY V AH L|rivet R IH V EH T|road R OW D|rocket R AA K EH T|rolling R OW L IH NG|room R UW M|root R UW T|\
roots R UW T S|rrr R R R R|run R AH N|running R AH N IH NG|rush R AH SH|safe S EY F|sail S EY L|scout S K AW T|sea S IY|see S IY|seed S IY D|seeds S IY D Z|\
set S EH T|shakes SH EY K S|shall SH AE L|she SH IY|shell SH EH L|shield SH IY L D|shock SH AA K|shoot SH UW T|shore SH AO R|side S AY D|sing S IH NG|\
sink S IH NG K|site S AY T|skiff S K IH F|sky S K AY|slag S L AE G|sliding S L AY D IH NG|slow S L OW|slowly S L OW L IY|smell S M EH L|smells S M EH L Z|\
smooth S M UW DH|softly S AO F T L IY|soil S OY L|sold S OW L D|some S AH M|song S AO NG|sour S AW ER|spanner S P AE N ER|spark S P AA R K|\
special S P EH SH AH L|spinning S P IH N IH NG|spire S P AY ER|spit S P IH T|spores S P AO R Z|steady S T EH D IY|steam S T IY M|steps S T EH P S|\
sting S T IH NG|stoker S T OW K ER|storm S T AO R M|strafe S T R EY F|sun S AH N|swallow S W AA L OW|swift S W IH F T|switched S W IH CH T|taken T EY K AH N|\
taking T EY K IH NG|tall T AO L|tank T AE NG K|target T AA R G EH T|teeth T IY TH|that DH AE T|the DH AH|their DH EH R|them DH EH M|things TH IH NG Z|\
this DH IH S|thorns TH AO R N Z|thoughts TH AO T S|through TH R UW|thumper TH AH M P ER|tide T AY D|to T UW|too T UW|tools T UW L Z|tracking T R AE K IH NG|\
tracks T R AE K S|training T R EY N IH NG|troops T R UW P S|try T R AY|tube T UW B|tug T AH G|turning T ER N IH NG|under AH N D ER|unit Y UW N IH T|up AH P|\
us AH S|use Y UW S|vigil V IH JH IH L|wagon W AE G AH N|wakes W EY K S|walking W AO K IH NG|wall W AO L|war W AO R|warden W AO R D AH N|warm W AO R M|\
warning W AO R N IH NG|watch W AA CH|watching W AA CH IH NG|water W AO T ER|way W EY|we W IY|wet W EH T|what W AH T|wheel W IY L|wheels W IY L Z|\
where W EH R|whisper W IH S P ER|who HH UW|will W IH L|wind W IH N D|winding W AY N D IH NG|wings W IH NG Z|with W IH DH|work W ER K|works W ER K S|\
wrong R AO NG|yard Y AA R D|you Y UW|your Y AO R|\
aboard AH B AO R D|afloat AH F L OW T|ahead AH HH EH D|am AE M|approach AH P R OW CH|around AH R AW N D|ashore AH SH AO R|\
at AE T|breeze B R IY Z|bumps B AH M P S|burns B ER N Z|by B AY|can K AE N|clip K L IH P|comes K AH M Z|\
contact K AA N T AE K T|copy K AA P IY|creep K R IY P|dig D IH G|dive D AY V|doors D AO R Z|drag D R AE G|draw D R AO|\
drift D R IH F T|enter EH N T ER|filling F IH L IH NG|flak F L AE K|flare F L EH R|fly F L AY|fold F OW L D|gather G AE DH ER|\
glide G L AY D|her HH ER|home HH OW M|hush HH AH SH|into IH N T UW|just JH AH S T|life L AY F|lights L AY T S|locked L AA K T|\
next N EH K S T|patrol P AH T R OW L|pierce P IH R S|pods P AA D Z|ramp R AE M P|return R IH T ER N|right R AY T|rip R IH P|\
rise R AY Z|rockets R AA K EH T S|roll R OW L|sight S AY T|slide S L AY D|soft S AO F T|speed S P IY D|spin S P IH N|\
standing S T AE N D IH NG|step S T EH P|still S T IH L|strike S T R AY K|sweeping S W IY P IH NG|take T EY K|turn T ER N|\
upward AH P W ER D|view V Y UW|voices V OY S IH Z|wagons W AE G AH N Z|wait W EY T|waits W EY T S|wake W EY K|walls W AO L Z|\
trike T R AY K|whole HH OW L|wide W AY D";

/// The sounds of a line, or the first word the list lacks.
pub fn sounds(line: &str) -> Result<Vec<Vec<&'static str>>, String> {
    line.split_whitespace()
        .map(|w| {
            let w = w.trim_matches(',').to_lowercase();
            SAY.split('|')
                .find_map(|e| {
                    let (k, v) = e.split_once(' ')?;
                    (k == w).then(|| v.split(' ').collect())
                })
                .ok_or(w)
        })
        .collect()
}

/// One target of a sound: three resonances, loudness of voice, breath and
/// hiss, the hiss's middle, and its length in milliseconds.
#[derive(Clone, Copy, Debug)]
struct Shape {
    f: [f32; 3],
    voice: f32,
    breath: f32,
    hiss: f32,
    at: f32,
    ms: f32,
}

const fn vowel(a: f32, b: f32, c: f32, ms: f32) -> Shape {
    Shape {
        f: [a, b, c],
        voice: 1.0,
        breath: 0.0,
        hiss: 0.0,
        at: 0.0,
        ms,
    }
}
const fn soft(a: f32, b: f32, c: f32, voice: f32, ms: f32) -> Shape {
    Shape {
        f: [a, b, c],
        voice,
        breath: 0.0,
        hiss: 0.0,
        at: 0.0,
        ms,
    }
}
const fn hiss(b: f32, voice: f32, hiss: f32, at: f32, ms: f32) -> Shape {
    Shape {
        f: [300.0, b, 2500.0],
        voice,
        breath: 0.0,
        hiss,
        at,
        ms,
    }
}

/// The shapes of a sound. The resonances are round textbook values for an
/// adult voice.
fn shapes(p: &str) -> Vec<Shape> {
    let stop = |b: f32, voice: f32, at: f32, burst: f32| {
        vec![
            Shape {
                f: [220.0, b, 2500.0],
                voice: 0.16 * voice,
                breath: 0.0,
                hiss: 0.0,
                at,
                ms: 52.0,
            },
            Shape {
                f: [320.0, b, 2500.0],
                voice: 0.35 * voice,
                breath: 0.3 * (1.0 - voice),
                hiss: burst,
                at,
                ms: if voice > 0.0 { 14.0 } else { 34.0 },
            },
        ]
    };
    match p {
        "IY" => vec![vowel(280.0, 2250.0, 2950.0, 120.0)],
        "IH" => vec![vowel(400.0, 1950.0, 2550.0, 80.0)],
        "EH" => vec![vowel(550.0, 1800.0, 2500.0, 95.0)],
        "AE" => vec![vowel(680.0, 1700.0, 2450.0, 125.0)],
        "AA" => vec![vowel(730.0, 1120.0, 2450.0, 125.0)],
        "AO" => vec![vowel(560.0, 860.0, 2420.0, 125.0)],
        "UH" => vec![vowel(440.0, 1050.0, 2250.0, 80.0)],
        "UW" => vec![vowel(310.0, 900.0, 2250.0, 115.0)],
        "AH" => vec![vowel(600.0, 1220.0, 2400.0, 75.0)],
        "ER" => vec![vowel(480.0, 1350.0, 1700.0, 115.0)],
        "EY" => vec![
            vowel(500.0, 1850.0, 2500.0, 75.0),
            vowel(320.0, 2200.0, 2800.0, 75.0),
        ],
        "AY" => vec![
            vowel(720.0, 1200.0, 2450.0, 95.0),
            vowel(350.0, 2100.0, 2700.0, 75.0),
        ],
        "OY" => vec![
            vowel(540.0, 880.0, 2400.0, 90.0),
            vowel(350.0, 2050.0, 2600.0, 80.0),
        ],
        "OW" => vec![
            vowel(520.0, 950.0, 2350.0, 80.0),
            vowel(340.0, 820.0, 2300.0, 70.0),
        ],
        "AW" => vec![
            vowel(720.0, 1250.0, 2450.0, 95.0),
            vowel(380.0, 900.0, 2300.0, 75.0),
        ],
        "R" => vec![soft(340.0, 1150.0, 1550.0, 0.75, 62.0)],
        "L" => vec![soft(350.0, 1100.0, 2650.0, 0.70, 62.0)],
        "W" => vec![soft(300.0, 680.0, 2200.0, 0.70, 60.0)],
        "Y" => vec![soft(280.0, 2200.0, 2900.0, 0.70, 50.0)],
        "M" => vec![soft(250.0, 1000.0, 2200.0, 0.42, 72.0)],
        "N" => vec![soft(250.0, 1550.0, 2450.0, 0.42, 66.0)],
        "NG" => vec![soft(260.0, 1950.0, 2350.0, 0.42, 80.0)],
        "HH" => vec![Shape {
            f: [500.0, 1500.0, 2500.0],
            voice: 0.0,
            breath: 0.55,
            hiss: 0.0,
            at: 0.0,
            ms: 58.0,
        }],
        "S" => vec![hiss(1750.0, 0.0, 0.42, 5600.0, 95.0)],
        "Z" => vec![hiss(1750.0, 0.40, 0.26, 5400.0, 78.0)],
        "SH" => vec![hiss(1900.0, 0.0, 0.50, 2900.0, 95.0)],
        "F" => vec![hiss(1100.0, 0.0, 0.20, 4200.0, 80.0)],
        "V" => vec![hiss(1100.0, 0.50, 0.08, 4000.0, 58.0)],
        "TH" => vec![hiss(1400.0, 0.0, 0.18, 4900.0, 74.0)],
        "DH" => vec![hiss(1400.0, 0.50, 0.07, 4600.0, 46.0)],
        "P" => stop(900.0, 0.0, 1100.0, 0.40),
        "B" => stop(900.0, 1.0, 1000.0, 0.22),
        "T" => stop(1800.0, 0.0, 4300.0, 0.55),
        "D" => stop(1800.0, 1.0, 3900.0, 0.30),
        "K" => stop(1900.0, 0.0, 2200.0, 0.55),
        "G" => stop(1900.0, 1.0, 2000.0, 0.30),
        "CH" => {
            let mut v = stop(1800.0, 0.0, 3400.0, 0.5);
            v.push(hiss(1900.0, 0.0, 0.50, 3000.0, 62.0));
            v
        }
        "JH" => {
            let mut v = stop(1800.0, 1.0, 3200.0, 0.3);
            v.push(hiss(1900.0, 0.35, 0.32, 2900.0, 52.0));
            v
        }
        _ => vec![soft(300.0, 1200.0, 2400.0, 0.0, 60.0)],
    }
}

/// How a voice sounds.
#[derive(Clone, Copy, Debug)]
pub struct Voice {
    /// The pitch in hertz.
    pub pitch: f32,
    /// The scale of the resonances: above 1 a smaller head.
    pub size: f32,
    /// The speed of speech.
    pub pace: f32,
    /// How far the pitch moves over a line.
    pub swing: f32,
    /// How breathy it is, 0 to 1.
    pub breath: f32,
    /// How rough it is, 0 to 1.
    pub rough: f32,
    /// What the line is sent through.
    pub path: Path,
}

/// What a line is sent through.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Path {
    /// A clean link in a bright room.
    Clear,
    /// A worn radio.
    Radio,
    /// Several throats at once in a cavern.
    Many,
}

/// The voice of a unit, or of a side's announcer for `N` and the side's
/// letters.
pub fn voice_of(id: &str) -> Voice {
    // A stable draw from the name.
    let k = id
        .bytes()
        .fold(17u32, |a, b| a.wrapping_mul(31).wrapping_add(u32::from(b)));
    let d = |n: u32| ((k >> n) % 97) as f32 / 96.0;
    let mut v = if id.contains("ME") && !id.starts_with("VC") {
        let light = k % 2 == 0;
        Voice {
            pitch: if light {
                185.0 + 30.0 * d(3)
            } else {
                112.0 + 22.0 * d(3)
            },
            size: if light { 1.15 } else { 1.02 },
            pace: 1.06,
            swing: 0.22,
            breath: 0.08,
            rough: 0.0,
            path: Path::Clear,
        }
    } else if id.contains("KI") {
        Voice {
            pitch: 82.0 + 24.0 * d(3),
            size: 0.90 + 0.06 * d(5),
            pace: 1.0,
            swing: 0.14,
            breath: 0.05,
            rough: 0.35,
            path: Path::Radio,
        }
    } else {
        Voice {
            pitch: 132.0 + 60.0 * d(3),
            size: 1.05 + 0.12 * d(5),
            pace: 0.86,
            swing: 0.08,
            breath: 0.45,
            rough: 0.0,
            path: Path::Many,
        }
    };
    match id {
        "MEAUREL" => (v.pitch, v.size, v.swing) = (205.0, 1.17, 0.30),
        "KIFOREM" => (v.pitch, v.size, v.rough) = (70.0, 0.86, 0.5),
        "VCCANTOR" => (v.pitch, v.size, v.pace) = (176.0, 1.14, 0.78),
        "VCBEHEM" | "VCKRAKEN" | "VCSNAIL" => (v.pitch, v.size, v.pace) = (64.0, 0.78, 0.74),
        "VCHOUND" => (v.pitch, v.size, v.rough) = (74.0, 0.95, 0.9),
        "VCWASP" | "VCMOTH" => (v.pitch, v.size) = (215.0, 1.25),
        "NME" => (v.pitch, v.size, v.pace, v.swing) = (178.0, 1.14, 1.0, 0.18),
        "NKI" => (v.pitch, v.size, v.pace) = (96.0, 0.94, 1.0),
        "NVC" => (v.pitch, v.size, v.pace) = (150.0, 1.08, 0.88),
        _ => {}
    }
    v
}

/// One resonator.
#[derive(Clone, Copy, Default)]
struct Bell {
    y1: f32,
    y2: f32,
}

impl Bell {
    fn run(&mut self, x: f32, f: f32, width: f32) -> f32 {
        let r = (-std::f32::consts::PI * width / RATE).exp();
        let c = 2.0 * r * (std::f32::consts::TAU * f.min(RATE * 0.46) / RATE).cos();
        let y = (1.0 - c + r * r) * x + c * self.y1 - r * r * self.y2;
        self.y2 = self.y1;
        self.y1 = y;
        y
    }
}

/// One throat saying a line.
fn throat(line: &str, v: Voice, seed: u32, delivery: Delivery) -> Vec<f32> {
    let words = sounds(line).expect("every word in the pack has a pronunciation");
    let reply = delivery != Delivery::Statement;
    // The targets with their lengths in seconds.
    let mut steps: Vec<(Shape, f32)> = Vec::new();
    let n = words.len();
    let rest = Shape {
        f: [500.0, 1500.0, 2500.0],
        voice: 0.0,
        breath: 0.0,
        hiss: 0.0,
        at: 3000.0,
        ms: 0.0,
    };
    steps.push((rest, if reply { 0.015 } else { 0.03 }));
    let stretch = if reply { 1.10 } else { 1.35 };
    for (i, (w, word)) in words.iter().zip(line.split_whitespace()).enumerate() {
        let small = ["the", "a", "to", "of", "and", "is", "are"].contains(&word);
        for (j, p) in w.iter().enumerate() {
            for s in shapes(p) {
                let last = i + 1 == n && j + 2 >= w.len();
                let k = if small { 0.72 } else { 1.0 } * if last { stretch } else { 1.0 };
                let mut s = s;
                if s.hiss > 0.0 && j == 0 {
                    s.hiss *= 1.1;
                }
                steps.push((s, s.ms * k / (1000.0 * v.pace)));
            }
        }
    }
    // A unit has only one response slot. Fit long answers to it by
    // shortening the phonemes together, retaining the final consonant.
    // spec: S-0701 claim 16
    if reply {
        let span: f32 = steps.iter().map(|s| s.1).sum();
        let limit = if delivery == Delivery::Select {
            0.67
        } else {
            0.78
        };
        let scale = (limit / span).min(1.0);
        for (_, duration) in &mut steps {
            *duration *= scale;
        }
    }
    steps.push((rest, 0.045));
    let total: f32 = steps.iter().map(|s| s.1).sum();
    let mut dice = Dice::new(seed);
    let (mut out, mut t0) = (Vec::new(), 0.0f32);
    let mut bells = [Bell::default(); 4];
    let mut hisses = [Bell::default(); 2];
    let (mut phase, mut now, mut jitter, mut cycle) = (0.0f32, rest, 0.0f32, 0.0f32);
    for (s, secs) in &steps {
        let count = (secs * RATE) as usize;
        for i in 0..count {
            // Targets are reached over some 25 ms, a burst at once.
            let quick: f32 = if s.hiss > 0.3 && s.ms < 40.0 {
                0.03
            } else {
                0.0042
            };
            for q in 0..3 {
                now.f[q] += (s.f[q] - now.f[q]) * 0.0030;
            }
            now.voice += (s.voice - now.voice) * 0.0048;
            now.breath += (s.breath - now.breath) * 0.006;
            now.hiss += (s.hiss - now.hiss) * quick.max(0.007);
            now.at += (s.at - now.at) * 0.02;
            let t = (t0 + i as f32 / RATE) / total;
            let arc = (t * 5.2).sin();
            let contour = match delivery {
                Delivery::Select => 0.38 * arc - 0.12 + 1.25 * t * t,
                Delivery::Move => 0.52 * arc + 0.19 - 0.53 * t,
                Delivery::Attack => 0.55 * arc + 0.83 - 1.44 * t,
                Delivery::Order => 0.31 * arc + 0.52 - t,
                Delivery::Statement => 0.45 * arc + 0.42 - 0.95 * t,
            };
            let tune = 1.0 + v.swing * contour;
            let f0 = v.pitch * tune * (1.0 + jitter);
            phase += f0 / RATE;
            if phase >= 1.0 {
                phase -= 1.0;
                jitter = (dice.roll() - 0.5) * (0.02 + 0.16 * v.rough);
                cycle = 1.0 - cycle;
            }
            // A rounded glottal pulse with a sharp close.
            let open = 0.62;
            let pulse = if phase < open {
                let p = phase / open;
                p * p * (3.0 - 2.0 * p) - 0.4
            } else {
                -0.4 - 0.35 * (1.0 - (phase - open) / (1.0 - open)).powi(3)
            };
            let growl = 1.0 - v.rough * 0.55 * cycle;
            let white = dice.roll() * 2.0 - 1.0;
            let x = pulse * now.voice * growl * (1.0 - 0.5 * v.breath)
                + white * (0.35 * now.breath + 0.20 * v.breath * now.voice);
            let mut y = bells[0].run(x, now.f[0] * v.size, 80.0) * 1.0;
            y += bells[1].run(x, now.f[1] * v.size, 100.0) * 0.85;
            y += bells[2].run(x, now.f[2] * v.size, 150.0) * 0.55;
            y += bells[3].run(x, 3500.0 * v.size, 260.0) * 0.30;
            let h = hisses[0].run(white * now.hiss, now.at, 1300.0)
                + hisses[1].run(white * now.hiss, now.at * 1.35, 1800.0) * 0.5;
            let stress = if delivery == Delivery::Attack {
                1.30 - 0.52 * t
            } else {
                1.0
            };
            out.push((y * 1.6 + h * 1.1) * stress);
        }
        t0 += secs;
    }
    out
}

/// A line in a voice.
pub fn line(text: &str, v: Voice, seed: u32) -> Vec<f32> {
    render(text, v, seed, Delivery::Statement)
}

fn render(text: &str, v: Voice, seed: u32, delivery: Delivery) -> Vec<f32> {
    let mut out = throat(text, v, seed, delivery);
    match v.path {
        Path::Clear => {
            out = band(&out, 130.0, 7200.0);
            echo(&mut out, 0.012, 0.13, 0.19);
        }
        Path::Radio => out = radio(out, seed),
        Path::Many => {
            for (k, (p, z, late)) in [(0.5, 0.98, 0.013), (1.51, 1.06, 0.022), (1.02, 1.02, 0.009)]
                .into_iter()
                .enumerate()
            {
                let w = Voice {
                    pitch: v.pitch * p,
                    size: v.size * z,
                    breath: (v.breath + 0.2).min(1.0),
                    ..v
                };
                // Keep the ensemble below the lead consonants.
                let o = low(
                    &throat(text, w, seed.wrapping_add(k as u32 * 7 + 1), delivery),
                    2500.0,
                );
                let d = (late * RATE) as usize;
                if out.len() < o.len() + d {
                    out.resize(o.len() + d, 0.0);
                }
                for (i, s) in o.iter().enumerate() {
                    out[i + d] += s * [0.44, 0.23, 0.37][k];
                }
            }
            // Remove the combined voices' DC bias before measuring their level.
            out = band(&out, 95.0, 5200.0);
            echo(&mut out, 0.021, 0.26, 0.28);
        }
    }
    finish(out)
}

fn finish(mut out: Vec<f32>) -> Vec<f32> {
    for (i, sample) in out
        .iter_mut()
        .rev()
        .take((RATE * 0.03) as usize)
        .enumerate()
    {
        *sample *= (i as f32 / (RATE * 0.03)).powi(2);
    }
    level(&mut out, 0.92);
    out
}
