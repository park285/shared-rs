# shared-rs

iris-stack Rust 서비스가 함께 쓰는 범용 크레이트 모음입니다. shared-go의 범용 모듈을 Rust로 옮긴 것이며, Iris 프로토콜 SDK인 `iris-client`는 iris-client-go에 남습니다.

## 의존 방법

소비자는 이 저장소의 크레이트를 Git 의존으로 가져옵니다. Cargo는 Git 출처를 URL과 ref 표기로 구분하므로, 한 소비자 그래프 안의 모든 shared-rs 크레이트(`iris-client`가 가져오는 것 포함)는 글자까지 같은 ref를 가리켜야 같은 크레이트가 두 벌 들어오지 않습니다.

## 빌드와 검사

```sh
make rust
make rust-audit
bash scripts/ci/verify-tools.sh scan
```

`make rust`는 `cargo fmt` 확인, clippy 게이트, `cargo test --workspace --locked`를 실행합니다. `make rust-audit`는 `cargo audit`와 `cargo deny`를 실행합니다.

## kakaoformat

`kakaoformat/`은 shared-go `pkg/kakaoformat`을 옮긴 크레이트로, 봇이 KakaoTalk 평문으로 보낼 Markdown을 렌더합니다.

| Go | Rust |
|---|---|
| `kakaoformat.Render` | `kakaoformat::render` |
| `kakaoformat.EscapeMarkdown` | `kakaoformat::escape_markdown` |
| `kakaoformat.CodeRanges` | `kakaoformat::code_ranges`(입력을 빌리는 `CodeRange`) |
| `kakaoformat.IsOpenChat` | `kakaoformat::is_open_chat` |

파서는 pulldown-cmark 0.13.6(기본 기능 끔)입니다. goldmark와 다르게 해석하는 구문은 파싱 전에 입력을 고쳐 Go 결과에 맞춥니다.
`kakaoformat/testdata/go-oracle.jsonl`은 Go 구현이 만든 렌더·이스케이프·코드 범위 기록 6,679건이고, 시험이 모든 기록의 일치를 확인합니다.
기록은 Go 시험의 문자열, 무작위 입력, 그리고 무작위 입력의 불일치를 줄여 만든 회귀 입력으로 구성됩니다.
두 봇(chat-bot-go-kakao, hololive-bot) 소스의 문자열 상수 55,965개도 모두 Go와 같게 렌더됩니다.

수정에 쓰지 않은 새 무작위 입력 13,539건에서는 69건(0.51%)이 아직 Go와 다르게 렌더됩니다. 지금까지 관찰한 차이는 다음 범주입니다.

- 각주 정의의 `]:` 바로 뒤에 탭이 오는 입력
- 탭이나 네 칸 이상으로 들여쓴 줄이 문단·목록·표 경계에 걸리는 입력
- 줄바꿈이 아닌 단독 `\r`이 코드 스팬·코드 블록·목록 표지와 맞닿은 입력, 코드 스팬 안의 CRLF
- 리터럴 URL 바로 뒤의 강조 구분자가 URL 앞의 구분자와 짝을 이루는 입력
- `[^1]:[^1][a]`, `[^a]()`처럼 각주 참조 모양이 링크와 겹치는 입력
- 표 구분 행 뒤에 setext 밑줄(`=`)이나 이스케이프된 `|`가 오는 표 경계
- 체크박스 바로 뒤의 역슬래시 줄바꿈이나 강조 구분자
- `~~`와 `*` 구분자가 섞여 중첩되는 입력
- 목록 항목 안 펜스 코드 블록의 공백만 있는 줄
- 닫기가 막힌 `_`(`.`·`(` 다음 영숫자 앞)가 여는 구분자로 쓰이는 입력

Go 구현과 다른 점은 다음과 같습니다.

- 코드 스팬과 `*\u{200b}` 같은 보존 표지를 자리표로 바꿨다가 되돌릴 때, Go는 보존 표지 뒤에 `CODE0` 같은 글자가 오면 두 자리표를
  섞어 읽어 사용자 영역 문자(U+E000 부근)를 출력에 남깁니다. Rust는 자리표를 종류별로 통째로 건너뛰어 입력 글자를 그대로 되돌립니다.
