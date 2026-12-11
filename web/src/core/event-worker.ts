import { EventTransport, type EventFrame } from "./event-transport";

let transport: EventTransport;
type Sync = { paths: string[]; pool: string };
type Client = {
  touched: number;
  subscriptions: Map<string, () => void>;
};
const clients = new Map<MessagePort, Client>();

function sync(port: MessagePort, client: Client, paths: string[]) {
  client.touched = Date.now();
  const desired = new Set(paths);
  for (const [path, close] of client.subscriptions) {
    if (desired.has(path)) continue;
    close();
    client.subscriptions.delete(path);
  }
  for (const path of desired) {
    if (client.subscriptions.has(path)) continue;
    const deliver = (frame: EventFrame) => port.postMessage({ path, frame });
    client.subscriptions.set(path, transport.subscribe(path, deliver));
  }
}

const worker = globalThis as unknown as {
  onconnect: (event: MessageEvent) => void;
};
worker.onconnect = ({ ports: [port] }) => {
  const client: Client = { touched: Date.now(), subscriptions: new Map() };
  clients.set(port, client);
  port.onmessage = ({ data }: MessageEvent<Sync | null>) => {
    if (!data) {
      sync(port, client, []);
      clients.delete(port);
      port.close();
      return;
    }
    clients.set(port, client);
    transport ??= new EventTransport(data.pool);
    sync(port, client, data.paths);
    port.postMessage({ synced: true });
  };
  port.postMessage({ ready: true });
};

// Page teardown normally unsubscribes explicitly. Reap ports whose renderer
// vanished without delivering pagehide. A restored renderer resends its scopes.
setInterval(() => {
  const deadline = Date.now() - 120_000;
  for (const [port, client] of clients) {
    if (client.touched >= deadline) continue;
    sync(port, client, []);
    clients.delete(port);
  }
}, 30_000);
