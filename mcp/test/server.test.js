// The built server over stdio, on the README's example document.

import assert from "node:assert/strict";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { after, beforeEach, test } from "node:test";
import { fileURLToPath } from "node:url";

import { Client } from "@modelcontextprotocol/client";
import { StdioClientTransport } from "@modelcontextprotocol/client/stdio";

const at = (p) => fileURLToPath(new URL(p, import.meta.url));
const PLAN = at("../../docs/examples/plan.hwpx");

const client = new Client({ name: "test", version: "1.0.0" });
const transport = new StdioClientTransport({ command: process.execPath, args: [at("../dist/index.js")] });
await client.connect(transport);

const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "hwpx-edit-")));
after(async () => {
  await client.close();
  fs.rmSync(root, { recursive: true });
});

let dir, plan;
beforeEach(() => {
  dir = fs.mkdtempSync(path.join(root, "문서-"));
  plan = path.join(dir, "계획서.hwpx");
  fs.copyFileSync(PLAN, plan);
});

/** The answer's text; `fails` says which outcome is expected. */
async function call(name, args, fails = false) {
  const r = await client.callTool({ name, arguments: args });
  const text = r.content.map((c) => c.text).join("\n");
  assert.equal(r.isError ?? false, fails, text);
  return text;
}

async function open(file = plan) {
  return /^문서 (d\d+):/.exec(await call("open_document", { path: file }))[1];
}

const EDITS = [
  { op: "replace", id: "s0-p7", old: "30분", new: "60분" },
  { op: "insert", after: "s0-p5", text: "- 새 항목" },
  { op: "delete", id: "s0-p19", old: "난방 에너지" },
];

test("offers its tools and says how to use them", async () => {
  const { tools } = await client.listTools();
  assert.deepEqual(
    tools.map((t) => t.name).sort(),
    ["close_document", "edit_document", "list_changes", "open_document", "outline_document", "read_document", "save_document", "search_document"],
  );
  assert.match(client.getInstructions(), /open_document/);
  const readOnly = tools.filter((t) => t.annotations.readOnlyHint).map((t) => t.name);
  assert.ok(!readOnly.includes("edit_document") && !readOnly.includes("save_document"));
});

test("reads, finds, edits and saves", async () => {
  const before = fs.readFileSync(plan);
  const opened = await call("open_document", { path: plan });
  assert.match(opened, /\[s0-p11\] 3\. 성능 목표/);
  const doc = /^문서 (d\d+):/.exec(opened)[1];
  assert.match(await call("read_document", { doc, page: 2 }), /\[s0-p13\] 4\. 추진 일정/);
  assert.match(await call("search_document", { doc, query: "예측 오차" }), /\[s0-p12-c0-r2c1.*\] \(1쪽\) 온도 예측 오차/);
  assert.match(await call("search_document", { doc, query: "없는 글" }), /찾지 못했습니다/);

  const report = await call("edit_document", { doc, edits: [...EDITS, { op: "replace", id: "s0-p4", old: "없는 글", new: "" }] });
  assert.match(report, /^편집 4개 중 3개 적용, 1개 제외/);
  assert.match(report, /적용 1번째 \[s0-p7\] ○ 온실 내부 온도를 60분 앞서/);
  assert.match(report, /적용 3번째 \[s0-p19\] \(지움\)/);
  assert.match(report, /제외 4번째 \[s0-p4\] .*\n  지금 글: ./);
  const changes = await call("list_changes", { doc });
  assert.match(changes, /^바뀐 곳 3개/);
  assert.match(changes, /넣음 \[new-1\]\n  후: - 새 항목/);

  const saved = await call("save_document", { doc });
  const file = path.join(dir, "계획서_수정.hwpx");
  assert.ok(saved.startsWith(`저장했습니다: ${file}\n고침 1, 넣음 1, 지움 1 (바뀐 글에 색 표시)\n검사: 다시 열어 보니`), saved);
  assert.deepEqual(fs.readFileSync(plan), before);
  assert.deepEqual(fs.readdirSync(dir).sort(), ["계획서.hwpx", "계획서_수정.hwpx"].sort());

  const again = await open(file);
  const text = await call("read_document", { doc: again });
  assert.match(text, /60분 앞서/);
  assert.match(text, /- 새 항목/);
  assert.doesNotMatch(text, /난방 에너지/);
});

