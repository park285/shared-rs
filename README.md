# shared-rs

`iris-stack` Rust 서비스가 함께 쓰는 범용 크레이트 모음입니다. Iris API와 webhook SDK는 별도 저장소([iris-client-rs](https://github.com/park285/iris-client-rs))에서 관리합니다.

## 크레이트 목록과 설치

각 크레이트는 `crates.io`에 `iris-shared-*` 이름으로 배포하며 코드에서는 라이브러리 이름으로 가져다 씁니다.

| crates.io 패키지 | 라이브러리 이름 | 역할 |
|---|---|---|
| `iris-shared-cache` | `cache` | zero-`unsafe` SIEVE 축출 캐시, 동기·비동기 SingleFlight 요청 병합, 스코프 세대 펜스 |
| `iris-shared-envutil` | `envutil` | 불변 환경 스냅샷, `SecretString`, `FromStr` 파싱, dotenv 로더 |
| `iris-shared-healthprobe` | `healthprobe` | 컨테이너 HTTP/1.1·HTTP/3 상태 확인 실행기(`TargetUrl`, `ClientPool`, `ExitCode`) |
| `iris-shared-httputil` | `httputil` | `checked_add` 제한 본문 읽기와 HMAC 블라인딩 상수 시간 비교 |
| `iris-shared-h3` | `iris_h3` | `TrustAnchors`·`CanonicalIp`·풀듀플렉스 스트리밍 기반 HTTP/3 클라이언트·서버 |
| `iris-shared-jsonv` | `jsonv` | 단일 패스 RFC 8259 검증기, `serde::Deserializer`, `RawJson` |
| `iris-shared-kakaoformat` | `kakaoformat` | 단일 패스 `pulldown_cmark` 기반 KakaoTalk 평문 렌더러 |
| `iris-shared-logging` | `logging` | 논블로킹 `try_send` JSON 로거, `jiff` DST 시간대, 비밀 가림, 파일 회전 |
| `iris-shared-sqlitedb` | `sqlitedb` | Type-State(`Db<Owner>`/`Db<Attached>`) SQLite WAL 풀, 마이그레이션, 트랜잭션 |
| `iris-shared-workercontract` | `workercontract` | Stack Worker Contract v1 ADT 프로필, RAII 추적, 스트리밍 Prometheus 지표 |

```toml
[dependencies]
iris-shared-h3 = "0.2"
iris-shared-logging = "0.2"
```

```rust
use iris_h3::Client;
use logging::Config;
```

## 빌드와 검사

```sh
make rust
make rust-audit
bash scripts/ci/verify-tools.sh scan
bash scripts/ci/verify-tools.sh formal --require tla/SqliteWriterGate --require tla/SqliteWriteOutcome --require lean/WriterQueueOrder
```

형식 검증은 [쓰기 권한 이전](verification/tla/SqliteWriterGate/COVERAGE.md), [커밋 결과](verification/tla/SqliteWriteOutcome/COVERAGE.md), [대기열 순서](verification/lean/WriterQueueOrder/COVERAGE.md)를 다룹니다. 각 문서에 가정과 대조 시험을 기록했습니다.

`make rust`는 `cargo fmt` 확인, clippy 게이트, `cargo test --workspace --locked`를 실행합니다. `make rust-audit`는 `cargo audit`와 `cargo deny`를 실행합니다. 로컬 pre-push는 정확한 변경 범위에서 문서와 코드가 섞여도 영향받는 crate를 선택하며, 공통 설정 변경이나 `FULL_PRE_PUSH=true`는 전체를 검사합니다. 보안 검사는 선택 범위와 무관하게 전체를 유지합니다. crate 선택은 Cargo metadata의 일반·개발·조건부 의존성을 따라 소비자까지 포함하며 CI와 로컬이 같은 분류 함수를 씁니다. `make rust PACKAGES="iris-shared-jsonv iris-shared-logging iris-shared-workercontract"`처럼 직접 범위를 지정할 수도 있습니다.

## 크레이트별 설계 요약

- **`cache`**: 인덱스 슬랩 기반 zero-`unsafe` `SieveCache`(건수·바이트·단일 항목 상한, `Admit::{Evict, OnlyIfRoom}`, TTL 만료, `retain`/`retain_into`/`purge_expired_into`/`evict_one`, `EvictionReport`), 읽기 락 무경합 `ConcurrentSieveCache`(`RwLock` + Test-and-Set `AtomicBool`), `SyncFlight`(std) 및 `tokio` feature의 `SingleFlight`(`CancelPolicy::{DetachOnCancel, AbortWhenAbandoned}`, `WaitLimit::{Timeout, Deadline}`, `retain`, 패닉/취소 격리), `Generations`(SIEVE 기반 고정 상한 `written` 추적과 FNV-1a 64-stripe `commit` 펜스)를 제공합니다.
- **`envutil`**: `zeroize::Zeroizing<String>` 기반 `SecretString`(복제·평문 비교 금지, `Debug` 마스킹), `rustix::fs::open` 단일 오픈과 `0o7777` 권한 검사, 제네릭 `Env::parse<T: FromStr>`와 `Env::path`·`Env::secret`, `thiserror::Error`를 제공합니다.
- **`jsonv`**: `Syntax::STRICT`와 `Syntax::STRICT_EXACT` 단일 패스 파서·`serde::Deserializer` 및 `RawJson`을 제공합니다.
- **`httputil`**: `OnceLock<hmac::Key>` 랜덤 키로 HMAC-SHA256 블라인딩 후 `aws_lc_rs::constant_time::verify_slices_are_equal`로 비교하는 `constant_time_eq`와 `checked_add`·단일 청크 무복사 빠른 경로를 지원하는 `read_limited`를 제공합니다.
- **`kakaoformat`**: `pulldown_cmark` 단일 패스 스트리밍 `render`, `escape_markdown`, `code_ranges`를 제공합니다.
- **`logging`**: 단일 RFC 8259 JSON 형식(`TRACE`, `ryu`, `itoa`, 비유한 float `null`), span·event 중복 키 0건 병합, 논블로킹 `try_send(Bytes)` 파일 레인(`Stats::file_dropped`), `rustix::fs` 권한 검사, `jiff::tz::TimeZone` DST 지원, `Clock` 트레이트를 제공합니다.
- **`iris-h3`**: `TrustAnchors::{WebPki, PinnedLeaves}`, `CanonicalIp`와 `DialGuard::check(&self, CanonicalIp)`, `http_body::Body` 제네릭 `Server::serve`(스트림 오류 시 `finish()` 대신 즉시 reset), 풀듀플렉스 `Client::send`를 제공합니다.
- **`healthprobe`**: `http::Uri` 기반 `TargetUrl`과 `redact_raw_target`, `ClientPool`, `CliCommand`, `ExitCode`를 제공합니다.
- **`sqlitedb`**: `"/"`를 거부하는 `DbPath`, `Db<Owner>`(마이그레이션 가능)/`Db<Attached>` Type-State, `Options::validate()`, lock-free `AtomicBool` 인터럽트 가드를 제공합니다.
- **`workercontract`**: `jsonv::Syntax::STRICT_EXACT`와 `RawJson` 단일 패스 디코딩, `PositiveDuration`·`AttemptTimeout`·`QueueMaxAge`·`QueueCapacity` ADT, RAII `AttemptGuard`/`WorkerGuard`, `SampleTime` 단조 시계 staleness 판정, 계약 20종 메트릭 전부를 출력하는 zero-alloc 스트리밍 `Registry::write_prometheus`를 제공합니다. `QueueSampler::sample`은 해당 조회의 결과를 반환합니다. `latest()`는 완료된 조회 가운데 `SampleTime::mono`가 가장 늦은 시도의 상태를 유지합니다. 시각이 같으면 마지막에 완료한 조회를 따릅니다. 늦게 도착한 과거 성공은 최신 실패를 덮지 않으며, 마지막 성공 시각만 갱신할 수 있습니다.

## 라이선스

Apache-2.0 ([LICENSE](LICENSE)).
