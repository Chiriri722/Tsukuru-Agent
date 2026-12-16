# Tsukuru Agent Rust 이식 인계

## 11단계 · Windows 배포와 Electron 연결

앱 폴더에서 `npm run build:cli`와 `npm run verify:package`를 차례로 실행한다.
`dist-cli/win-unpacked`와 ZIP에 들어가는 파일은 `tsukuru-agent.exe`, `LICENSE`,
`NOTICE.md`, `THIRD-PARTY-NOTICES`다. 실행 파일은 표준 입력 또는 요청 파일을
읽는다. 기존 `RUST_ANYTHING_UNIT_*` 전환 변수는 동작하지 않는다.
개발용 `npm run agent -- run --request request.json`도 Rust를 실행한다.
기존 동작과 비교할 때는 `npm run compile:cli` 후
`node .build/app/src/cli/main.js run --request request.json`을 쓴다.

`npm run compile:gui`는 별도 `tsukuru-agent-gui.exe`를 만든다. 배포 시 이 파일은
`resources`에 들어간다. Electron은 허용한 작업과 선택창에서 받은 경로를 검증해
표준 입력으로 전달한다. 표준 오류에서 진행률을 읽고 취소 시 입력 스트림으로 알린다.
RPG·Wolf 기존 화면의 직접 적용과 외부 번역기 실행은 GUI 전용이다. 새 화면의 적용은
선택한 상위 폴더에 `<작업 폴더명>_Completed` 복사본을 만든다.
패치는 8 MiB 이하의 JSON 배열 또는 `patches` 배열이 든 JSON 객체를 선택한다.

### 이식 도구와 검증 범위

10단계 커밋의 깨끗한 복사본에서도 `rust-anything app lift`가 중단됐다.
직접 구현한 크레이트에 함수별 `port.rs`가 없고, GUI·테스트를 포함한 전체 분석의
증거 요구 항목 1,287개와 분류 6개가 남았다. 자동 승인을 기록하거나 요구 항목을
면제하지 않았다. 앱의 Node 라우터를 수동으로 제거했고 완성된 실행 파일은 별도로 검증한다.
[PORT_MAP](PORT_MAP.md)의 자동 집계와 실제 구현 범위를 구분한다.

```powershell
npm run compile:gui
npm run build:cli
npm run verify:package
rust-anything app replay . --build dist-cli/win-unpacked/tsukuru-agent.exe --json
rust-anything app drift . --build dist-cli/win-unpacked/tsukuru-agent.exe --json
rust-anything map . --check
npm run check:rust-supply-chain
npm run test:electron
npm run test:packaged-gui
```

### 11단계 Windows 로컬 측정 · 2026-12-15

`main@fed9878`의 Electron CLI와 현재 패키지의 Rust CLI를 작업별로 다섯 번씩
번갈아 실행했다. 매번 새 프로세스를 시작해 측정한 중앙값이다. 첫 탐지 이벤트까지
284.82 ms에서 30.46 ms로, 항목 하나의 Wolf 검증을 끝내기까지 298.65 ms에서
36.11 ms로 줄었다. 모든 Rust 표본 중 최대 작업 집합은 34.60 MiB였다.

| 작업 | Electron (ms) | Rust (ms) | Rust 최대 작업 집합 중앙값 (MiB) |
| --- | ---: | ---: | ---: |
| RPG Maker | 1,004.71 | 233.14 | 28.85 |
| Wolf RPG | 412.72 | 39.75 | 9.11 |
| TyranoScript | 1,626.11 | 502.36 | 34.59 |
| GDevelop | 320.13 | 53.70 | 12.79 |
| ASAR | 5,012.24 | 1,634.47 | 13.84 |
| NW.js | 4,463.97 | 1,730.64 | 10.23 |

기존 패키지의 `win-unpacked` 경로를 지정해 재현한다. 같은 배포 폴더에 대응하는 ZIP이 필요하다.

```powershell
node scripts/benchmark-native-cli.js --electron "<기존 dist-cli>/win-unpacked/tsukuru-agent.exe"
```