- 블록과 인라인 중첩이 128단계를 넘으면 렌더하지 않고 입력을 그대로 돌려줍니다. 렌더러가 재귀하므로 스택이 넘치지 않게 막은 것이며,
  목록은 목록과 항목이 한 단계씩 차지해 약 63단계까지 렌더합니다. Go는 깊이 제한 없이 렌더합니다.
- 입력에 없는 사용자 영역 문자 둘을 고를 수 없거나 입력이 `⸺`·`⸻`·`꙳`·`⸿`를 모두 담으면 렌더하지 않고 입력을 그대로 돌려줍니다.
  입력에 폼 피드(`\x0c`)가 있으면 단독 `\r`을 줄바꿈과 구분하는 보정을 하지 않으므로, 단독 `\r`이 섞인 입력은 Go와 다르게 렌더될 수 있습니다.

링크 글자와 주소가 대소문자만 다를 때 주소만 남기는 판정은 Go `strings.EqualFold`와 같은 단순 대소문자 접기를 씁니다(`ς`·`σ`, `ſ`·`s`는 같고
`İ`·`i`, `ı`·`i`는 다름). 짝 없는 `~~`가 많은 입력도 선형 시간에 렌더합니다(release 빌드에서 `~~a ` 25,000번 반복 19 ms, 100,000번 반복 72 ms).

## jsonv

`jsonv/`는 serde_json으로 디코딩하기 전에 JSON 문서를 엄격하게 검사하는 `validate` 하나만 둡니다. serde_json이 받아들이는
중복 이름(이스케이프를 푼 뒤 비교)과 함께 외톨이 서로게이트, 제어 문자, 뒤따르는 값, 127단계를 넘는 중첩(serde_json의 한도와 같음), `1e400`이나 400자리 정수처럼 f64로 유한하지 않은 수를 거부합니다.
`iris-client`와 `workercontract`는 본문을 serde로 디코딩하기 전에 이 함수로 검사합니다. 값 모델과 직렬화는 두지 않으며, 소비자는 serde_json을 씁니다.

## iris-h3

`iris-h3/`는 shared-go `transport/h3`를 대신할 HTTP/3 계층이며, 지금은 `iris-client`가 이 위에서 동작합니다. TLS 1.3과 ring 공급자, ALPN `h3` 확인을 고정하고,
QUIC 설정은 호출자가 `QuicSettings`로 정합니다(`QuicSettings::STACK`은 shared-go와 같은 초기 패킷 1200바이트,
keep-alive 10초, idle 60초).

| shared-go `transport/h3` | Rust |
|---|---|
| `NewClient`, `ClientOptions` | `iris_h3::client_config` + `Client::new(config, ClientOptions)`. 출처 하나에 연결 하나를 재사용하고, GOAWAY·`H3_REQUEST_REJECTED`로 처리되지 않은 요청은 새 연결로 한 번 다시 보냅니다. 응답 본문 `RecvBody`는 `http_body::Body`를 구현합니다. |
| `NewServerWithTLSConfig`, `NewCertificateReloader` | `Server::bind(&ServerOptions)` + `serve(handler, shutdown)` |
| `runtime/httpserver.WithBodyReadTimeout` | `ServerOptions::body_read_timeout`. 기한이 지나면 본문 읽기가 `Kind::TimedOut`으로 실패합니다. |

handler는 `http::Request<RequestBody>`를 받아 `http::Response<Bytes>`를 돌려주며, `RequestBody`는 `http_body::Body`입니다.
응답에 `Content-Length`가 없으면 본문 길이로 채웁니다(1xx·204·304 제외). 1xx·204·304 응답과 HEAD 요청의 응답에는
handler가 본문을 돌려줘도 보내지 않으며, HEAD 응답의 `Content-Length`는 같은 본문의 길이입니다. 요청 헤더 한도는 Go와 같은 1 MiB입니다.
`shutdown`이 끝나면 새 연결을 받지 않고 연결마다 GOAWAY를 보낸 뒤, 진행 중인 요청을 마치고 클라이언트가 연결을 닫기를
`drain_timeout`까지 기다렸다가 남은 연결을 닫습니다. 닫은 뒤 상대가 종료 알림을 받도록 기다리는 시간도 최대 `drain_timeout`이므로,
종료는 길게는 `drain_timeout`의 두 배가 걸립니다. quic-go 클라이언트는 GOAWAY를 받으면 연결을 닫아 곧바로 끝나지만(측정 84 ms),
`iris_h3::Client`(h3 0.0.8)는 GOAWAY를 기록만 하고 연결을 닫지 않으므로, 이 클라이언트가 연결을 쥐고 있으면 종료가 `drain_timeout`만큼
걸립니다(측정: `drain_timeout` 5초에서 5.08초). `drain_timeout`은 서비스 정지 제한 시간보다 짧게 잡습니다. 인증서는 `reload_interval`(Go 기본값은 `DEFAULT_RELOAD_INTERVAL`, 30초)마다
다시 읽고, 읽기·해석·키 불일치에 실패하면 이전 인증서를 유지하며 같은 오류는 한 번만 경고합니다.

