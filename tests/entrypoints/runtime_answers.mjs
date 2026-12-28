// One submission through the published client; prints its result or its error.
import { text } from "node:stream/consumers";
import { createServiceClient } from "../../sdk/service-client/index.mjs";

const { settings, params } = JSON.parse(await text(process.stdin));
const client = createServiceClient(settings);
try {
  console.log(JSON.stringify({ result: await client.call("submit", params) }));
} catch ({ code, status, message, data }) {
  console.log(JSON.stringify({ code, status, message, data }));
}
