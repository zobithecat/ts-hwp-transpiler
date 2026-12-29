// Open documents and the files they come from and go to.

import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";

import { type Check, EngineCrash, Session } from "./engine.js";

/** Tells whether a file is still the one that was read or written. */
type Stamp = string;

function stamp(file: string): Stamp {
  const s = fs.statSync(file, { bigint: true });
  return `${s.size} ${s.mtimeNs} ${s.ino}`;
}

export interface Document {
  id: string;
  /** The file it was opened from. */
  source: string;
  opened: Stamp;
  session: Session;
  /** Edits since it was opened or last saved. */
  unsaved: boolean;
  /** Files it was saved to: they may be written again. */
  written: Map<string, Stamp>;
}

export interface SaveOptions {
  path?: string;
  overwrite?: boolean;
  marked: boolean;
  /** Write the file even if the check found something. */
  force?: boolean;
}

export interface SaveResult {
  /** Where the file is; none if it was not written. */
  file?: string;
  check: Check;
}

export class Documents {
  private readonly open_ = new Map<string, Document>();
  private count = 0;

  /** The document, and whether it was open already. */
  open(given: string, color: string): { doc: Document; again: boolean } {
    const source = existing(given);
    const type = path.extname(source).toLowerCase();
    if (type !== ".hwp" && type !== ".hwpx") {
      throw new Error(`.hwp와 .hwpx 파일만 열 수 있습니다: ${source}`);
    }
    const opened = stamp(source);
    for (const doc of this.open_.values()) {
      if (doc.source === source && doc.opened === opened) return { doc, again: true };
    }
    let session;
    try {
      session = new Session(fs.readFileSync(source), color);
    } catch (e) {
      const why = e instanceof EngineCrash ? "엔진이 이 파일을 처리하지 못했습니다" : (e as Error).message;
      throw new Error(`파일을 열지 못했습니다: ${source}\n${why}`);
    }
    const doc = { id: `d${++this.count}`, source, opened, session, unsaved: false, written: new Map() };
    this.open_.set(doc.id, doc);
    return { doc, again: false };
  }

  get(id: string): Document {
    const doc = this.open_.get(id);
    if (doc) return doc;
    const open = [...this.open_.values()].map((d) => `${d.id} (${path.basename(d.source)})`);
    const list = open.length ? `열려 있는 문서: ${open.join(", ")}` : "열려 있는 문서가 없습니다";
    throw new Error(`문서 ${id}이(가) 없습니다. ${list}. open_document로 먼저 여세요.`);
  }

  close(id: string): void {
    this.open_.delete(id);
  }

  /** Run something on a document, which is lost if the engine panics. */
  use<T>(id: string, f: (doc: Document) => T): T {
    const doc = this.get(id);
    try {
      return f(doc);
    } catch (e) {
      if (!(e instanceof EngineCrash)) throw e;
      this.close(id);
      throw new Error(
        `엔진 오류로 문서 ${id}을(를) 닫았습니다. 저장하지 않은 편집은 사라졌고, ` +
          `파일은 바뀌지 않았습니다. 다시 열어서 편집을 나누어 해 보세요. (${e.message})`,
      );
    }
  }

  save(id: string, options: SaveOptions): SaveResult {
    return this.use(id, (doc) => {
      // Before the work, which takes seconds for a large document.
      const file = options.path ? this.target(doc, options.path, options.overwrite) : unused(doc);
      const { bytes, check } = doc.session.save(options.marked);
      if (!check.ok && !options.force) return { check };
      write(file, bytes);
      doc.written.set(file, stamp(file));
      if (file === doc.source) doc.opened = stamp(file);
      doc.unsaved = false;
      return { file, check };
    });
  }

  private target(doc: Document, given: string, overwrite = false): string {
    let file = absolute(given);
    if (path.extname(file).toLowerCase() !== ".hwpx") {
      throw new Error(`.hwpx로만 저장할 수 있습니다: ${file}`);
    }
    if (!fs.existsSync(file)) {
      const dir = path.dirname(file);
      if (!fs.existsSync(dir)) throw new Error(`폴더가 없습니다: ${dir}`);
      return path.join(fs.realpathSync.native(dir), path.basename(file));
    }
    file = fs.realpathSync.native(file);
    if (!fs.statSync(file).isFile()) throw new Error(`파일이 아닙니다: ${file}`);
    if (file === doc.source && stamp(file) !== doc.opened) {
      throw new Error(
        `연 뒤에 다른 곳에서 원본이 바뀌었습니다: ${file}\n덮어쓰면 그 내용이 사라지므로 다른 이름으로 저장하세요.`,
      );
    }
    if (!overwrite && !own(doc, file)) {
      throw new Error(
        `이미 있는 파일입니다: ${file}\n다른 이름을 쓰거나, 사용자가 덮어쓰라고 했다면 overwrite를 true로 하세요.`,
      );
    }
    return file;
  }
}

/** Whether this is a file the document was saved to, untouched since. */
function own(doc: Document, file: string): boolean {
  return file !== doc.source && doc.written.get(file) === stamp(file);
}

/** `이름_수정.hwpx` next to the source, or with a number. */
function unused(doc: Document): string {
  const { dir, name } = path.parse(doc.source);
  for (let n = 1; ; n++) {
    const file = path.join(dir, `${name}_수정${n > 1 ? n : ""}.hwpx`);
    if (!fs.existsSync(file) || own(doc, file)) return file;
  }
}

function absolute(given: string): string {
  return path.resolve(given.replace(/^~(?=$|[/\\])/, os.homedir()));
}

function existing(given: string): string {
  const file = absolute(given);
  if (!fs.existsSync(file)) {
    throw new Error(`파일이 없습니다: ${file}\n전체 경로를 적어 주세요.`);
  }
  if (!fs.statSync(file).isFile()) throw new Error(`파일이 아닙니다: ${file}`);
  return fs.realpathSync.native(file);
}

/** All of the file or nothing. */
function write(file: string, bytes: Uint8Array): void {
  const part = path.join(path.dirname(file), `.${path.basename(file)}.${process.pid}.part`);
  try {
    fs.writeFileSync(part, bytes, { flag: "wx" });
    if (fs.existsSync(file)) fs.chmodSync(part, fs.statSync(file).mode);
    fs.renameSync(part, file);
  } catch (e) {
    fs.rmSync(part, { force: true });
    throw new Error(`저장하지 못했습니다: ${file}\n${(e as Error).message}`);
  }
}
