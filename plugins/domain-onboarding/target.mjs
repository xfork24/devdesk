import {
  createElement as h,
  useState,
  useEffect,
} from "/assets/devdesk-ui.mjs";

const current = { fresh: true };
export function TargetPicker({
  scope,
  request,
  disabled,
  desired,
  update,
  business,
  modify = false,
  edit,
}) {
  const [targets, list] = useState([]);
  const [digest, choose] = useState("");
  const [info, setInfo] = useState();
  const [error, fail] = useState("");
  const [rev, reload] = useState(0);
  useEffect(() => {
    let alive = true;
    request("query.domain.extension_targets", scope, current).then(
      (items) => {
        if (!alive) return;
        list(items);
        const match = items.find((x) => x.active && x.id === desired);
        if (match) choose(match.digest);
      },
      (e) => alive && fail(e.message),
    );
    return () => {
      alive = false;
    };
  }, [rev, scope.project_id, scope.epoch, desired]);
  useEffect(() => {
    if (!digest) return;
    let alive = true;
    request(
      "query.domain.extension_targets",
      { ...scope, target_digest: digest },
      current,
    ).then(
      (item) => {
        if (!alive) return;
        setInfo(item);
        update(item);
      },
      (e) => alive && fail(e.message),
    );
    return () => {
      alive = false;
    };
  }, [digest, rev, scope.project_id, scope.epoch]);
  const clear = (value) => {
    choose(value);
    update(null);
    setInfo(undefined);
    fail("");
  };
  return h(
    "section",
    { className: "intake-stack", "aria-label": "已有包基线" },
    h(
      "div",
      { className: "intake-files-grid" },
      h(
        "label",
        null,
        "已有领域包",
        h(
          "select",
          {
            value: digest,
            required: true,
            disabled,
            onChange: (e) => clear(e.target.value),
          },
          h("option", { value: "" }, "选择已安装的领域包"),
          ...targets.map((x) =>
            h(
              "option",
              { key: x.digest, value: x.digest },
              (x.title ? x.title + " · " : "") +
                x.id +
                " · " +
                x.version +
                " · " +
                (x.active ? "已激活" : "未激活") +
                " · " +
                x.digest.slice(0, 10),
            ),
          ),
        ),
      ),
      h(
        "label",
        null,
        modify ? "修改业务" : "新增业务标识",
        modify
          ? h(
              "select",
              {
                value: business,
                required: true,
                disabled,
                onChange: (e) => edit(e.target.value),
              },
              h("option", { value: "" }, "选择现有业务"),
              ...(info?.businesses ?? []).map((b) =>
                h("option", { key: b.id, value: b.id }, b.title ?? b.id),
              ),
            )
          : h("input", {
              value: business,
              required: true,
              disabled,
              placeholder: "例如 inspection",
              pattern: "[a-z][a-z0-9_\\-]*",
              onChange: (e) => edit(e.target.value),
            }),
      ),
      h(
        "button",
        {
          type: "button",
          disabled,
          onClick: () => {
            clear("");
            reload((x) => x + 1);
          },
        },
        "刷新基线",
      ),
    ),
    error && h("p", { role: "alert" }, error),
    !targets.length &&
      !error &&
      h("p", null, "暂无其他已安装的领域包，可在领域管理中安装后刷新。"),
    digest &&
      !info &&
      !error &&
      h("p", { role: "status" }, "正在读取原包目录…"),
    info &&
      h(
        "div",
        null,
        h(
          "p",
          null,
          "可查看并申请扩展。发布需另行授权。原包 SHA-256 ",
          h("code", { style: { overflowWrap: "anywhere" } }, info.digest),
        ),
        h(
          "p",
          null,
          "已有业务　",
          info.businesses.map((x) => x.label + " (" + x.id + ")").join("、") ||
            "旧版首页，保留原有入口与数据",
        ),
        h(
          "p",
          null,
          "可用流程　",
          info.catalog
            .filter((x) => x.type === "workflow")
            .map((x) => x.name + " (" + x.id + ")")
            .join("、") || "暂无工作流定义",
        ),
        h(
          "details",
          null,
          h("summary", null, "可复用的岗位、能力及目录"),
          ...info.catalog.map((x) =>
            h("p", { key: x.id }, x.type + " · " + x.name + " · " + x.id),
          ),
        ),
        !info.active &&
          h(
            "p",
            { role: "alert" },
            "所选版本未激活。可先访谈，正式签署前请切换到有效基线。",
          ),
        info.source
          ? h(
              "p",
              null,
              "原软件项目 ",
              info.source.engineering,
              " · ",
              info.source.repository,
              " / ",
              info.source.package_path,
              " @ ",
              info.source.commit,
            )
          : h(
              "p",
              { role: "alert" },
              "未取得可信源码来源，可先访谈。请原包工程负责人补充仓库、相对路径、基线提交与原软件项目，重新签名并激活后再确认。暂不能生成或委托。",
            ),
        info.source?.blueprint
          ? h(
              "details",
              null,
              h("summary", null, "原签署定义 · ", info.source.confirmation),
              h(
                "pre",
                { style: { whiteSpace: "pre-wrap" } },
                JSON.stringify(info.source.blueprint, null, 2),
              ),
            )
          : h(
              "p",
              null,
              "尚无原签署定义。分析师将根据现有目录和获准材料还原旧业务，推断项需确认。",
            ),
        h(
          "p",
          null,
          "请补充新业务的触发条件、与原业务如何交接、可共享的数据和必须隔离的步骤。",
        ),
      ),
  );
}
export function ExpansionReview({ extension: x, baseline }) {
  const old = new Map(
    (baseline?.source?.blueprint?.items ?? []).map((row) => [
      row.id,
      row.title,
    ]),
  );
  return h(
    "section",
    { style: { overflowWrap: "anywhere" } },
    h("h4", null, "新增业务 · ", x.business),
    h("p", null, x.domain, " · ", x.version, " · ", x.digest),
    h(
      "p",
      null,
      "原项目 ",
      x.engineering,
      " · ",
      x.repository,
      " / ",
      x.package_path,
      " @ ",
      x.commit,
    ),
    ...Object.entries({
      workflows: "入口流程",
      retained: "沿用定义",
      added: "新增定义",
      changed: "修改定义",
      regression: "旧业务回归",
      conflicts: "待解决冲突",
    }).map(([key, name]) =>
      h(
        "p",
        { key },
        name,
        "　",
        (x[key] ?? [])
          .map((id) => (old.has(id) ? id + " · " + old.get(id) : id))
          .join("、") || "无",
      ),
    ),
    h("p", null, "共享范围　", x.sharing),
  );
}
