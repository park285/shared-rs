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
iris-shared-h3 = "0.3.2"
iris-shared-logging = "0.2.3"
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

## 크레이트별 동작과 경계

| 라이브러리 | 동작과 경계 |
|---|---|
| `cache` | `SieveCache`는 항목 수·총 바이트·단일 항목 크기를 제한합니다. TTL 만료 순서가 유지되면 오래된 쪽에서 첫 유효 항목까지 검사합니다. `insert_at` 등으로 순서가 뒤바뀌면 전체를 검사하며, `purge_expired_into`의 수집 순서는 유지합니다. `ConcurrentSieveCache`는 `RwLock`으로 접근을 조정합니다. 같은 키의 초기화 함수는 동시에 실행될 수 있습니다. 작업 자체를 합칠 때는 `SyncFlight` 또는 `tokio` 기능의 `SingleFlight`를 사용합니다. `Generations`는 64개 스트라이프로 커밋을 조정합니다. |
| `envutil` | `Env::parse<T>`는 `FromStr`로 값을 해석하고 `Env::path`는 OS 경로를 보존합니다. `Env::secret`의 결과인 `SecretString`은 `Debug` 출력에서 값을 가리고 해제 시 내용을 지웁니다. |
| `jsonv` | `Syntax::STRICT`와 `STRICT_EXACT`는 이스케이프를 해석한 뒤 같은 객체 안의 중복 키를 거부합니다. 작은 객체는 키 목록을 사용하고, 커지면 해시 집합으로 전환합니다. 이스케이프가 없는 문자열은 원문에서 빌릴 수 있습니다. 건너뛴 필드와 `RawJson`에도 문자열, 숫자와 중복 키 검사를 적용합니다. |
| `httputil` | `read_limited`는 선언된 크기 하한과 실제로 수신한 바이트 합계를 검사합니다. 단일 `Bytes` 프레임은 그대로 반환하며 두 번째 유효 프레임에서 병합 버퍼를 만듭니다. `constant_time_eq`는 HMAC-SHA256 결과를 상수 시간에 비교합니다. |
| `kakaoformat` | `render`는 `pulldown_cmark` 이벤트를 처리합니다. `escape_markdown`은 줄 시작과 목록 번호를 구분하고, `code_ranges`는 원본의 코드 구간을 반환합니다. |
| `logging` | 이벤트와 스팬 필드를 JSON 객체로 병합합니다. 점으로 나눈 키에 빈 구간이 있으면 원래 이름을 보존합니다. 필드를 가리는 정책은 그룹화와 독립적으로 적용합니다. 파일 출력은 `try_send`를 사용하며 누락 횟수는 `Stats::file_dropped`로 확인합니다. |
| `iris_h3` | `TrustAnchors`와 `DialGuard`로 클라이언트 연결을 설정합니다. `Client::send`는 요청과 응답을 동시에 처리할 수 있고 `Server::serve`는 `http_body::Body`를 받습니다. |
| `healthprobe` | `TargetUrl`과 `redact_raw_target`은 진단 메시지에서 사용자 정보를 제거합니다. HTTP/3 설정을 재사용하고 `ClientPool`은 호스트·포트·서버 이름별로 클라이언트를 공유합니다. |
| `sqlitedb` | `Db<Owner>`가 마이그레이션을 맡고 `Db<Attached>`는 이미 준비된 DB에 연결합니다. 유휴 읽기 연결은 풀에서 분리한 뒤 잠금을 풀고 닫습니다. 사용 중인 연결과 쓰기 권한은 독립적으로 관리합니다. |
| `workercontract` | `Registry::metrics`와 `Registry::write_prometheus`는 한 번 수집할 때 작업자별 상태를 한 번씩 읽어 같은 20종의 지표를 구성합니다. 스트리밍 경로는 작업자별 관측값과 인코딩한 라벨을 보관합니다. `QueueSampler::sample`은 해당 조회 결과를, `latest()`는 완료한 조회 중 `SampleTime::mono`가 가장 늦은 시도의 상태를 반환합니다. 시각이 같으면 마지막에 완료한 조회를 따릅니다. 늦게 도착한 과거 성공은 최신 실패를 덮지 않으며 마지막 성공 시각만 갱신할 수 있습니다. |

### Linux 컨테이너의 정기 점검

서비스가 전용 PID·네트워크 네임스페이스에서 PID 1로 실행될 때 Tokio 런타임 안에서 `ContainerProbe::start(&env, &["https://127.0.0.1:30001/health"])`를 호출합니다. 반환한 가드를 서비스가 끝날 때까지 보관합니다. PID 1이 아닌 프로세스에서는 리스너를 열지 않고 `Ok(None)`을 반환합니다.

같은 컨테이너의 같은 사용자로 `healthcheck --container https://127.0.0.1:30001/health`를 실행합니다. 기동 시 지정한 인수와 순서가 모두 일치해야 합니다. 대상은 포트를 명시한 `127.0.0.1`의 HTTPS URL로 제한합니다. 인증이 필요하면 양쪽에서 URL 앞에 `--api-key-env`와 환경 변수 이름을 붙입니다. 키 값은 서비스 환경에서 읽으며 로컬 소켓으로 보내지 않습니다.

점검 전용 `iris_h3::ClientEndpoint`가 루프백 UDP 소켓 하나와 수신 버퍼를 유지합니다. 매번 새 HTTP/3 연결로 모든 대상을 확인하고 CA 파일을 다시 읽습니다. 한 클라이언트를 닫아도 소켓을 함께 쓰는 다른 클라이언트의 연결은 유지됩니다. 최대 네 호출을 동시에 처리합니다. 리스너 부재, 과부하, 응답 중단, 4초 기한 초과, 대상 중 하나의 실패는 점검 실패로 전달합니다. `--container`를 빼면 기존 단발 점검과 본문 조회를 사용할 수 있습니다. 이전 이미지로 복구할 때는 해당 버전의 점검 명령도 함께 복원합니다.

## 호출 시 주의할 점

- `Admit::OnlyIfRoom`은 만료된 항목을 정리할 수 있지만 유효한 다른 항목을 밀어내지 않습니다. 새 값의 저장 여부와 제거 사유는 `InsertOutcome`과 `EvictionReport`로 확인합니다.
- 비동기 `SingleFlight`에서 `FlightOptions::detach()`는 대기자가 떠나도 작업을 계속합니다. 모든 대기자가 `abort_when_abandoned()`를 선택하면 마지막 대기자가 떠날 때 작업을 취소할 수 있습니다. 대기 한도는 `with_timeout` 또는 `with_deadline`으로 지정합니다.
- `DbPath`에는 파일 이름을 포함한 정규화된 절대 경로를 전달합니다. 루트 경로 `/`나 상위 디렉터리로 이동하는 경로는 거부됩니다.
- `ExecutorTracker::start_workers`와 `begin_attempt`가 돌려주는 `WorkerGuard`와 `AttemptGuard`는 각각 작업자와 시도의 수명이 끝날 때까지 보관합니다. 가드가 해제되면 해당 집계에서도 빠집니다.

## 라이선스

Apache-2.0 ([LICENSE](LICENSE)).