Go 구현과 다른 점은 다음과 같습니다.

- CA 묶음에 든 인증서를 서버가 그대로 내밀면, Go `crypto/x509`처럼 발급자 확인 없이 이름·유효 기간·서버 용도(EKU)만 확인하고 신뢰합니다. 배포가 `HEALTHCHECK_CA_CERT_FILE`에 서버 leaf 인증서를 지정하는 방식이 이 규칙에 기댑니다. 다른 인증서는 webpki 검증을 거치며, `Roots::from(Arc<RootCertStore>)`로 만든 신뢰 목록(시스템 저장소 등)은 webpki 검증만 씁니다.
- 클라이언트 인증서(mTLS)와 시스템 신뢰 저장소 기본값은 옮기지 않았습니다. 지금 이를 쓰는 소비자가 없으며, CA는 호출자가 `load_roots`(파일)나 `parse_roots`(바이트)로 넘깁니다.
- CA·서버 인증서·키 파일은 막히지 않게(`O_NONBLOCK`) 열어 정규 파일만 받고, 1 MiB를 넘으면 거부합니다. 심볼릭 링크는 따라갑니다. FIFO나 장치 파일이 지정되어도 읽기가 멈추지 않습니다.
- 인증서 재적재는 TLS 핸드셰이크 안에서 하지 않고, `serve`가 항상 띄우는 재적재 작업이 블로킹 스레드(`spawn_blocking`)에서 맡습니다.
- 호출별 `context`와 요청 전체 제한 시간은 없습니다. 호출자가 future를 drop하거나 `tokio::time::timeout`으로 감쌉니다.
- `ClientOptions::server_name`은 `Option<String>`이며, `None`이면 `host`로 인증서 이름을 확인합니다(Go는 빈 문자열).
  `Client::close`는 아직 읽는 응답 본문이 연결을 쥐고 있어도 Go `Close`처럼 연결을 바로 닫습니다.
- `reload_interval`이 0이거나 `body_read_timeout`이 `Some(Duration::ZERO)`이면 `Server::bind`가 `Kind::Config`로 거절합니다. Go는 0 이하를
  기본값(30초)과 제한 없음으로 읽으므로, 옮길 때 기본값은 `DEFAULT_RELOAD_INTERVAL`로, 제한 없음은 `None`으로 넘깁니다.
- 요청한 쪽이 스트림을 끊거나 연결이 닫혀도 handler future는 취소되지 않고 끝까지 실행됩니다. 종료 중에는 `drain_timeout`이 지나면 중단됩니다.
  quic-go는 이때 요청 `Context`를 취소하므로, 오래 걸리는 handler는 `tokio::time::timeout`으로 감쌉니다.

## healthprobe

`healthprobe/`는 shared-go `transport/healthprobe.RunMain`을 옮긴 컨테이너 상태 확인 명령입니다. 봇의 상태 확인 바이너리는
일반 `fn main`에서 `ExitCode::from(healthprobe::run_main(&args, &mut stdout, &mut stderr))`를 돌려줍니다. `run_main`은 자체
current-thread tokio 런타임을 띄우므로 이미 도는 tokio 런타임 안에서 부르면 패닉합니다.

Go와 같은 점은 다음과 같습니다.

- 인자 형식 `<url> [url...]`, `--api-key-env <env> <url> [url...]`, `--body <url>`, `--body-api-key-env <env> <url>`과 사용법 문구,
  종료 코드(성공 0, 실패 1, 사용법·빈 환경 변수 이름 2)가 같습니다.
