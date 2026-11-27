# Tsukuru Agent

Tsukuru Agent는 RPG Maker MV/MZ, Wolf RPG, TyranoScript, GDevelop 게임의 번역 텍스트 추출, 패치, 검증, 재적용을 자동화하는 헤드리스 CLI 및 Electron GUI 도구입니다. [Tsukuru Extractor](https://github.com/gramedcart/tsukuru_extractor) 2.3.0(GPLv3)의 추출·적용 로직을 UI와 분리된 서비스 계층으로 재구성하고, AI 에이전트와 CI 파이프라인에서 호출할 수 있는 JSON 요청·응답 인터페이스를 추가했습니다.

단일 폴더 게임뿐만 아니라 Electron `app.asar`와 NW.js `package.nw` 컨테이너로 패키징된 게임도 원본 아카이브를 건드리지 않고 별도 작업 복사본에서 안전하게 처리합니다.

## 설치 및 빌드

Node.js 22.x 또는 24.x, npm 10.x 또는 11.x가 필요합니다. 애플리케이션 코드는 `tsukuru-agent/` 하위 디렉터리에 있습니다.

```powershell
cd tsukuru-agent
npm ci
npm run verify
npm run compile:cli
```

- `npm run compile:cli`: TypeScript 소스를 `.build/app` 스테이징 경로로 컴파일합니다.
- `npm run verify`: 버전, 타입 검사, 순환 복잡도, 64개 테스트 스위트, 생성물 및 공급망 무결성을 한 번에 검증합니다.
- `npm start`: 기존 대화형 Electron GUI를 실행합니다.

## 사용법

CLI는 JSON 요청 파일이나 표준 입력(`stdin`)을 받아 다섯 가지 작업(`verify`, `extract`, `patch`, `apply`, `recover`)을 실행합니다. 표준 출력(`stdout`)에는 최종 결과 JSON만 출력되고 모든 진행 로그는 `stderr`로 분리됩니다.

```powershell
# 요청 파일로 실행
node .build/app/src/cli/main.js run --request request.json

# 표준 입력으로 실행
Get-Content request.json -Raw | node .build/app/src/cli/main.js run --request -
```

### 기본 요청 예시 (`request.json`)

```json
{
  "schemaVersion": 2,
  "operation": "extract",
  "format": "auto",
  "projectPath": "C:\\Games\\MyGame",
  "outputPath": "C:\\Output",
  "profile": "standard",
  "options": {},
  "patches": []
}
```

### 5대 작업 요약

| 작업 | 설명 | 출력 위치 |
| --- | --- | --- |
| `verify` | 읽기 전용 검사. 엔진 포맷, 매니페스트 해시, 줄 매핑, 컨테이너 무결성, 5축 검증 점수 및 원문 문맥 보고서(`options.review`) 확인 | 원본 변경 없음 |
| `extract` | 원본을 보존하며 엔진별 번역 대상 텍스트와 `manifest.json` 생성 (`options.translationPack: true` 지정 시 미디어·런타임을 제외한 경량 RPG 작업팩만 추출) | 엔진별 `Extract` 또는 지정한 `outputPath` |
| `patch` | 매니페스트 ID와 원문 SHA-256 해시를 대조해 추출된 텍스트 작업본만 수정하고 줄 매핑 갱신 | `manifest.json` 및 추출 텍스트 |
| `apply` | 스테이징에서 구조와 제어코드 무결성을 검증한 뒤 완성본 반영 (`Completed` 폴더 또는 별도 게임 복사본 생성) | `Completed` 또는 `outputPath` |
| `recover` | 외부에서 번역 TXT만 직접 수정해 매니페스트 해시가 오래된 RPG 작업팩의 매핑을 검증하고 새 매니페스트 재구축 | 새 `manifest.json` (기존 파일 백업) |

세부 워크플로와 엔진별 파이프라인은 [아키텍처 문서](docs/architecture.md), [호환성 표](docs/compatibility.md), [오류 및 경고 코드 레퍼런스](docs/reference/error-warning-codes.md), [경량 RPG 번역 작업팩 계약](specs/006-compact-rpg-extraction/contracts/translation-pack.md), [원문 문맥·용어집 리뷰 계약](specs/004-review-preparation/contracts/review.md)을 참고하세요.

## 유의사항

- **원본 보존.** 모든 `extract`와 `apply`는 원본 게임 아카이브를 직접 덮어쓰지 않습니다. Electron ASAR나 NW.js 컨테이너, 경량 번역 작업팩을 `apply`할 때는 원본 게임 경로(`options.containerSourcePath`)와 별도의 출력 폴더(`outputPath`)를 지정해 새 복사본을 생성합니다.
- **기계적 번역 무결성 차단.** 원문의 제어코드나 자리표시자가 누락되거나, 번역문이 빈 값으로 바뀌거나, 인코딩 손상(`U+FFFD`) 또는 Shift_JIS 표현 불가 문자가 발견되면 손실된 채로 덮어쓰지 않고 오류 코드(`E_ENCODING_UNREPRESENTABLE` 등)와 함께 중단합니다.
- **보호 스크립트 및 실험 옵션.** GDevelop의 `code*.js`나 TyranoScript의 시스템 설정(`Config.tjs`)은 기본적으로 수정이 차단됩니다. GDevelop 정적 코드 문자열 추출(`experimentalGdevelopCodeStrings`), 폴더형 `package.nw`(`experimentalNwDirectory`), 실행 파일 결합형 ZIP(`experimentalNwAppendedZip`), 비정상 ASAR 재포장(`experimentalMalformedAsarRepack`)은 안전 경계를 확인한 뒤 별도 복사본에서만 명시적으로 켜야 합니다.
- **런타임 무결성 존중.** Electron 실행 파일의 ASAR 무결성 퓨즈(Integrity Fuse)가 활성화된 패키지는 해시 불일치 시 `apply`를 차단하며, 실행 파일 서명이나 퓨즈를 임의로 변조하거나 우회하지 않습니다.

## 라이선스

원저작물인 [Tsukuru Extractor (mvextractor) 2.3.0](https://github.com/gramedcart/tsukuru_extractor)(저작자 Sziya / gramedcart)을 기반으로 수정한 저작물이며, 원저작물과 동일하게 [GNU General Public License v3.0 (GPLv3)](LICENSE)으로 배포됩니다. 수정 고지는 [tsukuru-agent/NOTICE.md](tsukuru-agent/NOTICE.md)를 확인하세요.
