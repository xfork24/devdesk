// Operator-side release runner. An execution key can attest an observation but cannot sign a build.
import { execFileSync } from 'node:child_process';
import { createHash, createPrivateKey, createPublicKey, randomUUID, sign, verify } from 'node:crypto';
import { existsSync, mkdirSync, readFileSync, realpathSync, statSync, writeFileSync } from 'node:fs';
import { isAbsolute, join } from 'node:path';
import { homedir } from 'node:os';
import { fileURLToPath, pathToFileURL } from 'node:url';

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
  if(r.source_host) {
    for(const [tool,name] of [[r.driver,'source-client.mjs'],[r.inspector,'source-inspect.mjs']]){
      need(tool.file===fileURLToPath(new URL(name,import.meta.url)) && tool.directory===r.source_host.directory && tool.publisher_key===r.publisher_key,'Wrong bundled adapter');
    }
    need(r.source_host.controller===digest(fileURLToPath(new URL('source-host.mjs',import.meta.url))),'Changed Host supervisor');
  }
  for(const tool of [r.driver,r.inspector]) need(isAbsolute(tool.file) && digest(tool.file)===tool.sha256,'Changed release adapter');
  const receipt={executor_key:publicKey(key),publisher_key:r.publisher_key,baseline:r.baseline,
    executor_signature:stamp(key,'devdesk-recipe-v1\n'+hash(raw)),limits:r.limits,
    port:r.port,recipe_digest:hash(raw),dataset_digest:dataIdentity(r.data),source_pointer:'/revision'};
  if(r.source_host){
    const {project_id,repository,branch}=r;
    need([project_id,repository,branch].every(v=>typeof v==='string'&&v&&!/[\r\n]/.test(v)) &&
      !['main','master'].includes(branch),'Missing dedicated source branch');
    const signature=stamp(key,['devdesk-source-profile-v1',receipt.recipe_digest,receipt.dataset_digest,
      receipt.baseline.sha256,r.port,project_id,repository,branch].join('\n'));
    receipt.source_profile={project_id,repository,branch,signature};
  }
  return receipt;
}

function invoke(tool,action,input,cwd) {
  need(digest(tool.file)===tool.sha256,'Changed release adapter');
  // No shell, login environment, operator key, access token or arbitrary command from project data.
  try {
    const builtin=tool.directory && ['source-client.mjs','source-inspect.mjs'].some(name=>tool.file===fileURLToPath(new URL(name,import.meta.url)));
    const command=builtin?process.execPath:tool.file;
    const argv=builtin?[tool.file,action]:[action];
    const body=builtin?{config:{directory:tool.directory,publisher_key:tool.publisher_key},input}:input;
    return JSON.parse(execFileSync(command,argv,{cwd,input:JSON.stringify(body),
      env:{PATH:'/usr/bin:/bin:/usr/sbin:/sbin'},timeout:900000,stdio:['pipe','pipe','ignore']}));
  } catch { throw new Error('Release adapter did not provide a usable '+action+' receipt'); }
}

