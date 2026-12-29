// Packs the skill with the engine: hwpx-edit-skill.zip, to upload where
// the MCP server can't be reached. Run `npm run skill`.

import { execFileSync } from "node:child_process";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { fileURLToPath } from "node:url";

const at = (p) => fileURLToPath(new URL(p, import.meta.url));
const out = at("../hwpx-edit-skill.zip");
const root = fs.mkdtempSync(path.join(os.tmpdir(), "hwpx-skill-"));
const skill = path.join(root, "hwpx-edit");

const copy = (from, to) => {
  fs.mkdirSync(path.dirname(path.join(skill, to)), { recursive: true });
  fs.copyFileSync(at(from), path.join(skill, to));
};
copy("../../.claude/skills/hwpx-edit/SKILL.md", "SKILL.md");
copy("commands.md", "commands.md");
for (const f of ["hwpx", "documents", "engine", "text"]) copy(`../dist/${f}.js`, `engine/dist/${f}.js`);
for (const f of ["hwp_transpiler_wasm.js", "hwp_transpiler_wasm_bg.wasm", "package.json"]) {
  copy(`../wasm/${f}`, `engine/wasm/${f}`);
}
fs.writeFileSync(path.join(skill, "engine/package.json"), '{ "type": "module" }\n');

fs.rmSync(out, { force: true });
execFileSync("zip", ["-qrX", out, "hwpx-edit"], { cwd: root, stdio: "inherit" });
fs.rmSync(root, { recursive: true });
console.log(`${out} (${Math.round(fs.statSync(out).size / 1024)} KB)`);
