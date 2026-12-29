// What the example document can't bring about.

import assert from "node:assert/strict";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

import { Documents } from "../dist/documents.js";
import { EngineCrash } from "../dist/engine.js";

const PLAN = fileURLToPath(new URL("../../docs/examples/plan.hwpx", import.meta.url));

test("a file that fails the check is written only by force", (t) => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "hwpx-edit-"));
  t.after(() => fs.rmSync(dir, { recursive: true }));
  const documents = new Documents();
  const { doc } = documents.open(PLAN, "");
  doc.unsaved = true;
  const check = { ok: false, replaced: 1, inserted: 0, deleted: 0, problems: [{ kind: "missing", record: "x" }], conversion: [] };
  doc.session.save = () => ({ bytes: new Uint8Array([1]), check });
  const file = path.join(dir, "a.hwpx");
  assert.deepEqual(documents.save(doc.id, { path: file, marked: true }), { check });
  assert.deepEqual([fs.readdirSync(dir), doc.unsaved], [[], true]);
  assert.equal(documents.save(doc.id, { path: file, marked: true, force: true }).file, fs.realpathSync(file));
  assert.deepEqual([fs.readdirSync(dir), doc.unsaved], [["a.hwpx"], false]);
});

test("a panic closes that document only", () => {
  const documents = new Documents();
  const a = documents.open(PLAN, "").doc;
  const copy = path.join(fs.mkdtempSync(path.join(os.tmpdir(), "hwpx-edit-")), "b.hwpx");
  fs.copyFileSync(PLAN, copy);
  const b = documents.open(copy, "").doc;
  fs.rmSync(path.dirname(copy), { recursive: true });
  const crash = () => {
    throw new EngineCrash("unreachable");
  };
  assert.throws(() => documents.use(a.id, crash), /엔진 오류로 문서 d1/);
  assert.throws(() => documents.get(a.id), /열려 있는 문서: d2 \(b\.hwpx\)/);
  assert.match(documents.use(b.id, (d) => d.session.read({}).text), /성능 목표/);
});