- 여러 URL은 동시에 확인하고, 첫 실패가 나머지를 취소합니다. 명령 전체는 4초 안에 끝나며(이름 풀이가 멈춰도 기다리지 않음), 응답 본문은 64 KiB까지 읽습니다.
- `http` 대상의 호스트 이름이 여러 주소로 풀리면 차례로 접속을 시도합니다.
- API 키는 `X-API-Key` 헤더로 보내고, `http`는 HTTP/1.1, `https`는 `iris-h3` 위의 HTTP/3로 확인합니다.
  `HEALTHCHECK_CA_CERT_FILE`과 `HEALTHCHECK_SERVER_NAME`의 뜻도 같습니다.
- stderr 문구는 `check <url>: fetch URL: <url> status: 404`처럼 같은 형식이고, 전송 오류의 세부 문구만 Rust 오류 문구입니다.

Go 구현과 다른 점은 다음과 같습니다. 같은 인자·환경 21가지로 Go와 Rust를 함께 돌려, 아래 두 경우 말고는 종료 코드와 stdout이
같음을 확인했습니다.

- 리다이렉트를 따라가지 않고 3xx를 실패로 봅니다. 상태 확인 경로는 리다이렉트하지 않습니다.
- `https`에는 `HEALTHCHECK_CA_CERT_FILE`이 필요합니다(시스템 신뢰 저장소를 쓰지 않음).
  `HEALTHCHECK_CLIENT_CERT_FILE`·`HEALTHCHECK_CLIENT_KEY_FILE`이 설정되어 있으면 클라이언트 인증서를 보내지 않고 오류로 알립니다.
- 환경 값은 `envutil::Env` 규칙대로 앞뒤 공백을 지우고, UTF-8이 아니면 미설정으로 넘기지 않고 오류(종료 코드 1)로 알립니다.

## workercontract

`workercontract/`는 shared-go `pkg/workercontract`(Stack Worker Contract v1)를 옮긴 크레이트입니다. 프로필 적재와 해시,
작업자별 설정 해석, 프로필 파일 감시, 큐 표본 수집, 진단 봉투(`GET /diagnostics/workers`)와 Prometheus 계열을 맡습니다.
계약 고정 자료는 shared-go와 같은 파일을 `workercontract/testdata/stack-worker-contract/v1/`에 둡니다.

| shared-go `workercontract` | Rust |
|---|---|
| `LoadProfileFromEnv`, `LoadProfileFile`, `Identity` | `load_profile_from_env`, `load_profile_file`, `Identity` |
| `DecodeWorkerSettingsSet` | `LoadedProfile::decode_settings(\|set\| ...)`. 닫힘 안에서 `set.decode::<T>("worker")`로 작업자마다 한 번씩 꺼내며, 꺼내지 않은 작업자가 남으면 실패합니다. |
| `NewProfileFileChecker`, `Run` | `ProfileFileChecker::new`, `run` |
| `NewQueueSampler`, `Sample`, `Run` | `QueueSampler::new`, `sample`, `run` |
| `NewRegistry`, `Register`, `Seal` | `RegistryBuilder::new`, `register`, `seal` → `Registry` |
| `Registry.Diagnostics`, `Metrics`, `Handler` | `Registry::diagnostics`, `metrics`, `response`(`http::Response<Bytes>`) |
| `WritePrometheus`, `ShapeProblems`, `Counters`, `ExecutorTracker` | `write_prometheus`, `shape_problems`, `Counters`, `ExecutorTracker` |

`ProfileFileChecker::run`과 `QueueSampler::run`은 끝나지 않는 반복이므로 호출자가 작업으로 띄우고 종료할 때 멈춥니다.

`load_profile_from(identity, &env)`은 `STACK_WORKER_PROFILE_FILE`·`STACK_WORKER_PROFILE_SOURCE_FILE`을 프로세스 환경 대신 호출자가 준
`envutil::Env` 스냅샷에서 읽습니다. 프로세스 환경을 바꾸지 않는 스냅샷에서 dotenv로 정한 경로를 쓸 때 사용하며,
Go `LoadProfileFromEnv`가 dotenv 적재 뒤 환경을 읽는 순서와 같은 결과를 냅니다. 판정은 `load_profile_from_env`와 같습니다.

