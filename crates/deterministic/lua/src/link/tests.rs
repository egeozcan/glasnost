use super::*;
use crate::{SOURCE_LIMIT, check_legacy_imports, compile, valid_module_name};
use moonseed::{FromLuaMulti, Journal, Runtime, StepOutcome};

fn unit(source: &str) -> Unit {
    Unit::parse(source).unwrap()
}

fn single(entry: &str, module: &str) -> Result<LinkPlan, String> {
    LinkPlan::new(
        &Unit::parse(entry)?,
        &[Module {
            name: "base:helpers",
            unit: &Unit::parse(module)?,
            bindings: &BTreeMap::new(),
        }],
        &BTreeMap::from([("lib".into(), 0)]),
    )
}

fn linked(entry: &str, module: &str) -> Linked {
    single(entry, module).unwrap().compile(b"=test").unwrap()
}

fn run(linked: &Linked) -> (Runtime, StepOutcome) {
    let mut vm = Runtime::builder().build().unwrap();
    vm.load_main(&linked.chunk).unwrap();
    // nocite: design: same guest fuel as the AI and gameplay hosts
    let outcome = vm.run(200_000, &mut Journal::new()).unwrap();
    (vm, outcome)
}

fn succeeds(linked: &Linked) {
    let (mut vm, outcome) = run(linked);
    assert_eq!(outcome, StepOutcome::Completed);
    assert!(bool::from_lua_multi(vm.result_values().unwrap(), &mut vm).unwrap());
}

#[test]
fn logical_names_and_literal_only_calls() {
    for name in ["_", "lua", "a.b2._c", &"x".repeat(64)] {
        assert!(valid_module_name(name));
    }
    for name in [
        "",
        ".",
        "..",
        ".x",
        "x.",
        "x..y",
        "x.lua",
        "a/b",
        "a\\b",
        "p:x",
        "x?y",
        "x-y",
        "1x",
        "x.2",
        "X",
        "é",
        "x\0y",
        " x",
        &"x".repeat(65),
    ] {
        assert!(!valid_module_name(name), "{name:?}");
        assert!(Unit::parse(&format!("require('{name}')")).is_err());
    }
    for source in [
        "require()",
        "require 'lib'",
        "require{}",
        "require(name)",
        "require(('lib'))",
        "require('l' .. 'ib')",
        "require('lib', x)",
        "require('lib',)",
        "require([[lib]])",
        "require('l\\105b')",
        "require('l\\z ib')",
        "require('lib\\\n')",
        "require('lib'",
        "if false then require(name) end",
        "local r = require",
        "return (require)('lib')",
        "local require = nil",
        "require = f",
        "x.require('lib')",
        "x:require('lib')",
        "function require() end",
        "function f(require) end",
        "return {require=1}",
        "return require == nil",
        "goto require",
        "::require::",
        "return 1 end)()",
        "--[[x]] require('lib')",
        "return .5",
        "return 1 / 2",
        "for x = 1,2 do end",
    ] {
        assert!(Unit::parse(source).is_err(), "{source}");
    }
    let source = "-- require('missing')\r\nlocal s = \"\\\"require('ignored')\\\n\r\"\r\
        require -- comment\n ( -- hi\r 'math.add' )\nif false then require(\"math.add\") end";
    let checked = unit(source);
    assert_eq!(checked.source(), source);
    assert_eq!(
        checked.imports().collect::<Vec<_>>(),
        [("math.add", 4), ("math.add", 7)]
    );
    assert!(
        Unit::parse("-- hi\r\nrequire(x)")
            .unwrap_err()
            .contains("line 2")
    );
}

