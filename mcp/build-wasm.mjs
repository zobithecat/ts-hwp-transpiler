// Builds the engine into wasm/, without this computer's paths in it.

import { execFileSync } from "node:child_process";
import * as fs from "node:fs";
import * as os from "node:os";

const flags = (process.env.RUSTFLAGS ?? "").split(" ").filter(Boolean);
flags.push(`--remap-path-prefix=${os.homedir()}=~`);
execFileSync("wasm-pack", ["build", "../crates/wasm", "--target", "nodejs", "--out-dir", "../../mcp/wasm"], {
  cwd: import.meta.dirname ?? process.cwd(),
  stdio: "inherit",
  env: { ...process.env, CARGO_ENCODED_RUSTFLAGS: flags.join("\x1f") },
});
fs.rmSync(new URL("wasm/.gitignore", import.meta.url), { force: true });
