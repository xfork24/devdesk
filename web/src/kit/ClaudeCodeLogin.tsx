import { displayText } from "../sdk/display-text";
import { ActionButton, ActionForm } from "../sdk/ActionFeedback";
import { useActionFeedback } from "../sdk/action-feedback";
import { type Request, type Row } from "../sdk/rpc-types";
import { useEffect, useState } from "react";
import {
  officialAddress,
  reserveAuthorizationWindow,
} from "./authorization-window";

const HOSTS = ["claude.ai", "claude.com"];
type Login = { loginId: string; authUrl: string };
type Status = {
  authenticated: boolean;
  account?: {
    email?: string | null;
    organization?: string | null;
    subscription_type?: string | null;
  } | null;
};

function readLogin(value: Row | null | undefined): Login | undefined {
  const authUrl = officialAddress(value?.authUrl, HOSTS);
  return authUrl && typeof value?.loginId === "string"
    ? { loginId: value.loginId, authUrl }
    : undefined;
}

function reason(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

/** The official CLI signs in; this page only carries the address out and the code back. */
export function ClaudeCodeLogin({
  request,
  refresh,
}: {
  request: Request;
  refresh: () => Promise<void>;
}) {
  const {
    message,
    setMessage,
    capture: captureFeedback,
    beginFeedback,
    endFeedback,
  } = useActionFeedback();
  const [status, setStatus] = useState<Status>();
  const [login, setLogin] = useState<Login>();
  const [code, setCode] = useState("");
  const [busy, setBusy] = useState(false);
  const [starting, setStarting] = useState(false);

  useEffect(() => {
    let active = true;
    void request("claude_code.auth.status")
      .then((value) => {
        if (!active) return;
        setStatus(value as Status);
        const pending = readLogin(value.pending_login);
        if (!pending) return;
        setLogin(pending);
        setMessage("已恢复待完成的 Claude 官方授权，可打开下方链接继续");
      })
      .catch(() => {
        if (active) setMessage("无法读取 Claude Code 登录状态");
      });
    return () => {
      active = false;
    };
  }, [request, setMessage]);

  const run = async (action: () => Promise<void>, failure: string) => {
    beginFeedback();
    setBusy(true);
    setMessage("");
    try {
      await action();
    } catch (error) {
      setMessage(`${failure}：${reason(error)}`);
    } finally {
      endFeedback();
      setBusy(false);
    }
  };
  const changed = () => {
    void refresh().catch(() => {});
    window.dispatchEvent(new Event("devdesk:runtime-options-changed"));
  };

  const start = () => {
    captureFeedback();
    const authorization = reserveAuthorizationWindow();
    setStarting(true);
    void run(async () => {
      try {
        const started = readLogin(await request("claude_code.auth.start"));
        if (!started) throw new Error("授权地址不是 Claude 官方网页");
        setLogin(started);
        setCode("");
        setMessage(
          authorization.open(started.authUrl)
            ? "请在官方网页完成授权，再把网页显示的授权码粘贴到下方"
            : "浏览器未打开新窗口；请点击下方官方授权链接，再粘贴授权码",
        );
        changed();
      } catch (error) {
        authorization.close();
        throw error;
      }
    }, "无法开始登录，可再次点击重试").finally(() => setStarting(false));
  };

  const submit = () => {
    if (!login) return;
    captureFeedback();
    void run(async () => {
      const value = code.trim();
      // One login accepts one code, whatever the verdict.
      setCode("");
      setLogin(undefined);
      setStatus(
        (await request("claude_code.auth.submit", {
          login_id: login.loginId,
          code: value,
        })) as Status,
      );
      setMessage("Claude Code 已登录");
      changed();
    }, "登录没有完成");
  };

  const check = () => {
    captureFeedback();
    void run(async () => {
      const value = await request("claude_code.auth.status");
      setStatus(value as Status);
      // `pending: null` means a login is still being processed.
      if (value.pending === false) setLogin(undefined);
      setMessage(
        value.authenticated
          ? "本地已保存 Claude Code 登录凭据；有效性将在连接时核验"
          : "Claude Code 尚未登录",
      );
    }, "无法核对登录状态");
  };

  const cancel = () => {
    if (!login) return;
    captureFeedback();
    void run(async () => {
      await request("claude_code.auth.cancel", { login_id: login.loginId });
      setLogin(undefined);
      setCode("");
      setMessage("已取消 Claude Code 登录");
    }, "登录取消结果未知，请核对状态");
  };

  const account = [
    status?.account?.email,
    status?.account?.organization,
    status?.account?.subscription_type,
  ].filter(Boolean);
  return (
    <div className="setting-row">
      <div>
        <h3>Claude Code · Claude 订阅登录</h3>
        <p className="muted">
          登录由执行镜像中的官方 Claude Code
          完成，首次登录会先准备执行镜像；登录信息保存在此数据集的独立目录。
        </p>
        <p className="muted">
          {displayText(
            status?.authenticated
              ? `当前账户：${account.join(" · ") || "已登录"}`
              : "尚未登录 Claude 账户",
          )}
        </p>
        <div className="actions">
          <ActionButton disabled={busy} onClick={start}>
            Claude 网页登录
          </ActionButton>
          <ActionButton disabled={busy} onClick={check}>
            检查 Claude 登录状态
          </ActionButton>
          {login && (
            <ActionButton disabled={busy} onClick={cancel}>
              取消 Claude 登录
            </ActionButton>
          )}
        </div>
        {starting && (
          <p role="status">正在准备执行镜像并请求 Claude 官方授权地址…</p>
        )}
        {login && (
          <ActionForm
            onSubmit={(event) => {
              event.preventDefault();
              submit();
            }}
          >
            <p>
              <a href={login.authUrl} target="_blank" rel="noopener noreferrer">
                打开 Claude 官方授权网页
              </a>
              ，完成后粘贴网页显示的授权码。
            </p>
            <label>
              Claude 授权码
              <input
                type="password"
                autoComplete="off"
                value={code}
                required
                disabled={busy}
                onChange={(event) => setCode(event.target.value)}
              />
            </label>
            <ActionButton type="submit" disabled={busy || !code.trim()}>
              提交授权码
            </ActionButton>
          </ActionForm>
        )}
        {message && (
          <p role="status" aria-live="polite">
            {displayText(message)}
          </p>
        )}
      </div>
    </div>
  );
}