test("puts rows into tables and takes them out", async () => {
  const doc = await open();
  const report = await call("edit_document", {
    doc,
    edits: [
      { op: "insert_row", after: "s0-p16-c0-r3", cells: ["위탁연구비", "10,000", "12,000", "22,000"] },
      { op: "delete_row", id: "s0-p16-c0-r2", old: "연구시설" },
      { op: "insert_row", after: "s0-p14-c0-r5" },
      { op: "insert_row", after: "s0-p12-c0-r4", cells: ["4"] },
    ],
  });
  assert.match(report, /적용 1번째 \[s0-p16-c0-n1\] n1c1: 위탁연구비 \| n1c2: 10,000/);
  assert.match(report, /적용 2번째 \[s0-p16-c0-r2\] \(지움\)/);
  assert.match(report, /\n  참고: .*배경/);
  assert.match(report, /제외 4번째 .*채울 칸은 5개/);
  const changes = await call("list_changes", { doc });
  assert.match(changes, /행 넣음 \[s0-p16-c0-n1\]\n  후: 위탁연구비 \| 10,000/);
  assert.match(changes, /행 지움 \[s0-p16-c0-r2\]\n  전: 연구시설·장비비 \| 62,000/);
  const saved = await call("save_document", { doc });
  assert.match(saved, /\n고침 0, 넣음 0, 지움 0, 표의 행 넣음 2, 행 지움 1 \(바뀐/);
  const again = await open(path.join(dir, "계획서_수정.hwpx"));
  assert.match(await call("read_document", { doc: again }), /r2c1: 연구활동비.*\nr3c1: 위탁연구비 \|.*\nr4c0\(1×2\): 간접비/);
});

test("reads in parts", async () => {
  const doc = await open();
  const whole = await call("read_document", { doc });
  assert.doesNotMatch(whole, /더 있습니다/);
  let from;
  const parts = [];
  do {
    const part = await call("read_document", { doc, limit: 400, from });
    from = /from="([^"]+)"/.exec(part)?.[1];
    parts.push(part);
  } while (from && parts.length < 99);
  assert.ok(parts.length > 3);
  assert.match(parts.at(-1), new RegExp(whole.trim().split("\n").at(-1).slice(0, 10).replace(/[[\]()]/g, "\\$&")));
});

test("writes over no file unasked", async () => {
  const doc = await open();
  await call("edit_document", { doc, edits: EDITS });
  const other = path.join(dir, "다른 문서.hwpx");
  fs.writeFileSync(other, "남의 파일");
  for (const file of [other, plan]) {
    assert.match(await call("save_document", { doc, path: file }, true), /이미 있는 파일입니다/);
  }
  assert.equal(fs.readFileSync(other, "utf8"), "남의 파일");
  assert.match(await call("save_document", { doc, path: path.join(dir, "a.hwp") }, true), /\.hwpx로만/);
  assert.match(await call("save_document", { doc, path: path.join(dir, "없음", "a.hwpx") }, true), /폴더가 없습니다/);

  // Its own file it may write again, until someone else changes it.
  const file = path.join(dir, "계획서_수정.hwpx");
  await call("save_document", { doc });
  const marked = fs.readFileSync(file);
  assert.match(await call("save_document", { doc, mark_changes: false }), /지움 1\n/);
  assert.notDeepEqual(fs.readFileSync(file), marked);
  fs.appendFileSync(file, " ");
  assert.ok((await call("save_document", { doc })).includes("계획서_수정2.hwpx"));

  // The source only when told to, and not if it changed meanwhile.
  assert.match(await call("save_document", { doc, path: plan, overwrite: true }), /^저장했습니다/);
  await call("save_document", { doc, path: plan, overwrite: true });
  fs.appendFileSync(plan, " ");
  assert.match(await call("save_document", { doc, path: plan, overwrite: true }, true), /다른 곳에서 원본이 바뀌었습니다/);
});

test("keeps edits that were not saved", async () => {
  const doc = await open();
  await call("edit_document", { doc, edits: EDITS });
  const again = await call("open_document", { path: plan });
  assert.ok(again.startsWith(`문서 ${doc}:`) && again.includes("지금까지 고친 곳: 3"), again);
  assert.match(await call("close_document", { doc }, true), /저장하지 않은 편집/);
  await call("close_document", { doc, discard: true });
  assert.match(await call("read_document", { doc }, true), /문서 d\d+이\(가\) 없습니다/);
  const fresh = await open();
  assert.notEqual(fresh, doc);
  await call("close_document", { doc: fresh });
});

test("says what is wrong", async () => {
  assert.match(await call("open_document", { path: path.join(dir, "없음.hwpx") }, true), /파일이 없습니다/);
  assert.match(await call("open_document", { path: at("server.test.js") }, true), /\.hwp와 \.hwpx/);
  const broken = path.join(dir, "깨짐.hwpx");
  for (const bytes of [Buffer.alloc(0), Buffer.from("PK\x03\x04 nothing"), fs.readFileSync(PLAN).subarray(0, 5000)]) {
    fs.writeFileSync(broken, bytes);
    assert.match(await call("open_document", { path: broken }, true), /파일을 열지 못했습니다/);
  }
  const doc = await open();
  const report = await call("edit_document", { doc, edits: [{ op: "replace", id: "s0-p7", old: "30분", nwe: "60분" }] }, true);
  assert.match(report, /^편집 1개 중 0개 적용, 1개 제외\n제외 1번째 \[s0-p7\] .*nwe/);
  assert.match(await call("read_document", { doc, page: 99 }, true), /99/);
  assert.match(await call("list_changes", { doc }), /바뀐 곳이 없습니다/);
});
