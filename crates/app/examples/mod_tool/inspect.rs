//! Shared parsing for the ordered mod selection used by check and explain.
use super::native::USAGE;
use glasnost_app::game::client::mod_check::{CheckOptions, Options, Selection};
use glasnost_app::game::mod_package::ModInput;
use serde_json::{Value, json};
use std::path::PathBuf;

#[derive(Debug)]
struct Inputs<'a> {
    mods: Vec<ModInput>,
    base: Option<&'a str>,
    options: Options<'a>,
    check_options: CheckOptions,
}

fn parse(args: &[String], explain: bool) -> Result<Inputs<'_>, String> {
    let mut mods = Vec::new();
    let mut base = None;
    let mut positional = Vec::new();
    let mut seed = None;
    let mut ticks = None;
    let mut missions_only = false;
    let mut flags = true;
    let mut args = args.iter().map(String::as_str);
    while let Some(arg) = args.next() {
        let mut value = || {
            args.next()
                .filter(|s| !s.starts_with("--") && !s.is_empty())
                .ok_or(USAGE)
        };
        match arg {
            "--" if flags => flags = false,
            "--mod" if flags => mods.push(ModInput::Zip(PathBuf::from(value()?))),
            "--mod-dir" if flags => mods.push(ModInput::Dir(PathBuf::from(value()?))),
            "--game-dir" if flags && base.is_none() => base = Some(value()?),
            "--missions-only" if flags && !missions_only => missions_only = true,
            "--seed" if flags && !explain && seed.is_none() => {
                seed = Some(
                    value()?
                        .parse::<u32>()
                        .map_err(|_| "Use --seed from 0 to 4294967295")?,
                );
            }
            "--ticks" if flags && !explain && ticks.is_none() => {
                ticks = Some(
                    value()?
                        .parse::<u32>()
                        .ok()
                        .filter(|n| (1..=1_000_000).contains(n))
                        .ok_or("Use --ticks between 1 and 1000000")?,
                );
            }
            _ if flags && arg.starts_with("--") => return Err(USAGE.into()),
            _ if mods.is_empty() => mods.push(ModInput::Zip(PathBuf::from(arg))),
            _ => positional.push(arg),
        }
    }
    if mods.is_empty() {
        return Err(USAGE.into());
    }
    let mut positional = positional.into_iter();
    let base = base.or_else(|| positional.next());
    if base.is_none() && (explain || ticks.is_some() || seed.is_some() || missions_only) {
        return Err("Supply a game folder to inspect rules or run a skirmish".into());
    }
    let countries = match (positional.next(), positional.next(), positional.next()) {
        (None, None, None) => None,
        (Some(you), Some(cpu), None) if !explain => Some([you, cpu]),
        _ => return Err(USAGE.into()),
    };
    if missions_only && countries.is_some() {
        return Err(
            "Mission checks use scenario houses and do not accept country overrides".into(),
        );
    }
    let defaults = Options::default();
    let options = Options {
        countries,
        seed: seed.unwrap_or(defaults.seed),
        ticks: ticks.unwrap_or(defaults.ticks),
    };
    Ok(Inputs {
        mods,
        base,
        options,
        check_options: CheckOptions { missions_only },
    })
}

