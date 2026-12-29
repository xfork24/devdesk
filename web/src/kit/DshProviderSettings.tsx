import { displayText } from "../sdk/display-text";
import { ActionButton, ActionForm, ActionSelect } from "../sdk/ActionFeedback";
import { useActionFeedback } from "../sdk/action-feedback";
import { DomainProvider } from "../sdk/context";
import {
  useContext,
  useEffect,
  useState,
  useRef,
  useSyncExternalStore,
  type FormEvent,
  type ReactNode,
} from "react";
import {
  getModelEpoch,
  subscribeModels,
  readModelCatalog,
} from "../sdk/configuration-client";
import { type Request, type Row, type ResourceVersion } from "../sdk/rpc-types";
import {
  MODEL_HARNESS_LABELS,
  isAccountProvider,
  isOllamaProvider,
  modelProviderLabel,
  normalizeOllamaServiceAddress,
  ollamaServiceAddress,
} from "./ollama-endpoint";

export type ModelProvider = {
  id: string;
  /** Source reference (`identity:revision`) used by Harness provider lists. */
  reference: string;
  label: string;
  harness: string;
  model_family?: string;
  catalog_authority?: "dsh_runtime" | "provider_endpoint" | null;
  endpoint?: string;
  auth_kind: string;
  models: { id: string; context_window?: number; max_output_tokens?: number }[];
};
type Status = {
  credential_version?: ResourceVersion;
  provider_ref?: string;
  configured: boolean;
  available: boolean;
  storage: string;
  auth_kind: string;
};

const PROVIDER_HARNESSES = ["dsh", "pi", "opencode", "mcode", "zcode"] as const;
export type ModelHarness = keyof typeof MODEL_HARNESS_LABELS;

function defaultProviderFor(
  harness: ModelHarness,
  providers: ModelProvider[],
): string {
  const prefix = harness === "dsh" ? "" : `${harness}-`;
  const preferred = `${prefix}minimax-cn`;
  if (providers.some((item) => item.id === preferred)) return preferred;
  return providers[0]?.id ?? "";
}

