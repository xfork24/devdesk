import { useEffect, useRef, useState, type FormEvent } from "react";
import { ActionButton, ActionForm } from "../sdk/ActionFeedback";
import { RpcError } from "../sdk/rpc-types";
import {
  enabledDomainsOf,
  readDirectory,
  message,
  rpc,
  type Directory,
  type DomainView,
  type Package,
} from "./workbench-domain";

type Review = {
  package: Package;
  review_digest: string;
  signature: { status: string; publisher?: string; key_id?: string };
  risk_flags: string[];
  required_extensions: string[];
  required_rpc?: string[];
  required_platform_handlers: string[];
  required_core_inputs: string[];
  declared_hooks: string[];
  integration_templates: {
    id: string;
    kind: string;
    default_base_url?: string;
    auth_slots: { kind: string; scopes?: string[] }[];
    operations: { name: string; effect: string; has_reconcile: boolean }[];
  }[];
};
type ReviewedArchive = {
  name: string;
  archive: string;
  review: Review;
  trustVersion: number;
};
type TrustedKey = { key_id: string; publisher: string; public_key: string };
type PackageMutation =
  "domain.activate" | "domain.deactivate" | "domain.uninstall";

const signatureLabels: Record<string, string> = {
  trusted: "受信任签名",
  unsigned: "未签名",
  self_signed: "发布者公钥未加入信任列表",
};
const riskLabels: Record<string, string> = {
  unsigned_package: "领域包未签名",
  untrusted_signer: "发布者公钥未受信任",
  privileged_extension: "使用特权扩展",
  external_network_integration: "连接外部服务",
  mutating_external_tool: "可写入外部服务",
};
const effectLabels: Record<string, string> = {
  read_only: "只读",
  write: "写入",
  destructive: "破坏性操作",
  unknown: "影响未知",
};

function packageError(error: unknown) {
  if (error instanceof RpcError && error.code === "not_found") {
    const ref = /^配置不存在[:：]\s*(builtin-tool-[\w.-]+:\d+)$/.exec(
      error.detail,
    )?.[1];
    if (ref)
      return `当前 Host 缺少内置工具 ${ref}。请更新配套的 Host、Web Core 和 SDK，重启工作台后重新审阅领域包。若仍失败，请检查包中引用的工具版本。`;
  }
  return message(error);
}

// The size a production cluster accepts for a package.
const MAX_ARCHIVE_BYTES = 16 * 1024 * 1024;

async function archive(file: File) {
  if (file.size > MAX_ARCHIVE_BYTES)
    throw new Error("领域 ZIP 超出 16 MB 的大小限制");
  return await new Promise<string>((resolve, reject) => {
    const reader = new FileReader();
    reader.onerror = () => reject(new Error("无法读取 ZIP"));
    reader.onload = () => resolve(String(reader.result).split(",")[1]);
    reader.readAsDataURL(file);
  });
}

function ReviewCard({
  item,
  busy,
  stale,
  error,
  onInstall,
  onReview,
}: {
  item: ReviewedArchive;
  busy: boolean;
  stale: boolean;
  error?: string;
  onInstall: () => void;
  onReview: () => void;
}) {
  const { review } = item;
  return (
    <article
      className="domain-review"
      aria-label={`审阅 ${review.package.id} ${review.package.version}`}
    >
      <h3>
        {review.package.id} {review.package.version}
      </h3>
      <p>
        {item.name} ·{" "}
        {signatureLabels[review.signature.status] ?? review.signature.status}
        {review.signature.publisher && ` · ${review.signature.publisher}`}
        {review.signature.key_id && ` (${review.signature.key_id})`}
      </p>
      {review.risk_flags.length > 0 && (
        <ul aria-label="权限风险">
          {review.risk_flags.map((risk) => (
            <li key={risk}>{riskLabels[risk] ?? risk}</li>
          ))}
        </ul>
      )}
      <dl>
        {(
          [
            ["扩展", review.required_extensions],
            ["页面 RPC", review.required_rpc ?? []],
            ["平台权限", review.required_platform_handlers],
            ["内核输入", review.required_core_inputs],
            ["扩展回调", review.declared_hooks],
          ] as const
        )
          .filter(([, values]) => values.length > 0)
          .map(([label, values]) => (
            <div key={label}>
              <dt>{label}</dt>
              <dd>{values.join("、")}</dd>
            </div>
          ))}
      </dl>
      {review.integration_templates.length > 0 && (
        <details>
          <summary>外部服务权限</summary>
          {review.integration_templates.map((template) => (
            <div key={template.id}>
              <h4>
                {template.id} · {template.kind}
              </h4>
              {template.default_base_url && <p>{template.default_base_url}</p>}
              {template.auth_slots.length > 0 && (
                <p>
                  认证要求{" "}
                  {template.auth_slots
                    .map(({ kind, scopes }) =>
                      scopes?.length ? `${kind} (${scopes.join("、")})` : kind,
                    )
                    .join("、")}
                </p>
              )}
              <ul>
                {template.operations.map(({ name, effect, has_reconcile }) => (
                  <li key={name}>
                    {name} · {effectLabels[effect] ?? effect}
                    {has_reconcile && " · 支持核对结果"}
                  </li>
                ))}
              </ul>
            </div>
          ))}
        </details>
      )}
      {stale && <p role="status">审阅结果已过期，请重新审阅。</p>}
      {error && <p role="alert">{error}</p>}
      <ActionButton disabled={busy || stale} onClick={onInstall}>
        确认安装
      </ActionButton>
      {stale && (
        <ActionButton disabled={busy} onClick={onReview}>
          重新审阅
        </ActionButton>
      )}
    </article>
  );
}

