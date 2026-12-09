# Tsukuru Agent Rust 이식 인계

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
