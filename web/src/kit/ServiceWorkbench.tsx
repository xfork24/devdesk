import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { ServiceRequests } from "./ServiceRequests";
import type { ServiceUi } from "./service-view-data";
import type { DelegationReadiness, DelegationRequest } from "../sdk/context";
import type { Request, Row } from "../sdk/rpc-types";
import { CallExamples } from "./service-call/CallExamples";
import {
  compile,
  initial,
  problems as findProblems,
  type Problem,
} from "./service-call/draft";
import { FileInput } from "./service-call/file-input";
import { uploadAll, type ChosenFile } from "./service-call/files";
import { FormProvider } from "./service-call/form-context";
import { SchemaField, SchemaFields } from "./service-call/input-kinds";
import { effective } from "./service-call/schema-shape";

type Props = {
  request: Request;
  projectId: string;
  service: string;
  version: number;
  title?: string;
  /** Renders a section the contract hands to the package (`ui.slots`). */
  renderSlot?: (slot: string, contribution: string, item: Row) => ReactNode;
  /** The public contract, when the page around this one has read it. */
  contract?: Row;
  /** The active domain's epoch: fields that choose an installed package need it. */
  epoch?: number;
  /** Asks for the authorizations a silent request needs, for a service that
   * checks its requests before it accepts them. */
  authorizeDelegation?: (
    request: DelegationRequest,
  ) => Promise<DelegationReadiness>;
  /** Shows the same call as code, addressed to this Host. */
  exampleOrigin?: string;
  /** Leave the heading and the list of requests to the page around this one. */
  hideRequests?: boolean;
  onSubmitted?: (requestId: string) => void;
};

const modeLabels: Record<string, string> = {
  none: "直接交付",
  interactive: "交互确认后交付",
};

/** The platform's own input: who decides the approvals of this request. It is a
 * way of calling, so it stands with the other call options. */
const APPROVAL = "approval_mode";

/** The platform's standard page for one domain service, driven only by its
 * public contract (`service.describe`): an input form from `input_schema`,
 * file upload within `min_files`..`max_files`, the offered delivery modes,
 * then the requests with progress, interactions, downloads and cancel. */
export function ServiceWorkbench(props: Props) {
  const { request, projectId, service, version, title } = props;
  const [described, setDescribed] = useState<Row>();
  const [failure, setFailure] = useState("");
  const [submitted, setSubmitted] = useState("");
  const [generation, setGeneration] = useState(0);
  const contract = props.contract ?? described;
  const given = !!props.contract;
  useEffect(() => {
    if (given) return;
    const controller = new AbortController();
    request(
      "service.describe",
      { project_id: projectId, service, version },
      { signal: controller.signal },
    ).then(
      setDescribed,
      (error) => !controller.signal.aborted && setFailure(String(error)),
    );
    return () => controller.abort();
  }, [request, projectId, service, version, given]);
  if (failure && !contract) return <p role="alert">{failure}</p>;
  if (!contract) return <p>正在读取服务说明…</p>;
  return (
    <section>
      {!props.hideRequests && <h2>{title ?? contract.title ?? service}</h2>}
      <CallForm
        {...props}
        contract={contract}
        // The last receipt must not pass for the one being waited for.
        submitting={() => setSubmitted("")}
        submitted={(id) => {
          setSubmitted(id);
          setGeneration((n) => n + 1);
          props.onSubmitted?.(id);
        }}
      >
        {submitted && <p role="status">已提交 {submitted}</p>}
        {!props.hideRequests && (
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
            renderSlot={props.renderSlot}
          />
        )}
      </CallForm>
    </section>
  );
}