function TrustedPublishers({ onChanged }: { onChanged: () => void }) {
  const [keys, setKeys] = useState<TrustedKey[]>([]);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [loading, setLoading] = useState(true);
  const pending = useRef(false);
  useEffect(() => {
    const stop = new AbortController();
    void rpc<{ keys: TrustedKey[] }>("domain.trust.list", {}, stop.signal)
      .then(
        ({ keys }) => {
          if (!stop.signal.aborted) setKeys(keys);
        },
        (failure: unknown) => {
          if (!stop.signal.aborted) setError(message(failure));
        },
      )
      .finally(() => {
        if (!stop.signal.aborted) setLoading(false);
      });
    return () => stop.abort();
  }, []);

  async function change(
    method: "domain.trust.add" | "domain.trust.remove",
    params: Record<string, FormDataEntryValue>,
    form?: HTMLFormElement,
  ) {
    if (pending.current) return;
    pending.current = true;
    setBusy(true);
    setError("");
    try {
      await rpc(method, params);
      onChanged();
      setKeys((await rpc<{ keys: TrustedKey[] }>("domain.trust.list")).keys);
      form?.reset();
    } catch (failure) {
      setError(message(failure));
    } finally {
      pending.current = false;
      setBusy(false);
    }
  }

  return (
    <section className="panel domain-management-panel">
      <h2>受信任发布者</h2>
      {error && <p role="alert">{error}</p>}
      {keys.length > 0 && (
        <ul>
          {keys.map(({ key_id, publisher, public_key }) => (
            <li key={key_id}>
              <details>
                <summary>
                  {publisher} · {key_id}
                </summary>
                <code>{public_key}</code>
              </details>
              <ActionButton
                disabled={busy}
                onClick={() => {
                  if (
                    window.confirm(`移除受信任发布者「${publisher}」的公钥？`)
                  )
                    void change("domain.trust.remove", { key_id });
                }}
              >
                移除公钥
              </ActionButton>
            </li>
          ))}
        </ul>
      )}
      <ActionForm
        className="actions publisher-fields"
        onSubmit={(event) => {
          event.preventDefault();
          void change(
            "domain.trust.add",
            Object.fromEntries(new FormData(event.currentTarget)),
            event.currentTarget,
          );
        }}
      >
        <label>
          公钥标识
          <input
            name="key_id"
            required
            maxLength={128}
            disabled={busy || loading}
          />
        </label>
        <label>
          发布者
          <input
            name="publisher"
            required
            maxLength={160}
            disabled={busy || loading}
          />
        </label>
        <label>
          Ed25519 公钥（Base64）
          <input name="public_key" required disabled={busy || loading} />
        </label>
        <ActionButton disabled={busy || loading}>添加信任公钥</ActionButton>
      </ActionForm>
    </section>
  );
}

