// Operator-side release runner. An execution key can attest an observation but cannot sign a build.
import { execFileSync } from 'node:child_process';
import { createHash, createPrivateKey, createPublicKey, randomUUID, sign, verify } from 'node:crypto';
import { existsSync, mkdirSync, readFileSync, realpathSync, statSync, writeFileSync } from 'node:fs';
import { isAbsolute, join } from 'node:path';
import { pathToFileURL } from 'node:url';

const need = (ok, reason) => { if (!ok) throw new Error(reason); };
const hash = data => createHash('sha256').update(data).digest('hex');
const digest = file => hash(readFileSync(file));
const bytes = s => Buffer.from(s, 'utf8');
const json = file => JSON.parse(readFileSync(file,'utf8'));
const stamp = (key,message) => sign(null,bytes(message),key).toString('base64');
const artifact = (source, sha) => 'devdesk-artifact-v1\n'+source+'\n'+sha;
const publicKey = key => createPublicKey(key).export({type:'spki',format:'der'}).subarray(-32).toString('base64');

function privateKey(file) {
  const mode=statSync(file);
  need(mode.isFile() && !(mode.mode & 0o077), 'A private key file is required');
  const key=createPrivateKey(readFileSync(file));
  need(key.asymmetricKeyType==='ed25519','An Ed25519 key is required');
  return key;
}

export function proof(file, source, key) {
  need(/^[0-9a-f]{40}$/.test(source),'Use a full Git commit');
  const sha256=digest(file);
  return {source,sha256,signature:stamp(key,artifact(source,sha256))};
}

export function check(file, identity, publisher) {
  const pub=createPublicKey({format:'der',type:'spki',key:Buffer.concat([
    Buffer.from('302a300506032b6570032100','hex'),Buffer.from(publisher,'base64')])});
  const {source,sha256,signature}=identity;
  need(isAbsolute(file) && file===realpathSync(file) && digest(file)===sha256 &&
    /^[0-9a-f]{40}$/.test(source) &&
    verify(null,bytes(artifact(source,sha256)),pub,Buffer.from(signature,'base64')),'Unverified binary or source');
}

function dataIdentity(path) {
  need(isAbsolute(path) && realpathSync(path)===path,'Use an exact dataset path');
  // --data is the parent passed to the Host. Its global dataset lives under core/.
  const marker=join(path,'core','.devdesk-dataset');
  need(realpathSync(marker)===marker,'Use the Host core dataset marker');
  const info=statSync(path,{bigint:true});
  return hash(info.dev+'-'+info.ino+'\n'+path+'\n'+digest(marker));
}

export function grant(raw,key) {
  const r=JSON.parse(raw);
  check(r.previous,r.baseline,r.publisher_key);
  need(publicKey(key)!==r.publisher_key && Number.isInteger(r.port) && r.port>0 && r.port<=65535,'Invalid release grant');
  need(r.project_id && r.repository && r.branch && r.previous!==r.candidate && isAbsolute(r.candidate),'Missing project, branch or binary');
  need(['http_ms','cli_ms'].every(k=>Number.isSafeInteger(r.limits[k]) && r.limits[k]>0),'Missing HTTP or CLI budget');
  need(Array.isArray(r.capabilities) && r.capabilities.length>0 && r.capabilities.every(name=>typeof name==="string" && name.length),"Missing capability selectors");
  need(r.inspector.sha256!==r.driver.sha256 && digest(r.modules)===r.modules_digest,'Missing independent inspector or module map');
  for(const tool of [r.driver,r.inspector]) need(isAbsolute(tool.file) && digest(tool.file)===tool.sha256,'Changed release adapter');
  return {executor_key:publicKey(key),publisher_key:r.publisher_key,baseline:r.baseline,
    executor_signature:stamp(key,'devdesk-recipe-v1\n'+hash(raw)),limits:r.limits,
    port:r.port,recipe_digest:hash(raw),dataset_digest:dataIdentity(r.data),source_pointer:'/revision'};
}

