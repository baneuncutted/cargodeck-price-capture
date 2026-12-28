use crate::i18n::{t, tf, Lang};
use crate::telemetry::{StopVisitTracker, TelemetryContract, TelemetryState, BARE_BODIES};
use once_cell::sync::Lazy;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

const fn hex_rgb(rgb: u32) -> (u8, u8, u8) {
    (((rgb >> 16) & 0xFF) as u8, ((rgb >> 8) & 0xFF) as u8, (rgb & 0xFF) as u8)
}

static LOC_CLEAN_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"[^a-z0-9]+").expect("static regex"));
static LOC_SFX_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)\b(?:tdd|cbd|admin|terminal|trade|office|division|galleria|plaza)\b")
        .expect("static regex")
});
static GRIM_ALIAS_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)green\s+imperial\s+housing\s+exchange").expect("static regex")
});
static LOC_PAREN_SYS_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)\((stanton|pyro|nyx)\)").expect("static regex"));
static LOC_PAREN_SUFFIX_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"\s*\([^)]*\)").expect("static regex"));

static CLEAN_ITEM_PAREN_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)\s*\([^)]*\)\s*$").expect("static regex"));
static INLINE_CRATE_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)\(([^)]*(?:\d+\s*[×x*]\s*\d+|\bSCU\b)[^)]*)\)").expect("static regex")
});
static CRATE_SCU_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)\bSCU\b").expect("static regex"));
static CRATE_SPLIT_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"\s*\+\s*").expect("static regex"));
static CRATE_PAIR_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)^(\d+)\s*[×x*]\s*(\d+)$").expect("static regex"));
static COMM_ORE_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)\s*\((?:ore|raw)\)\s*$").expect("static regex"));
static COMM_SIZE_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)\s*-\s*size\s*\d+$").expect("static regex"));
static SHOP_PAREN_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"\s*\([^)]*\)").expect("static regex"));
static SHOP_SFX_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)\s+(?:tdd|admin|trade\s*&?\s*dev.*|cargo\s+center|galleria)\b")
        .expect("static regex")
});
static WS_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"\s+").expect("static regex"));
static RR_JP_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)\brr[\s_]+jp[\s_]+(stanton|pyro|nyx|terra)[\s_-]*(stanton|pyro|nyx|terra)\b")
        .expect("static regex")
});
static SYS_GW_STRIP_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r"(?i)\b(?:(?:stanton|pyro|nyx)(?:\s*[-/]\s*(?:stanton|pyro|nyx))?[\s-]*(?:gateway|jump[\s-]*point)|(?:gateway|jump[\s-]*point)\s*[-:/]\s*(?:stanton|pyro|nyx)(?:\s*[-/]\s*(?:stanton|pyro|nyx))?)\b",
    )
    .expect("static regex")
});
static SYS_STANTON_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"\bstanton\b").expect("static regex"));
static SYS_PYRO_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"\bpyro\b").expect("static regex"));
static SYS_NYX_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"\bnyx\b").expect("static regex"));

static CONTRACT_DEST_TO_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i).*?\bto\s+([A-Z0-9][^\n\r.;!?]{2,56})").expect("static regex")
});
static CONTRACT_DEST_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i).*?\b(?:to|at|from|in|near|above)\s+([A-Z0-9][^\n\r.;!?]{2,56})")
        .expect("static regex")
});
static CONTRACT_LEAF_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)(?:\s+(?:on|near|at|in|around|above)\s+|,\s*)").expect("static regex")
});
static CONTRACT_PROG_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"\s*\(\s*\d+\s*/\s*\d+[^)]*\)\s*$").expect("static regex"));
// Captures the verb after "and " instead of using lookahead (not supported by Rust regex);
// the splitter preserves group 1 at the start of the following clause.
static CONTRACT_SPLIT_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r"(?i)\s*(?:[.;!?]+\s+|\band\s+then\s+|\bthen\s+|\band\s+(deliver|drop\s*off|unload|sell|collect|pick\s*up|retrieve|load))",
    )
    .expect("static regex")
});
static CONTRACT_LOAD_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r"(?i)\b(?:collect|pick\s*up|retrieve|load|gather|fetch|abholen|laden|einsammeln|récup)\b",
    )
    .expect("static regex")
});
static CONTRACT_DELIV_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)\b(?:deliver|drop\s*off|unload|sell|abgeben|liefern|entladen|livrer)\b")
        .expect("static regex")
});

static SC_SURFACE_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r"(?i)\b(mining|outpost|farm|facility|depot|bunker|shelter|settlement|salvage|scrapyard|research|shubin|rayari|brio|reclamation|scrap|mine|sm[o0]-\d|hdms|lorville|area\s*18|new\s+babbage|orison|levski|ashland|rustville|shepherd|bueno|chawla|jackson|sacren|sunset|golden\s+riviera|bloodshot|last\s+landings|picker'?s|gray\s+gardens|canard|dunboro|rappel|zephyr|fallow\s+field|arid\s+reach|windfall|frostbite|astor|kabir|kinder|ostler|prophet|rough\s+landing|scarper|seer|stag'?s\s+rut|yang|blackrock|bullock|carver|frigid|goner|narena|the\s+yard|wreck\s+site)\b",
    )
    .expect("static regex")
});
static SC_STATION_LOC_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r"(?i)\b(station|jump\s*point|lagrange\s*point|gateway|rest\s*stop|port\s+tressler|port\s+olisar|tressler|seraphim|everus|baijini|grim\s*hex|ruin|checkmate|orbituary|patch\s*city|starlight|gaslight|dudley|endgame|rod'?s|megumi|rat'?s\s*nest|cru-l\d|hur-l\d|arc-l\d|mic-l\d)\b",
    )
    .expect("static regex")
});
static SC_AUTOLOAD_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r"(?i)\b(station|point|gateway|rest\s*stop|port\s+tressler|port\s+olisar|tressler|seraphim|everus|baijini|grim\s*hex|levski|area\s*18|lorville|new\s+babbage|orison|ruin\s+station|checkmate|orbituary|patch\s*city|starlight|gaslight|dudley|endgame|rod'?s|megumi|rat'?s\s*nest|cru-l\d|hur-l\d|arc-l\d|mic-l\d|tdd|admin|hangar)\b",
    )
    .expect("static regex")
});
static SC_NO_AUTOLOAD_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r"(?i)\b(mining|outpost|salvage|scrapyard|farm|hydroponics|research|depot|bunker|shelter|aid\s+shelter|settlement|breakers|reclamation|sm[o0]-\d|hdms-|shubin|arccorp\s+mining|rayari|hickes|deakins|kudre|bountiful|gallete|terra\s+mills|picker'?s|ashland|sacren|shepherd|bueno|canard|jackson'?s|seers|chawla|sunset|rustville)\b",
    )
    .expect("static regex")
});

const SC_MOONS_LIST: &[(&str, (&str, &str, &str))] = &[
    ("arial", ("Stanton", "Hurston", "Arial")),
    ("aberdeen", ("Stanton", "Hurston", "Aberdeen")),
    ("magda", ("Stanton", "Hurston", "Magda")),
    ("ita", ("Stanton", "Hurston", "Ita")),
    ("cellin", ("Stanton", "Crusader", "Cellin")),
    ("daymar", ("Stanton", "Crusader", "Daymar")),
    ("yela", ("Stanton", "Crusader", "Yela")),
    ("lyria", ("Stanton", "ArcCorp", "Lyria")),
    ("wala", ("Stanton", "ArcCorp", "Wala")),
    ("calliope", ("Stanton", "microTech", "Calliope")),
    ("clio", ("Stanton", "microTech", "Clio")),
    ("euterpe", ("Stanton", "microTech", "Euterpe")),
    ("ignis", ("Pyro", "Pyro V", "Ignis")),
    ("vatra", ("Pyro", "Pyro V", "Vatra")),
    ("adir", ("Pyro", "Pyro V", "Adir")),
    ("fairo", ("Pyro", "Pyro V", "Fairo")),
    ("fuego", ("Pyro", "Pyro V", "Fuego")),
    ("vuur", ("Pyro", "Pyro V", "Vuur")),
];

static SC_MOONS: Lazy<HashMap<&'static str, (&'static str, &'static str, &'static str)>> =
    Lazy::new(|| SC_MOONS_LIST.iter().copied().collect());

static SC_MOON_RE: Lazy<Regex> = Lazy::new(|| {
    let alts: Vec<&str> = SC_MOONS_LIST.iter().map(|(k, _)| *k).collect();
    Regex::new(&format!(r"(?i)\b({})\b", alts.join("|"))).expect("static regex")
});

// Ordered deliberately: specific Crusader mining outposts before "arccorp",
// and longer Roman numerals (Pyro VI..II, Nyx III..II) before Pyro I / Nyx I.
const SC_PLACES: &[(&str, &str, &str)] = &[
    ("arccorp mining area 141", "Stanton", "Crusader"),
    ("arccorp mining area 157", "Stanton", "Crusader"),
    ("hurston", "Stanton", "Hurston"),
    ("lorville", "Stanton", "Hurston"),
    ("everus", "Stanton", "Hurston"),
    ("hdms", "Stanton", "Hurston"),
    ("hur-l", "Stanton", "Hurston"),
    ("crusader", "Stanton", "Crusader"),
    ("orison", "Stanton", "Crusader"),
    ("seraphim", "Stanton", "Crusader"),
    ("grim hex", "Stanton", "Crusader"),
    ("grimhex", "Stanton", "Crusader"),
    ("cru-l", "Stanton", "Crusader"),
    ("kareah", "Stanton", "Crusader"),
    ("arccorp", "Stanton", "ArcCorp"),
    ("area18", "Stanton", "ArcCorp"),
    ("area 18", "Stanton", "ArcCorp"),
    ("baijini", "Stanton", "ArcCorp"),
    ("arc-l", "Stanton", "ArcCorp"),
    ("microtech", "Stanton", "microTech"),
    ("new babbage", "Stanton", "microTech"),
    ("tressler", "Stanton", "microTech"),
    ("mic-l", "Stanton", "microTech"),
    ("terminus", "Pyro", "Terminus"),
    ("pyro vi", "Pyro", "Terminus"),
    ("pyro 6", "Pyro", "Terminus"),
    ("ruin station", "Pyro", "Terminus"),
    ("endgame", "Pyro", "Terminus"),
    ("last landings", "Pyro", "Terminus"),
    ("bloodshot", "Pyro", "Terminus"),
    ("bloom", "Pyro", "Bloom"),
    ("pyro iii", "Pyro", "Bloom"),
    ("pyro 3", "Pyro", "Bloom"),
    ("orbituary", "Pyro", "Bloom"),
    ("shepherd", "Pyro", "Bloom"),
    ("bueno ravine", "Pyro", "Bloom"),
    ("golden riviera", "Pyro", "Bloom"),
    ("monox", "Pyro", "Monox"),
    ("pyro ii", "Pyro", "Monox"),
    ("pyro 2", "Pyro", "Monox"),
    ("checkmate", "Pyro", "Monox"),
    ("jackson", "Pyro", "Monox"),
    ("sunset mesa", "Pyro", "Monox"),
    ("pyro iv", "Pyro", "Pyro IV"),
    ("pyro 4", "Pyro", "Pyro IV"),
    ("chawla", "Pyro", "Pyro IV"),
    ("sacren", "Pyro", "Pyro IV"),
    ("pyro v", "Pyro", "Pyro V"),
    ("pyro 5", "Pyro", "Pyro V"),
    ("ashland", "Pyro", "Pyro V"),
    ("gaslight", "Pyro", "Pyro V"),
    ("rod's fuel", "Pyro", "Pyro V"),
    ("rods fuel", "Pyro", "Pyro V"),
    ("rat's nest", "Pyro", "Pyro V"),
    ("rats nest", "Pyro", "Pyro V"),
    ("pyro i", "Pyro", "Pyro I"),
    ("pyro 1", "Pyro", "Pyro I"),
    ("rustville", "Pyro", "Pyro I"),
    ("gray gardens", "Pyro", "Pyro I"),
    ("patch city", "Pyro", ""),
    ("dudley", "Pyro", ""),
    ("starlight service", "Pyro", ""),
    ("megumi", "Pyro", ""),
    ("delamar", "Nyx", "Delamar"),
    ("levski", "Nyx", "Delamar"),
    ("nyx iii", "Nyx", "Nyx III"),
    ("nyx 3", "Nyx", "Nyx III"),
    ("nyx ii", "Nyx", "Nyx II"),
    ("nyx 2", "Nyx", "Nyx II"),
    ("nyx i", "Nyx", "Nyx I"),
    ("nyx 1", "Nyx", "Nyx I"),
    ("people's service", "Nyx", ""),
    ("peoples service", "Nyx", ""),
];

