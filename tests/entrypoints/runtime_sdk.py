"""Exercise the published JS SDK against isolated Control processes, with no test RPCs."""

import json
import secrets
import subprocess

from domain_runtime import ROOT

SDK = r"""
import {createServiceClient, sha256Hex} from "./sdk/service-client/index.mjs";
import assert from "node:assert/strict";
import {readFileSync} from "node:fs";
const {baseUrl, token, scope, other, original, requestId}=JSON.parse(readFileSync(0,"utf8"));
const client=createServiceClient({baseUrl,token,scope});
const signal=AbortSignal.timeout(45000);
"""

UPLOAD = r"""
const outsider=createServiceClient({baseUrl,token:other,scope});
const bytes=new Uint8Array(1024*1024+413).fill(115);
const commandId=crypto.randomUUID();
const spec={name:"example.bin",bytes,commandId,signal};
let drops=0, uploadId, first;
const offsets=[];
const distributed=createServiceClient({baseUrl,token,scope,retry:{attempts:2,baseDelayMs:1},fetch:async(url,init)=>{
  const u=new URL(url);
  if(u.pathname!=="/service/chunk")return fetch(url,init);
  const offset=Number(u.searchParams.get("offset"));
  offsets.push(offset);
  uploadId=u.searchParams.get("upload_id");
  const response=await fetch(url.replace(baseUrl,drops===0?original:baseUrl),init);
  if(offset===0 && drops<2){
    first=url;
    assert.equal(response.status,200);
    assert.equal((await response.json()).offset,1024*1024);
    drops++;
    throw new TypeError("lost acknowledgement");
  }
  return response;
}});
const fileId=await distributed.upload(spec);
assert.deepEqual(offsets,[0,0,1024*1024]);
assert.equal(await client.upload(spec),fileId);
assert.equal((await client.call("upload.commit",{upload_id:uploadId})).file_id,fileId);
await assert.rejects(client.upload({...spec,name:"changed.bin"}),{code:"idempotency_conflict"});
await assert.rejects(outsider.call("upload.commit",{upload_id:uploadId}),{code:"denied"});
const changed=new Uint8Array(1024*1024).fill(1);
const replayUrl=new URL(first);
const headers={authorization:"Bearer "+token,"content-type":"application/octet-stream"};
async function reject(code){
  const response=await fetch(replayUrl,{method:"POST",headers,body:changed});
  assert.equal((await response.json()).error.data.code,code);
}
await reject("digest_mismatch");
replayUrl.searchParams.set("sha256",await sha256Hex(changed));
await reject("chunk_mismatch");
const receipt=await client.call("submit",{request_key:commandId,input:{title:"SDK"}});
const id=receipt.request_id;
assert.equal(new URL(receipt.events,baseUrl).searchParams.get("request_id"),id);
const seen=[];
for await(const event of client.events(id,{signal})){
  seen.push(event);
  break;
}
for await(const event of distributed.events(id,{cursor:seen.at(-1).seq,signal})){
  seen.push(event);
}
assert.deepEqual(seen.map(e=>e.seq),Array.from({length:seen.length},(_,i)=>i+1));
assert.equal(seen.at(-1).type,"request.completed");
assert.equal((await client.events(id,{cursor:seen.at(-1).seq,signal}).next()).done,true);
assert.equal(seen[0].type,"request.accepted");
assert.ok(seen.every(e=>!("node" in e)&&!("epoch" in e)&&!("cursor" in e)&&e.request_id===id));
await assert.rejects(client.download(id,{file_id:fileId,revision:1},{signal}),{code:"denied"});
await assert.rejects(outsider.events(id,{signal}).next(),{code:"denied"});
const collected=[];
let cursor=0;
while(collected.length<seen.length){
  const page=await client.feed({cursor,waitSeconds:1,signal}).next();
  assert.ok(page.value.cursor>cursor);
  cursor=page.value.cursor;
  if(page.value.event.request_id===id)collected.push(page.value.event);
}
assert.deepEqual(collected,seen);
const url=new URL("/service/feed",baseUrl);
url.search=new URLSearchParams({...scope,cursor:0,wait:0});
const hidden=await (await fetch(url,{headers:{authorization:"Bearer "+other}})).json();
assert.deepEqual(hidden.items,[]);
assert.ok(hidden.next_cursor>=cursor);
url.searchParams.set("service","other.service");
assert.equal((await fetch(url,{headers})).status,403);
console.log(JSON.stringify({offsets,fileId,cursor,events:seen.length,hidden:hidden.items.length}));
"""

DOWNLOAD = r"""
const item=await client.call("get",{request_id:requestId});
const file=item.files.find(f=>f.kind==="final");
assert.ok(file);
const bytes=await client.download(requestId,file,{signal});
assert.equal(bytes.length,file.size);
assert.equal(await sha256Hex(bytes),file.sha256);
await assert.rejects(client.download(requestId,{...file,revision:file.revision+1},{signal}),{code:"stale"});
console.log(JSON.stringify({file:file.file_id,size:bytes.length,sha256:file.sha256}));
"""


def run(pool, action, label, **kwargs):
    params = {
        "baseUrl": pool.url,
        "token": pool.tokens["requester"],
        "scope": pool.scope,
        **kwargs,
    }
    result = subprocess.run(
        ["node", "--input-type=module", "-e", SDK + action],
        input=json.dumps(params),
        stdout=subprocess.PIPE,
        cwd=ROOT,
        timeout=65,
        text=True,
        check=True,
    )
    summary = json.loads(result.stdout)
    (pool.out / f"sdk-{label}.json").write_text(json.dumps(summary, indent=2) + "\n")
    print("Control SDK", label, summary, flush=True)


def exercise(pool):
    original = pool.url
    other = secrets.token_hex(24)
    pool.cfg["tokens"][other] = {"principal": "independent", "role": "requester"}
    try:
        pool.start("control")
        run(pool, UPLOAD, "transport", other=other, original=original)
    finally:
        pool.cfg["tokens"].pop(other)
        pool.url = original


def download(pool, rid):
    run(pool, DOWNLOAD, "download", requestId=rid)