function invoke(tool,action,input,cwd) {
  need(digest(tool.file)===tool.sha256,'Changed release adapter');
  // No shell, login environment, operator key, access token or arbitrary command from project data.
  try {
    return JSON.parse(execFileSync(tool.file,[action],{cwd,input:JSON.stringify(input),
      env:{PATH:'/usr/bin:/bin:/usr/sbin:/sbin'},timeout:900000,stdio:['pipe','pipe','ignore']}));
  } catch { throw new Error('Release adapter did not provide a usable '+action+' receipt'); }
}

function client(r, request) {
  const origin='http://127.0.0.1:'+r.port;
  const post=(path,value,cookie='')=>fetch(origin+path,{method:'POST',redirect:'error',
    signal:AbortSignal.timeout(30000),headers:{'Content-Type':'application/json',cookie},body:JSON.stringify(value)});
  async function connect() {
    const access_token=process.env.DEVDESK_ACCESS_TOKEN;
    need(access_token,'Set the authorized Host access token');
    const response=await post('/session',{access_token});
    const cookie=response.headers.getSetCookie().map(v=>v.split(';')[0]).join('; ');
    need(response.ok && cookie,'Host authentication failed');
    return cookie;
  }
  async function rpc(method,args) {
    const id=randomUUID();
    const reply=await post('/rpc',{jsonrpc:'2.0',method,id,params:{...args,project_id:r.project_id,domain_epoch:r.domain_epoch}},await connect());
    const body=await reply.json();
    need(reply.ok && body.id===id && !body.error,'Host refused '+method);
    return body.result;
  }
  return {
    queue:after=>rpc('query.workflow_improvement',{view:'release_queue',after}),
    query:()=>rpc('query.workflow_improvement',{id:request}),
    submit:params=>rpc('workflow.improvement.release',params),
    async capabilities(){
      const response=await fetch(origin+'/capabilities?detail=1',{redirect:'error',signal:AbortSignal.timeout(30000),headers:{cookie:await connect()}});
      need(response.ok,'Cannot read capabilities');
      return response.json();
    },
  };
}

// One file per attempt. A started attempt without a result may only be inspected.
function journalEntry(key,file,identity,value){
  const message=v=>'devdesk-outbox-v1\n'+identity+'\n'+JSON.stringify(v);
  if (value===undefined) {
    const entry=json(file);
    need(verify(null,bytes(message(entry.value)),key,Buffer.from(entry.signature,'base64')),'Altered journal entry');
    return entry.value;
  }
  writeFileSync(file,JSON.stringify({value,signature:stamp(key,message(value))}),{flag:'wx',mode:0o600,flush:true});
}
function once(key,dir,name,execute,inspect){
  const done=join(dir,name+'.json'),started=join(dir,name+'.intent');
  if(existsSync(done))return journalEntry(key,done,name);
  const resume=existsSync(started);
  if(!resume)writeFileSync(started,JSON.stringify({created_at:Date.now()}),{flag:'wx',mode:0o600,flush:true});
  const value=resume?inspect():execute();
  journalEntry(key,done,name,value);
  return value;
}

export function measure(r,data,dir,operation_id,signer) {
  const {evaluation,verification_cases}=data.policy;
  const samples=[];
  for(let ordinal=0;ordinal<verification_cases.length*evaluation.repetitions*2;ordinal++){
    const pair=Math.floor(ordinal/2), index=Math.floor(pair/evaluation.repetitions);
    const baseline=pair%2===ordinal%2;
    const {inputs,key}=verification_cases[index];
    const binary=baseline?r.previous:r.candidate;
    const identity=baseline?r.baseline:data.release.candidate;
    check(binary,identity,r.publisher_key);
    const run_id=hash(JSON.stringify([operation_id,ordinal]));
    const sandbox=join(dir,run_id);
    const input={operation_id,run_id,ordinal,inputs,binary,sandbox};
    const result=once(signer,dir,run_id,()=>{
      mkdirSync(sandbox,{mode:0o700});
      return invoke(r.driver,'measure',input,sandbox);
    },()=>invoke(r.inspector,'measure',input,sandbox));
    need(result.run_id===run_id && result.subject===identity.sha256 && result.outputs && result.environment_digest,'Mismatched sample');
    samples.push({...result,ordinal,case:key,inputs_digest:hash(JSON.stringify(inputs))});
  }
  return {samples};
}