압축 해제 후 365.05 MiB에서 9.92 MiB로, ZIP은 140.08 MiB에서 3.89 MiB로
줄었다. 같은 도구 체인에서 다시 링크한 두 ZIP의 SHA-256이 일치했다.
기록된 요청 58건 중 다른 결과와 Node 전환은 각각 0건이었다. 기록 형식상
일부 줄은 와일드카드로 비교한다. [로컬 검증 기록](../../specs/006-compact-rpg-extraction/verification.md)에
검사 환경과 한계를 남겼다.

## 10단계 · 독립 실행형 CLI (당시 기록)

현재 [Rust 실행 파일](app/src/main.rs)은 [cli-ops-rs](cli-ops-rs/src/run.rs)에서 `extract`, `patch`, `apply`, `verify`, `recover`를 기본 처리합니다. 아래 06~09단계의 Node 폴백 수치는 당시 측정 기록입니다. 기존 npm 실행 명령과 Electron 작업자, 배포 ZIP의 전환은 11단계 범위입니다.

앱 디렉터리 `tsukuru-agent`에서 다음과 같이 빌드하고 실행합니다. 요청 파일 대신 `--request -`를 사용하면 표준 입력에서 JSON을 읽습니다.

```powershell
cargo build --release --locked --manifest-path rust/Cargo.toml -p tsukuru-agent
./rust/target/release/tsukuru-agent.exe run --request request.json
```

일반 실행에는 Node가 필요 없습니다. 표준 출력에는 결과 JSON 하나를 쓰고 진행 이벤트는 표준 오류로 보냅니다. Windows의 선택 기능인 `launchProbe`는 격리된 실행과 하위 프로세스 정리를 위해 기존 Windows PowerShell 작업 관리 스크립트를 사용합니다.

로컬 비교 시 `npm run compile:cli`로 기존 실행 파일을 준비하고 Node를 PATH에 둡니다. `RUST_ANYTHING_UNIT_CLI_OPS=original`은 전체 CLI를, `RUST_ANYTHING_UNIT_VERIFY=original`처럼 작업 이름을 쓴 변수는 그 작업만 기존 구현으로 보냅니다. 개별 이름은 `VERIFY`, `EXTRACT`, `PATCH`, `APPLY`, `RECOVER`입니다. 변수를 제거하면 Rust로 돌아옵니다. `RUST_ANYTHING_FALLBACK_LOG`에 빈 로그 경로를 주면 기존 구현을 호출할 때마다 인자가 한 줄 추가됩니다.

[PORT_MAP](PORT_MAP.md)의 Whole app 표는 `rust-anything app wire`로 생성한 CLI 연결을 표시합니다. 첫 줄의 개수는 함수별 bridge 등록만 집계하므로 직접 작성한 Rust 크레이트와 앱 전환의 검증에는 `app replay` 결과를 사용합니다. 이전 단계의 `scripts/verify-native-rpg-replay.js`는 별도로 Node 호스트를 명시해 N-API 비교를 유지합니다.

`cli-ops-rs`는 여러 크레이트를 조합하는 직접 작성한 CLI입니다. 함수별 bridge의 `port.rs`가 없어 `app wire --skip-gate --no-check`로 라우팅을 생성한 후 빌드, 계약 검사, 앱 재생 및 드리프트 검사를 별도로 실행했습니다.

NW.js는 재포장 후 엔진, 파일 목록, 번역된 내용과 보호 스크립트를 검증합니다. Rust와 Node의 ZIP 인코더는 플래그, 속성 및 압축 결과가 달라 ZIP 전체 바이트는 달라질 수 있습니다.

Wolf v2와 TyranoScript의 CP932 표본은 일본어 번역의 출력 바이트를 직접 비교하고, 표현할 수 없는 한글은 `E_ENCODING_UNREPRESENTABLE`로 거부하면서 이전 출력을 보존하는지 확인합니다. Wolf는 패치 후 매니페스트의 번역 해시와 원문 바이트가 달라지면 기존 Node와 동일하게 `WOLF_SOURCE_HASH_MISMATCH`를 보고합니다. 이 경우 적용본의 CP932 바이트가 정확해도 작업본 검증이 실패할 수 있습니다.

