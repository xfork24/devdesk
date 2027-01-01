//! 受管回归逐条执行了哪些用例。名称取自运行器自己的逐条输出，受托方不能另行填写。
use serde_json::{Value, json};

struct Row {
    name: String,
    passed: bool,
    /// 用例的分组。运行器给它打印结果行，但不计入用例数。
    group: bool,
}

/// 去掉末尾的耗时：`名称 (1.25ms)`、`名称 (0.00s)`。
fn untimed(name: &str) -> &str {
    let name = name.trim();
    name.rsplit_once(" (")
        .filter(|(_, time)| {
            time.strip_suffix("ms)")
                .or_else(|| time.strip_suffix("s)"))
                .is_some_and(|number| number.parse::<f64>().is_ok())
        })
        .map_or(name, |(name, _)| name.trim_end())
}

/// Node TAP：`ok 1 - 名称`、`not ok 2 - 名称`。
fn tap(line: &str) -> Option<(&str, bool)> {
    let (rest, passed) = match line.strip_prefix("not ok ") {
        Some(rest) => (rest, false),
        None => (line.strip_prefix("ok ")?, true),
    };
    let (number, name) = rest.split_once(" - ")?;
    number.parse::<u64>().ok()?;
    Some((name.trim(), passed))
}

fn result_line(line: &str) -> Option<(&str, bool)> {
    let text = line.trim();
    for (mark, passed) in [("✔ ", true), ("✖ ", false)] {
        if let Some(name) = text.strip_prefix(mark) {
            return Some((untimed(name), passed));
        }
    }
    for (mark, passed) in [("--- PASS: ", true), ("--- FAIL: ", false)] {
        if let Some(name) = text.strip_prefix(mark) {
            return Some((untimed(name), passed));
        }
    }
    if let Some(row) = tap(text) {
        return Some(row);
    }
    // cargo：`test 路径 ... ok`。unittest：`test_x (模块.类) ... ok`。
    let (name, result) = text.rsplit_once(" ... ")?;
    let passed = match result {
        "ok" => true,
        "FAILED" | "FAIL" | "ERROR" => false,
        _ => return None,
    };
    Some((name.strip_prefix("test ").unwrap_or(name).trim(), passed))
}

fn rows(output: &str) -> Vec<Row> {
    let mut rows: Vec<Row> = Vec::new();
    let mut open: Vec<(usize, String)> = Vec::new();
    for line in output.lines() {
        let indent = line.len() - line.trim_start().len();
        if let Some(name) = line.trim().strip_prefix("▶ ") {
            open.push((indent, name.trim().to_owned()));
        } else if line.trim() == "type: 'suite'" {
            if let Some(last) = rows.last_mut() {
                last.group = true;
            }
        } else if let Some((name, passed)) = result_line(line) {
            let group = open
                .last()
                .is_some_and(|(at, opened)| *at == indent && opened == name);
            if group {
                open.pop();
            }
            rows.push(Row {
                name: name.to_owned(),
                passed,
                group,
            });
        }
    }
    rows
}

/// 回归回执里每条用例的名称和结果，条数须与回执计数一致。运行器没有逐条打印，
/// 或用例自己的输出混进了同样格式的行，都会对不上，这时不列。
pub fn named_tests(receipt: &Value) -> Option<Vec<Value>> {
    let output: String = super::report::output(receipt)?
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|event| event["devdesk_test_report"] == 1 && event["event"] == "diagnostic")
        .filter_map(|event| Some(format!("{}\n", event["diagnostic"]["message"].as_str()?)))
        .collect();
    let counts = &receipt["counts"];
    let (passed, failed) = (counts["passed"].as_u64()?, counts["failed"].as_u64()?);
    let rows = rows(&output);
    let agrees = |kept: &[&Row]| {
        let count = |value: bool| kept.iter().filter(|row| row.passed == value).count() as u64;
        count(true) == passed && count(false) == failed
    };
    let all: Vec<&Row> = rows.iter().collect();
    let leaves: Vec<&Row> = rows.iter().filter(|row| !row.group).collect();
    // 带子用例的用例在有的运行器里也计数，所以两种口径都核对。
    let kept = [leaves, all].into_iter().find(|kept| agrees(kept))?;
    Some(
        kept.into_iter()
            .map(|row| {
                let result = if row.passed { "passed" } else { "failed" };
                json!({"name":row.name,"result":result})
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn receipt(outputs: &[&str], passed: u64) -> Value {
        let mut lines: Vec<String> = outputs
            .iter()
            .map(|message| {
                json!({"devdesk_test_report":1,"event":"diagnostic","source":"test:stdout",
                    "diagnostic":{"message":message}})
                .to_string()
            })
            .collect();
        let counts = json!({"tests":passed,"passed":passed,"failed":0});
        lines.push(json!({"devdesk_test_report":1,"event":"summary","counts":counts}).to_string());
        json!({"execution":{"stdout":lines.join("\n")},"counts":counts})
    }

    fn names(receipt: &Value) -> Vec<String> {
        named_tests(receipt)
            .unwrap()
            .iter()
            .map(|row| {
                assert_eq!(row["result"], "passed");
                row["name"].as_str().unwrap().to_owned()
            })
            .collect()
    }

    #[test]
    fn every_supported_runner_names_the_tests_it_counted() {
        let node = "✔ T1 缺少 input.downtime_date (0.21ms)\n✔ 合成 (静默) 回归 (12ms)\nℹ tests 2\n";
        assert_eq!(
            names(&receipt(&[node], 2)),
            ["T1 缺少 input.downtime_date", "合成 (静默) 回归"]
        );
        let nested = "▶ 日报\n  ✔ T2 空表 (0.1ms)\n  ✔ T3 冲突 (0.1ms)\n✔ 日报 (1.5ms)\n";
        assert_eq!(names(&receipt(&[nested], 2)), ["T2 空表", "T3 冲突"]);
        assert_eq!(
            names(&receipt(&[nested], 3)),
            ["T2 空表", "T3 冲突", "日报"]
        );
        let tap = "TAP version 13\n# Subtest: T1 必填\nok 1 - T1 必填\n  ---\n  type: 'test'\n  ...\nok 2 - 分组\n  ---\n  type: 'suite'\n  ...\n1..2\n";
        assert_eq!(names(&receipt(&[tap], 1)), ["T1 必填"]);
        let cargo = "running 1 test\ntest rules::t1_missing ... ok\n\ntest result: ok. 1 passed; 0 failed\n";
        assert_eq!(names(&receipt(&[cargo], 1)), ["rules::t1_missing"]);
        let go = "=== RUN   TestT1\n--- PASS: TestT1 (0.00s)\nPASS\n";
        assert_eq!(names(&receipt(&[go], 1)), ["TestT1"]);
        let unittest = "test_t1 (rules.Rules.test_t1) ... ok\n\nRan 1 test in 0.001s\n\nOK\n";
        assert_eq!(
            names(&receipt(&[unittest], 1)),
            ["test_t1 (rules.Rules.test_t1)"]
        );
    }

    #[test]
    fn a_list_that_does_not_match_the_counted_tests_is_not_reported() {
        assert!(named_tests(&receipt(&["3 passed in 0.01s\n"], 3)).is_none());
        let forged = "✔ T1 真的 (1ms)\n✔ T2 用例自己打印的\n";
        assert!(named_tests(&receipt(&[forged], 1)).is_none());
        assert!(named_tests(&json!({"counts":{"passed":0,"failed":0}})).is_none());
    }
}