#[test]
fn legacy_ambiguity_preserves_original_compilation() {
    for source in [
        "return require == nil",
        "require = f; require('x')",
        "local function require(x) return x end; return require 'x'",
        "local require = f; require{}",
        "local function f() memory.ok = true end\nlocal require\n(f)()",
        "local function f() end\nlocal a, require\n(f)()",
        "function f(require) require('x') end",
        "function require() end",
        "function t:require() end",
        "t.require('x')",
        "t:require{}",
        "require('x'); local alias = require",
        "local env = _ENV; require('x')",
        "return 'require()' -- require('x')",
        "local __glasnost_memo = 1",
    ] {
        check_legacy_imports(source).unwrap();
        compile(source, b"=plain").unwrap();
    }
    for source in [
        "require('x')",
        "require --comment\r 'x'",
        "require \"x\"",
        "require {}",
        "if false then require(dynamic) end",
        "return 'x' .. require('x')",
        "::label::require('x')",
        "require(require('x'))",
        "local a,b = 1, require('x')",
    ] {
        compile(source, b"=plain").unwrap();
        assert!(check_legacy_imports(source).is_err(), "{source}");
    }
    assert!(check_legacy_imports(&" ".repeat(SOURCE_LIMIT + 1)).is_err());
}

#[test]
fn lazy_one_result_per_vm_and_no_loader_global() {
    let entry = r#"
        local before = calls
        calls = 0
        local first, extra = require -- keep this comment
            ("lib")
        local again = require('lib')
        return before == nil and calls == 1 and extra == nil and first == again
            and first == EXPECT and _ENV['require'] == nil and _ENV['__glasnost_memo'] == nil
            and package == nil and load == nil and (...) == nil
    "#;
    for (result, expected) in [
        ("", "nil"),
        ("return nil, 2", "nil"),
        ("return false, 2", "false"),
        ("return 9, 2", "9"),
    ] {
        let linked = linked(
            &entry.replace("EXPECT", expected),
            &format!("calls = calls + 1; if (...) ~= nil then bad() end; {result} -- tail"),
        );
        succeeds(&linked);
        succeeds(&linked);
    }
    succeeds(&linked(
        "if false then require('lib') end; return true",
        "missing()",
    ));
}

#[test]
fn callback_reentry_faults_before_a_second_initialization() {
    let program = linked(
        "count = 0; function callback() return require('lib') end; callback()",
        "count = count + 1; if count == 1 then callback() end",
    );
    let (mut vm, outcome) = run(&program);
    assert!(matches!(outcome, StepOutcome::LuaError(_)));
    assert_eq!(vm.globals().raw_get::<_, i64>(&mut vm, "count").unwrap(), 1);
}

#[test]
fn diamond_aliases_own_scopes_and_identity() {
    let entry = unit(
        "local a = require('left'); local b = require('right'); \
        return a == b and a == require('other') and a.f() == 1",
    );
    let branch = unit("return require('child')");
    let edges = BTreeMap::from([("child".into(), 0)]);
    let make = |name: &str, leaf: &str, swap: bool| {
        let modules = [
            Module {
                name,
                unit: &unit(leaf),
                bindings: &BTreeMap::new(),
            },
            Module {
                name: "one:branch",
                unit: &branch,
                bindings: &edges,
            },
            Module {
                name: "two:branch",
                unit: &branch,
                bindings: &edges,
            },
        ];
        let (left, right) = if swap { (2, 1) } else { (1, 2) };
        let bindings = BTreeMap::from([
            ("left".into(), left),
            ("right".into(), right),
            ("other".into(), 0),
        ]);
        LinkPlan::new(&entry, &modules, &bindings).unwrap()
    };
    let leaf = "n = (n or 0) + 1; return { f = function() return n end }";
    let plan = make("root:inner", leaf, false);
    let mut text = String::new();
    plan.fragments(|s| text.push_str(s));
    assert_eq!(text.len(), plan.generated_len());
    assert!(!text.contains("root:inner"));
    let linked = plan.compile(b"=test").unwrap();
    succeeds(&linked);
    assert_eq!(
        linked.digest,
        make("root:inner", leaf, false)
            .compile(b"=other")
            .unwrap()
            .digest
    );
    assert_ne!(linked.digest, make("root:inner", leaf, true).digest());
    assert_ne!(linked.digest, make("different:inner", leaf, false).digest());
    assert_ne!(
        linked.digest,
        make("root:inner", &format!("{leaf} "), false).digest()
    );
}