Go와 같은 점은 다음과 같습니다. 고정 자료 19건과 변형 73건, 모두 92건을 Go와 Rust에 함께 넣어 아래 한 건 말고는 적재 판정과
해시가 같음을 확인했습니다. 같은 등록 상태에서 진단 봉투가 같고 Prometheus 출력 171줄이 숫자 값까지 같았으며, 프로필 파일 감시의
오류 코드도 없는 파일·심볼릭 링크·디렉터리·FIFO·`/dev/null`·권한 없는 파일·정규 파일 아래 경로·빈 파일·BOM·크기 초과 등 14가지 경로에서 같았습니다.

- 프로필은 64 KiB 이하의 정규 파일만 `O_NOFOLLOW|O_NONBLOCK`으로 열어 읽고, BOM·중복 이름·뒤따르는 값·모르는 필드·
  `1.0`이나 `1e0` 같은 정수 토큰·빠진 nullable 필드·작업자 집합 불일치·객체 자리의 배열을 거부합니다. 해시는 읽은 바이트의 SHA-256입니다.
- 진단 봉투의 필드와 명시적 `null`, 32초 초과 시 `queue_snapshot_stale`, 응답 코드(모두 현재일 때 200, 아니면 503)가 같습니다.
- Prometheus 계열 20개의 이름·도움말·형식·라벨이 같고, 카운터는 기동 때부터 0 값으로 나옵니다.

Go 구현과 다른 점은 다음과 같습니다.

- 봉투와 라벨의 `runtime`은 항상 `rust`입니다. Go에서 옮겨 온 서비스는 시계열의 `runtime` 라벨이 `go`에서 `rust`로 바뀝니다.
- 지표 값은 `MetricValue`(`Flag`·`Count`·`Seconds`)로 두고 소수로 씁니다. Go는 `1.7871264e+09`처럼 지수로 쓰는 값이 있지만 수는 같습니다.
- 설정 해석은 꺼낸 값을 다시 직렬화해 원본과 키 집합·객체와 배열 구분을 재귀로 비교하므로, 설정 형식은 `Deserialize`와 `Serialize`를 함께
  구현하고 `skip_serializing_if`를 쓰지 않습니다. `null`은 `Option` 필드만 받지만, `serde_json::Value` 필드는 `null`도 받습니다(Go의 `any`는 거부).
- settings 안의 유한하지 않은 수(`1e400`)를 Go는 설정 해석 때, Rust는 프로필 적재 때 거부합니다.
- 다시 직렬화한 배열의 항목 수가 원본과 다르면 거부합니다. `BTreeSet` 같은 집합 필드에서 같은 항목이 합쳐지는 경우이며, Go에는 집합 형식이 없습니다.
- 등록은 `seal`이 `Registry`를 돌려주는 형태라 봉인 전 조회와 봉인 뒤 등록이 없습니다. `SettingsValidated`·`Runtime` 필드는 없고,
  큐 표본은 생성자로만 만들어 음수 깊이 같은 잘못된 값을 표현할 수 없습니다. 큐 위치는 `QueueTarget`(`Memory`, `Sqlite(scope)`,
  `Postgres(scope)`, `Valkey(scope)`) 하나로 받으므로, Go가 등록 때 거부하던 공유 범위의 메모리 큐를 표현할 수 없습니다.

## sqlitedb

`sqlitedb/`는 shared-go `sqlite/sqlitedb`를 옮긴 크레이트입니다. 데이터베이스 파일 하나를 쓰기 연결 하나와 읽기 연결 풀로 열고,
쓰기 순서 관문(우선 쓰기 먼저), 마이그레이션 원장, 주기적 WAL 체크포인트와 통계 갱신, 유휴 연결 정리를 맡습니다. 엔진은
rusqlite 0.43.0 `bundled`의 SQLite 3.54.1로, Go 드라이버(ncruces go-sqlite3 v0.38.1)와 같은 판입니다.

| shared-go `sqlitedb` | Rust |
|---|---|
| `Open`, `Attach`, `Options`, `Close` | `Db::open`, `Db::attach`, `Options`, `Db::close` |
| `LoadMigrations`, `Migrate` | `Migration::from_static(이름, include_str!(...))`(소유 문자열은 `Migration::new`) 목록과 `Db::migrate` |
| `WriteTx`, `WithWritePriority`, `ErrCommit` | `Db::write(WriteOptions { priority, deadline }, \|tx\| ...)`, `Priority::High`, `WriteError::CommitUnknown` |
| `Reader()` | `Db::read(\|connection\| ...)`. 닫힘의 오류 형식은 `From<sqlitedb::Error>`를 구현하며, `rusqlite::Error`는 `?`로 `sqlitedb::Error`가 됩니다. |
| `MustQuery` | `include_str!` |

