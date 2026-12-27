// Runs in a worker before a node takes work, and reports the limits that really hold there.
import { readdirSync, readFileSync, writeFileSync } from "node:fs";

const read = (file) => {
  try {
    return readFileSync(file, "utf8").trim();
  } catch {
    return null;
  }
};
const writable = (directory) => {
  try {
    writeFileSync(`${directory}/node-check`, "");
    return true;
  } catch {
    return false;
  }
};
// Kernels with tunnel modules put devices like sit0 into every namespace. They are down, and
// nothing in here may bring them up, so only devices that are up count.
const up = () => {
  try {
    return readdirSync("/sys/class/net").filter(
      (name) => Number(read(`/sys/class/net/${name}/flags`)) & 1,
    );
  } catch {
    return null;
  }
};
const status = (name) =>
  read("/proc/self/status")
    ?.split("\n")
    .find((line) => line.startsWith(`${name}:`))
    ?.split(":")[1]
    .trim() ?? null;

export const handlers = {
  "node.check": () => ({
    memory: read("/sys/fs/cgroup/memory.max"),
    cpu: read("/sys/fs/cgroup/cpu.max"),
    pids: read("/sys/fs/cgroup/pids.max"),
    capabilities: status("CapBnd"),
    no_new_privileges: status("NoNewPrivs"),
    interfaces: up(),
    writable: ["/", "/tmp", "/run", "/var/tmp"].filter(writable),
  }),
};
