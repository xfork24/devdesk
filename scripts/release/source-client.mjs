// Only the operator's supervisor can build or switch its own child.
import { connect } from "node:net";
import { readFileSync } from "node:fs";
import { join } from "node:path";
const { config, input } = JSON.parse(readFileSync(0, "utf8"));
const socket = connect(join(config.directory, "host.sock"));
socket.setTimeout(840000, () =>
  socket.destroy(new Error("No supervisor response")),
);
socket.once("connect", () =>
  socket.write(JSON.stringify({ action: process.argv[2], input }) + "\n"),
);
let result = "";
socket.setEncoding("utf8");
for await (const chunk of socket) {
  result += chunk;
  if (result.length > 65536) throw new Error("Invalid response");
}
const reply = JSON.parse(result);
if (!reply.ok) throw new Error("Service refused operation");
console.log(JSON.stringify(reply.value));
