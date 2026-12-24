import type { Request, Row } from "../../sdk/rpc-types";

export type ChosenFile = {
  id: string;
  file: File;
  state?: "uploading" | "uploaded" | "failed";
};

/** Whether `accept` (extensions, media types, `image/*`) allows a file. */
export function accepted(file: File, accept: string[] | undefined): boolean {
  if (!accept?.length) return true;
  const name = file.name.toLowerCase();
  return accept.some((rule) => {
    const wanted = rule.trim().toLowerCase();
    if (wanted.startsWith(".")) return name.endsWith(wanted);
    if (wanted.endsWith("/*")) return file.type.startsWith(wanted.slice(0, -1));
    // A browser that cannot name the type leaves it to the service.
    return !file.type || file.type === wanted;
  });
}

/** Uploads each file once. A retried submission reuses what already arrived, so
 * it is the same submission and not a second one. */
export async function uploadAll(
  request: Request,
  scope: Row,
  files: ChosenFile[],
  uploaded: WeakMap<File, string>,
  onState: (id: string, state: ChosenFile["state"]) => void,
): Promise<string[]> {
  const ids: string[] = [];
  for (const { id, file } of files) {
    let receipt = uploaded.get(file);
    if (!receipt) {
      onState(id, "uploading");
      try {
        const result = await request("bridge.service.upload", {
          ...scope,
          purpose: "input",
          file,
          command_id: crypto.randomUUID(),
        });
        receipt = String(result.file_id);
        uploaded.set(file, receipt);
      } catch (error) {
        onState(id, "failed");
        throw error;
      }
    }
    onState(id, "uploaded");
    ids.push(receipt);
  }
  return ids;
}
