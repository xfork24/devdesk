import test from 'node:test';
import { execFileSync } from 'node:child_process';
import assert from 'node:assert/strict';
import { createHash, generateKeyPairSync, verify } from 'node:crypto';
import { mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createServer } from 'node:net';
import { once } from 'node:events';
import { grant,proof,step,servicePass,verifyListener,releaseClient,serviceUnit } from '../../scripts/release/platform-release.mjs';

const digest=x=>createHash('sha256').update(x).digest('hex');

function fixture(t,action){
  const root=realpathSync(mkdtempSync(join(tmpdir(),'platform-release-')));
  t.after(()=>rmSync(root,{recursive:true,force:true}));
  const file=(name,value)=>{
    const path=join(root,name);
    writeFileSync(path,value,{mode:0o700});
    return path;
  };
  const executable=(name,program)=>{
    const content='#!'+process.execPath+'\n'+
      'const fs=require("node:fs"),crypto=require("node:crypto");const req=JSON.parse(fs.readFileSync(0));\n'+
      'fs.appendFileSync('+JSON.stringify(join(root,'calls'))+','+JSON.stringify(name)+'+" "+process.argv[2]+" "+req.ordinal+"\\n");\n'+program;
    return {file:file(name,content),sha256:digest(content)};
  };
  const {privateKey:publisher,publicKey:publicPart}=generateKeyPairSync('ed25519');
  const {privateKey:key}=generateKeyPairSync('ed25519');
  const previous=file('previous','P'),candidate=file('candidate','C');
  const baseline=proof(previous,'a'.repeat(40),publisher),built=proof(candidate,'b'.repeat(40),publisher);
  const driver=executable('driver.cjs',`
    if(process.argv[2]==="build") console.log(JSON.stringify(${JSON.stringify(built)}));
    else if(process.argv[2]==="assess")console.log(JSON.stringify({route:'configuration',reason:'already available'}));
    else {
      const row=JSON.stringify({run_id:req.run_id,subject:crypto.createHash('sha256').update(fs.readFileSync(req.binary)).digest('hex'),
        outputs:{original:req.inputs},environment_digest:"f".repeat(64),metrics:{cli_ms:12,http_ms:8},elapsed_ms:25,interventions:0,tokens:3});
      fs.writeFileSync('observation',row);
      if(req.ordinal===7)process.exit(1);
      console.log(row);
    }
  `);
  const inspector=executable('inspect.cjs','console.log(fs.readFileSync("observation","utf8"));');
  mkdirSync(join(root,'core'));
  file('core/.devdesk-dataset','dataset');
  const recipe={previous,candidate,baseline,project_id:'project',repository:'r',branch:'target',port:8787,data:root,
    publisher_key:publicPart.export({type:'spki',format:'der'}).subarray(-32).toString('base64'),
    capabilities:['available'],modules:file('modules','map'),modules_digest:digest('map'),limits:{http_ms:20,cli_ms:30},driver,inspector};
  const raw=JSON.stringify(recipe);
  const authorized=grant(raw,key);
  const request='workflow_improvement_request:test', operation_id=digest(action);
  const intent={action,state:'ready',operation_id};
  const data={policy:{delegation:{project_id:'project'},platform:{release:authorized},evaluation:{repetitions:3},
    verification_cases:Array.from({length:5},(_,id)=>({key:'case-'+id,inputs:{id}}))},
    release:{intent,candidate:built,origin_digest:digest('original'),delivery_digest:digest('receipt')},
    delivery_receipt:{result:{revision:built.source,pull_request:{repository:'r',base_branch:'target',merged:true,merge_commit:built.source},
      synchronized:true,sync:{synchronized:true,revision:built.source}}}};
  const row={id:request,revision:1,data};
  const events=[];
  const api={query:()=>structuredClone(row),capabilities:()=>({available:true}),
    submit:({expected_revision,target,payload})=>{
      assert.equal(target,request);
      assert.equal(expected_revision,row.revision);
      assert.ok(verify(null,Buffer.from("devdesk-release-v1\n"+payload.statement),key,Buffer.from(payload.signature,'base64')));
      const message=JSON.parse(payload.statement);
      assert.equal(message.operation_id,operation_id);
      assert.equal(message.revision,row.revision);
      assert.equal(message.recipe_digest,digest(raw));
      events.push(message);
      if(message.status==='claim')intent.state='claimed';
      else if(message.status==='unknown')intent.state='unknown';
      else data.release.intent=null;
      return {revision:++row.revision,operation_id};
    }};
  const queued=()=>({id:request,revision:row.revision,recipe_digest:authorized.recipe_digest,...intent});
  api.queue=()=>({items:[queued()]});
  row.data.status='awaiting_release';
  row.data.policy.require_human_decision=true;
  const serve=()=>servicePass(raw,key,root,undefined,()=>api);
  return {root,data,api,events,recipe,serve,queued,run:()=>step(raw,key,request,root,api),calls:()=>readFileSync(join(root,'calls'),'utf8').trim().split('\n')};
}

