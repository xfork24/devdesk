"""Offline regression tests for the kernel/domain boundary of the architecture checker."""
import importlib.util
from pathlib import Path
import sys
import tempfile
import unittest


SPEC = importlib.util.spec_from_file_location(
    'architecture_checker',
    Path(__file__).resolve().parents[2] / 'scripts/check/check-architecture.py'
)
sys.path.insert(0, str(Path(SPEC.origin).parent))
architecture = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(architecture)


from rpc_contract_inventory import contracts, http_routes, require_classified, require_generic_ingress, rpc_literals
from rust_production import ProductionSources, RustSource


NAMESPACE = '"software-development.role-"'
RETIRED = '"builtin-role-reviewer"'
SHIM = 'crates/kernel/src/shim.rs'


class KernelDomainBoundary(unittest.TestCase):
    def test_diagnosis_supply_is_equivalent_without_manager_write_access(self):
        pair = dict(harness_ref="pi:1", model_ref="model:1")
        admin = dict(identity="builtin-devdesk-capability-administrator", **pair)
        reader = dict(identity="builtin-devdesk-capability-finding-diagnosis-pi", **pair,
                      skills=["builtin-skill-agent-improvement:1", "builtin-skill-finding-diagnosis:1"],
                      tools=["builtin-tool-pi-native:2", "builtin-tool-configuration-catalog:2",
                             "builtin-tool-configuration-read:2"])
        self.assertFalse(architecture.diagnosis_supply_errors([admin, reader]))
        for changed in [dict(reader, model_ref="other:1"), dict(reader, tools=reader["tools"] + ["write:1"])]:
            self.assertIn("A3", architecture.diagnosis_supply_errors([admin, changed])[0])

    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name).resolve()
        self.write('kernel/core/manifest.json', '{"types": {"role": [], "tool": ["tools/t.json"]}}')
        (self.root / 'plugins/software-development').mkdir(parents=True)
        self.write('crates/kernel/src/lib.rs', 'pub fn entry() {}\n')
        self.write('crates/adapters/build.rs', 'fn main() {}\n')
        known = architecture.KNOWN_DOMAIN_REFERENCES
        architecture.KNOWN_DOMAIN_REFERENCES = {}
        self.addCleanup(setattr, architecture, 'KNOWN_DOMAIN_REFERENCES', known)

    def write(self, relative, text):
        path = self.root / relative
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)
        return path

    def boundary_errors(self):
        sources = architecture.kernel_sources(self.root / 'crates')
        return architecture.kernel_domain_errors(self.root, sources, ProductionSources(sources))

    def test_agent_fact_contracts_are_not_free_form(self):
        bad = {"material.process": {"input_schema": {"properties": {"materials": {"items": {"type": "object"}}}}}}
        self.assertIn("A1", architecture.agent_contract_errors(bad)[0])
        self.assertIn("A1", architecture.agent_contract_errors({"spec.lint": {}})[0])
        self.assertEqual([], architecture.agent_source_errors("crates/core/src/workflow/execution/workflow_evaluation.rs", "resolve_step_outputs(x)"))

    def test_manager_must_check_coverage_when_accepting_not_only_dispatching(self):
        path = "crates/core/src/workflow/controller/possible_action_steps.rs"
        bad = "fn queued(){ self.covered.contains(&execution.node_id) } fn accepting(){}"
        self.assertIn("A2", architecture.agent_source_errors(path, bad)[0])
        self.assertEqual([], architecture.agent_source_errors(path, "fn accepting(){ self.covered.contains(&execution.node_id) }"))

    def test_scheduler_cannot_pin_a_runtime_or_bypass_session_assembly(self):
        path = "crates/core/src/workflow/improvement/example.rs"
        for body in ['const PICK: &str = "builtin-devdesk-agent-diagnosis-pi-example:1";',
                     'choose("builtin-model-example:1")', 'let provider=HarnessProvider::Codex;',
                     'self.harness.dispatch_turn(x)']:
            self.assertIn("A3", architecture.agent_source_errors(path, body)[0])
        self.assertEqual([], architecture.agent_source_errors(path, '// pick("builtin-model-example:1")\nresolve_agent_with_runtime(role,pair)'))

    def test_middle_test_items_do_not_hide_later_production(self):
        self.write(SHIM, f'''const COMMENT: &str = r#"#[cfg(test)] {{ mod apparent; }}"#;
        /* #[cfg(test)] mod apparent {{ /* nested */ }} */
        #[cfg(all(unix, test))]
        mod middle {{ const HIDDEN: &str = {RETIRED}; }}
        #[cfg(test)]
        const VALUE: &str = {{ {RETIRED} }};
        #[cfg(not(test))]
        const VISIBLE: &str = {NAMESPACE};
        ''')
        self.assertEqual(self.boundary_errors(), [f'{SHIM}:8 names a domain package namespace'])

    def test_same_file_reached_by_test_and_production_edges(self):
        self.write('crates/kernel/src/lib.rs', '''#[cfg(test)]
#[path = "shared.rs"]
mod fixture;
#[cfg(any(test, unix))]
#[cfg_attr(not(test), path = "shared.rs")]
pub(self) mod conditional;
#[cfg(test)]
mod inline { mod nested; }
''')
        self.write('crates/kernel/src/shared.rs', f'const A: &str = {NAMESPACE};')
        self.write('crates/kernel/src/conditional.rs', f'const FIXTURE: &str = {RETIRED};')
        self.write('crates/kernel/src/inline/nested.rs', f'const B: &str = {RETIRED};')
        self.assertEqual(self.boundary_errors(),
                         ['crates/kernel/src/shared.rs:1 names a domain package namespace'])

    def test_rpc_literal_classification_after_middle_tests(self):
        source = RustSource('''// "query.in_comment" #[cfg(test)]
            const MARKER: &str = r#"#[cfg(test)] "query.inside_string""#;
            #[cfg(test)]
            fn fixture() { fake("query.test_only"); }
            fn route() { method(r"query.new_production"); }
        ''').production
        found = set(rpc_literals(source))
        self.assertEqual(found, {'query.new_production'})
        with self.assertRaisesRegex(AssertionError, 'query.new_production'):
            require_classified(found, {}, set())
        require_classified(found, {'query.new_production': {}}, set())

    def test_rpc_inventory_distinguishes_path_attributes_from_method_names(self):
        source = '''
            #[path /* module */ = "skill.rs"] mod skill;
            #[path = r"workflow.hidden"] mod workflow;
            let fingerprint = configuration_hash(&("workflow.improvement.run", command, &context));
            if method == "workflow.improvement.run" { execute(); }
            fn route() { method("skill.rs"); method("workflow.undocumented"); }
        '''
        self.assertEqual(list(rpc_literals(source)),
                         ["workflow.improvement.run", "skill.rs", "workflow.undocumented"])

    def test_rpc_inventory_rejects_duplicates_and_missing_dynamic_methods(self):
        with self.assertRaisesRegex(AssertionError, "duplicate kernel"):
            contracts({"entries": [{"method": "query.a"}] * 2}, "kernel")
        with self.assertRaisesRegex(AssertionError, "non-method"):
            require_classified(set(), {"query.a": {}}, {"query.a"})
        entries = {f"{family}.{action}" for family in ("agent", "delivery_type", "skill")
                   for action in ("create", "revise")}
        source = """let config_create = ["skill"].contains(&family)
                    && ["create","revise"].contains(&method.split('.').nth(1).unwrap_or(""))"""
        require_generic_ingress(source, entries)
        with self.assertRaisesRegex(AssertionError, "skill.revise"):
            require_generic_ingress(source, entries - {"skill.revise"})

        with self.assertRaisesRegex(AssertionError, "skill_v2"):
            require_generic_ingress(source.replace('"skill"', 'r"skill_v2"'), entries)
        with self.assertRaisesRegex(AssertionError, "archive"):
            require_generic_ingress(source.replace('"revise"', '"archive"'), entries)

    def test_rpc_inventory_covers_new_families_and_reused_non_method_names(self):
        for name in ("entities.create", "entities.patch", "entities.unregistered",
                     "query.reports_v2", "unknown.category", "new.qualified-name"):
            source = f'match method {{ "{name}" => execute(), _ => reject() }}'
            with self.subTest(name=name), self.assertRaisesRegex(AssertionError, name):
                require_classified(set(rpc_literals(source)), {}, set())
        ignored = {"catalog.query"}
        require_classified(set(rpc_literals('measure("catalog.query")', ignored)), {}, ignored)
        for source in [
            'match method { "catalog.query" /* comment */ => execute(), _ => reject() }',
            'match request.definition.qualified_name.as_str() { "catalog.query" | "test.cmd" => {} }',
            'if method == "catalog.query" { execute() }',
            'if matches!(method, "catalog.query") { execute() }',
        ]:
            with self.subTest(source=source), self.assertRaisesRegex(AssertionError, "non-method"):
                list(rpc_literals(source, ignored))

    def test_rpc_inventory_checks_http_verb_and_path_together(self):
        routes = 'router.route("/session", post(login).delete(leave).layer(limit(1)))'
        http = [{"path": "/session", "method": method} for method in ("POST", "DELETE")]
        self.assertEqual(http_routes(routes, http), {"/session"})
        with self.assertRaisesRegex(AssertionError, "duplicate HTTP"):
            http_routes(routes, http + http[:1])
        with self.assertRaisesRegex(AssertionError, "duplicate HTTP"):
            http_routes(routes + '.route("/session", post(login))', http)
        with self.assertRaisesRegex(AssertionError, "DELETE"):
            http_routes(routes, http[:1])

    def test_lock_guard_checks_unwrap_and_expect_in_production_only(self):
        source = RustSource('''// cell.lock().expect("comment")
            const MARKER: &str = "cell.lock().unwrap()";
            #[cfg(test)] fn fixture() { cell.lock().unwrap(); }
            fn real() { cell.0.lock().unwrap(); self.other.write().expect("broken"); }
        ''').production
        self.assertEqual(architecture.lock_unpack_counts(source), {
            'cell.0.lock().unwrap(': 1, 'self.other.write().expect(': 1,
        })

    def test_production_code_may_not_name_a_domain_package(self):
        self.write(SHIM, f'pub const A: &str = {NAMESPACE};\n')
        self.write('crates/kernel/src/paths.rs',
                   'pub const B: &str = "../../../plugins/software-development/runtime/worker.mjs";\n')
        errors = self.boundary_errors()
        self.assertEqual(errors, [
            'crates/kernel/src/paths.rs:1 references a domain package path',
            f'{SHIM}:1 names a domain package namespace',
        ])

    def test_integration_tests_and_test_only_modules_are_not_production(self):
        self.write('crates/kernel/tests/flow.rs', f'pub const A: &str = {NAMESPACE}{RETIRED};\n')
        self.write('crates/kernel/src/lib.rs', '''pub fn entry() {}
#[cfg(test)]
#[path = "probe.rs"]
mod probe;
#[cfg(test)]
mod tests {
    fn probe() { let _ = "builtin-role-inline"; }
}
''')
        self.write('crates/kernel/src/probe.rs', f'''pub const A: &str = {RETIRED};
#[path = "nested.rs"]
mod nested;
''')
        self.write('crates/kernel/src/nested.rs', f'pub const A: &str = {NAMESPACE};\n')
        self.assertEqual(self.boundary_errors(), [])

    def test_a_module_reached_without_cfg_test_remains_production(self):
        self.write('crates/kernel/src/lib.rs', 'mod probe;\n')
        self.write('crates/kernel/src/probe.rs', f'pub const A: &str = {RETIRED};\n')
        self.assertEqual(self.boundary_errors(),
                         ['crates/kernel/src/probe.rs:1 names a retired factory identity'])

    def test_retired_identities_follow_the_factory_manifest(self):
        self.write(SHIM, f'pub const A: &str = {RETIRED};\n')
        self.assertEqual(self.boundary_errors(),
                         [f'{SHIM}:1 names a retired factory identity'])
        self.write('kernel/core/manifest.json',
                   '{"types": {"role": ["roles/builtin-devdesk-role-administrator-v1.json"]}}')
        self.assertEqual(self.boundary_errors(),
                         [f'{SHIM}:1 names a retired factory identity'])
        self.write('kernel/core/manifest.json',
                   '{"types": {"role": ["roles/builtin-role-reviewer-v1.json"], "tool": []}}')
        self.write('crates/kernel/src/tool.rs', 'pub const A: &str = "builtin-tool-review:1";\n')
        self.assertEqual(self.boundary_errors(), [])

    def test_only_the_factory_loader_names_the_factory_directory(self):
        self.write('crates/adapters/examples/export.rs',
                   'fn main() { let _ = "../../kernel/core/manifest.json"; }\n')
        self.assertEqual(self.boundary_errors(),
                         ['crates/adapters/examples/export.rs:1 names the factory directory'])
        self.write('crates/adapters/examples/export.rs', 'fn main() {}\n')
        self.write('crates/adapters/build.rs', 'fn main() { let _ = "../../kernel"; }\n')
        self.assertEqual(self.boundary_errors(), [])

    def test_known_references_cover_exactly_what_remains(self):
        architecture.KNOWN_DOMAIN_REFERENCES = {
            SHIM: ('A1 legacy roles', ('names a retired factory identity',)),
        }
        self.write(SHIM, f'pub const A: &str = {RETIRED};\n')
        self.assertEqual(self.boundary_errors(), [])

        self.write(SHIM, f'pub const A: &str = {NAMESPACE}{RETIRED};\n')
        self.assertEqual(self.boundary_errors(),
                         [f'{SHIM}:1 names a domain package namespace'])

        self.write(SHIM, f'pub const A: &str = {NAMESPACE};\n')
        self.assertEqual(self.boundary_errors(), [
            f'{SHIM}:1 names a domain package namespace',
            f'known domain reference is stale: {SHIM} (names a retired factory identity)',
        ])

        self.write(SHIM, 'pub const A: &str = "builtin-model-x:1";\n')
        self.assertEqual(self.boundary_errors(), [
            f'known domain reference is stale: {SHIM} (names a retired factory identity)',
        ])