// Permanent 1:1 commodity industry colors matching sccargodeck.com, Windows and Linux (122 entries).
const COMMODITY_HEX_LIST: &[(&str, (u8, u8, u8))] = &[
    ("medical supplies", hex_rgb(0xdf626e)),
    ("lifecure medsticks", hex_rgb(0xcf5b8f)),
    ("stims", hex_rgb(0xe37b54)),
    ("detatrine", hex_rgb(0xb86cc4)),
    ("dcsr2", hex_rgb(0xc97488)),
    ("thermalfoam", hex_rgb(0x49b4c4)),
    ("compboard", hex_rgb(0x58a4b0)),
    ("audio-visual equipment", hex_rgb(0x6594c7)),
    ("audio visual equipment", hex_rgb(0x6594c7)),
    ("consumer goods", hex_rgb(0x7299bf)),
    ("bioplastic", hex_rgb(0x68b59a)),
    ("dynaflex", hex_rgb(0x5da68a)),
    ("omnapoxy", hex_rgb(0xc79458)),
    ("carbon-silk", hex_rgb(0x7c8ea6)),
    ("diamond laminate", hex_rgb(0x75b5d9)),
    ("hexapolymesh coating", hex_rgb(0x5e9eb8)),
    ("construction materials", hex_rgb(0x6d8ea8)),
    ("recycled material composite", hex_rgb(0xd89648)),
    ("neograph", hex_rgb(0x74869c)),
    ("gold", hex_rgb(0xe2b444)),
    ("laranite", hex_rgb(0xd98245)),
    ("agricium", hex_rgb(0x7ea84c)),
    ("titanium", hex_rgb(0x8fa6bc)),
    ("aluminum", hex_rgb(0xadb8c4)),
    ("aluminium", hex_rgb(0xadb8c4)),
    ("tungsten", hex_rgb(0x828ea1)),
    ("copper", hex_rgb(0xcf7b52)),
    ("iron", hex_rgb(0xa87665)),
    ("steel", hex_rgb(0x7892ad)),
    ("tin", hex_rgb(0x8cb8b2)),
    ("cobalt", hex_rgb(0x5e89c7)),
    ("mercury", hex_rgb(0x9ea2c2)),
    ("silicon", hex_rgb(0x9ca298)),
    ("carbon", hex_rgb(0x798594)),
    ("potassium", hex_rgb(0xc49464)),
    ("atlasium", hex_rgb(0x6d98c2)),
    ("dymantium", hex_rgb(0x9685bf)),
    ("lindinium", hex_rgb(0xb5856c)),
    ("savrilium", hex_rgb(0xc27d57)),
    ("stileron", hex_rgb(0x8295c4)),
    ("riccite", hex_rgb(0xc78e52)),
    ("partillium", hex_rgb(0x9d82c7)),
    ("torite", hex_rgb(0xa38c6d)),
    ("ouratite", hex_rgb(0xb08f5c)),
    ("aslarite", hex_rgb(0x7e9cb0)),
    ("sadaryx", hex_rgb(0xb57489)),
    ("elespo", hex_rgb(0x7ea39b)),
    ("jaclium", hex_rgb(0xc2865e)),
    ("saldynium", hex_rgb(0x6fa6c7)),
    ("beryl", hex_rgb(0x46b582)),
    ("beryllium", hex_rgb(0x46b582)),
    ("diamond", hex_rgb(0x7cc6e0)),
    ("quartz", hex_rgb(0xc4a8d4)),
    ("corundum", hex_rgb(0xd46a72)),
    ("quantainium", hex_rgb(0xe69138)),
    ("bexalite", hex_rgb(0xd66b56)),
    ("taranite", hex_rgb(0x5fb5a8)),
    ("hephaestanite", hex_rgb(0xdb7d3b)),
    ("borase", hex_rgb(0x60a8c7)),
    ("hadanite", hex_rgb(0xb86ec2)),
    ("aphorite", hex_rgb(0x5bb37e)),
    ("dolivine", hex_rgb(0x88b354)),
    ("janalite", hex_rgb(0x4fb0c9)),
    ("feynmaline", hex_rgb(0x7aa8d4)),
    ("glacosite", hex_rgb(0x79c2cf)),
    ("beradom", hex_rgb(0xb8945e)),
    ("marok gem", hex_rgb(0xc47498)),
    ("carinite", hex_rgb(0x58a8c7)),
    ("inert materials", hex_rgb(0x88919c)),
    ("hydrogen", hex_rgb(0x5ca8db)),
    ("hydrogen fuel", hex_rgb(0x4e98cc)),
    ("quantum fuel", hex_rgb(0x57b8c9)),
    ("nitrogen", hex_rgb(0x6e90d4)),
    ("helium", hex_rgb(0x70c2bc)),
    ("argon", hex_rgb(0x7e90cc)),
    ("methane", hex_rgb(0x6ca88a)),
    ("ammonia", hex_rgb(0x56b59b)),
    ("chlorine", hex_rgb(0x9cb84f)),
    ("fluorine", hex_rgb(0xc2be4a)),
    ("iodine", hex_rgb(0xa870b8)),
    ("astatine", hex_rgb(0x8d7dc9)),
    ("tritium", hex_rgb(0x53b8a6)),
    ("pressurized ice", hex_rgb(0x8ecae0)),
    ("processed food", hex_rgb(0x73b868)),
    ("fresh food", hex_rgb(0x5cb86a)),
    ("human food bars", hex_rgb(0x94b362)),
    ("agricultural supplies", hex_rgb(0x50ab72)),
    ("ck13-gid seed blend", hex_rgb(0x6bb364)),
    ("distilled spirits", hex_rgb(0xb37352)),
    ("sunset berries", hex_rgb(0xd66b78)),
    ("golden medmon", hex_rgb(0xd9a94c)),
    ("pitambu", hex_rgb(0xd49844)),
    ("prota", hex_rgb(0x82ad5e)),
    ("degnous root", hex_rgb(0xa8875a)),
    ("heart of the woods", hex_rgb(0x5b9e6d)),
    ("revenant pod", hex_rgb(0x8d9c56)),
    ("revenant tree pollen", hex_rgb(0xb8ad54)),
    ("organics", hex_rgb(0x6aa368)),
    ("osoian hides", hex_rgb(0xad8563)),
    ("kopion horn", hex_rgb(0xa89d76)),
    ("ranta dung", hex_rgb(0x917d5c)),
    ("widow", hex_rgb(0xb464cf)),
    ("slam", hex_rgb(0xe05e7c)),
    ("neon", hex_rgb(0x45c4b0)),
    ("e'tam", hex_rgb(0xcca443)),
    ("etam", hex_rgb(0xcca443)),
    ("maze", hex_rgb(0xd4729f)),
    ("altruciatoxin", hex_rgb(0x88b84a)),
    ("gasping weevil eggs", hex_rgb(0xcc7d62)),
    ("amioshi plague", hex_rgb(0xb86678)),
    ("xa'pyen", hex_rgb(0x9b72c9)),
    ("glow", hex_rgb(0x7ec45a)),
    ("freeze", hex_rgb(0x66b2d6)),
    ("scrap", hex_rgb(0x968878)),
    ("waste", hex_rgb(0x7f8c68)),
    ("ship ammunition", hex_rgb(0xc98b44)),
    ("ship decoy countermeasures", hex_rgb(0x6c8db8)),
    ("ship noise countermeasures", hex_rgb(0x7f8eb8)),
    ("luminalia gift", hex_rgb(0xd46a6a)),
    ("party favors", hex_rgb(0xd484b0)),
    ("souvenirs", hex_rgb(0xc99b5d)),
    ("year of the rat envelope", hex_rgb(0xd6635c)),
];

static COMMODITY_HEX: Lazy<HashMap<&'static str, (u8, u8, u8)>> =
    Lazy::new(|| COMMODITY_HEX_LIST.iter().copied().collect());

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct NavPlan {
    pub cur_sys: String,
    pub cur_planet: String,
    pub cur_node: String,
    pub cur_place: String,
    pub cur_auto_load: bool,
    pub dst_sys: String,
    pub dst_name: String,
    pub dst_planet: String,
    pub dst_moon: String,
    pub dst_auto_load: bool,
    pub cross_sys: bool,
    pub gw_name: String,
    pub at_gw: bool,
    pub at_final: bool,
    pub near_final: bool,
    pub is_climb: bool,
    pub next_wp: String,
    pub step1: String,
    pub step1_auto_load: bool,
    pub step2: String,
    pub step2_auto_load: bool,
    pub step2_is_final: bool,
    pub badge_mode: String,
    pub tip: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub show_dist: Option<f64>,
    pub target_idx: usize,
    pub progress: f64,
}

impl NavPlan {
    pub fn to_json(&self) -> Value {
        let mut steps = Vec::new();
        if !self.step1.is_empty() {
            steps.push(Value::String(self.step1.clone()));
        }
        if !self.step2.is_empty() {
            steps.push(Value::String(self.step2.clone()));
        }
        let mut o = Map::new();
        o.insert("cur_sys".into(), Value::String(self.cur_sys.clone()));
        o.insert("cur_planet".into(), Value::String(self.cur_planet.clone()));
        o.insert("cur_node".into(), Value::String(self.cur_node.clone()));
        o.insert("cur_place".into(), Value::String(self.cur_place.clone()));
        o.insert("cur_auto_load".into(), Value::Bool(self.cur_auto_load));
        o.insert("dst_sys".into(), Value::String(self.dst_sys.clone()));
        o.insert("dst_name".into(), Value::String(self.dst_name.clone()));
        o.insert("dst_planet".into(), Value::String(self.dst_planet.clone()));
        o.insert("dst_moon".into(), Value::String(self.dst_moon.clone()));
        o.insert("dst_auto_load".into(), Value::Bool(self.dst_auto_load));
        o.insert("cross_sys".into(), Value::Bool(self.cross_sys));
        o.insert("gw_name".into(), Value::String(self.gw_name.clone()));
        o.insert("at_gw".into(), Value::Bool(self.at_gw));
        o.insert("at_final".into(), Value::Bool(self.at_final));
        o.insert("near_final".into(), Value::Bool(self.near_final));
        o.insert("is_climb".into(), Value::Bool(self.is_climb));
        o.insert("next_wp".into(), Value::String(self.next_wp.clone()));
        o.insert("step1".into(), Value::String(self.step1.clone()));
        o.insert("step1_auto_load".into(), Value::Bool(self.step1_auto_load));
        o.insert("step2".into(), Value::String(self.step2.clone()));
        o.insert("step2_auto_load".into(), Value::Bool(self.step2_auto_load));
        o.insert("step2_is_final".into(), Value::Bool(self.step2_is_final));
        o.insert("badge_mode".into(), Value::String(self.badge_mode.clone()));
        o.insert("steps".into(), Value::Array(steps));
        o.insert("tip".into(), Value::String(self.tip.clone()));
        o.insert("target_idx".into(), serde_json::json!(self.target_idx));
        o.insert("progress".into(), serde_json::json!(self.progress));
        if let Some(d) = self.show_dist {
            if d.is_finite() {
                o.insert("show_dist".into(), serde_json::json!(d));
            }
        }
        Value::Object(o)
    }
}

#[derive(Debug, Clone, Default)]
pub struct LegProgressTracker {
    pub key: String,
    pub start_dist: Option<f64>,
    pub max_prog: f64,
}

impl LegProgressTracker {
    pub fn clear(&mut self) {
        self.key.clear();
        self.start_dist = None;
        self.max_prog = 0.0;
    }
}

#[derive(Debug, Clone, Default)]
pub struct AutoLoadCache {
    yes: HashSet<String>,
    no: HashSet<String>,
    sys_yes: HashSet<(String, String)>,
    sys_no: HashSet<(String, String)>,
}