#[test]
fn source_map_matches_vm_and_moonseed_line_breaks() {
    assert!(SourceMap::default().location(1).is_none());
    for newline in ["\r", "\n", "\r\n", "\n\r"] {
        let bad = format!("{newline}local text = 'x\\{newline}y'{newline}missing(){newline}");
        let good = format!("{newline}-- tail{newline}");
        for (program, expected) in [
            (linked("require('lib')", &bad), "base:helpers line 4"),
            (
                linked(&format!("{bad}require('lib')"), &good),
                "entry line 4",
            ),
        ] {
            let (vm, outcome) = run(&program);
            assert!(matches!(outcome, StepOutcome::LuaError(_)));
            let trace = std::str::from_utf8(vm.lua_traceback().unwrap()).unwrap();
            let line = trace
                .split_once("test:")
                .unwrap()
                .1
                .split(':')
                .next()
                .unwrap()
                .parse()
                .unwrap();
            assert_eq!(
                program.lines.location(line).as_deref(),
                Some(expected),
                "{trace}"
            );
            assert!(program.lines.location(1).is_none());
        }
    }
}

#[test]
fn reject_invalid_bindings_and_reserved_identifiers() {
    let entry = unit("\nrequire('lib')");
    let empty = BTreeMap::new();
    let bindings = BTreeMap::from([("lib".to_owned(), 0)]);
    let leaf = Module {
        name: "base:lib",
        unit: &unit(""),
        bindings: &empty,
    };
    let forward = Module {
        name: "base:bad",
        unit: &entry,
        bindings: &bindings,
    };
    assert!(LinkPlan::new(&entry, &[], &empty).is_err());
    assert!(
        LinkPlan::new(&entry, &[forward], &bindings)
            .unwrap_err()
            .contains("base:bad line 2")
    );
    assert!(
        LinkPlan::new(&entry, &[leaf], &empty)
            .unwrap_err()
            .contains("entry line 2")
    );
    assert!(
        single("require('lib')", "\nlocal __glasnost_x = 1")
            .unwrap_err()
            .contains("base:helpers line 2")
    );
    assert!(single("local __glasnost_memo = 1; require('lib')", "").is_err());
    succeeds(&linked(
        "return require('lib')",
        "-- __glasnost_x\nreturn '__glasnost_x' ~= nil",
    ));
}

#[test]
fn authored_depth_and_call_count_limits() {
    let at = format!("{} return true {}", "do ".repeat(32), "end ".repeat(32));
    let entry = format!("require('lib'); {at}");
    succeeds(&linked(&entry, &at));
    assert!(Unit::parse(&format!("do {at} end")).is_err());
    assert_eq!(
        unit(&"require('lib');".repeat(1024)).imports().count(),
        1024
    );
    assert!(
        Unit::parse(&"require('lib');".repeat(1025))
            .unwrap_err()
            .contains("too many require")
    );
}

fn chain(units: &[Unit]) -> Result<LinkPlan, String> {
    let names: Vec<_> = (0..units.len()).map(|i| format!("owner:m{i}")).collect();
    let bindings: Vec<_> = (0..units.len())
        .map(|i| match i {
            0 => BTreeMap::new(),
            _ => BTreeMap::from([("lib".into(), i - 1)]),
        })
        .collect();
    let modules: Vec<_> = (0..units.len() - 1)
        .map(|i| Module {
            name: &names[i],
            unit: &units[i],
            bindings: &bindings[i],
        })
        .collect();
    LinkPlan::new(units.last().unwrap(), &modules, bindings.last().unwrap())
}