class ExtensionCoupling(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name).resolve()
        self.write('kernel/engineering/tools/t.json', '{"data": {"qualified_name": "git.delivery.merge"}}')
        known = architecture.KNOWN_EXTENSION_COUPLING
        architecture.KNOWN_EXTENSION_COUPLING = {}
        self.addCleanup(setattr, architecture, 'KNOWN_EXTENSION_COUPLING', known)

    def write(self, relative, text):
        path = self.root / relative
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)

    def errors(self):
        sources = sorted((self.root / 'crates').rglob('*.rs'))
        return architecture.extension_coupling_errors(self.root, ProductionSources(sources))

    def test_a_tool_of_the_optional_extension_may_not_be_named_by_the_neutral_layers(self):
        self.write('crates/core/src/plan.rs', 'fn f(t: &str) -> bool { t == "git.delivery.merge" }\n')
        self.assertEqual(self.errors(), [
            'crates/core/src/plan.rs:1 names a tool owned by an optional extension ("git.delivery.merge")'])
        self.write('crates/core/src/plan.rs',
                   '#[cfg(test)]\nmod tests { fn f() { let _ = "git.delivery.merge"; } }\n')
        self.assertEqual(self.errors(), [])

    def test_assuming_a_particular_extension_is_registered_is_rejected(self):
        self.write('crates/core/src/x.rs',
                   'fn f() { let e = crate::registered_engine_extensions().first(); }\n')
        self.write('crates/core/src/y.rs', 'fn g() { crate::engine_extension_by_id("engineering.git"); }\n')
        self.assertEqual(self.errors(), [
            'crates/core/src/x.rs:1 assumes a particular extension is registered',
            'crates/core/src/y.rs:1 assumes a particular extension is registered'])

    def test_known_coupling_matches_exactly_and_goes_stale(self):
        path = 'crates/core/src/plan.rs'
        architecture.KNOWN_EXTENSION_COUPLING = {path: ('reviewed', 1)}
        self.write(path, 'const A: &str = "git.delivery.merge";\n')
        self.assertEqual(self.errors(), [])
        self.write(path, 'const A: &str = "git.delivery.merge"; const B: &str = "git.delivery.merge";\n')
        self.assertEqual(len(self.errors()), 2)
        self.write(path, 'const A: &str = "other";\n')
        self.assertEqual(self.errors(), [f'known extension coupling is stale: {path}'])