const lsof=process.platform==='darwin'?'/usr/sbin/lsof':'/usr/bin/lsof';
export function verifyListener(pid,port) {
  need(Number.isSafeInteger(pid) && pid>0 && Number.isSafeInteger(port) && port>0 && port<=65535,'Invalid listener');
  // macOS -Fp also emits file-descriptor records. Terse output is PID-only.
  const owner=execFileSync(lsof,['-nP','-a','-p',String(pid),'-iTCP:'+port,'-sTCP:LISTEN','-t'],
    {encoding:'utf8',stdio:['ignore','pipe','ignore']}).trim();
  need(owner===String(pid),'Listener identity changed');
}

function running(r,pid,binary){
  need(Number.isSafeInteger(pid) && pid>0,'Invalid service identity');
  const read=(cmd,args)=>execFileSync(cmd,args,{encoding:'utf8',stdio:['ignore','pipe','ignore']}).trim();
  const args=read('/bin/ps',['-ww','-p',String(pid),'-o','command=']);
  need((' '+args+' ').includes(' --data '+r.data+' ') && (' '+args+' ').includes(' --port '+r.port+' '),'Wrong service arguments');
  verifyListener(pid,r.port);
  need(read(lsof,['-a','-p',String(pid),'-d','txt','-Fn']).split('\n').includes('n'+binary),'Different running binary');
}

async function observe(r,api,row,dir,intent,reconcile,key) {
  const data=row.data;
  const {operation_id,action}=intent;
  const {origin_digest}=data.release;
  const base={operation_id,project_id:r.project_id,request_id:row.id};
  const driver=(method,payload)=>invoke(reconcile?r.inspector:r.driver,method,{...base,...payload},dir);
  if(action==='assess'){
    const modules=readFileSync(r.modules,'utf8');
    need(hash(modules)===r.modules_digest,'Module map changed');
    const capabilities=await api.capabilities();
    const {route,reason}=driver('assess',{origin:data.origin,capabilities,modules});
    const selected=Object.fromEntries(r.capabilities.map(k=>[k,Object.hasOwn(capabilities,k)?capabilities[k]:null]));
    need(modules.length<=8192 && JSON.stringify(selected).length<=8192,"Limit context to the relevant module and capabilities");
    return {origin_digest,route,reason,capabilities:selected,modules,capabilities_digest:hash(JSON.stringify(capabilities)),modules_digest:hash(modules)};
  }
  if(action==='build'){
    const {revision,pull_request:p,sync,synchronized}=data.delivery_receipt.result;
    need(/^[0-9a-f]{40}$/.test(revision) && p.repository===r.repository && p.base_branch===r.branch &&
      p.merged===true && p.merge_commit===revision && synchronized===true && sync.revision===revision &&
      sync.synchronized===true,'Missing merged and synchronized revision');
    const candidate=driver('build',{revision,repository:r.repository,binary:r.candidate});
    need(candidate.source===revision,'Wrong build source');
    check(r.candidate,candidate,r.publisher_key);
    return {candidate,delivery_digest:data.release.delivery_digest};
  }
  if(action==='verify') return measure(r,data,dir,operation_id,key);
  need(['adopt','rerun','rollback'].includes(action),'Invalid release operation');
  const restore=action==='rollback';
  const binary=restore?r.previous:r.candidate;
  const identity=restore?r.baseline:data.release.candidate;
  check(binary,identity,r.publisher_key);
  const {pid,outputs}=driver(action,{binary,port:r.port,data:r.data,origin:data.origin,inputs:data.policy.verification_cases[0].inputs});
  running(r,pid,binary);
  const current=await api.query();
  need(current.id===row.id && current.data.release.origin_digest===origin_digest &&
    current.data.release.candidate.sha256===data.release.candidate.sha256,'Wrong active project or request');
  if(restore)need(JSON.stringify(current.data)===JSON.stringify(data),'Archived evidence changed');
  const probe_digest=hash(JSON.stringify({operation_id,capabilities:await api.capabilities(),outputs}));
  running(r,pid,binary);
  check(binary,identity,r.publisher_key);
  return {...base,challenge:operation_id,subject:identity.sha256,port:r.port,pid,dataset_digest:dataIdentity(r.data),
    origin_digest,probe_digest,outputs,history_digest:restore?current.restore.data.history_digest:undefined};
}