impl AutoLoadCache {
    pub fn update_from_api_data(&mut self, data: &Value) {
        let Some(tx) = data.get("tx").and_then(Value::as_array) else {
            return;
        };
        if tx.is_empty() {
            return;
        }
        let mut yes = HashSet::new();
        let mut no = HashSet::new();
        let mut sys_yes = HashSet::new();
        let mut sys_no = HashSet::new();

        for t in tx {
            let Some(obj) = t.as_object() else { continue };
            let sh = norm_shop_al(j_str(obj.get("shop")));
            if sh.is_empty() {
                continue;
            }
            let location = j_str(obj.get("location"));
            let orbit = j_str(obj.get("orbit"));
            let explicit_sys = j_str_fb(obj.get("sys"), j_str(obj.get("system"))).trim();
            let loc_sys = location
                .split('>')
                .next()
                .map(str::trim)
                .filter(|seg| {
                    let l = seg.to_ascii_lowercase();
                    matches!(
                        l.as_str(),
                        "stanton" | "stanton system" | "pyro" | "pyro system" | "nyx" | "nyx system"
                    )
                })
                .unwrap_or("");
            let sys_raw = if !explicit_sys.is_empty() {
                explicit_sys
            } else {
                loc_sys
            };
            let mut sy = resolve_astro(sys_raw, &[]).0.to_ascii_lowercase();
            if sy.is_empty() && !explicit_sys.is_empty() {
                sy = explicit_sys.to_ascii_lowercase();
            }
            if sy.is_empty() {
                let place = j_str(obj.get("place"));
                let key = j_str(obj.get("key"));
                let shop = j_str(obj.get("shop"));
                sy = resolve_astro("", &[location, orbit, place, key, shop])
                    .0
                    .to_ascii_lowercase();
            }
            let al = obj.get("autoLoad").is_some_and(j_bool);
            if al {
                yes.insert(sh.clone());
                if !sy.is_empty() {
                    sys_yes.insert((sh, sy));
                }
            } else {
                no.insert(sh.clone());
                if !sy.is_empty() {
                    sys_no.insert((sh, sy));
                }
            }
        }

        // Cross-system collisions (e.g. Pyro Gateway Stanton=true vs Nyx=false) stay system-scoped only.
        sys_no.retain(|k| !sys_yes.contains(k));
        let ambig: HashSet<String> = yes.intersection(&no).cloned().collect();
        no.retain(|k| !yes.contains(k));
        yes.retain(|k| !ambig.contains(k));

        if yes.is_empty() && no.is_empty() && sys_yes.is_empty() && sys_no.is_empty() {
            return;
        }

        self.yes = yes;
        self.no = no;
        self.sys_yes = sys_yes;
        self.sys_no = sys_no;
    }

    pub fn is_populated(&self) -> bool {
        !self.yes.is_empty()
            || !self.sys_yes.is_empty()
            || !self.no.is_empty()
            || !self.sys_no.is_empty()
    }

    pub fn stop_auto_load(&self, stop: &Value) -> bool {
        let Some(obj) = stop.as_object() else {
            return false;
        };
        for k in ["autoLoad", "auto_load", "al"] {
            if let Some(v) = obj.get(k) {
                if !v.is_null() {
                    return j_bool(v);
                }
            }
        }
        let name = j_str(obj.get("name"));
        let place = j_str(obj.get("place"));
        let key = j_str(obj.get("key"));
        let sys = j_str_fb(obj.get("sys"), j_str(obj.get("system")));
        self.stop_auto_load_by_name(name, place, key, sys)
    }

    pub fn stop_auto_load_by_name(&self, name: &str, place: &str, key: &str, sys: &str) -> bool {
        let nm = name.trim();
        if nm.is_empty() {
            return false;
        }
        let pl = place.trim();
        let norm = norm_shop_al(nm);
        let mut sy = resolve_astro(sys, &[]).0.to_ascii_lowercase();
        if sy.is_empty() && !sys.trim().is_empty() {
            sy = sys.trim().to_ascii_lowercase();
        }
        if sy.is_empty() {
            let comb_sys = format!("{nm} {pl}");
            if let Some(m) = LOC_PAREN_SYS_RE.captures(&comb_sys) {
                sy = m[1].to_ascii_lowercase();
            } else {
                sy = resolve_astro("", &[nm, pl, key]).0.to_ascii_lowercase();
            }
        }

        let mut res: Option<bool> = None;
        if self.is_populated() {
            if !sy.is_empty() {
                let k = (norm.clone(), sy);
                if self.sys_yes.contains(&k) {
                    res = Some(true);
                } else if self.sys_no.contains(&k) {
                    res = Some(false);
                }
            }
            if res.is_none() {
                if self.yes.contains(&norm) {
                    res = Some(true);
                } else if self.no.contains(&norm) {
                    res = Some(false);
                }
            }
            if res.is_none()
                && norm.chars().count() >= 3
                && !norm.contains("gateway")
                && !is_bare_body(&norm)
                && !SC_NO_AUTOLOAD_RE.is_match(&format!("{nm} {pl}"))
            {
                for yn in &self.yes {
                    if yn.chars().count() >= 5
                        && !yn.contains("gateway")
                        && (yn.contains(&norm) || norm.contains(yn.as_str()))
                    {
                        res = Some(true);
                        break;
                    }
                }
            }
        }
        res.unwrap_or_else(|| {
            let comb = format!("{nm} {pl}");
            !SC_NO_AUTOLOAD_RE.is_match(&comb) && SC_AUTOLOAD_RE.is_match(nm)
        })
    }
}

fn j_bool(v: &Value) -> bool {
    match v {
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|x| x != 0.0),
        Value::String(s) => {
            let t = s.trim();
            t.eq_ignore_ascii_case("true") || t == "1"
        }
        _ => false,
    }
}

fn j_str(v: Option<&Value>) -> &str {
    v.and_then(Value::as_str).unwrap_or("")
}

fn j_str_fb<'a>(v: Option<&'a Value>, fb: &'a str) -> &'a str {
    match v.and_then(Value::as_str) {
        Some(s) if !s.is_empty() => s,
        _ => fb,
    }
}

fn norm_shop_al(name: &str) -> String {
    let s = SHOP_PAREN_RE.replace_all(name, "");
    let s = s.trim().to_lowercase();
    let s = SHOP_SFX_RE.replace_all(&s, "");
    WS_RE.replace_all(s.trim(), " ").into_owned()
}

fn contains_ignore_case(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    haystack.to_lowercase().contains(&needle.to_lowercase())
}

fn is_bare_body(s: &str) -> bool {
    BARE_BODIES.iter().any(|b| AsRef::<str>::as_ref(b) == s)
}

pub fn clean_loc_leaf(s: &str) -> String {
    let leaf_raw = s.rsplit('>').next().unwrap_or("");
    let stripped = LOC_PAREN_SUFFIX_RE.replace_all(leaf_raw, " ");
    let leaf: Cow<'_, str> = if !stripped.trim().is_empty() {
        stripped
    } else {
        Cow::Borrowed(leaf_raw)
    };
    let leaf = GRIM_ALIAS_RE.replace_all(&leaf, "grim hex");
    let leaf = LOC_SFX_RE.replace_all(&leaf, " ");
    let lower = leaf.to_lowercase();
    LOC_CLEAN_RE.replace_all(&lower, " ").trim().to_string()
}

pub fn norm_loc_match(a: &str, b: &str) -> bool {
    if let (Some(ma), Some(mb)) = (LOC_PAREN_SYS_RE.captures(a), LOC_PAREN_SYS_RE.captures(b)) {
        if !ma[1].eq_ignore_ascii_case(&mb[1]) {
            return false;
        }
    }
    let na = clean_loc_leaf(a);
    let nb = clean_loc_leaf(b);
    if na.is_empty() || nb.is_empty() {
        return false;
    }
    let ca = na.replace(' ', "");
    let cb = nb.replace(' ', "");
    if ca.len() < 3 || cb.len() < 3 {
        return false;
    }
    if na == nb || ca == cb {
        return true;
    }
    // Sub-room with "·" (e.g. Lorville · L19 Residences) must not match parent station (Lorville).
    if a.contains('·') != b.contains('·') {
        return false;
    }
    if ca.len() < 4 || cb.len() < 4 {
        return false;
    }
    // Bare system/planet/moon names must not substring-match longer outpost/gateway names.
    if (is_bare_body(&na) || is_bare_body(&ca)) && na != nb {
        return false;
    }
    if (is_bare_body(&nb) || is_bare_body(&cb)) && na != nb {
        return false;
    }
    na.contains(&nb) || nb.contains(&na) || ca.contains(&cb) || cb.contains(&ca)
}

fn split_contract_clauses(clean: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    for caps in CONTRACT_SPLIT_RE.captures_iter(clean) {
        if let Some(m) = caps.get(0) {
            let seg = clean[start..m.start()].trim();
            if !seg.is_empty() {
                out.push(seg);
            }
            start = caps.get(1).map_or(m.end(), |g1| g1.start());
        }
    }
    let tail = clean[start..].trim();
    if !tail.is_empty() {
        out.push(tail);
    }
    out
}

pub fn parse_contract_nav(contract: Option<&TelemetryContract>) -> (String, String, String) {
    let Some(c) = contract else {
        return (String::new(), String::new(), String::new());
    };
    let obj = c.obj.trim();
    if obj.is_empty() {
        return (String::new(), String::new(), String::new());
    }
    let clean_cow = CONTRACT_PROG_RE.replace(obj, "");
    let clean = clean_cow.trim().trim_end_matches(&['.', '!', '?', ' '][..]);
    let clauses = split_contract_clauses(clean);
    let chosen = if clauses.len() > 1 {
        clauses
            .iter()
            .copied()
            .rfind(|x| CONTRACT_DELIV_RE.is_match(x))
            .or_else(|| clauses.last().copied())
            .unwrap_or(clean)
    } else {
        clean
    };
    let m = CONTRACT_DEST_TO_RE
        .captures(chosen)
        .or_else(|| CONTRACT_DEST_RE.captures(chosen));
    let dest = m
        .and_then(|caps| caps.get(1))
        .map(|g| {
            CONTRACT_PROG_RE
                .replace(g.as_str(), "")
                .trim_matches(&[' ', '.', ',', '!', '?'][..])
                .to_string()
        })
        .unwrap_or_default();
    let leaf = if !dest.is_empty() {
        CONTRACT_LEAF_RE
            .splitn(&dest, 2)
            .next()
            .unwrap_or("")
            .trim_matches(&[' ', '.', ',', '!', '?'][..])
            .to_string()
    } else {
        String::new()
    };
    let act = if CONTRACT_DELIV_RE.is_match(chosen) {
        "deliver".to_string()
    } else if CONTRACT_LOAD_RE.is_match(chosen) {
        "load".to_string()
    } else {
        String::new()
    };
    let leaf_out = if leaf.is_empty() { dest.clone() } else { leaf };
    (dest, leaf_out, act)
}

fn match_place_key(blob_lower: &str, key: &str, allow_trailing_alnum: bool) -> bool {
    let bytes = blob_lower.as_bytes();
    let klen = key.len();
    let mut start = 0;
    while let Some(rel) = blob_lower[start..].find(key) {
        let pos = start + rel;
        let left_ok = pos == 0 || !bytes[pos - 1].is_ascii_alphanumeric();
        let end = pos + klen;
        let right_ok =
            allow_trailing_alnum || end >= bytes.len() || !bytes[end].is_ascii_alphanumeric();
        if left_ok && right_ok {
            return true;
        }
        // `key` is non-empty ASCII, so `pos + 1` is always a valid UTF-8 char boundary.
        start = pos + 1;
    }
    false
}

pub fn resolve_astro(explicit_sys: &str, parts: &[&str]) -> (String, String, String) {
    let ex_low = explicit_sys.trim().to_ascii_lowercase();
    let mut sys_n = if ex_low.starts_with("stanton") {
        "Stanton".to_string()
    } else if ex_low.starts_with("pyro") {
        "Pyro".to_string()
    } else if ex_low.starts_with("nyx") {
        "Nyx".to_string()
    } else {
        String::new()
    };

    let blob = parts
        .iter()
        .copied()
        .filter(|p| !p.trim().is_empty())
        .collect::<Vec<_>>()
        .join(" ")
        .replace('_', " ")
        .to_lowercase();
    let mut planet = String::new();
    let mut moon = String::new();

    // SC internal jump-point rest stop IDs encode `<host>_<dest>`; resolve host system first.
    if sys_n.is_empty() {
        if let Some(caps) = RR_JP_RE.captures(&blob) {
            match caps.get(1).map(|m| m.as_str()) {
                Some("stanton") => sys_n = "Stanton".to_string(),
                Some("pyro") => sys_n = "Pyro".to_string(),
                Some("nyx") => sys_n = "Nyx".to_string(),
                _ => {}
            }
        }
    }

    if let Some(mm) = SC_MOON_RE.captures(&blob) {
        if let Some(&(msys, mplan, mdisp)) = SC_MOONS.get(&mm[1]) {
            moon = mdisp.to_string();
            planet = mplan.to_string();
            if sys_n.is_empty() {
                sys_n = msys.to_string();
            }
        }
    }
    if planet.is_empty() || sys_n.is_empty() {
        for &(key, ksys, kplan) in SC_PLACES {
            if match_place_key(&blob, key, key.ends_with("-l")) {
                if sys_n.is_empty() {
                    sys_n = ksys.to_string();
                }
                if planet.is_empty() && !kplan.is_empty() {
                    planet = kplan.to_string();
                }
                break;
            }
        }
    }
    if sys_n.is_empty() {
        let no_rr_jp = RR_JP_RE.replace_all(&blob, " ");
        let cleaned = SYS_GW_STRIP_RE.replace_all(&no_rr_jp, " ");
        if SYS_STANTON_RE.is_match(&cleaned) {
            sys_n = "Stanton".to_string();
        } else if SYS_PYRO_RE.is_match(&cleaned) {
            sys_n = "Pyro".to_string();
        } else if SYS_NYX_RE.is_match(&cleaned) {
            sys_n = "Nyx".to_string();
        }
    }
    (sys_n, planet, moon)
}

