"""A case (what is asked for) and a run (one execution of it, with its own data, port and samples)."""
import importlib.util
import json
import random
import re
import subprocess
from dataclasses import asdict, dataclass, field, replace
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
RUNS = ROOT / "data-acceptance"  # git ignores /data*/
DRIVERS = ("manual", "rust", "agent-workflow", "agent-auto")
PLACEHOLDER = re.compile(r"\{\{([a-z0-9_.]+)\}\}")


@dataclass(frozen=True)
class Run:
    name: str
    case: str
    port: int
    approval_mode: str
    repository: str
    actor_id: int
    seed: int
    commit: str
    projects: dict = field(default_factory=dict)
    request_id: str = ""
    submitted_ms: int = 0
    planned_restarts: int = 0
    harness: str = ""  # empty: the factory bindings
    model: str = ""
    dataset: str = ""  # a data folder outside the run, e.g. ./data
    driver: str = "agent-auto"  # who moves the onboarding workflow; the delegated team keeps its own manager
    previous: str = ""  # the request whose package this run changes or extends

    @property
    def home(self):
        return RUNS / self.name

    @property
    def data(self):
        return Path(self.dataset) if self.dataset else self.home / "data"

    @property
    def toolchains(self):
        return self.home / "toolchains"

    @property
    def record(self):
        return self.home / "run.jsonl"

    def save(self):
        (self.home / "run.json").write_text(json.dumps(asdict(self), ensure_ascii=False, indent=2) + "\n")
        return self

    def updated(self, **changes):
        return replace(self, **changes).save()


def load(name):
    path = RUNS / name / "run.json"
    if not path.exists():
        raise SystemExit(f"没有名为 {name} 的运行，请先执行 prepare")
    return Run(**json.loads(path.read_text()))


def head():
    return subprocess.run(["git", "rev-parse", "HEAD"], cwd=ROOT, capture_output=True, text=True, check=True).stdout.strip()


def case_path(case):
    path = HERE / "cases" / case
    if not (path / "case.json").exists():
        known = ", ".join(sorted(p.parent.name for p in (HERE / "cases").glob("*/case.json")))
        raise SystemExit(f"没有用例 {case}，现有：{known}")
    return path


def settings(case):
    return json.loads((case_path(case) / "case.json").read_text())


def samples_module(case):
    spec = importlib.util.spec_from_file_location(f"samples_{case}", case_path(case) / "samples.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def render(template, values):
    """Fill {{name}} and refuse a template that names something the samples do not have."""
    missing = sorted(set(PLACEHOLDER.findall(template)) - values.keys())
    if missing:
        raise ValueError(f"申请模板引用了没有的取值：{', '.join(missing)}")
    return PLACEHOLDER.sub(lambda match: values[match.group(1)], template)


def materials(case, seed, target):
    """Draw this run's sheets and write the request that states what they must read as."""
    module = samples_module(case)
    sheets = module.sheets(random.Random(seed))
    target.mkdir(parents=True, exist_ok=True)
    for name, sheet in sheets.items():
        module.draw(target / name, sheet)
    text = render((case_path(case) / "request.md").read_text(), module.expectations(sheets))
    (target / "request.md").write_text(text)
    return list(sheets), text


def publication_policy(repository, actor_id, kept=None):
    """The targets of this run's repository, next to those a Host already has for others."""
    local = {"mode": "local_unprotected"}
    others = [target for target in (kept or {}).get("targets", []) if target["repository"].lower() != repository.lower()]
    return {"targets": [*others, *({"repository": repository, "branch": branch, "actor_id": actor_id, "policy": local}
                                   for branch in ("main", "devdesk/features/*"))]}
