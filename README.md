# shared-rs

`iris-stack` Rust 서비스가 함께 쓰는 범용 크레이트 모음입니다. Iris API와 webhook SDK는 별도 저장소([iris-client-rs](https://github.com/park285/iris-client-rs))에서 관리합니다.

## 크레이트 목록과 설치

각 크레이트는 `crates.io`에 `iris-shared-*` 이름으로 배포하며 코드에서는 라이브러리 이름으로 가져다 씁니다.

| crates.io 패키지 | 라이브러리 이름 | 역할 |
|---|---|---|
| `iris-shared-envutil` | `envutil` | 불변 환경 스냅샷, 로컬 dotenv, 비밀 파일 로더 |
| `iris-shared-gotext` | `gotext` | Go 호환 Duration·float64·Unix 밀리초 포맷과 파싱 |
| `iris-shared-healthprobe` | `healthprobe` | 컨테이너 HTTP/1.1·HTTP/3 상태 확인 실행기 |
| `iris-shared-httputil` | `httputil` | 크기 제한 HTTP 본문 읽기와 상수 시간 비교 |
| `iris-shared-h3` | `iris_h3` | TLS 1.3 기반 HTTP/3 over QUIC 클라이언트·서버 |
| `iris-shared-jsonv` | `jsonv` | 엄격한 JSON 문법 검사기와 스트리밍 방문자 |
| `iris-shared-kakaoformat` | `kakaoformat` | Markdown을 KakaoTalk 평문으로 변환하는 렌더러 |
| `iris-shared-logging` | `logging` | JSON 구조화 tracing 로거, 비밀 값 가림, 파일 회전 |
| `iris-shared-sqlitedb` | `sqlitedb` | SQLite WAL 단일 쓰기·읽기 풀, 마이그레이션, 트랜잭션 |
| `iris-shared-workercontract` | `workercontract` | Stack Worker Contract v1 프로필, 진단, Prometheus 지표 |

```toml
[dependencies]
iris-shared-h3 = "0.1"
iris-shared-logging = "0.1"
```

```rust
use iris_h3::Client;
use logging::Config;
```

## 오류 표시 규칙

모든 크레이트의 오류는 `Display`에 자기 층의 문맥만 적고 원인은 `source()`로 잇습니다. `iris_h3` 오류가 원인만 감쌀 때는 종류 이름(`h3 request failed`, `invalid h3 configuration` 등)을 표시합니다. 오류 사슬을 한 줄로 남기려면 `source()`를 `: `로 이어 씁니다. `logging`은 tracing 필드에 `&dyn std::error::Error`로 넘긴 오류를 이 형식으로 직렬화하므로 오류는 `error = %error` 대신 `error = &error as &dyn std::error::Error`로 남깁니다. `sqlitedb::Error::Joined`는 모아 둔 오류마다 사슬 전체를 `; `로 이어 표시하며 `source()`를 돌려주지 않습니다.

## 빌드와 검사

```sh
make rust
make rust-audit
bash scripts/ci/verify-tools.sh scan
```

`make rust`는 `cargo fmt` 확인, clippy 게이트, `cargo test --workspace --locked`를 실행합니다. `make rust-audit`는 `cargo audit`와 `cargo deny`를 실행합니다.

## kakaoformat (`iris-shared-kakaoformat`)

봇이 KakaoTalk 평문으로 보낼 Markdown을 렌더합니다.

| 진입점 | 설명 |
|---|---|
| `kakaoformat::render` | Markdown 문자열을 KakaoTalk 평문으로 렌더 |
| `kakaoformat::escape_markdown` | Markdown 특수 문자 이스케이프 |
| `kakaoformat::code_ranges` | 입력을 빌리는 `CodeRange` 목록 반환 |

파서는 `pulldown-cmark` 0.13.6(기본 기능 끔)을 씁니다. `kakaoformat/testdata/go-oracle.jsonl`의 회귀 기록 6,679건으로 렌더·이스케이프·코드 범위 일치를 검증합니다.

- 코드 스팬과 `*\u{200b}` 같은 보존 표지는 자리표를 종류별로 건너뛰어 복원하므로 입력 글자가 사용자 영역 문자(U+E000 부근)와 섞이지 않습니다.
- 재귀 렌더러의 스택 오버플로를 막기 위해 블록과 인라인 중첩이 128단계를 넘으면 입력을 그대로 돌려줍니다. 목록은 목록과 항목이 한 단계씩 차지해 약 63단계까지 렌더합니다.
- 입력에 없는 사용자 영역 문자 둘을 고를 수 없거나 입력이 `⸺`·`⸻`·`꙳`·`⸿`를 모두 담으면 입력을 그대로 돌려줍니다. 폼 피드(`\x0c`)가 들어 있으면 단독 `\r` 보정을 건너뜁니다.
- 링크 글자와 주소가 대소문자만 다를 때 주소만 남기는 판정은 단순 대소문자 접기를 씁니다(`ς`·`σ`, `ſ`·`s`는 같고 `İ`·`i`, `ı`·`i`는 다름).
- 짝 없는 `~~`가 많은 입력도 선형 시간에 처리합니다(release 빌드 기준 `~~a ` 25,000번 반복 19 ms, 100,000번 반복 72 ms).

## gotext (`iris-shared-gotext`)

Go 표준 라이브러리 형식과 호환되는 시간·실수 표기와 시각 변환을 제공합니다.

| 진입점 | 호환 대상과 동작 |
|---|---|
| `gotext::duration::format(Duration)` | 음수 아닌 기간을 `time.Duration.String` 형식으로 표기 |
| `gotext::duration::parse(&str) -> Option<i64>` | `time.ParseDuration` 형식 파싱(나노초, 소수 부분은 정수 계산으로 나노초 미만 버림) |
| `gotext::float::format_g(f64)` | `strconv.FormatFloat(f, 'g', -1, 64)` 표기(`NaN`·`+Inf`·`-Inf` 포함) |
| `gotext::float::format_json(f64)` | JSON float64 표기(유한하지 않으면 `None`, `-0.0`은 `-0`) |
| `gotext::time::unix_milli(SystemTime) -> i64` | Unix epoch 기준 밀리초(1970년 이전은 내림) |

최단 자릿수 실수 표기는 원래 값으로 왕복하는 후보 가운데 동률일 때 짝수 자릿수를 고릅니다. `gotext/testdata/go-oracle.tsv`의 기준 기록 14,732건으로 모든 함수의 출력을 검증합니다.

## jsonv (`iris-shared-jsonv`)

JSON 문서를 엄격하게 검사하는 검증기와 스트리밍 방문자입니다. 중복 키(이스케이프 해제 후 비교), 잘못된 UTF-8, 외톨이 서로게이트, 제어 문자, 뒤따르는 값을 거부합니다. 깊이와 수 범위는 `Syntax { max_depth: u8, numbers }`로 정합니다.

| 진입점 | 정책 |
|---|---|
| `validate(&str)`, `validate_bytes(&[u8]) -> Result<&str, Invalid>` | `Syntax::SERDE`: 중첩 127단계(`serde_json` 한도와 동일), `1e400`처럼 `f64`로 유한하지 않은 수 거부 |
| `Syntax::validate(&str)` | 호출자가 정한 깊이(최대 255)와 `Numbers::Finite`·`Numbers::Unbounded` 적용 |
| `Syntax::parse(&str, &mut impl Visit)` | 같은 검사를 수행하며 값을 `Visit`에 전달(이름·문자열은 이스케이프 해제, 수는 원문) |

`validate_bytes`는 UTF-8 검증과 문법 검사를 한 번에 끝내고 검사한 `&str`을 돌려주므로 `serde_json` 디코딩 전단으로 쓸 수 있습니다. `validate`는 트리를 만들지 않는 경로로 컴파일됩니다. 값 모델과 직렬화는 두지 않으며 소비자는 `serde_json`을 쓰거나 `Visit`로 자기 트리를 만듭니다.

`Invalid`는 거부한 바이트 위치(`offset()`)와 이유(`reason()`, `Reason`)를 담고 `invalid JSON at byte offset 3: unexpected character or end of input` 형식으로 표시합니다. `Visit::scalar`가 값을 거부하려면 `Rejected`를 돌려주며 그 값이 시작한 위치의 `Reason::Rejected`가 됩니다. `jsonv/testdata/go-jsontext.tsv`의 기록 3,222건으로 깊이 255·`Unbounded` 정책과 `validate_bytes` 판정을 검증합니다.

## iris-h3 (`iris-shared-h3`)

TLS 1.3·`aws-lc-rs`·ALPN `h3`를 고정한 HTTP/3 over QUIC 클라이언트·서버 계층입니다. 키 교환은 하이브리드 양자내성 `X25519MLKEM768`을 먼저 제안하고 상대가 지원하지 않으면 P-384, X25519, P-256 순으로 내려갑니다(`rustls` 0.23.48 기본값). QUIC 전송 매개변수는 `QuicSettings`로 정하며 `QuicSettings::STACK`은 초기 패킷 1200바이트, keep-alive 10초, idle 60초입니다.

| 진입점 | 역할 |
|---|---|
| `iris_h3::client_config`, `Client::new(config, ClientOptions)` | 출처당 연결 하나를 재사용하는 HTTP/3 클라이언트 |
| `Server::bind(&ServerOptions)`, `Server::serve(handler, shutdown) -> Drained` | 인증서 자동 재적재와 종료 기한 제어를 갖춘 HTTP/3 서버 |
| `load_roots`, `parse_roots`, `Roots::from_der`, `Verifier::new` | CA 신뢰 목록 적재와 커스텀 인증서 검증기 |
| `candidates`, `resolve`, `connect` | IPv4·IPv6 교차 후보 선택과 순차·시차 연결 |

### 클라이언트 동작

- 출처 하나에 연결 하나를 재사용하며 GOAWAY나 `H3_REQUEST_REJECTED`로 처리되지 않은 요청은 새 연결로 한 번 다시 보냅니다.
- 동시에 연결이 필요한 요청들은 dial을 차례로 기다립니다. 앞선 dial이 성공하면 그 연결을 함께 쓰고 실패하면 다음 요청이 다시 dial합니다.
- 재연결은 주소 패밀리별 UDP endpoint를 다시 씁니다. 멈춘 endpoint(`EndpointStopping`)는 해당 dial을 실패로 돌려준 뒤 버려 다음 dial이 새로 만듭니다. `Client::close`는 응답 본문이 아직 연결을 잡고 있어도 연결과 진행 중인 dial을 즉시 끊고 캐시한 endpoint도 놓습니다. 닫은 뒤의 `send`는 dial 없이 `Kind::Closed`로 실패합니다.
- 이름 조회 결과는 `candidates`가 선호 패밀리(IPv6 리터럴이 아니면 IPv4)부터 IPv4·IPv6를 번갈아 최대 4개 후보로 줄입니다. 앞 후보가 주소 문제(dial guard 거부, 로컬 소켓·연결 시작 실패, QUIC handshake 시간 초과, QUIC `CONNECTION_REFUSED`)로 실패하면 바로, 250 ms 안에 연결되지 않으면 그때 다음 후보를 시작합니다. 인증서·ALPN·기타 QUIC 오류처럼 상대가 응답한 실패는 다른 후보를 시도하지 않고 끝냅니다.
- `ClientOptions::handshake_timeout`은 이름 조회, dial guard 확인, QUIC handshake, h3 설정까지 dial 전체에 걸리며 초과 시 `Kind::TimedOut`을 반환합니다. `ClientOptions::server_name`이 `None`이면 `host`로 인증서 이름을 확인합니다.
- 응답 헤더 한도는 64 KiB이며 초과 시 `Kind::Failed`로 실패합니다. 응답 본문 `RecvBody`는 `http_body::Body`를 구현합니다. 호출별 컨텍스트나 요청 전체 제한 시간은 두지 않으므로 호출자가 future를 drop하거나 `tokio::time::timeout`으로 감쌉니다.

### 서버와 인증서 검증

- handler는 `http::Request<RequestBody>`를 받아 `http::Response<Bytes>`를 돌려줍니다. 요청 extensions의 `RemoteAddr`는 상대 주소이며 IPv4-mapped IPv6 주소는 IPv4로 정규화합니다.
- 응답에 `Content-Length`가 없으면 본문 길이로 채웁니다(1xx·204·304 제외). 1xx·204·304와 HEAD 응답에는 본문을 보내지 않으며 HEAD의 `Content-Length`는 원래 본문 길이로 유지합니다. 요청 헤더 한도는 1 MiB입니다.
- `ServerOptions::header_read_timeout`은 헤더 수신 기한, `body_read_timeout`은 본문 읽기 기한(`Kind::TimedOut` + `H3_REQUEST_CANCELLED` STOP_SENDING), `max_connections`는 동시 연결 상한입니다. QUIC handshake와 h3 제어 스트림 설정은 합쳐 10초 안에 끝나야 합니다. `reload_interval`이나 `header_read_timeout`이 0이거나 `body_read_timeout`이 `Some(Duration::ZERO)`이거나 `reload_interval`이 현재 시각에 더할 수 없을 만큼 크면 `Server::bind`가 `Kind::Config`로 거절합니다.
- `shutdown` future가 끝나면 그 출력(`tokio::time::Instant`)을 종료 기한으로 삼습니다. 종료 중 새 연결은 바로 거절하고 handshake 중인 연결은 끊습니다. 연결마다 GOAWAY를 보낸 뒤 진행 중 요청과 응답 ACK를 마치고 닫습니다. 모두 끝나면 `Drained::Complete`, 기한 초과로 강제 종료하면 `Drained::Forced { requests, deliveries }`를 돌려줍니다. 종료 중 GOAWAY 뒤에 도착한 요청은 `H3_REQUEST_REJECTED`로 거절합니다.
- 응답을 끝내지 못하고 버려지는 요청 스트림은 FIN 대신 reset합니다. handler 시작 전이면 `H3_REQUEST_REJECTED`, 시작 뒤면 `H3_INTERNAL_ERROR`이며 클라이언트는 각각 `Kind::Unprocessed`와 `Kind::Failed`로 받습니다. 1 MiB 헤더 초과로 h3가 431을 직접 답한 스트림은 FIN으로 닫습니다.
- 상대가 스트림을 끊어도 handler future는 취소되지 않으므로 오래 걸리는 handler는 `tokio::time::timeout`으로 감쌉니다. handshake 실패는 `tracing::debug!`, handler 패닉은 `tracing::error!`로 남깁니다.
- 인증서는 `reload_interval`(기본 `DEFAULT_RELOAD_INTERVAL` 30초)마다 `spawn_blocking`에서 다시 읽습니다. 실패하면 이전 인증서를 유지하고 같은 오류는 한 번만 경고합니다. CA·서버 인증서·키 파일은 `O_NONBLOCK`으로 정규 파일만 열며 1 MiB를 넘으면 거부합니다(심볼릭 링크 추적).
- CA 묶음에 서버 leaf 인증서가 직접 들어 있으면 발급자 확인 없이 이름·유효 기간·서버 용도(EKU)만 확인해 신뢰합니다(`HEALTHCHECK_CA_CERT_FILE` leaf 지정 배포 지원). 그 밖의 인증서와 `Roots::from(Arc<RootCertStore>)`는 webpki 검증을 씁니다. 클라이언트 인증서(mTLS)와 시스템 신뢰 저장소 기본값은 지원하지 않습니다.

## healthprobe (`iris-shared-healthprobe`)

Iris 스택 서비스 전용 컨테이너 상태 확인 실행기입니다. 바이너리의 일반 `fn main`에서 `ExitCode::from(healthprobe::run_main(&args, &mut stdout, &mut stderr))`로 호출합니다. `run_main`은 자체 current-thread tokio 런타임을 띄우므로 이미 도는 tokio 런타임 안에서 호출하면 패닉합니다.

- 인자 형식은 `<url> [url...]`, `--api-key-env <env> <url> [url...]`, `--body <url>`, `--body-api-key-env <env> <url>`이며 종료 코드는 성공 0, 실패 1, 사용법·빈 환경 변수 이름 2입니다.
- API 키는 `X-API-Key` 헤더로 보내고 `http`는 HTTP/1.1, `https`는 `iris-h3` HTTP/3으로 확인합니다. 다른 인증 방식이나 TCP TLS 대상에는 쓰지 않습니다.
- 여러 URL은 동시에 확인하며 첫 실패가 나머지를 취소합니다. 확인 기한은 4초, 응답 본문 한도는 64 KiB입니다. `https` 연결은 모든 확인이 끝난 뒤 한꺼번에 닫으며 CONNECTION_CLOSE 전송을 최대 100 ms 기다리므로 전체 실행 시간은 길게 4.1초까지 걸릴 수 있습니다.
- 리다이렉트를 따라가지 않고 3xx를 실패로 봅니다. 상태가 2xx가 아니면 본문을 읽지 않고 바로 실패합니다.
- `https`에는 `HEALTHCHECK_CA_CERT_FILE`이 필수이며(시스템 신뢰 저장소 미사용) `HEALTHCHECK_SERVER_NAME`을 지원합니다. `HEALTHCHECK_CLIENT_CERT_FILE`·`HEALTHCHECK_CLIENT_KEY_FILE`이 설정되어 있으면 오류로 거절합니다. TLS 설정은 첫 `https` 확인 시 블로킹 스레드에서 한 번 만들어 재사용합니다.
- `http`는 풀린 주소를 차례로, `https`는 `iris-h3` 후보 규칙대로 최대 4개 주소를 시도합니다.
- 환경 값은 `envutil::Env` 규칙대로 앞뒤 공백을 제거하며 UTF-8이 아니면 종료 코드 1 오류를 냅니다.
- URL의 userinfo(`user:pass@`)는 `Host`·요청 대상·오류 문구에서 모두 뺍니다.

## workercontract (`iris-shared-workercontract`)

Stack Worker Contract v1 구현 크레이트입니다. 프로필 적재와 해시, 작업자별 설정 해석, 프로필 파일 감시, 큐 표본 수집, 진단 봉투(`GET /diagnostics/workers`), Prometheus 지표 출력을 맡습니다. 계약 고정 자료는 `workercontract/testdata/stack-worker-contract/v1/`에 있습니다.

| 진입점 | 역할 |
|---|---|
| `load_profile_from(identity, &env)` | `envutil::Env` 스냅샷에서 `STACK_WORKER_PROFILE_FILE`·`STACK_WORKER_PROFILE_SOURCE_FILE` 적재 |
| `LoadedProfile::decode_settings` | 닫힘 안에서 `set.decode::<T>("worker")`로 작업자 설정 해석(미해석 작업자 남으면 실패) |
| `ProfileFileChecker::new`, `run` | 프로필 파일 변경·오류 주기 감시 |
| `QueueSampler::new`, `sample`, `run` | 큐 깊이 표본 수집 |
| `RegistryBuilder::new`, `register`, `seal` | 등록 봉인 후 `Registry` 생성 |
| `Registry::diagnostics`, `metrics`, `response` | 진단 봉투·지표 스냅샷·`http::Response<Bytes>` 생성 |
| `write_prometheus`, `shape_problems`, `Counters`, `ExecutorTracker` | Prometheus 텍스트 출력과 RAII `Workers`·`Attempt` 실행 추적 |

- `ProfileFileChecker::run`과 `QueueSampler::run`은 무한 반복이므로 호출자가 태스크로 띄우고 종료 시 중단합니다. 프로세스 환경을 그대로 읽으려면 `Env::from_process()`를 넘깁니다.
- 프로필은 64 KiB 이하 정규 파일만 `O_NOFOLLOW|O_NONBLOCK`으로 열며 해시는 읽은 바이트의 SHA-256입니다. BOM, 중복 키, 뒤따르는 값, 알 수 없는 필드, `1.0`·`1e0` 같은 정수 토큰, 유한하지 않은 수(`1e400`), 빠진 nullable 필드, 작업자 집합 불일치, 객체 자리의 배열을 거부합니다.
- 설정 해석은 꺼낸 값을 다시 직렬화해 원본과 키 집합·객체/배열 구분·배열 항목 수를 재귀로 비교합니다. 설정 타입은 `Deserialize`와 `Serialize`를 함께 구현해야 하며 `skip_serializing_if`를 쓰지 않습니다. `null`은 `Option`과 `serde_json::Value` 필드에서 받습니다.
- 봉투와 라벨의 `runtime`은 항상 `rust`입니다. 진단 봉투는 32초 초과 시 `queue_snapshot_stale`을 표시하고 모두 최신이면 200, 아니면 503을 돌려줍니다.
- Prometheus 계열 20개를 기동 때부터 0 값으로 내보내며 지표 값은 `MetricValue`(`Flag`·`Count`·`Seconds`·`Timestamp`)로 소수 표기합니다(`Timestamp`는 1970년 이전 음수 허용).
- 큐 위치는 `QueueTarget`(`Memory`, `Sqlite(scope)`, `Postgres(scope)`, `Valkey(scope)`)로 표현합니다. `ExecutorTracker`의 `start_workers`·`begin_attempt`는 drop 시 자동 해제되는 `Workers`·`Attempt`를 돌려줍니다.
- `workercontract::Error`는 단계별 variant로 나뉘며 진단 인코딩 실패는 `encode diagnostics`만 표시하고 원인 `serde_json::Error`는 `source()`로 돌려줍니다.

## sqlitedb (`iris-shared-sqlitedb`)

데이터베이스 파일 하나를 단일 쓰기 연결과 읽기 연결 풀로 여는 SQLite 계층입니다. 쓰기 순서 관문(우선 쓰기 먼저), 마이그레이션 원장, 주기적 WAL 체크포인트와 통계 갱신, 유휴 연결 정리를 맡습니다. 엔진은 `rusqlite` 0.43.0 `bundled`의 SQLite 3.54.1입니다.

| 진입점 | 역할 |
|---|---|
| `Db::open`, `Db::attach`, `Options`, `Db::close` | 파일 소유 열기(`<경로>.lock` 배타 flock), 기존 DB attach, 종료 |
| `Migration::from_static`, `Migration::new`, `Db::migrate` | `.sql` 마이그레이션 목록 검증과 원장 적용 |
| `Db::write(WriteOptions { priority, deadline }, \|tx\| ...)` | 우선순위(`Priority::High`)와 기한이 적용된 쓰기 트랜잭션 |
| `Db::read(\|connection\| ...)` | 읽기 전용 연결 풀 조회(`rusqlite::Error` → `sqlitedb::Error`) |

- `Db::write` 결과는 다섯 가지로 나뉩니다. `NotStarted`는 관문이나 `BEGIN`에서 멈춰 실행하지 않은 경우, `Aborted(E)`는 닫힘 오류로 되돌린 경우, `Expired`는 닫힘이 끝났거나 문장이 중단되어 기한 초과로 되돌린 경우, `RolledBack`은 `COMMIT` 전 busy timeout 복원에 실패해 되돌리고 연결을 버린 경우, `CommitUnknown`은 `COMMIT` 실패로 결과를 알 수 없는 경우입니다.
- 기한은 관문 대기, SQLite 잠금 대기(busy timeout 단축), 문장 실행(진행 처리기 중단)을 함께 묶습니다. 기한이 이미 지났으면 닫힘을 부르지 않고 `NotStarted`로 끝납니다. `BEGIN`의 손상·I/O 오류는 기한 초과로 가리지 않고 `NotStarted(Error::Sqlite)`로 남깁니다. 기한 중단(`ErrorCode::OperationInterrupted`) 뒤에는 닫힘이 `Ok`를 돌려주더라도 커밋 훅이 커밋을 막고 결과는 `Expired`가 됩니다. `COMMIT` 직전에는 busy timeout을 원래 설정값으로 되돌립니다.
- 쓰기 future를 중간에 버리면 관문 대기 중에는 시작하지 않지만 이미 실행 중이면 끝까지 실행되며 호출자는 결과를 받지 못하므로 결과 불명으로 다뤄야 합니다. 결과가 필요하면 기한을 지정합니다.
- `Db::close`는 백그라운드 정비를 멈추고 우선 관문을 얻은 뒤 TRUNCATE 체크포인트 후 닫습니다. `close` future를 버려도 별도 작업에서 끝까지 진행됩니다. `close` 시작 뒤 들어온 쓰기는 `WriteError::NotStarted(Error::Closed)`, 읽기와 두 번째 `close` 호출은 `Error::Closed`를 돌려줍니다.
- 마이그레이션 목록은 `.sql`로 끝나고 이름 순으로 정렬되어 있어야 합니다. 원장의 순번·이름·SHA-256 드리프트와 알 수 없는 마이그레이션을 검사합니다.
- 파일 권한은 디렉터리 0700, 잠금 파일 0600, DB·WAL·SHM 0644입니다. 쓰기 연결은 WAL·`synchronous=FULL`·`foreign_keys`·`journal_size_limit`·`busy_timeout`(1 ms ~ `i32::MAX` ms)을, 읽기 연결은 `query_only`를 설정하며 모든 연결이 큰따옴표 문자열 리터럴(`SQLITE_DQS=0`)을 거부합니다. 주기 체크포인트(PASSIVE)와 종료 체크포인트 중 읽기가 남아 있으면 `CheckpointIncomplete`를 알립니다.

## httputil (`iris-shared-httputil`)

HTTP 본문 제한 읽기와 상수 시간 비교 유틸리티를 제공합니다.

| 진입점 | 설명 |
|---|---|
| `httputil::constant_time_eq` | 문자열과 바이트(`AsRef<[u8]>`) 상수 시간 비교 |
| `httputil::read_limited(body, limit)` | `http_body::Body` 제한 읽기(`ReadError::TooLarge { limit }`) |

`read_limited`는 `limit`를 1바이트라도 넘으면 `TooLarge { limit }`로 끝냅니다(`httputil: body exceeds limit: max_bytes=<한도>`). `size_hint` 하한이 한도를 넘으면 읽지 않고 바로 거절합니다. `iris_h3::RecvBody`처럼 길이를 알리지 않는 본문은 `content-length` 헤더 확인을 호출자가 맡습니다. trailers 프레임은 건너뛰며 한 조각 본문은 복사 없이 그대로 돌려줍니다. 여러 조각일 때는 받은 양보다 1 MiB 넘게 버퍼를 미리 잡지 않습니다. `Body`가 아닌 입력은 `std::io::Read::take`로 읽습니다.

## logging (`iris-shared-logging`)

JSON 구조화 `tracing` 로거로 비밀 값 가림과 파일 회전·보관·압축을 제공합니다. 서비스별 규칙은 `Policy`의 `privacy_keys`(정규화한 필드 이름)와 `dotted_groups`(`a.b` 필드를 `{"a":{"b":…}}` 중첩 객체로 묶을지 여부)로 정합니다. 한 span이나 event 안의 같은 그룹 필드는 중간에 다른 필드가 끼어도 한 객체로 모으며 span과 event의 같은 그룹은 각각 씁니다.

| 항목 | 동작 |
|---|---|
| `Config` | `level`, `dir`, `file`, `max_size_mb`, `max_backups`, `max_age_days`, `compress`, `policy`. `dir`이 `None`이면 stdout에 동기로 쓰고 값이 있으면 파일·stdout 레인을 함께 씁니다. 회전 한도가 0이면 `Error::InvalidConfig`입니다. |
| `install(&Config)`, `Builder::new(&Config)` | 전역 subscriber를 설치하거나(`install`) subscriber와 `Guard`를 돌려줍니다(`build`). 오류 문구는 실패 단계와 경로만 담고 원인은 `source()`로 돌려줍니다. |
| 파일 레인 | 전용 스레드가 씁니다. 대기열은 256줄이며 가득 차면 기록 쪽이 대기해 줄을 버리지 않습니다. 쓰기 실패는 `Stats::file_write_failed`로 셉니다. 대기열을 닫고 비우는 동안 새 줄이 앞선 줄보다 먼저 쓰이지 않습니다. |
| stdout 레인 | 전용 스레드가 씁니다. 대기열 256줄이 차면 버리고 `stdout_dropped`로 세며 64 KiB 초과 줄은 상관 필드만 남긴 요약으로 바꿉니다. |
| `Guard` drop | stdout 레인을 최대 2초 기다린 뒤 미기록 줄을 `stdout_dropped`에 더하고 멈춥니다. 잃은 줄이 있으면 파일에 요약 줄을 남기고 파일 대기열이 모두 쓰일 때까지 시간 상한 없이 기다립니다. |
| `redact_diagnostic(&str)` | 서비스 정책과 무관한 비밀 값(Bearer, URL 자격 증명, `token=` 등)을 가립니다. |
| 시간대 | `TZ`(없으면 `/etc/localtime`)의 고정 오프셋(UTC, Asia/Seoul 등)만 씁니다. 일광 절약 시간 규칙이 있으면 `install`이 `Error::Zone`으로 실패합니다. 시간대 파일은 `O_NONBLOCK`으로 10 MiB 이하 정규 파일만 읽으며 `/etc/localtime`을 읽지 못하면 UTC로 봅니다. |

`Guard`를 drop하지 않고 프로세스가 끝나면(신호 강제 종료, `process::exit`) 파일 대기열에 남은 줄을 잃을 수 있습니다. `logging/src/testdata/golden.jsonl`과 `cbrs-golden.jsonl`로 두 서비스 정책의 바이트 단위 출력을 검증합니다.

## envutil (`iris-shared-envutil`)

프로세스 환경을 바꾸지 않고 시작 시점의 불변 `Env` 스냅샷에서 값을 읽는 환경·dotenv·비밀 파일 로더입니다.

| 진입점 | 설명 |
|---|---|
| `Env::load(DotenvOptions { enable_key, path_key })` | 프로세스 환경과 로컬 dotenv를 합친 스냅샷 생성 |
| `Env::from_process`, `Env::from_vars` | dotenv 없이 프로세스 환경 또는 주어진 쌍으로 스냅샷 생성 |
| `Env::get`, `Env::int`, `Env::bool` | 문자열·`i64`·불리언 조회(비었거나 없으면 `None`, 기본값은 `unwrap_or`로 지정) |
| `Env::string_or_secret_file` | 환경 값 또는 비밀 파일 읽기(둘 다 없으면 `None`, 둘 다 있으면 `BothSet`) |
| `Env::var_os` | UTF-8 변환 없이 원래 바이트 조회 |

- dotenv는 기존 키와 앞 줄 키를 덮지 않으며 중간 줄에서 실패하면 아무 값도 적용하지 않습니다. 줄 형식(`export ` 접두사, 바깥 따옴표 한 쌍, 64 KiB 줄 한도)과 1 MiB 파일 한도를 적용합니다.
- dotenv는 `O_NONBLOCK`으로 정규 파일만 읽습니다. FIFO·장치 파일은 `dotenv file must be regular file`, 디렉터리를 가리키는 symlink는 `dotenv path is directory`로 거부합니다.
- 비밀 파일은 symlink, 비정규 파일, 소유자 읽기 권한 없음, 그룹 쓰기·실행·기타 사용자 권한 있음, 빈 내용, 64 KiB 초과를 거부합니다. 열기 전후 동일 파일 여부를 확인하며 오류 문구에 값을 노출하지 않습니다.
- `var_os`를 제외한 모든 환경 값, dotenv, 비밀 파일은 유효한 UTF-8이어야 합니다. `envutil::Error`는 `NotUtf8`·`Invalid`·`BothSet`·`SecretFile`·`Dotenv` variant로 나뉘고 I/O 원인은 `source()`로 돌려줍니다.

## 라이선스

Apache-2.0 ([LICENSE](LICENSE)).
