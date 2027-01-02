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
| `iris-shared-llm` | `llm` | Gemini·Vertex AI, OpenAI Responses, Anthropic Messages의 요청·응답과 SSE 해석 |
| `iris-shared-logging` | `logging` | 논블로킹 `try_send` JSON 로거, 콘솔·systemd 저널 출력, `jiff` DST 시간대, 비밀 가림, 파일 회전 |
| `iris-shared-sqlitedb` | `sqlitedb` | Type-State(`Db<Owner>`/`Db<Attached>`) SQLite WAL 풀, 마이그레이션, 트랜잭션 |
| `iris-shared-templates` | `templates` | 메시지 명세 검증과 방별 렌더링, 선택 기능인 MiniJinja |
| `iris-shared-templates-sqlite` | `templates_sqlite` | SQLite 게시 이력, 롤백, 재기동 복원과 메모리 스냅샷 |
| `iris-shared-workercontract` | `workercontract` | Stack Worker Contract v1 ADT 프로필, RAII 추적, 스트리밍 Prometheus 지표 |

```toml
[dependencies]
iris-shared-h3 = "0.4.1"
iris-shared-logging = "0.4.1"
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

`make rust`는 `cargo fmt` 확인, 패키지별 기본 기능과 작업공간 전체 기능의 `cargo clippy --all-targets --locked -- -D warnings`, 패키지별로 기본 기능을 끈 `cargo clippy --locked --no-default-features -- -D warnings`, `cargo test --workspace --locked`를 실행합니다. `make rust-audit`는 `cargo audit`와 `cargo deny`를 실행합니다. 로컬 pre-push는 정확한 변경 범위에서 문서와 코드가 섞여도 영향받는 crate를 선택하며, 공통 설정 변경이나 `FULL_PRE_PUSH=true`는 전체를 검사합니다. 보안 검사는 선택 범위와 무관하게 전체를 유지합니다. CI와 로컬 모두 `jq`로 Cargo metadata의 일반·개발·빌드·조건부 의존성을 따라 소비자까지 선택합니다. `make rust PACKAGES="iris-shared-jsonv iris-shared-logging iris-shared-workercontract"`처럼 직접 범위를 지정할 수도 있습니다.

## 크레이트별 동작과 경계

| 라이브러리 | 동작과 경계 |
|---|---|
| `cache` | `SieveCache`는 항목 수·총 바이트·단일 항목 크기를 제한합니다. `insert_at` 등으로 TTL 만료 순서가 뒤바뀌어도 목록 중간에 만료 항목이 생길 수 있는 시각까지는 전체 검사를 건너뜁니다. `purge_expired_into`는 만료 항목을 최근에 넣은 순서로 돌려줍니다. `ConcurrentSieveCache`는 `RwLock`으로 접근을 조정합니다. 같은 키의 초기화 함수는 동시에 실행될 수 있습니다. 작업 자체를 합칠 때는 `SyncFlight` 또는 `tokio` 기능의 `SingleFlight`를 사용합니다. `Generations`는 64개 스트라이프로 커밋을 조정합니다. |
| `envutil` | `Env::parse<T>`는 `FromStr`로 값을 해석하고 `Env::path`는 OS 경로를 보존합니다. `Env::secret`의 결과인 `SecretString`은 `Debug` 출력에서 값을 가리고 해제 시 내용을 지웁니다. `read_protected`는 `FileAccess`로 고른 권한 조건에 맞는 파일만 크기 한도 안에서 읽습니다. `TrustedOwner`는 소유자가 root이거나 실행 사용자인 파일만 받고 경로의 심볼릭 링크를 거부하며, Linux 5.6 이상에서 동작합니다. `duration`은 `1m30s` 형식의 기간을 해석하고 출력합니다. |
| `llm` | `gemini`는 Vertex 주소·생성 응답·Decisions 오류를, `openai`와 `anthropic`은 구조화 출력과 스트림을 해석합니다. `Usage`에서 미보고 값은 `None`이며 `0`과 다릅니다. `ErrorKind`로 거절·한도·미완료·형식 오류를 구분합니다. |
| `jsonv` | `Syntax::STRICT`와 `STRICT_EXACT`는 이스케이프를 해석한 뒤 같은 객체 안의 중복 키를 거부합니다. 작은 객체는 키 목록을 사용하고, 커지면 해시 집합으로 전환합니다. 이스케이프가 없는 문자열은 원문에서 빌릴 수 있습니다. 건너뛴 필드와 `RawJson`에도 문자열, 숫자와 중복 키 검사를 적용합니다. |
| `httputil` | `read_limited`는 선언된 크기 하한과 실제로 수신한 바이트 합계를 검사합니다. 단일 `Bytes` 프레임은 그대로 반환하며 두 번째 유효 프레임에서 병합 버퍼를 만듭니다. `constant_time_eq`는 HMAC-SHA256 결과를 상수 시간에 비교합니다. |
| `kakaoformat` | `render`는 `pulldown_cmark` 이벤트를 처리합니다. `escape_markdown`은 줄 시작과 목록 번호를 구분하고, `code_ranges`는 원본의 코드 구간을 반환합니다. |
| `logging` | 이벤트와 스팬 필드를 JSON 객체로 병합합니다. 점으로 나눈 키에 빈 구간이 있으면 원래 이름을 보존합니다. 필드를 가리는 정책은 그룹화와 독립적으로 적용합니다. 파일 출력은 `try_send`를 사용하며 누락 횟수는 `Stats::file_dropped`로 확인합니다. 파일이 필요 없으면 기본 기능 `file`을 끄고 `Console::stdout`이나 `Console::stderr`를 사용합니다. `default-features = false`에 `file`만 켜면 시스템 zoneinfo만 읽고, 기본 기능 `tzdb-bundle`을 켜면 시간대 DB를 번들합니다. `civil_date`는 1970-01-01 기준 일수를 `(연, 월, 일)`로 바꿉니다. 콘솔의 시각은 항상 UTC입니다. `rust_log_filter`는 `RUST_LOG` 형식의 대상별 수준을 해석합니다. |
| `iris_h3` | `TrustAnchors`와 `DialGuard`로 클라이언트 연결을 설정합니다. `Client::send`는 요청과 응답을 동시에 처리할 수 있고 `Server::serve`는 `http_body::Body`를 받습니다. 재시도 여부를 직접 정하려면 `Connection::open`으로 헤더를 보낸 뒤 `OpenRequest::send`로 본문을 보냅니다. 헤더나 본문을 보내다 취소하면 스트림을 재설정합니다. 여러 클라이언트가 소켓을 함께 쓰는 `ClientEndpoint`는 `max_udp_payload_size`를 바꾼 설정을 첫 연결에서 거부합니다. 서버는 전체 연결 수와 한 주소의 연결 수(기본은 전체의 4분의 1)를 제한합니다. `ServerOptions`로 동시 요청 수, 읽는 중인 헤더 수, 쓰기 시간, 클라이언트 인증서 검증과 개인 키 권한을 정하고, `Server::handle`로 인증서를 바로 갱신하거나 활동 수치를 읽습니다. `ServerHandle::reload_certificates`는 파일을 읽는 동안 호출한 스레드를 멈춥니다. 클라이언트만 쓰면 `server`를, 인증서 고정이 필요 없으면 `x509`를 끌 수 있습니다. |
| `healthprobe` | `TargetUrl`과 `redact_raw_target`은 진단 메시지에서 사용자 정보를 제거합니다. HTTP/3 설정을 재사용하고 `ClientPool`은 호스트·포트·서버 이름별로 클라이언트를 공유합니다. |
| `sqlitedb` | `Db<Owner>`가 마이그레이션을 맡고 `Db<Attached>`는 이미 준비된 DB에 연결합니다. 유휴 읽기 연결은 풀에서 분리한 뒤 잠금을 풀고 닫습니다. 사용 중인 연결과 쓰기 권한은 독립적으로 관리합니다. `open_immutable`은 닫힌 DB만 읽기 전용으로 엽니다. |
| `templates` | `Contract`가 키별 변수, 샘플과 길이 제한을 검사합니다. `Catalog`는 언어와 서식이 같은 문구에서 방별 우선순위를 적용합니다. |
| `templates_sqlite` | `SqliteStore`가 묶음과 게시 순번을 함께 커밋합니다. 새 판본을 적용한 뒤에도 진행 중인 요청은 기존 스냅샷을 유지합니다. `OfflineStore`는 저장소를 연 프로세스가 없을 때 파일을 바꾸지 않고 게시본을 읽습니다. |
| `workercontract` | `Registry::metrics`와 `Registry::write_prometheus`는 한 번 수집할 때 작업자별 상태를 한 번씩 읽어 같은 20종의 지표를 구성합니다. `DiagnosticsEnvelope::write_prometheus`는 이미 만든 진단에서 같은 지표를 출력하며, 진단과 프로필의 작업자 목록이 다르면 `fmt::Error`를 반환합니다. 스트리밍 경로는 작업자별 관측값과 인코딩한 라벨을 보관합니다. `QueueSampler::sample`은 해당 조회 결과를, `latest()`는 완료한 조회 중 `SampleTime::mono`가 가장 늦은 시도의 상태를 반환합니다. 시각이 같으면 마지막에 완료한 조회를 따릅니다. 늦게 도착한 과거 성공은 최신 실패를 덮지 않으며 마지막 성공 시각만 갱신할 수 있습니다. 프로필만 검사하면 기본 기능 `http`와 `tokio`를 끌 수 있습니다. |

### LLM 프로토콜 전환

`iris-shared-gemini` 대신 `iris-shared-llm`을 사용합니다. 기존 `gemini::sse`는 `llm::sse`로, 나머지 `gemini::…`는 `llm::gemini::…`로 옮겼습니다. `UsageMetadata::usage()`로 공통 사용량을 얻은 뒤 `reported()`로 입력과 출력이 모두 보고됐는지 확인합니다.

게시 전에는 `make llm-snapshot OUT=<새 디렉터리>`로 Cargo 패키지에서 소스와 독립 빌드용 `Cargo.toml`을 추출합니다. Cargo가 이전 빌드를 재사용하지 않도록 소스의 수정 시각은 추출 시점으로 설정합니다. ChatBotRs·TwentyQ·Hololive의 `crates/iris-shared-llm`을 같은 결과물로 갱신한 뒤 각 봇에서 잠금 파일과 공유 크레이트의 재컴파일 여부를 확인합니다.

사본은 게시하지 않으며 `jsonv`는 crates.io에서 가져옵니다. `iris-shared-llm`이 게시되면 먼저 각 봇의 의존성을 게시 버전으로 전환하고 잠금 파일을 갱신한 뒤 사본과 해당 워크스페이스 항목을 제거합니다.

`llm::sse::Decoder`는 Gemini 이벤트 원문을 보존합니다. `feed` 후 `next_event`로 비우고 본문이 끝나면 `finish` 후 남은 이벤트를 읽습니다. 이벤트 한도에는 구분자를 넣지 않지만 스트림 한도에는 수신한 모든 바이트를 넣습니다. 이벤트 이름이 필요한 Responses·Messages에는 `llm::sse::named::Decoder`를 사용합니다.

`llm::openai`와 `llm::anthropic`의 `structured_request`는 도구 없는 비스트리밍 요청을 만들고, `structured_response`는 정상 종료한 응답의 텍스트와 사용량을 돌려줍니다. Responses는 중간 설명을 포함한 모든 메시지의 형식을 검증하고, `final_answer`가 있으면 그 메시지만 답으로 선택합니다. 거절·출력 한도 초과 시에도 사용량을 기록하려면 `structured_response_with_usage`에 콜백을 넘깁니다. 유효한 사용량이 있으면 결과 판정 전에 한 번 호출합니다. Messages의 입력과 캐시 토큰 합계가 `i64` 범위를 넘으면 사용량을 전달하지 않습니다. 누락된 토큰 수는 추정하지 않습니다.

호출자가 텍스트를 업무 스키마로 검증해야 합니다. 특히 Messages에서는 일부 길이·개수 제약이 설명으로 바뀝니다. 인증, HTTP 전송, 기한, 재시도, 비용 계산과 지표는 각 서비스가 맡습니다.

### 메시지 템플릿과 SQLite 게시 이력

봇에서 메시지 키와 변수, 서식을 정의하고 Git의 기본 문구를 `Bundle`로 만듭니다. YAML의 루트 선택과 점 구분 키 변환은 각 봇에서 처리합니다. [현황 메시지 예제](templates-sqlite/examples/status.rs)는 임시 DB에 기본 문구를 넣고 한 방의 변경을 미리 본 뒤 게시하고 롤백합니다.

```sh
cargo run --locked -p iris-shared-templates-sqlite --example status
cargo test --locked -p iris-shared-templates -p iris-shared-templates-sqlite --all-features
```

#### 문구 검증과 렌더링

`Key`는 이름, 언어와 서식의 조합입니다. `Contract::new`에 키별 `Spec`을 등록합니다. `Contract::validate`는 모든 키의 기본 문구를 요구하고 알 수 없는 키, 중복 범위, 빈 본문과 잘못된 변수를 거부합니다. 검증에 성공한 `Catalog`는 SQLite 없이도 쓸 수 있습니다.

- `Spec::simple`은 `{name}`을 한 번만 치환합니다. 변수 이름은 영문자나 밑줄로 시작하며 숫자도 이어질 수 있습니다. 대소문자를 구분합니다. `required`는 본문에 반드시 들어갈 이름이고 `optional`은 생략할 수 있는 이름입니다. 본문에서 사용한 변수에는 문자열, 숫자 또는 불리언 값을 전달합니다. 사용자 입력에 포함된 중괄호는 그대로 출력됩니다.
- `samples`에 빈 값과 실제 값이 든 예시를 등록하면 모든 범위를 검증할 때 렌더링합니다. 기본 원문 한도는 16 KiB, 출력 한도는 64 KiB입니다. 봇에서 글자 수와 말풍선 분할을 별도로 확인합니다. 기존 호출과 비교할 때 쓸 수 있는 `fill_legacy`는 알 수 없거나 닫히지 않은 변수를 보존합니다.
- `minijinja` 기능을 켜고 `Spec.engine`을 `Engine::MiniJinja`로 설정한 키는 샘플이 필요합니다. 등록한 최상위 변수의 참조를 검사하고 렌더링할 때 미정의 변수, 실행량과 출력 크기를 제한합니다. 조건문이 있는 본문에서 필수 변수의 실제 출력은 분기별 샘플로 확인하세요. 자동 이스케이프는 꺼져 있습니다. 신뢰할 수 있는 편집자에게만 허용하고, 표시해도 되는 필드만 전달하세요.
- 한 답장을 만들 때 `store.snapshot()`을 한 번만 호출합니다. `snapshot.for_room(room, "ko", "plain")`에서 `render(&message)` 또는 `render_key(name, &args)`를 여러 번 호출해도 같은 버전을 읽습니다. 방별 문구가 없으면 같은 언어와 서식의 전역 문구, 기본 문구 순으로 선택합니다. 렌더링 과정에는 SQL 조회가 없습니다.

#### 게시와 복구

봇마다 로컬 전용 디렉터리에 절대 경로로 `templates.db`를 지정합니다. `SqliteStore`는 `Db<Owner>`를 사용합니다. 관리 API가 운영자와 방별 권한을 확인하고 인증한 주체를 `Operation.actor`에 넣습니다.

| 작업 | 동작 |
|---|---|
| `create`와 `open` | 최초 설치 시에만 `create`로 새 파일에 1번을 게시합니다. `open`은 마지막 게시본을 검증합니다. 누락된 파일, 게시 이력이 없는 DB, 호환되지 않는 명세는 기동 오류로 처리합니다. |
| `preview`와 `publish` | 현재 묶음을 복제하고 새 묶음 ID를 부여한 뒤 편집합니다. `preview`는 쓰기 없이 검사합니다. `publish`는 후보를 다시 검증하고 기준 순번을 비교한 뒤 묶음 전체와 이력을 한 트랜잭션에서 저장합니다. 커밋을 확인한 뒤 스냅샷을 교체합니다. |
| `Bundle::rebase` | 새 기본 문구와 출처 위에 기존 전역·방별 변경을 유지합니다. 게시 전에 `preview`로 사라진 키와 변수 충돌을 확인합니다. 재정의를 해제하려면 해당 행을 제외해 새로 게시합니다. |
| `history`와 `bundle_at` | 이력은 `before` 미만의 순번을 최신순으로 조회합니다. 과거 순번으로 당시의 기본 문구와 변경분을 함께 읽습니다. |
| `rollback` | 과거 순번의 전체 묶음을 현재 명세로 재검증한 뒤 기존 묶음을 참조하는 새 순번을 추가합니다. |
| `operation`, `status`, `reconcile` | 작업 ID로 게시 결과를 찾고 저장 순번, 적용 순번과 동기화 실패 횟수를 확인합니다. 30초마다 순번을 대조하며 수동으로도 다시 읽을 수 있습니다. 검증이 실패하면 마지막 정상본을 유지합니다. |

`Operation.expected_generation`에는 편집을 시작한 순번을 넣습니다. `Conflict`가 발생하면 최신 버전을 다시 읽고 변경을 병합합니다. 동일한 작업 ID와 같은 요청을 재전송하면 최초 결과를 받습니다. 같은 ID에 다른 요청을 보내면 `OperationConflict`가 발생합니다. 커밋 결과를 확정할 수 없으면 작업 ID로 이력을 조회하며, 확인이 안 되면 `CommitUnknown`을 반환합니다. 이때는 같은 작업 ID로 확인하거나 재시도합니다.

`close`는 복제한 저장소에도 적용됩니다. 이미 받은 스냅샷은 계속 읽을 수 있습니다. 게시 이력과 원문은 수정하거나 삭제하지 않으므로 봇별로 백업과 저장 공간을 관리하세요.

#### API와 워커가 같은 호스트에서 실행되는 경우

[채널 알림 예제](templates-sqlite/examples/channel_worker.rs)는 API 역할을 하는 프로세스가 문구를 게시한 뒤 별도 워커 프로세스에서 두 서식을 묶어서 렌더링합니다.

```sh
cargo run --locked -p iris-shared-templates-sqlite --features minijinja --example channel_worker
```

1. API만 `SqliteStore`를 엽니다. 최초 설치와 재기동 모두 `SnapshotPublisher::open(directory)`로 게시 디렉터리를 잠그고 `store.attach_publisher(publisher).await`로 현재 게시본을 내보냅니다. 이후 게시와 롤백은 커밋된 최신 스냅샷을 같은 디렉터리의 임시 파일에 쓰고 동기화한 뒤 `templates.snapshot.json`으로 원자적으로 교체합니다.
2. 워커는 `TemplateReader::open(directory, contract).await`로 시작합니다. API와 같은 명세와 필터로 파일을 검증한 뒤 `reader.snapshot()`에서 읽습니다. 워커에는 SQLite 파일이나 마이그레이션 권한이 필요 없습니다. API가 중지된 동안에도 유효한 게시본이 있으면 기동할 수 있습니다.
3. 빠른 반영이 필요하면 API에서 연결 전에 `publisher.subscribe()`를 호출합니다. 이 프로세스 내부의 수신기로 전달되는 순번을 애플리케이션이 Valkey 등에 발행하고, 워커에서는 알림을 받으면 `reader.refresh().await`로 최신 파일을 읽습니다. 알림 연결은 선택 사항입니다. API와 워커는 30초마다 각각 내보내기와 읽기를 재시도합니다.
4. `publish`와 `rollback`은 SQLite에 기록된 게시 결과를 반환합니다. 파일 쓰기에 실패해도 커밋은 유지됩니다. `store.status()`의 `stored_generation`, `applied_generation`, `exported_generation`과 `export_failures`를 확인하고 `store.reconcile().await`로 배포를 재시도할 수 있습니다. `exported_generation`은 마지막으로 내보내기에 성공한 순번입니다. 워커의 적용 순번은 `reader.snapshot().generation`으로 별도 확인합니다.
5. 워커는 이전 순번, 동일 순번의 다른 내용, 명세 불일치나 손상된 파일을 거부하고 마지막 정상본을 유지합니다. `reader.refresh_failures()`로 실패 횟수를 확인합니다. 최초 기동 때 유효한 파일이 없으면 오류를 반환합니다. 프로세스 간 반영에는 시차가 있으므로 한 발송 묶음은 스냅샷 한 개로 처리합니다.

봇별로 SQLite 디렉터리와 분리된 로컬 게시 디렉터리를 사용합니다. 절대 경로를 지정하고 소유자만 쓸 수 있게 합니다. 새 디렉터리의 요청 권한은 `0750`, 파일 권한은 `0640`입니다. 파일에는 모든 방과 채널의 원문이 포함되므로 읽을 수 있는 그룹을 제한하세요. 컨테이너에서는 파일 교체를 볼 수 있도록 **디렉터리 전체를 워커에 읽기 전용으로 마운트**합니다. 게시 파일 한도는 JSON 인코딩 후 64 MiB입니다.

#### 채널별 문구와 서식

- `Scope::Channel(id)`와 `Scope::Room(id)`는 ID가 같아도 별개입니다. `for_channel`은 같은 언어와 서식의 채널별 문구, 전역 문구, 기본 문구 순으로 선택합니다. `0002_channel_scope.sql`은 기존 방 식별자와 게시 이력을 보존합니다.
- `plain`과 `richtext`를 각각 명세에 등록하고 `Contract::require_channel_variants()`를 호출하면 동일한 이름과 언어에 선언한 모든 서식에 같은 채널의 재정의가 있어야 합니다. `snapshot.render_batch(&requests)`는 입력 순서대로 항목별 `Result`를 반환합니다.
- `minijinja` 기능을 켜고 `Contract::with_jinja_filters(register)`로 프로젝트 필터를 등록합니다. 등록 함수는 `fn(&mut templates::minijinja::Environment<'_>)` 형태입니다. API와 워커 양쪽에서 동일한 함수를 사용하세요. 본문 한도가 64 KiB인 기존 시스템은 `Spec.max_source_bytes`를 `64 * 1024`로 지정합니다.
- `message_strings`처럼 애플리케이션의 별도 포맷 인자가 들어 있는 단문은 키에 네임스페이스를 포함하고 `Engine::Literal`을 사용하면 중괄호까지 그대로 읽을 수 있습니다. 네임스페이스와 인자 개수 검증은 기존 애플리케이션에서 유지합니다.

### Linux 컨테이너의 정기 점검

서비스가 전용 PID·네트워크 네임스페이스에서 PID 1로 실행될 때 Tokio 런타임 안에서 `ContainerProbe::start(&env, &["https://127.0.0.1:30001/health"])`를 호출합니다. 반환한 가드를 서비스가 끝날 때까지 보관합니다. PID 1이 아닌 프로세스에서는 리스너를 열지 않고 `Ok(None)`을 반환합니다.

같은 컨테이너의 같은 사용자로 `healthcheck --container https://127.0.0.1:30001/health`를 실행합니다. 기동 시 지정한 인수와 순서가 모두 일치해야 합니다. 대상은 포트를 명시한 `127.0.0.1`의 HTTPS URL로 제한합니다. 인증이 필요하면 양쪽에서 URL 앞에 `--api-key-env`와 환경 변수 이름을 붙입니다. 키 값은 서비스 환경에서 읽으며 로컬 소켓으로 보내지 않습니다.

점검 전용 `iris_h3::ClientEndpoint`가 루프백 UDP 소켓 하나와 수신 버퍼를 유지합니다. 매번 새 HTTP/3 연결로 모든 대상을 확인하고 CA 파일을 다시 읽습니다. 한 클라이언트를 닫아도 소켓을 함께 쓰는 다른 클라이언트의 연결은 유지됩니다. 최대 네 호출을 동시에 처리합니다. 리스너 부재, 과부하, 응답 중단, 4초 기한 초과, 대상 중 하나의 실패는 점검 실패로 전달합니다. 명령의 전체 기한은 4초이며, 각 대상은 리스너가 연결을 받은 때부터 3.75초 안에 응답해야 합니다. 이 기한을 넘긴 대상은 URL과 `deadline exceeded`로 오류에 표시합니다. `--container`를 빼면 기존 단발 점검과 본문 조회를 사용할 수 있습니다. 이전 이미지로 복구할 때는 해당 버전의 점검 명령도 함께 복원합니다.

## 호출 시 주의할 점

- `Admit::OnlyIfRoom`은 만료된 항목을 정리할 수 있지만 유효한 다른 항목을 밀어내지 않습니다. 새 값의 저장 여부와 제거 사유는 `InsertOutcome`과 `EvictionReport`로 확인합니다.
- 비동기 `SingleFlight`에서 `FlightOptions::detach()`는 대기자가 떠나도 작업을 계속합니다. 모든 대기자가 `abort_when_abandoned()`를 선택하면 마지막 대기자가 떠날 때 작업을 취소할 수 있습니다. 대기 한도는 `with_timeout` 또는 `with_deadline`으로 지정합니다.
- `SingleFlight<K, T, C>::start_with()`는 호출 즉시 작업을 시작하거나 같은 키의 실행에 합류합니다. 반환된 `FlightContext::data()`는 같은 실행의 대기자와 작업이 함께 쓰는 `C`의 기본값으로 시작합니다. 비용이 큰 상태는 `OnceLock`으로 한 번만 초기화할 수 있습니다. 대기용 Future를 버리면 대기에서 빠집니다. 모든 대기자가 취소에 동의하고 마지막 대기자까지 떠나면 별도 실행기에 넘긴 작업도 `is_abandoned()`로 실행 직전에 취소 여부를 확인할 수 있습니다. 이미 시작한 동기 작업을 강제로 멈추지는 않습니다. `retain`으로 분리하거나 취소한 뒤 같은 키로 시작한 실행은 이전 상태를 물려받지 않습니다.
- `DbPath`에는 파일 이름을 포함한 정규화된 절대 경로를 전달합니다. 루트 경로 `/`나 상위 디렉터리로 이동하는 경로는 거부됩니다.
- `ExecutorTracker::start_workers`와 `begin_attempt`가 돌려주는 `WorkerGuard`와 `AttemptGuard`는 각각 작업자와 시도의 수명이 끝날 때까지 보관합니다. 가드가 해제되면 해당 집계에서도 빠집니다.

## 라이선스

Apache-2.0 ([LICENSE](LICENSE)).