// Perform one operation. Only a fresh claim can cause a side effect; a lost reply goes through inspection.
export async function step(raw,key,request,journal,api,expected) {
  const r=JSON.parse(raw), assigned=grant(raw,key);
  api??=client(r,request);
  const row=await api.query();
  need(row.id===request && row.data.policy.delegation.project_id===r.project_id,'Request mismatch');
  const authority=row.data.policy.platform.release;
  need(assigned.executor_key===authority.executor_key && assigned.recipe_digest===authority.recipe_digest &&
    assigned.port===authority.port && assigned.dataset_digest===authority.dataset_digest &&
    assigned.executor_signature===authority.executor_signature &&
    Object.keys(assigned.limits).length===Object.keys(authority.limits).length &&
    Object.entries(assigned.limits).every(([name,v])=>authority.limits[name]===v) &&
    assigned.publisher_key===authority.publisher_key && assigned.baseline.sha256===authority.baseline.sha256 &&
    assigned.baseline.source===authority.baseline.source && assigned.source_pointer===authority.source_pointer,'Release grant changed');
  if(expected) {
    // A finished request may have acquired a restore intent since discovery.
    // The service must never treat it as permission to roll back.
    const intent=row.data.release?.intent;
    need(!row.restore && row.data.status==='awaiting_release' && row.revision===expected.revision &&
      intent?.operation_id===expected.operation_id && intent.action===expected.action &&
      row.data.policy.require_human_decision===true &&
      ['assess','build','verify','adopt','rerun'].includes(intent.action),'Stale release queue entry');
    if(intent.action==='adopt'){
      const approval=row.data.adoption_decision, preview=row.data.adoption_preview;
      need(approval?.decision==='accept' && approval.request_id===request &&
        approval.candidate_digest===row.data.release.candidate.sha256 &&
        approval.preview_digest && approval.preview_digest===preview?.preview_digest &&
        preview.recipe_digest===assigned.recipe_digest && preview.dataset_digest===assigned.dataset_digest &&
        preview.port===assigned.port && preview.to_ref===approval.candidate_digest,'Deployment approval mismatch');
    }
  }
  const record=row.restore??row;
  const intent=record.data.release.intent;
  if(!intent)return row.data.status;
  const {operation_id,action,state}=intent;
  need(/^[0-9a-f]{64}$/.test(operation_id) && (action==='rollback')===Boolean(row.restore),'Bad operation');
  const dir=join(journal,operation_id);
  mkdirSync(dir,{recursive:true,mode:0o700});
  need(!(statSync(dir).mode & 0o077) && realpathSync(dir)===dir,'Use a private absolute journal directory');
  let revision=record.revision;
  const send=async(status,observation=null)=>{
    const statement=JSON.stringify({project_id:r.project_id,request_id:request,operation_id,action,
      revision,recipe_digest:assigned.recipe_digest,status,observation});
    const receipt=await api.submit({target:request,command_id:randomUUID(),expected_revision:revision,
      payload:{statement,signature:stamp(key,'devdesk-release-v1\n'+statement)}});
    need(receipt.operation_id===operation_id && receipt.revision===revision+1,'Unexpected Host receipt');
    revision=receipt.revision;
  };
  const result=join(dir,'receipt.json'),local=join(dir,'lease.json');
  need(['ready','claimed','unknown'].includes(state),'Invalid dispatch state');
  if(state==='ready'){
    await send('claim');
    journalEntry(key,local,operation_id,{action,request});
  } else if(action==='verify') {
    need(existsSync(local) && journalEntry(key,local,operation_id).request===request,'Original measurement journal required');
  }
  if(state==='claimed')await send('unknown');
  let observation;
  try {
    if(existsSync(result)){
      need(state!=='ready','Prior result without claim');
      observation=journalEntry(key,result,operation_id);
      if(action==='build') check(r.candidate,observation.candidate,r.publisher_key);
      if(['adopt','rerun','rollback'].includes(action)) observation=await observe(r,api,row,dir,intent,true,key);
    } else {
      observation=await observe(r,api,row,dir,intent,state!=='ready',key);
      journalEntry(key,result,operation_id,observation);
    }
  } catch(error) {
    if(state==='ready')await send('unknown').catch(()=>{});
    throw error;
  }
  await send(state==='ready'?'observed':'reconciled',observation);
  return action;
}

