//! Compile action references against the final indexed simulation tables.
//! No world, object creation or script execution is needed at this stage.

use glasnost_rules::mod_actions::{Action, Actor, ActorKind, Effect, ModActions, TargetKind};
use glasnost_rules::schema::Ruleset;

use crate::econ::TypeRef;
use crate::occupancy::UnitEntry;
use crate::rules::{Kind, Locomotor, SimRules};

#[derive(Clone, Debug)]
pub(crate) struct Catalog {
    pub defs: ModActions,
    pub resolved: Vec<Resolved>,
}

/// Parallel to the action list. No filtering or sorting can change order IDs.
#[derive(Clone, Debug, Default)]
pub(crate) struct Resolved {
    pub actors: Vec<TypeRef>,
    pub types: Vec<TypeRef>,
    pub kind: Option<Kind>,
    pub spawn: Option<TypeRef>,
    pub weapon: Option<u32>,
}

fn kind(k: ActorKind) -> Kind {
    match k {
        ActorKind::Infantry => Kind::Infantry,
        ActorKind::Vehicle => Kind::Vehicle,
        ActorKind::Aircraft => Kind::Aircraft,
        ActorKind::Building => Kind::Building,
    }
}

fn type_ref(r: &SimRules, actor: &Actor) -> Result<TypeRef, &'static str> {
    // spec: S-0004 (registration indices within a kind)
    let kind = kind(actor.kind);
    let index = r.index_of(kind, &actor.type_name).ok_or("unknown type")?;
    Ok(TypeRef { kind, index })
}

impl Catalog {
    pub(crate) fn compile(defs: &ModActions, raw: &Ruleset, r: &SimRules) -> Result<Self, String> {
        // SimRules::new also accepts direct Rust data, bypassing JSONC.
        defs.validate(raw).map_err(|e| e.to_string())?;
        let mut resolved = Vec::with_capacity(defs.actions.len());
        for (i, action) in defs.actions.iter().enumerate() {
            let item = Resolved::compile(r, action).map_err(|why| {
                format!("sim.general.mod_actions.actions.{i} ({}): {why}", action.id)
            })?;
            resolved.push(item);
        }
        Ok(Self {
            defs: defs.clone(),
            resolved,
        })
    }
}

