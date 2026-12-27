// Offline Linux policy probe. No paid model call.
import fs from "node:fs";
import assert from "node:assert/strict";
import os from "node:os";
assert.equal(process.platform, "linux");
assert.equal(process.getuid(), 65534);
assert.equal(process.env.DEVDESK_CLUSTER_CONFIG, undefined);
assert.deepEqual(Object.keys(os.networkInterfaces()), ["lo"]);
assert.match(fs.readFileSync("/proc/self/status","utf8"), /CapEff:\s+0+\n/);
assert.throws(() => fs.writeFileSync("/usr/forbidden","write"));
assert.equal(fs.existsSync("/var/run/docker.sock"),false);
const packet=JSON.parse(fs.readFileSync(0,"utf8"));
assert.deepEqual(Object.keys(packet).sort(),["input","model","prompt"]);
assert.equal(packet.input.grant,undefined);
console.log(JSON.stringify({decision:/registration/i.test(packet.input.title)?"register":"reject"}));
