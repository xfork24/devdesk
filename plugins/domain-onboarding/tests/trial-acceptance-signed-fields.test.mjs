import assert from "node:assert/strict";
import test from "node:test";
import {
  obRead,
  signedItem,
  candidate,
  report,
  opinion,
  adjudicate,
  itemOf,
  MATRIX_ITEM,
  matrixBase,
  matrixTrace,
  matrixRead,
  matrixIsolation,
  matrixFirstOrder,
  matrixRecord,
  assertMatrixControl,
  clauseShapes,
  fieldInput,
  assertFieldControl,
  r5Trajectory,
  r5Isolation,
  sourceScopeInput,
  signedFieldMismatches,
  signedFieldInput,
  expectR5Gap,
  directLockInput,
} from "./support/trial-acceptance.mjs";

for (const [obligation, mismatches] of signedFieldMismatches) {
  const mixed = obligation === matrixFirstOrder;
  for (const [field, value] of Object.entries(mismatches)) {
    test(`R5-signed-field ${obligation.type} ${field}`, () => {
      const { input, item, submitted } = signedFieldInput(obligation);
      submitted[field] = value;
      expectR5Gap(adjudicate(input), item, obligation, new RegExp(field));
    });
  }
  test(`R5-signed-field ${obligation.type} id`, () => {
    const { input, item, submitted } = signedFieldInput(obligation);
    submitted.id = "different-obligation-id";
    expectR5Gap(adjudicate(input), item, obligation, /草稿|义务|引用/);
  });
  for (const echo of [false, true]) {
    test(`R5-unregistered ${obligation.type} ${echo ? "echoed" : "omitted"}`, () => {
      const { input, item, signed, submitted } = signedFieldInput(obligation);
      signed.unregistered_condition = "signed-object";
      if (echo) submitted.unregistered_condition = signed.unregistered_condition;
      expectR5Gap(adjudicate(input), item, obligation,
        /unregistered_condition.*(?:核对办法|核验办法|未登记|不支持|未知)|(?:核对办法|核验办法|未登记|不支持|未知).*unregistered_condition/);
    });
  }
  test(`R5-signed-field ${obligation.type} matching control`, () => {
    const { input, signed, submitted } = signedFieldInput(obligation);
    Object.assign(submitted, structuredClone(signed));
    assertFieldControl(input, mixed);
  });
}

for (const obligation of [r5Isolation, r5Trajectory]) {
  for (const mixed of clauseShapes) {
    const context = mixed ? "mixed" : "single";
    test(`R5-source-scope ${obligation.type} ${context} exact`, () => {
      assertFieldControl(sourceScopeInput(obligation, mixed), mixed);
    });
    test(`R5-source-scope ${obligation.type} ${context} unsigned originals`, () => {
      const fixture = obligation === r5Isolation ? matrixIsolation : matrixTrace;
      assertFieldControl(fieldInput(fixture, mixed), mixed);
    });
    for (const [variant, source] of [
      ["missing", undefined],
      ["wrong", "unrelated-original"],
      ["duplicate", obligation.source_ids[0]],
    ]) {
      test(`R5-source-scope ${obligation.type} ${context} ${variant}`, () => {
        const input = sourceScopeInput(obligation, mixed);
        const [item] = input.candidate.evidence.open;
        const credentials = input.report.opinions[0].obligations[0].credentials;
        const record = matrixRecord(input, credentials.at(-1));
        const expected = record.source_id;
        if (source === undefined) delete record.source_id;
        else record.source_id = source;
        const where = new RegExp(`${expected}|${source ?? record.id}`);
        expectR5Gap(adjudicate(input), item, obligation,
          new RegExp(`(?=.*(?:${where.source}))(?=.*(?:原件|source_id|重复))`));
      });
    }
    test(`R5-source-scope ${obligation.type} ${context} extra`, () => {
      const input = sourceScopeInput(obligation, mixed);
      const [item] = input.candidate.evidence.open;
      const credentials = input.report.opinions[0].obligations[0].credentials;
      const extra = {
        ...matrixRecord(input, credentials.at(-1)),
        id: "ev-extra-original", source_id: "unsigned-original",
      };
      if (obligation === r5Trajectory) extra.sequence += 1;
      input.candidate.trial.records.push(extra);
      credentials.push(extra.id);
      expectR5Gap(adjudicate(input), item, obligation, /(?=.*(?:unsigned-original|ev-extra-original))(?=.*(?:原件|source_id))/);
    });
  }
}

for (const [variant, file, evidence] of [
  ["extra", "unsigned-original", /unsigned-original/],
  ["duplicate", "orig-2", /(?=.*orig-2)(?=.*(?:重复|唯一))/],
]) {
  test(`R5-source-scope pre_change_baseline ${variant}`, () => {
    const input = sourceScopeInput(matrixBase);
    matrixRecord(input, "ev-base-1").files.push({ id: file });
    expectR5Gap(adjudicate(input), input.candidate.evidence.open[0], matrixBase, evidence);
  });
}