struct FirstLeg {
    s1: String,
    s2: String,
    bm: &'static str,
    a1: bool,
    a2: bool,
}

#[allow(clippy::too_many_arguments)]
pub fn build_nav_plan(
    tel: &TelemetryState,
    stop: Option<&Value>,
    c_dest: &str,
    c_leaf: &str,
    c_act: &str,
    after_stop: Option<&Value>,
    auto_load: &AutoLoadCache,
    lang: Lang,
) -> NavPlan {
    let loc_cur = tel.loc.trim();
    let loc_path_joined = tel.loc_path.join(" ");
    let (cur_sys, cur_planet, cur_moon) =
        resolve_astro(&tel.system, &[loc_cur, loc_path_joined.as_str()]);

    let mut cur_node = loc_cur.to_string();
    if cur_node.is_empty() || cur_node.to_lowercase().ends_with(" system") {
        cur_node = if !cur_moon.is_empty() {
            cur_moon.clone()
        } else if !cur_planet.is_empty() {
            cur_planet.clone()
        } else if !cur_sys.is_empty() {
            cur_sys.clone()
        } else {
            loc_cur.to_string()
        };
    }

    let mut cur_place_s = cur_node.clone();
    if !cur_planet.is_empty() && !contains_ignore_case(&cur_place_s, "gateway") {
        let parent_s = if !cur_moon.is_empty() && !contains_ignore_case(&cur_place_s, &cur_moon) {
            cur_moon.as_str()
        } else if !contains_ignore_case(&cur_place_s, &cur_planet) {
            cur_planet.as_str()
        } else {
            ""
        };
        if !parent_s.is_empty() {
            cur_place_s = format!("{cur_place_s} ({parent_s})");
        }
    } else if !cur_sys.is_empty()
        && contains_ignore_case(&cur_place_s, "gateway")
        && !contains_ignore_case(&cur_place_s, &cur_sys)
    {
        cur_place_s = format!("{cur_place_s} ({cur_sys})");
    }

    let mut dst_name = stop
        .map(|s| j_str(s.get("name")).trim().to_string())
        .unwrap_or_default();
    let mut dst_place = stop
        .map(|s| j_str(s.get("place")).trim().to_string())
        .unwrap_or_default();
    let dst_key = stop
        .map(|s| j_str(s.get("key")).trim().to_string())
        .unwrap_or_default();
    let dst_sys_raw = stop
        .map(|s| j_str(s.get("sys")).trim().to_string())
        .unwrap_or_default();
    if dst_name.is_empty() {
        dst_name = if !c_leaf.is_empty() {
            c_leaf.to_string()
        } else {
            c_dest.to_string()
        };
        dst_place = c_dest.to_string();
    }
    let (dst_sys, dst_planet, dst_moon) =
        resolve_astro(&dst_sys_raw, &[&dst_name, &dst_place, &dst_key]);
    let dst_is_surface = SC_SURFACE_RE.is_match(&format!("{dst_name} {dst_place}"));
    let dst_auto = stop.is_some_and(|s| auto_load.stop_auto_load(s));

    let final_action = if let Some(s) = stop {
        if s.get("sell")
            .and_then(Value::as_array)
            .is_some_and(|a| !a.is_empty())
        {
            t(lang, "ov_nav_land_sell")
        } else if s
            .get("buy")
            .and_then(Value::as_array)
            .is_some_and(|a| !a.is_empty())
        {
            t(lang, "ov_nav_land_buy")
        } else {
            ""
        }
    } else if c_act == "deliver" {
        t(lang, "ov_nav_land_deliv")
    } else if c_act == "load" {
        t(lang, "ov_nav_land_load")
    } else {
        ""
    };

    let qt_dest = tel.qt_dest.trim();
    let qt_dist = tel.qt_dist_m.filter(|d| d.is_finite() && *d > 0.0);
    let qt_state = if tel.qt_state.is_empty() {
        "off"
    } else {
        tel.qt_state.as_str()
    };
    let qt_active = qt_state == "aligning" || qt_state == "traveling";
    let in_ship = tel.in_ship;
    let landed = tel.landed == Some(true);
    let is_station_loc = SC_STATION_LOC_RE.is_match(loc_cur) && !SC_SURFACE_RE.is_match(loc_cur);
    let in_atmo = tel.in_atmo
        || (!is_station_loc
            && tel.alt_m.is_some_and(|a| {
                a.is_finite() && a < 22_000.0 && (a != 0.0 || tel.radar_alt_m.is_some())
            })
            && in_ship);
    let need_orbit_up =
        in_ship && !is_station_loc && (in_atmo || (landed && SC_SURFACE_RE.is_match(loc_cur)));

    let same_or_unknown_sys = cur_sys.is_empty() || dst_sys.is_empty() || cur_sys == dst_sys;
    let loc_matches_dst =
        !dst_name.is_empty() && same_or_unknown_sys && norm_loc_match(loc_cur, &dst_name);
    let on_site_phys = landed || (!in_ship && tel.landed != Some(false));
    let at_final = !dst_name.is_empty()
        && same_or_unknown_sys
        && on_site_phys
        && (loc_matches_dst
            || (!qt_dest.is_empty()
                && norm_loc_match(qt_dest, &dst_name)
                && qt_dist.is_some_and(|d| d <= 1500.0)));
    let near_final = at_final
        || loc_matches_dst
        || (!dst_name.is_empty()
            && same_or_unknown_sys
            && !qt_dest.is_empty()
            && norm_loc_match(qt_dest, &dst_name)
            && qt_dist.is_some_and(|d| d <= 20_000.0));

    if loc_matches_dst && !at_final {
        cur_node = if !cur_moon.is_empty() {
            cur_moon.clone()
        } else if !cur_planet.is_empty() {
            cur_planet.clone()
        } else if !cur_sys.is_empty() {
            cur_sys.clone()
        } else {
            cur_node
        };
    }

    let cross_sys = !cur_sys.is_empty() && !dst_sys.is_empty() && cur_sys != dst_sys;
    let gw_name = if cross_sys {
        format!("{dst_sys} Gateway")
    } else {
        String::new()
    };
    let at_gw = cross_sys
        && !gw_name.is_empty()
        && (norm_loc_match(loc_cur, &gw_name)
            || (!qt_dest.is_empty()
                && norm_loc_match(qt_dest, &gw_name)
                && qt_dist.is_some_and(|d| d <= 3000.0 || (!qt_active && d <= 25_000.0))));

    let mut step1 = if !dst_name.is_empty() {
        dst_name.clone()
    } else {
        qt_dest.to_string()
    };
    let mut step2 = String::new();
    let mut badge_mode = "flight".to_string();
    let mut nav_tip = String::new();
    let mut cur_auto = false;
    let mut step1_auto = false;
    let mut step2_auto = false;
    let mut step2_is_final = false;

    let body_lbl = if !dst_moon.is_empty() {
        dst_moon.as_str()
    } else {
        dst_planet.as_str()
    };
    let dst_with_body = if !body_lbl.is_empty() && !contains_ignore_case(&dst_name, body_lbl) {
        format!("{dst_name} ({body_lbl})")
    } else {
        dst_name.clone()
    };
    let after_name = after_stop
        .map(|s| j_str(s.get("name")).trim().to_string())
        .unwrap_or_default();
    let after_auto = after_stop.is_some_and(|s| auto_load.stop_auto_load(s));

    let first_leg_to = |ts: &Value| -> FirstLeg {
        let tn = j_str(ts.get("name")).trim().to_string();
        let t_sys_raw = j_str(ts.get("sys"));
        let t_place = j_str(ts.get("place"));
        let t_key = j_str(ts.get("key"));
        let (t_sys, t_pl, _) = resolve_astro(t_sys_raw, &[&tn, t_place, t_key]);
        if !cur_sys.is_empty() && !t_sys.is_empty() && cur_sys != t_sys {
            return FirstLeg {
                s1: format!("{t_sys} Gateway"),
                s2: tn,
                bm: "jump",
                a1: false,
                a2: auto_load.stop_auto_load(ts),
            };
        }
        if !t_pl.is_empty()
            && (cur_planet.is_empty() || !cur_planet.eq_ignore_ascii_case(&t_pl))
            && !contains_ignore_case(&tn, &t_pl)
        {
            return FirstLeg {
                s1: t_pl,
                s2: tn,
                bm: "flight",
                a1: false,
                a2: auto_load.stop_auto_load(ts),
            };
        }
        FirstLeg {
            s1: tn,
            s2: String::new(),
            bm: "flight",
            a1: auto_load.stop_auto_load(ts),
            a2: false,
        }
    };

    let orbit_up_lbl = t(lang, "ov_nav_orbit_up");

    if cross_sys {
        badge_mode = "jump".to_string();
        if at_gw {
            cur_node = gw_name.clone();
            step1 = tf(lang, "ov_nav_tunnel", &[&dst_sys]);
            step2 = if !dst_with_body.is_empty() {
                dst_with_body.clone()
            } else {
                dst_sys.clone()
            };
            step2_auto = dst_auto;
            step2_is_final = true;
            nav_tip = tf(lang, "ov_nav_tun_tip", &[&dst_sys]);
        } else if need_orbit_up {
            step1 = orbit_up_lbl.to_string();
            step2 = gw_name.clone();
            if !cur_planet.is_empty() && !qt_active {
                nav_tip = t(lang, "ov_nav_om_tip").to_string();
            }
        } else {
            step1 = gw_name.clone();
            step2 = if !dst_with_body.is_empty() {
                dst_with_body.clone()
            } else {
                dst_sys.clone()
            };
            step2_auto = dst_auto;
            step2_is_final = true;
            if in_ship && !cur_planet.is_empty() && !qt_active {
                nav_tip = t(lang, "ov_nav_om_tip").to_string();
            }
        }
    } else if !dst_name.is_empty() {
        if at_final {
            cur_node = dst_name.clone();
            cur_auto = dst_auto;
            badge_mode = "at".to_string();
            if let Some(after_val) = after_stop.filter(|_| !after_name.is_empty()) {
                let leg = first_leg_to(after_val);
                step1 = leg.s1;
                step2 = leg.s2;
                step1_auto = leg.a1;
                step2_auto = leg.a2;
                step2_is_final = !step2.is_empty();
                if leg.bm == "jump" {
                    badge_mode = "jump".to_string();
                }
            } else {
                step1 = final_action.to_string();
                step2.clear();
            }
        } else if near_final {
            step1 = dst_name.clone();
            step1_auto = dst_auto;
            step2 = if !after_name.is_empty() {
                after_name.clone()
            } else {
                final_action.to_string()
            };
            step2_auto = !after_name.is_empty() && after_auto;
            badge_mode = "near".to_string();
        } else {
            let same_planet = !cur_planet.is_empty()
                && !dst_planet.is_empty()
                && cur_planet.eq_ignore_ascii_case(&dst_planet);
            let same_moon = !cur_moon.is_empty()
                && !dst_moon.is_empty()
                && cur_moon.eq_ignore_ascii_case(&dst_moon);
            if need_orbit_up && !same_moon && !(same_planet && dst_moon.is_empty()) {
                step1 = orbit_up_lbl.to_string();
                step2 = if !dst_moon.is_empty() {
                    dst_moon.clone()
                } else if !dst_planet.is_empty() {
                    dst_planet.clone()
                } else {
                    dst_name.clone()
                };
                step2_auto = step2 == dst_name && dst_auto;
                step2_is_final = step2 == dst_name;
                badge_mode = "atmo".to_string();
            } else if !dst_planet.is_empty()
                && !same_planet
                && !contains_ignore_case(&dst_name, &dst_planet)
            {
                step1 = dst_planet.clone();
                step2 = if !dst_moon.is_empty() && !contains_ignore_case(&dst_name, &dst_moon) {
                    format!("{dst_name} ({dst_moon})")
                } else {
                    dst_name.clone()
                };
                step2_auto = dst_auto;
                step2_is_final = true;
                badge_mode = "flight".to_string();
            } else if !dst_moon.is_empty()
                && !same_moon
                && !contains_ignore_case(&dst_name, &dst_moon)
            {
                step1 = dst_moon.clone();
                step2 = dst_name.clone();
                step2_auto = dst_auto;
                step2_is_final = true;
                badge_mode = "flight".to_string();
            } else {
                if same_planet
                    && (cur_node.is_empty() || cur_node.eq_ignore_ascii_case(&cur_sys))
                {
                    cur_node = if !cur_moon.is_empty() {
                        cur_moon.clone()
                    } else {
                        cur_planet.clone()
                    };
                }
                step1 = dst_name.clone();
                step1_auto = dst_auto;
                step2 = if !after_name.is_empty() {
                    after_name.clone()
                } else {
                    final_action.to_string()
                };
                step2_auto = !after_name.is_empty() && after_auto;
                step2_is_final = false;
                badge_mode = if in_atmo && !dst_is_surface {
                    "atmo"
                } else {
                    "flight"
                }
                .to_string();
            }
            if in_ship && !qt_active {
                let need_om_tip = ((same_planet || same_moon) && (dst_is_surface || !near_final))
                    || (!cur_planet.is_empty()
                        && !same_planet
                        && (in_atmo || tel.alt_m.is_some_and(|a| a.is_finite() && a < 90_000.0)));
                if need_om_tip {
                    nav_tip = t(lang, "ov_nav_om_tip").to_string();
                }
            }
        }
    } else if !qt_dest.is_empty() {
        step1 = qt_dest.to_string();
        badge_mode = if in_atmo { "atmo" } else { "flight" }.to_string();
    }

    if qt_active && !at_final {
        badge_mode = "qt".to_string();
        if !qt_dest.is_empty() {
            if cross_sys && at_gw && norm_loc_match(qt_dest, &gw_name) {
                step1 = tf(lang, "ov_nav_tunnel", &[&dst_sys]);
                step1_auto = false;
                step2 = if !dst_with_body.is_empty() {
                    dst_with_body.clone()
                } else {
                    dst_sys.clone()
                };
                step2_auto = dst_auto;
                step2_is_final = true;
            } else {
                step1 = qt_dest.to_string();
                step1_auto = !cross_sys
                    && !dst_name.is_empty()
                    && norm_loc_match(qt_dest, &dst_name)
                    && dst_auto;
                if cross_sys {
                    if norm_loc_match(qt_dest, &gw_name) || at_gw {
                        step2 = if !dst_with_body.is_empty() {
                            dst_with_body.clone()
                        } else {
                            dst_sys.clone()
                        };
                        step2_auto = dst_auto;
                        step2_is_final = true;
                    } else {
                        step2 = gw_name.clone();
                        step2_auto = false;
                        step2_is_final = false;
                    }
                } else if !dst_name.is_empty() && !norm_loc_match(qt_dest, &dst_name) {
                    step2 = dst_with_body;
                    step2_auto = dst_auto;
                    step2_is_final = true;
                } else if !dst_name.is_empty() {
                    let has_after = !after_name.is_empty();
                    step2 = if has_after {
                        after_name
                    } else {
                        final_action.to_string()
                    };
                    step2_auto = has_after && after_auto;
                    step2_is_final = false;
                }
            }
        }
    }

    let show_dist = if !at_final
        && qt_dist.is_some_and(|d| d > 0.0)
        && (!cross_sys || qt_dest.is_empty() || norm_loc_match(qt_dest, &gw_name) || qt_active)
    {
        qt_dist
    } else {
        None
    };

    let is_climb = step1 == orbit_up_lbl;
    let final_cur_node = if !cur_node.is_empty() {
        cur_node
    } else {
        cur_sys.clone()
    };

    NavPlan {
        cur_sys,
        cur_planet,
        cur_node: final_cur_node,
        cur_place: cur_place_s,
        cur_auto_load: cur_auto,
        dst_sys,
        dst_name,
        dst_planet,
        dst_moon,
        dst_auto_load: dst_auto,
        cross_sys,
        gw_name,
        at_gw,
        at_final,
        near_final,
        is_climb,
        next_wp: step1.clone(),
        step1,
        step1_auto_load: step1_auto,
        step2,
        step2_auto_load: step2_auto,
        step2_is_final,
        badge_mode,
        tip: nav_tip,
        show_dist,
        target_idx: 0,
        progress: 0.0,
    }
}

