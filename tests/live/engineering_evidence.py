"""Corroborate frozen contracts, incremental evidence and exact publications."""
import hashlib
import json
import os
import re
import sqlite3
import subprocess
from pathlib import PurePosixPath

from autonomous_orchestration import verify as verify_autonomy
from delivery_target import is_isolated_target


def value_digest(value):
    """The Host hashes serde_json::Value with ordered keys and UTF-8 bytes."""
    return hashlib.sha256(json.dumps(value, ensure_ascii=False, sort_keys=True,
                                     separators=(',', ':'), allow_nan=False).encode()).hexdigest()


def require(condition, message):
    if not condition:
        raise AssertionError(message)


def verify_git_file(receipt, item, body, project):
    """Check original bytes against either a historical inline receipt or its exact Git location."""
    require(hashlib.sha256(body).hexdigest() == item['sha256'], 'Test file differs from Git candidate')
    if 'content' in item:
        require(item['content'].encode() == body, 'Historical test file differs from Git candidate')
        return body
    sources = [f for f in receipt.get('source_files', []) if f.get('path') == item['path']]
    require(len(sources) == 1, 'Expected one immutable Git source per file')
    source, = sources
    revision = receipt['candidate']
    require(re.fullmatch('[a-f0-9]{40}|[a-f0-9]{64}', revision), 'Invalid commit')
    header = f'blob {len(body)}'.encode() + bytes([0])
    oid = hashlib.new('sha1' if len(revision) == 40 else 'sha256', header + body).hexdigest()
    require(source.get('kind') == 'git' and source.get('project_id') == project
            and source.get('revision') == revision and source.get('role') == 'repository'
            and source.get('removed') is False and source.get('sha256') == item['sha256']
            and source.get('object') == oid and 'content' not in source,
            'Test file object or revision differs from Git candidate')
    return body


def check_scope(context, repository):
    require(context.get('github_repo') == repository and
            re.fullmatch(r'[A-Za-z0-9_-]+/[A-Za-z0-9_.-]+', repository), 'Acceptance repository mismatch')
    if repository.lower() in ('xfork24/devdesk', 'xfork24/devdesk-project-2') or context.get('branch_namespace') is not None:
        require(context['mainline'] == context.get('branch_namespace') and
                is_isolated_target(repository, context['mainline'], context.get('initial_sha')),
                'Unscoped self-repository delivery')


def check_publication(context, identity, runtime, publication, root_owner):
    pr = publication['pull_request']
    require(pr['repository'] == context['github_repo'] and
            pr['marker'] == f"<!-- devdesk:project={context['project']}:merge={identity} -->" and
            publication['owner_id'] == runtime['owner_id'] and pr['base'] == publication['target_revision'],
            'Publication outside the frozen project')
    root = context['root'] == identity
    if root:
        require(pr['base_branch'] == context['mainline'], 'Wrong target branch')
    namespace = context.get('branch_namespace')
    if namespace:
        owner = runtime['owner_id']
        source = f"{namespace}-{'features' if root else 'tasks'}/{owner}"
        require(publication['source_branch'] == source and
                pr['base_branch'] == (namespace if root else f'{namespace}-features/{root_owner}'),
                'Publication escaped the frozen namespace')
        candidate = pr['head_branch'] == f'{namespace}-candidates/{identity}'
        require((candidate or pr['head_branch'] == source) and
                pr['head'] == publication['revision' if candidate else 'source_revision'],
                'Publication has a different head or candidate')


def check_tree(tree, root, project):
    primary = tree[root]['runtime']
    require(len(tree) >= 2 and primary['parent_execution_id'] is None, 'Missing Feature or Task')
    parent = next(s['id'] for s in primary['steps'] if s['step'] == 'implementation')
    for identity, view in tree.items():
        runtime = view['runtime']
        require(view['record']['id'] == identity and runtime['project_id'] == project and
                runtime['root_instance_id'] == root and runtime['status'] == 'completed' and
                (identity == root or runtime['parent_execution_id'] == parent),
                'Wrong or incomplete workflow tree')


