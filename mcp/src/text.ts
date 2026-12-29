// Answers as plain text, for the server and the command alike.

import type { Change, Check, Found, Report, View } from "./engine.js";

/** Most characters of an answer that the engine doesn't limit itself. */
const LONGEST = 20_000;

/** `more` tells how to go on from the id where the text stops. */
export function view({ text, next }: View, more: (next: string) => string): string {
  if (!next) return text || "(내용이 없습니다)";
  return `${text}\n\n… 더 있습니다. 이어서 보려면 ${more(next)}`;
}

export function foundText(query: string, found: Found[], limit: number): string {
  if (!found.length) return `"${query}"을(를) 찾지 못했습니다.`;
  const lines = found.slice(0, limit).map((f) => `[${f.id}]${f.page ? ` (${f.page}쪽)` : ""} ${f.text}`);
  if (found.length > limit) lines.push(`… 더 있습니다. limit을 늘리거나 더 긴 글로 찾으세요.`);
  return lines.join("\n");
}

export function reportText({ applied, skipped }: Report, edits: { op: string }[]): string {
  const done = new Set(applied.map((a) => a.index)).size;
  const lines = [`편집 ${edits.length}개 중 ${done}개 적용, ${skipped.length}개 제외`];
  for (const a of applied) {
    const now = edits[a.index].op.startsWith("delete") ? "(지움)" : a.text || "(빈 문단)";
    lines.push(`적용 ${a.index + 1}번째 [${a.id}] ${now}`);
    if (a.note) lines.push(`  참고: ${a.note}`);
  }
  for (const s of skipped) {
    lines.push(`제외 ${s.index + 1}번째 [${s.id}] ${s.reason}`);
    if (s.current !== undefined) lines.push(`  지금 글: ${s.current || "(빈 문단)"}`);
  }
  return lines.join("\n");
}

export function changesText(changes: Change[]): string {
  if (!changes.length) return "바뀐 곳이 없습니다.";
  const names = { replace: "고침", insert: "넣음", delete: "지움", insert_row: "행 넣음", delete_row: "행 지움", color: "색" };
  const lines = [`바뀐 곳 ${changes.length}개`];
  let length = 0;
  for (const [i, c] of changes.entries()) {
    const entry = [`${names[c.kind]} [${c.id}]${c.kind === "color" ? ` ${c.after}: ${c.before}` : ""}`];
    if (/^(replace|delete)/.test(c.kind)) entry.push(`  전: ${c.before}`);
    if (/^(replace|insert)/.test(c.kind)) entry.push(`  후: ${c.after}`);
    length += entry.join("\n").length;
    if (length > LONGEST) {
      lines.push(`… ${changes.length - i}개가 더 있습니다. 그 부분은 문서를 읽어서 보세요.`);
      break;
    }
    lines.push(...entry);
  }
  return lines.join("\n");
}

export function saveText(file: string | undefined, check: Check, marked: boolean): string {
  const rows = check.rows_inserted + check.rows_deleted;
  const count = check.replaced + check.inserted + check.deleted + rows + check.colored;
  const what =
    `고침 ${check.replaced}, 넣음 ${check.inserted}, 지움 ${check.deleted}` +
    (rows ? `, 표의 행 넣음 ${check.rows_inserted}, 행 지움 ${check.rows_deleted}` : "") +
    (check.colored ? `, 색 바꿈 ${check.colored}` : "");
  const lines = [file ? `저장했습니다: ${file}` : "저장하지 않았습니다. 만든 파일이 편집한 내용과 다릅니다."];
  lines.push(count ? `${what}${marked ? " (바뀐 글에 색 표시)" : ""}` : "고친 곳은 없습니다.");
  const list = (problems: Check["problems"]) => {
    for (const p of problems.slice(0, 10)) {
      lines.push(`- ${p.kind === "missing" ? "없어짐" : "더 생김"}: ${p.record.slice(0, 200)}`);
    }
    if (problems.length > 10) lines.push(`- … ${problems.length - 10}개 이상 더`);
  };
  if (check.ok) {
    lines.push("검사: 다시 열어 보니 편집한 내용과 나머지가 모두 맞습니다.");
  } else {
    lines.push(`검사: 다른 곳 ${check.problems.length}개`);
    list(check.problems);
  }
  if (check.conversion.length) {
    lines.push(`편집과 상관없이 변환 때문에 달라진 곳 ${check.conversion.length}개:`);
    list(check.conversion);
  }
  return lines.join("\n");
}
