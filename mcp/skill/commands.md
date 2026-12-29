# 서버 없이 명령으로 고치기

이 폴더의 `engine/`에 편집 엔진이 들어 있다. Node 18 이상만 있으면 되고, 설치하거나 내려받을 것은 없다. `스킬`은 이 파일이 있는 폴더의 경로다.

```sh
node 스킬/engine/dist/hwpx.js open    계획서.hwpx
node 스킬/engine/dist/hwpx.js read    계획서.hwpx                      # 길면 --page 3, --from 번호, --limit 글자수
node 스킬/engine/dist/hwpx.js search  계획서.hwpx "480,000" "4억 8천"
node 스킬/engine/dist/hwpx.js edit    계획서.hwpx 편집.json
node 스킬/engine/dist/hwpx.js changes 계획서.hwpx
node 스킬/engine/dist/hwpx.js save    계획서.hwpx --out /저장할/곳/계획서_수정.hwpx
```

| SKILL.md의 도구 | 명령 |
|---|---|
| `open_document` | `open` |
| `outline_document` | `outline` |
| `read_document` | `read` |
| `search_document` | `search` (찾을 글을 여러 개 적어도 됨) |
| `edit_document` | `edit` |
| `list_changes` | `changes` |
| `save_document` | `save`. `mark_changes: false`는 `--plain`, `overwrite`는 `--overwrite`, `force`는 `--force` |

문서 번호(`d1`) 자리에는 늘 원본 파일의 경로를 적는다. 편집은 임시 폴더에 쌓이므로 `edit`을 여러 번 나누어 불러도 되고, 원본은 바뀌지 않는다. 처음부터 다시 하려면 `reset`을 쓴다. 같은 문서에 `edit`을 동시에 부르지 않는다.

## 읽은 글의 모양

- `[s0-p7]`은 문단 번호다. 표는 한 행이 한 줄이고, `r2c1`은 2행 1열이다(0부터 센다).
- 표 칸의 번호는 표 번호 뒤에 붙인다. 표 `s0-p12-c0`의 `r2c1`은 `s0-p12-c0-r2c1`, 2행 전체는 `s0-p12-c0-r2`다.
- `⏎`는 문단 안의 줄바꿈이고, `⟦표⟧` `⟦그림⟧` `⟦수식⟧` `⟦글상자⟧`는 그 자리에 있는 개체다. 지우거나 옮기지 않는다.

## 편집 파일

순서대로 적용되는 목록이다. `old`는 지금 글과 같아야 하고, 그 문단에 한 번만 나와야 한다. 맞지 않는 편집은 빠지고 이유가 나오니, 빠진 것만 고쳐서 다시 보낸다.

```json
[
  {"op": "replace", "id": "s0-p7", "old": "30분", "new": "60분"},
  {"op": "insert", "after": "s0-p5", "text": "- 새 항목", "like": "s0-p4"},
  {"op": "delete", "id": "s0-p19", "old": "지울 문단의 글"},
  {"op": "insert_row", "after": "s0-p12-c0-r4", "cells": ["4", "새 항목", "10"]},
  {"op": "delete_row", "id": "s0-p12-c0-r3", "old": "지울 행의 글"},
  {"op": "color", "id": "s0-p7", "old": "60분", "color": "#FF0000"},
  {"op": "color", "id": "s0-p12-c0-r3", "color": "#FF0000"}
]
```

- `replace`의 `id`는 문단, 표 칸, 수식의 번호다. 빈 칸은 `"old": ""`로 채운다.
- `insert`와 `insert_row`는 `after` 대신 `before`를 써도 된다. `like`는 모양을 따라 할 문단이고, 없으면 옆 문단을 따른다.
- `cells`는 그 행에서 시작하는 칸을 왼쪽부터 적는다. 위아래로 병합된 칸은 뺀다.
- `color`는 글을 그대로 두고 글자 색만 바꾼다. `id`는 문단, 칸, 행, 표의 번호이고, `old`를 적으면 그 글만, 없으면 전체를 칠한다.

## 저장할 곳

첨부된 파일이 있는 폴더는 쓰기가 막혀 있을 수 있다. `--out`에 사용자가 내려받을 수 있는 폴더를 적고, 저장한 뒤 그 파일을 사용자에게 건넨다. 파일 이름은 원본 이름에 `_수정`을 붙인다.

`node`가 없거나 버전이 낮아 실행되지 않으면, 다른 방법으로 고치지 말고 그 사실을 알린다.