def frozen_document(connection, frozen):
 """Resolve the immutable Workflow revision selected by the stored plan codec."""
 selection=frozen['plan']
 if '$source' in selection:
  assert selection['$source']=='workflow_plan' and 'document' not in selection, 'Ambiguous plan encoding'
  reference=selection['workflow_ref']
 else:
  # The planner stores an executed derivative inline, even for revision one.
  # Resolve its *original* independently. Never treat the derivative as its own policy.
  assert selection.get('document_override') is True and isinstance(selection.get('document'),dict), 'Expected frozen override'
  reference=selection['workflow_revision_id']
  assert selection['base_workflow_ref']==reference, 'Wrong original workflow for override'
 assert reference==frozen['workflow_ref'], 'Frozen workflow selection does not match its plan'
 source=connection.execute("SELECT data FROM source_definitions WHERE reference=? AND type='workflow'",(reference,)).fetchone()
 assert source is not None, 'Original frozen Workflow source must remain available'
 original=json.loads(source[0])
 if 'document' in selection:
  verify_source_contract(original,selection['document'])
 return original

def operation_evidence(workflow):
 # Rust deserializes context pointers as "" and checks as sets.
 return {
  name:{**binding,
        'checks':{k:sorted(v) for k,v in binding['checks'].items()},
        'context':{k:{'pointer':'',**v} for k,v in binding.get('context',{}).items()}}
  for name,binding in workflow.get('operation_evidence',{}).items()
 }

def verify_source_contract(source, plan, unattended=False):
 """A successful current graph cannot replace the original mandatory contract."""
 if 'completion' in source:assert plan.get('completion')==source['completion'], 'A mandatory workflow completion was changed'
 if 'operation_evidence' in source:
  require(operation_evidence(source)==operation_evidence(plan), 'A mandatory evidence contract was changed')
 if 'delivery_policy' in source:
  policy=lambda value:{k:v for k,v in (value or {}).items() if v is not None}
  assert policy(plan.get('delivery_policy'))==policy(source['delivery_policy']), 'A mandatory workflow delivery_policy was changed'
 for name,binding in source.get('outputs',{}).items():
  port=lambda value:{'pointer':'',**(value or {})}
  assert port(plan.get('outputs',{}).get(name))==port(binding),'A mandatory workflow output was changed'
 for action,requirements in source.get('action_requirements',{}).items():
  assert set(requirements)<=set(plan['action_requirements'].get(action,[]))
 current={s['key']:s for s in plan['steps']}
 ordering={}
 def prerequisites(key, visiting=None):
  if key in ordering:return ordering[key]
  visiting=set() if visiting is None else visiting
  assert key not in visiting,'Dependency cycle in accepted plan'
  assert key in current,'Missing dependency in accepted plan'
  found=set()
  for dependency in current[key].get('dependencies',[]):
   found.add(dependency)
   found.update(prerequisites(dependency,visiting|{key}))
  ordering[key]=found
  return found
 for original in source['steps']:
  assert original['key'] in current,'A mandatory source node was removed'
  actual=current[original['key']]
  if unattended and original['key'].endswith('review'):
   assert actual['task_instructions']==original.get('task_instructions'), 'Autonomous run rewrote an independent review prompt'
  # Inserting a mandatory producer between two nodes preserves the ordering;
  # removing that prerequisite, directly or transitively, must still fail.
  assert set(original.get('dependencies',[]))<=prerequisites(original['key']), 'A mandatory prerequisite was removed'
  assert original.get('completion',{'op':'always'})==actual.get('completion',{'op':'always'}), 'A mandatory completion rule was changed'
  assert original.get('confirmation','automatic')==actual.get('confirmation','automatic'), 'A mandatory Human confirmation was changed'
  assert not actual.get('allow_completion_override',False)
  assert set(original.get('spec_refs',[]))<=set(actual.get('spec_refs',[]))
  assert set(original.get('required_skill_refs',[]))<=set(actual.get('required_skill_refs',[]))
  for key in ['type','tool_ref','role_ref','workflow_ref']:
   if key in original['executor']:assert original['executor'][key]==actual['executor'][key]
  for name,port in original.get('outputs',{}).items():
   assert name in actual['outputs'] and actual['outputs'][name]['delivery_ref']==port['delivery_ref']
   assert actual['outputs'][name].get('required',True)==port.get('required',True)
   assert actual['outputs'][name].get('content_checks',False)==port.get('content_checks',False)