`Db::write`의 결과는 넷으로 나뉩니다. `NotStarted`는 관문이나 `BEGIN`에서 멈춰 실행하지 않은 경우, `Aborted(E)`는 닫힘이 돌려준
오류로 되돌린 경우, `Expired`는 닫힘은 끝났지만 기한이 지나 되돌린 경우, `CommitUnknown`은 `COMMIT`이 실패해 결과를 모르는 경우입니다.
기한은 관문 대기, SQLite 잠금 대기(busy timeout을 남은 시간으로 줄임), 닫힘 안의 문장 실행(진행 처리기로 중단)을 함께 묶고,
쓰기가 끝나면 해제되어 다음 쓰기에 남지 않습니다. 기한이 이미 지났으면 Go처럼 닫힘을 부르지 않고 `NotStarted`로 끝납니다.
기한 때문에 문장이 중단되면 SQLite가 트랜잭션을 되돌리고 그 문장은 `ErrorCode::OperationInterrupted` 오류를 냅니다. 닫힘이 이 오류를 돌려주면
`Aborted(E)`로, 오류를 삼키고 `Ok`를 돌려주면 `Expired`로 끝납니다. 중단 뒤 닫힘이 실행한 문장은 커밋되지 않습니다(닫힘이 끝날 때까지 커밋 훅이 커밋을 거부).
`Db::close`는 백그라운드 정비를 멈추고(관문을 기다리던 정비는 버림) 우선 관문을 얻은 뒤 닫습니다. `close` future를 중간에 버려도 닫기는 별도 작업에서 끝까지 진행됩니다.

Go와 같은 점은 다음과 같습니다. 같은 파일을 Go와 Rust가 번갈아 열어 아래 동작이 같음을 확인했습니다.

- 마이그레이션 원장의 순번·이름·SHA-256과 drift·모르는 마이그레이션 판정. 한쪽이 적용한 원장을 다른 쪽이 그대로 이어 씁니다.
- 현재 Go 구현을 쓰는 소비자의 실제 마이그레이션 3개를 각각 적용한 스키마와 원장, 그 소비자들의 쿼리 230개 준비 결과(모두 성공).
- `<경로>.lock`의 flock 소유 배타(양방향), 상대 런타임이 소유한 파일에 attach해서 쓴 값, 디렉터리 0700·잠금 파일 0600·데이터베이스와 WAL·SHM 0644.
- 옵션 판정 12건 가운데 11건(아래 busy timeout 상한만 다름). 쓰기 연결 설정(WAL, `synchronous=FULL`, `foreign_keys`, `journal_size_limit`,
  `busy_timeout`)과 그 확인, 읽기 연결의 `query_only`, `PRAGMA optimize` 값, 주기 체크포인트(PASSIVE)와 닫을 때의 TRUNCATE,
  이 프로세스의 읽기가 남았을 때의 `CheckpointIncomplete`는 Go 시험 25개의 동작을 옮긴 시험으로 고정했습니다.

Go 구현과 다른 점은 다음과 같습니다.

- 마이그레이션 목록은 디렉터리를 읽지 않고 호출자가 넘기므로, 이름이 `.sql`로 끝나고 이름 순으로 정렬되어 있어야 합니다.
  Go `LoadMigrations`가 디렉터리 순서로 보장하던 조건입니다.
- 닫힘이 끝난 뒤 기한이 지난 쓰기를 Go는 커밋 실패(`ErrCommit`)로 알리지만, Rust는 되돌린 뒤 `Expired`로 알립니다. 쓰기 future를
  중간에 버리면 관문 대기 중에는 시작하지 않고, 실행 중에는 끝까지 실행되며 호출자는 결과를 받지 못합니다. 결과가 필요하면 기한을 씁니다.