### 재현

```powershell
cargo test --workspace --locked --manifest-path rust/app/Cargo.toml
npm run verify
npm run test:order
npm run benchmark:check
rust-anything app replay . --build rust/target/release/tsukuru-agent.exe --json
rust-anything app drift . --build rust/target/release/tsukuru-agent.exe --json
rust-anything map . --check
node scripts/benchmark-native-cli.js
```

마지막 명령은 Windows에서 로컬 `main`의 소스를 임시 디렉터리에 풀고 현재 의존성 잠금 파일과 일치하는지 확인한 뒤 Node CLI를 빌드합니다. 각 입력에 대해 두 구현을 새 프로세스로 번갈아 5회씩 실행합니다. 작업별 시간과 메모리는 Windows 프로세스 생성·종료 시각과 최대 작업 집합을 기준으로 측정합니다. 성능 비교 전후에 원본 해시, 결과 JSON의 고정 필드, 산출물과 폴백 로그를 확인합니다.

### Windows 측정 결과

로컬 `main`의 `fed9878`과 비교했습니다. 시간은 중앙값이며 메모리는 각 프로세스의 최대 작업 집합을 5회 측정한 중앙값입니다. MB는 1,000,000바이트입니다.

| 입력과 작업 | Node ms | Rust ms | 시간 단축 | Node MB | Rust MB | 메모리 감소 |
|---|---:|---:|---:|---:|---:|---:|
| RPG Maker MV 검증 | 1345.9 | 277.6 | 79.4% | 93.7 | 30.6 | 67.4% |
| Wolf 검증 | 657.7 | 49.6 | 92.5% | 79.5 | 9.8 | 87.7% |
| TyranoScript 검증 | 2151.4 | 559.0 | 74.0% | 110.6 | 36.5 | 67.0% |
| GDevelop 추출 | 562.1 | 56.9 | 89.9% | 80.2 | 13.6 | 83.0% |
| ASAR 적용 | 3936.2 | 1728.9 | 56.1% | 115.2 | 14.8 | 87.1% |
| NW.js 적용 | 5128.3 | 1954.9 | 61.9% | 167.6 | 10.7 | 93.6% |

모든 Rust 실행의 최대 작업 집합은 40 MB 미만이었습니다. `rust-anything` 5.2.0에서 기존 기록 58건은 Node와 Rust 모두 일치했고 기본 실행의 폴백과 건너뛴 사례는 0건이었습니다. 기존 기록은 별도 사례 목록이 없는 구형 형식으로 일부 출력 줄에 와일드카드를 허용합니다. 별도 CLI 계약 검사에서 PATH에 Node가 없는 환경과 작업별 전환, 보고서 내용, 오류 JSON, 재포장한 파일을 직접 확인했습니다.

Windows 격리 콘솔에서 Wolf 복사가 진행되는 동안 `CTRL_C_EVENT`를 전달했습니다. `E_OPERATION_CANCELLED` 결과 하나를 반환했고 원본 파일 1,204개와 기존 출력의 해시가 그대로였으며 임시 폴더가 남지 않았습니다.

설치된 Electron과 합성 ASAR를 사용한 `launchProbe`는 `exited-ok`로 종료했습니다. 격리된 프로필 확인, 하위 프로세스 종료, 임시 폴더 제거까지 확인했고 최종 ASAR에는 프로브 스크립트가 남지 않았습니다.

## 06·07단계

출발점은 로컬 `feat/rust-migration-phase0`의 `39d2f07`입니다. [TyranoScript와 공유 검증기](tyrano-validation-rs/src/lib.rs), [Wolf RPG](wolf-rs/src/lib.rs)는 Rust 라이브러리이며 [Node 어댑터](engine-napi-rs/src/lib.rs)를 통해 기존 TypeScript 구현과 직접 비교할 수 있습니다. 운영 CLI 라우팅 전환은 10단계에 예정되어 있습니다.