def verify_chunk_reads(reference, expected, output_id, current, calls, wire_items):
 """Reconstruct bytes actually delivered to this turn, including UTF-8 alignment."""
 assert reference['read_tool']=='devdesk_workflow_outputs_read' and reference['complete'] is False
 assert reference['source_output_id']==output_id and reference['pointer']==''
 assert reference['arguments']=={'ids':[output_id],'max_bytes':32768,'offset':0,'pointer':''}
 total=reference['total_bytes'];digest=reference['value_digest'];chunks={};requests=[];rejected=[]
 assert total>32768 and re.fullmatch('[0-9a-f]{64}',digest)
 for call in calls:
  request=call['request'];caller=request.get('caller') or {};arguments=request.get('arguments',{})
  if (caller.get('turn_id'),caller.get('session_id'),caller.get('execution_id'))!=(current['turn_id'],current['session_id'],current['id']):continue
  ids=arguments.get('ids',[])
  if request.get('definition',{}).get('qualified_name')!='workflow.outputs.read' or output_id not in ids or arguments.get('pointer','')!='':continue
  schema_rejection=call['status']=='failed' and call.get('error',{}).get('code')=='schema_validation'
  assert call['status']=='succeeded' or schema_rejection,'Large input read did not succeed'
  observed=None
  for wire in wire_items:
   item=wire['item']
   if item.get('id')!=caller['call_id']:continue
   assert item['type']=='dynamicToolCall' and item['tool']==reference['read_tool']
   assert item['status']==('failed' if schema_rejection else 'completed') and item['success'] is (not schema_rejection)
   assert item['arguments']==arguments,'Native read arguments differ from durable request'
   bodies=[]
   for part in item.get('contentItems') or []:
    if part.get('type')!='inputText':continue
    try:bodies.append(json.loads(part['text']))
    except (ValueError,KeyError):continue
   actual=call['error'] if schema_rejection else call['receipt']
   assert actual in bodies,'Complete read receipt absent from actual native tool response'
   observed=wire;break
  assert observed is not None,'Large input read absent from native journal'
  if schema_rejection:
   rejected.append({'call_id':caller['call_id'],'journal':observed['journal'],'arguments':arguments,'error':call['error']})
   continue
  receipt=call['receipt']
  assert [item['id'] for item in receipt['outputs']]==ids, 'Read receipt outputs differ from requested IDs'
  selected=[item for item in receipt['outputs'] if item['id']==output_id]
  assert selected and all(item==selected[0] for item in selected), 'Repeated output ID returned inconsistent chunks'
  chunk=selected[0];offset=chunk['offset'];body=chunk['value_chunk']
  assert chunk['id']==output_id and chunk['total_bytes']==total
  assert chunk['data']['provenance']['value_digest']==digest,'Input provenance digest differs'
  end=offset+len(body.encode())
  assert body and 0<=offset<end<=total
  assert chunk['next_offset']==(end if end<total else None),'Invalid next chunk boundary'
  key=(offset,end)
  if key in chunks:assert chunks[key]['body']==body,'Repeated read changed its content'
  chunks[key]={'body':body,'proof':{'offset':offset,'next_offset':chunk['next_offset'],'utf8_bytes':len(body.encode()),'call_id':caller['call_id'],'journal':observed['journal']}}
  requests.append((arguments,offset,end))
 # Overlapping or differently sized reads are valid only when every byte agrees.
 content=bytearray(total);covered=bytearray(total);proof=[]
 for (offset,end),chunk in sorted(chunks.items()):
  for index,value in enumerate(chunk['body'].encode(),offset):
   if covered[index]:assert content[index]==value,'Overlapping read changed its content'
   content[index]=value;covered[index]=1
  proof.append(chunk['proof'])
 assert all(covered),'Large input read has a missing chunk at '+str(covered.find(0))
 encoded=bytes(content)
 assert hashlib.sha256(encoded).hexdigest()==digest,'Large input content digest differs'
 assert json.loads(encoded)==expected,'Read input differs from sealed handoff'
 def boundary(position):
  position=min(position,total)
  while position<total and encoded[position]&0xc0==0x80:position-=1
  return position
 for arguments,offset,end in requests:
  assert offset==boundary(arguments.get('offset',0)),'Returned offset differs from the requested UTF-8 boundary'
  budget=max(1024,min(65536,arguments.get('max_bytes',16384)))//len(arguments['ids'])
  assert end==boundary(offset+budget),'Returned end differs from the requested UTF-8 boundary'
 return {'execution':current['id'],'turn':current['turn_id'],'session':current['session_id'],'source_output_id':output_id,'total_bytes':total,'value_digest':digest,'chunks':proof,'rejected_reads':rejected,'native_delivery_verified':True}

