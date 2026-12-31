# ts-hwp-transpiler

**AI에게 말로 시켜 한글 문서를 고칩니다. 표, 그림, 글꼴은 그대로입니다.**

> 계획서.hwpx 연구비 표에서 연구활동비 아래에 위탁연구비 행을 넣어줘. 1차년도 10,000 2차년도 12,000이야. 관련된 숫자도 다 맞춰줘

![연구비 표의 원본과 Claude가 고친 뒤. 위탁연구비 행이 들어가고 직접비 병합 칸이 한 행 늘었으며 합계 세 칸이 바뀌었다](docs/images/mcp-add-row.png)

Claude Code에 위 문장을 그대로 넣어 나온 [파일](docs/examples/plan-by-claude.hwpx)을 한글 2014에서 뽑은 모습입니다. 새 행은 옆 행의 모양을 따르고, 병합된 "직접비" 칸도 한 행 늘어났습니다. 그림에는 없지만 첫 장의 총연구비도 함께 고쳤습니다. 빨간색은 검토용 표시이고, 끌 수 있습니다.

| 쓰는 방법 | 이럴 때 |
|---|---|
| 🤖 [**Claude에 설치하기**](#설치하기) (ZIP 하나, 또는 MCP 서버) | 말로 시켜서 한글 문서를 바로 고치고 싶을 때 |
| 👉 [**브라우저에서 바로 써보기**](https://ts-hwp-transpiler.vercel.app) | 설치 없이 한글 문서를 Markdown으로 바꾸고 되돌릴 때 |

MCP 서버와 웹 앱은 문서 파일을 내 컴퓨터 안에서 처리합니다. ZIP으로 설치하면 첨부한 문서가 Claude의 작업 공간으로 올라갑니다. ([어디서 도나](#어디서-도나))

---

## Claude에게 말로 시키기

설치하면 Claude가 `.hwpx`와 `.hwp`를 직접 열고, 고치고, `.hwpx`로 저장합니다. 편집하는 MCP 서버와 작업 요령을 담은 스킬로 되어 있고, ZIP에는 둘의 역할이 함께 들어 있습니다.

- **[MCP 서버](mcp/README.md)는 손입니다.** 글과 글자 색을 고치고, 문단과 표의 행을 넣고 지웁니다. AI는 번호와 글만 보고, 서식은 엔진이 지킵니다. 원본은 그대로 두고 새 파일로 저장하며, 저장할 때 다시 열어 검사합니다.
- **[`hwpx-edit` 스킬](.claude/skills/hwpx-edit/SKILL.md)은 요령입니다.** 합계와 요약표처럼 함께 바뀌어야 할 곳을 찾고, 문서의 문체를 따르고, 문서에 없는 내용은 지어내지 않고 되묻게 합니다.

지어낸 [예시 계획서](docs/examples/plan.hwpx)로 Claude Code에 실제로 시켜 본 결과입니다. 시킨 말은 필요한 부분만 옮겼습니다.

| 시킨 말 | 한 일 |
|---|---|
| "예산에서 1차년도 인건비를 1,000만원 줄이고 그만큼 1차년도 장비비로 옮겨줘" | 표의 단위가 천원인 것을 보고 10,000씩 옮김. 항목별 합계도 고치고, 총액은 그대로인 것을 확인 |
| "성능 목표 표에서 배터리 수명 항목은 빼고, 대신 '제어 응답 시간' 항목을 맨 아래에 추가해줘" | 행을 지우고 넣은 뒤 순번을 다시 매김. 지표가 빠져 과제명과 어긋날 수 있다고 알림 |
| "읽고 세 줄로 요약하고, 앞뒤가 안 맞는 숫자가 있는지 봐줘" | 합계를 모두 더해 보고, 22개월짜리 과제에 36개월 목표가 있는 것을 지적. 파일은 건드리지 않음 |
| "3차년도 간접비를 5,000만원으로 해줘" | 2년짜리 과제라 3차년도가 없다며 고치지 않고 되물음 |

### 설치하기

**방법 1. ZIP 하나 올리기 (가장 쉬움)**

편집 엔진까지 들어 있는 스킬입니다. 내 컴퓨터에 설치할 것이 없고, 웹의 Claude에서도 됩니다.

1. [릴리스](https://github.com/zobithecat/ts-hwp-transpiler/releases/latest)에서 `hwpx-edit-skill.zip`을 받습니다. 압축은 풀지 않습니다.
2. Claude의 Settings > Capabilities에서 코드 실행과 파일 만들기를 켭니다.
3. Customize > Skills에서 `+`를 누르고 ZIP을 올립니다. 화면이 다르면 [Claude 도움말](https://support.claude.com/en/articles/12512180-use-skills-in-claude)을 보세요. 회사 계정은 관리자가 막아 두었을 수 있습니다.
4. 대화에 한글 파일을 첨부하고 말로 시킵니다.

> **이 방법에서는 첨부한 문서가 Claude의 작업 공간으로 올라갑니다.** 밖으로 내보내면 안 되는 문서라면 방법 2를 쓰세요. 방법 2도 AI가 읽은 글은 AI 서비스로 전달됩니다.

**방법 2. 직접 빌드해서 MCP 서버로 연결하기**

문서 파일을 내 컴퓨터에 두고 고칩니다. Claude Code나 Claude Desktop에서 쓰고, Node 20 이상, Rust, [wasm-pack](https://github.com/wasm-bindgen/wasm-pack)이 필요합니다.

```sh
git clone https://github.com/zobithecat/ts-hwp-transpiler.git
cd ts-hwp-transpiler/mcp
npm install
npm run build

# Claude Code에 MCP 서버 연결
claude mcp add --scope user hwpx-edit -- node "$PWD/dist/index.js"

# 스킬 넣기
mkdir -p ~/.claude/skills && ln -s "$(cd .. && pwd)/.claude/skills/hwpx-edit" ~/.claude/skills/hwpx-edit
```

새 대화를 열고 말로 시키면 됩니다. Claude Desktop에 연결하는 법과 도구 목록은 [MCP 서버 설명](mcp/README.md)에 있습니다.

### 어디서 도나

| | 도는 곳 | 문서가 가는 곳 |
|---|---|---|
| **스킬 ZIP** | Claude의 작업 공간 | 첨부한 파일이 Claude의 작업 공간으로 올라감. AI가 읽은 글도 AI 서비스로 전달됨 |
| **MCP 서버** | 내 컴퓨터. Claude가 필요할 때 켜는 작은 Node 프로그램 | 파일은 내 컴퓨터에만 있음. AI가 읽은 글은 쓰고 있는 AI 서비스로 전달됨 |
| **웹 앱** | 내 브라우저. 웹 서버(Vercel)는 앱 파일만 내려 줌 | 변환할 때 어디로도 올라가지 않음 |
| **명령줄** | 내 컴퓨터 | 어디로도 올라가지 않음 |

네 가지 모두 같은 Rust 엔진을 씁니다. MCP 서버와 스킬은 웹 앱이나 Vercel에 접속하지 않습니다.

---

## 왜 필요한가

AI에게 한글 문서를 맡기면 보통 글만 남습니다. 표가 무너지고, 병합된 셀이 사라지고, 제출 양식으로 다시 만들려면 처음부터 편집해야 합니다. 사업계획서나 공공기관 양식처럼 **양식이 곧 규칙인 문서**에서는 쓸 수 없는 결과입니다.

이 도구는 서식을 버리지 않습니다. 글은 AI가 읽고 고칠 수 있게 꺼내 놓고, 서식은 글 옆에 번호로 붙여 두었다가 되돌릴 때 다시 입힙니다.

---

## Markdown으로 고치기

Claude가 아닌 AI를 쓰거나 직접 고치고 싶을 때의 방법입니다.

![왼쪽은 원본 연구개발계획서, 오른쪽은 AI가 Markdown을 고친 뒤 되돌린 문서. 고친 글만 빨간색이고 표, 수식, 그림, 글꼴은 그대로다](docs/images/edit-before-after.png)

오른쪽은 **Markdown의 글자만 고쳐서 되돌린 파일**을 한글 2014에서 연 모습입니다. 표, 음영, 수식, 그림, 굵은 글씨는 그대로이고, 문장이 길어진 만큼 뒤의 내용이 밀려났습니다.

### 1. 한글 문서를 Markdown으로 바꿉니다

![웹 앱에서 예시 문서를 연 화면. 왼쪽에 Markdown, 오른쪽에 출력 옵션이 있다](docs/images/app-markdown.png)

문단과 셀마다 한 줄씩, 위치를 가리키는 `id`와 서식 번호가 붙습니다. 그림과 서식 원본은 `.assets.md`에 따로 담기므로 AI에게는 본문 `.md`만 주면 됩니다.

### 2. AI가 글만 고칩니다

"2차년도 연구활동비를 4천만 원 늘리고 합계를 맞춰줘. 예측 시간은 60분으로 바꿔줘." 위 예시에서 바뀐 줄의 일부입니다. (`…`는 줄인 부분입니다.)

```diff
- TEXT[…-r3c3-p0,para_shape=3,char_shape=9]:  480,000천원
+ TEXT[…-r3c3-p0,para_shape=3,char_shape=13]:  520,000천원

- TEXT[…-r3c3-p0,para_shape=2,char_shape=8]: 58,000
+ TEXT[…-r3c3-p0,para_shape=2,char_shape=13]: 98,000

- TEXT[…-r2c1-p0,para_shape=3,char_shape=8]: 온도 예측 오차 (30분)
+ TEXT[…-r2c1-p0,para_shape=3,char_shape=13]: 온도 예측 오차 (60분)
```

AI가 바꾸는 것은 `:` 뒤의 글과, 고친 곳을 표시하는 색 번호(`char_shape=13`)뿐입니다. AI에게 줄 규칙은 [`docs/llm-edit-prompt.md`](docs/llm-edit-prompt.md)에 그대로 붙여 넣을 수 있게 정리해 두었습니다.

### 3. 다시 한글 문서로 되돌립니다

![연구비 표의 고치기 전과 후. 값 네 칸만 빨간색으로 바뀌고 병합, 음영, 굵기, 정렬은 같다](docs/images/edit-table.png)

바뀐 칸만 빨간색입니다. 합계 줄의 굵은 글씨와 노란 음영, 오른쪽 맞춤은 원래대로입니다. 색 표시는 끌 수도 있습니다.

---

## 정말 그대로 돌아오나

같은 문서를 **고치지 않고** 편집용 Markdown으로 풀었다가 다시 조립한 뒤, 원본과 왕복본을 한글 2014에서 PDF로 뽑아 겹쳐 봤습니다.

![원본, 왕복본, 두 쪽의 차이를 나란히 놓은 그림. 다른 픽셀 수는 0이다](docs/images/roundtrip-pixel-diff.png)

**다른 픽셀이 하나도 없습니다.** 원본 파일을 몰래 복사해 둔 결과가 아니라, 문단과 셀을 하나하나 다시 조립한 결과입니다.

작은 예시에서만 되는 것도 아닙니다.

| 확인한 것 | 결과 |
|---|---|
| **188쪽짜리 실제 문서**, 고치지 않고 왕복 (그림 제외) | 188쪽 그대로. 그림이 있는 쪽을 빼면 모든 쪽이 픽셀까지 같음 |
| **같은 문서**에서 문단과 셀을 늘리고, 줄이고, 넣고, 지움 | 고친 곳 근처의 쪽만 달라짐. 겹치는 글자 없음 |
| **옛 `.hwp` 문서** 24쪽, 87쪽 | 쪽수와 모든 쪽의 글자가 원본과 같음 |
| **문서 42개**의 모든 문단에 색 표시 | 글꼴이나 크기가 달라진 글자 없음 |
| **보관 모드**로 왕복한 HWPX 13개 | 본문은 13개 모두 바이트까지 같음. 9개는 안에 든 파일 전부가 같음 |

앞의 세 줄은 한글 2014에서 직접 확인했습니다. 42개 중 31개는 공개 표본 [hwp-samples](https://github.com/readasoft/hwp-samples)입니다. 코드가 바뀔 때는 자동 테스트 616개로 같은 문제가 되살아나지 않는지 봅니다.

### 직접 확인해 보세요

그림에 쓴 파일입니다. 내용은 모두 지어낸 것입니다.

- [`plan.hwpx`](docs/examples/plan.hwpx): 원본
- [`plan-by-claude.hwpx`](docs/examples/plan-by-claude.hwpx): Claude에게 말로 시켜 고친 문서 (맨 위 그림)
- [`plan-edited.md`](docs/examples/plan-edited.md): AI가 고친 Markdown (그림과 서식은 [`plan-edited.assets.md`](docs/examples/plan-edited.assets.md))
- [`plan-edited.hwpx`](docs/examples/plan-edited.hwpx): 위 Markdown을 되돌린 문서

---

## 두 가지 모드

| | 편집 모드 | 보관 모드 (기본) |
|---|---|---|
| **언제** | AI나 사람이 글을 고칠 때 | 변환만 하고 원본 그대로 되돌릴 때 |
| **되돌리는 방법** | 문단과 셀에서 다시 조립 | 원본 본문을 그대로 다시 씀 |
| **글을 고치면** | 고친 문단만 줄바꿈을 새로 계산 | 고친 구역만 편집 모드처럼 조립 |
| **켜는 법** | 앱의 "편집 모드" 또는 `--editable` | 아무것도 켜지 않음 |

"수정 부분 색 표시"(`--edit-color=#FF0000`)를 켜면 편집 모드도 함께 켜집니다.

---

## 무엇이 지켜지나

- **표**: 병합 셀, 중첩 표, 테두리, 음영, 열 너비, 셀 여백
- **글**: 글꼴, 크기, 굵기, 색, 자간, 문단 여백, 줄 간격, 줄바꿈 위치
- **개체**: 그림의 크기와 자르기, 캡션, 글상자, 수식
- **구성**: 문단 번호, 필드, 다단, 쪽 나눔, 쪽 여백

수식과 글상자 안의 글도 Markdown에서 고칠 수 있습니다. 수식은 한글 수식 스크립트로 고치고, 읽기 쉽도록 LaTeX를 함께 적어 둡니다.

---

## 명령줄에서 쓰기

```sh
# 한글 → Markdown (편집용, 고친 곳은 빨간색)
cargo run --release -p hwp-transpiler-codec --bin hwp-to-md -- \
  plan.hwpx plan.md --llm --split-assets --edit-color=#FF0000

# plan.md 를 고친 다음, Markdown → 한글 (plan.assets.md 는 옆에 있으면 자동으로 읽음)
cargo run --release -p hwp-transpiler-codec --bin md-to-hwpx -- plan.md plan-new.hwpx
```

`--emit-roles`와 `--emit-domain-hints`를 더하면 "이 셀은 이름표, 이 셀은 값", "이 표는 예산표" 같은 정보가 함께 붙어 AI가 고칠 곳을 찾기 쉬워집니다. 전체 옵션은 `--help`로 볼 수 있습니다.

### Claude Code에서 Markdown으로 고치기

이 저장소를 Claude Code로 열면 [`/hwp-md` 스킬](.claude/skills/hwp-md/SKILL.md)을 쓸 수 있습니다. "이 hwpx에서 예산표 값만 고쳐서 다시 hwpx로 만들어줘"라고 하면 변환, 편집, 구조 검사, 복원을 차례로 합니다.

### 웹 앱을 로컬에서 띄우기

Rust와 [wasm-pack](https://github.com/wasm-bindgen/wasm-pack)이 필요합니다.

```sh
cd ts
npm install
npm run build:wasm
npm run dev          # http://localhost:5173
```

---

## 비슷한 도구와 다른 점

가까운 오픈소스로 [kordoc](https://github.com/chrisryugj/kordoc)이 있습니다. 둘 다 한글 문서의 서식을 지키며 글, 문단, 표의 행을 고치고, 못 한 편집은 이유와 함께 알려 줍니다. 아래는 2026년 12월 31일에 kordoc 4.26.35의 문서를 보고 적은 것입니다.

| | kordoc | 이 도구 |
|---|---|---|
| **고치는 방식** | 원본 파일에서 바뀐 곳만 고침 | 문단과 셀 단위로 풀어 고친 뒤 다시 조립 |
| **AI가 보내는 것** (MCP) | 고친 Markdown 전체 | 바뀐 글과 문단 번호만 |
| **문단과 표의 행 넣고 빼기** | 가능 | 가능 |
| **글자 색 바꾸기, 수식 고치기** | 지원하지 않음 | 가능 |
| **고친 글에 색 표시** | 없음 (메모는 달 수 있음) | 가능 (메모는 없음) |
| **그림 바꾸기, `.hwp`로 저장** | 가능 | 지원하지 않음 |
| **읽는 형식** | HWP, HWPX, PDF, DOCX, XLSX, PPTX, 이미지 등 | HWP, HWPX |
| **그 밖의 기능** | 새 문서 만들기, 양식 채우기, 문서 비교, 개인정보 가리기 등 | HWPX로 되돌릴 수 있는 Markdown 변환 |
| **실행 환경** | 명령줄, 라이브러리, MCP 서버, HTTP 서버 | 브라우저, 명령줄, MCP 서버, Claude 스킬 |

여러 형식을 읽거나, 새 문서를 만들거나, `.hwp`로 저장해야 하면 kordoc이 맞습니다. 한글 문서에서 바뀐 글만 색으로 표시해 검토받거나, 글자 색과 수식까지 고치거나, 브라우저에서 변환하려면 이 도구가 맞습니다.

---

## 아직 안 되는 것

- **표의 열과 칸 배경색**: MCP 서버로 열을 넣고 빼거나 배경색(일정표의 막대)을 바꿀 수 없습니다. 행은 됩니다.
- **문단 안의 일부 서식**: Markdown을 직접 고칠 때, 굵은 글씨나 형광펜은 글자 수 위치로 기억합니다. 그 앞의 글 길이가 바뀌면 자리가 어긋날 수 있습니다.
- **색 표시 단위**: Markdown을 직접 고치면 문단이나 셀의 한 줄 전체에 색이 들어갑니다. 바뀐 단어만 칠하려면 [MCP 서버](#claude에게-말로-시키기)를 쓰세요.
- **머리말, 꼬리말, 각주**: 되돌리면 남지만 Markdown에서 고칠 수는 없습니다. 옛 `.hwp`의 것은 만든 자료로만 시험했습니다.
- **옛 `.hwp`의 일부 모양**: 그림 글머리표는 글자로, 사각형이 아닌 글상자는 사각형으로 바뀝니다.
- **수식의 설명 글**: 편집해서 저장하면 수식에 딸린 설명("수식입니다." 등)이 빠집니다. 수식 자체와 보이는 모양은 그대로입니다.
- **그라데이션과 그림 채우기**: 그대로 지키지만 바꿀 수는 없습니다.

바뀐 내용은 [`CHANGELOG.md`](CHANGELOG.md)에 있습니다.

---

## 더 알아보기

변환 엔진은 Rust로 만들었고, WebAssembly로 컴파일해 브라우저와 MCP 서버에서 돕니다. 이해하지 못한 부분은 버리지 않고 원본 그대로 지나가게 하는 것이 설계의 중심입니다. 앱의 "에디터" 탭은 [@rhwp/editor](https://www.npmjs.com/package/@rhwp/editor)를 씁니다.

- [개발 과정과 기술 결정](docs/PROJECT-HISTORY.md)
- [현재 상태](docs/memory/CURRENT.md)
- [HWP5 형식 메모](docs/memory/hwp5-spec-notes.md)

## 라이선스

[MIT](LICENSE)입니다. hwplib에서 옮긴 코드와 시험 파일처럼 다른 곳에서 온 것의 출처와 조건은 [NOTICE](NOTICE)에 있습니다.

본 제품은 한글과컴퓨터의 한글 문서 파일(.hwp) 공개 문서를 참고하여 개발하였습니다.