pub fn run(args: &[String], query: Option<&str>) -> Result<Value, String> {
    let input = parse(args, query.is_some())?;
    let selection = Selection::read_inputs(&input.mods)?;
    let (scope, mut report) = match (input.base, query) {
        (Some(base), Some(query)) => (
            "explain",
            json!({
                "query": query,
                "matches": selection.explain_with_options(base.into(), query, input.check_options)?
            }),
        ),
        // Serialize the entire CheckReport so matches, optional coverage,
        // and non-fatal skirmish/mission warnings use the public checker's schema.
        (Some(base), None) => (
            if input.check_options.missions_only {
                "missions"
            } else {
                "skirmish"
            },
            json!(selection.check_with_options(base.into(), input.options, input.check_options)?),
        ),
        (None, _) => ("archive", json!({"matches":[]})),
    };
    report["ok"] = json!(true);
    report["name"] = json!(selection.name());
    report["mods"] = json!(selection.names());
    report["notices"] = json!(selection.notices());
    if let Some(metadata) = selection.metadata() {
        report["metadata"] = json!(metadata);
    }
    if let Some(campaigns) = selection.campaigns() {
        report["campaigns"] = json!(campaigns);
    }
    report["scope"] = json!(scope);
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(s: &str) -> Vec<String> {
        s.split_whitespace().map(str::to_owned).collect()
    }

    #[test]
    fn old_positionals_and_repeated_desktop_flags_use_the_same_order() {
        for args in [
            "a.zip dir West East --mod b.zip --mod c.zip --seed 0 --ticks 91",
            "--mod a.zip --ticks 91 --mod b.zip --game-dir dir --mod c.zip --seed 0 West East",
            "a.zip --mod b.zip --mod c.zip dir --seed 0 --ticks 91 West East",
        ] {
            let args = words(args);
            let input = parse(&args, false).unwrap();
            assert_eq!(
                input.mods,
                [
                    ModInput::Zip("a.zip".into()),
                    ModInput::Zip("b.zip".into()),
                    ModInput::Zip("c.zip".into()),
                ]
            );
            assert_eq!(input.base, Some("dir"));
            assert_eq!(input.options.countries, Some(["West", "East"]));
            assert_eq!(input.options.ticks, 91);
            assert_eq!(input.options.seed, 0);
            assert!(!input.check_options.missions_only);
        }
        let mixed = words("--mod-dir mod_a --mod b.zip --mod-dir mod_c dir West East");
        let input = parse(&mixed, false).unwrap();
        assert_eq!(
            input.mods,
            [
                ModInput::Dir("mod_a".into()),
                ModInput::Zip("b.zip".into()),
                ModInput::Dir("mod_c".into()),
            ]
        );
        assert_eq!(input.base, Some("dir"));
        assert_eq!(input.options.countries, Some(["West", "East"]));

        let explain_dir = words("--mod-dir mod_a --game-dir dir --missions-only");
        let input = parse(&explain_dir, true).unwrap();
        assert_eq!(input.mods, [ModInput::Dir("mod_a".into())]);
        assert_eq!(input.base, Some("dir"));
        assert!(input.check_options.missions_only);

        let missions = words("camp.zip dir --missions-only --ticks 25 --seed 7");
        let input = parse(&missions, false).unwrap();
        assert!(input.check_options.missions_only);
        assert_eq!(input.options.ticks, 25);
        assert_eq!(input.options.seed, 7);
        assert_eq!(input.options.countries, None);

        let args = words("a.zip dir");
        let input = parse(&args, false).unwrap();
        assert_eq!((input.options.ticks, input.options.seed), (90, 193));
        let args = words("a.zip dir --ticks 1000000 --seed 4294967295");
        let input = parse(&args, false).unwrap();
        assert_eq!(
            (input.options.ticks, input.options.seed),
            (1_000_000, u32::MAX)
        );
    }

    #[test]
    fn malformed_or_ignored_options_fail_before_io() {
        for args in [
            "",
            "--mod",
            "--mod-dir",
            "a.zip --mod --seed 10",
            "a.zip --mod-dir --seed 10",
            "a.zip dir West",
            "a.zip dir --oops",
            "a.zip --ticks 1",
            "a.zip --seed 1",
            "a.zip --missions-only",
            "a.zip dir --missions-only --missions-only",
            "a.zip dir West East --missions-only",
            "a.zip dir --seed 0 --seed 1",
            "a.zip dir --ticks 1 --ticks 1",
            "a.zip dir --ticks 0",
            "a.zip dir --ticks 1000001",
            "a.zip dir --ticks -1",
            "a.zip dir --seed 4294967296",
        ] {
            assert!(parse(&words(args), false).is_err(), "{args}");
        }
        for args in [
            "a.zip",
            "a.zip --missions-only",
            "a.zip dir --missions-only --missions-only",
            "a.zip dir West East",
            "a.zip dir --seed 1",
            "a.zip dir --ticks 1",
        ] {
            assert!(parse(&words(args), true).is_err(), "{args}");
        }
    }
}
