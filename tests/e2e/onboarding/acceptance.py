#!/usr/bin/env python3
"""End-to-end acceptance of one onboarding, from the request to the hand-over, with real models.

    prepare RUN                                         draw samples, create an empty run
    host RUN                                            start its Host in the foreground
    setup RUN      projects, factory configuration, images, authorizations
    submit RUN     hand in the request and show what the preflight misses
    watch RUN      record until the request ends (read-only, may be restarted)
    verdict RUN    judge the recording; exit status 0 only when no standard is missed
    save RUN NAME / restore NAME RUN                    keep and reopen a point of a stopped run

Nothing starts and no model is called before `host` and `submit`.
"""
import argparse
import json
import random
import shutil
import subprocess
import sys
import time
from dataclasses import replace
from pathlib import Path

import legibility
import publisher
import relocate
import scenario
import verdict
from scenario import RUNS, Run

ATTEMPTS = 10
FACTORY = "factory"
BASELINE = scenario.HERE / "recordings/silent-1.jsonl"


def prepare(args):
    settings = scenario.settings(args.case)
    fixed = args.seed is not None
    repository = args.repository or publisher.next_repository(settings["repository"], publisher.owner())
    factory = args.harness == args.model == FACTORY
    if FACTORY in (args.harness, args.model) and not factory:
        raise SystemExit(f"--harness 和 --model 要么都是 {FACTORY}，要么都指定")
    run = Run(name=args.run, case=args.case, port=args.port, approval_mode=args.approval, repository=repository,
              actor_id=args.actor_id or publisher.account_id(repository.split("/")[0]), seed=args.seed if fixed else random.SystemRandom().randrange(1 << 32),
              commit=scenario.head(), planned_restarts=args.planned_restarts, harness="" if factory else args.harness, model="" if factory else args.model,
              dataset=str(Path(args.data).resolve()) if args.data else "")
    if run.home.exists():
        raise SystemExit(f"{run.home} 已存在。每次验收都用新的名字")
    if run.data.exists():
        raise SystemExit(f"{run.data} 已存在。验收只在全新的数据目录上开始")
    names, _ = scenario.materials(run.case, run.seed, run.home / "inputs")
    for _ in range(0 if args.skip_ocr_check else ATTEMPTS):
        wrong = legibility.misread(run.case, run.seed, run.home / "inputs")
        if not wrong:
            break
        print("本机识别读错，" + ("样例按指定的种子保留：" if fixed else "换一组取值：") + "、".join(wrong))
        if fixed:
            break
        run = replace(run, seed=run.seed + 1)
        scenario.materials(run.case, run.seed, run.home / "inputs")
    else:
        if not args.skip_ocr_check:
            shutil.rmtree(run.home)
            raise SystemExit(f"连续 {ATTEMPTS} 组样例都读不全，先检查本机识别引擎")
    if sorted(names) != sorted(settings["files"]):
        raise SystemExit("用例声明的文件与生成的样例不一致")
    run.save()
    publisher.reserve(run.repository)
    print(f"已准备 {run.home}\n数据 {run.data}，仓库 {run.repository}，{f'{run.harness} + {run.model}' if run.harness else '出厂绑定'}\n下一步在另一个终端执行：python3 {sys.argv[0]} host {run.name}")


def host(args):
    from host import command
    line, env = command(scenario.load(args.run))
    return subprocess.run(line, cwd=scenario.ROOT, env=env, check=False).returncode


def setup(args):
    import operate
    operate.setup(scenario.load(args.run))


def submit(args):
    import operate
    operate.preflight(operate.submit(scenario.load(args.run)))


def watch(args):
    import record
    record.watch(scenario.load(args.run))


def judged(path, mode, planned):
    recording = verdict.rows(path)
    return verdict.judge(recording, mode, planned), recording


def show(args):
    run = scenario.load(args.run)
    result, recording = judged(run.record, run.approval_mode, run.planned_restarts)
    text = verdict.report(result, recording, judged(BASELINE, "silent", 0)[0])
    (run.home / "report.md").write_text(text)
    (run.home / "verdict.json").write_text(json.dumps(result, ensure_ascii=False, indent=2) + "\n")
    print(text)
    return 0 if result["passed"] else 1


def copy(source, target):
    """Copy-on-write where the file system has it; a data set is several hundred megabytes."""
    if target.exists():
        raise SystemExit(f"{target} 已存在")
    target.parent.mkdir(parents=True, exist_ok=True)
    if sys.platform == "darwin" and subprocess.run(["cp", "-cR", str(source), str(target)], check=False).returncode == 0:
        return
    shutil.copytree(source, target, symlinks=True, dirs_exist_ok=True)


def save(args):
    from host import listener
    run = scenario.load(args.run)
    if listener(run.port):
        raise SystemExit("Host 还在运行。先排空：./scripts/dev/dev.sh --drain --port " + str(run.port))
    point = RUNS / "checkpoints" / args.name
    copy(run.home, point)
    if run.dataset:
        copy(run.data, point / "data")
    print(f"已保存 {args.name}。数据含本机登录信息，只能留在本机")


def restore(args):
    source = RUNS / "checkpoints" / args.name
    if not source.exists():
        raise SystemExit(f"没有续跑点 {args.name}")
    copy(source, RUNS / args.run)
    relocate.relocate(RUNS / args.run / "data")
    run = scenario.load(args.run).updated(name=args.run, submitted_ms=int(time.time() * 1000), dataset="", **({"port": args.port} if args.port else {}))
    run.record.unlink(missing_ok=True)
    print(f"已恢复到 {run.home}，端口 {run.port}")


def parser():
    top = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = top.add_subparsers(required=True)

    def add(name, action, *positional):
        sub = commands.add_parser(name)
        for item in positional:
            sub.add_argument(item)
        sub.set_defaults(action=action)
        return sub

    new = add("prepare", prepare, "run")
    new.add_argument("--repository", help="OWNER/NAME，还不存在的新仓库，平台会创建为私有。省略时取用例仓库名的下一个编号，如 equipment-inspectionN")
    new.add_argument("--actor-id", type=int, help="发布账号在 GitHub 上的数字编号，省略时按仓库所有者查询")
    new.add_argument("--case", default="equipment_inspection")
    new.add_argument("--approval", choices=("silent", "interactive"), default="silent")
    new.add_argument("--port", type=int, default=4392)
    new.add_argument("--data", help="数据目录，例如 ./data，必须还不存在。省略时为 data-acceptance/RUN/data")
    new.add_argument("--seed", type=int, help="省略时随机，每轮留验答案都不同")
    new.add_argument("--skip-ocr-check", action="store_true", help="不用本机识别引擎试读样例")
    new.add_argument("--planned-restarts", type=int, default=0, help="计划内的重新部署次数，不计入自主性")
    new.add_argument("--harness", default="pi", help=f"所有岗位使用的执行环境，默认 pi。{FACTORY} 表示出厂绑定")
    new.add_argument("--model", default="glm-5-3-flash", help=f"所有岗位使用的模型，默认 glm-5-3-flash。{FACTORY} 表示出厂绑定")
    for name, action in (("host", host), ("setup", setup), ("submit", submit), ("watch", watch), ("verdict", show)):
        add(name, action, "run")
    add("save", save, "run", "name")
    add("restore", restore, "name", "run").add_argument("--port", type=int)
    return top


def main(argv=None):
    args = parser().parse_args(argv)
    return args.action(args) or 0


if __name__ == "__main__":
    sys.exit(main())