/** Provider keys stay in component memory until submitted to the OS vault. */
export function HarnessProviderSettings({
  request,
  providers,
  initialHarness = "dsh",
}: {
  request: Request;
  providers: ModelProvider[];
  initialHarness?: ModelHarness;
}) {
  const availableHarnesses = PROVIDER_HARNESSES.filter((id) =>
    providers.some((item) => item.harness === id),
  );
  const harnessOptions: ModelHarness[] =
    availableHarnesses.length > 0 ? availableHarnesses : [initialHarness];
  const [harness, setHarness] = useState<ModelHarness>(initialHarness);
  const activeHarness = harnessOptions.includes(harness)
    ? harness
    : harnessOptions[0];
  const harnessProviders = providers.filter(
    (item) => item.harness === activeHarness,
  );
  const prefix = activeHarness === "dsh" ? "" : `${activeHarness}-`;
  const localProvider = `${prefix}ollama`;
  const deepseekProvider = `${prefix}deepseek`;
  const {
    message,
    setMessage,
    capture: captureFeedback,
    beginFeedback,
    endFeedback,
  } = useActionFeedback();

  const [provider, setProvider] = useState(() =>
    defaultProviderFor(activeHarness, harnessProviders),
  );
  const activeProvider = harnessProviders.some((item) => item.id === provider)
    ? provider
    : defaultProviderFor(activeHarness, harnessProviders);
  const statusSelection = `${activeHarness}:${activeProvider}`;
  const [credentialStatus, setCredentialStatus] = useState<{
    selection: string;
    value: Status;
  }>();
  const status =
    credentialStatus?.selection === statusSelection
      ? credentialStatus.value
      : undefined;
  const [statusError, setStatusError] = useState(false);
  const [secret, setSecret] = useState("");
  const [busy, setBusy] = useState(false);
  const [endpoint, setEndpoint] = useState("");
  const [endpointRecord, setEndpointRecord] = useState<Row>();
  const endpointDraft = useRef<Row | undefined>(undefined);
  const endpointAttempt = useRef<
    { value: string; commandId: string } | undefined
  >(undefined);
  const modelEpoch = useSyncExternalStore(subscribeModels, getModelEpoch);
  const draft = useRef<
    | {
        harness: ModelHarness;
        provider: string;
        version: ResourceVersion;
        providerRef: string;
        commandId: string;
      }
    | undefined
  >(undefined);
  const activeDraft =
    draft.current?.harness === activeHarness &&
    draft.current?.provider === activeProvider
      ? draft.current
      : undefined;

  function resetSelectionState() {
    endpointDraft.current = undefined;
    endpointAttempt.current = undefined;
    setEndpointRecord(undefined);
    setEndpoint("");
    draft.current = undefined;
    setSecret("");
    setCredentialStatus(undefined);
    setStatusError(false);
    setMessage("");
  }

  const ollamaReference = harnessProviders.find(
    (item) => item.id === localProvider,
  )?.reference;
  useEffect(() => {
    if (
      activeProvider !== localProvider ||
      !ollamaReference ||
      endpointDraft.current
    )
      return;
    let active = true;
    void request("query.configuration_records", { refs: [ollamaReference] })
      .then((value) => {
        const record = value.records.find(
          (record: Row) => record.id === ollamaReference,
        );
        if (active && record && !endpointDraft.current) {
          setEndpointRecord(record);
          setEndpoint(ollamaServiceAddress(record.data.endpoint));
        }
      })
      .catch(() => {
        if (active)
          setMessage("无法读取 Ollama 服务地址，请重新选择服务商重试");
      });
    return () => {
      active = false;
    };
  }, [activeProvider, localProvider, ollamaReference, request, setMessage]);
  useEffect(() => {
    if (!activeProvider) return;
    let active = true;
    setStatusError(false);
    request("credentials.status", {
      provider: activeHarness,
      model_provider: activeProvider,
    })
      .then((value) => {
        if (active) setCredentialStatus({ selection: statusSelection, value });
      })
      .catch(() => {
        if (active) {
          setStatusError(true);
          setMessage("无法读取所选服务商凭据状态");
        }
      });
    return () => {
      active = false;
    };
  }, [
    request,
    activeHarness,
    activeProvider,
    setMessage,
    modelEpoch,
    statusSelection,
  ]);
  async function save(event: FormEvent) {
    captureFeedback();

    event.preventDefault();
    beginFeedback();
    setBusy(true);
    setMessage("");
    try {
      const baseline = activeDraft;
      if (!baseline) throw new Error("缺少凭据的原始版本，请重新读取状态");
      setCredentialStatus({
        selection: statusSelection,
        value: await request("credentials.configure", {
          provider: activeHarness,
          model_provider: activeProvider,
          command_id: baseline.commandId,
          expected_revision: baseline.version.revision,
          provider_ref: baseline.providerRef,
          api_key: secret,
        }),
      });
      setStatusError(false);
      setSecret("");
      draft.current = undefined;
      window.dispatchEvent(new Event("devdesk:runtime-options-changed"));
      setMessage("已保存到系统凭据库");
    } catch (error) {
      setMessage(String(error));
    } finally {
      endFeedback();
      setBusy(false);
    }
  }
  async function check(method: string) {
    captureFeedback();

    beginFeedback();
    setBusy(true);
    setMessage("");
    try {
      await request(method, {
        provider: activeHarness,
        model_provider: activeProvider,
      });
      setMessage("已验证凭据可读取；尚未验证模型调用");
    } catch (error) {
      setMessage(String(error));
    } finally {
      endFeedback();
      setBusy(false);
    }
  }
  async function saveEndpoint(event: FormEvent) {
    event.preventDefault();
    captureFeedback();
    beginFeedback();
    setBusy(true);
    setMessage("");
    try {
      const record = endpointDraft.current;
      if (!record)
        throw new Error("缺少服务地址的原始版本，请重新读取后再保存");
      const value = normalizeOllamaServiceAddress(endpoint);
      if (endpointAttempt.current?.value !== value)
        endpointAttempt.current = { value, commandId: crypto.randomUUID() };
      const saved = await request("model_provider.revise", {
        command_id: endpointAttempt.current.commandId,
        target: record.id,
        expected_revision: record.revision,
        payload: { data: { ...record.data, endpoint: value } },
      });
      const result = await request("query.configuration_records", {
        refs: [saved.id],
      });
      setEndpointRecord(
        result.records.find((record: Row) => record.id === saved.id),
      );
      endpointDraft.current = undefined;
      endpointAttempt.current = undefined;
      setEndpoint(value);
      window.dispatchEvent(new Event("devdesk:runtime-options-changed"));
      setMessage("Ollama 默认服务地址已保存；创建或保存 Model 时采用此地址");
    } catch (error) {
      setMessage(error instanceof Error ? error.message : String(error));
    } finally {
      endFeedback();
      setBusy(false);
    }
  }
  const selected = harnessProviders.find((p) => p.id === activeProvider);
  const keyInput =
    activeHarness === "dsh" && activeProvider === deepseekProvider
      ? "deepseek-api-key"
      : `${activeHarness}-provider-api-key`;
  return (
    <section
      className="setting-row"
      aria-labelledby="harness-model-service-heading"
    >
      <div>
        <h3 id="harness-model-service-heading">模型服务商与凭据</h3>
        <div className="actions">
          <label>
            运行时后端
            <ActionSelect
              aria-label="运行时后端"
              value={activeHarness}
              disabled={busy}
              onChange={(event) => {
                const nextHarness = event.target.value as ModelHarness;
                if (nextHarness === activeHarness) return;
                captureFeedback();
                const nextProviders = providers.filter(
                  (item) => item.harness === nextHarness,
                );
                setHarness(nextHarness);
                setProvider(defaultProviderFor(nextHarness, nextProviders));
                resetSelectionState();
              }}
            >
              {harnessOptions.map((id) => (
                <option key={id} value={id}>
                  {id === "pi" ? "Pi" : MODEL_HARNESS_LABELS[id]}
                </option>
              ))}
            </ActionSelect>
          </label>
          <label>
            模型服务商
            <ActionSelect
              aria-label="模型服务商"
              value={activeProvider}
              disabled={busy || harnessProviders.length === 0}
              onChange={(event) => {
                if (event.target.value === activeProvider) return;
                captureFeedback();
                setProvider(event.target.value);
                resetSelectionState();
              }}
            >
              {harnessProviders.length ? (
                harnessProviders.map((p) => (
                  <option key={p.id} value={p.id}>
                    {displayText(modelProviderLabel(p))}
                  </option>
                ))
              ) : (
                <option value="" disabled>
                  正在读取模型服务商…
                </option>
              )}
            </ActionSelect>
          </label>
        </div>
        {activeProvider === localProvider ? (
          <>
            <p className="muted">
              {statusError
                ? "无法读取 Ollama 凭据状态。"
                : !status
                  ? "正在读取 Ollama 凭据状态…"
                  : status.storage === "dotenv"
                    ? "已自动使用 Host .env 中的 Ollama 密钥。"
                    : "当前地址未使用默认密钥。本地服务无需 API key。"}
              自定义服务器不会收到默认密钥。
            </p>
            <ActionForm className="actions" onSubmit={saveEndpoint}>
              <label>
                Ollama 协议地址
                <input
                  type="url"
                  required
                  value={endpoint}
                  placeholder="http://127.0.0.1:11434"
                  disabled={busy || !endpointRecord}
                  onChange={(event) => {
                    endpointDraft.current ??= endpointRecord;
                    setEndpoint(event.target.value);
                  }}
                />
              </label>
              <ActionButton
                type="submit"
                disabled={busy || !endpointDraft.current || !endpoint}
              >
                保存 Ollama 地址
              </ActionButton>
            </ActionForm>
            <p className="muted">
              填写服务根地址，无需包含 /v1。Model 中可单独指定服务地址。
            </p>
          </>
        ) : (
          <>
            <p>
              {displayText(
                status
                  ? status.configured
                    ? "已配置"
                    : "尚未配置"
                  : statusError
                    ? "无法读取配置状态"
                    : "正在读取配置状态…",
              )}
            </p>
            <p className="muted">
              {status?.storage === "dotenv"
                ? "当前密钥来自 Host 的 .env。"
                : "密钥按运行时后端和服务商分别保存在系统凭据库。"}
              {displayText(
                activeProvider === deepseekProvider
                  ? ""
                  : "请使用所选国内订阅套餐的 key。",
              )}
            </p>
            {status?.available === false && (
              <p role="alert">
                {displayText(
                  status.storage === "macos_keychain"
                    ? "当前 Host 无法访问 macOS 钥匙串，请检查 Host 签名及钥匙串授权。"
                    : "系统凭据库不可用；Linux 请安装 libsecret-tools 并启动桌面 Secret Service。",
                )}
              </p>
            )}
            {status?.configured && (
              <div className="actions">
                <ActionButton
                  disabled={busy}
                  onClick={() => {
                    captureFeedback();
                    return void check("credentials.check");
                  }}
                >
                  检查凭据访问
                </ActionButton>
                {status.storage === "macos_keychain" && (
                  <ActionButton
                    disabled={busy}
                    onClick={() => {
                      captureFeedback();
                      return void check("credentials.authorize");
                    }}
                  >
                    授权已保存的钥匙串凭据
                  </ActionButton>
                )}
              </div>
            )}
            <ActionForm className="actions" onSubmit={save}>
              <label htmlFor={keyInput}>
                配置或更换 API key
                <input
                  id={keyInput}
                  type="password"
                  autoComplete="off"
                  spellCheck={false}
                  value={secret}
                  onChange={(event) => {
                    captureFeedback();
                    const value = event.target.value;
                    if (!value) draft.current = undefined;
                    else {
                      const version =
                        activeDraft?.version || status?.credential_version;
                      const providerRef =
                        activeDraft?.providerRef || status?.provider_ref;
                      if (version && providerRef)
                        draft.current = {
                          harness: activeHarness,
                          provider: activeProvider,
                          version,
                          providerRef,
                          commandId: crypto.randomUUID(),
                        };
                    }
                    setSecret(value);
                  }}
                  disabled={
                    busy ||
                    (!activeDraft &&
                      (!status?.credential_version || !status?.provider_ref))
                  }
                  minLength={8}
                  maxLength={4096}
                  required
                />
              </label>
              <ActionButton
                type="submit"
                disabled={busy || secret.length < 8 || !activeDraft}
              >
                保存密钥
              </ActionButton>
            </ActionForm>
          </>
        )}
        {activeProvider !== localProvider && selected?.endpoint && (
          <p className="muted">
            默认服务地址：<code>{displayText(selected.endpoint)}</code>
          </p>
        )}
        <p role="status" aria-live="polite">
          {displayText(message)}
        </p>
      </div>
    </section>
  );
}