| Windows 검증 | 결과 |
|---|---|
| `cargo test --workspace --locked` | 19개 통과. 신규 라이브러리 rustfmt, Clippy 및 어댑터 release 빌드 통과 |
| `npm run verify`, `npm run test:order` | 각각 491개 통과. 신규 엔진을 호출하는 계약 테스트 18개 포함 |
| `npm run test:electron`, `npm run benchmark:check` | Electron 연동과 기존 성능 검사 6종 통과 |
| `rust-anything` 5.2.0 함수 검증 | 점수 계산 209건, Wolf 매핑 검사 224건의 기록 비교 통과. 추가 퍼즈 314건, 별도 입력 126건 일치 |
| `rust-anything app replay`, `app drift` | release CLI 58/58, Node 폴백 58/58, 드리프트 0건 |
| Cargo 공급망 검사 | 외부 크레이트 149개의 라이선스 허용 목록 검사 통과 |

아래 측정은 동일한 합성 데이터를 사용한 독립 프로세스 5쌍의 중앙값입니다. 검사 시간에는 Node와 Rust 사이의 인자 및 결과 변환이 포함됩니다. 전체 시간에는 입력 생성, 검사와 파일 스냅샷이 포함됩니다. 메모리는 각각의 Node 호스트에서 측정했습니다.

| 워크로드 | 검사 Node → Rust | 전체 Node → Rust | 최대 RSS Node → Rust |
|---|---:|---:|---:|
| TyranoScript 대사 4,000줄 | 11.55 → 6.62 ms | 40.28 → 39.68 ms | 59.20 → 57.85 MiB |
| Wolf 매핑 600개 | 252.95 → 9.53 ms | 261.98 → 20.91 ms | 60.16 → 58.34 MiB |

### 호환성 확인 사항

- Wolf v2는 사용자 결정에 따라 CP932로 저장합니다. 인코딩할 수 없으면 `E_ENCODING_UNREPRESENTABLE`을 반환하고 원본과 적용 대상 바이트를 보존합니다. v2·v3 혼합 프로젝트에서는 맵별 헤더를 사용합니다.
- Wolf `.extracteddata`는 압축 해제 후 MessagePack 바이트, 필드 순서 및 `sourceFile` 키를 Node와 대조했습니다. zlib 압축 바이트는 구현에 따라 달라집니다. Rust 추출 결과를 Node에서 적용하는 방향도 검사했습니다.
- 기존 Wolf manifest 생성기와 검증기는 단일 역슬래시의 해시 입력을 다르게 처리합니다. 해당 텍스트는 추출 직후에도 `WOLF_SOURCE_HASH_MISMATCH`로 보고될 수 있습니다. 이 동작은 이번 이식에서 재현됩니다.
- Wolf 헤드리스 경로는 암호화된 아카이브에 대해 경고하고 평문 맵을 처리합니다. 외부 WolfDec 실행기는 GUI가 제공하는 기능입니다.
- TyranoScript는 UTF-16 대사 좌표와 원본 바이트 위치를 대응시켜 혼합 개행도 보존합니다. 매핑은 파서가 원본에서 식별한 대사에만 적용합니다. CP932 정상 이중 바이트 조합 7,326개, 표현 불가 문자, 변경된 원본, 보호된 스크립트, 정션을 검사했습니다.
- `PORT_MAP.md`는 도구가 관리하는 영구 브리지 목록입니다. 검사용 브리지는 임시 폴더에 생성되므로 직접 작성한 크레이트의 실제 이식 현황은 이 문서와 계약 테스트에서 확인합니다. 기존 CLI 기록은 5.0.1 형식이며 5.2.0의 케이스 지문 파일이 없습니다.

### 재현

애플리케이션 폴더 `tsukuru-agent/`에서 실행합니다.

```powershell
npm run compile:cli
node scripts/verify-native-engine-gates.js
node scripts/benchmark-native-validation.js
cargo test --manifest-path rust/Cargo.toml --workspace --locked
```

게임 데이터 검증은 공개 합성 fixture로 수행했습니다. 실제 게임 플레이와 외부 감사는 별도입니다.

## 08단계 GDevelop

[GDevelop 엔진](gdevelop-rs/src/lib.rs)은 `data.js`의 `gdjs.projectData`에서 Text·BBText 필드를 추출하고 번역을 복사본에 적용합니다. 추출 결과와 번역본은 스테이징을 거쳐 게시합니다. [검증기](gdevelop-rs/src/verify.rs)는 기존 v1·v2 결과 형식과 사람용 요약을 제공합니다.