pub fn pick_nav_stop_idx(
    stops: &[Value],
    step: usize,
    tel: Option<&TelemetryState>,
    visit_tracker: Option<&StopVisitTracker>,
    aid: &str,
) -> usize {
    if stops.is_empty() {
        return 0;
    }
    let step = step.min(stops.len() - 1);
    let Some(tel) = tel else {
        return step;
    };
    if step >= stops.len() - 1 {
        return step;
    }
    let s_cur = &stops[step];
    let s_nxt = &stops[step + 1];
    let cur_nm = j_str(s_cur.get("name")).trim();
    let nxt_nm = j_str(s_nxt.get("name")).trim();
    let loc_cur = tel.loc.trim();
    let qt_dest = tel.qt_dest.trim();
    let qt_state = if tel.qt_state.is_empty() {
        "off"
    } else {
        tel.qt_state.as_str()
    };

    let loc_path_joined = tel.loc_path.join(" ");
    let cur_sys = resolve_astro(&tel.system, &[loc_cur, &loc_path_joined]).0;
    let cur_stop_sys = resolve_astro(
        j_str(s_cur.get("sys")),
        &[cur_nm, j_str(s_cur.get("place")), j_str(s_cur.get("key"))],
    )
    .0;
    let nxt_sys = resolve_astro(
        j_str(s_nxt.get("sys")),
        &[nxt_nm, j_str(s_nxt.get("place")), j_str(s_nxt.get("key"))],
    )
    .0;
    let sys_ok_nxt = cur_sys.is_empty() || nxt_sys.is_empty() || cur_sys == nxt_sys;
    let same_stop = !cur_nm.is_empty()
        && !nxt_nm.is_empty()
        && norm_loc_match(cur_nm, nxt_nm)
        && (cur_stop_sys.is_empty() || nxt_sys.is_empty() || cur_stop_sys == nxt_sys);

    let on_site_phys = tel.landed == Some(true) || (!tel.in_ship && tel.landed != Some(false));
    if !nxt_nm.is_empty()
        && !loc_cur.is_empty()
        && sys_ok_nxt
        && norm_loc_match(loc_cur, nxt_nm)
        && !same_stop
        && on_site_phys
        && visit_tracker.is_none_or(|vt| vt.has_visited_or_traded(aid, step))
    {
        return step + 1;
    }
    if !cur_sys.is_empty()
        && !nxt_sys.is_empty()
        && !cur_stop_sys.is_empty()
        && cur_sys == nxt_sys
        && cur_sys != cur_stop_sys
        && visit_tracker.is_some_and(|vt| vt.has_visited_or_traded(aid, step))
    {
        return step + 1;
    }
    if visit_tracker.is_some_and(|vt| vt.is_departed(aid, step)) {
        return step + 1;
    }
    if qt_state == "traveling"
        && !qt_dest.is_empty()
        && !nxt_nm.is_empty()
        && sys_ok_nxt
        && norm_loc_match(qt_dest, nxt_nm)
        && !same_stop
        && visit_tracker.is_none_or(|vt| vt.has_visited_or_traded(aid, step))
    {
        return step + 1;
    }
    step
}

pub fn update_leg_progress(
    tracker: &mut LegProgressTracker,
    nav: &NavPlan,
    tel: &TelemetryState,
) -> f64 {
    if nav.at_final {
        tracker.clear();
        return 0.0;
    }
    let dst_n = nav.step1.trim().to_lowercase();
    if dst_n.is_empty() {
        return 0.0;
    }
    let key = format!("{}|{dst_n}", nav.target_idx);
    if tracker.key != key {
        tracker.clear();
        tracker.key = key;
    }
    let dist = if nav.cross_sys {
        nav.show_dist
    } else {
        nav.show_dist.or(tel.qt_dist_m)
    }
    .filter(|d| d.is_finite() && *d > 0.0);
    let qt_st = if tel.qt_state.is_empty() {
        "off"
    } else {
        tel.qt_state.as_str()
    };
    let spool = if tel.qt_spool.is_finite() {
        f64::from(tel.qt_spool.clamp(0.0, 1.0))
    } else {
        0.0
    };

    let mut prog = 0.0_f64;
    if nav.is_climb && tel.alt_m.is_some_and(f32::is_finite) && dist.is_none() {
        let alt = f64::from(tel.alt_m.unwrap_or(0.0).max(0.0));
        prog = (alt / 25_000.0).clamp(0.0, 0.92);
    } else if let Some(d) = dist.filter(|&d| d > 0.0) {
        let need_reset = tracker.start_dist.is_none_or(|sd| d > sd * 1.15);
        if need_reset {
            tracker.start_dist = Some(if nav.near_final { d.max(25_000.0) } else { d });
        }
        let sd = tracker.start_dist.unwrap_or(d);
        if sd > 2000.0 {
            prog = ((sd - d) / (sd - 1500.0).max(1.0)).clamp(0.0, 0.94);
        }
        if qt_st == "aligning" {
            prog = prog.max(0.08 + 0.12 * spool);
        } else if qt_st == "traveling" {
            prog = prog.max(0.16);
        } else if nav.near_final {
            prog = prog.max(0.78);
        }
    } else if qt_st == "aligning" {
        prog = 0.08 + 0.12 * spool;
    } else if qt_st == "traveling" {
        prog = tracker.max_prog.max(0.35);
    } else if nav.near_final {
        prog = 0.80;
    } else if tel.in_ship
        && tel.speed_ms.is_some_and(|s| s.is_finite() && s > 25.0)
        && tel.landed != Some(true)
    {
        prog = tracker.max_prog.max(0.16);
    }

    let prev = tracker.max_prog;
    if qt_st == "traveling" {
        prog = prog.max(prev);
    } else if prog < prev && prev - prog < 0.06 {
        prog = prev;
    }
    tracker.max_prog = prog;
    (prog * 1000.0).round() / 1000.0
}

pub fn clean_item_name(name: &str) -> String {
    CLEAN_ITEM_PAREN_RE
        .replace(name.trim(), "")
        .trim()
        .to_string()
}

pub fn extract_inline_crates(name: &str) -> String {
    INLINE_CRATE_RE
        .captures(name)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().trim().to_string())
        .unwrap_or_default()
}

pub fn parse_crate_chips(bx: &str, scu: i32) -> Vec<String> {
    let raw_cow = CRATE_SCU_RE.replace_all(bx, "");
    let raw = raw_cow.trim();
    if raw.is_empty() {
        return if scu > 0 {
            vec![format!("{} SCU", fmt_num_apostrophe(i64::from(scu)))]
        } else {
            Vec::new()
        };
    }
    let mut out = Vec::new();
    for part0 in CRATE_SPLIT_RE.split(raw) {
        let part = part0.trim();
        if part.is_empty() {
            continue;
        }
        if let Some(m) = CRATE_PAIR_RE.captures(part) {
            out.push(format!("{}× {} SCU", &m[1], &m[2]));
        } else if part.chars().all(|c| c.is_ascii_digit()) {
            out.push(format!("1× {part} SCU"));
        } else if CRATE_SCU_RE.is_match(part) {
            out.push(part.to_string());
        } else {
            out.push(format!("{part} SCU"));
        }
    }
    out
}

pub fn fallback_crate_chips(qty: i32, max_box: i32) -> Vec<String> {
    let mut out = Vec::new();
    let mut rem = qty.max(0);
    if rem <= 0 {
        return out;
    }
    let mb = if max_box > 0 { max_box } else { 32 };
    for sz in [32, 24, 16, 8, 4, 2, 1] {
        if sz > mb && sz > 1 {
            continue;
        }
        let cnt = rem / sz;
        if cnt > 0 {
            out.push(format!("{cnt}× {sz} SCU"));
            rem -= cnt * sz;
        }
    }
    out
}

