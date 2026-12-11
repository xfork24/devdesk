"use strict";
const dns = require("node:dns").promises;
const fs = require("node:fs");
const http = require("node:http");
const net = require("node:net");

const forbidden = new net.BlockList();
for (const [address, prefix] of [
  ["0.0.0.0", 8],
  ["169.254.0.0", 16],
  ["192.0.0.0", 24],
  ["192.0.2.0", 24],
  ["198.18.0.0", 15],
  ["198.51.100.0", 24],
  ["203.0.113.0", 24],
  ["224.0.0.0", 3],
]) forbidden.addSubnet(address, prefix, "ipv4");

const privateSpace = new net.BlockList();
for (const [address, prefix] of [
  ["10.0.0.0", 8],
  ["100.64.0.0", 10],
  ["127.0.0.0", 8],
  ["172.16.0.0", 12],
  ["192.168.0.0", 16],
]) privateSpace.addSubnet(address, prefix, "ipv4");

async function checkedAddress(route) {
  const resolved = await dns.lookup(route.dial_host ?? route.upstream, { family: 4, all: true });
  if (!resolved.length || resolved.some(({ address }) => {
    const privateAddress = privateSpace.check(address, "ipv4");
    return forbidden.check(address, "ipv4") ||
      (privateAddress && !route.private) ||
      (!privateAddress && route.plaintext);
  })) throw new Error("Denied upstream address");
  return resolved[0].address;
}

function serverName(hello) {
  // ClientHello starts with protocol version, random and three length-prefixed lists.
  let offset = 4 + 2 + 32;
  offset += 1 + hello.readUInt8(offset);
  offset += 2 + hello.readUInt16BE(offset);
  offset += 1 + hello.readUInt8(offset);
  const end = offset + 2 + hello.readUInt16BE(offset);
  offset += 2;
  if (end !== hello.length) throw new Error("Invalid TLS extensions");
  let server;
  while (offset < end) {
    const type = hello.readUInt16BE(offset);
    const size = hello.readUInt16BE(offset + 2);
    offset += 4;
    if (offset + size > end) throw new Error("Invalid TLS extension");
    if (type === 0xfe0d) throw new Error("Encrypted server name is unavailable");
    if (type === 0) {
      if (server || size < 5 || hello.readUInt16BE(offset) + 2 !== size)
        throw new Error("Invalid TLS server name");
      const length = hello.readUInt16BE(offset + 3);
      if (hello[offset + 2] !== 0 || length + 5 !== size)
        throw new Error("Invalid TLS host name");
      server = hello.subarray(offset + 5, offset + size).toString("latin1");
    }
    offset += size;
  }
  return server;
}

function validatedTlsPrefix(socket, upstream) {
  return new Promise((resolve, reject) => {
    const chunks = [];
    let size = 0;
    let record = 0;
    let handshake = Buffer.alloc(0);
    const timer = setTimeout(() => finish(new Error("TLS handshake timed out")), 5000);
    const closed = () => finish(new Error("Connection closed before TLS identity"));
    function finish(error, prefix) {
      clearTimeout(timer);
      socket.pause();
      socket.off("data", receive);
      socket.off("close", closed);
      if (error) reject(error);
      else resolve(prefix);
    }
    function receive(chunk) {
      try {
        size += chunk.length;
        if (size > 96 * 1024) throw new Error("TLS handshake too large");
        chunks.push(chunk);
        const prefix = Buffer.concat(chunks, size);
        while (record + 5 <= size) {
          const length = prefix.readUInt16BE(record + 3);
          if (prefix[record] !== 22 || prefix[record + 1] !== 3 || length > 16384)
            throw new Error("Invalid TLS record");
          if (record + 5 + length > size) return;
          handshake = Buffer.concat([handshake, prefix.subarray(record + 5, record + 5 + length)]);
          record += 5 + length;
          if (handshake.length < 4) continue;
          const end = 4 + handshake.readUIntBE(1, 3);
          if (handshake[0] !== 1 || end > 65536) throw new Error("Invalid ClientHello");
          if (handshake.length < end) continue;
          if (serverName(handshake.subarray(0, end))?.toLowerCase() !== upstream)
            throw new Error("TLS host name is outside the route");
          return finish(null, prefix);
        }
      } catch (error) {
        finish(error);
      }
    }
    socket.once("close", closed);
    socket.on("data", receive);
  });
}

async function connectTls(socket, route) {
  socket.on("error", () => socket.destroy());
  const prefix = await validatedTlsPrefix(socket, route.upstream);
  const host = await checkedAddress(route);
  if (socket.destroyed) return;
  // Pin the checked IP. The TLS client still verifies the original server identity.
  const remote = net.connect({ host, port: route.port });
  const close = () => {
    socket.destroy();
    remote.destroy();
  };
  socket.once("close", close);
  remote.on("error", close);
  remote.once("close", close);
  socket.setTimeout(180000, close);
  remote.setTimeout(180000, close);
  remote.write(prefix);
  socket.pipe(remote);
  remote.pipe(socket);
  socket.resume();
}

async function handlePrivateHttp(request, response, route) {
  const path = request.url;
  if (!path.startsWith("/") || path.startsWith("//"))
    throw new Error("Denied request target");
  const hostname = await checkedAddress(route);
  if (response.destroyed) return;
  const original = new URL(`http://${route.upstream}:${route.port}`);
  const worker = new URL(`http://${route.host}:${route.port}`);
  const upstream = http.request({
    hostname, port: route.port, method: request.method, path,
    headers: { ...request.headers, host: original.host, connection: "close" },
    timeout: 180000,
  }, (result) => {
    try {
      let location = result.headers.location;
      if (location && result.statusCode >= 300 && result.statusCode < 400) {
        const target = new URL(location, new URL(path, original));
        if (target.origin !== original.origin || target.username || target.password)
          throw new Error("Denied upstream redirect");
        target.host = worker.host;
        location = target.href;
      }
      const headers = { ...result.headers };
      if (location) headers.location = location;
      response.writeHead(result.statusCode, headers);
      result.on("error", () => response.destroy());
      result.pipe(response);
    } catch {
      result.destroy();
      response.writeHead(502).end();
    }
  });
  upstream.on("error", () => {
    if (response.headersSent) response.destroy();
    else response.writeHead(502).end();
  });
  upstream.on("timeout", () => upstream.destroy(new Error("Upstream timeout")));
  response.on("close", () => upstream.destroy());
  request.on("error", () => upstream.destroy());
  request.pipe(upstream);
}

async function main() {
  for (let remaining = 1500; !fs.existsSync("/tmp/routes"); remaining--) {
    if (remaining <= 0) process.exit(1);
    await new Promise(resolve => setTimeout(resolve, 20));
  }
  const [address, routes] = JSON.parse(fs.readFileSync("/tmp/routes", "utf8"));
  await Promise.all(routes.map(route => new Promise((resolve, reject) => {
    const server = route.plaintext
      ? http.createServer((request, response) => {
          handlePrivateHttp(request, response, route).catch(() => response.writeHead(502).end());
        })
      : net.createServer(socket => {
          connectTls(socket, route).catch(() => socket.destroy());
        });
    server.maxConnections = 32;
    server.once("error", reject);
    server.listen(route.port, address, resolve);
  })));
  fs.writeFileSync("/tmp/ready", "");
}
main().catch(() => process.exit(1));