class CompositionRoot(unittest.TestCase):
    def test_only_the_composition_root_may_name_an_l1_crate(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            host = root / 'crates/host/src'
            host.mkdir(parents=True)
            (host / 'composition.rs').write_text('fn a() { devdesk_engineering_adapters::register(); }\n')
            (host / 'projects.rs').write_text(
                'fn b() { devdesk_engineering::x(); }\n#[cfg(test)]\nmod t { fn c() { devdesk_engineering::y(); } }\n')
            sources = sorted(host.rglob('*.rs'))
            self.assertEqual(
                architecture.composition_root_errors(root, ProductionSources(sources)),
                ['crates/host/src/projects.rs:1 names an L1 crate outside crates/host/src/composition.rs'])


class WideVocabulary(unittest.TestCase):
    def test_benign_lines_are_excused_and_the_rest_still_counts(self):
        benign = architecture.re.compile('cargo-git')
        source = 'let a = "cargo-git";\nlet b = "rebase";\n'
        self.assertEqual(architecture.wide_hits(source, benign), (1, 1))
        self.assertEqual(architecture.wide_hits(source), (2, 0))

    def test_every_benign_entry_excuses_something(self):
        sources = [p.resolve() for p in (architecture.ROOT / 'crates').rglob('*.rs')
                   if p.relative_to(architecture.ROOT).as_posix() in architecture.WIDE_BENIGN_USES]
        self.assertEqual(
            architecture.wide_benign_errors(architecture.ROOT, ProductionSources(sources)), [])


if __name__ == '__main__':
    unittest.main()