def verify_evidence(client, rows, output):
 views={row['id']:client.rpc('query.workflow_instance',{'id':row['id']}) for row in rows}
 root=next(v for v in views.values() if v['runtime']['parent_execution_id'] is None)
 children=[v for v in views.values() if v['runtime']['parent_execution_id'] is not None]
 assert len(children)==1, 'Expected one actual Task invocation'
 child=children[0];context=json.loads((output/'context.json').read_text());task_snapshots={};wire_deliveries={};input_reads=[]
 database=output/'data/projects'/root['runtime']['project_id']/'project.sqlite3'
 with sqlite3.connect(database.resolve().as_uri()+'?mode=ro',uri=True) as connection:
  assert connection.execute("SELECT count(*) FROM governance_records WHERE type='workflow_waiver'").fetchone()[0]==0
  confirmations={key:json.loads(data) for key,data in connection.execute("SELECT definition_id,data FROM governance_records WHERE type='workflow_confirmation'")}
 if context.get('autonomous'):
  with sqlite3.connect(database.resolve().as_uri()+'?mode=ro',uri=True) as connection:
   autonomy=verify_autonomy(connection,root['record']['id'])
  (output/'autonomous-orchestration-validation.json').write_text(json.dumps(autonomy,ensure_ascii=False,indent=2)+'\n')
 if context.get('unattended') and not context.get('autonomous'):
  with sqlite3.connect(database.resolve().as_uri()+'?mode=ro',uri=True) as connection:
   assert connection.execute("SELECT count(*) FROM governance_records WHERE type='controller_input'").fetchone()[0]==1, 'Unattended run received additional human steering'
   controller_id,controller=connection.execute("SELECT id,data FROM governance_records WHERE type='workflow_controller' AND json_extract(data,'$.root_instance_id')=?",(root['record']['id'],)).fetchone()
   assert json.loads(controller)['epoch']==1,'Unattended controller was taken over or resumed'
   for data, in connection.execute("SELECT data FROM governance_records WHERE type='workflow_decision'"):
    actor=json.loads(data)['actor']
    if actor['kind']=='segment':
     authorization=connection.execute("SELECT data FROM governance_records WHERE type='workflow_segment' AND id=?",(actor['authorization_id'],)).fetchone()
     assert authorization is not None,'Segment lacks a durable authorization'
     actor=json.loads(authorization[0])['actor']
    assert actor['kind']=='controller' and actor['controller_id']==controller_id and actor['epoch']==1,'Workflow was advanced outside the native controller'
 human_confirmations=0
 for view in views.values():
  assert view['runtime']['status']=='completed' and all(s['status']=='completed' for s in view['runtime']['steps'])
  assert not any(item['data'].get('bypassed') for item in view['history'] if item['type']=='workflow_change')
  # Runtime workflow refs change; follow immutable revision ancestry rather than
  # trusting the mutable catalog or treating the revised graph as its own baseline.
  revision=view['runtime']['active_plan_revision_id'];seen=set()
  with sqlite3.connect(database.resolve().as_uri()+'?mode=ro',uri=True) as connection:
   while revision:
    assert revision not in seen,'Plan revision ancestry cycle'
    seen.add(revision)
    original=connection.execute("SELECT data FROM governance_records WHERE type='workflow_plan_revision' AND id=?",(revision,)).fetchone()
    assert original is not None,'Original frozen plan must remain available'
    frozen=json.loads(original[0]);assert frozen['instance_id']==view['record']['id']
    source=frozen_document(connection,frozen);revision=frozen.get('parent_revision_id')
  if context.get('unattended') or context.get('autonomous'):
   assert view['runtime']['role_agent_bindings']==frozen['role_agent_bindings'], 'Autonomous run replaced the frozen role bindings'
  verify_source_contract(source,view['plan'],context.get('unattended',False) or context.get('autonomous',False))
  for definition in view['plan']['steps']:
   if definition['confirmation']!='human':continue
   human_confirmations+=1
   step=next(s for s in view['runtime']['steps'] if s['step']==definition['key']);decision=confirmations[step['id']]
   assert decision['input_digest']==step['input_digest'] and decision['outputs']==step['outputs'] and not decision.get('override_completion')
 if context.get('expected_human_checkpoints'):
  assert human_confirmations==len(context['expected_human_checkpoints']), 'Default business checkpoints must retain actual Human confirmations'
 if context.get('default_automatic_confirmations'):
  assert human_confirmations==0 and not confirmations, 'Default automatic policy must not create Human approvals'
  with sqlite3.connect(database.resolve().as_uri()+'?mode=ro',uri=True) as connection:
   assert connection.execute("SELECT count(*) FROM governance_records WHERE type='workflow_human_decision' AND json_extract(data,'$.approved')=1").fetchone()[0]==0, 'No manual decision approval may advance the default workflow'
 def step(view,key):return next(s for s in view['runtime']['steps'] if s['step']==key)
 def receipt(view,key):
  current=step(view,key);assert current['status']=='completed'
  return view['outputs'][current['outputs']['result']]['value']
 def task(view,key):
  current=step(view,key);ident=current['turn_id']
  result=client.rpc('query.execution_task',{'turn_id':ident});task_snapshots[ident]=result
  if ident not in wire_deliveries:
   rendered=result['task']['rendered_input'];observed=None
   journals=output/'data/projects'/view['runtime']['project_id']/'execution/sessions'/current['session_id']/'coordinator'
   for journal in journals.glob('*.jsonl'):
    for line in journal.open():
     envelope=json.loads(line);frame=envelope['frame']
     if envelope['direction']=='out' and frame.get('method')=='turn/start' and any(rendered in part.get('text','') for part in frame['params']['input'] if part.get('type')=='text'):
      observed={'workflow':view['record']['id'],'step':key,'turn':ident,'session':current['session_id'],'journal':journal.name,'task_digest':result['task']['digest'],'rendered_utf8_bytes':len(rendered.encode()),'complete_task_sent':True}
   assert observed is not None,'Complete review task absent from actual native turn/start: '+key
   wire_deliveries[ident]=observed
  return result['task']['task']
 def normalized(path,cwd='/work'):
  if path.startswith(cwd.rstrip('/')+'/'):path=path[len(cwd.rstrip('/'))+1:]
  path=path.removeprefix('/work/').removeprefix('./');value=PurePosixPath(path)
  assert path and not value.is_absolute() and '..' not in value.parts,path
  return str(value)
 repo=output/'data/projects'/root['runtime']['project_id']/'repository'
 assert repo.is_dir() and repo.resolve().is_relative_to((output/'data/projects').resolve())
 environment={k:v for k,v in os.environ.items() if not k.startswith('GIT_')};environment.update(GIT_CONFIG_GLOBAL='/dev/null',GIT_CONFIG_NOSYSTEM='1',GIT_TERMINAL_PROMPT='0')
 def blob(revision,path):
  assert re.fullmatch('[0-9a-f]{40,64}',revision)
  return subprocess.run(['git','-C',str(repo),'-c','core.fsmonitor=false','show','--no-textconv',revision+':'+normalized(path)],check=True,capture_output=True,timeout=10,env=environment).stdout
 red=receipt(child,'red');green=receipt(child,'green');verified=receipt(child,'verify')
 assert red['status']=='succeeded' and red['expected_failure'] and red['assertion_failed'] and red['counts']['failed']>0 and red['container_id']
 for actual in [green,verified]:assert actual['status']=='succeeded' and actual['exit_code']==0 and actual['container_id'] and not actual['expected_failure']
 assert verified['candidate']==green['candidate']
 red_files={f['path']:f for f in red['execution']['files']};green_files={f['path']:f for f in green['execution']['files']}
 assert red_files and red_files==green_files,'Independent tests changed between platform Red and Green'
 for f in red_files.values():
  original=verify_git_file(red,f,blob(red['candidate'],f['path']),context['project'])
  assert original==verify_git_file(green,f,blob(green['candidate'],f['path']),context['project'])
 completed=receipt(child,'complete');assert completed['status']=='completed' and completed['task_id']==child['runtime']['inputs']['item']['id']
 implementation=step(child,'implementation');evidence_id=implementation['outputs']['evidence'];evidence=child['outputs'][evidence_id]['value'];runs=evidence['runs']
 definition=next(s for s in child['plan']['steps'] if s['key']=='implementation');delivery=definition['outputs']['evidence']['delivery_ref']
 required=child['runtime']['plan']['definitions'][delivery]['data']['content_schema']['properties']['runs']['items']['required']
 assert len(runs)>=2 and [r['sequence'] for r in runs]==sorted({r['sequence'] for r in runs})
 reds=[i for i,r in enumerate(runs) if r['phase']=='red'];greens=[i for i,r in enumerate(runs) if r['phase']=='green' and r['exit_code']==0]
 assert reds and greens and min(reds)<max(greens)
 for run in runs:
  assert set(required)<=set(run) and run['command'] and run['cwd'] and isinstance(run['stdout'],str) and isinstance(run['stderr'],str)
  if run['phase']=='red':assert run['exit_code'] not in (0,None)
  if 'environment' in required:
   assert {'runtime','version','platform','arch'}<=set(run['environment'])
   assert all(isinstance(run['environment'][k],str) and run['environment'][k] for k in ['runtime','version','platform','arch'])
   assert {'status','signal','error','timed_out','cancelled'}<=set(run['termination'])
   if run['phase']=='green':assert run['exit_code']==0 and run['termination']=={'status':'exited','signal':None,'error':None,'timed_out':False,'cancelled':False}
  for f in run['files']:
   assert hashlib.sha256(f['content'].encode()).hexdigest()==f['sha256'],f['path'];normalized(f['path'],run['cwd'])
 # Corroborate the delivered records against actual native command observations,
 # rather than trusting a model's final delivery as evidence of execution.
 command_observations=[];observed_ids=set()
 journals=output/'data/projects'/root['runtime']['project_id']/'execution/sessions'/implementation['session_id']/'coordinator'
 def records(value):
  if isinstance(value,dict):
   yield value
   for child_value in value.values():yield from records(child_value)
  elif isinstance(value,list):
   for child_value in value:yield from records(child_value)
 for journal in journals.glob('*.jsonl'):
  for line in journal.open():
   frame=json.loads(line)['frame'];item=frame.get('params',{}).get('item',{})
   if frame.get('method')!='item/completed' or item.get('type')!='commandExecution' or item.get('status')!='completed':continue
   body=item.get('aggregatedOutput') or ''
   for fragment in [body,*body.splitlines()]:
    try:observed=json.loads(fragment)
    except (ValueError,TypeError):continue
    for value in records(observed):
     if value in runs and (item['id'],value['sequence']) not in observed_ids:
      observed_ids.add((item['id'],value['sequence']))
      command_observations.append({'sequence':value['sequence'],'journal':journal.name,'item_id':item['id'],'command':item['command'],'tool_exit_code':item['exitCode'],'run':value})
 for run in runs:assert any(o['run']==run for o in command_observations),f"TDD run {run['sequence']} absent from actual native command output"
 (output/'native-tdd-observations.json').write_text(json.dumps(command_observations,ensure_ascii=False,indent=2))
 pairs=0;pending=None
 for run in runs:
  if run['phase']=='red':
   pending=run
   assert 'ERR_MODULE_NOT_FOUND' not in run['stdout']+run['stderr'], 'A loading failure cannot count as incremental Red'
  elif run['phase']=='green' and run['exit_code']==0 and pending is not None:
   assert run['command']==pending['command'] and run['cwd']==pending['cwd'], 'Incremental Red/Green must execute the same tests'
   tests=lambda r:{normalized(f['path'],r['cwd']):f['content'] for f in r['files'] if normalized(f['path'],r['cwd']).startswith(('test/','tests/'))}
   assert tests(run) and tests(run)==tests(pending), 'Incremental tests changed between Red and Green'
   pairs+=1;pending=None
 assert pairs>=context.get('required_increment_pairs',1),'Missing separately recorded incremental Red/Green pairs'
 # Older frozen contracts explicitly copied the platform Red. Incremental
 # contracts additionally preserve local intermediate states, which need not
 # have been committed as the platform baseline.
 platform_copy=any(all(run.get(k)==v for k,v in red['execution'].items()) for run in runs if run['phase']=='red')
 if 'environment' not in required:assert platform_copy,'Original frozen platform Red execution was changed'
 else:
  diagnostic=red['report'];assert 'ERR_MODULE_NOT_FOUND' not in diagnostic,'Loading failure cannot replace business Red'
  assert blob(red['candidate'],context.get('module_path','src/workflow-v5-'+context['suffix']+'/greeting.mjs'))
 for key in ['documentation','review','candidate_review']:
  current=step(child,key);rendered=task(child,key)
  assert current['inputs']['evidence']==rendered['inputs']['evidence']==evidence
  assert rendered['input_sources']['evidence']['source_output_id']==evidence_id
 assert receipt(child,'handoff')['inputs']['evidence']==evidence
 handed_off=receipt(root,'implementation')
 def contains_evidence(value):
  if value==evidence:return True
  if isinstance(value,dict):return any(contains_evidence(v) for v in value.values())
  if isinstance(value,list):return any(contains_evidence(v) for v in value)
  return False
 assert contains_evidence(handed_off),'Task handoff dropped raw TDD evidence'
 for key in ['closure_review','candidate_review']:
  current=step(root,key);rendered=task(root,key)
  source_id=step(root,'implementation')['outputs']['result']
  assert current['inputs']['tasks']==handed_off,'Feature input differs from its sealed handoff: '+key
  assert rendered['input_sources']['tasks']['source_output_id']==source_id
  delivered=rendered['inputs']['tasks']
  if delivered!=handed_off:
   with sqlite3.connect(database.resolve().as_uri()+'?mode=ro',uri=True) as connection:
    calls=[json.loads(row[0]) for row in connection.execute("SELECT data FROM governance_records WHERE type='platform_call'")]
   wire_items=[]
   journals=output/'data/projects'/root['runtime']['project_id']/'execution/sessions'/current['session_id']/'coordinator'
   for journal in journals.glob('*.jsonl'):
    for line in journal.open():
     envelope=json.loads(line);frame=envelope['frame']
     if envelope['direction']=='in' and frame.get('method')=='item/completed':wire_items.append({'journal':journal.name,'item':frame['params']['item']})
   proof=verify_chunk_reads(delivered,handed_off,source_id,current,calls,wire_items);proof['step']=key;input_reads.append(proof)
 diagnostic_red=red
 if any(s['step']=='red_diagnostics' for s in child['runtime']['steps']):
  diagnostic_red=receipt(child,'red_diagnostics')
  assert diagnostic_red['expected_failure'] and all(diagnostic_red[k]==red[k] for k in ['candidate','image_digest','recipe']) and diagnostic_red['execution']['files']==red['execution']['files']
  for key in ['review','candidate_review']:assert step(child,key)['inputs']['red_diagnostics']==diagnostic_red
  assert receipt(child,'handoff')['inputs']['red_diagnostics']==diagnostic_red
  failures=[json.loads(line) for line in diagnostic_red['report'].splitlines() if json.loads(line).get('event')=='fail']
  assert any('ERR_MODULE_NOT_FOUND' in json.dumps(r.get('diagnostic')) and 'greeting.mjs' in json.dumps(r.get('diagnostic')) for r in failures)
 publications=[];last_green=runs[greens[-1]]
 for view in [child,root]:
  candidate=receipt(view,'candidate');tests=receipt(view,'candidate_tests');published=receipt(view,'publish')
  assert candidate['parents']==[candidate['target_revision']] and candidate['diff']
  assert tests['status']=='succeeded' and tests['candidate']==candidate['revision'] and tests['exit_code']==0 and tests['container_id'] and tests['image_digest']==red['image_digest']
  expected_files=set(red_files)
  if view is root:expected_files.add(context.get('feature_test','tests/workflow-v5-'+context['suffix']+'-feature/behavior.test.mjs'))
  assert set(tests['recipe']['files'])==expected_files=={f['path'] for f in tests['execution']['files']}
  for f in tests['execution']['files']:
   verify_git_file(tests,f,blob(candidate['revision'],f['path']),context['project'])
  for f in last_green['files']:
   assert hashlib.sha256(f['content'].encode()).hexdigest()==f['sha256']
   path=normalized(f['path'],last_green['cwd']);assert blob(candidate['revision'],path)==f['content'].encode(),'Published candidate differs from tested final files: '+path
  allowed={normalized(f['path'],last_green['cwd']) for f in last_green['files']}|expected_files|{'README.md'}
  changed=subprocess.run(['git','-C',str(repo),'-c','core.fsmonitor=false','diff','--name-only',candidate['target_revision'],candidate['revision'],'--'],check=True,capture_output=True,timeout=10,env=environment).stdout.decode().splitlines()
  assert changed and set(changed)<=allowed,'Candidate exceeds the agreed scope'
  review_key='review' if view is child else 'closure_review';snapshot_key='implementation_snapshot' if view is child else 'tests_snapshot'
  review=step(view,review_key)
  if 'candidate' in review['inputs']:
   rendered=task(view,review_key);changes=receipt(view,snapshot_key)['changes']
   assert rendered['inputs']['candidate']==review['inputs']['candidate']==candidate
   assert rendered['inputs']['candidate_tests']==review['inputs']['candidate_tests']==tests
   assert rendered['inputs']['changes']==review['inputs']['changes']==changes and changes['revision']==candidate['source_revision']
  pr=published['pull_request'];assert pr['merged'] and pr['merge_commit']==pr['head']==candidate['revision'];publications.append(published)
 for ident,view in views.items():(output/(ident+'.json')).write_text(json.dumps(view,ensure_ascii=False,indent=2))
 (output/'execution-tasks.json').write_text(json.dumps(task_snapshots,ensure_ascii=False,indent=2))
 (output/'reviewer-wire-deliveries.json').write_text(json.dumps(list(wire_deliveries.values()),ensure_ascii=False,indent=2))
 (output/'reviewer-input-reads.json').write_text(json.dumps(input_reads,ensure_ascii=False,indent=2))
 (output/'raw-tdd-evidence.json').write_text(json.dumps(evidence,ensure_ascii=False,indent=2))
 (output/'publication-evidence.json').write_text(json.dumps(publications,ensure_ascii=False,indent=2))
 validation={'passed':True,'runs':len(runs),'increment_pairs':pairs,'unchanged_test_files':sorted(red_files),'platform_red_copied':platform_copy,'declared_run_fields':required,'no_bypass_or_waivers':True,'human_confirmation_count':human_confirmations,'human_confirmations_match_exact_results':True,'consumer_task_provenance_matches':True,'large_inputs_read_in_full':len(input_reads),'diagnostic_operation_id':diagnostic_red['operation_id'],'final_candidate_files_match_evidence':True,'independent_feature_test_included':True,'red_revision':red['candidate'],'green_revision':green['candidate']}
 (output/'raw-evidence-validation.json').write_text(json.dumps(validation,ensure_ascii=False,indent=2));return publications