export function DomainManagementPage({
  packages,
  domains,
  refresh,
  onEnter,
}: {
  packages: Package[];
  domains: DomainView[];
  refresh: () => Promise<Directory>;
  onEnter: (domain: DomainView) => void;
}) {
  const [search, setSearch] = useState("");
  const [filter, setFilter] = useState("all");
  const [forced, setForced] = useState(new Set<string>());
  const [busy, setBusy] = useState(new Set<string>());
  const busyRef = useRef(new Set<string>());
  const [reviews, setReviews] = useState<ReviewedArchive[]>([]);
  const [trustVersion, setTrustVersion] = useState(0);
  const [reviewing, setReviewing] = useState(false);
  const [failures, setFailures] = useState<{ name: string; reason: string }[]>(
    [],
  );
  const [errors, setErrors] = useState<Record<string, string>>({});
  const [status, setStatus] = useState("");
  const activeDigests = new Set(domains.map(({ digest }) => digest));
  const groups = new Map<string, Package[]>();
  for (const item of packages) {
    if (
      !`${item.id} ${item.version}`
        .toLowerCase()
        .includes(search.trim().toLowerCase())
    )
      continue;
    const active = activeDigests.has(item.digest);
    if (filter !== "all" && active !== (filter === "active")) continue;
    const group = groups.get(item.id) ?? [];
    group.push(item);
    groups.set(item.id, group);
  }

  async function own(digest: string, run: () => Promise<void>) {
    if (busyRef.current.has(digest)) return;
    busyRef.current.add(digest);
    setBusy(new Set(busyRef.current));
    setErrors((previous) => ({ ...previous, [digest]: "" }));
    try {
      await run();
    } catch (failure) {
      if (
        failure instanceof RpcError &&
        failure.code === "domain_review_mismatch"
      ) {
        setReviews((previous) =>
          previous.map((item) =>
            item.review.package.digest === digest
              ? { ...item, trustVersion: -1 }
              : item,
          ),
        );
      }
      setErrors((previous) => ({
        ...previous,
        [digest]: packageError(failure),
      }));
    } finally {
      busyRef.current.delete(digest);
      setBusy(new Set(busyRef.current));
    }
  }

  async function reviewArchives(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (reviewing) return;
    const form = event.currentTarget;
    const files = new FormData(form)
      .getAll("archive")
      .filter(
        (value): value is File => value instanceof File && Boolean(value.name),
      );
    if (!files.length) return;
    setReviewing(true);
    setStatus("");
    try {
      const outcomes = await Promise.allSettled(
        files.map(async (file) => {
          const content = await archive(file);
          const review = await rpc<Review>("domain.review", {
            archive: content,
          });
          return { name: file.name, archive: content, review, trustVersion };
        }),
      );
      const next: ReviewedArchive[] = [];
      const rejected = [];
      for (const [index, outcome] of outcomes.entries()) {
        if (outcome.status === "fulfilled") next.push(outcome.value);
        else
          rejected.push({
            name: files[index].name,
            reason: packageError(outcome.reason),
          });
      }
      setReviews((previous) =>
        Array.from(
          new Map(
            [...previous, ...next].map((item) => [
              item.review.package.digest,
              item,
            ]),
          ).values(),
        ),
      );
      setFailures(rejected);
      form.reset();
    } finally {
      setReviewing(false);
    }
  }

  function install(item: ReviewedArchive) {
    if (item.trustVersion !== trustVersion) return;
    const digest = item.review.package.digest;
    void own(digest, async () => {
      await rpc("domain.install", {
        archive: item.archive,
        approved_review_digest: item.review.review_digest,
      });
      setReviews((previous) =>
        previous.filter(({ review }) => review.package.digest !== digest),
      );
      setStatus(
        `已安装 ${item.review.package.id} ${item.review.package.version}`,
      );
      await refresh();
    });
  }

  function reviewAgain(item: ReviewedArchive) {
    const digest = item.review.package.digest;
    void own(digest, async () => {
      const review = await rpc<Review>("domain.review", {
        archive: item.archive,
      });
      setReviews((previous) =>
        previous.map((current) =>
          current.review.package.digest === digest
            ? { ...item, review, trustVersion }
            : current,
        ),
      );
    });
  }

  function changePackage(method: PackageMutation, item: Package) {
    const { digest } = item;
    void own(digest, async () => {
      const current = await readDirectory();
      const scope = enabledDomainsOf(current).find(({ id }) => id === item.id);
      await rpc(method, {
        digest,
        epoch: scope?.epoch ?? current.epoch,
        force: forced.has(digest),
      });
      setForced(
        (previous) =>
          new Set([...previous].filter((entry) => entry !== digest)),
      );
      const updated = await refresh();
      if (method === "domain.activate") {
        const target = enabledDomainsOf(updated).find(
          (domain) => domain.digest === digest,
        );
        if (target) onEnter(target);
      }
    });
  }

  return (
    <>
      <section className="panel domain-management-panel">
        <h2>领域管理</h2>
        <div className="domain-management-summary">
          <span>
            已安装 <strong>{packages.length}</strong> 个包
          </span>
          <span>
            已激活 <strong>{domains.length}</strong> 个领域
          </span>
        </div>
        {status && <p role="status">{status}</p>}
        <ActionForm className="actions" onSubmit={reviewArchives}>
          <label>
            领域 ZIP
            <input
              type="file"
              name="archive"
              accept=".zip"
              multiple
              required
              disabled={reviewing}
            />
          </label>
          <ActionButton disabled={reviewing}>审阅权限</ActionButton>
        </ActionForm>
        {failures.length > 0 && (
          <ul role="alert" aria-label="审阅失败的文件">
            {failures.map(({ name, reason }) => (
              <li key={name}>
                {name} · {reason}
              </li>
            ))}
          </ul>
        )}
        {reviews.map((item) => (
          <ReviewCard
            key={item.review.package.digest}
            item={item}
            busy={busy.has(item.review.package.digest)}
            stale={item.trustVersion !== trustVersion}
            error={errors[item.review.package.digest]}
            onInstall={() => install(item)}
            onReview={() => reviewAgain(item)}
          />
        ))}
      </section>
      <section className="panel domain-management-panel">
        <h2>已安装的领域包</h2>
        <div className="actions">
          <label>
            搜索领域包
            <input
              type="search"
              value={search}
              onChange={(event) => setSearch(event.currentTarget.value)}
            />
          </label>
          <label>
            状态
            <select
              value={filter}
              onChange={(event) => setFilter(event.currentTarget.value)}
            >
              <option value="all">全部</option>
              <option value="active">已激活</option>
              <option value="inactive">未激活</option>
            </select>
          </label>
        </div>
        {groups.size === 0 && <p role="status">没有符合条件的领域包。</p>}
        <ul aria-label="已安装的领域包">
          {Array.from(groups, ([id, entries]) => (
            <li key={id}>
              <h3>{id}</h3>
              <ul>
                {entries.map((item) => {
                  const active = domains.find(
                    ({ digest }) => digest === item.digest,
                  );
                  const pending = busy.has(item.digest);
                  const force = forced.has(item.digest);
                  return (
                    <li
                      key={item.digest}
                      className="domain-package-row"
                      aria-label={`${item.id} ${item.version}`}
                    >
                      <span>
                        {item.version} {item.runtime}
                      </span>
                      <span className="muted">
                        {active ? "已激活" : "未激活"}
                      </span>
                      <code title={item.digest}>
                        构建 {item.digest.slice(0, 12)}
                      </code>
                      {item.installation && (
                        <small className="muted">
                          {item.installation.source === "managed_material"
                            ? "受管材料"
                            : "安装包"}
                          {item.installation.review_verified
                            ? " · 已核对审阅摘要"
                            : " · 未核对审阅摘要"}
                          {item.installation.signature === "trusted"
                            ? " · 安装时签名可信"
                            : " · 安装时无可信签名"}
                        </small>
                      )}
                      {item.activation && (
                        <small className="muted">
                          上次激活于第 {item.activation.epoch} 代
                          {item.activation.source === "managed"
                            ? "（受管发布）"
                            : item.activation.source === "builtin"
                              ? "（内置）"
                              : "（直装，仅核对领域 ID）"}
                          {item.activation.signature === "trusted"
                            ? " · 激活时签名可信"
                            : " · 激活时无可信签名"}
                          {" · 服务摘要相同且无外调 "}
                          {item.activation.steady_services.length} 项
                        </small>
                      )}
                      {active && (
                        <ActionButton onClick={() => onEnter(active)}>
                          打开
                        </ActionButton>
                      )}
                      <ActionButton
                        disabled={pending || !!active}
                        onClick={() => changePackage("domain.activate", item)}
                      >
                        激活
                      </ActionButton>
                      <ActionButton
                        disabled={pending || !active}
                        onClick={() => changePackage("domain.deactivate", item)}
                      >
                        卸载
                      </ActionButton>
                      <ActionButton
                        disabled={pending || (!!active && !force)}
                        onClick={() => {
                          if (
                            window.confirm(
                              `${force ? "强制删除" : "删除"}领域包 ${item.id} ${item.version}？已保存的项目数据会保留。`,
                            )
                          )
                            changePackage("domain.uninstall", item);
                        }}
                      >
                        删除
                      </ActionButton>
                      <label
                        className="domain-package-force"
                        title="允许在项目有在途工作流或待核对操作时执行"
                      >
                        <input
                          type="checkbox"
                          checked={force}
                          disabled={pending}
                          onChange={(event) => {
                            const checked = event.currentTarget.checked;
                            setForced((previous) => {
                              const next = new Set(previous);
                              if (checked) next.add(item.digest);
                              else next.delete(item.digest);
                              return next;
                            });
                          }}
                        />
                        强制
                      </label>
                      {errors[item.digest] && (
                        <p role="alert">{errors[item.digest]}</p>
                      )}
                    </li>
                  );
                })}
              </ul>
            </li>
          ))}
        </ul>
      </section>
      <TrustedPublishers
        onChanged={() => setTrustVersion((version) => version + 1)}
      />
    </>
  );
}
