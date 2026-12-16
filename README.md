# Tsukuru Agent

Tsukuru Agent는 RPG Maker MV/MZ, Wolf RPG, TyranoScript, GDevelop 게임에서 번역할 텍스트를 추출하고, 번역을 검증해 게임에 적용합니다. 자동화에는 **독립 실행형 Rust CLI**를, 폴더와 패치 파일을 직접 선택하려면 **Electron GUI**를 사용하세요. 두 프로그램은 같은 Rust 엔진을 사용합니다.

단일 폴더 게임뿐만 아니라 Electron `app.asar`와 NW.js `package.nw` 컨테이너로 패키징된 게임도 원본 아카이브를 건드리지 않고 별도 작업 복사본에서 안전하게 처리합니다.

## 설치 및 빌드

### Windows CLI ZIP 사용

`tsukuru-agent-2.5.0-win.zip`을 새 폴더에 풀고 그 폴더에서 PowerShell을 엽니다. ZIP에는 `tsukuru-agent.exe`, `LICENSE`, `NOTICE.md`, `THIRD-PARTY-NOTICES`가 들어 있습니다. 실행할 때 Node.js, Electron, Rust를 따로 설치할 필요가 없습니다. 아래 [사용법](#사용법)의 요청 파일로 시작하세요.

### 소스에서 빌드

개발 환경에는 Node.js 22.x 또는 24.x, npm 10.x 또는 11.x, Rust stable과 Cargo가 필요합니다. Windows에서는 MSVC용 Rust 도구 체인과 C++ 빌드 도구를 준비합니다.

```powershell
cd tsukuru-agent
npm ci
npm run verify
npm run build:cli
npm run verify:package
```

| 명령 | 용도 |
| --- | --- |
| `npm run build:native` | `rust/target/release/`에 CLI와 GUI용 Rust 실행 파일을 빌드합니다. |
| `npm run build:cli` | Windows에서 CLI와 고지문을 `dist-cli/win-unpacked/`에 모으고 `dist-cli/tsukuru-agent-2.5.0-win.zip`을 생성합니다. |
| `npm run verify:package` | 실행 파일·고지문과 ZIP을 대조하고 Windows에서 PATH를 비운 채 성공·실패 요청을 실행합니다. |
| `npm start` | Rust 엔진과 Electron 앱을 빌드한 후 GUI를 실행합니다. |
| `npm run verify` | 버전, 타입, 스타일, 복잡도, 회귀 테스트, 생성물과 공급망을 검사합니다. |

이전 TypeScript CLI와 결과를 비교할 때는 `npm run compile:cli`로 `.build/app`에 비교용 코드를 생성합니다.

## 사용법

### CLI

UTF-8 요청 파일이나 표준 입력(`stdin`)으로 작업 하나를 지정합니다. CLI는 표준 출력(`stdout`)에 결과 JSON 하나를 쓰고 진행 상황은 표준 오류(`stderr`)로 보냅니다. 종료 코드는 성공 시 0, 실패 시 1입니다. 아래 두 명령 중 하나만 실행하세요.

```powershell
# 요청 파일로 실행
.\tsukuru-agent.exe run --request .\request.json

# PowerShell 7에서 표준 입력으로 실행
Get-Content .\request.json -Raw -Encoding utf8 | .\tsukuru-agent.exe run --request -
```

소스에서 실행할 때는 `tsukuru-agent/`에서 `npm run --silent agent -- run --request request.json`을 사용할 수 있습니다.

### RPG Maker MV/MZ 작업팩 요청 예시 (`request.json`)

`projectPath`를 원본 게임 폴더로, `outputPath`를 원본 바깥의 새 작업 폴더로 바꾸세요. 아래 요청은 번역에 필요한 데이터만 추출합니다. 적용할 때는 작업팩을 `projectPath`로 지정하고 원본 게임을 `options.containerSourcePath`로 연결합니다.

```json
{
  "schemaVersion": 2,
  "operation": "extract",
  "format": "auto",
  "projectPath": "C:\\Games\\MyGame",
  "outputPath": "C:\\Translation\\MyGame_tsukuru",
  "profile": "standard",
  "options": { "translationPack": true },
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
| `recover` | 일반 폴더형 RPG MV/MZ의 기존 추출 매핑을 확인하고 매니페스트 재구축. 경량 RPG 작업팩은 원본에서 다시 추출 | `manifest.json` 또는 `options.dryRun`으로 변경 계획만 확인 |

### Electron GUI

첫 화면의 **RPG MV/MZ**와 **Wolf RPG**는 엔진별 작업 화면을 엽니다. **ASAR · NW.js · TyranoScript · GDevelop** 영역에서는 다음 순서로 작업합니다.

1. **추출**에서 게임 폴더를 선택합니다. 컨테이너를 추출하면 원본 옆에 이름이 `_tsukuru`로 끝나는 작업 폴더가 생깁니다. RPG Maker 게임의 텍스트와 매핑만 필요하면 **RPG 작업팩**을 선택합니다.
2. **JSON 패치**에서 작업 폴더와 UTF-8 JSON 파일을 선택합니다. 파일은 최대 8 MiB이며 패치 배열 또는 `patches` 배열이 있는 객체를 받습니다. 각 항목에 `manifest.json`의 `id`와 `hash`를 각각 `id`, `expectedHash`로 넣고 번역문은 `text`에 넣습니다.
3. **검증**으로 작업 폴더를 점검합니다. **적용**에서 작업 폴더를 고르고, 원본을 요청하면 추출에 사용한 게임 폴더를 지정합니다. 저장할 상위 폴더를 선택하면 그 아래에 `작업폴더명_Completed`가 생성됩니다.
4. 작업을 중단하려면 **취소**를 누르고 종료 메시지를 확인한 뒤 다음 작업을 시작하세요.

GUI에는 `tsukuru-agent-gui.exe`가 별도로 포함됩니다. 기존 외부 번역기와 Wolf 아카이브 처리 도구는 GUI에서만 사용하며 CLI ZIP에는 `exfiles/`가 들어 있지 않습니다.

세부 워크플로와 엔진별 파이프라인은 [아키텍처 문서](docs/architecture.md), [호환성 표](docs/compatibility.md), [오류 및 경고 코드 레퍼런스](docs/reference/error-warning-codes.md), [경량 RPG 번역 작업팩 계약](specs/006-compact-rpg-extraction/contracts/translation-pack.md), [원문 문맥·용어집 리뷰 계약](specs/004-review-preparation/contracts/review.md)을 참고하세요.

## 유의사항

- **원본 보존.** 모든 `extract`와 `apply`는 원본 게임 아카이브를 직접 덮어쓰지 않습니다. Electron ASAR나 NW.js 컨테이너, 경량 번역 작업팩을 `apply`할 때는 원본 게임 경로(`options.containerSourcePath`)와 별도의 출력 폴더(`outputPath`)를 지정해 새 복사본을 생성합니다.
- **번역문 검증.** 제어 코드와 자리표시자 누락, 빈 번역문, 인코딩 손상(`U+FFFD`)을 확인하세요. Wolf v2와 TyranoScript에서 원본이 CP932라면 같은 인코딩으로 저장합니다. CP932로 표현할 수 없는 한글 등이 있으면 `E_ENCODING_UNREPRESENTABLE` 오류와 함께 적용을 중단하고 기존 출력을 보존합니다.
- **보호 스크립트 및 실험 옵션.** GDevelop의 `code*.js`나 TyranoScript의 시스템 설정(`Config.tjs`)은 기본적으로 수정이 차단됩니다. GDevelop 정적 코드 문자열 추출(`experimentalGdevelopCodeStrings`), 폴더형 `package.nw`(`experimentalNwDirectory`), 실행 파일 결합형 ZIP(`experimentalNwAppendedZip`), 비정상 ASAR 재포장(`experimentalMalformedAsarRepack`)은 안전 경계를 확인한 뒤 별도 복사본에서만 명시적으로 켜야 합니다.
- **런타임 무결성 존중.** Electron 실행 파일의 ASAR 무결성 퓨즈(Integrity Fuse)가 활성화된 패키지는 해시 불일치 시 `apply`를 차단하며, 실행 파일 서명이나 퓨즈를 임의로 변조하거나 우회하지 않습니다.

## 라이선스

원저작물인 [Tsukuru Extractor (mvextractor) 2.3.0](https://github.com/gramedcart/tsukuru_extractor)(저작자 Sziya / gramedcart)을 기반으로 수정한 저작물이며, 원저작물과 동일하게 [GNU General Public License v3.0 (GPLv3)](LICENSE)으로 배포됩니다. 수정 고지는 [tsukuru-agent/NOTICE.md](tsukuru-agent/NOTICE.md)를 확인하세요.
