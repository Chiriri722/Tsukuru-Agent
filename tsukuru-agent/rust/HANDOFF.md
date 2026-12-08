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