- 기본 모드에서 `code*.js`는 원본 바이트를 유지합니다. `experimentalGdevelopCodeStrings`가 켜지면 Oxc가 스크립트를 실행하지 않고 분석합니다. 생성된 객체의 `setString`·`setBBText` 호출에서 분류를 통과한 리터럴만 편집합니다. 한글·일본어·이모지를 포함한 편집 범위는 Node와 같은 UTF-16 코드 단위입니다.
- 문자열 리터럴이나 템플릿에 짝이 없는 서로게이트가 있으면 해당 파일 전체를 `gdevelop-code-report.json`에 기록합니다. 이전 Node 매핑이 이 파일을 가리키면 적용은 `E_MAPPING_CORRUPT`로 끝나고 기존 출력은 보존됩니다. Rust로 다시 추출하면 정상 스크립트와 `data.js`를 번역할 수 있습니다.
- Electron ASAR, NW.js ZIP, 디렉터리형 `package.nw`, PE에 덧붙인 ZIP에서 네이티브 추출·적용·재포장 후 Node로 읽어 번역 바이트를 대조했습니다. 보호 런타임, ASAR 외부 자원, PE 접두부와 원본 해시도 확인했습니다.
- `rust-anything record --from-tests`로 테스트에서 수집한 실제 호출 22건을 포함해 총 291건을 기록했습니다. 290건에서 Acorn과 결과가 일치했고, 1건은 사용자가 선택한 서로게이트 파일 차단 진단과 일치했습니다. 추가 퍼즈 191건과 별도 입력 94건은 모두 일치했습니다. 기록에 없는 문법 오류의 세부 문구는 파서에 따라 달라질 수 있습니다.
- `data.js`는 UTF-8의 JSON 객체를 전제로 합니다. JSON 값 자체에 짝이 없는 서로게이트 이스케이프가 있으면 프로젝트 데이터 파싱 오류를 반환합니다. 파일별로 건너뛰고 다른 번역을 계속하는 동작은 `code*.js` 분석에 적용됩니다.

동일 입력으로 Node와 Rust를 번갈아 실행한 독립 프로세스 5쌍의 중앙값입니다. `data.js`는 추출 텍스트와 생성 시각을 제외한 manifest의 해시를 대조했고, 코드 분석은 후보와 UTF-16 위치의 해시를 대조했습니다. 전체 시간에는 fixture 생성과 결과 확인이 포함됩니다.

| 워크로드 | 추출·분석 Node → Rust | 전체 Node → Rust | 최대 RSS Node → Rust |
|---|---:|---:|---:|
| `data.js` 텍스트 객체 1,000개 | 40.70 → 31.37 ms | 51.05 → 42.14 ms | 64.88 → 61.55 MiB |
| 생성 스크립트의 문자열 호출 1,000개 | 32.14 → 12.66 ms | 33.98 → 14.25 ms | 66.05 → 59.27 MiB |

Windows에서 `cargo test --workspace --locked` 21개와 `npm run verify`·`npm run test:order` 각각 503개가 통과했습니다. GDevelop 네이티브 계약 테스트 12개가 포함됩니다. rustfmt, Clippy, Electron 연동, CI 성능 검사 6종과 외부 크레이트 193개의 라이선스 검사도 통과했습니다. release CLI 기록 58건은 모두 Node 폴백에서 통과했고 드리프트는 0건입니다. 엔진의 Rust 실행 결과는 위의 함수 검사와 계약 테스트에서 확인합니다.

애플리케이션 폴더에서 GDevelop만 다시 검사할 수 있습니다.

```powershell
npm run compile:cli
node --test test/contract/rust-gdevelop-*.test.js
node scripts/verify-native-engine-gates.js gdevelop-rs
node scripts/benchmark-native-validation.js gdevelop-data
node scripts/benchmark-native-validation.js gdevelop-ast
```

## 09단계 · RPG Maker MV/MZ