test('release binds the core dataset below the Host --data parent before claiming',async t=>{
  const a=fixture(t,'assess');
  writeFileSync(join(a.root,'.devdesk-dataset'),'dataset');
  writeFileSync(join(a.root,'core','.devdesk-dataset'),'replacement');
  await assert.rejects(a.run(),/Release grant changed/);
  assert.deepEqual(a.events,[]);
});

test('V08 authenticates publisher, recipe and merged source before accepting a build',async t=>{
  const a=fixture(t,'assess');
  await a.run();
  assert.equal(a.events.at(-1).observation.route,'configuration');
  const b=fixture(t,'build');
  await b.run();
  assert.equal(b.events.at(-1).observation.candidate.sha256,digest('C'));
  const mismatch=fixture(t,'build');
  mismatch.data.delivery_receipt.result.pull_request.merge_commit='c'.repeat(40);
  await assert.rejects(mismatch.run(),/synchronized revision/);
  assert.equal(mismatch.events.at(-1).status,'unknown');
  const tamper=fixture(t,'build');
  writeFileSync(tamper.recipe.candidate,'changed');
  await assert.rejects(tamper.run(),/Unverified binary/);
});

test('V09 a lost observation is reconciled from the sealed outbox, never reissued',async t=>{
  for(const changed of [false,true]){
    const f=fixture(t,'build');
    const send=f.api.submit;
    f.api.submit=cmd=>{
      if(JSON.parse(cmd.payload.statement).status==='observed')throw Error('lost reply');
      return send(cmd);
    };
    await assert.rejects(f.run(),/lost reply/);
    if(changed){
      writeFileSync(join(f.root,digest('build'),'receipt.json'),'{"value":"forged","signature":"x"}');
      await assert.rejects(f.run(),/Altered journal/);
    }else{
      await f.run();
      assert.deepEqual(f.events.map(e=>e.status),['claim','unknown','reconciled']);
    }
    assert.equal(f.calls().length,1);
  }
});

test('V16 interrupted pair recovers from the original sandbox and charges all 30 attempts',async t=>{
  const f=fixture(t,'verify');
  await assert.rejects(f.run(),/measure receipt/);
  assert.equal(f.events.at(-1).status,'unknown');
  await f.run();
  const {samples}=f.events.at(-1).observation;
  assert.equal(samples.length,30);
  assert.equal(new Set(samples.map(row=>row.run_id)).size,30);
  assert.equal(samples.reduce((n,row)=>n+row.tokens,0),90);
  for(const [i,row] of samples.entries()){
    assert.equal(row.subject,digest(Math.floor(i/2)%2===i%2?'P':'C'));
    assert.equal(row.outputs.original.id,Math.floor(i/6));
  }
  const calls=f.calls();
  assert.equal(calls.length,31);
  assert.deepEqual(calls.filter(line=>line.startsWith('inspect.')),['inspect.cjs measure 7']);
});

test('release verifies the real loopback listener by PID on macOS and Linux',async t=>{
  const server=createServer();
  t.after(()=>server.close());
  server.listen(0,'127.0.0.1');
  await once(server,'listening');
  const {port}=server.address();
  verifyListener(process.pid,port);
  assert.throws(()=>verifyListener(process.ppid,port));
});

test('service selects only its own queued intent and never runs a stale or implicit rollback', async t=>{
  const f=fixture(t,'assess');
  f.api.queue=()=>({items:[{...f.queued(),recipe_digest:digest('other')}],next_after:'next'});
  assert.deepEqual(await f.serve(),{after:'next'});
  f.api.queue=()=>({items:[{...f.queued(),revision:42}]});
  await assert.rejects(f.serve(),/Stale/);
  assert.equal(f.events.length,0);
  f.api.queue=()=>({items:[f.queued()]});
  assert.equal((await f.serve()).action,'assess');
  assert.deepEqual(f.events.map(e=>e.status),['claim','observed']);
  const undo=fixture(t,'rollback');
  await assert.rejects(undo.serve(),/Stale/);
  assert.equal(undo.events.length,0);
});

