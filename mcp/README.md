# hwpx-edit-mcp

Claude 같은 AI가 한글 문서(`.hwp`, `.hwpx`)를 **서식, 표, 그림을 그대로 둔 채** 읽고 고치게 해 주는 MCP 서버입니다. 서버는 이 컴퓨터에서 도는 작은 Node 프로그램이고, 문서도 이 컴퓨터 안에서만 처리합니다. 웹 앱이나 Vercel에는 접속하지 않습니다. 다만 AI가 읽은 글은 쓰고 있는 AI 서비스로 전달됩니다.

## 설치

설치할 것 없이 쓰려면 [스킬 ZIP](#서버-없이-쓰기-스킬-zip)을 올리세요. 서버는 아직 npm에 올리지 않아서 직접 빌드해야 합니다. Node 20 이상, Rust, [wasm-pack](https://github.com/wasm-bindgen/wasm-pack)이 필요합니다.

```sh
cd mcp
npm install
npm run build
```

Claude Code에 연결하기 (`mcp` 폴더에서):

```sh
claude mcp add --scope user hwpx-edit -- node "$PWD/dist/index.js"
```

합계 맞추기, 문체 따르기, 못 한 것 알리기 같은 요령을 담은 스킬도 함께 넣으면 결과가 좋아집니다 (`mcp` 폴더에서):

```sh
mkdir -p ~/.claude/skills && ln -s "$(cd .. && pwd)/.claude/skills/hwpx-edit" ~/.claude/skills/hwpx-edit
```

Claude Desktop은 설정 파일(`claude_desktop_config.json`)에 적습니다.

```json
{
  "mcpServers": {
    "hwpx-edit": { "command": "node", "args": ["/전체/경로/ts-hwp-transpiler/mcp/dist/index.js"] }
  }
}
```

그다음 이렇게 말하면 됩니다.

> 계획서.hwpx에서 2차년도 활동비를 1,000만 원 늘리고 관련 숫자를 다 맞춰줘. 검토용이랑 색 없는 최종본 둘 다 저장해줘.

## 서버 없이 쓰기: 스킬 ZIP

가장 쉬운 설치 방법입니다. 엔진을 넣은 스킬 ZIP을 Claude에 올리고, 대화에 한글 파일을 첨부하면 Claude가 스킬에 든 명령으로 고칩니다. 그곳에서 코드를 실행할 수 있어야 합니다. 올리는 순서는 [README](../README.md#설치하기)에 있습니다.

이 방법에서는 첨부한 파일이 Claude의 작업 공간으로 올라갑니다.

ZIP은 [릴리스](https://github.com/zobithecat/ts-hwp-transpiler/releases/latest)에서 받거나 직접 만듭니다.

```sh
npm run build
npm run skill        # hwpx-edit-skill.zip 을 만듭니다
```

## 도구

| 도구 | 하는 일 |
|---|---|
| `open_document` | 문서를 열고 번호와 목차를 보여 줌 |
| `outline_document` | 제목, 표, 그림만 보여 줌 |
| `read_document` | 본문을 문단 번호와 함께 보여 줌. 쪽이나 번호로 나누어 읽을 수 있음 |
| `search_document` | 글이 있는 문단과 표 칸을 찾음 |
| `edit_document` | 번호로 글을 바꾸고, 문단과 표의 행을 넣고 지우고, 글자 색을 바꿈 |
| `list_changes` | 바뀐 문단과 행을 전과 후로, 색을 바꾼 글을 색과 함께 보여 줌 |
| `save_document` | HWPX로 저장. 바뀐 글의 색 표시를 켜고 끌 수 있음 |
| `close_document` | 문서를 닫음 |

## 안전장치

- 편집할 때 지금 글을 함께 적어야 합니다. 문서의 글과 다르면 고치지 않고 이유를 알려 줍니다.
- 저장할 때 만든 파일을 다시 열어 편집한 내용과 나머지가 맞는지 검사합니다. 틀리면 저장하지 않습니다.
- `.hwpx`를 고치면 손대지 않은 문단과 표 칸은 원본 파일의 내용을 그대로 씁니다.
- 원본 옆에 `이름_수정.hwpx`로 저장합니다. 이미 있는 파일은 `overwrite`를 켜야만 덮어씁니다.
- 문서를 연 뒤 한글 등에서 원본이 바뀌었으면 덮어쓰지 않습니다.

## 아직 안 되는 것

- 표의 열을 넣거나 빼기, 칸 배경색, 색이 아닌 글자 모양(글꼴, 크기, 굵기), 그림 바꾸기
- 합계 자동 계산 (AI가 관련된 칸을 찾아 함께 고쳐야 합니다)
- `.hwp`로 저장 (`.hwp`를 열어도 `.hwpx`로 저장합니다)
- 저장하지 않은 편집은 서버가 꺼지면 사라집니다

## 개발

`src/server.ts`에 도구, `src/documents.ts`에 파일 다루기, `src/engine.ts`에 WASM 엔진(`crates/codec/src/edit`) 연결이 있습니다. 테스트는 `npm test`로 돌립니다.