/** Model catalogs are read automatically; choosing a candidate only updates the draft. */
export function ModelFields({
  request,
  data,
  patch,
  providers,
  parameters,
}: {
  request: Request;
  data: {
    provider: string;
    model?: string;
    endpoint?: string;
    context_window?: number;
    max_output_tokens?: number;
  };
  patch: (value: Record<string, unknown>) => void;
  providers: ModelProvider[];
  parameters: ReactNode;
}) {
  type Candidate = ModelProvider["models"][number] & { displayName?: string };
  const domain = useContext(DomainProvider);
  const isolated = domain?.isolated === true;
  const [directory, setDirectory] = useState<{
    provider: string;
    models: Candidate[];
  }>();
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  const [source, setSource] = useState("");
  const [revision, setRevision] = useState(0);
  const consumedRefresh = useRef(0);
  const modelEpoch = useSyncExternalStore(subscribeModels, getModelEpoch);
  const [readAt, setReadAt] = useState(0);
  const ollama = isOllamaProvider(data.provider);
  const selected =
    providers.find((provider) => provider.id === data.provider) ||
    providers.find((provider) => provider.model_family === data.provider);
  const catalogProvider = selected?.id || data.provider;
  const account = isAccountProvider(data.provider, providers);
  const liveCatalog = selected?.catalog_authority != null;
  const endpoint = ollama ? data.endpoint || selected?.endpoint : undefined;

  useEffect(() => {
    if (isolated) return;
    const controller = new AbortController();
    const forceRefresh = revision !== consumedRefresh.current;
    setLoading(true);
    setDirectory(undefined);
    setError("");
    setSource("");
    setReadAt(0);
    const accept = (result: Row) => {
      if (controller.signal.aborted) return;
      setDirectory({ provider: catalogProvider, models: result.models || [] });
      setReadAt(result.read_at || 0);
      setSource(
        result.source === "installed_cli"
          ? "Claude Code 内置模型目录"
          : account
            ? "Codex 账号模型目录"
            : result.source === "dsh_runtime"
              ? "DSH 实时模型目录"
              : result.source === "provider_endpoint"
                ? "服务商账号模型目录"
                : result.source === "host_endpoint"
                  ? "Ollama 服务模型目录"
                  : "已发布的服务商模型目录",
      );
    };
    const timer = window.setTimeout(
      () => {
        void request(
          "query.model_catalog_identity",
          {
            model_provider: catalogProvider,
            ...(endpoint ? { endpoint } : {}),
          },
          { signal: controller.signal },
        )
          .then(async (identity) => {
            if (controller.signal.aborted) return;
            if (!identity.available) {
              setSource("登录或配置凭据后可读取模型目录");
              return;
            }
            // Keep the explicit refresh pending across an aborted identity read.
            consumedRefresh.current = revision;
            const result = await readModelCatalog(
              request,
              catalogProvider,
              endpoint,
              identity.identity,
              identity.installation_id,
              {
                signal: controller.signal,
                fresh: forceRefresh || liveCatalog,
              },
              accept,
            );
            accept(result);
          })
          .catch((error) => {
            if (!controller.signal.aborted)
              setError(error instanceof Error ? error.message : String(error));
          })
          .finally(() => {
            if (!controller.signal.aborted) setLoading(false);
          });
      },
      ollama ? 300 : 0,
    );
    return () => {
      controller.abort();
      window.clearTimeout(timer);
    };
  }, [
    request,
    catalogProvider,
    endpoint,
    account,
    ollama,
    revision,
    modelEpoch,
    liveCatalog,
    isolated,
  ]);

  const choices: Candidate[] = [
    ...(liveCatalog && !isolated
      ? []
      : providers
          .filter(
            (provider) =>
              provider.id === data.provider ||
              provider.model_family === data.provider,
          )
          .flatMap((provider) => provider.models)),
    ...(directory?.provider === catalogProvider ? directory.models : []),
  ];
  if (data.model && !choices.some((model) => model.id === data.model))
    choices.push({ id: data.model });
  const available = [
    ...new Map(choices.map((model) => [model.id, model])).values(),
  ];

  return (
    <div className="full-width model-fields">
      {!account && (
        <p className="muted">
          {displayText(selected && modelProviderLabel(selected))} ·{" "}
          {displayText(
            ollama ? "通过本地 Ollama 服务连接" : selected?.endpoint,
          )}
        </p>
      )}
      {ollama && (
        <label>
          Ollama 服务地址
          <input
            type="url"
            value={ollamaServiceAddress(endpoint || "")}
            placeholder="http://127.0.0.1:11434"
            onChange={(event) =>
              patch({ endpoint: event.target.value || undefined })
            }
          />
        </label>
      )}
      <div className="model-selection-row">
        <label>
          模型标识
          <ActionSelect
            aria-label="模型标识"
            value={data.model || ""}
            required
            onChange={(event) => {
              const candidate = available.find(
                (model) => model.id === event.target.value,
              );
              if (candidate)
                patch({
                  model: candidate.id,
                  ...(account
                    ? {}
                    : {
                        context_window: candidate.context_window,
                        max_output_tokens: candidate.max_output_tokens,
                      }),
                });
            }}
          >
            <option value="" disabled>
              请选择模型
            </option>
            {available.map((model) => (
              <option key={model.id} value={model.id}>
                {displayText(model.id)}
                {displayText(
                  model.displayName && model.displayName !== model.id
                    ? ` · ${model.displayName}`
                    : "",
                )}
              </option>
            ))}
          </ActionSelect>
        </label>
        <div className="actions">
          {isolated ? (
            <ActionButton
              type="button"
              onClick={() =>
                domain.navigate({
                  view: "core",
                  params: { config_tab: "model" },
                })
              }
            >
              在内核刷新模型目录
            </ActionButton>
          ) : (
            <ActionButton
              type="button"
              disabled={loading}
              onClick={() => setRevision((value) => value + 1)}
            >
              刷新模型目录
            </ActionButton>
          )}
        </div>
        {displayText(parameters)}
      </div>
      {error && (
        <p className="action-feedback error" role="alert">
          {displayText(error)}
        </p>
      )}
      {!isolated && loading && (
        <p role="status">正在后台刷新模型目录，已保存配置可继续编辑。</p>
      )}
      {isolated && <p className="muted">已发布的服务商模型目录</p>}
      {!isolated && source && (
        <p className="muted">
          {displayText(source)}
          {displayText(
            readAt ? ` · ${new Date(readAt).toLocaleTimeString()}` : "",
          )}{" "}
          · 读取目录不会发起推理。
        </p>
      )}
      {!account && (
        <>
          {[
            { key: "context_window", label: "上下文容量", max: 2000000 },
            { key: "max_output_tokens", label: "最大输出容量", max: 1000000 },
          ].map((field) => (
            <label key={field.key}>
              {displayText(field.label)}
              <input
                type="number"
                min={1}
                max={field.max}
                value={
                  (field.key === "context_window"
                    ? data.context_window
                    : data.max_output_tokens) || ""
                }
                onChange={(event) =>
                  patch({
                    [field.key]: event.target.value
                      ? Number(event.target.value)
                      : undefined,
                  })
                }
              />
            </label>
          ))}
          <p className="muted">
            目录未提供容量时请明确填写；请求输出 Tokens 不得超过输出容量。
          </p>
        </>
      )}
    </div>
  );
}