- `close`를 두 번 부르면 두 번째는 `Error::Closed`를 돌려줍니다. Go는 첫 번째 결과를 다시 돌려줍니다.
- busy timeout은 1 ms 이상 `i32::MAX` 밀리초 이하만 받습니다. Go는 더 긴 값을 옵션에서 받은 뒤 쓰기 연결 설정 확인에서 실패합니다.
- 모든 연결이 큰따옴표 문자열 리터럴을 거부합니다. Go 드라이버 빌드(`SQLITE_DQS=0`)와 같은 동작을 연결 설정으로 맞췄습니다.
- 엔진 빌드 옵션이 다릅니다. Go 빌드에만 수학 함수, `generate_series`, `decimal`·`ieee754`·`uuid`·`regexp`·`base64` 함수와
  `LIKE_DOESNT_MATCH_BLOBS`·`STRICT_SUBTYPE`이 있고, FTS·R-Tree·`dbstat`은 Rust 빌드에만 있습니다.
- 공개 `Checkpoint`와 `Writer()`·`Reader()`의 원시 풀 접근은 두지 않았습니다. 이를 부르는 소비자 코드가 없습니다.

## retry

`retry/`는 shared-go `pkg/backoff`의 지수 대기 계산과 `pkg/retry`의 재시도 루프를 옮긴 크레이트입니다.

| shared-go | Rust |
|---|---|
| `backoff.ComputeExponentialBackoff(attempt, base, max, jitter)` | `retry::exponential_backoff(attempt, base, max_interval, jitter)` |
| `retry.WithRetry(ctx, RetryOptions{...}, fn)` | `retry::with_retry(&RetryPolicy { .. }, &mut hooks, \|\| async { ... })` |

`RetryPolicy`는 `max_attempts`, `base_delay`, `max_delay`, `jitter` 값만 담습니다. Go의 `ShouldRetry`·`DelayOverride`·`OnRetry`는
`RetryHooks<E>` 트레이트의 `should_retry`·`delay`·`on_retry` 메서드이며, 모두 기본 구현이 있어 필요한 것만 구현합니다. 훅이 필요 없으면 `&mut ()`을 넘깁니다.
메서드는 `&mut self`를 받으므로 훅이 상태를 쌓을 수 있습니다. 대기 시간은 시도마다 두 배로 늘고, 덮어쓰기를 적용한 뒤 `max_delay`로 자릅니다.
`on_retry`는 실패한 시도 번호(1부터)와 오류, 대기 시간을 받습니다.
`exponential_backoff`의 jitter는 상한을 적용한 뒤 `[0, jitter)` 범위에서 더하므로 결과가 `max_interval`을 넘을 수 있고, 최댓값에서 포화합니다.
대기는 `tokio::time::sleep`이고 취소는 future를 drop해 이뤄집니다. 대기가 0이면 Go처럼 타이머 없이 곧바로 다시 시도합니다. 대기 계산 504가지, 재시도 사례 192가지(시도 횟수, 성공 시점,
`should_retry` 거절, 덮어쓰기, 상한), jitter 범위 5가지를 Go 구현과 대조해 모두 같았습니다.

Go 구현과 다른 점은 다음과 같습니다.

- 상한 없음은 `None`입니다(Go는 0). `Duration`에는 음수가 없으므로 Go의 음수 덮어쓰기 오류가 없습니다.
- `max_attempts`는 `NonZeroU32`이므로 Go처럼 0을 1로 바꾸지 않습니다. 마지막 시도가 실패하면 `should_retry`를 부르지 않고 오류를 돌려줍니다.
- 마지막 오류를 감싸지 않고 그대로 돌려줍니다. Go는 `ShouldRetry`가 거절한 오류를 `retry aborted by ShouldRetry predicate`로 감쌉니다.
- 대기 함수 주입(`Sleep`)은 없고, 시험은 tokio의 멈춘 시계(`start_paused`)로 합니다.
- `max_delay`가 있으면 jitter를 뺀 값까지만 지수 대기를 키운 뒤 jitter를 더하므로, 상한에 닿은 뒤에도 대기가 `[max_delay - jitter, max_delay)`에 흩어집니다.
  Go는 jitter를 더한 뒤 상한으로 잘라 이 구간에서 모든 대기가 `max_delay`로 같아집니다.

## httputil

`httputil/`은 shared-go `pkg/httputil`에서 소비자 둘이 함께 쓰는 두 기능만 옮겼습니다.

