//! Copy player-visible facts. Only the translator gets the parallel lists
//! of engine identities. Truncation and sorting happen after filtering.

use std::collections::BTreeSet;

use glasnost_map::CellXY;
use glasnost_sim::cloak::view as cloak;
use glasnost_sim::combat::damage;
use glasnost_sim::econ::{TypeRef, production, resource, setup, shroud, sidebar, tech};
use glasnost_sim::rules::{Behaviour, FactoryKind, Kind};
use glasnost_sim::targeting;
use glasnost_sim::world::{AiDifficulty, HouseRole, ObjectId, World};

use crate::scripted::{self, Role};
use crate::scripts::View;

pub(super) const PIECES: usize = 256; // nocite: design: own AI, per-list observation budget
pub(super) const ICONS: usize = 192; // nocite: design: own AI, sidebar budget
pub(super) const ORE: usize = 64; // nocite: design: own AI, resource samples
const NAME_BYTES: usize = 96; // nocite: design: own AI, bound copied type names

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Label {
    pub kind: &'static str,
    pub role: &'static str,
    pub name: String,
}

fn label(w: &World, t: TypeRef) -> Label {
    let name = scripted::name_of(w, t);
    let kind = match t.kind {
        Kind::Building => "building",
        Kind::Vehicle => "vehicle",
        Kind::Infantry => "infantry",
        Kind::Aircraft => "aircraft",
        _ => "other",
    };
    let role = if let Some(hint) = scripted::ai_role_hint(w, t) {
        use glasnost_rules::sim::AiRole;
        let valid = match t.kind {
            Kind::Building => hint.valid_for_building(),
            Kind::Vehicle | Kind::Infantry | Kind::Aircraft => hint.valid_for_unit(),
            _ => false,
        };
        if !valid {
            "other"
        } else {
            match hint {
                AiRole::Mcv => "mcv",
                AiRole::Yard => "yard",
                AiRole::Power => "power",
                AiRole::Refinery => "refinery",
                AiRole::Barracks => "barracks",
                AiRole::Factory => "factory",
                AiRole::Harvester => "harvester",
                AiRole::Army => "army",
                AiRole::Other => "other",
            }
        }
    } else if scripted::deploys_into_yard(w, t.kind, t.index) {
        "mcv"
    } else {
        match scripted::role_of(w, t) {
            Some(Role::Yard) => "yard",
            Some(Role::Power) => "power",
            Some(Role::Refinery) => "refinery",
            Some(Role::Factory(FactoryKind::Infantry)) => "barracks",
            Some(Role::Factory(FactoryKind::Vehicle)) => "factory",
            Some(Role::Harvester) => "harvester",
            Some(Role::Army) => "army",
            _ => "other",
        }
    };
    Label {
        kind,
        role,
        name: name[..name.floor_char_boundary(NAME_BYTES)].to_owned(),
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Piece {
    pub at: CellXY,
    pub label: Label,
    pub relation: &'static str,
    pub status: Option<(i32, bool)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Icon {
    pub label: Label,
    pub price: i32,
    pub queued: i32,
    pub state: Option<sidebar::IconState>,
    pub available: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Snapshot {
    pub tick: i32,
    pub level: AiDifficulty,
    pub credits: i32,
    pub output: i32,
    pub drain: i32,
    pub starting_credits: i32,
    pub bases: bool,
    pub crates: bool,
    pub build_off_ally: bool,
    pub redeploy: bool,
    pub short_game: bool,
    pub superweapons: bool,
    pub own: Vec<Piece>,
    pub contacts: Vec<Piece>,
    pub icons: Vec<Icon>,
    pub ore: Vec<CellXY>,
}

pub(super) struct Handles {
    pub own: Vec<ObjectId>,
    pub contacts: Vec<ObjectId>,
    pub icons: Vec<TypeRef>,
}

// Sort on public values, with the private id breaking ties only between
// identical observations. Keep room for the base in a very large army.
#[derive(Default)]
struct Visible(BTreeSet<(bool, Piece, ObjectId)>);

impl Visible {
    fn add(&mut self, piece: Piece, id: ObjectId) {
        let base = matches!(piece.label.role, "mcv" | "yard");
        self.0.insert((!base, piece, id));
        if self.0.len() > PIECES {
            self.0.pop_last();
        }
    }

    fn finish(self) -> (Vec<Piece>, Vec<ObjectId>) {
        self.0.into_iter().map(|(_, p, id)| (p, id)).unzip()
    }
}

pub(super) fn observe(view: &View<'_>, level: AiDifficulty) -> (Snapshot, Handles) {
    let (w, h) = (view.world(), view.house());
    let me = &w.houses[usize::from(h.0)];
    let mut own = Visible::default();
    let mut contacts = Visible::default();
    for o in w.objects.values() {
        let id = o.id;
        let mine = o.owner == Some(h);
        // spec: S-0409, S-0406 claim 2, S-0214 Terms and claim 35 (d), S-0516 claims 26–37.
        // Match normal play, even during Watch. Do not expose the real
        // identity of a unit currently shown as its disguise.
        if o.health <= 0
            || !view.sees(id)
            || !targeting::selectable_by(w, id, Some(h))
            || cloak::look(w, id, Some(h)) == cloak::Look::Hidden
            || (!mine
                && (w.dummy_spares(Some(h), o.owner)
                    || !crate::explored_part(w, h, o)
                    || !targeting::findable(w, id, Some(h))
                    || cloak::shown_disguise(w, id, Some(h)).is_some()))
        {
            continue;
        }
        let relation = match o.owner {
            _ if mine => "own",
            Some(other) if me.allied_with(other) => "ally",
            Some(other) if w.houses[usize::from(other.0)].role == HouseRole::Player => "enemy",
            _ => "neutral",
        };
        let status = mine.then(|| {
            let strength = i64::from(damage::strength(w, id).max(1));
            let health = (100 * i64::from(o.health) / strength).min(100) as i32; // nocite: design: own AI, health bar percent
            // No target lookup. A stale target can be out of sight.
            let resting = matches!(
                o.beh.current,
                None | Some(Behaviour::Guard | Behaviour::AreaGuard | Behaviour::Stop)
            );
            (health, resting)
        });
        let p = Piece {
            at: o.pos.cell(),
            label: label(w, tech::type_of(o)),
            relation,
            status,
        };
        if mine {
            own.add(p, id);
        } else {
            contacts.add(p, id);
        }
    }
    let (own, actors) = own.finish();
    let (contacts, targets) = contacts.finish();
    // spec: S-0411 claims 3, 7–8. The same cameos, prices and clocks as the sidebar.
    let mut offers = sidebar::icons(w, h);
    offers.truncate(ICONS);
    let icons = offers
        .iter()
        .map(|&t| Icon {
            label: label(w, t),
            price: production::price(w, h, t),
            queued: sidebar::queue_count(w, h, t).unwrap_or_default(),
            state: sidebar::icon_state(w, h, t),
            available: !sidebar::darkened(w, h, t),
        })
        .collect();
    let ore = w
        .cells
        .grid
        .iter()
        .filter_map(|(c, cell)| {
            (cell.overlay != glasnost_map::NO_OVERLAY
                && shroud::explored(w, h, c)
                && resource::resource_at(w, c).is_some())
            .then_some(c)
        })
        .take(ORE)
        .collect();
    let snapshot = Snapshot {
        tick: view.tick(),
        level,
        credits: production::available_credits(w, h),
        output: me.econ.power.output,
        drain: me.econ.power.drain,
        starting_credits: setup::credits_setting(w),
        bases: setup::bases(w),
        crates: setup::crates(w),
        build_off_ally: setup::build_off_ally(w),
        redeploy: setup::redeploy(w),
        short_game: setup::short_game(w),
        superweapons: setup::superweapons_allowed(w),
        own,
        contacts,
        icons,
        ore,
    };
    (
        snapshot,
        Handles {
            own: actors,
            contacts: targets,
            icons: offers,
        },
    )
}
