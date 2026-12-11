import { useEffect, useState, type FormEvent } from "react";
import {
  type Request,
  ActionButton,
  ActionForm,
  RpcError,
  useActionFeedback,
} from "@devdesk/web-sdk";

type Connection = {
  revision: string;
  source: "devdesk" | "file" | "environment" | "cli" | "unconfigured";
  status:
    "connected" | "unconfigured" | "invalid" | "unavailable" | "unverified";
  login: string | null;
  message: string | null;
  checked_at_ms?: number | null;
};

const sourceLabels = {
  devdesk: "DevDesk 系统凭据库",
  file: "开发测试 .env",
  environment: "仅本机 · Host 环境变量",
  cli: "仅本机 · GitHub CLI",
  unconfigured: "",
};

const statusLabels = {
  connected: "已连接",
  unconfigured: "未配置",
  invalid: "认证失效",
  unavailable: "暂时无法验证",
  unverified: "待校验",
};

export function GitHubConnection({ request }: { request: Request }) {
  const [connection, setConnection] = useState<Connection>();
  const [draft, setDraft] = useState<{ token: string; revision: string }>();
  const [busy, setBusy] = useState(false);
  const [authorizationRequired, setAuthorizationRequired] = useState(false);
  const managed = connection?.source === "file";
  const { message, error, setMessage, setError, beginFeedback, endFeedback } =
    useActionFeedback();

  useEffect(() => {
    const controller = new AbortController();
    void request(
      "github.auth_status",
      { verify: false },
      { signal: controller.signal },
    )
      .then((value: Connection) => {
        if (!controller.signal.aborted) setConnection(value);
      })
      .catch((failure) => {
        if (!controller.signal.aborted) {
          setAuthorizationRequired(
            failure instanceof RpcError &&
              failure.code === "authentication_required",
          );
          setError(String(failure));
        }
      });
    return () => controller.abort();
  }, [request, setError]);

  async function act(event?: FormEvent, authorize = false) {
    event?.preventDefault();
    beginFeedback();
    setError("");
    setBusy(true);
    try {
      if (event && draft) {
        const saved = await request("github.configure_auth", {
          expected_revision: draft.revision,
          token: draft.token.trim(),
        });
        setConnection(saved);
        setDraft(undefined);
        setMessage("GitHub Token 已保存");
      } else {
        setConnection(
          authorize
            ? await request("credentials.authorize", { reference: "github" })
            : await request("github.auth_status"),
        );
      }
      setAuthorizationRequired(false);
    } catch (failure) {
      setAuthorizationRequired(
        failure instanceof RpcError &&
          failure.code === "authentication_required",
      );
      setError(String(failure));
    } finally {
      endFeedback();
      setBusy(false);
    }
  }

  return (
    <section className="panel" aria-labelledby="github-connection-heading">
      <div className="panel-heading">
        <h2 id="github-connection-heading">GitHub 连接</h2>
      </div>
      <ActionForm
        className="setting-row sd-github-connection-form"
        onSubmit={(event) => void act(event)}
      >
        <div className="sd-github-connection-row">
          <p
            role="status"
            title={
              connection?.checked_at_ms
                ? new Date(connection.checked_at_ms).toLocaleString()
                : undefined
            }
          >
            {connection
              ? [
                  statusLabels[connection.status],
                  connection.login && `@${connection.login}`,
                  sourceLabels[connection.source],
                ]
                  .filter(Boolean)
                  .join(" · ")
              : error
                ? "暂时无法读取连接"
                : "正在检查 GitHub 连接"}
          </p>
          <ActionButton
            type="button"
            disabled={busy || (!connection && !error)}
            onClick={() => void act()}
          >
            检查连接
          </ActionButton>
          {authorizationRequired && (
            <ActionButton
              type="button"
              disabled={busy}
              onClick={() => void act(undefined, true)}
            >
              授权钥匙串
            </ActionButton>
          )}
          {connection?.message && (
            <p className="muted full-width">{connection.message}</p>
          )}
          {error && (
            <p className="full-width" role="alert">
              {error}
            </p>
          )}
        </div>
        <div className="sd-github-connection-row">
          <label className="sd-github-connection-token">
            <span>GitHub Token</span>
            <input
              type="password"
              autoComplete="new-password"
              aria-describedby="github-token-help"
              spellCheck={false}
              disabled={busy || !connection || managed}
              required
              maxLength={4096}
              value={draft?.token ?? ""}
              onChange={(event) => {
                const token = event.target.value;
                setDraft(
                  token && connection
                    ? {
                        token,
                        revision: draft?.revision ?? connection.revision,
                      }
                    : undefined,
                );
              }}
            />
          </label>
          <p id="github-token-help" className="muted">
            {managed
              ? "在开发测试的 .env 中更新 Token。"
              : "使用对目标仓库有权限的个人访问令牌。"}{" "}
            <a
              href="https://github.com/settings/personal-access-tokens"
              target="_blank"
              rel="noopener noreferrer"
            >
              管理 GitHub Token
            </a>
          </p>
          <ActionButton
            type="submit"
            disabled={busy || managed || !draft?.token.trim()}
          >
            验证并保存 Token
          </ActionButton>
          {message && (
            <p className="full-width" role="status">
              {message}
            </p>
          )}
        </div>
      </ActionForm>
    </section>
  );
}