impl Resolved {
    fn compile(r: &SimRules, action: &Action) -> Result<Self, &'static str> {
        let resolve = |list: &[Actor]| {
            list.iter()
                .map(|a| type_ref(r, a))
                .collect::<Result<Vec<_>, _>>()
        };
        let mut out = Self {
            actors: resolve(&action.actors)?,
            ..Self::default()
        };
        match &action.effect {
            Effect::Speed { types, .. } | Effect::Firepower { types, .. } => {
                out.types = resolve(types)?;
                if matches!(action.effect, Effect::Speed { .. })
                    && out.types.iter().any(|t| {
                        t.kind != Kind::Vehicle
                            || !matches!(
                                r.unit(t.kind, t.index).map(|u| u.locomotor),
                                Some(Locomotor::Drive | Locomotor::Hover)
                            )
                    })
                {
                    return Err("speed requires drive or hover vehicles");
                }
            }
            Effect::Discount {
                types,
                kind: selector,
                ..
            } => {
                out.types = resolve(types)?;
                out.kind = selector.map(kind);
                // spec: S-0402 claim 18, S-0404 claim 2. A bundled unit's
                // eligibility depends on the price recorded for the building.
                let production = &r.econ.production;
                if out
                    .types
                    .iter()
                    .any(|&t| production.of(t).is_none_or(|p| p.free_unit.is_some()))
                {
                    return Err("a discount cannot name a building with a free unit");
                }
                let eligible = match out.kind {
                    None => !out.types.is_empty(),
                    Some(Kind::Infantry) => !production.infantry.is_empty(),
                    Some(Kind::Vehicle) => !production.vehicles.is_empty(),
                    Some(Kind::Aircraft) => !production.aircraft.is_empty(),
                    Some(Kind::Building) => {
                        production.buildings.iter().any(|p| p.free_unit.is_none())
                    }
                    Some(Kind::Terrain) => false,
                };
                if !eligible {
                    return Err("discount has no eligible production types");
                }
            }
            Effect::Spawn { unit } => {
                let t = type_ref(r, unit)?;
                let u = r.unit(t.kind, t.index).ok_or("expected a mobile type")?;
                // spec: S-0209 claims 4–5. Only these ground types support
                // the empty-cell preflight without a speculative allocation.
                if !r.is_spawnable_mobile(t.kind, t.index)
                    || !matches!(
                        (t.kind, u.locomotor),
                        (Kind::Infantry, Locomotor::Walk) | (Kind::Vehicle, Locomotor::Drive)
                    )
                    || u.class.is_none()
                    || !UnitEntry::of(r, t.kind, Some(u)).fast_ground_ok
                {
                    return Err(
                        "spawn needs living walking infantry or an unrestricted drive vehicle",
                    );
                }
                // spec: S-0611 F5 (initial descendants included)
                // nocite: design: #632 per-reinforcement allocation limit
                if r.creation_set_sizes
                    .get(&(t.kind, t.index))
                    .copied()
                    .unwrap_or(1)
                    > 16
                {
                    return Err("spawn creates more than 16 objects");
                }
                out.spawn = Some(t);
            }
            Effect::Weapon { name } => {
                let &weapon = r.combat.weapon_index.get(name).ok_or("unknown weapon")?;
                let has_target = action.target == TargetKind::Unit;
                if !r.trigger_weapon_supported(weapon, has_target) {
                    return Err("unsupported weapon or target for a trigger without a firer");
                }
                // spec: S-0303 claim 2 and S-0519 claim 7. A disarm needs
                // a bomb at application but does not use area damage.
                let h = r
                    .combat
                    .warhead_of(weapon)
                    .ok_or("weapon has no resolved warhead")?;
                if !h.bomb_disarm && r.combat.weapon(weapon).damage == 0 {
                    return Err("ordinary weapon has zero damage");
                }
                out.weapon = Some(weapon);
            }
            Effect::Heal { .. } | Effect::Reveal { .. } | Effect::Grant { .. } | Effect::Custom => {
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit;
    use glasnost_rules::mod_actions::{ActionKind, Cost, Relation};
    use glasnost_rules::sim::{
        BuildingType, LandType, Locomotor as RawLocomotor, UpgradeEffect, UpgradeOffer, Upgrades,
        WarheadType, WeaponType,
    };

    fn actor(kind: ActorKind, name: &str) -> Actor {
        Actor {
            kind,
            type_name: name.to_owned(),
        }
    }

    fn action(id: &str, target: TargetKind, effect: Effect) -> Action {
        Action {
            id: id.into(),
            label: id.into(),
            tooltip: None,
            icon: None,
            hotkey: None,
            choice_only: false,
            kind: if target == TargetKind::None {
                ActionKind::Doctrine
            } else {
                ActionKind::Ability
            },
            actors: vec![],
            requires: vec![],
            exclusive_group: None,
            cost: None,
            cooldown_ticks: 0,
            charges: None,
            target,
            relation: (target == TargetKind::Unit).then_some(Relation::Enemy),
            range: None,
            effect,
        }
    }

    fn compile(r: &Ruleset, actions: Vec<Action>) -> Result<Catalog, String> {
        let mut r = r.clone();
        r.sim.general.mod_actions = Some(ModActions {
            xp_per_kill: None,
            resources: vec![],
            actions,
        });
        let rules = SimRules::new(&r, "synthetic");
        rules.validate_mod_actions()?;
        Ok(rules.action_catalog().unwrap().clone())
    }

    #[test]
    fn absence_is_valid_but_direct_invalid_data_retains_the_error() {
        let mut r = testkit::ruleset();
        let base = SimRules::new(&r, "synthetic");
        assert!(base.action_catalog().is_none());
        base.validate_mod_actions().unwrap();
        r.sim.general.mod_actions = Some(ModActions {
            xp_per_kill: None,
            resources: vec![],
            actions: vec![],
        });
        let bad = SimRules::new(&r, "synthetic");
        assert!(bad.action_catalog().is_none());
        assert!(
            bad.validate_mod_actions()
                .unwrap_err()
                .contains("mod_actions.actions")
        );
    }

    #[test]
    fn order_and_kind_are_preserved_across_resolution() {
        // spec: S-0004 (registration indices within a kind)
        let mut r = testkit::ruleset();
        r.registries.insert("buildings".into(), vec!["CART".into()]);
        let mut repair = action("repair", TargetKind::SelfActor, Effect::Heal { amount: 2 });
        repair.actors = vec![
            actor(ActorKind::Vehicle, "BUGGY"),
            actor(ActorKind::Building, "CART"),
        ];
        let shot = action(
            "power",
            TargetKind::None,
            Effect::Firepower {
                types: vec![actor(ActorKind::Vehicle, "CART")],
                percent: 5,
            },
        );
        let c = compile(&r, vec![repair.clone(), shot.clone()]).unwrap();
        assert_eq!(
            c.resolved[0].actors,
            [
                TypeRef {
                    kind: Kind::Vehicle,
                    index: 2
                },
                TypeRef {
                    kind: Kind::Building,
                    index: 0
                }
            ]
        );
        let reordered = compile(&r, vec![shot, repair]).unwrap();
        assert_eq!(c.resolved[0].actors, reordered.resolved[1].actors);
        assert_eq!(
            reordered.resolved[0].types,
            [TypeRef {
                kind: Kind::Vehicle,
                index: 0
            }]
        );
    }

    #[test]
    fn all_sixty_four_legacy_vehicle_indices_fit_one_doctrine() {
        let mut r = testkit::ruleset();
        let names: Vec<_> = (0..64).map(|i| format!("Mover{i}")).collect();
        let template = r.sim.vehicles["CART"].clone();
        for n in &names {
            r.sim.vehicles.insert(n.clone(), template.clone());
        }
        r.registries.insert("vehicles".into(), names.clone());
        r.sim.general.upgrades = Some(Upgrades {
            tanks: names.clone(),
            xp_per_kill: 1,
            offers: vec![UpgradeOffer {
                effect: UpgradeEffect::TankSpeed,
                cost: 9,
                percent: 4,
            }],
        });
        let types = names.iter().map(|n| actor(ActorKind::Vehicle, n)).collect();
        let mut speed = action(
            "speed",
            TargetKind::None,
            Effect::Speed { types, percent: 4 },
        );
        speed.cost = Some(Cost::Xp(9));
        let c = compile(&r, vec![speed]).unwrap();
        let legacy = SimRules::new(&r, "synthetic").upgrades.unwrap();
        assert_eq!(
            c.resolved[0]
                .types
                .iter()
                .map(|t| t.index)
                .collect::<Vec<_>>(),
            legacy.tanks.into_iter().collect::<Vec<_>>()
        );
    }

    #[test]
    fn discounts_require_an_eligible_production_type() {
        // spec: S-0402 claim 18, S-0404 claim 2
        let mut r = testkit::ruleset();
        let whole = action(
            "sale",
            TargetKind::None,
            Effect::Discount {
                types: vec![],
                kind: Some(ActorKind::Building),
                percent: 8,
            },
        );
        assert!(compile(&r, vec![whole.clone()]).is_err());
        r.registries.insert("buildings".into(), vec!["Nest".into()]);
        let mut b = BuildingType::default();
        b.econ.free_unit = Some("CART".into());
        r.sim.buildings.insert("Nest".into(), b);
        assert!(compile(&r, vec![whole.clone()]).is_err());
        r.registries
            .get_mut("buildings")
            .unwrap()
            .push("Store".into());
        let c = compile(&r, vec![whole]).unwrap();
        assert_eq!(c.resolved[0].kind, Some(Kind::Building));
        let single = action(
            "sale",
            TargetKind::None,
            Effect::Discount {
                types: vec![actor(ActorKind::Building, "Nest")],
                kind: None,
                percent: 8,
            },
        );
        assert!(compile(&r, vec![single]).unwrap_err().contains("free unit"));
    }

    #[test]
    fn reinforcements_require_supported_ground_types_and_count_descendants() {
        // spec: S-0209 claims 4–5, S-0611 F5, S-0506 claim 1
        let mut r = testkit::ruleset();
        let spawn = action(
            "arrive",
            TargetKind::Cell,
            Effect::Spawn {
                unit: actor(ActorKind::Vehicle, "CART"),
            },
        );
        let c = compile(&r, vec![spawn.clone()]).unwrap();
        assert_eq!(
            c.resolved[0].spawn,
            Some(TypeRef {
                kind: Kind::Vehicle,
                index: 0
            })
        );
        for case in ["dead", "hover", "restricted", "class"] {
            let mut bad = r.clone();
            let u = bad.sim.vehicles.get_mut("CART").unwrap();
            match case {
                "dead" => u.strength = Some(0),
                "hover" => u.locomotor = Some(RawLocomotor::Hover),
                "restricted" => u.movement_restricted_to = Some(LandType::Road),
                _ => u.locomotion_class = None,
            }
            assert!(compile(&bad, vec![spawn.clone()]).is_err(), "{case}");
        }
        r.registries.insert("aircraft".into(), vec!["Scout".into()]);
        let u = r.sim.vehicles.get_mut("CART").unwrap();
        u.combat.spawns = Some("Scout".into());
        u.combat.spawns_number = Some(15);
        compile(&r, vec![spawn.clone()]).unwrap();
        r.sim.vehicles.get_mut("CART").unwrap().combat.spawns_number = Some(16);
        assert!(compile(&r, vec![spawn]).unwrap_err().contains("16 objects"));
    }

    #[test]
    fn triggers_require_effective_weapons_and_disarm_requires_an_object() {
        // spec: S-0303 claim 2, S-0514 claim 20, S-0519 claim 7
        let mut r = testkit::ruleset();
        let effect = Effect::Weapon {
            name: "Pulse".into(),
        };
        let cell = action("burst", TargetKind::Cell, effect.clone());
        let unit = action("disarm", TargetKind::Unit, effect);
        r.sim.weapons.insert(
            "Pulse".into(),
            WeaponType {
                warhead: Some("Wave".into()),
                damage: Some(6),
                ..Default::default()
            },
        );
        assert!(
            compile(&r, vec![cell.clone()])
                .unwrap_err()
                .contains("warhead")
        );
        r.sim.warheads.insert("Wave".into(), WarheadType::default());
        let c = compile(&r, vec![cell.clone()]).unwrap();
        assert_eq!(c.resolved[0].weapon, Some(0));
        r.sim.warheads.get_mut("Wave").unwrap().mind_control = Some(true);
        assert!(compile(&r, vec![unit.clone()]).is_err());
        r.sim.warheads.get_mut("Wave").unwrap().mind_control = None;
        r.sim.weapons.get_mut("Pulse").unwrap().damage = Some(0);
        assert!(
            compile(&r, vec![unit.clone()])
                .unwrap_err()
                .contains("zero damage")
        );
        r.sim.warheads.get_mut("Wave").unwrap().bomb_disarm = Some(true);
        assert!(compile(&r, vec![cell]).is_err());
        compile(&r, vec![unit]).unwrap();
    }
}
