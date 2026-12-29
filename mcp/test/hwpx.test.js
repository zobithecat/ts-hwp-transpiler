// The command as the skill's ZIP carries it, away from node_modules.

import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { after, test } from "node:test";
import { fileURLToPath } from "node:url";

const at = (p) => fileURLToPath(new URL(p, import.meta.url));
const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "hwpx-skill-test-")));
after(() => fs.rmSync(root, { recursive: true }));

execFileSync(process.execPath, [at("../skill/build.mjs")]);
execFileSync("unzip", ["-q", at("../hwpx-edit-skill.zip"), "-d", root]);
const command = path.join(root, "hwpx-edit/engine/dist/hwpx.js");
const plan = path.join(root, "계획서.hwpx");
fs.copyFileSync(at("../../docs/examples/plan.hwpx"), plan);

/** The run's text; `fails` says which outcome is expected. */
function run(args, fails = false, input = "") {
  const r = spawnSync(process.execPath, [command, ...args], {
    cwd: root,
    input,
    encoding: "utf8",
    env: { ...process.env, TMPDIR: root },
  });
  assert.equal(r.status, fails ? 1 : 0, r.stdout + r.stderr);
  return r.stdout + r.stderr;
}

const id = (what) => run(["search", plan, what]).match(/^\[(.+?)\]/)[1];

test("edits pile up over runs, and the source stays", () => {
  const before = fs.readFileSync(plan);
  assert.match(run(["open", plan]), /지금까지 고친 곳: 0[\s\S]*연구비/);
  const row = id("연구활동비").replace(/c\d+(-p\d+)?$/, "");
  const edits = [{ op: "insert_row", after: row, cells: ["위탁연구비", "10,000", "12,000", "22,000"] }];
  assert.match(run(["edit", plan, "-"], false, JSON.stringify(edits)), /편집 1개 중 1개 적용/);
  fs.writeFileSync(path.join(root, "e.json"), JSON.stringify([{ op: "replace", id: id("22,000"), old: "22,000", new: "22,001" }]));
  assert.match(run(["edit", plan, "e.json"]), /1개 적용/);
  assert.match(run(["changes", plan]), /바뀐 곳 1개[\s\S]*위탁연구비[\s\S]*22,001/);

  const out = path.join(root, "끝.hwpx");
  assert.match(run(["save", plan, "--out", out, "--plain"]), /저장했습니다[\s\S]*모두 맞습니다/);
  assert.match(run(["search", out, "위탁연구비", "없는 글"]), /## 위탁연구비\n\[[\s\S]*## 없는 글\n.*찾지 못했습니다/);
  assert.deepEqual(fs.readFileSync(plan), before);

  // A file of its own may be written again; the default name too.
  run(["save", plan, "--out", out]);
  assert.match(run(["save", plan]), /계획서_수정\.hwpx/);
  assert.match(run(["save", plan]), /계획서_수정\.hwpx/);

  run(["reset", plan]);
  assert.equal(run(["changes", plan]).trim(), "바뀐 곳이 없습니다.");
  assert.match(run(["save", plan, "--out", out], true), /이미 있는 파일입니다/);
});

test("a colour is put on and the text stays", () => {
  const color = [{ op: "color", id: id("연구활동비").replace(/c\d+(-p\d+)?$/, ""), color: "#FF0000" }];
  assert.match(run(["edit", plan, "-"], false, JSON.stringify(color)), /색 #FF0000: 연구활동비 \| 42,000[\s\S]*문단 4개/);
  assert.match(run(["changes", plan]), /바뀐 곳 4개\n색 \[.+\] #FF0000: 연구활동비\n색/);
  const out = path.join(root, "색.hwpx");
  assert.match(run(["save", plan, "--out", out, "--plain"]), /고침 0, 넣음 0, 지움 0, 색 바꿈 4\n[\s\S]*모두 맞습니다/);
  run(["reset", plan]);
});

test("what can't be done is told, and kept out", () => {
  const wrong = [{ op: "replace", id: "s0-p0", old: "없는 글", new: "x" }];
  assert.match(run(["edit", plan, "-"], true, JSON.stringify(wrong)), /1개 제외/);
  assert.match(run(["edit", plan, "-"], true, "[1, null]"), /2개 제외|편집/);
  assert.match(run(["edit", plan, "-"], true, "{"), /JSON이 아닙니다/);
  assert.match(run(["edit", plan], true), /JSON 파일을/);
  assert.match(run(["read", plan, "--limit", "x"], true), /--limit/);
  assert.match(run(["nothing", plan], true), /없는 명령/);
  assert.match(run(["open", path.join(root, "없음.hwpx")], true), /파일이 없습니다/);
  assert.equal(run(["changes", plan]).trim(), "바뀐 곳이 없습니다.");
});
