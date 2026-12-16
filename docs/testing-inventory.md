# Tsukuru Agent 검증·테스트 인벤토리 및 계약 스니펫

이 문서는 간결한 [README.md](../README.md)와 분리해 개발·CI 설치 정책, 테스트 커버리지 하한선, 스키마 검증 JSON 계약 스니펫, 전체 `node:test` 인벤토리를 관리합니다.

## 설치 및 검증 정책

개발 검증에는 Node.js 22.x 또는 24.x, npm 10.x 또는 11.x, Rust stable과 Cargo를 사용합니다. Windows용 패키지는 MSVC 도구 체인으로 빌드합니다.

개발 환경에서는 `npm install`로 의존성 변경을 반영할 수 있습니다. CI와 릴리스 검증에서는 반드시 `npm ci`를 사용해 추적된 lockfile을 그대로 재현하고, `npm run verify`와 `npm run verify:package`로 코드·테스트·패키지 계약을 확인합니다.

```powershell
cd tsukuru-agent
npm ci
npm run verify
npm run check:layer-boundaries
npm run check:rust-supply-chain
cargo test --workspace --locked --manifest-path rust/Cargo.toml
npm run test:order
```

Windows에서 GUI와 CLI 패키지를 검증합니다. 각 명령이 스테이징 폴더를 공유하므로 순차 실행합니다.

```powershell
npm run test:electron
npm run test:packaged-gui
npm run build:cli
npm run verify:package
```

`npm test`는 83개 테스트 파일에서 현재 522개 검사를 실행합니다. 이 inventory 수치는 top-level `test(...)` 선언 기준이며 nested subtest는 실행 결과에서 별도로 집계됩니다. 테스트는 책임별 디렉터리로 나뉘며 `test/helpers/`에는 공유 fixture·snapshot·INV-01~06 추적표만 둡니다. `npm run test:coverage`는 같은 suite의 전체 내장 coverage를 측정하고, `npm run test:coverage:core`는 안정화된 schema/path/transaction 경계에 core coverage 하한선 line 70%, branch 50%, function 85%를 적용합니다. `npm run test:order`는 고정 seed로 파일 순서를 섞어 재현 가능한 순서 의존성 검사를 수행합니다. Windows CI의 `npm run test:electron`은 실제 Electron에서 sandbox preload와 양방향 IPC뿐 아니라 RPG/Wolf 추출·적용 요청, 설정 저장·닫기, 화면 전환, Rust 작업자 취소 및 ASAR·TyranoScript·GDevelop 패치 결과의 CLI 일치를 추가 검증합니다.

## 스키마 검증 계약 스니펫

### v1 요청 예시

<!-- contract-example:request:1 -->
```json
{
  "schemaVersion": 1,
  "operation": "extract",
  "format": "auto",
  "projectPath": "C:\\Games\\MyGame",
  "outputPath": "C:\\Output",
  "profile": "standard",
  "options": {},
  "patches": []
}
```

### v1 결과 예시

<!-- contract-example:result:1 -->
```json
{
  "ok": true,
  "format": "rpgmv",
  "artifacts": ["C:\\Games\\MyGame\\www\\data\\Extract"],
  "stats": { "files": 4, "entries": 43, "textBytes": 12345, "elapsedMs": 210 },
  "warnings": [],
  "error": null
}
```

### v2 verify 요청 예시

<!-- contract-example:request:2 -->
```json
{
  "schemaVersion": 2,
  "operation": "verify",
  "format": "auto",
  "projectPath": "C:\\Games\\ElectronMZ",
  "outputPath": "C:\\Games\\ElectronMZ_working",
  "profile": "standard",
  "options": {
    "verifyDepth": "deep",
    "humanSummary": true
  },
  "patches": []
}
```

### v2 ASAR apply 요청 예시

<!-- contract-example:request:2 -->
```json
{
  "schemaVersion": 2,
  "operation": "apply",
  "format": "auto",
  "projectPath": "C:\\Games\\ElectronMZ_working",
  "outputPath": "C:\\Games\\ElectronMZ_translated",
  "profile": "standard",
  "options": {
    "containerSourcePath": "C:\\Games\\ElectronMZ",
    "launchProbe": true,
    "launchTimeoutMs": 3000
  },
  "patches": []
}
```

