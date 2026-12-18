"""Real HTTP/SSE traffic alongside a native PM; never issues PM controls."""
from concurrent.futures import ThreadPoolExecutor
import hashlib
import http.client
import json
import math
from pathlib import Path
import select
import shutil
import subprocess
import threading
import time
import urllib.parse
import urllib.request
import uuid


def stats(values):
    values = sorted(values)
    def p(q):
        return values[max(0, math.ceil(len(values)*q)-1)] if values else None
    return {'count':len(values),'p50_ms':p(.5),'p95_ms':p(.95),'p99_ms':p(.99),'max_ms':values[-1] if values else None}


class NativeFrontendLoad:
    def __init__(self, client_type, origin, output, count=100):
        self.output=Path(output);self.output.mkdir()
        shutil.copy2(__file__,self.output/Path(__file__).name)
        self.origin=origin;self.count=count;self.target=None
        self.address=urllib.parse.urlsplit(origin)
        self.connections=threading.local()
        self.stop=threading.Event();self.rows=[];self.errors=[];self.guard=threading.Lock()
        self.sse=None;self.sse_ready=0;self.events=0
        c=client_type(origin)
        self.epoch=c.rpc('query.domain.active')['epoch']
        self.project=c.rpc('domain.project.create',{
            'epoch':self.epoch,'command_id':str(uuid.uuid4()),'title':'Independent HTTP load owners'
        })['id']
        self.targets=[]
        for n in range(count):
            feature=c.rpc('domain.entity.put',{
                'epoch':self.epoch,'project_id':self.project,'entity_id':str(uuid.uuid4()),
                'type_ref':'software-development.feature:1','command_id':str(uuid.uuid4()),
                'expected_revision':0,'data':{'title':f'Independent browser load {n}'},
            })
            self.targets.append({'entity_id':feature['id'],'revision':feature['revision'],'title':feature['data']['title']})
        cookie_jar=next(handler.cookiejar for handler in c.http.handlers if hasattr(handler,'cookiejar'))
        self.cookie='; '.join(f'{cookie.name}={cookie.value}' for cookie in cookie_jar)
        (self.output/'fixture.json').write_text(json.dumps({
            'clients':count,'project':self.project,'epoch':self.epoch,'features':self.targets,
            'factory_sha256':hashlib.sha256(Path(__file__).read_bytes()).hexdigest(),
            'native_controls':0,'history':'independent Draft Features; no fabricated turns/events',
        },indent=2))

    def request(self, method, params, kind, scheduled, client):
        sent=time.monotonic()
        request_id=str(uuid.uuid4())
        row={'request_id':request_id,'method':method,'kind':kind,'client':client,'scheduled':scheduled,
             'sent':sent,'sent_at_ms':time.time_ns()//1_000_000,'generator_queue_ms':(sent-scheduled)*1000}
        try:
            connection=getattr(self.connections,'http',None)
            if connection is None:
                connection=http.client.HTTPConnection(self.address.hostname,self.address.port,timeout=15)
                self.connections.http=connection
            connection.request('POST','/rpc',json.dumps({
                'jsonrpc':'2.0','id':request_id,'method':method,'params':params,
            }).encode(),{'Cookie':self.cookie,'Content-Type':'application/json','X-DevDesk-Trace-Id':request_id})
            with connection.getresponse() as response:body=response.read()
            value=json.loads(body)
            row['bytes']=len(body)
            if value.get('error'):row['error']=value['error']
            return value.get('result')
        except Exception as error:
            if connection is not None:
                connection.close()
                self.connections.http=None
            row['error']=repr(error)
            return None
        finally:
            done=time.monotonic();row.update(done=done,ms=(done-sent)*1000,scheduled_ms=(done-scheduled)*1000)
            with self.guard:
                self.rows.append(row)
                with (self.output/'rpc.jsonl').open('a') as stream:stream.write(json.dumps(row)+'\n')

    def begin(self, native_project):
        script=Path(__file__).with_name('native_sse_load.mjs')
        self.sse=subprocess.Popen(['node',str(script)],stdin=subprocess.PIPE,stdout=subprocess.PIPE,text=True)
        self.sse.stdin.write(json.dumps({
            'origin':self.origin,'cookie':self.cookie,'epoch':self.epoch,
            'projects':[native_project if n%2==0 else self.project for n in range(self.count)],
        })+'\n')
        self.sse.stdin.flush()
        if not select.select([self.sse.stdout],[],[],20)[0]:
            raise RuntimeError('Native load SSE subscriptions incomplete')
        self.sse_ready=json.loads(self.sse.stdout.readline()).get('ready',0)
        if self.sse_ready!=self.count:
            raise RuntimeError('Native load SSE subscriptions incomplete')
        self.started=time.monotonic()
        self.thread=threading.Thread(target=self.generate,daemon=True);self.thread.start()

    def attach(self, project, root):
        self.target={'project_id':project,'id':root}

    def generate(self):
        with ThreadPoolExecutor(max_workers=64) as pool:
            index=0
            while not self.stop.is_set():
                at=self.started+index/self.count
                if self.stop.wait(max(0,at-time.monotonic())):break
                n=index%self.count;target=self.target
                method=['query.execution_workspace','query.workflow_progress','query.workflow_driver','query.history','query.tool_calls'][index%5]
                if not target or method=='query.execution_workspace':params={'project_id':self.project}
                elif method in ['query.history','query.tool_calls']:params={'project_id':target['project_id'],'limit':20,'view':'summary'}
                else:params={**target,'view':'summary'} if method=='query.workflow_driver' else target
                if not target and method!='query.execution_workspace':method='query.execution_workspace'
                pool.submit(self.request,method,{**params,'domain_epoch':self.epoch},'read',at,n)
                if index%10==0:pool.submit(self.write,index//10,at)
                index+=1
            self.scheduled_reads=index
            self.scheduled_writes=(index+9)//10

    def write(self, n, at):
        client=n%self.count
        feature=self.targets[client]
        # At 10 writes/s each independent owner is touched once per ten seconds.
        # There is no automatic version rebasing or command retry.
        title=f'Native-load client {client}, write {n}'
        result=self.request('domain.entity.put',{
            'epoch':self.epoch,'project_id':self.project,'entity_id':feature['entity_id'],
            'command_id':str(uuid.uuid4()),'type_ref':'software-development.feature:1',
            'expected_revision':feature['revision'],'data':{'title':title},
        },'write',at,client)
        if result:
            feature['revision']+=1
            feature['title']=title

    def finish(self):
        self.stop.set()
        if hasattr(self,'thread'):
            self.thread.join(timeout=45)
            if self.thread.is_alive():self.errors.append({'generator_did_not_stop':True})
        if self.sse:
            try:
                report,_=self.sse.communicate(timeout=5)
                subscription=json.loads(report)
                if self.sse.returncode:
                    self.errors.append({'sse_exit_code':self.sse.returncode})
                self.events=subscription['events']
                self.errors.extend(subscription['errors'])
            except (ValueError, subprocess.TimeoutExpired) as error:
                self.sse.kill()
                self.sse.wait()
                self.errors.append({'sse_report_error':str(error)})
        for n, feature in enumerate(self.targets):
            value=self.request('query.domain.entity',{
                'epoch':self.epoch,'project_id':self.project,'entity_id':feature['entity_id'],
            },'verify',time.monotonic(),n)
            if value is None or value.get('revision')!=feature['revision'] or value.get('data',{}).get('title')!=feature['title']:
                self.errors.append({'client':n,'write_read_back_failed':True})
        active=self.count if hasattr(self,'thread') else 0
        elapsed=time.monotonic()-self.started if hasattr(self,'started') else 0
        summary={'clients':active,'prepared_targets':len(self.targets),'offered_read_rps':active,'offered_write_rps':active/10,'sse_connections':self.sse_ready,'events':self.events,'native_controls':0,'errors':self.errors,'scheduled_reads':getattr(self,'scheduled_reads',0),'scheduled_writes':getattr(self,'scheduled_writes',0),'elapsed_seconds':elapsed,'failures':[r for r in self.rows if r.get('error')],'local_only':True,'formal_p6':False}
        for kind in ['read','write']:
            selected=[r for r in self.rows if r['kind']==kind]
            summary[kind]={**stats([r['ms']for r in selected]),'generator_queue':stats([r['generator_queue_ms']for r in selected])}
        summary['by_method']={}
        for method in sorted({r['method'] for r in self.rows if r['kind'] in ('read','write')}):
            selected=[r for r in self.rows if r['method']==method and r['kind'] in ('read','write')]
            summary['by_method'][method]={
                **stats([r['ms'] for r in selected]),'failures':sum('error' in r for r in selected),
                'max_bytes':max(r.get('bytes',0) for r in selected),
                'scheduled_latency':stats([r['scheduled_ms'] for r in selected]),
            }
        (self.output/'summary.json').write_text(json.dumps(summary,indent=2))
        self.summary=summary
        return summary
