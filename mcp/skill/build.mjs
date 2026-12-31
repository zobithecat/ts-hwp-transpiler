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
/** Licence texts of the crates compiled into the engine. */
function crateLicences() {
  const cargo = (...args) =>
    execFileSync("cargo", args, { cwd: at("../.."), encoding: "utf8", maxBuffer: 1 << 28 });
  const linked = new Set(
    cargo("tree", "-p", "hwp-transpiler-wasm", "-e", "normal", "--target", "wasm32-unknown-unknown",
      "--prefix", "none", "-f", "{p}").split("\n").map((l) => l.split(" ").slice(0, 2).join(" ")),
  );
  const crates = JSON.parse(cargo("metadata", "--format-version", "1")).packages
    .filter((p) => p.source && linked.has(`${p.name} v${p.version}`));
  if (!crates.length) throw new Error("no crates found for the licence list");
  return crates.map((p) => {
    const dir = path.dirname(p.manifest_path);
    const files = fs.readdirSync(dir).filter((f) => /^(licen[sc]e|unlicense|copying)/i.test(f));
    const file = files.find((f) => /mit/i.test(f)) ?? files[0];
    const text = file ? fs.readFileSync(path.join(dir, file), "utf8").trim() : p.repository ?? "";
    return `${p.name} ${p.version} (${p.license})\n\n${text}\n`;
  }).join(`\n${"-".repeat(72)}\n\n`);
}

copy("../../.claude/skills/hwpx-edit/SKILL.md", "SKILL.md");
copy("commands.md", "commands.md");
for (const f of ["hwpx", "documents", "engine", "text"]) copy(`../dist/${f}.js`, `engine/dist/${f}.js`);
for (const f of ["hwp_transpiler_wasm.js", "hwp_transpiler_wasm_bg.wasm", "package.json"]) {
  copy(`../wasm/${f}`, `engine/wasm/${f}`);
}
for (const f of ["LICENSE", "NOTICE", "LICENSES/Apache-2.0.txt"]) copy(`../../${f}`, f);
fs.writeFileSync(path.join(skill, "LICENSES/rust-crates.txt"), crateLicences());
fs.writeFileSync(path.join(skill, "engine/package.json"), '{ "type": "module" }\n');

fs.rmSync(out, { force: true });
execFileSync("zip", ["-qrX", out, "hwpx-edit"], { cwd: root, stdio: "inherit" });
fs.rmSync(root, { recursive: true });
console.log(`${out} (${Math.round(fs.statSync(out).size / 1024)} KB)`);