function CallForm({
  request,
  projectId,
  service,
  version,
  contract,
  epoch,
  authorizeDelegation,
  exampleOrigin,
  submitting,
  submitted,
  children,
}: Props & {
  contract: Row;
  /** What the person does next. It comes before the examples, which are for programs. */
  children?: ReactNode;
  submitting: () => void;
  submitted: (requestId: string) => void;
}) {
  const ui: ServiceUi = contract.ui ?? {};
  const schema: Row = useMemo(
    () => contract.input_schema ?? { type: "object" },
    [contract],
  );
  const modes: string[] = contract.modes?.length ? contract.modes : ["none"];
  const minFiles = Number(contract.min_files ?? 0);
  const maxFiles = Number(contract.max_files ?? 0);
  const scope = useMemo(
    () => ({ project_id: projectId, service, version }),
    [projectId, service, version],
  );

  const [draft, setDraft] = useState<unknown>(() => initial(schema));
  const [files, setFiles] = useState<ChosenFile[]>([]);
  const [mode, setMode] = useState(modes[0]);
  const [key, setKey] = useState("");
  // Replacing the draft as a whole starts every control again.
  const [filled, setFilled] = useState(0);
  const [found, setFound] = useState<Problem[]>([]);
  const [failure, setFailure] = useState("");
  const [authorization, setAuthorization] = useState("");
  const [busy, setBusy] = useState(false);
  const uploaded = useRef(new WeakMap<File, string>());
  const attempt = useRef({ content: "", key: "" });

  const input = useMemo(() => compile(schema, draft) ?? {}, [schema, draft]);
  const fields: Row = effective(schema, draft ?? {}, schema).properties ?? {};
  const approval = fields[APPROVAL];
  const fill = (next: unknown) => {
    setDraft(next);
    setFilled((n) => n + 1);
    setFound([]);
    setFailure("");
  };

  /** Lets the submitter authorize the project behind this request beforehand. */
  async function authorize() {
    if (!authorizeDelegation) return;
    setBusy(true);
    setFailure("");
    try {
      const { authorized } = await authorizeDelegation({
        service,
        version,
        input: input as Row,
      });
      setAuthorization(
        authorized
          ? "所需授权已办好。"
          : (input as Row)[APPROVAL] === "silent"
            ? "授权还没有办好，静默申请要办好才能提交。"
            : "授权还没有办好，也可以先提交，以后再授权。",
      );
    } catch (error) {
      setFailure(error instanceof Error ? error.message : String(error));
    } finally {
      setBusy(false);
    }
  }

  async function submit() {
    const wrong = findProblems(schema, input);
    setFound(wrong);
    if (wrong.length) {
      const general = wrong.find(({ path }) => !path)?.message;
      const named = wrong
        .filter(({ path }) => path)
        .map(({ path, message }) => `${path} ${message}`);
      throw new Error(
        ["请先修正输入", general, ...named].filter(Boolean).join("；"),
      );
    }
    if (files.length < minFiles || files.length > maxFiles)
      throw new Error(
        maxFiles
          ? `请选择 ${minFiles}..${maxFiles} 个文件（当前 ${files.length} 个）`
          : "此服务不接收文件",
      );
    if ((input as Row)[APPROVAL] === "silent" && authorizeDelegation) {
      // Nobody attends a silent request, so what it needs is settled first.
      const { ready } = await authorizeDelegation({
        service,
        version,
        input: input as Row,
      });
      if (!ready)
        throw new Error("受理前检查还有缺项，补齐后才能提交静默申请。");
    }
    const ids = await uploadAll(
      request,
      scope,
      files,
      uploaded.current,
      (id, state) =>
        setFiles((current) =>
          current.map((entry) =>
            entry.id === id ? { ...entry, state } : entry,
          ),
        ),
    );
    // The same content after a lost answer is the same submission.
    const content = JSON.stringify([input, ids, mode, key]);
    if (attempt.current.content !== content)
      attempt.current = { content, key: key.trim() || crypto.randomUUID() };
    const receipt = await request("service.submit", {
      ...scope,
      request_key: attempt.current.key,
      input,
      files: ids,
      interaction_mode: mode,
    });
    attempt.current = { content: "", key: "" };
    setFiles([]);
    setKey("");
    fill(initial(schema));
    submitted(receipt.request_id);
  }

  return (
    <>
      <FormProvider.Provider
        value={{
          root: schema,
          request,
          scope,
          epoch,
          hints: ui.fields ?? {},
          problems: found,
          disabled: busy,
        }}
      >
        {contract.examples?.length > 0 && (
          <div className="actions" role="group" aria-label="填入示例">
            <span className="muted">示例</span>
            {contract.examples.map((example: Row) => (
              <button
                type="button"
                key={example.title}
                disabled={busy}
                onClick={() => {
                  fill(example.input);
                  if (example.interaction_mode)
                    setMode(example.interaction_mode);
                }}
              >
                填入“{example.title}”
              </button>
            ))}
          </div>
        )}
        <form
          className="service-form"
          // The contract is checked as a whole, with the reason next to the field.
          noValidate
          onSubmit={async (event) => {
            event.preventDefault();
            if (busy) return;
            setBusy(true);
            setFailure("");
            submitting();
            try {
              await submit();
            } catch (error) {
              setFailure(
                error instanceof Error ? error.message : String(error),
              );
            } finally {
              setBusy(false);
            }
          }}
        >
          <div key={filled} className="service-fields">
            <SchemaFields
              schema={schema}
              value={draft}
              onChange={setDraft}
              skip={[APPROVAL]}
            />
          </div>
          {maxFiles > 0 && (
            <FileInput
              label={ui.files?.label ?? "选择文件"}
              accept={ui.files?.accept}
              min={minFiles}
              max={maxFiles}
              files={files}
              disabled={busy}
              onChange={setFiles}
            />
          )}
          {modes.length > 1 && (
            <label>
              交付方式
              <select
                name="mode"
                value={mode}
                disabled={busy}
                onChange={(event) => setMode(event.target.value)}
              >
                {modes.map((item) => (
                  <option key={item} value={item}>
                    {modeLabels[item] ?? item}
                  </option>
                ))}
              </select>
            </label>
          )}
          {approval && !ui.fields?.[APPROVAL]?.hidden && (
            <SchemaField
              key={`${APPROVAL}:${filled}`}
              path={APPROVAL}
              hintPath={APPROVAL}
              schema={approval}
              value={(draft as Row | undefined)?.[APPROVAL]}
              required={false}
              label={ui.fields?.[APPROVAL]?.label ?? "审批方式"}
              onChange={(value) => {
                setAuthorization("");
                setDraft({ ...(draft as Row), [APPROVAL]: value });
              }}
            />
          )}
          {approval && authorizeDelegation && (
            <div className="actions">
              <button type="button" disabled={busy} onClick={authorize}>
                核对并授权
              </button>
              {authorization && <span role="status">{authorization}</span>}
            </div>
          )}
          <details>
            <summary>高级选项</summary>
            <label>
              幂等键
              <input
                name="request_key"
                value={key}
                disabled={busy}
                placeholder="自动生成"
                onChange={(event) => setKey(event.target.value)}
              />
            </label>
            <small className="muted">
              同一个键和同样的内容只办理一次。提交后没有收到回执时，直接再点提交即可。
            </small>
          </details>
          <button type="submit" disabled={busy}>
            {busy ? "正在提交…" : "提交"}
          </button>
        </form>
        {failure && <p role="alert">{failure}</p>}
      </FormProvider.Provider>
      {children}
      {exampleOrigin && (
        <CallExamples
          call={{
            origin: exampleOrigin,
            projectId,
            service,
            version,
            input: withoutSilent(input),
            mode,
            modes,
            minFiles,
            maxFiles,
          }}
        />
      )}
    </>
  );
}

/** Only a person at this Host can let the manager decide; a token cannot. */
function withoutSilent(input: unknown): unknown {
  const { [APPROVAL]: approval, ...rest } = input as Row;
  return approval === undefined || approval === "silent" ? rest : input;
}
