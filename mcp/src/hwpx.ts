#!/usr/bin/env node
// The editor as a command, for places without the server: the skill's ZIP
// carries it with the engine. Every run is a process of its own, so the
// edits of a document are kept in a file and made again each time.

import { createHash } from "node:crypto";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { parseArgs } from "node:util";

import { type Document, Documents } from "./documents.js";
import { changesText, foundText, reportText, saveText, view } from "./text.js";

const HELP = `한글 문서(.hwp, .hwpx)를 서식 그대로 두고 글만 고칩니다.

  hwpx.js open    문서                          목차
  hwpx.js outline 문서 [--from 번호] [--limit 글자수]
  hwpx.js read    문서 [--from 번호] [--page 쪽] [--limit 글자수]
  hwpx.js search  문서 "찾을 글" ["찾을 글" …] [--limit 개수]
  hwpx.js edit    문서 편집.json                (-는 표준 입력)
  hwpx.js changes 문서                          바뀐 곳의 전과 후
  hwpx.js save    문서 [--out 파일.hwpx] [--plain] [--color #FF0000] [--overwrite] [--force]
  hwpx.js reset   문서                          지금까지의 편집을 버림

편집은 원본이 아니라 임시 파일에 쌓이고, save를 해야 새 .hwpx가 생깁니다.`;

interface Kept {
  /** The edits as they were given, one list for each run of `edit`. */
  edits: unknown[][];
  /** Files the document was saved to. */
  written: [string, string][];
}

const { values: options, positionals } = parseArgs({
  allowPositionals: true,
  options: {
    from: { type: "string" },
    page: { type: "string" },
    limit: { type: "string" },
    out: { type: "string" },
    color: { type: "string", default: "#FF0000" },
    plain: { type: "boolean", default: false },
    overwrite: { type: "boolean", default: false },
    force: { type: "boolean", default: false },
    help: { type: "boolean", short: "h", default: false },
  },
});

function run(): string {
  const [command, given, ...rest] = positionals;
  if (options.help || !command) return HELP;
  if (!COMMANDS.includes(command)) throw new Error(`없는 명령입니다: ${command}\n\n${HELP}`);
  if (!given) throw new Error(`문서를 적어 주세요.\n\n${HELP}`);
  if (!/^#[0-9A-Fa-f]{6}$/.test(options.color)) throw new Error(`색은 #FF0000처럼 적습니다: ${options.color}`);

  const documents = new Documents();
  const { doc } = documents.open(given, options.color);
  const keep = keeper(doc.source);
  if (command === "reset") {
    fs.rmSync(keep, { force: true });
    return "지금까지의 편집을 버렸습니다. 원본과 저장한 파일은 그대로입니다.";
  }
  const kept: Kept = fs.existsSync(keep) ? JSON.parse(fs.readFileSync(keep, "utf8")) : { edits: [], written: [] };
  doc.written = new Map(kept.written);
  return documents.use(doc.id, () => {
    for (const edits of kept.edits) doc.session.apply(edits);
    return answer(command, rest, documents, doc, kept, keep);
  });
}

const COMMANDS = ["open", "outline", "read", "search", "edit", "changes", "save", "reset"];

function answer(command: string, rest: string[], documents: Documents, doc: Document, kept: Kept, keep: string): string {
  const { session, source } = doc;
  const part = { from: options.from, page: number("page"), limit: number("limit") };
  const next = (command: string) => (id: string) => `${command}에 --from ${id}를 붙이세요.`;
  switch (command) {
    case "open": {
      const outline = view(session.outline({ limit: 6000 }), next("outline"));
      return `문서: ${source}\n지금까지 고친 곳: ${session.changes().length}\n\n목차:\n${outline}`;
    }
    case "outline":
      return view(session.outline({ from: part.from, limit: part.limit }), next("outline"));
    case "read":
      return view(session.read(part), next("read"));
    case "search": {
      if (!rest.length || rest.includes("")) throw new Error("찾을 글을 적어 주세요.");
      const limit = part.limit ?? 30;
      const found = rest.map((what) => foundText(what, session.search(what, limit + 1), limit));
      return rest.length === 1 ? found[0] : rest.map((what, i) => `## ${what}\n${found[i]}`).join("\n\n");
    }
    case "edit": {
      const edits = listed(rest[0]);
      const report = session.apply(edits);
      if (report.applied.length) {
        kept.edits.push(edits);
        store(keep, kept);
      } else {
        process.exitCode = 1;
      }
      return reportText(report, edits as { op: string }[]);
    }
    case "changes":
      return changesText(session.changes());
    default: {
      const marked = !options.plain;
      const { file, check } = documents.save(doc.id, {
        path: options.out,
        overwrite: options.overwrite,
        force: options.force,
        marked,
      });
      if (!file) process.exitCode = 1;
      kept.written = [...doc.written];
      // The source now holds the edits itself.
      if (file === source) fs.rmSync(keep, { force: true });
      else if (file) store(keep, kept);
      return saveText(file, check, marked);
    }
  }
}

function number(name: "page" | "limit"): number | undefined {
  const given = options[name];
  if (given === undefined) return undefined;
  if (!/^[1-9]\d*$/.test(given)) throw new Error(`--${name}에는 1 이상의 수를 적습니다: ${given}`);
  return Number(given);
}

function listed(file: string | undefined): unknown[] {
  if (!file) throw new Error("편집을 적은 JSON 파일을 적어 주세요. 표준 입력이면 -를 적습니다.");
  const json = fs.readFileSync(file === "-" ? 0 : file, "utf8").replace(/^\uFEFF/, "");
  let edits;
  try {
    edits = JSON.parse(json);
  } catch (e) {
    throw new Error(`JSON이 아닙니다: ${(e as Error).message}`);
  }
  if (!Array.isArray(edits) || !edits.length) throw new Error('편집의 목록이어야 합니다: [{"op":"replace", …}]');
  return edits;
}

/** Where the edits are kept: a changed source starts anew. */
function keeper(source: string): string {
  const name = createHash("sha256").update(source).update("\0").update(fs.readFileSync(source)).digest("hex");
  return path.join(os.tmpdir(), `hwpx-edit-${process.getuid?.() ?? ""}`, `${name.slice(0, 32)}.json`);
}

function store(keep: string, kept: Kept): void {
  fs.mkdirSync(path.dirname(keep), { recursive: true, mode: 0o700 });
  const part = `${keep}.${process.pid}`;
  fs.writeFileSync(part, JSON.stringify(kept), { mode: 0o600 });
  fs.renameSync(part, keep);
}

try {
  console.log(run());
} catch (e) {
  console.error((e as Error).message);
  process.exitCode = 1;
}