| shared-go `httputil` | Rust |
|---|---|
| `ConstantTimeStringEqual` | `httputil::constant_time_eq` |
| `ReadAllLimited`, `ErrResponseBodyTooLarge` | `httputil::read_limited(body, limit)`, `ReadError::TooLarge` |

`read_limited`는 `http_body::Body`를 한도까지 모으고, 한도를 1바이트라도 넘으면 `TooLarge { limit }`로 끝냅니다. `size_hint`로 길이를
알리는 본문(hyper `Incoming`의 `Content-Length` 등)은 그 하한이 한도를 넘으면 읽지 않고 바로 거절합니다. `iris_h3::RecvBody`는 길이를 알리지 않으므로
`content-length` 헤더 확인은 호출자가 맡습니다. trailers 프레임은 건너뜁니다. hyper `Incoming`과 `iris_h3::RecvBody`가
모두 `Body`이므로 같은 함수로 읽습니다. 파일처럼 `Body`가 아닌 입력은 `std::io::Read::take`로 읽습니다.
한도·크기·조각 크기 96가지와 문자열 비교 6쌍을 Go 구현과 대조해 모두 같았습니다.

## envutil

`envutil/`은 shared-go `core/envutil`에서 소비자들이 쓰는 값 조회, 로컬 dotenv, 비밀 파일 읽기를 옮겼습니다. 프로세스 환경은 바꾸지 않고,
시작할 때 만든 `Env` 스냅샷에서 값을 읽습니다.

| shared-go `envutil` | Rust |
|---|---|
| `LoadDotenv(DotenvOptions{LocalEnableKey, LocalPathKey})` | `Env::load(DotenvOptions { enable_key, path_key })` |
| `String`, `IntE`·`Int64E`, `BoolE` | `Env::string`, `Env::int`(i64), `Env::bool`; 기본값 없이 `Option`으로 읽을 때는 `Env::get`(비었거나 없으면 `None`) |
| `StringOrSecretFile` | `Env::string_or_secret_file`(둘 다 없으면 `None`) |
| `os.Getenv`, `os.LookupEnv` | `Env::var_os` |

`Env::from_process`는 dotenv 없이 프로세스 환경만 담고, `Env::from_vars`는 주어진 쌍으로 만듭니다. dotenv는 이미 있는 키를 덮지 않으며,
앞 줄이 정한 키도 덮지 않습니다. 줄 형식(`export ` 접두사, 바깥 따옴표 한 겹, 64 KiB 줄 한도), 활성화 키, 없는 파일과 디렉터리 처리는 Go와 같습니다.
파일은 줄 단위로 읽으므로 `/dev/zero`처럼 끝나지 않는 파일도 첫 64 KiB 줄에서 멈춥니다.
비밀 파일은 Go처럼 symlink, 정규 파일이 아닌 것, 소유자 읽기가 없거나 그룹 쓰기·실행·다른 사용자 권한이 있는 것, 빈 내용을 거부하고,
열기 전후의 파일이 같은지 확인하며, 오류에 값을 넣지 않습니다. 값 29가지, 비밀 파일 17가지, dotenv 17가지를 Go 구현과 대조했고,
아래 차이 말고는 같았습니다.

Go 구현과 다른 점은 다음과 같습니다.

- UTF-8이 아닌 환경 값, dotenv 파일, 비밀 파일은 오류입니다. `var_os`는 원래 바이트를 그대로 돌려줍니다.
- dotenv가 중간 줄에서 실패하면 아무 값도 적용하지 않습니다. Go는 실패한 줄 앞까지 프로세스 환경에 남깁니다.
- 서비스 dotenv(`EnvFileKey`·`RequireStaticSecretsKey`·`DefaultPath`), `LocalPaths`, `StringRaw`·`DurationE`·`List`·`Map`은 옮기지 않았습니다.
  소비자 둘이 함께 쓰지 않는 기능입니다.
- 정수 오류 문구의 종류는 `int` 하나입니다(Go `Int64E`는 `int64`).
- `string_or_secret_file`은 값도 파일도 없을 때 빈 문자열 대신 `None`을 돌려줍니다.
- 비밀 파일은 64 KiB까지만 읽고, 더 크면 `is larger than 65536 bytes` 오류로 거부합니다. Go는 크기 제한 없이 읽습니다.


## 라이선스

Apache-2.0. [LICENSE](LICENSE)를 참고하십시오.