// One session per supervised worker. Never replay a failed POST on a reconnect.
// The following pass must rediscover the operation and inspect its claim state.
export function releaseClient(r, token, scoped=true, transport=fetch) {
  const origin='http://127.0.0.1:'+r.port;
  let cookie='';
  async function send(path, value) {
    const options={redirect:'error',signal:AbortSignal.timeout(30000),headers:{}};
    if(cookie) options.headers.cookie=cookie;
    if(value!==undefined) {
      options.method='POST';
      options.headers['Content-Type']='application/json';
      options.body=JSON.stringify(value);
    }
    const reply=await transport(origin+path,options);
    if(reply.status===401 || reply.status===403)cookie='';
    return reply;
  }
  async function connect() {
    if(cookie)return;
    need(token,'Missing release credential');
    const response=await send('/session',{access_token:token});
    const session=response.headers.getSetCookie().map(v=>v.split(';')[0]).join('; ');
    need(response.ok && session,'Host authentication failed');
    await response.body?.cancel();
    cookie=session;
    if(!scoped)return;
    try {
      const audit=await send('/session/audit?self=1');
      need(audit.ok,'Cannot verify release identity');
      const info=await audit.json();
      const permitted=['query.workflow_improvement','workflow.improvement.release'];
      need(info.operator===false && info.grant?.role==='release_executor' &&
        info.grant.project_id===r.project_id && info.domain_epoch===r.domain_epoch &&
        Array.isArray(info.actions) && info.actions.length===2 &&
        permitted.every(a=>info.actions.includes(a)), 'A dedicated release executor for this project and domain epoch is required');
    }catch(error){cookie='';throw error;}
  }
  async function rpc(method,args,reconnect=true) {
    await connect();
    const id=randomUUID();
    const reply=await send('/rpc',{jsonrpc:'2.0',method,id,params:{...args,project_id:r.project_id,domain_epoch:r.domain_epoch}});
    if(reconnect && reply.status===401 && method==='query.workflow_improvement'){
      await reply.body?.cancel();
      return rpc(method,args,false);
    }
    need(reply.ok,'Host refused '+method);
    const body=await reply.json();
    need(body.id===id && !body.error,'Host refused '+method);
    return body.result;
  }
  return (_,request)=>({
    queue:after=>rpc('query.workflow_improvement',{view:'release_queue',after}),
    query:()=>rpc('query.workflow_improvement',scoped?{view:'release_work',id:request}:{id:request}),
    submit:params=>rpc('workflow.improvement.release',params),
    async capabilities(){
      await connect();
      const response=await send('/capabilities?detail=1');
      need(response.ok,'Cannot read capabilities');
      return response.json();
    },
  });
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

export function measure(r,data,dir,operation_id,signer,request) {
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
    if(r.source_host)input.request_id=request;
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
    const {route,reason}=driver('assess',r.source_host?{}:{origin:data.origin,capabilities,modules});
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
  if(action==='verify') return measure(r,data,dir,operation_id,key,row.id);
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
  api??=releaseClient(r,process.env.DEVDESK_ACCESS_TOKEN,false)(r,request);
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
export async function servicePass(raw,key,journal,after,connect){
  const r=JSON.parse(raw), recipe=hash(raw);
  connect??=releaseClient(r,process.env.DEVDESK_RELEASE_ACCESS_TOKEN);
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

// Installation is a separate operator action. No path, argument, secret or
// service name comes from a finding or a model. Never overwrite another unit.
export function serviceUnit(platform,identity,argv){
  need(/^[0-9a-f]{64}$/.test(identity) && argv.every(arg=>arg && !/[\x00-\x1f\x7f]/.test(arg)),'Invalid service arguments');
  const name='devdesk.release.'+identity;
  if(platform==='darwin'){
    const xml=value=>value.replaceAll('&','&amp;').replaceAll('<','&lt;').replaceAll('>','&gt;');
    return {folder:'Library/LaunchAgents',file:name+'.plist',body:
      '<?xml version="1.0" encoding="UTF-8"?>\n<plist version="1.0"><dict>'+
      '<key>Label</key><string>'+name+'</string><key>ProgramArguments</key><array>'+
      argv.map(v=>'<string>'+xml(v)+'</string>').join('')+
      '</array><key>RunAtLoad</key><true/><key>KeepAlive</key><true/>'+
      '<key>ThrottleInterval</key><integer>30</integer></dict></plist>\n'};
  }
  need(platform==='linux','Unsupported release service platform');
  const arg=v=>'"'+v.replaceAll('\\','\\\\').replaceAll('"','\\"').replaceAll('%','%%')+'"';
  // The colon prefix disables environment substitution in systemd ExecStart.
  return {folder:'.config/systemd/user',file:name+'.service',body:
    '[Unit]\nDescription=DevDesk project release worker\n[Service]\nType=simple\nUMask=0077\nExecStart=:'+
    argv.map(arg).join(' ')+'\nRestart=always\nRestartSec=30\n[Install]\nWantedBy=default.target\n'};
}

function checkJournal(journal){
  need(isAbsolute(journal) && realpathSync(journal)===journal && statSync(journal).isDirectory() &&
    !(statSync(journal).mode & 0o077),'Use a private service journal');
}
function readCredential(path){
  const info=statSync(path);
  need(realpathSync(path)===path && info.isFile() && info.uid===process.getuid() &&
    !(info.mode & 0o077) && info.size<=8192,'Use a private release credential');
  const value=readFileSync(path,'utf8').trim();
  need(value.length>0 && !/\s/.test(value),'Invalid release credential');
  return value;
}

async function install(file,keyFile,journal,credential){
  need(process.getuid?.()>0 && process.versions.node.split('.')[0]>=22,'Use a normal user and Node 22 or later');
  for(const path of [file,keyFile,journal,credential]){
    const info=statSync(path);
    need(realpathSync(path)===path && info.uid===process.getuid() && !(info.mode & 0o077),'Use canonical private paths owned by the worker account');
  }
  checkJournal(journal);
  const raw=readFileSync(file),r=JSON.parse(raw);
  const authorized=grant(raw,privateKey(keyFile));
  const connect=releaseClient(r,readCredential(credential));
  const page=await connect(r).queue();
  need(Array.isArray(page?.items),'Release queue is unavailable');
  const argv=[process.execPath,fileURLToPath(import.meta.url),'managed',file,keyFile,journal,credential,authorized.recipe_digest,authorized.executor_key];
  const unit=serviceUnit(process.platform,authorized.dataset_digest,argv);
  const dir=join(homedir(),unit.folder),path=join(dir,unit.file);
  mkdirSync(dir,{recursive:true,mode:0o700});
  const info=statSync(dir);
  need(realpathSync(dir)===dir && info.uid===process.getuid() && !(info.mode & 0o022),'Unsafe service directory');
  if(existsSync(path)){
    need(realpathSync(path)===path && readFileSync(path,'utf8')===unit.body,'Service already exists with different settings');
  }else{
    writeFileSync(path,unit.body,{flag:'wx',mode:0o600,flush:true});
  }
  const run=(cmd,args)=>execFileSync(cmd,args,{timeout:30000,stdio:'ignore'});
  if(process.platform==='darwin'){
    const domain='gui/'+process.getuid(),id=domain+'/'+unit.file.slice(0,-6);
    run('/usr/bin/plutil',['-lint',path]);
    try{run('/bin/launchctl',['print',id]);}
    catch{run('/bin/launchctl',['bootstrap',domain,path]);}
    run('/bin/launchctl',['print',id]);
  }else{
    run('/usr/bin/systemctl',['--user','daemon-reload']);
    run('/usr/bin/systemctl',['--user','enable','--now',unit.file]);
    run('/usr/bin/systemctl',['--user','is-active',unit.file]);
  }
  console.log('Registered release service',unit.file);
}

async function serve(raw,key,journal,token=process.env.DEVDESK_RELEASE_ACCESS_TOKEN){
  grant(raw,key);
  checkJournal(journal);
  need(token,'Missing release credential');
  const connect=releaseClient(JSON.parse(raw),token);
  let after,failures=0,stopping=false;
  const stop=()=>{ stopping=true; };
  process.once('SIGTERM',stop);
  process.once('SIGINT',stop);
  while(!stopping){
    let delay=5000;
    try{
      const pass=await servicePass(raw,key,journal,after,connect);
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
  const [mode,file,keyFile,ref,journal,recipe,executor]=process.argv.slice(2);
  try {
    const key=privateKey(keyFile);
    if(mode==='attest')console.log(JSON.stringify({publisher_key:publicKey(key),identity:proof(file,ref,key)}));
    else if(mode==='grant')console.log(JSON.stringify(grant(readFileSync(file),key)));
    else if(mode==='step')console.log(await step(readFileSync(file),key,ref,journal));
    else if(mode==='serve')await serve(readFileSync(file),key,ref);
    else if(mode==='install')await install(file,keyFile,ref,journal);
    else if(mode==='managed'){
      const raw=readFileSync(file);
      need(hash(raw)===recipe && publicKey(key)===executor,'Changed managed release grant');
      await serve(raw,key,ref,readCredential(journal));
    }else throw new Error('Select attest, grant, install, serve or step');
  } catch(error) {
    console.error('Release halted.',error.message.split('\n')[0].slice(0,180));
    process.exitCode=1;
  }
}