## 테스트 인벤토리

- `test/contract/build-chain.test.js` — staging compile, target metadata, output 정리 allowlist, 패키지 입력 격리
- `test/contract/ci-contract.test.js` — 지원 런타임, CI workflow, 계층 구조, 문서 inventory, generated/package drift 계약
- `test/contract/cli-snapshot.test.js` — 5개 operation의 성공·실패 request/result, stdout·stderr·exit-code 스냅샷
- `test/contract/corpus-workflow.test.js` — 사설 실제 샘플 입력과 경로가 제거된 공개 구조/플레이테스트 결과 계약
- `test/contract/electron-security.test.js` — 보안 BrowserWindow factory, preload 전용 renderer, CSP·고정 route·fatal 정책
- `test/contract/fixture-catalog.test.js` — 합성 fixture 엔진·wrapper 범위와 canonical 트리 해시
- `test/contract/gui-localization.test.js` — 일회성 안전 i18n과 텍스트 전용 번역 계약
- `test/contract/gui-markup.test.js` — 시맨틱 버튼·접근 가능한 이름·문서 언어·설정 label 계약
- `test/contract/gui-styles.test.js` — SCSS 생성·모션·포커스·진행 바·패널 전환 계약
- `test/contract/gui-theme.test.js` — 불투명 테마 표면·유효 토큰·첫 페인트 팔레트 계약
- `test/contract/layer-boundaries.test.js` — 코어·엔진·헤드리스 CLI와 Electron 계층 간 순환 참조 차단 계약
- `test/contract/performance-contract.test.js` — 엔진·컨테이너 benchmark 자원 지표, 기준선, worker/stream 경계 계약
- `test/contract/rust-container-parity.test.js` — `container-rs` Rust/napi와 Node Electron ASAR·NW.js ZIP/디렉터리/PE-appended ZIP·디렉터리·provenance 동등성 계약
- `test/contract/rust-core-policy-parity.test.js` — `core-policy-rs` Rust/napi와 Node 스키마·경로·자원·진단·번역 린트·사전 1,000건 퍼즈 동등성 계약
- `test/contract/rust-core-runtime-parity.test.js` — `core-runtime-rs` Rust/napi와 Node 원자적 트랜잭션·Electron fuse·PE `INTEGRITY/ELECTRONASAR`·Authenticode·`rpgTranslationPack` 동등성 계약
- `test/contract/rust-gdevelop-profile-parity.test.js` — AST 후보, UTF-16 범위, 파일 단위 진단과 보호 경로 검사
- `test/contract/rust-gdevelop-service-parity.test.js` — GDevelop 추출·복사본 적용·매핑과 오류 시 출력 보존 검사
- `test/contract/rust-gdevelop-verify-parity.test.js` — 검증 점수·진단과 ASAR 및 NW.js 패키지 4종 왕복 검사
- `test/contract/rust-native-cli.test.js` — Node 없는 Rust CLI 5개 작업, 오류·기존 전환 변수 무시, 검토 보고서 보호, ASAR·NW.js 재연결, Wolf·Tyrano CP932 보존
- `test/contract/rust-rpg-apply.test.js` — 번역 적용 결과, CSV·플러그인 출력 바이트와 취소 시 롤백
- `test/contract/rust-rpg-extract.test.js` — MV/MZ 추출 옵션, 백업과 압축 매핑의 Node 대조
- `test/contract/rust-rpg-formats.test.js` — 레거시 매핑·CSV 인코딩·YAML·암호화 에셋의 바이트 호환성
- `test/contract/rust-rpg-pack-parity.test.js` — 1,000개 항목을 담은 팩의 Node ↔ Rust 교차 패치 및 적용
- `test/contract/rust-rpg-review-recovery.test.js` — 리뷰 문맥·용어·해시와 manifest 복구 모드
- `test/contract/rust-rpg-validation.test.js` — RPG 데이터 참조와 플러그인 원본 검증
- `test/contract/rust-tyrano-parity.test.js` — TyranoScript 추출·검사·적용, UTF-16 위치와 UTF-8·Shift_JIS 출력 바이트 비교
- `test/contract/rust-validation-parity.test.js` — 공유 점수·진단 정렬·보호 경로와 파일 차이 계산 비교
- `test/contract/rust-wolf-apply-parity.test.js` — Wolf 바이너리 검증·복사본 적용·CP932 보존과 실패 시 원본 보존 검사
- `test/contract/rust-wolf-extract-parity.test.js` — Wolf 맵 추출·MessagePack 바이트·Node 적용기 호환성 검사
- `test/contract/rust-supply-chain.test.js` — Rust `Cargo.lock` GPL-3.0-only 호환 라이선스 및 공급망 정책 계약
- `test/contract/supply-chain.test.js` — dependency·외부 바이너리·vendored asset inventory, notice drift, release checksum·manifest·SBOM 계약
- `test/contract/version-identity.test.js` — canonical version, package/repository identity, GUI 링크와 archive 이름 정합성
- `test/contract/versioned-schema.test.js` — request/result/manifest/provenance v1·v2, option 조합, 예제·문서·migration 계약
- `test/e2e/agent-workflows.test.js` — v2 verify 구조 보고서·점수·human summary, RPG 번역 사전 patch/apply·manifest recover, nested ASAR extract→patch→apply→repack, 원본/provenance/출력 안전 가드
- `test/e2e/cli-operations.test.js` — CLI 5개 operation의 stdout JSON·exit code와 RPG/Wolf round-trip
- `test/integration/atomic-text-replace.test.js` — `Extract` 문자열 일괄 변경과 버전 번역 이식의 staging·commit·rollback·binary 보존
- `test/integration/bounded-fuzz.test.js` — 고정 seed line mapping·Wolf binary offset bounded fuzz
- `test/integration/compat.test.js` — `package.nw`, GDevelop loose/NW.js provenance와 copy-only apply
- `test/integration/core.test.js` — ASAR staging/round-trip·unpacked 표식 보존, limits/symlink/path traversal, RPG JSON·참조·manifest, Wolf 바이너리 매핑, Tyrano KS/TJS·인코딩 구조 검증
- `test/integration/corpus-runner.test.js` — 실제 샘플 카탈로그 검증·해시·공개 결과 경로 비노출
- `test/integration/electron-lifecycle.test.js` — 추적된 번역기 자식 프로세스 트리의 timeout·종료 시 완전 정리
- `test/integration/electron-preload.test.js` — 실행된 preload allowlist·이벤트 격리와 IPC sender/payload/path/URL 정책
- `test/integration/gui-adapter.test.js` — GUI apply adapter의 legacy IPC 진행률·알림 계약
- `test/integration/launch-profile.test.js` — 실제 Electron 프로필·세션 격리, 기존 세이브 보존, 자식 프로세스 종료와 실패 거부
- `test/integration/manifest-recovery.test.js` — 빈 값·중복 ID·대형 mapping manifest 복구 경계
- `test/integration/patch-mappings.test.js` — 누락 좌표·미수정 이웃 중첩·경로 별칭 거부, 실패 시 바이트 보존, v1 읽기 호환
- `test/integration/project-convert.test.js` — 프로젝트 변환의 확장자 없는 파일 보존, 경로 경계, 원자적 rollback
- `test/integration/rpg-review.test.js` — 원문 문맥·용어집·계약·비공개 출력·취소·원본 보존
- `test/integration/rpg-smoke.test.js` — MV/MZ extract→번역→apply 합성 round-trip과 custom output conflict·atomic force 교체
- `test/integration/rpg-translation-pack.test.js` — 선택 추출, Live2D 자산 보존, 원본 재연결, 매핑 인증과 취소 rollback
- `test/integration/rpg-translation-validation.test.js` — 사전·GUI 저장 rollback, 원문 제어코드 lint, 최종 JSON/YAML/plugin/CSV 검증, 충돌 집계와 읽기 전용 품질 진단
- `test/integration/runtime.test.js` — Electron fuse, PE 내장 ASAR 해시, Authenticode, 비ASCII 경로, opt-in launch probe
- `test/integration/translation-dictionary.test.js` — 대형·중복·stale hash·빈 값 번역 사전 경계
- `test/integration/tyrano.test.js` — Tyrano KS span, source snapshot, 보호 경계와 Shift_JIS 손실 차단
- `test/integration/wolf-smoke.test.js` — 합성 `.mps`의 offset·길이·NUL 보존 extract/apply round-trip
- `test/unit/archive-path.test.js` — archive traversal, NUL, drive, 긴 경로, Unicode·대소문자 충돌
- `test/unit/atomic.test.js` — 파일·산출물 그룹·디렉터리 원자적 교체와 복구 오류 인과성
- `test/unit/cli-dispatcher.test.js` — 5개 operation의 주입형 단일 라우팅과 미등록 작업 거부
- `test/unit/cli-entrypoint.test.js` — 주입형 request I/O, 인수 parsing, 단일 stdout JSON 직렬화와 오류 변환
- `test/unit/complexity-gate.test.js` — TypeScript AST 기반 함수별 순환 복잡도 상한과 중첩 함수 독립 집계
- `test/unit/container-registry.test.js` — 불변 container adapter registry, 공통 archive 정책, thin 호환 API 경계
- `test/unit/css-rule-diff.test.js` — CSS 규칙 보존과 미디어 컨텍스트 이동 분류
- `test/unit/diagnostics.test.js` — 절대 경로 redaction과 원자적 opt-in 진단 보고서
- `test/unit/electron-update.test.js` — 업데이트 semver schema, timeout, offline·invalid-response 분리
- `test/unit/engine-registry.test.js` — 요청/탐지 포맷 호환성 매트릭스와 불변 엔진 capability registry
- `test/unit/error-catalog.test.js` — 오류 코드 중복·오탈자·미등록 리터럴과 정규화 계약
- `test/unit/external-binary-policy.test.js` — 번들 실행 파일 SHA-256 허용과 변조 거부
- `test/unit/gui-cancellation.test.js` — 단일 GUI 작업의 취소 소유권과 typed IPC·adapter 연결
- `test/unit/gui-worker.test.js` — 메인 이벤트 루프 분리, 공유 취소, staging·자식 프로세스 종료 정리
- `test/unit/http-client.test.js` — HTTPS/loopback, timeout, redirect allowlist, response-size 정책
- `test/unit/operation-context.test.js` — 성공·예외·중첩·병렬 context 격리와 전역 singleton 제거
- `test/unit/operation-handlers.test.js` — 독립 5-operation handler·engine-family registry 경계와 엔진별 workspace 경로 정책
- `test/unit/operation-runtime.test.js` — 명시적 runtime dependency, AbortSignal·timeout, 취소 시 output transaction 보존
- `test/unit/path-safety.test.js` — 경로 포함 판정, 결정적 전체 파일 열거, 정션 추적 거부
- `test/unit/release-zip.test.js` — CLI 배포 ZIP의 고정 timestamp·정렬·바이트 재현성과 빌드 후처리 계약
- `test/unit/resource-policy.test.js` — 파일·바이트·임시 공간 사전 측정과 요청별 자원 제한
- `test/unit/schema-detect.test.js` — v1/v2 schema 및 nested engine detection
- `test/unit/style-drift.test.js` — SCSS/CSS 바이트 동기와 stale 생성본 검출
- `test/unit/test-temp.test.js` — 테스트 전용 임시 루트의 경계 검증과 완전 제거
- `test/unit/translation-lint.test.js` — 토큰·자리표시자와 진단 상한, 이벤트/페이지/indent 경계, 의미 검사 한계
- `test/unit/translator-pipeline.test.js` — 번역 provider 별칭·대상 파일 경계·메모리 기반 줄 배치 회귀
- `test/unit/validator-policy.test.js` — 검증 점수·이슈 severity registry·결정적 정렬·엔진별 보호 경로 정책
- `test/unit/workspace-transaction.test.js` — 성공 전 최종 경로 비노출, force backup, rollback, 실패 commit 복구