#[test]
fn module_and_source_size_preflight() {
    let mut units = vec![unit("")];
    units.extend(vec![unit("require('lib')"); 32]);
    chain(&units).unwrap().compile(b"=test").unwrap();
    units.push(unit("require('lib')"));
    assert!(chain(&units).is_err());

    let padded = |n: usize| {
        let mut source = "require('lib');".repeat(n);
        source.push_str(&" ".repeat(SOURCE_LIMIT - source.len()));
        unit(&source)
    };
    assert!(Unit::parse(&" ".repeat(SOURCE_LIMIT + 1)).is_err());
    let mut units = vec![unit(""), padded(1), padded(1), padded(1), padded(1)];
    let plan = chain(&units).unwrap();
    assert!(plan.generated_len() > AUTHORED_LIMIT);
    plan.compile(b"=test").unwrap();
    units[0] = unit(" ");
    assert!(chain(&units).unwrap_err().contains("256 KiB"));
    let large = padded(1024);
    let mut entry = "require('lib');".repeat(1024);
    let mut units = [unit(""), large.clone(), large.clone(), large, unit(&entry)];
    let remaining = GENERATED_LIMIT - chain(&units).unwrap().generated_len();
    entry.push_str(&" ".repeat(remaining));
    units[4] = unit(&entry);
    assert_eq!(chain(&units).unwrap().generated_len(), GENERATED_LIMIT);
    units[4] = unit(&format!("{entry} "));
    assert!(chain(&units).unwrap_err().contains("320 KiB"));
}

#[test]
fn aggregate_instructions_include_wrappers() {
    let entry = "return require('lib')";
    let overhead = linked(entry, "return {}").chunk.instruction_count();
    // Moonseed emits three instructions per integer list field (value,
    // integer key and store) and one per uninitialized local.
    let body = |n: usize| {
        format!(
            "{} return {{ {} }}",
            "local x;".repeat(n % 3),
            "1,".repeat(n / 3)
        )
    };
    let room = crate::CODE_LIMIT - overhead;
    assert_eq!(
        linked(entry, &body(room)).chunk.instruction_count(),
        crate::CODE_LIMIT
    );
    let over = single(entry, &body(room + 1))
        .unwrap()
        .compile(b"=test")
        .unwrap_err();
    assert!(over.contains("instructions"), "{over}");
}

#[test]
fn aggregate_functions_and_constants_include_wrappers() {
    let entry = "return require('lib')";
    let functions = |n| format!("return {{ {} }}", "function() end,".repeat(n));
    let exact = linked(entry, &functions(123));
    assert_eq!(exact.chunk.prototype_count(), 128);
    assert!(
        single(entry, &functions(124))
            .unwrap()
            .compile(b"=test")
            .is_err()
    );

    // Eleven memoizer names, two wrapper names, a call name and a literal.
    let strings = |n| format!("return function() return {{ {} }} end", "'x',".repeat(n));
    linked(entry, &strings(2048 - 15));
    let over = single(entry, &strings(2048 - 14))
        .unwrap()
        .compile(b"=test")
        .unwrap_err();
    assert!(
        over.contains("constants") && over.contains("entry line 1"),
        "{over}"
    );
    let names = format!("return {{ {} }}", "key=true,".repeat(2050));
    compile(&names, b"=plain").unwrap();
    assert!(
        single(entry, &names)
            .unwrap()
            .compile(b"=test")
            .unwrap_err()
            .contains("base:helpers line 1")
    );
}

#[test]
fn an_entry_named_module_has_its_own_diagnostic_label() {
    let linked = LinkPlan::new(
        &unit("require('entry')"),
        &[Module {
            name: "entry",
            unit: &unit("missing()"),
            bindings: &BTreeMap::new(),
        }],
        &BTreeMap::from([("entry".into(), 0)]),
    )
    .unwrap()
    .compile(b"=test")
    .unwrap();
    let labels: Vec<_> = (1..=64)
        .filter_map(|line| linked.lines.location(line))
        .collect();
    assert_eq!(labels, ["module entry line 1", "entry line 1"]);
}
