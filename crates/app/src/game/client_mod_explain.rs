//! Inspect an explicitly requested gameplay field on the actual map layers.
//! No simulation, AI or gameplay programs need to run to explain a value.

use super::{
    CheckOptions, Client, Selection, SetupHit, Target, VisitStep, build_mission_lobby,
    content_hash, mount,
};
use glasnost_convert::game::{LoadOptions, load_with_rules};
use glasnost_rules::{
    Resolved,
    explain::find_path,
    jsonc::Node,
    resolve::{Event, render_value},
};
use serde::Serialize;
use serde_json::Value;
use std::path::PathBuf;

/// The resolved value and the ordered writes that affected this one field.
#[derive(Debug, Serialize)]
pub struct Explanation {
    #[serde(flatten)]
    target: Target,
    rules_hash: String,
    path: Vec<String>,
    value: Option<Value>,
    history: Vec<Write>,
}

#[derive(Debug, Serialize)]
struct Write {
    layer: String,
    action: &'static str,
    value: Option<Value>,
    effective: bool,
}

impl Selection {
    /// Resolve every layout using the checker’s normal mission, map and generator choices.
    pub fn explain(&self, folder: PathBuf, query: &str) -> Result<Vec<Explanation>, String> {
        self.explain_with(&mut mount(folder)?, query)
    }

    /// Resolve layouts using explicit [`CheckOptions`] (e.g. `missions_only`).
    pub fn explain_with_options(
        &self,
        folder: PathBuf,
        query: &str,
        check_options: CheckOptions,
    ) -> Result<Vec<Explanation>, String> {
        self.explain_with_options_client(&mut mount(folder)?, query, check_options)
    }

    pub(super) fn explain_with(
        &self,
        c: &mut Client,
        query: &str,
    ) -> Result<Vec<Explanation>, String> {
        self.explain_with_options_client(c, query, CheckOptions::default())
    }

    pub(super) fn explain_with_options_client(
        &self,
        c: &mut Client,
        query: &str,
        check_options: CheckOptions,
    ) -> Result<Vec<Explanation>, String> {
        if query.is_empty()
            || query.len() > 512
            || query.ends_with('.')
            || query.chars().any(char::is_control)
        {
            return Err("Supply a dotted gameplay field, e.g. sim.weapons.IceNeedle.damage".into());
        }
        let mut sampled_meta = Vec::new();
        let mut unsampled = Vec::new();
        let mut warnings = Vec::new();
        self.visit_with_options(
            c,
            check_options,
            &mut sampled_meta,
            &mut unsampled,
            &mut warnings,
            |c, target, _trace_out, _warnings| {
                if let Some(mission_ref) = target.mission_ref.clone() {
                    let active =
                        self.0
                            .campaign_by_owner(&mission_ref.owner_id)
                            .ok_or_else(|| {
                                format!("campaign owner '{}' is not active", mission_ref.owner_id)
                            })?;
                    let mission = active
                        .campaign
                        .mission(&mission_ref.mission_id)
                        .ok_or_else(|| {
                            format!(
                                "campaign '{}' does not declare mission '{}'",
                                mission_ref.owner_id, mission_ref.mission_id
                            )
                        })?;
                    let (_map_idx, local_map) = self
                        .0
                        .mission_map(&mission_ref.owner_id, &mission_ref.map_name)
                        .ok_or_else(|| {
                            format!(
                                "map '{}' not found in owner ZIP '{}'",
                                mission_ref.map_name, mission_ref.owner_id
                            )
                        })?;
                    let install = c.install.as_ref().ok_or("Missing base game")?;
                    let (lobby, _) =
                        build_mission_lobby(&self.0, &install.setup, mission, &local_map.entry)?;
                    let mut vfs = c.vfs.clone().ok_or("Missing game files")?;
                    let bytes = local_map.bytes.clone();
                    if content_hash(&bytes) != target.map {
                        return Err("The selected mission layout changed while loading".into());
                    }
                    let loaded = pollster::block_on(Box::pin(load_with_rules(
                        &mut vfs,
                        bytes,
                        target.map.clone(),
                        lobby.layers,
                        LoadOptions::for_play(),
                        &self.0.rules,
                    )));
                    let resolved = loaded.inputs.resolved?;
                    return describe(target, &resolved, query).map(VisitStep::Keep);
                }
                let setup = c.shell.setup.as_ref().ok_or("Cannot open setup")?;
                let install = c.install.as_ref().ok_or("Missing base game")?;
                let lobby = setup
                    .lobby(&install.setup, c.map_list.entries())
                    .map_err(|why| why.to_string())?;
                let file = c.map_source(lobby.map).ok_or("Cannot select the map")?;
                let mut vfs = c.vfs.clone().ok_or("Missing game files")?;
                let bytes = pollster::block_on(file.read(&vfs))
                    .map_err(|_| "Cannot read the selected map")?;
                if content_hash(&bytes) != target.map {
                    return Err("The selected layout changed while loading".into());
                }
                // Match the regular game's resolver. It retains patch origins while
                // omitting private import history and the installed file paths.
                let loaded = pollster::block_on(Box::pin(load_with_rules(
                    &mut vfs,
                    bytes,
                    target.map.clone(),
                    lobby.layers,
                    LoadOptions::for_play(),
                    &self.0.rules,
                )));
                let resolved = loaded.inputs.resolved?;
                c.setup_press(SetupHit::Back);
                describe(target, &resolved, query).map(VisitStep::Keep)
            },
        )
    }
}

