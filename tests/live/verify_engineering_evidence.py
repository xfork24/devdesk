#!/usr/bin/env python3
"""Recheck a completed isolated engineering report without credentials or models."""
import argparse,json,re
from pathlib import Path
from engineering_evidence import verify_evidence

parser=argparse.ArgumentParser(description=__doc__)
parser.add_argument('report_directory',type=Path)
parser.add_argument('--data-root', type=Path, help='Host dataset when the probe used --url')
parser.add_argument('--require-pack', action='store_true', help='Require a verified sealed Feature pack')
args = parser.parse_args()
root = args.report_directory.resolve()
if not __debug__:
    parser.error('Evidence verification requires enabled assertions')
context = json.loads((root / 'context.json').read_text())
if context.get('suite') == 'streamlined':
    from verify_project_regression import verify
    result = verify(None, context['root'], args.data_root or root / 'data',
                    context=context, saved=root, require_pack=args.require_pack)
    print(json.dumps(result, ensure_ascii=False))
    raise SystemExit(0)
if args.require_pack or args.data_root:
    parser.error('A streamed current-format report is required for --require-pack/--data-root')

# Older incremental TDD probes save full per-instance views and native wire turns.
views={path.stem:json.loads(path.read_text()) for path in root.glob('*.json') if re.fullmatch('[0-9a-f-]{36}',path.stem)}
assert views and all(view['runtime']['status']=='completed' for view in views.values())
class SavedViews:
    def rpc(self,method,params):
        if method=='query.execution_task':return json.loads((root/'execution-tasks.json').read_text())[params['turn_id']]
        assert method=='query.workflow_instance'
        return views[params['id']]
verify_evidence(SavedViews(),[{'id':ident} for ident in views],root)
print('PASS saved native engineering facts, raw execution, fixed Git blobs and exact PR versions')