test('service will not claim a switch without the operator decision for this exact environment',async t=>{
  const f=fixture(t,'adopt');
  await assert.rejects(f.serve(),/approval mismatch/);
  f.data.adoption_decision={decision:'accept',request_id:f.queued().id,
    candidate_digest:f.data.release.candidate.sha256,preview_digest:digest('preview')};
  f.data.adoption_preview={preview_digest:digest('preview'),recipe_digest:f.queued().recipe_digest,
    dataset_digest:digest('foreign'),port:f.recipe.port,to_ref:f.data.release.candidate.sha256};
  await assert.rejects(f.serve(),/approval mismatch/);
  assert.equal(f.events.length,0);
});

test('service authenticates once, rejects broad sessions and rediscovers after a lost claim',async()=>{
  const r={project_id:'one',domain_epoch:7,port:8123};
  let sessions=0,commands=0;
  const identity={operator:true,grant:{role:'release_executor',project_id:'one'},domain_epoch:7,
    actions:['query.workflow_improvement','workflow.improvement.release']};
  const connect=releaseClient(r,'private',true,async (url,options)=>{
    const path=new URL(url).pathname;
    if(path==='/session'){
      sessions++;
      assert.equal(options.headers.cookie,undefined);
      return new Response(null,{headers:{'set-cookie':'session='+sessions+'; HttpOnly'}});
    }
    assert.equal(options.headers.cookie,'session='+sessions);
    if(path==='/session/audit'){
      assert.equal(new URL(url).search,'?self=1');
      return Response.json(identity);
    }
    assert.equal(path,'/rpc');
    const {id,method,params}=JSON.parse(options.body);
    if(method==='workflow.improvement.release'){
      commands++;
      return new Response(null,{status:401});
    }
    return Response.json({id,result:params.view});
  });
  await assert.rejects(connect(r).queue(),/dedicated/);
  identity.operator=false;
  identity.grant.project_id='other';
  await assert.rejects(connect(r).queue(),/dedicated/);
  identity.grant.project_id='one';
  assert.equal(await connect(r).queue(),'release_queue');
  assert.equal(await connect(r,'one').query(),'release_work');
  assert.equal(sessions,3);
  await assert.rejects(connect(r,'one').submit({}),/refused/);
  assert.equal(await connect(r).queue(),'release_queue');
  assert.equal(sessions,4);
  assert.equal(commands,1);
});

test('service definitions pin the dataset and arguments, without shell interpolation or inline tokens',()=>{
  const identity=digest('dataset');
  const args=['/opt/bin/node','/opt/DevDesk & <tools>/release.mjs','managed','/tmp/"%u$KEY','/opt/private/key','/tmp/outbox','/opt/private/token',digest('recipe'),'pubkey'];
  const mac=serviceUnit('darwin',identity,args);
  assert.equal(mac.file,'devdesk.release.'+identity+'.plist');
  assert.ok(mac.body.includes('DevDesk &amp; &lt;tools&gt;'));
  if(process.platform==='darwin'){
    const plist=JSON.parse(execFileSync('/usr/bin/plutil',['-convert','json','-o','-','-'],{input:mac.body}));
    assert.deepEqual(plist.ProgramArguments,args);
    assert.equal(plist.KeepAlive,true);
  }
  const linux=serviceUnit('linux',identity,args);
  assert.ok(linux.body.includes('ExecStart=:"/opt/bin/node"'));
  assert.ok(linux.body.includes('"/tmp/\\"%%u$KEY"'));
  assert.ok(!linux.body.includes('Environment='));
  assert.throws(()=>serviceUnit('linux',identity,[...args,'\nExecStart=bad']),/Invalid/);
  assert.throws(()=>serviceUnit('darwin','../foreign',args),/Invalid/);
  assert.throws(()=>serviceUnit('unknown',identity,args),/Unsupported/);
});

test('a restarted Host reauthenticates read-only work once without retrying a command',async()=>{
  let sessions=0,queries=0;
  const r={project_id:'local',domain_epoch:3,port:8123};
  const api=releaseClient(r,'private',true,async(url,options)=>{
    const path=new URL(url).pathname;
    if(path==='/session')return new Response(null,{headers:{'set-cookie':'session='+(++sessions)}});
    if(path==='/session/audit')return Response.json({operator:false,grant:{role:'release_executor',project_id:'local'},domain_epoch:3,
      actions:['query.workflow_improvement','workflow.improvement.release']});
    const {id,method}=JSON.parse(options.body);
    assert.equal(method,'query.workflow_improvement');
    queries++;
    if(queries===2 || queries>3)return new Response(null,{status:401});
    return Response.json({id,result:queries});
  })(r,'work');
  assert.equal(await api.query(),1);
  assert.equal(await api.query(),3);
  assert.equal(sessions,2);
  await assert.rejects(api.query(),/refused/);
  assert.equal(queries,5);
});

