import { useEffect, useState, type ReactNode } from "react";
import { ServiceRequests } from "./ServiceRequests";
import type { ServiceUi } from "./service-view-data";
import type { Request, Row } from "../sdk/rpc-types";

type Props = {
  request: Request;
  projectId: string;
  service: string;
  version: number;
  title?: string;
  /** Renders a section the contract hands to the package (`ui.slots`). */
  renderSlot?: (slot: string, contribution: string, item: Row) => ReactNode;
};

const modeLabels: Record<string, string> = {
  none: "直接交付",
  interactive: "交互确认后交付",
};

/** The platform's standard page for one domain service, driven only by its
 * public contract (`service.describe`): an input form from `input_schema`,
 * file upload within `min_files`..`max_files`, the offered delivery modes,
 * then the requests with progress, interactions, downloads and cancel. */
export function ServiceWorkbench({
  request,
  projectId,
  service,
  version,
  title,
  renderSlot,
}: Props) {
  const [contract, setContract] = useState<Row>();
  const [failure, setFailure] = useState("");
  const [busy, setBusy] = useState(false);
  const [submitted, setSubmitted] = useState("");
  const [generation, setGeneration] = useState(0);
  useEffect(() => {
    const controller = new AbortController();
    request(
      "service.describe",
      { project_id: projectId, service, version },
      { signal: controller.signal },
    ).then(
      setContract,
      (error) => !controller.signal.aborted && setFailure(String(error)),
    );
    return () => controller.abort();
  }, [request, projectId, service, version]);
  if (failure && !contract) return <p role="alert">{failure}</p>;
  if (!contract) return <p>正在读取服务说明…</p>;
  const scope = { project_id: projectId, service, version };
  const ui: ServiceUi = contract.ui ?? {};
  const hint = (key: string) => ui.fields?.[key] ?? {};
  const properties: Row = Object.fromEntries(
    Object.entries(contract.input_schema?.properties ?? {})
      .filter(([key]) => !hint(key).hidden)
      .sort(
        ([a], [b]) =>
          (hint(a).order ?? Number.MAX_SAFE_INTEGER) -
          (hint(b).order ?? Number.MAX_SAFE_INTEGER),
      ),
  );
  const required: string[] = contract.input_schema?.required ?? [];
  const modes: string[] = contract.modes?.length ? contract.modes : ["none"];
  const minFiles = Number(contract.min_files ?? 0);
  const maxFiles = Number(contract.max_files ?? 0);

  async function submit(form: HTMLFormElement) {
    setFailure("");
    setSubmitted("");
    const data = new FormData(form);
    const input: Row = {};
    for (const [key, schema] of Object.entries(properties)) {
      const raw = data.get("input:" + key);
      if (schema.type === "boolean") {
        input[key] = raw === "on";
        continue;
      }
      const text = String(raw ?? "").trim();
      if (!text) continue;
      if (schema.type === "integer" || schema.type === "number")
        input[key] = Number(text);
      else if (schema.type === "string" || schema.enum) input[key] = text;
      else input[key] = JSON.parse(text);
    }
    const files = data
      .getAll("files")
      .filter((file): file is File => file instanceof File && file.size > 0);
    if (files.length < minFiles || files.length > maxFiles)
      throw new Error(
        maxFiles
          ? `请选择 ${minFiles}..${maxFiles} 个文件（当前 ${files.length} 个）`
          : "此服务不接收文件",
      );
    const ids: string[] = [];
    for (const file of files) {
      const receipt = await request("bridge.service.upload", {
        ...scope,
        purpose: "input",
        file,
        command_id: crypto.randomUUID(),
      });
      ids.push(receipt.file_id);
    }
    const receipt = await request("service.submit", {
      ...scope,
      request_key: crypto.randomUUID(),
      input,
      files: ids,
      interaction_mode: String(data.get("mode") ?? modes[0]),
    });
    setSubmitted(receipt.request_id);
    setGeneration((n) => n + 1);
    form.reset();
  }

  return (
    <section>
      <h2>{title ?? contract.title ?? service}</h2>
      <form
        onSubmit={async (event) => {
          event.preventDefault();
          if (busy) return;
          setBusy(true);
          try {
            await submit(event.currentTarget);
          } catch (error) {
            setFailure(error instanceof Error ? error.message : String(error));
          } finally {
            setBusy(false);
          }
        }}
      >
        {Object.entries(properties).map(([key, schema]) => (
          <label key={key}>
            {hint(key).label ?? schema.description ?? key}
            {hint(key).widget === "textarea" ? (
              <textarea
                name={"input:" + key}
                rows={4}
                required={required.includes(key)}
                defaultValue={schema.default}
              />
            ) : hint(key).widget === "date" ? (
              <input
                type="date"
                name={"input:" + key}
                required={required.includes(key)}
                defaultValue={schema.default}
              />
            ) : schema.enum ? (
              <select
                name={"input:" + key}
                required={required.includes(key)}
                defaultValue={required.includes(key) ? schema.default : ""}
              >
                {!required.includes(key) && (
                  <option value="">
                    {schema.default == null
                      ? "未指定"
                      : "默认（" + schema.default + "）"}
                  </option>
                )}
                {(schema.enum as string[]).map((value) => (
                  <option key={value} value={value}>
                    {value}
                  </option>
                ))}
              </select>
            ) : schema.type === "boolean" ? (
              <input
                type="checkbox"
                name={"input:" + key}
                defaultChecked={schema.default === true}
              />
            ) : schema.type === "string" ||
              schema.type === "integer" ||
              schema.type === "number" ? (
              <input
                name={"input:" + key}
                type={schema.type === "string" ? "text" : "number"}
                required={required.includes(key)}
                defaultValue={schema.default}
              />
            ) : (
              <textarea
                name={"input:" + key}
                rows={4}
                required={required.includes(key)}
                placeholder="JSON"
              />
            )}
          </label>
        ))}
        {maxFiles > 0 && (
          <label>
            {ui.files?.label ?? "选择文件"}（{minFiles}..{maxFiles} 个）
            <input
              type="file"
              name="files"
              multiple={maxFiles > 1}
              required={minFiles > 0}
              accept={ui.files?.accept?.join(",")}
            />
          </label>
        )}
        {modes.length > 1 ? (
          <label>
            交付方式
            <select name="mode" defaultValue={modes[0]}>
              {modes.map((mode) => (
                <option key={mode} value={mode}>
                  {modeLabels[mode] ?? mode}
                </option>
              ))}
            </select>
          </label>
        ) : (
          <input type="hidden" name="mode" value={modes[0]} />
        )}
        <button type="submit" disabled={busy}>
          {busy ? "正在提交…" : "提交"}
        </button>
      </form>
      {failure && <p role="alert">{failure}</p>}
      {submitted && <p role="status">已提交 {submitted}</p>}
      <ServiceRequests
        key={generation}
        request={request}
        projectId={projectId}
        service={service}
        version={version}
        initiallyOpen
        onHistoryDeleted={(id) =>
          setSubmitted((current) => (current === id ? "" : current))
        }
        contract={contract}
        renderSlot={renderSlot}
      />
    </section>
  );
}
