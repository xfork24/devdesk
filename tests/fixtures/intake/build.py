"""Build ephemeral Host test packages through the public SDK, never product discovery."""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
SDK = Path(os.environ.get('DEVDESK_SDK') or ROOT / 'sdk/domain').resolve()
DOMAIN = 'intake-register'


def write(path, value):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(value, ensure_ascii=False, indent=2) + '\n')


def sdk(*args):
    subprocess.run(['node', SDK / 'cli/devdesk-domain.mjs', *args], check=True)


def build(out, ui=False, *, domain=DOMAIN, customize=None, delegated_review=False):
    model = json.loads((HERE.parent / 'domain-models/intake-register.json').read_text())
    model['domain'].update(id=domain, version='1.1.0' if ui else '1.0.0')
    model['roles']['registrar'] = '接收来件，复核标题及分类，记录核实依据。'
    model['entities']['letter']['submissions']['register']['owner_relation'] = 'original'
    model['entities']['receipt']['relations'] = {'original': {'target': 'letter', 'min': 1, 'max': 1}}
    if ui:
        model["role_profiles"] = {}
    steps = model['workflows']['register']['steps']
    steps.insert(0, dict(steps[0], id='priority', name='优先登记',
                         when={'equals': {'input': 'letter', 'pointer': '/category'}, 'value': 'urgent'}))
    steps[1].update(after=['priority'], approval='human')
    with tempfile.TemporaryDirectory(prefix='intake-') as temp:
        source = Path(temp) / 'model.json'
        package = Path(temp) / 'package'
        write(source, model)
        sdk('compile-model', source, '--out', package)
        manifest = json.loads((package / 'domain.json').read_text())
        handlers = manifest['runtime']['handlers']
        service = domain + '.register'
        handlers[service] = {}
        handlers[domain + '.save'].update(core='domain.entities',
                                         entities={'types': [domain + '.letter:1'], 'max_items': 200})
        with (package / 'runtime/worker.mjs').open('a') as worker:
            worker.write('\n' + (HERE / 'service.mjs').read_text().replace(DOMAIN, domain))
        manifest['services'] = [{
            'id': service, 'title': '来件登记', 'version': 1, 'modes': ['none', 'interactive'],
            'input_schema': {'type': 'object', 'required': ['title'], 'additionalProperties': False,
                             'properties': {'title': {'type': 'string', 'minLength': 1, 'maxLength': 256}}},
            'handler': service,
            'resources': {'draft': {'type': 'object', 'required': ['title'], 'additionalProperties': False,
                                    'properties': {'title': {'type': 'string', 'minLength': 1}}}},
        }]
        if delegated_review:
            child = domain + ".verify"
            handlers[child] = {}
            parent = manifest["services"][0]
            parent["dependencies"] = [{"service": child, "version": 1}]
            manifest["services"].append(dict(
                id=child, title="单独复核标题", version=1, modes=["interactive"],
                handler=child, internal=True, input_schema=parent["input_schema"],
            ))
            with (package / 'runtime/worker.mjs').open('a') as worker:
                worker.write('\n' + (HERE / 'verify.mjs').read_text().replace(DOMAIN, domain))
        if customize:
            customize(package, manifest)
        if ui:
            add_ui(package, manifest)
        write(package / 'domain.json', manifest)
        out.parent.mkdir(parents=True, exist_ok=True)
        sdk('build', package, '--out', out.resolve())


def add_ui(package, manifest):
    manifest['requires']['rpc'] = sorted(set(manifest['requires']['rpc']) | set('''
        query.domain.entities query.domain.entity query.ui_bootstrap query.configuration_index
        query.configuration_records query.configuration_usage query.configuration_defaults
        query.agent_revision query.session query.sessions query.role_experience query.history
        query.project_configuration query.work_configuration query.workflow_management_summary
        query.workflow query.project_workflow_summary query.workflow_instance query.workflow_record
        query.workflow_contexts query.workflow_driver_summary query.workflow_executions
        query.workflow_driver query.workflow_materials query.spec_lint query.standard
        query.standard_usage query.standard_diff query.permission_resources query.model_providers
        query.integrations query.domain.storage query.workflow_requirements query.execution_task query.workflow_progress query.workflow_task_preview
        workflow.delete workflow.create workflow.cancel session.open conversation.send
        permission.binding.preflight
    '''.split()))
    manifest['workbench'] = dict(label='来件登记', createLabel='新建登记项目', businessLayout=False,
                                 pages=['actors', 'components', 'workflows', 'discussion', 'execution', 'history'])
    page = DOMAIN + '.letters'
    manifest['ui'] = {
        'contributions': 'ui/contributions.json',
        'targets': [{'renderer': 'web.react', 'sdk': 1, 'isolation': 'iframe',
                     'bindings': [{'contribution': page, 'entry': 'ui/web/list.mjs',
                                   'export': 'Letters', 'home': True}]}],
    }
    write(package / 'ui/contributions.json', [{
        'id': page, 'title': '来件登记', 'kind': 'collection', 'context': 'project',
        'projection': True, 'query': 'query.domain.entities', 'fields': [],
    }])
    (package / 'ui/web').mkdir()
    shutil.copy(HERE / 'list.mjs', package / 'ui/web/list.mjs')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('out', type=Path)
    parser.add_argument('--ui', action='store_true')
    options = parser.parse_args()
    build(options.out, options.ui)
