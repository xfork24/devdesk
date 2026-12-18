// The subscription readers run outside the Python request generator so a burst
// of event decoding cannot stall its clock. Each reader checks its own scope.
import { get } from "node:http";
import { createInterface } from "node:readline";

const lines = createInterface({ input: process.stdin, crlfDelay: Infinity });
const streams = [];
const errors = [];
let stopping = false;
let ready = 0;
let eventCount = 0;

lines.once("line", (configuration) => {
  const { origin, cookie, projects, epoch } = JSON.parse(configuration);
  for (const [client, project] of projects.entries()) {
    const url = new URL("/events", origin);
    url.search = new URLSearchParams({ project_id: project, domain_epoch: epoch, tail: "true" });
    const request = get(url, { headers: { Cookie: cookie }, agent: false }, (response) => {
      if (response.statusCode !== 200) {
        errors.push({ client, status: response.statusCode });
        response.resume();
        return;
      }
      const events = createInterface({ input: response, crlfDelay: Infinity });
      events.on("line", (line) => {
        if (!line.startsWith("id:")) return;
        if (line.slice(3).trim().startsWith(`${project}:`)) eventCount++;
        else errors.push({ client, foreign_event: line.slice(3).trim() });
      });
      events.on("error", (error) => {
        if (!stopping) errors.push({ client, error: error.message });
      });
      response.on("close", () => {
        if (!stopping) errors.push({ client, closed: true });
      });
      if (++ready === projects.length) console.log(JSON.stringify({ ready }));
    });
    request.on("error", (error) => {
      if (!stopping) errors.push({ client, error: error.message });
    });
    streams.push(request);
  }
});

lines.on("close", () => {
  stopping = true;
  for (const request of streams) request.destroy();
  console.log(JSON.stringify({ ready, events: eventCount, errors }));
});
