# Fixture corpus

라운드트립 하네스 (`tests/round_trip.rs`, binary `hwp-roundtrip`) 가
**hwplib** (canonical HWP binary writer, Java) 가 생성한 실제 HWP 파일
대비 우리 codec의 출력을 diff.

## hwplib에서 vendor된 파일

이 파일들은 [neolord0/hwplib](https://github.com/neolord0/hwplib)
저장소의 `sample_hwp/` 디렉토리에서 verbatim vendor (Apache License 2.0).
재-fetch:

```sh
curl -sL https://raw.githubusercontent.com/neolord0/hwplib/main/sample_hwp/blank.hwp        -o blank.hwp
curl -sL https://raw.githubusercontent.com/neolord0/hwplib/main/sample_hwp/merging-cell.hwp -o merging-cell.hwp
```

| 파일              | bytes  | 무엇을 테스트하나                                  |
|-------------------|--------|----------------------------------------------------|
| `blank.hwp`       | 22,528 | `BlankFileMaker.make()` baseline — 빈 문서          |
| `merging-cell.hwp`| 10,752 | row_span / col_span 셀 LIST_HEADER 파싱             |

새 코드 path가 활성화되면 `sample_hwp/` 에서 더 추가 (image, equation,
distribution 등).

## readasoft/hwp-samples에서 vendor된 파일

`hwp-samples/` 는 [readasoft/hwp-samples](https://github.com/readasoft/hwp-samples)
(commit `d5fbca89`) 에서 가져왔다. `tests/sample_objects.rs` 가 쓴다.

| 파일 | 무엇을 테스트하나 | 이용 조건 |
|------|-------------------|-----------|
| `math.hwpx` | 문장 중간 수식 5개 | CC BY 4.0, 리다소프트 |
| `math-by-rhwp.hwp` | 같은 수식의 HWP5 `eqed` 레코드. `math.hwpx` 를 rhwp 0.9.0 으로 변환한 것 | CC BY 4.0, 리다소프트 (형식 변환) |
| `litigation-power-of-attorney.hwp` | 표 셀 안 글상자("직인") | 법령 서식, 저작권법 제7조 |
| `rnd-agreement.hwp` | 구역 3개, 셀 자체 여백 | 법령 서식, 저작권법 제7조 |
| `employment-certificate.hwp` | 글과 같은 문단에 놓인 표 | 법령 서식, 저작권법 제7조 |
| `news.hwp` | 2단 편집, 단 나누기 | CC BY 4.0, 리다소프트 |

## Runner

```sh
cargo run -p hwp-transpiler-codec --bin hwp-roundtrip -- \
  crates/codec/tests/fixtures/blank.hwp
```

Semi-auto watch ([`watchexec`](https://github.com/watchexec/watchexec)
또는 [`cargo-watch`](https://github.com/watchexec/cargo-watch) 먼저 설치):

```sh
./scripts/watch-roundtrip.sh crates/codec/tests/fixtures/blank.hwp
```
