// The WASM module's editing functions (`crates/wasm`), one instance of
// the module per document: closing a document frees its memory, and one
// that makes the engine panic takes no other document with it.

import { createRequire } from "node:module";

interface Wasm {
  openEdit(bytes: Uint8Array, color: string): number;
  editRead(handle: number, options: string): string;
  editOutline(handle: number, options: string): string;
  editSearch(handle: number, what: string, most: number): string;
  editApply(handle: number, edits: string): string;
  editChanges(handle: number): string;
  editSave(handle: number, marked: boolean): { bytes: Uint8Array; check: string; free(): void };
}

export interface ReadOptions {
  from?: string;
  page?: number;
  limit?: number;
}

export interface View {
  text: string;
  next?: string;
}

export interface Found {
  id: string;
  page?: number;
  text: string;
}

export interface Report {
  applied: { index: number; id: string; text: string; note?: string }[];
  skipped: { index: number; id: string; reason: string; current?: string }[];
}

export interface Change {
  kind: "replace" | "insert" | "delete" | "insert_row" | "delete_row" | "color";
  id: string;
  before: string;
  after: string;
}

interface Problem {
  kind: "missing" | "extra";
  record: string;
}

export interface Check {
  ok: boolean;
  replaced: number;
  inserted: number;
  deleted: number;
  rows_inserted: number;
  rows_deleted: number;
  colored: number;
  problems: Problem[];
  conversion: Problem[];
}

/** The engine panicked: this instance can't be used any more. */
export class EngineCrash extends Error {}

const require = createRequire(import.meta.url);
const MODULE = require.resolve("../wasm/hwp_transpiler_wasm.js");

function instance(): Wasm {
  delete require.cache[MODULE];
  return require(MODULE) as Wasm;
}

function call<T>(f: () => T): T {
  try {
    return f();
  } catch (e) {
    if (e instanceof WebAssembly.RuntimeError) throw new EngineCrash(e.message);
    // The engine throws plain strings.
    throw e instanceof Error ? e : new Error(String(e));
  }
}

export class Session {
  private readonly wasm = instance();
  private readonly handle: number;

  constructor(bytes: Uint8Array, color: string) {
    this.handle = call(() => this.wasm.openEdit(bytes, color));
  }

  read(options: ReadOptions): View {
    return JSON.parse(call(() => this.wasm.editRead(this.handle, JSON.stringify(options))));
  }

  outline(options: ReadOptions): View {
    return JSON.parse(call(() => this.wasm.editOutline(this.handle, JSON.stringify(options))));
  }

  search(what: string, most: number): Found[] {
    return JSON.parse(call(() => this.wasm.editSearch(this.handle, what, most)));
  }

  apply(edits: unknown[]): Report {
    return JSON.parse(call(() => this.wasm.editApply(this.handle, JSON.stringify(edits))));
  }

  changes(): Change[] {
    return JSON.parse(call(() => this.wasm.editChanges(this.handle)));
  }

  save(marked: boolean): { bytes: Uint8Array; check: Check } {
    return call(() => {
      const file = this.wasm.editSave(this.handle, marked);
      const saved = { bytes: file.bytes, check: JSON.parse(file.check) };
      file.free();
      return saved;
    });
  }
}