// One project and one frozen release environment per service. Process at most one
// operation per pass. A competing instance must still win the Host's claim.
export async function servicePass(raw,key,journal,after,connect=client){
  const r=JSON.parse(raw), recipe=hash(raw);
  const page=await connect(r).queue(after);
  need(Array.isArray(page?.items),'Invalid release queue');
  const eligible=page.items.filter(item=>item.recipe_digest===recipe);
  const item=eligible.find(i=>['claimed','unknown'].includes(i.state))??eligible[0];
  if(!item)return {after:page.next_after??undefined};
  need(typeof item.id==='string' && item.id.startsWith('workflow_improvement_request:') &&
    Number.isSafeInteger(item.revision) && item.revision>0 &&
    ['ready','claimed','unknown'].includes(item.state),'Invalid queue entry');
  const action=await step(raw,key,item.id,journal,connect(r,item.id),item);
  return {action,after:page.next_after??undefined};
}

async function serve(raw,key,journal){
  grant(raw,key);
  need(isAbsolute(journal) && realpathSync(journal)===journal && statSync(journal).isDirectory() &&
    !(statSync(journal).mode & 0o077),'Use a private service journal');
  let after,failures=0,stopping=false;
  const stop=()=>{ stopping=true; };
  process.once('SIGTERM',stop);
  process.once('SIGINT',stop);
  while(!stopping){
    let delay=5000;
    try{
      const pass=await servicePass(raw,key,journal,after);
      after=pass.after;
      failures=0;
      if(pass.action) console.log('Observed release operation',pass.action);
      if(after || pass.action) delay=500;
    }catch(error){
      // The next pass reads the actual claim state, never replays a prior command.
      after=undefined;
      delay=Math.min(60000,1000*2**Math.min(++failures,6));
      if(failures===1 || failures%10===0) console.error('Release service waiting',error.message.split('\n')[0].slice(0,160));
    }
    if(!stopping)await new Promise(resolve=>setTimeout(resolve,delay));
  }
}

if(process.argv[1] && import.meta.url===pathToFileURL(process.argv[1]).href){
  process.umask(0o077);
  const [mode,file,keyFile,ref,journal]=process.argv.slice(2);
  try {
    const key=privateKey(keyFile);
    if(mode==='attest')console.log(JSON.stringify({publisher_key:publicKey(key),identity:proof(file,ref,key)}));
    else if(mode==='grant')console.log(JSON.stringify(grant(readFileSync(file),key)));
    else if(mode==='step')console.log(await step(readFileSync(file),key,ref,journal));
    else if(mode==='serve')await serve(readFileSync(file),key,ref);
    else throw new Error('Select attest, grant, serve or step');
  } catch(error) {
    console.error('Release halted.',error.message.split('\n')[0].slice(0,180));
    process.exitCode=1;
  }
}