fn describe(target: Target, rules: &Resolved, query: &str) -> Result<Explanation, String> {
    let path = field_path(rules, query)?;
    let value = path.iter().try_fold(&rules.tree, |n, k| n.get(k));
    if value.and_then(Node::members).is_some() {
        return Err("Select a single field, not a rules section or record".into());
    }
    let value = value.map(|node| field_value(&render_value(node)));
    let origins = rules.provenance.get(&path);
    let mut history: Vec<_> = origins
        .iter()
        .enumerate()
        .map(|(index, origin)| {
            let action = match origin.event {
                Event::Removed => "removed",
                Event::Set => "set",
                Event::SetOperation => "set operation",
                Event::Inherited(_) => "inherited",
                Event::Imported => "imported",
            };
            Write {
                // The archive loader labels each rules file with the mod name and
                // one-based position. Never print an imported file name or path.
                layer: if origin.layer == "user rules" {
                    origin.file.clone()
                } else {
                    origin.layer.clone()
                },
                action,
                value: (!matches!(origin.event, Event::Removed | Event::Imported))
                    .then(|| field_value(&origin.detail)),
                effective: index + 1 == origins.len(),
            }
        })
        .collect();
    // Live play does not retain private INI provenance. A resolved field
    // without an explicit write still has a useful, known source.
    if history.is_empty() && value.is_some() {
        history.push(Write {
            layer: "Base game or map".into(),
            action: "base",
            value: value.clone(),
            effective: true,
        });
    }
    Ok(Explanation {
        target,
        rules_hash: rules.sim_rules_hash.clone(),
        path,
        value,
        history,
    })
}

fn field_value(detail: &str) -> Value {
    // Leaf writes are JSON. Keep any diagnostic notes as text.
    serde_json::from_str(detail).unwrap_or_else(|_| Value::String(detail.to_owned()))
}

fn field_path(rules: &Resolved, query: &str) -> Result<Vec<String>, String> {
    if !matches!(query, "sides" | "colours")
        && !query.starts_with("sim.")
        && !query.starts_with("globals.quirks.")
    {
        return Err("Choose a field under sim or globals.quirks, or sides or colours".into());
    }
    if let Some(path) = find_path(&rules.tree, query)
        && path.join(".") == query
    {
        return Ok(path);
    }
    // A null tombstone disappears from the resolved tree. Look up its exact
    // recorded path, including any dots inside a rules ID.
    let mut removed = rules.provenance.below(&[]).filter(|(p, entries)| {
        matches!(entries.last().map(|o| &o.event), Some(Event::Removed)) && p.join(".") == query
    });
    let (path, _) = removed
        .next()
        .ok_or("Unknown gameplay field. Check the ID and spelling.")?;
    if removed.next().is_some() {
        return Err("Ambiguous removed field".into());
    }
    Ok(path.clone())
}