test('source supervisor checks the current claim, exact approved process and sample side',async()=>{
  const {authorized}=await import('../../scripts/release/source-host.mjs');
  const r={port:8000,project_id:'one',previous:'a',candidate:'b'};
  const raw=JSON.stringify(r),operation_id=digest('operation'),recipe_digest=digest(raw);
  const request_id='workflow_improvement_request:test',candidate_digest=digest('candidate'),preview_digest=digest('preview');
  const intent={operation_id,state:'claimed',action:'adopt'};
  const inputs={group:'rpc',name:'query.history'};
  const data={policy:{delegation:{project_id:'one'},require_human_decision:true,
    verification_cases:[{inputs}],evaluation:{repetitions:3},platform:{release:{recipe_digest,dataset_digest:'data'}}},
    release:{intent,candidate:{sha256:candidate_digest}},
    adoption_decision:{decision:'accept',request_id,candidate_digest,preview_digest},
    adoption_preview:{recipe_digest,dataset_digest:'data',port:8000,to_ref:candidate_digest,preview_digest}};
  const row={id:request_id,data},input={operation_id,request_id};
  authorized(r,raw,row,'adopt',input);
  for(const [key,wrong] of Object.entries({port:8001,dataset_digest:'other',preview_digest:'other',to_ref:'other'})){
    const changed=structuredClone(row);changed.data.adoption_preview[key]=wrong;
    assert.throws(()=>authorized(r,raw,changed,'adopt',input));
  }
  intent.state='ready';
  assert.throws(()=>authorized(r,raw,row,'adopt',input));
  intent.state='claimed';intent.action='verify';
  Object.assign(input,{run_id:digest(JSON.stringify([operation_id,0])),ordinal:0,binary:'a',inputs});
  authorized(r,raw,row,'measure',input);
  assert.throws(()=>authorized(r,raw,row,'measure',{...input,binary:'b'}));
  assert.throws(()=>authorized(r,raw,row,'measure',{...input,inputs:{group:'rpc',name:'other'}}));
});

test('source installation separates the project approver from the release executor', async t => {
  const {provisionPrincipals}=await import('../../scripts/release/source-host.mjs');
  const dir=mkdtempSync(join(tmpdir(),'source-principals-'));
  t.after(()=>rmSync(dir,{recursive:true,force:true}));
  provisionPrincipals(dir,'project');
  const raw=readFileSync(join(dir,'principals.json'),'utf8');
  const {subjects}=JSON.parse(raw);
  assert.equal(subjects.length,2);
  assert.equal(new Set(subjects.map(s=>s.key_sha256)).size,2);
  for (const [name,role] of [['approver','approver'],['worker','release_executor']]) {
    const path=join(dir,name+'.token');
    const key=readFileSync(path,'utf8');
    assert.equal(statSync(path).mode&0o077,0);
    assert.ok(!raw.includes(key));
    assert.deepEqual(subjects.find(s=>s.key_sha256===digest(key)).grant,{project_id:'project',role,version:1});
  }
  assert.throws(()=>provisionPrincipals(dir,'other'));
  assert.equal(readFileSync(join(dir,'principals.json'),'utf8'),raw);
});

test('matching discovery alone cannot attribute a refusal to configuration',async()=>{
  const {assessDiscovery}=await import('../../scripts/release/source-host.mjs');
  const check={step:'discovery',port:'result',pointer:'/available',equals:true};
  assert.equal(assessDiscovery([check],{available:true}).route,'not_reproduced');
  assert.equal(assessDiscovery([check],{available:false}).route,'platform');
  for (const checks of [[],[{...check,op:'schema_valid'}],[{...check,pointer:'/missing'}],[{...check,equals:{}}]])
    assert.throws(()=>assessDiscovery(checks,{available:true}),/Unknown discovery predicate/);
});

test('a new version that does not start leaves the old one serving', async () => {
  const {replaceHost}=await import('../../scripts/release/source-host.mjs');
  const log = [];
  const ports = {
    stop: async (child) => log.push(`stop ${child}`),
    launch: async (binary) => {
      log.push(`start ${binary}`);
      if (binary === 'broken') throw new Error('did not listen');
      return `${binary}-process`;
    },
  };
  const kept = await replaceHost('old-process', 'old', 'broken', ports);
  assert.equal(kept.child, 'old-process');
  assert.match(kept.failure.message, /did not listen/);
  assert.deepEqual(log, ['stop old-process', 'start broken', 'start old']);
  assert.deepEqual(await replaceHost('old-process', 'old', 'new', ports), { child: 'new-process' });
});