`rpgmv-rs`가 MV/MZ 데이터와 이벤트 대사, 외부 CSV, YAML, 플러그인 파라미터를 추출하고 번역을 적용합니다. 검증기는 백업에 이미 있던 참조 오류와 새로 생긴 손상을 구분합니다. 리뷰는 화자·용어·원본 해시를, 복구는 미리보기와 기존 manifest 백업·교체를 지원합니다. 서비스의 진행률·취소와 파일 게시도 계약 검사에 포함합니다.

압축 매핑은 팩의 무결성 해시에 포함됩니다. 원래 Node가 사용한 기본 압축 수준과 Chromium zlib 사전을 Rust로 재현했습니다. 추출 옵션 11개 조합에서 원본 Node의 압축 바이트와 일치했습니다. 1,000개 액터를 가진 팩을 양방향으로 교차 패치하고 적용한 뒤 게임 파일까지 대조했습니다. 압축기 출처·라이선스는 `rpgmv-rs/src/formats/deflate/NOTICE.md`에 있습니다.

`rust-anything`의 두 함수 gate는 기록 입력 777개, 새 퍼징 입력 605개, 별도 검증 입력 131개를 통과했습니다. 검사 스크립트는 rust-anything이 생성하는 임시 브리지에서 실제 크레이트 함수를 호출합니다. 일반 release CLI는 10단계 라우팅 전까지 Node로 위임합니다. `verify-native-rpg-replay.js`는 테스트 프로세스에서만 RPG 호출을 네이티브 모듈로 연결해 고정 CLI 기록 58건을 모두 재생하고 실제 함수 호출 여부도 단언합니다. 기존 녹화본에서의 CLI 드리프트는 0건입니다.

실사용 한글 패치 작업 폴더의 매핑 20개, 매니페스트 24개, 백업 JSON 770개를 읽기 전용으로 대조했습니다. 814개 모두 값과 키 순서가 일치했습니다. 추출 대상 게임 JSON, 플러그인 레지스트리 또는 적용에 사용하는 백업 JSON에서 짝이 없는 UTF-16 서로게이트를 발견하면 파일명·행·UTF-16 열·코드 단위를 진단하고 게시 전에 중단합니다. 원본과 기존 출력이 보존되며, 정상 서로게이트 쌍은 허용합니다. 추출에서 단순 복사한 파일은 원래 바이트를 유지하며, 적용할 게임 JSON은 게시 전 구조 검사를 거칩니다. 표본과 검사 범위는 `specs/006-compact-rpg-extraction/verification.md`에 기록했습니다.

```powershell
npm run compile:cli
node --test test/contract/rust-rpg-*.test.js
node scripts/verify-native-engine-gates.js rpgmv-rs
node scripts/verify-native-rpg-replay.js
node scripts/benchmark-native-validation.js rpgmv
node scripts/run-benchmarks.js --profile ci --check --native-rpg
```

Windows x64, Node 24.14.0에서 `main`(`fed9878`)과 네이티브 RPG 실행을 5쌍 교대로 측정했습니다. 입력은 파일 48개, 이벤트 명령 1,200개였고 두 방식 모두 5회씩 CI 워크로드 6종을 통과했습니다. 첫 Rust 실행(전체 212.482 ms)을 포함한 중앙값입니다.

| RPG Maker CI 측정값 | main | Rust |
|---|---:|---:|
| 파싱 | 12.346 ms | 12.944 ms |
| 전체 | 83.139 ms | 70.755 ms |
| 최대 RSS | 57.211 MiB | 57.469 MiB |

이 환경에서 전체 실행 시간은 14.9% 줄었으며, 파싱은 0.598 ms, 최대 RSS는 0.258 MiB 증가했습니다. 계획의 전체 시간 기준(332.368 ms)과 메모리 상한(59.25 MiB)을 충족했습니다.

`npm run verify`와 `npm run test:order`는 각각 524개를 통과했습니다. Windows Electron 연동, Rust 워크스페이스 테스트 31개, rustfmt와 Clippy 경고 검사도 통과했습니다. Rust 공급망 검사는 외부 크레이트 205개의 라이선스를 확인했습니다.
