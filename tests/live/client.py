"""Small local acceptance client. Project pinning and unique commands are explicit."""
import http.cookiejar,json,time,urllib.request,uuid

from pathlib import Path as _Path
import sys as _sys
_sys.path.insert(0, str(_Path(__file__).resolve().parents[1] / "support"))
from host_session import session_body
class Client:
 def __init__(self,url='http://127.0.0.1:51751',project=None,timeout=180,domain_epoch=None):
  self.url=url;self.project=project;self.timeout=timeout;self.domain_epoch=domain_epoch;self.http=urllib.request.build_opener(urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar()));deadline=time.monotonic()+15
  while True:
   try:
    endpoint = urllib.request.Request(url+'/session',data=session_body(url),headers={'Content-Type':'application/json'})
    self.http.open(endpoint,timeout=3).close()
    break
   # A Host that is still starting has written neither its session file nor its port.
   except (urllib.error.URLError,FileNotFoundError):
    if time.monotonic()>=deadline:raise
    time.sleep(.2)
 def rpc(self,method,params=None):
  params=dict(params or {})
  if self.project:params.setdefault('project_id',self.project)
  if self.domain_epoch is not None:params.setdefault('domain_epoch',self.domain_epoch)
  req=urllib.request.Request(self.url+'/rpc',data=json.dumps({'jsonrpc':'2.0','id':1,'method':method,'params':params}).encode(),headers={'Content-Type':'application/json'})
  value=json.load(self.http.open(req,timeout=self.timeout))
  if 'error' in value:raise RuntimeError(method+': '+value['error']['data']['code']+': '+value['error']['message'])
  return value['result']
 def command(self,method,target=None,revision=None,payload=None,command_id=None):
  return self.rpc(method,{'command_id':command_id or str(uuid.uuid4()),'target':target,'expected_revision':revision,'payload':payload or {}})
 def open(self,project):
  self.rpc('query.ui_bootstrap',{'project_id':project});self.project=project
 def start_domain_feature(self, *, title, requirement, workflow_ref, mode, configuration_id=None, target_branch=None, evidence=None):
  request_scope = {'epoch': self.domain_epoch, 'project_id': self.project}
  data = {'title': title, 'initial_requirement': requirement}
  if target_branch:
      data['target_branch'] = target_branch
  feature = self.rpc('domain.entity.put', {
      **request_scope, 'entity_id': str(uuid.uuid4()), 'type_ref': 'software-development.feature:1',
      'command_id': str(uuid.uuid4()), 'expected_revision': 0,
      'data': data, 'relations': {},
  })
  selection = {'workflow_ref': workflow_ref, 'mode': mode}
  if configuration_id:
      view = self.rpc('query.work_configuration', {'owner_id': feature['id'], 'view': 'start'})
      if view['configuration']['id'] != configuration_id:
          raise RuntimeError('Effective work configuration differs from saved project revision')
      if view['configuration']['data']['orchestration']['mode'] != mode:
          raise RuntimeError('Effective work mode differs from saved project selection')
      selection = {'work_configuration_ref': configuration_id}
  started = self.rpc('domain.workflow.start', {
      **request_scope, 'entity_id': feature['id'], 'expected_revision': feature['revision'],
      **selection, 'command_id': str(uuid.uuid4()), 'inputs': {},
  })
  if evidence:
      (evidence / 'start-receipt.json').write_text(json.dumps(started, ensure_ascii=False, indent=2))
  return feature['id'], started['execution_id']
 def feature(self,feature):return self.rpc('query.workspace',{'feature_id':feature,'limit':100})['detail']
 def discuss(self,owner,revision,role,provider,prompt,timeout=240,work_type='discussion'):
  records=self.rpc('query.configurations',{'include_history':False,'limit':1000})['records'];by_id={r['id']:r for r in records}
  agent=next((r for r in records if r['type']=='agent' and by_id.get(r.get('role_ref'),{}).get('definition_id')=='builtin-role-'+role and by_id.get(by_id.get(r.get('capability_ref'),{}).get('harness_ref'),{}).get('data',{}).get('provider')==provider),None)
  if agent is None:raise RuntimeError('Configure a complete current Agent for the requested role and provider before this probe')
  sid=self.command('session.open',owner,revision,{'agent':agent['id'],'work_type':work_type})['id']
  state=self.rpc('query.session',{'id':sid});tid=self.command('conversation.send',sid,state['session']['revision'],{'client_message_id':str(uuid.uuid4()),'input':prompt})['id'];end=time.monotonic()+timeout
  while time.monotonic()<end:
   state=self.rpc('query.session',{'id':sid,'limit':100});turn=next(t for t in state['turns'] if t['id']==tid)
   if turn['status'] in ['failed','cancelled','needs_reconciliation']:raise AssertionError('turn '+tid+': '+turn['status'])
   if turn['status']=='completed':return sid,tid,state
   time.sleep(.5)
  raise TimeoutError('turn deadline '+tid)
 def wait(self,read,predicate,timeout=300):
  end=time.monotonic()+timeout
  while time.monotonic()<end:
   value=read()
   if predicate(value):return value
   time.sleep(.5)
  raise TimeoutError('acceptance deadline')