test("R5-direct-lock readback only accepts its cited original locks", (t) => {
  const result = adjudicate(directLockInput());
  t.diagnostic(JSON.stringify(itemOf(result, MATRIX_ITEM) ?? null));
  assertMatrixControl(result, false);
});

test("R5-direct-lock rejects a repeated original within the cited record", () => {
  const input = directLockInput();
  const lock = matrixRecord(input, "ev-base-1");
  lock.files.push({ id: "orig-2" });
  expectR5Gap(adjudicate(input), input.candidate.evidence.open[0], matrixRead,
    /(?=.*orig-2)(?=.*(?:重复|唯一))/);
});

for (const [field, value, evidence] of [
  ["obligation_id", "different-readback", /业务核验项|关联|obligation_id/],
  ["project", "different-project", /项目|project/],
  ["candidate", "different-candidate", /候选|candidate/],
  ["environment", "different-environment", /环境|environment/],
  ["timing", "pre_launch", /时点|改码前|timing/],
  ["source", "derived", /来源|原始|source/],
  ["result", "failed", /结果|通过|result/],
  ["files", [{ id: "orig-1" }], /orig-2/],
]) {
  test(`R5-direct-lock rejects ${field}`, () => {
    const input = directLockInput(true);
    matrixRecord(input, "ev-base-1")[field] = value;
    const where = field === "files" ? evidence : new RegExp(`(?=.*ev-base-1)(?=.*(?:${evidence.source}))`);
    expectR5Gap(adjudicate(input), input.candidate.evidence.open[0], matrixRead, where);
  });
}

test("R5-direct-lock retest succeeds only after adding the valid reference", () => {
  const input = directLockInput();
  const [item] = input.candidate.evidence.open;
  const credentials = input.report.opinions[0].obligations[0].credentials;
  const lockId = credentials.pop();
  const before = adjudicate(input);
  credentials.push(lockId);
  const after = adjudicate(input);
  expectR5Gap(before, item, matrixRead, /(?=.*orig-2)(?=.*(?:锁定|原件))/);
  assertMatrixControl(after, false);
});

test("R5-direct-lock cited locks do not stand in for missing readbacks", () => {
  const input = directLockInput();
  input.report.opinions[0].obligations[0].credentials.splice(0, 2);
  expectR5Gap(adjudicate(input), input.candidate.evidence.open[0], matrixRead, /(?=.*orig-2)(?=.*回读)/);
});

test("R5-direct-lock rejects a duplicate lock through the separate baseline obligation", () => {
  const input = fieldInput(matrixRead, false);
  const [item] = input.candidate.evidence.open;
  const separateLock = matrixRecord(input, "ev-base-1");
  const direct = {
    ...structuredClone(separateLock), id: "ev-direct-lock", obligation_id: matrixRead.id,
    files: matrixRead.source_ids.map((id) => ({ id })),
  };
  input.candidate.trial.records.push(direct);
  input.report.opinions[0].obligations[0].credentials.push(direct.id);
  const result = adjudicate(input);
  const rejected = itemOf(result, item.id)?.verdict === "failed" ? item : input.candidate.evidence.open.at(-1);
  const obligation = rejected === item ? matrixRead : matrixBase;
  expectR5Gap(result, rejected, obligation, /(?=.*orig-[12])(?=.*(?:重复|唯一))/);
});

test("R5-direct-lock cannot support another readback obligation", () => {
  const input = directLockInput();
  const second = obRead("audit-second-read", ["orig-2"], ["ev-second-read"]);
  const secondItem = signedItem({ id: "SECOND-READ", text: "复核另一处历史文件取件。" }, second);
  input.candidate.evidence.open.push(secondItem);
  input.report.opinions.push(opinion(secondItem.id, "passed", [second]));
  input.candidate.trial.records.push({
    ...matrixRecord(input, "ev-read-2"), id: "ev-second-read", obligation_id: second.id,
  });
  const result = adjudicate(input);
  expectR5Gap(result, secondItem, second, /(?=.*orig-2)(?=.*(?:锁定|原件))/);
  assert.equal(itemOf(result, MATRIX_ITEM)?.verdict, "passed");
});

test("R5-source-scope mixed isolation defers first order after correcting the source", () => {
  const input = sourceScopeInput(r5Isolation, true);
  const [item] = input.candidate.evidence.open;
  const record = matrixRecord(input, "ev-isolation-access");
  const signedSource = record.source_id;
  record.source_id = "unrelated-original";
  const before = adjudicate(input);
  record.source_id = signedSource;
  const after = adjudicate(input);
  expectR5Gap(before, item, r5Isolation, /(?=.*(?:archive-access-log|unrelated-original))(?=.*(?:原件|source_id))/);
  assertMatrixControl(after, true);
});
