import {
  createElement as h,
  useEffect,
  useState,
  readMaterial,
  uploadMaterial,
} from "/assets/devdesk-ui.mjs";
import { MaterialDownload } from "/assets/devdesk-kit.mjs";

const indexPurpose = "attachment-index";
const encoder = new TextEncoder();
const size = (value) => encoder.encode(JSON.stringify(value)).length;

// A domain entity is limited to 16 KiB. Keep small lists inline. Large lists
// use project-pinned JSON pages that fit a single inspect text preview, even
// when the filenames contain multibyte characters.
export async function sealAttachments(project, files, command) {
  let level = files;
  let depth = 0;
  while (
    size(level) > 6144 ||
    level.length > 32 ||
    level.reduce((total, item) => total + item.size, 0) > 64 * 1024 * 1024
  ) {
    const next = [];
    let page = [];
    const flush = async () => {
      const body = JSON.stringify({ version: 1, files: page });
      const file = new File(
        [body],
        "材料清单-" + depth + "-" + (next.length + 1) + ".json",
        { type: "application/json" },
      );
      next.push(
        await uploadMaterial(project, file, indexPurpose, {
          commandId: [command, "index", depth, next.length].join("-"),
        }),
      );
      page = [];
    };
    for (const item of level) {
      if (page.length && size([...page, item]) > 6000) await flush();
      page.push(item);
    }
    if (page.length) await flush();
    level = next;
    depth++;
  }
  return level;
}

async function expand(files, project, signal, seen = new Set()) {
  const list = [];
  for (const file of files) {
    if (
      file.project_id !== project ||
      file.purpose.startsWith("holdout:") ||
      seen.has(file.material_id)
    )
      throw Error("材料归属错误或清单中有重复引用");
    seen.add(file.material_id);
    if (file.purpose !== indexPurpose) {
      list.push(file);
      continue;
    }
    if (file.size > 8192) throw Error("材料清单页过大");
    const page = JSON.parse(
      new TextDecoder().decode(await readMaterial(file, signal)),
    );
    if (page.version !== 1 || !Array.isArray(page.files))
      throw Error("材料清单无法读取");
    list.push(...(await expand(page.files, project, signal, seen)));
  }
  return list;
}

export function Attachments({ files, project }) {
  const [items, setItems] = useState();
  const [error, fail] = useState("");
  useEffect(() => {
    const task = new AbortController();
    expand(files, project, task.signal)
      .then((list) => {
        if (!task.signal.aborted) setItems(list);
      })
      .catch((e) => {
        if (!task.signal.aborted) fail(e.message);
      });
    return () => task.abort();
  }, [files, project]);
  if (error) return h("p", { role: "alert" }, error);
  if (!items) return h("p", { role: "status" }, "正在核对材料清单…");
  return (
    items.length > 0 &&
    h(
      "section",
      null,
      h("h4", null, "原始材料 · " + items.length + " 份"),
      h(
        "div",
        { className: "intake-files" },
        ...items.map((material) =>
          h(MaterialDownload, { key: material.material_id, material }),
        ),
      ),
    )
  );
}

// Inspect in bounded batches. If a document decoder fails, isolate it so
// the other attachments remain readable and the failed file stays visible.
export async function inspectAttachments(request, scope, files) {
  const results = [];
  async function inspect(batch) {
    try {
      const reply = await request("material.process", {
        project_id: scope.project_id,
        domain_epoch: scope.epoch,
        command_id: crypto.randomUUID(),
        operation: "inspect",
        materials: batch,
      });
      results.push(...reply.materials);
    } catch (e) {
      if (e.code !== "invalid_params") throw e;
      if (batch.length === 1) {
        results.push({ name: batch[0].name, partial: true, error: e.message });
      } else {
        const mid = Math.floor(batch.length / 2);
        await inspect(batch.slice(0, mid));
        await inspect(batch.slice(mid));
      }
    }
  }
  let batch = [],
    bytes = 0;
  for (const file of files) {
    if (batch.length === 8 || bytes + file.size > 64 * 1024 * 1024) {
      await inspect(batch);
      batch = [];
      bytes = 0;
    }
    batch.push(file);
    bytes += file.size;
  }
  if (batch.length) await inspect(batch);
  return { materials: results };
}
