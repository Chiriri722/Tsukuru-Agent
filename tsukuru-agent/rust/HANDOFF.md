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