pub fn infer_max_box(ship_name: &str, cap: i32) -> i32 {
    let sn = ship_name.to_lowercase();
    const MAX32: &[&str] = &[
        "hull c",
        "hull d",
        "hull e",
        "c2",
        "m2",
        "a2",
        "ironclad",
        "caterpillar",
        "starlancer",
        "railen",
        "polaris",
        "idris",
        "merchantman",
        "liberator",
        "kraken",
        "arrastra",
        "galaxy",
        "odyssey",
        "reclaimer",
        "carrack",
        "perseus",
        "pioneer",
        "endeavor",
    ];
    for k in MAX32 {
        if sn.contains(k) {
            return 32;
        }
    }
    const MAX24_16: &[&str] = &[
        "taurus",
        "andromeda",
        "aquila",
        "phoenix",
        "corsair",
        "freelancer max",
        "zeus",
        "c1",
        "spirit",
        "raft",
        "hull b",
        "mercury",
        "msra",
        "valkyrie",
        "asgard",
        "apollo",
    ];
    for k in MAX24_16 {
        if sn.contains(k) {
            return if sn.contains("raft")
                || sn.contains("taurus")
                || sn.contains("c1")
                || sn.contains("zeus")
            {
                24
            } else {
                16
            };
        }
    }
    const MAX16: &[&str] = &["hull a", "cutlass", "freelancer", "nomad", "vulture", "fortune"];
    for k in MAX16 {
        if sn.contains(k) {
            return 16;
        }
    }
    if cap >= 256 {
        32
    } else if cap >= 96 {
        16
    } else if cap >= 32 {
        8
    } else {
        4
    }
}

fn hsl_to_rgb(h: f64, s_pct: f64, l_pct: f64) -> (u8, u8, u8) {
    let s = s_pct / 100.0;
    let l = l_pct / 100.0;
    let a = s * l.min(1.0 - l);
    let f = |n: f64| -> u8 {
        let k = (n + h / 30.0) % 12.0;
        let c = l - a * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0);
        (255.0 * c).round().clamp(0.0, 255.0) as u8
    };
    (f(0.0), f(8.0), f(4.0))
}

pub fn commodity_color(name: &str) -> (u8, u8, u8) {
    let raw = clean_item_name(name).to_lowercase();
    if raw.is_empty() {
        return hex_rgb(0x94a3b8);
    }
    if let Some(&rgb) = COMMODITY_HEX.get(raw.as_str()) {
        return rgb;
    }
    let no_ore = COMM_ORE_RE.replace(&raw, "");
    let base_nm = COMM_SIZE_RE.replace(&no_ore, "").trim().to_string();
    if let Some(&rgb) = COMMODITY_HEX.get(base_nm.as_str()) {
        return rgb;
    }
    let mut h: u32 = 2_166_136_261;
    for ch in raw.chars() {
        h ^= ch as u32;
        h = h.wrapping_mul(16_777_619);
    }
    let hue = (f64::from(h) * 137.50776405) % 360.0;
    let sat = 45.0 + f64::from(h % 13);
    let base_l = if (210.0..=295.0).contains(&hue) {
        66.0
    } else if (48.0..=100.0).contains(&hue) {
        48.0
    } else if hue > 100.0 && hue <= 170.0 {
        51.0
    } else if hue > 170.0 && hue < 210.0 {
        54.0
    } else {
        59.0
    };
    let lig = base_l + f64::from((h >> 8) % 5) - 2.0;
    hsl_to_rgb(hue, sat, lig)
}

pub fn fmt_num_apostrophe(n: i64) -> String {
    let neg = n < 0;
    let digits = n.unsigned_abs().to_string();
    let len = digits.len();
    let mut out = String::with_capacity(len + len / 3 + usize::from(neg));
    if neg {
        out.push('-');
    }
    for (i, ch) in digits.bytes().enumerate() {
        if i > 0 && (len - i) % 3 == 0 {
            out.push('\'');
        }
        out.push(ch as char);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn norm_loc_match_core_and_guards() {
        // Explicit parenthetical system mismatch must never match
        assert!(!norm_loc_match(
            "Pyro Gateway (Stanton)",
            "Pyro Gateway (Nyx)"
        ));
        assert!(norm_loc_match(
            "Pyro Gateway (Stanton)",
            "Pyro Gateway (Stanton)"
        ));

        // Sub-room middot guard: Lorville · L19 Residences must not match parent Lorville
        assert!(!norm_loc_match("Lorville · L19 Residences", "Lorville"));
        assert!(!norm_loc_match("Lorville", "Lorville · L19 Residences"));
        assert!(norm_loc_match(
            "Lorville · L19 Residences",
            "Lorville · L19 Residences"
        ));

        // BareBodies guard: bare system/planet/moon must not substring-match longer outpost/gateway names
        assert!(!norm_loc_match("Pyro", "Pyro Gateway"));
        assert!(!norm_loc_match("Hurston", "Hurston Dynamics"));
        assert!(!norm_loc_match("Daymar", "Shubin Mining Daymar"));
        assert!(!norm_loc_match("Pyro I", "Pyro I Outpost"));
        // Exact match on bare body itself still succeeds
        assert!(norm_loc_match("Hurston", "Hurston"));
        assert!(norm_loc_match("Pyro", "Pyro"));

        // Grim HEX alias & TDD/Admin suffix stripping
        assert!(norm_loc_match(
            "Green Imperial Housing Exchange",
            "Grim HEX"
        ));
        assert!(norm_loc_match("Stanton > Area 18 TDD", "Area18"));
        assert!(norm_loc_match(
            "Port Tressler Admin Office",
            "Port Tressler"
        ));
        assert!(norm_loc_match("Lorville CBD Trade Division", "Lorville"));

        // Minimum length guards
        assert!(!norm_loc_match("AB", "AB"));
        assert!(!norm_loc_match("OR1", "OR1 Station"));
        assert!(norm_loc_match("OM1", "OM1"));
    }

    #[test]
    fn resolve_astro_moons_places_and_ordering() {
        // ArcCorp Mining Area 141/157 belong to Crusader, not ArcCorp!
        assert_eq!(
            resolve_astro("", &["ArcCorp Mining Area 141"]),
            ("Stanton".into(), "Crusader".into(), "".into())
        );
        assert_eq!(
            resolve_astro("", &["ArcCorp Mining Area 157"]),
            ("Stanton".into(), "Crusader".into(), "".into())
        );

        // Pyro VI must match Terminus before Pyro I
        assert_eq!(
            resolve_astro("", &["Pyro VI"]),
            ("Pyro".into(), "Terminus".into(), "".into())
        );
        assert_eq!(
            resolve_astro("", &["Pyro III"]),
            ("Pyro".into(), "Bloom".into(), "".into())
        );
        assert_eq!(
            resolve_astro("", &["Pyro I"]),
            ("Pyro".into(), "Pyro I".into(), "".into())
        );

        // Nyx / Levski / Delamar and Roman numeral order
        assert_eq!(
            resolve_astro("", &["Levski"]),
            ("Nyx".into(), "Delamar".into(), "".into())
        );
        assert_eq!(
            resolve_astro("", &["Nyx III"]),
            ("Nyx".into(), "Nyx III".into(), "".into())
        );
        assert_eq!(
            resolve_astro("", &["Nyx I"]),
            ("Nyx".into(), "Nyx I".into(), "".into())
        );

        // Moons resolve system + planet + display moon
        assert_eq!(
            resolve_astro("", &["Shubin Mining on Daymar"]),
            ("Stanton".into(), "Crusader".into(), "Daymar".into())
        );
        assert_eq!(
            resolve_astro("", &["Ignis Outpost"]),
            ("Pyro".into(), "Pyro V".into(), "Ignis".into())
        );

        // Gateway names must not leak destination system as current system
        assert_eq!(
            resolve_astro("", &["Pyro Gateway"]),
            ("".into(), "".into(), "".into())
        );
        assert_eq!(
            resolve_astro("", &["Pyro Gateway (Stanton)"]),
            ("Stanton".into(), "".into(), "".into())
        );

        // Lagrange prefixes match trailing digits
        assert_eq!(
            resolve_astro("", &["HUR-L1 Green Glade Station"]),
            ("Stanton".into(), "Hurston".into(), "".into())
        );

        // Table size parity with FlightNav.cs
        assert_eq!(SC_MOONS_LIST.len(), 18);
        assert_eq!(SC_PLACES.len(), 73);
        assert_eq!(COMMODITY_HEX_LIST.len(), 122);
    }

    #[test]
    fn parse_contract_nav_splits_and_extracts() {
        let c = TelemetryContract {
            obj: "Collect 12 SCU at Everus Harbor and deliver to Lorville on Hurston (0/12)"
                .into(),
            ..Default::default()
        };
        let (dest, leaf, act) = parse_contract_nav(Some(&c));
        assert_eq!(dest, "Lorville on Hurston");
        assert_eq!(leaf, "Lorville");
        assert_eq!(act, "deliver");

        let c_load = TelemetryContract {
            obj: "Pick up cargo from Port Tressler (0/8)".into(),
            ..Default::default()
        };
        let (dest2, leaf2, act2) = parse_contract_nav(Some(&c_load));
        assert_eq!(dest2, "Port Tressler");
        assert_eq!(leaf2, "Port Tressler");
        assert_eq!(act2, "load");

        assert_eq!(
            parse_contract_nav(None),
            (String::new(), String::new(), String::new())
        );
    }

    #[test]
    fn auto_load_cache_cross_system_ambiguity() {
        let mut cache = AutoLoadCache::default();
        assert!(!cache.is_populated());

        let api_data = json!({
            "tx": [
                { "shop": "Pyro Gateway", "sys": "Stanton", "autoLoad": true },
                { "shop": "Pyro Gateway", "sys": "Nyx", "autoLoad": false },
                { "shop": "Port Tressler TDD", "sys": "Stanton", "autoLoad": true },
                { "shop": "HDMS-Edmond", "sys": "Stanton", "autoLoad": false }
            ]
        });
        cache.update_from_api_data(&api_data);
        assert!(cache.is_populated());

        // Ambiguous gateway resolved strictly by system
        assert!(cache.stop_auto_load_by_name("Pyro Gateway", "", "", "Stanton"));
        assert!(!cache.stop_auto_load_by_name("Pyro Gateway", "", "", "Nyx"));
        assert!(cache.stop_auto_load_by_name("Pyro Gateway (Stanton)", "", "", ""));
        assert!(!cache.stop_auto_load_by_name("Pyro Gateway (Nyx)", "", "", ""));

        // Non-ambiguous entries work with or without explicit system
        assert!(cache.stop_auto_load_by_name("Port Tressler", "", "", ""));
        assert!(!cache.stop_auto_load_by_name("HDMS-Edmond", "", "", ""));

        // Explicit flag on stop JSON overrides cache/regex
        assert!(cache.stop_auto_load(&json!({ "name": "HDMS-Edmond", "autoLoad": true })));
        assert!(!cache.stop_auto_load(&json!({ "name": "Port Tressler", "al": 0 })));
    }

    #[test]
    fn auto_load_cache_disambiguates_via_api_data_location_and_orbit() {
        let mut cache = AutoLoadCache::default();
        // Matches real `/api/data` `tx[]` schema where `location` / `orbit` carry the system instead of `sys`.
        let api_data = json!({
            "tx": [
                {
                    "shop": "Pyro Gateway",
                    "location": "Stanton > Pyro Gateway",
                    "orbit": "Stanton",
                    "autoLoad": 1
                },
                {
                    "shop": "Pyro Gateway",
                    "location": "Nyx > Pyro Gateway",
                    "orbit": "Nyx",
                    "autoLoad": 0
                },
                {
                    "shop": "Ruin Station",
                    "location": "Pyro Gateway Adjacent",
                    "orbit": "Terminus",
                    "autoLoad": 1
                }
            ]
        });
        cache.update_from_api_data(&api_data);

        assert!(cache.stop_auto_load_by_name("Pyro Gateway", "", "", "Stanton"));
        assert!(!cache.stop_auto_load_by_name("Pyro Gateway", "", "", "Nyx"));
        assert!(cache.stop_auto_load_by_name("Pyro Gateway (Stanton)", "", "", ""));
        assert!(!cache.stop_auto_load_by_name("Pyro Gateway (Nyx)", "", "", ""));
        assert!(cache.stop_auto_load_by_name("Ruin Station", "", "", "Pyro"));
    }

    #[test]
    fn build_nav_plan_cross_sys_climb_qt_and_at_final() {
        let cache = AutoLoadCache::default();

        // 1. Cross-system flight from Stanton orbit to Pyro Ruin Station
        let tel_cross = TelemetryState {
            system: "Stanton".into(),
            loc: "Everus Harbor".into(),
            in_ship: true,
            landed: Some(false),
            ..Default::default()
        };
        let stop_pyro = json!({
            "name": "Ruin Station",
            "sys": "Pyro",
            "sell": [{"item": "Gold"}]
        });
        let nav_cross = build_nav_plan(
            &tel_cross,
            Some(&stop_pyro),
            "",
            "",
            "",
            None,
            &cache,
            Lang::En,
        );
        assert!(nav_cross.cross_sys);
        assert_eq!(nav_cross.gw_name, "Pyro Gateway");
        assert_eq!(nav_cross.badge_mode, "jump");
        assert_eq!(nav_cross.step1, "Pyro Gateway");
        assert_eq!(nav_cross.step2, "Ruin Station (Terminus)");
        assert!(nav_cross.step2_is_final);

        // 2. Orbit climb from surface outpost on Hurston to Port Tressler (microTech)
        let tel_climb = TelemetryState {
            system: "Stanton".into(),
            loc: "Lorville".into(),
            in_ship: true,
            landed: Some(true),
            in_atmo: true,
            alt_m: Some(1200.0),
            ..Default::default()
        };
        let stop_mt = json!({
            "name": "Port Tressler",
            "sys": "Stanton",
            "sell": [{"item": "Laranite"}]
        });
        let nav_climb = build_nav_plan(
            &tel_climb,
            Some(&stop_mt),
            "",
            "",
            "",
            None,
            &cache,
            Lang::En,
        );
        assert!(nav_climb.is_climb);
        assert_eq!(nav_climb.badge_mode, "atmo");
        assert_eq!(nav_climb.step1, "Climb to orbit");
        assert_eq!(nav_climb.step2, "microTech");

        // 3. QT override while traveling toward intermediate waypoint
        let tel_qt = TelemetryState {
            system: "Stanton".into(),
            loc: "Stanton System".into(),
            in_ship: true,
            landed: Some(false),
            qt_state: "traveling".into(),
            qt_dest: "OM-1".into(),
            qt_dist_m: Some(145_000.0),
            ..Default::default()
        };
        let nav_qt = build_nav_plan(
            &tel_qt,
            Some(&stop_mt),
            "",
            "",
            "",
            None,
            &cache,
            Lang::En,
        );
        assert_eq!(nav_qt.badge_mode, "qt");
        assert_eq!(nav_qt.step1, "OM-1");
        assert_eq!(nav_qt.step2, "Port Tressler (microTech)");
        assert!(nav_qt.step2_is_final);
        assert_eq!(nav_qt.show_dist, Some(145_000.0));

        // 4. atFinal landed at destination with after_stop
        let tel_final = TelemetryState {
            system: "Stanton".into(),
            loc: "Port Tressler".into(),
            in_ship: true,
            landed: Some(true),
            ..Default::default()
        };
        let after = json!({
            "name": "Baijini Point",
            "sys": "Stanton"
        });
        let nav_final = build_nav_plan(
            &tel_final,
            Some(&stop_mt),
            "",
            "",
            "",
            Some(&after),
            &cache,
            Lang::En,
        );
        assert!(nav_final.at_final);
        assert_eq!(nav_final.badge_mode, "at");
        assert_eq!(nav_final.cur_node, "Port Tressler");
        assert_eq!(nav_final.step1, "ArcCorp");
        assert_eq!(nav_final.step2, "Baijini Point");
        assert!(nav_final.show_dist.is_none());

        let j = nav_final.to_json();
        assert_eq!(j["badge_mode"], "at");
        assert_eq!(j["steps"], json!(["ArcCorp", "Baijini Point"]));
        assert!(j.get("show_dist").is_none());
    }

    #[test]
    fn crate_chips_and_infer_max_box() {
        assert_eq!(clean_item_name("Gold (2× 16 SCU)"), "Gold");
        assert_eq!(extract_inline_crates("Gold (2× 16 SCU)"), "2× 16 SCU");
        assert_eq!(extract_inline_crates("Gold (Ore)"), "");

        assert_eq!(
            parse_crate_chips("2x16 + 1*8 + 4 SCU", 0),
            vec!["2× 16 SCU", "1× 8 SCU", "1× 4 SCU"]
        );
        assert_eq!(parse_crate_chips("", 1200), vec!["1'200 SCU"]);
        assert!(parse_crate_chips("", 0).is_empty());

        assert_eq!(
            fallback_crate_chips(50, 32),
            vec!["1× 32 SCU", "1× 16 SCU", "1× 2 SCU"]
        );
        assert_eq!(
            fallback_crate_chips(50, 24),
            vec!["2× 24 SCU", "1× 2 SCU"]
        );
        assert!(fallback_crate_chips(0, 32).is_empty());

        assert_eq!(infer_max_box("Crusader C2 Hercules", 696), 32);
        assert_eq!(infer_max_box("RSI Constellation Taurus", 174), 24);
        assert_eq!(infer_max_box("ARGO RAFT", 96), 24);
        assert_eq!(infer_max_box("Drake Corsair", 72), 16);
        assert_eq!(infer_max_box("Drake Cutlass Black", 46), 16);
        assert_eq!(infer_max_box("Unknown Freighter", 300), 32);
        assert_eq!(infer_max_box("Unknown Small", 12), 4);
    }

    #[test]
    fn commodity_color_exact_and_fnv1a_fallback() {
        // Default slate on empty
        assert_eq!(commodity_color(""), (0x94, 0xa3, 0xb8));

        // Exact static hex lookups
        assert_eq!(commodity_color("Gold"), (0xe2, 0xb4, 0x44));
        assert_eq!(commodity_color("Medical Supplies"), (0xdf, 0x62, 0x6e));
        assert_eq!(commodity_color("Quantainium"), (0xe6, 0x91, 0x38));
        assert_eq!(commodity_color("Year of the Rat Envelope"), (0xd6, 0x63, 0x5c));

        // (Ore)/(Raw) and - Size N stripping
        assert_eq!(commodity_color("Gold (Ore)"), (0xe2, 0xb4, 0x44));
        assert_eq!(commodity_color("Gold (Raw) (16 SCU)"), (0xe2, 0xb4, 0x44));
        assert_eq!(commodity_color("Titanium - Size 2"), (0x8f, 0xa6, 0xbc));

        // Deterministic FNV-1a golden-angle HSL fallback
        let c1 = commodity_color("Unobtainium Crystal");
        let c2 = commodity_color("unobtainium crystal (32 SCU)");
        let c3 = commodity_color("Different Exotic Cargo");
        assert_eq!(c1, c2);
        assert_ne!(c1, (0x94, 0xa3, 0xb8));
        assert_ne!(c1, c3);
    }

    #[test]
    fn fmt_num_apostrophe_formatting() {
        assert_eq!(fmt_num_apostrophe(0), "0");
        assert_eq!(fmt_num_apostrophe(999), "999");
        assert_eq!(fmt_num_apostrophe(1000), "1'000");
        assert_eq!(fmt_num_apostrophe(1234567), "1'234'567");
        assert_eq!(fmt_num_apostrophe(-42000), "-42'000");
        assert_eq!(fmt_num_apostrophe(i64::MIN), "-9'223'372'036'854'775'808");
    }

    #[test]
    fn build_nav_plan_at_gateway_and_leg_progress() {
        let cache = AutoLoadCache::default();
        let stop_pyro = json!({
            "name": "Checkmate Station",
            "sys": "Pyro",
            "sell": [{"item": "Titanium"}]
        });
        let tel_at_gw = TelemetryState {
            system: "Stanton".into(),
            loc: "Pyro Gateway".into(),
            in_ship: true,
            landed: Some(false),
            ..Default::default()
        };
        let nav_gw = build_nav_plan(
            &tel_at_gw,
            Some(&stop_pyro),
            "",
            "",
            "",
            None,
            &cache,
            Lang::De,
        );
        assert!(nav_gw.cross_sys);
        assert!(nav_gw.at_gw);
        assert_eq!(nav_gw.cur_node, "Pyro Gateway");
        assert_eq!(nav_gw.step1, "Jump → Pyro");
        assert_eq!(nav_gw.step2, "Checkmate Station (Monox)");
        assert!(nav_gw.tip.contains("Pyro"));

        let mut tracker = LegProgressTracker::default();
        let tel_qt1 = TelemetryState {
            in_ship: true,
            qt_state: "traveling".into(),
            qt_dist_m: Some(100_000.0),
            ..Default::default()
        };
        let nav_leg = NavPlan {
            step1: "Port Tressler".into(),
            show_dist: Some(100_000.0),
            target_idx: 1,
            ..Default::default()
        };
        let p1 = update_leg_progress(&mut tracker, &nav_leg, &tel_qt1);
        assert_eq!(p1, 0.16);
        assert_eq!(tracker.start_dist, Some(100_000.0));

        let nav_leg2 = NavPlan {
            show_dist: Some(50_000.0),
            ..nav_leg.clone()
        };
        let p2 = update_leg_progress(&mut tracker, &nav_leg2, &tel_qt1);
        assert!(p2 > 0.5 && p2 < 0.55);

        // Final stop clears tracker
        let nav_done = NavPlan {
            at_final: true,
            ..nav_leg
        };
        assert_eq!(update_leg_progress(&mut tracker, &nav_done, &tel_qt1), 0.0);
        assert!(tracker.key.is_empty());
        assert!(tracker.start_dist.is_none());
    }

    #[test]
    fn pick_nav_stop_idx_advances_on_arrival_and_qt() {
        let stops = vec![
            json!({ "name": "Everus Harbor", "sys": "Stanton" }),
            json!({ "name": "Port Tressler", "sys": "Stanton" }),
        ];

        // Still at stop 0 -> stay at 0
        let tel_at_0 = TelemetryState {
            system: "Stanton".into(),
            loc: "Everus Harbor".into(),
            ..Default::default()
        };
        assert_eq!(pick_nav_stop_idx(&stops, 0, Some(&tel_at_0), None, "r1"), 0);

        // Arrived at stop 1 -> advance to 1
        let tel_at_1 = TelemetryState {
            system: "Stanton".into(),
            loc: "Port Tressler".into(),
            ..Default::default()
        };
        assert_eq!(pick_nav_stop_idx(&stops, 0, Some(&tel_at_1), None, "r1"), 1);

        // Traveling in QT directly to stop 1 -> advance to 1
        let tel_qt_1 = TelemetryState {
            system: "Stanton".into(),
            loc: "Stanton System".into(),
            qt_state: "traveling".into(),
            qt_dest: "Port Tressler".into(),
            ..Default::default()
        };
        assert_eq!(pick_nav_stop_idx(&stops, 0, Some(&tel_qt_1), None, "r1"), 1);

        // Regex fallback on unpopulated AutoLoadCache
        let empty_cache = AutoLoadCache::default();
        assert!(empty_cache.stop_auto_load_by_name("Port Tressler", "", "", ""));
        assert!(!empty_cache.stop_auto_load_by_name("Shubin Mining Facility SCD-1", "", "", ""));
    }

    #[test]
    fn deep_space_omitted_or_zero_alt_does_not_climb_to_orbit() {
        let cache = AutoLoadCache::default();
        let stop_mt = json!({
            "name": "Port Tressler",
            "sys": "Stanton",
            "sell": [{"item": "Gold"}]
        });
        let stop_pyro = json!({
            "name": "Ruin Station",
            "sys": "Pyro",
            "sell": [{"item": "Gold"}]
        });

        // Omitted altitude (None) in deep space must NOT trigger "Climb to orbit".
        let tel_none = TelemetryState {
            system: "Stanton".into(),
            loc: "Stanton System".into(),
            in_ship: true,
            landed: Some(false),
            in_atmo: false,
            alt_m: None,
            radar_alt_m: None,
            ..Default::default()
        };
        let nav_none = build_nav_plan(
            &tel_none,
            Some(&stop_mt),
            "",
            "",
            "",
            None,
            &cache,
            Lang::En,
        );
        assert!(!nav_none.is_climb);
        assert_ne!(nav_none.step1, "Climb to orbit");
        assert_ne!(nav_none.badge_mode, "atmo");

        // Explicit 0.0 altitude in deep space (radar_alt_m=None) also must NOT trigger "Climb to orbit".
        let tel_zero = TelemetryState {
            alt_m: Some(0.0),
            ..tel_none.clone()
        };
        let nav_zero = build_nav_plan(
            &tel_zero,
            Some(&stop_pyro),
            "",
            "",
            "",
            None,
            &cache,
            Lang::En,
        );
        assert!(!nav_zero.is_climb);
        assert_eq!(nav_zero.step1, "Pyro Gateway");

        // Sea-level 0.0 altitude WITH radar_alt_m present IS low planetary flight -> Climb to orbit.
        let tel_surface_zero = TelemetryState {
            alt_m: Some(0.0),
            radar_alt_m: Some(15.0),
            ..tel_none
        };
        let nav_surface = build_nav_plan(
            &tel_surface_zero,
            Some(&stop_mt),
            "",
            "",
            "",
            None,
            &cache,
            Lang::En,
        );
        assert!(nav_surface.is_climb);
        assert_eq!(nav_surface.step1, "Climb to orbit");
    }

    #[test]
    fn qt_dist_zero_does_not_trigger_false_arrival_or_progress() {
        let cache = AutoLoadCache::default();
        let stop_mt = json!({
            "name": "Port Tressler",
            "sys": "Stanton",
            "sell": [{"item": "Gold"}]
        });
        let stop_pyro = json!({
            "name": "Ruin Station",
            "sys": "Pyro",
            "sell": [{"item": "Gold"}]
        });

        // Same-system qt_dist_m == Some(0.0) must NOT report at_final or near_final.
        let tel_same = TelemetryState {
            system: "Stanton".into(),
            loc: "Everus Harbor".into(),
            in_ship: false,
            qt_dest: "Port Tressler".into(),
            qt_dist_m: Some(0.0),
            ..Default::default()
        };
        let nav_same = build_nav_plan(
            &tel_same,
            Some(&stop_mt),
            "",
            "",
            "",
            None,
            &cache,
            Lang::En,
        );
        assert!(!nav_same.at_final);
        assert!(!nav_same.near_final);
        assert!(nav_same.show_dist.is_none());

        // Cross-system qt_dist_m == Some(0.0) pointing at gateway must NOT report at_gw.
        let tel_gw = TelemetryState {
            system: "Stanton".into(),
            loc: "Stanton System".into(),
            in_ship: true,
            landed: Some(false),
            qt_dest: "Pyro Gateway".into(),
            qt_dist_m: Some(0.0),
            ..Default::default()
        };
        let nav_gw = build_nav_plan(
            &tel_gw,
            Some(&stop_pyro),
            "",
            "",
            "",
            None,
            &cache,
            Lang::En,
        );
        assert!(!nav_gw.at_gw);
        assert!(!nav_gw.at_final);
        assert!(!nav_gw.near_final);
        assert!(nav_gw.show_dist.is_none());

        // update_leg_progress must ignore cross-system tel.qt_dist_m when nav.show_dist is None.
        let mut tracker = LegProgressTracker::default();
        let tel_cross_other = TelemetryState {
            in_ship: true,
            qt_state: "off".into(),
            qt_dist_m: Some(12_000.0),
            ..Default::default()
        };
        let nav_cross = NavPlan {
            cross_sys: true,
            step1: "Pyro Gateway".into(),
            show_dist: None,
            target_idx: 1,
            ..Default::default()
        };
        assert_eq!(update_leg_progress(&mut tracker, &nav_cross, &tel_cross_other), 0.0);
        assert!(tracker.start_dist.is_none());
    }

    #[test]
    fn standing_in_flying_ship_and_pick_nav_stop_idx_guards() {
        let cache = AutoLoadCache::default();
        let stops = vec![
            json!({ "name": "Everus Harbor", "sys": "Stanton" }),
            json!({ "name": "Port Tressler", "sys": "Stanton" }),
        ];

        // Standing up inside a flying ship (in_ship=false, landed=Some(false)) is NOT physically on site.
        let tel_stand_fly = TelemetryState {
            system: "Stanton".into(),
            loc: "Port Tressler".into(),
            in_ship: false,
            landed: Some(false),
            ..Default::default()
        };
        let nav = build_nav_plan(
            &tel_stand_fly,
            Some(&stops[1]),
            "",
            "",
            "",
            None,
            &cache,
            Lang::En,
        );
        assert!(!nav.at_final);
        assert_eq!(pick_nav_stop_idx(&stops, 0, Some(&tel_stand_fly), None, "r1"), 0);

        // Parked at Stop 1 before visiting/trading Stop 0 -> stay on Stop 0 when visit_tracker is present.
        let tel_landed_1 = TelemetryState {
            system: "Stanton".into(),
            loc: "Port Tressler".into(),
            in_ship: true,
            landed: Some(true),
            ..Default::default()
        };
        let mut vt = StopVisitTracker::new();
        assert_eq!(
            pick_nav_stop_idx(&stops, 0, Some(&tel_landed_1), Some(&vt), "r1"),
            0
        );

        // Once Stop 0 is traded, landing at Stop 1 advances to 1.
        vt.mark_trade_step("r1", "Everus Harbor", 0, "Everus Harbor");
        assert_eq!(
            pick_nav_stop_idx(&stops, 0, Some(&tel_landed_1), Some(&vt), "r1"),
            1
        );

        // Consecutive identical stops must NOT auto-skip step 0.
        let dup_stops = vec![
            json!({ "name": "Port Tressler", "sys": "Stanton" }),
            json!({ "name": "Port Tressler", "sys": "Stanton" }),
        ];
        vt.mark_trade_step("r-dup", "Port Tressler", 0, "Port Tressler");
        assert_eq!(
            pick_nav_stop_idx(&dup_stops, 0, Some(&tel_landed_1), Some(&vt), "r-dup"),
            0
        );
    }

    #[test]
    fn auto_load_cache_bare_bodies_sys_norm_and_empty_tx() {
        let mut cache = AutoLoadCache::default();
        let api_data = json!({
            "tx": [
                { "shop": "Stanton Gateway", "sys": "Pyro", "autoLoad": true },
                { "shop": "Nyx Gateway", "sys": "Pyro", "autoLoad": true },
                { "shop": "Pyro Gateway", "sys": "Stanton", "autoLoad": true },
                { "shop": "Pyro Gateway", "sys": "Nyx", "autoLoad": false },
                { "shop": "Lorville", "sys": "Stanton", "autoLoad": true },
                { "shop": "Port Tressler", "sys": "Stanton", "autoLoad": true }
            ]
        });
        cache.update_from_api_data(&api_data);
        assert!(cache.is_populated());

        // Bare system/body names must NEVER fuzzy-match gateway entries in `yes`.
        assert!(!cache.stop_auto_load_by_name("Stanton", "", "", ""));
        assert!(!cache.stop_auto_load_by_name("Nyx", "", "", ""));

        // Unnormalized "Nyx System" / "Stanton System" must normalize to hit sys_no / sys_yes.
        assert!(!cache.stop_auto_load_by_name("Pyro Gateway", "", "", "Nyx System"));
        assert!(cache.stop_auto_load_by_name("Pyro Gateway", "", "", "Stanton System"));

        // Surface outpost whose name contains a cached city must NOT fuzzy-match `yes`.
        assert!(!cache.stop_auto_load_by_name("HDMS-Edmond Lorville", "Hurston", "", "Stanton"));

        // Empty `tx: []` must NOT wipe an already-populated cache.
        cache.update_from_api_data(&json!({ "tx": [] }));
        assert!(cache.is_populated());
        assert!(cache.stop_auto_load_by_name("Port Tressler", "", "", "Stanton"));
        assert!(!cache.stop_auto_load_by_name("Pyro Gateway", "", "", "Nyx System"));
    }

    #[test]
    fn pick_nav_stop_idx_qt_and_cross_sys_same_stop_and_step1_auto_gate() {
        let stops = vec![
            json!({ "name": "Everus Harbor", "sys": "Stanton" }),
            json!({ "name": "Port Tressler", "sys": "Stanton" }),
        ];
        let tel_qt_1 = TelemetryState {
            system: "Stanton".into(),
            loc: "Stanton System".into(),
            in_ship: true,
            qt_state: "traveling".into(),
            qt_dest: "Port Tressler".into(),
            ..Default::default()
        };

        // QT to Stop 1 before visiting/trading Stop 0 must NOT skip Stop 0 when tracker is present.
        let mut vt = StopVisitTracker::new();
        assert_eq!(
            pick_nav_stop_idx(&stops, 0, Some(&tel_qt_1), Some(&vt), "r-qt"),
            0
        );
        vt.mark_trade_step("r-qt", "Everus Harbor", 0, "Everus Harbor");
        assert_eq!(
            pick_nav_stop_idx(&stops, 0, Some(&tel_qt_1), Some(&vt), "r-qt"),
            1
        );

        // Consecutive identical stops in the SAME system must NOT skip even during QT after trade.
        let dup_same_sys = vec![
            json!({ "name": "Port Tressler", "sys": "Stanton" }),
            json!({ "name": "Port Tressler", "sys": "Stanton" }),
        ];
        vt.mark_trade_step("r-dup-qt", "Port Tressler", 0, "Port Tressler");
        assert_eq!(
            pick_nav_stop_idx(&dup_same_sys, 0, Some(&tel_qt_1), Some(&vt), "r-dup-qt"),
            0
        );

        // Same gateway name in DIFFERENT systems (Stanton -> Nyx) is NOT same_stop:
        // once in Nyx and Stop 0 was traded, landing or QT-ing to Nyx Pyro Gateway advances to Stop 1.
        let cross_gw_stops = vec![
            json!({ "name": "Pyro Gateway", "sys": "Stanton" }),
            json!({ "name": "Pyro Gateway", "sys": "Nyx" }),
        ];
        let tel_nyx_gw_qt = TelemetryState {
            system: "Nyx".into(),
            loc: "Nyx System".into(),
            in_ship: true,
            qt_state: "traveling".into(),
            qt_dest: "Pyro Gateway".into(),
            ..Default::default()
        };
        vt.mark_trade_step_with_sys(
            "r-xgw",
            0,
            "Pyro Gateway",
            "Stanton",
            "Stanton_PyroGateway",
        );
        assert_eq!(
            pick_nav_stop_idx(&cross_gw_stops, 0, Some(&tel_nyx_gw_qt), Some(&vt), "r-xgw"),
            1
        );

        // build_nav_plan: cross-system QT toward local "Pyro Gateway" must NOT set step1_auto from remote dst_auto.
        let mut cache = AutoLoadCache::default();
        cache.update_from_api_data(&json!({
            "tx": [
                { "shop": "Pyro Gateway", "sys": "Nyx", "autoLoad": true },
                { "shop": "Pyro Gateway", "sys": "Stanton", "autoLoad": false }
            ]
        }));
        let tel_stanton_qt = TelemetryState {
            system: "Stanton".into(),
            loc: "Stanton System".into(),
            in_ship: true,
            landed: Some(false),
            qt_state: "traveling".into(),
            qt_dest: "Pyro Gateway".into(),
            qt_dist_m: Some(500_000.0),
            ..Default::default()
        };
        let nav = build_nav_plan(
            &tel_stanton_qt,
            Some(&cross_gw_stops[1]),
            "",
            "",
            "",
            None,
            &cache,
            Lang::En,
        );
        assert!(nav.cross_sys);
        assert!(nav.dst_auto_load);
        assert!(!nav.step1_auto_load);
    }

    #[test]
    fn resolve_astro_handles_rr_jp_hyphenated_and_reversed_gateways() {
        assert_eq!(
            resolve_astro("", &["RR_JP_Stanton_Pyro"]),
            ("Stanton".into(), "".into(), "".into())
        );
        assert_eq!(
            resolve_astro("", &["RR_JP_Pyro_Stanton"]),
            ("Pyro".into(), "".into(), "".into())
        );
        assert_eq!(
            resolve_astro("", &["RR_JP_Nyx_Pyro"]),
            ("Nyx".into(), "".into(), "".into())
        );
        assert_eq!(
            resolve_astro("", &["RR_JP_StantonPyro"]),
            ("Stanton".into(), "".into(), "".into())
        );
        assert_eq!(
            resolve_astro("", &["RR_JP_Stanton_Terra"]),
            ("Stanton".into(), "".into(), "".into())
        );
        assert_eq!(
            resolve_astro("", &["RR_JP_Terra_Stanton"]),
            ("".into(), "".into(), "".into())
        );

        // Hyphenated and reversed gateway labels must not leak destination system.
        assert_eq!(
            resolve_astro("", &["Pyro-Gateway"]),
            ("".into(), "".into(), "".into())
        );
        assert_eq!(
            resolve_astro("", &["Stanton-Pyro Jump-Point"]),
            ("".into(), "".into(), "".into())
        );
        assert_eq!(
            resolve_astro("", &["Gateway - Pyro"]),
            ("".into(), "".into(), "".into())
        );
        assert_eq!(
            resolve_astro("", &["Jump Point: Stanton"]),
            ("".into(), "".into(), "".into())
        );
        assert_eq!(
            resolve_astro("", &["Gateway - Pyro (Stanton)"]),
            ("Stanton".into(), "".into(), "".into())
        );
        assert_eq!(
            resolve_astro("", &["Jump-Point/Stanton-Pyro (Nyx)"]),
            ("Nyx".into(), "".into(), "".into())
        );

        // Extended bare body tokens prevent substring false positives.
        assert!(!norm_loc_match("Gateway", "Pyro Gateway"));
        assert!(!norm_loc_match("Outpost", "Shubin Outpost"));
        assert!(!norm_loc_match("Hangar", "Lorville Hangar"));
        assert!(!norm_loc_match("Pyro1", "Pyro1 Outpost"));
        assert!(!norm_loc_match("Nyx3", "Nyx3 Station"));
    }
}
