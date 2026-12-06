# 변경 이력

## 미출시

## v0.1.2 - 2026-12-06

- `iris-h3`에서 미지정 주소 거부·IPv6 브래킷 판별·close 경합 및 Drop 정리를 보강함(`#16`).

## v0.1.1 - 2026-12-06

- `crates.io` 패키지 안내를 반영해 `README.md`를 윤문하고 하위 크레이트 `Cargo.toml`의 `description`을 실제 공개 API에 맞게 정정함.
- CI에서 변경된 크레이트와 그 역의존 범위만 검증하도록 경로·패키지 필터를 적용하고 `cargo-deny`·`verify-tools` 핀을 정본과 동기화함.

## v0.1.0 - 2026-12-06

- 10개 범용 크레이트를 `iris-shared-*` 이름으로 `crates.io`에 최초 게시함.

- `iris_h3` 클라이언트가 응답 헤더를 64 KiB까지만 받음(계약 변경). h3 기본값은 한도가 없어 서버가 보낸 헤더를 크기와 관계없이 메모리에 올렸음. 이제 연결 설정에서 `SETTINGS_MAX_FIELD_SECTION_SIZE`를 알리고, 한도를 넘는 응답은 `Kind::Failed`로 실패함. 스택 서버(Iris, ChatBotGo)의 응답 헤더는 이 한도보다 훨씬 작음. Fallback delta: none.
- CI와 `make rust`가 고정 Python 실행기 없이 시스템 `python3`로 게이트 스크립트를 실행함. `.python-version`, `scripts/ci/python-runner.sh`, `scripts/ci/python-runtime.sh`, `.github/actions/python-runtime`을 지움. 남은 Python은 `cargo-clippy-gate.py`와 메타 정본에서 동기화하는 `lexical-no-comments.py`뿐임. Fallback delta: none.
- `logging`의 `dotted_groups` 정책에서 한 event 안의 같은 그룹 필드 사이에 다른 필드가 끼면(`http.method`, `room_id`, `http.path`) `"http"` 키가 두 번 나오던 것을 고침. span 필드처럼 그룹마다 처음 나온 자리에 모아 씀. 그룹을 쓰지 않는 정책의 줄과 두 Go golden은 그대로임. README 시간대 항목에 일광 절약 시간 규칙이 있는 시간대에서는 `install`이 `Error::Zone`으로 실패한다는 Go와 다른 점을 적음. Fallback delta: none.
- `logging` 가림이 이미 소문자·숫자·`_`로만 된 키(대부분의 tracing 필드 이름과 값 속 `key=` 앞 토큰)를 새 문자열 없이 비교함. 결과는 같고 이벤트마다 필드·구분자당 두 번씩 하던 할당이 줄어듦. Fallback delta: none.
- `logging`이 `&dyn Error`로 받은 오류 필드에도 `%` 필드와 같은 가림을 적용함. 전에는 정책과 무관한 비밀 값만 가려, 오류 사슬에 든 `privacy_keys`(`room`, `chat_id` 등) 값이 그대로 남았음. Fallback delta: none.
- 오류 표시 규칙을 바꿈(계약 변경). `iris_h3`·`envutil`·`healthprobe`·`sqlitedb`·`httputil`·`workercontract`·`logging` 오류의 `Display`는 자기 층 문맥만 쓰고 원인은 `source()`로만 이음. 전에는 Go `%w`처럼 원인 문구를 이어 붙이면서 `source()`도 같은 원인을 돌려줘, 사슬을 출력하는 로거에서 같은 문구가 2~4번 반복됨. 원인만 감싼 `iris_h3` 오류는 종류 이름(`invalid h3 configuration`, `resolve h3 address`, `unusable h3 address`, `h3 dial denied`, `h3 timed out`, `h3 protocol violation`, `h3 request not processed`, `h3 request failed`, `h3 client closed`)을 표시하고 원인을 `source()`로 돌려줌. `sqlitedb::WriteError::NotStarted`는 `sqlitedb: write not started`, `logging::Error::PrepareDir`·`PrepareFile`은 `prepare log dir|file PATH`를 표시하고 `PermError::describe`를 지움. `sqlitedb::Error::Joined`는 각 오류의 사슬 전체를 표시하고 `source()`를 돌려주지 않음. `healthprobe` CLI는 오류 사슬을 이어 출력함. `to_string()`만 쓰던 소비자는 사슬을 이어 출력하거나 `logging` 필드에 `&dyn Error`로 넘겨야 원인 문구가 남음. Fallback delta: none.
- `envutil::Env::int64`와 `ValueKind::Int64`를 지움(공개 API 변경). 오류 문구의 종류 이름만 `int`·`int64`로 다른 같은 함수였으므로 `Env::int`를 씀. dotenv 키나 값에 NUL이 있으면 Go `os.Setenv` 문구(`invalid argument`) 대신 `envutil: dotenv entry KEY contains a NUL byte path=PATH`로 실패함.
- `workercontract::escape_help`·`escape_label_value`를 공개함. 소비자는 Prometheus 텍스트의 HELP와 label 값 이스케이프를 따로 구현하지 않고 이 함수를 씀. 특수 문자가 없으면 빌린 문자열을 그대로 돌려주며 `write_prometheus` 출력은 같음.
- 소비자가 쓰지 않는 공개 API를 줄임(공개 API 변경). `workercontract`에서 `load_profile_from_env`를 지우고, `load_profile_file`,
  `PROFILE_SOURCE_FILE_ENV`, `PROFILE_FILE_CHECK_INTERVAL`, `QUEUE_SAMPLE_INTERVAL`, `QUEUE_SAMPLE_TIMEOUT`, `MAX_PROFILE_BYTES`를
  크레이트 안에서만 씀. 프로세스 환경에서 프로필을 읽으려면 `load_profile_from(identity, &Env::from_process())`를 씀.
  `logging::Guard::stats`·`Guard::path`도 크레이트 밖에 공개하지 않음. 전역 집계는 그대로 `logging::stats()`로 읽음. Fallback delta: none.
- `logging`의 `dotted_groups`에서 한 span의 필드가 같은 그룹을 필드마다 따로 열어 `"http":{"method":"GET"},"http":{"path":"/a"}`처럼
  중복 키를 쓰던 문제를 고침. span 필드를 그룹 경로의 첫 등장 순서로 모아 한 객체로 씀. span과 event의 같은 그룹은 Go처럼 각각 씀.
- `iris_h3` 연결이 첫 후보 주소의 서버가 QUIC `CONNECTION_REFUSED`로 거절하면 다음 후보를 바로 시도함. 전에는 그 거절로 연결 전체가 끝남.
- `iris_h3::Client::close`가 GOAWAY 등으로 캐시에서 빠졌지만 응답 본문이 아직 쥔 연결도 닫음(README 계약, Go `Transport.Close`).
  전에는 그 연결과 UDP 소켓이 서버가 닫을 때까지 남고 본문을 계속 읽을 수 있었음.
- `logging` 시간대 조회가 첫 후보 디렉터리의 파일이 TZif가 아니면 Go처럼 다음 디렉터리를 봄. 전에는 바로 실패함.
- `healthprobe` 오류 문구가 비밀번호에 `?`·`#`가 든 URL과 앞뒤 공백이 있는 URL에서 userinfo를 그대로 보이던 문제를 고침.
  해석되지 않거나 포트가 숫자가 아닌 URL은 마지막 `@`까지 가림.
- `iris_h3` 서버가 응답을 끝내지 못하고 버리는 요청 스트림을 FIN 대신 reset함. handler 시작 전(헤더 기한 초과, 종료 기한에 따른 강제 종료)은
  `H3_REQUEST_REJECTED`, 시작 뒤(패닉, 강제 종료, 응답 쓰기 실패)는 `H3_INTERNAL_ERROR`임. 헤더 없는 FIN을 받은 h3 클라이언트가
  `H3_FRAME_UNEXPECTED`로 연결 전체를 닫아, 같은 연결의 다른 요청까지 실패하던 문제를 고침. 헤더가 1 MiB를 넘어 h3가 431로 직접 답한
  스트림은 그대로 FIN으로 닫아 응답을 잃지 않음.
- `iris_h3` 서버의 handshake 기한(10초)이 QUIC handshake와 h3 설정(제어 스트림 열기)을 함께 묶음. 단방향 스트림을 허용하지 않는 상대가
  `max_connections` 자리를 계속 차지하던 문제를 고침.
- `gotext::duration::parse`가 소수 부분을 모든 자릿수의 정수 계산으로 구해 나노초 미만을 버림. Go `time.ParseDuration`은 float64로 계산해 소수 10자리 이상 입력 일부에서 정확한 값보다 1 ns 작은 값을 내지만, 그 오차는 따르지 않음. 소수 10자리 이상 입력 기록 중 Go 값이 정확한 값과 다른 1,501건은 Go 기록에서 뺌.
- `logging::Error`가 원인을 `source()`로 돌려줌. `Guard` drop이 2초 안에 stdout에 쓰지 못한 줄을 `stdout_dropped`에 더하고 stdout 쓰기를 멈춤.
  이 줄들이 파일 요약 줄의 잃은 줄 수에서 빠지던 문제를 고침.
- `iris_h3` 서버가 요청 데이터를 quinn이 받은 조각 그대로 h3에 넘김. 읽을 때마다 16 KiB 버퍼를 0으로 채우고, 부분 조각 하나가 16 KiB 할당을 붙잡아
  다음 읽기가 새로 할당하던 문제를 없앰. `reload_interval`이 지금 시각에 더할 수 없을 만큼 크면 `bind`가 `Kind::Config`로 거절함.
  전에는 재적재 작업이 패닉해 인증서 재적재가 조용히 멈춤.
- `iris_h3` 서버가 handler에 넘기는 요청의 extensions에 상대 주소 `iris_h3::RemoteAddr`를 넣음(Go `Request.RemoteAddr`).
  IPv4-mapped IPv6 주소는 IPv4로 바꾸고, 요청마다 연결의 현재 주소를 읽음.
- `jsonv::Invalid`가 거부한 바이트 위치와 이유를 담음(공개 API 변경). `offset()`, `reason()`(`Reason`)을 더하고 표시 문구가
  `invalid JSON at byte offset N: <이유>`가 됨. `Visit::scalar`는 값을 거부할 때 `Rejected`를 돌려줌. `Invalid`를 직접 만들던 소비자는 자기 오류 타입을 둬야 함.
- `logging` 파일 대기열을 닫고 비우는 동안 새로 남긴 줄이 대기열의 앞선 줄보다 먼저 파일에 쓰이던 순서 역전을 고침.
  시간대 파일(`TZ`, `/etc/localtime`)을 막히지 않게 열어 10 MiB 이하 정규 파일만 읽음. FIFO나 장치 파일이 지정돼도 멈추지 않고, Go처럼 10 MiB를 넘으면 거부함.
  POSIX TZ 규칙의 시·분·초에 붙은 부호(`ABC--5`)를 거부함. 비ASCII 문자가 하나라도 있으면 Bearer·쿼리 비밀 가림 정규식을 늘 돌리던 것을, 대소문자 접기로
  ASCII 글자가 되는 `ſ`(U+017F)·`K`(U+212A)가 있을 때로 좁힘. 가림 결과는 같음.
- `healthprobe` 오류 문구의 URL에서 userinfo를 뺌(Go는 그대로 씀). TLS 설정 작업이 런타임 종료로 취소되면 `ClientError::Cancelled`(공개 API 변경),
  확인 작업이 취소되면 `health check was cancelled`로 실패함. 전에는 `JoinError::into_panic`이 취소에서 패닉함.
- `workercontract::ProfileFileChecker::run`이 런타임 종료로 파일 확인 작업이 취소되면 패닉하지 않고 끝남.
  설정 배열 항목의 모양 대조를 모양 서명끼리 짝짓도록 바꿔 항목 수에 비례하게 함. 64 KiB 최악 입력이 260 ms에서 약 3.5 ms로 줄고 판정과 오류 문구는 같음.
- `gotext::float`이 최단 표기를 스택 버퍼에서 만들어 호출당 힙 할당이 7.68회에서 1.73회로 줄어듦(100만 값 측정, 출력 동일).
  `ParseDuration`의 소수 자릿수 넘침 경계 기록 15건을 Go 기록에 더함.

- `iris_h3`가 이름 조회 결과의 주소를 여럿 시도함(공개 API 변경). `candidates`가 선호 패밀리부터 IPv4·IPv6를 번갈아 최대 4개 후보를 만들고,
  `resolve`는 주소 하나 대신 그 후보 목록을, `connect`는 주소 하나 대신 후보 슬라이스를 받음. `select_address`를 지움.
  `Client`와 `connect`는 앞 후보가 그 주소 때문에 실패하면(dial guard 거부, 로컬 소켓·연결 시작 실패, QUIC handshake 시간 초과) 바로,
  250 ms 안에 연결되지 않으면 다음 후보를 시작해 먼저 연결된 하나만 씀. 상대가 응답한 실패(인증서·ALPN·QUIC 연결 오류)는 그대로 끝냄.
  모든 후보가 주소 때문에 실패하면 가장 앞 후보의 오류를 돌려줌. 시도 전체는 `handshake_timeout` 안이며, 연결 뒤 요청은 한 번만 보냄.
  IPv6에서만 듣는 `localhost`처럼 고른 주소 하나만 응답하지 않는 이중 스택 상대에 연결하지 못하던 문제를 고침.
- `envutil` dotenv가 1 MiB를 넘는 파일을 `DotenvProblem::TooLarge`(`dotenv file is larger than 1048576 bytes`)로 거부함.
- `envutil` dotenv 줄 한도 오류가 실제 한도를 알림. 65,536바이트 줄을 거부하면서 `longer than 65536 bytes`라고 쓰던 문구를
  `longer than 65535 bytes`로 고침. 받는 줄 길이(LF 앞까지 65,535바이트, CRLF 줄은 CR 포함, Go `bufio.Scanner`와 같음)는 그대로임.
- `iris_h3::Client::send`가 연결이 없을 때만 쓰는 dial 상태를 힙에 따로 둠. `send` future가 9,912 B에서 2,536 B로 줄어,
  요청 경로를 감싸는 소비자 async fn이 clippy `large_futures` 상한(16 KiB)을 넘지 않음. 동작은 그대로임.
- `iris_h3` 서버 공개 API 변경. `ServerOptions`에 `header_read_timeout`(0이면 `bind`가 거절)과 `max_connections: Option<NonZeroUsize>`를 더함.
  헤더를 다 보내지 않는 요청 스트림은 기한에 끊어 연결과 종료를 붙잡지 않고, 연결 수가 상한에 닿으면 새 연결을 handshake 전에 거절함.
  `ServerOptions`를 구조체 리터럴로 만드는 소비자는 두 필드를 채워야 함.
- `iris_h3::Client`의 `handshake_timeout`이 QUIC handshake뿐 아니라 이름 조회·dial guard·h3 설정까지 dial 전체에 걸림. `send`가 요청 `extensions`를 버리지 않음.
  이름 조회 결과 중 한 주소만 시도하는 동작은 그대로임.
- `sqlitedb::Db::close`가 시작된 뒤 들어온 쓰기는 `WriteError::NotStarted(Error::Closed)`, 읽기는 `Error::Closed`로 바로 끝남.
  유휴 뒤 다시 여는 쓰기 연결은 파일을 만들지 않아, 지워진 데이터베이스를 빈 파일로 되살리지 않음.
- `healthprobe`가 상태가 2xx가 아니면 본문을 읽지 않고 상태로 실패함. URL userinfo를 `Host`와 요청 대상에서 빼고, 오류가 원인을 `source()`로 돌려줌.
- `httputil::read_limited`의 한도 초과 문구를 `httputil: body exceeds limit: max_bytes=N`으로 바꿈(요청 본문에도 씀). 상대가 알린 길이가 커도
  받은 양보다 1 MiB 넘게 버퍼를 미리 잡지 않아, 한도를 크게 잡은 호출에서 용량 패닉이 나지 않음. `constant_time_eq`가 `AsRef<[u8]>`를 받음.
- `envutil` dotenv가 디렉터리를 가리키는 symlink를 `NotRegular` 대신 디렉터리 오류(`dotenv path is directory`)로 거부함.
- `kakaoformat`이 구분자 글리프를 입력 한 번 훑기로 고름. 사용자 정의 영역(PUA) 문자가 많은 입력도 렌더 시간이 길이에 비례함.
- 모든 공개 타입이 `Debug`를 구현하고 `missing_debug_implementations`를 deny로 둠. 비밀이나 큰 버퍼는 `Debug`에 내용을 싣지 않음.
- TLS 암호 공급자를 ring에서 aws-lc-rs로 바꾸고 rustls를 0.23.48로 올림. `iris-h3` 서버·클라이언트와 `healthprobe`의 키 교환이 하이브리드 양자내성 `X25519MLKEM768`을 먼저 쓰고, 지원하지 않는 상대와는 P-384·X25519·P-256으로 연결함. rustls 0.23.48이 ring 공급자를 deprecated로 바꾼 데 따른 전환이며, `httputil`·`workercontract`·`sqlitedb`의 SHA-256도 aws-lc-rs로 옮겨 빌드 대상 의존성 그래프에서 ring을 없앰(`Cargo.lock`에는 `quinn-proto`의 wasm 전용 의존성으로만 남음). 인증서 서명 알고리즘은 바뀌지 않음.
- `envutil`에 Go `Int64E`에 해당하는 `Env::int64`를 더함. 값은 `Env::int`와 같은 i64이고, 오류 문구가 Go처럼 `envutil: invalid int64 env KEY (...)`로 나옴.
- `logging` 크레이트를 추가함. hololive-bot·chat-bot-go-kakao의 로거 사본을 합치고, 서비스별 프라이버시 키와 점 구분 그룹은 `Policy`로 받음.
  파일 쓰기와 회전을 전용 스레드로 옮김. 로그를 남기는 스레드는 대기열(256줄)이 찼을 때만 기다리고 줄을 버리지 않음. `Guard` drop은 시간 상한 없이 대기열을 모두 쓴 뒤 돌아옴.
  점 구분 필드는 구간 하나라도 가릴 키이면 가림. 오류 문구는 Go처럼 원인을 이어 붙임. 새 의존성은 tracing-subscriber 0.3.23, regex 1.13.2, flate2 1.1.11.
- `jsonv`가 깊이와 수 범위 정책을 `Syntax`로 받고, 같은 검사를 하면서 값을 호출자의 `Visit`에 넘기는 `Syntax::parse`를 공개함.
  `validate`의 판정과 속도는 그대로이며, UTF-8 확인과 검사를 한 번에 하는 `validate_bytes`를 더함. 문법 판정을 Go 1.27.4 `jsontext` 기록 3,222건으로 고정함.
- `gotext` 크레이트를 추가함. Go `Duration.String`·`ParseDuration`, `FormatFloat('g', -1)`, `encoding/json` 실수 표기를 한곳에 두고 Go 1.27.4 기준 기록 13,218건으로 고정함.
  `workercontract`·`sqlitedb`에 따로 있던 Go `Time.UnixMilli` 변환도 `gotext::time::unix_milli` 하나로 합침.
  hololive-bot·chat-bot-go-kakao의 사본을 대신함. JSON 실수 표기는 동률 판정용 767자리 정확 전개 없이 Go와 같은 글자를 내고, `-0.0`은 Go `encoding/json`·`log/slog`처럼 `-0`으로 씀.
- `envutil::Error`·`workercontract::Error`를 문자열 래퍼에서 원인별 열거형으로 바꿈. 표시 문구는 그대로이며, 바꾸기 전 문구를 시험으로 고정함.
  envutil dotenv는 정규 파일만 읽어 FIFO 경로에서 멈추지 않음. `httputil::read_limited`는 한 조각 본문을 복사하지 않고 돌려주고, 여러 조각일 때 버퍼를 한도 안에서 미리 잡음.
- `workercontract::write_prometheus`가 샘플마다 라벨 문자열과 이스케이프 사본을 만들지 않고 바로 씀(작업자 5개 스크레이프 143→84 µs, 출력 동일).
- `kakaoformat::is_open_chat`을 지움. Iris 웹훅의 방 종류 판별이라 `iris_client::webhook::is_open_chat`으로 옮김.
- `kakaoformat::render`가 `\r`이 없으면 단독 CR 처리용, `[`가 없으면 작업 목록용 마크다운 파싱을 건너뜀(Go 기준 출력 6,679건 동일,
  한 줄 평문 2.49→1.86 µs, 일반 메시지 9.3→6.9 µs). 겹치는 구분자 편집이 원문 조각을 두 번 내던 경로를 막고, 표 연속 줄 처리에서 빈 줄 목록을 인덱싱하지 않음.
- `iris_h3::Client`가 연결 캐시 잠금을 쥔 채 이름 조회·dial guard·handshake를 하지 않음. 동시에 연결이 필요해진 요청은 dial을 차례로 기다려 앞선 dial이 성공하면 그 연결을 함께 쓰고,
  `close`는 진행 중인 dial을 기다리지 않고 끊으며, 닫은 뒤의 `send`는 다시 연결하지 않고 `Kind::Closed`로 실패함. 재연결은 주소 패밀리별
  `quinn::Endpoint`를 다시 쓰되 멈춘 endpoint는 버리고 다음 dial에서 새로 만들며, `close`는 캐시한 endpoint도 놓으며, h3 드라이버가 끝난 연결은 닫힌 것으로 봄. `Roots::from_der`와 `Verifier`를 공개함.
  서버의 handshake 실패 로그를 warn에서 debug로 낮춰, 원격 상대가 버린 handshake마다 경고 줄이 쌓이지 않게 함.
- `sqlitedb` 쓰기 기한 처리. 기한 때문에 중단된 문장을 닫힘이 오류로 돌려줘도 `Aborted` 대신 `Expired`로 알림. `COMMIT` 전에 busy timeout을
  설정값으로 되돌려 기한 직전의 커밋이 잠금 대기로 `CommitUnknown`이 되지 않게 함. `BEGIN`의 손상·I/O 오류를 기한이 지났다는 이유로
  `Error::Deadline`으로 가리지 않음. 커밋 훅·진행 처리기를 쓰기마다 다시 달지 않고 연결마다 한 번 닮. 쓰기 연결을 slot 잠금 밖에서 염.
  닫힘이 성공한 뒤 busy timeout 복원이 실패하면 닫힘을 실행하지 않았다는 뜻의 `NotStarted` 대신 새 `WriteError::RolledBack`으로 알리고
  쓰기 연결을 버림. `WriteError`를 빠짐없이 match하는 소비자는 갈래를 하나 더해야 함.
  관문은 허가를 받은 대기자를 지울 때 대기열 전체를 다시 훑지 않음(대기자 2만 개를 비우는 시간 341~392 ms → 3.1~3.3 ms).
  `tokio::select!`에 필요한 `macros` 기능을 선언해 `sqlitedb`만 단독으로 빌드해도 컴파일됨.
- `workercontract::ExecutorTracker`가 수동 `end_attempt`·`stop_workers` 대신 drop될 때 해제되는 `Attempt`·`Workers` guard를 돌려줌.
  추적기는 상태를 `Arc`로 나눠 갖는 복제 가능한 핸들이라 guard를 spawn한 작업으로 옮길 수 있음. 취소·패닉으로 끝난 시도가 실행 중 수에 남던 문제를 고침.
- `retry` 크레이트를 지움. 스택의 어느 저장소도 의존하지 않았고, `max_interval`을 jitter가 넘기던 계산을 고칠 소비자가 없음.
- `workercontract`·`sqlitedb`의 epoch 밀리초를 Go `UnixMilli`처럼 부호 있는 `i64`로 셈. 시계가 1970년 이전이면 0 대신 음수를 남김.
  `workercontract`의 `checked_at_epoch_ms`·`observed_at_epoch_ms`·`file_checked_at_epoch_ms`·`last_success_at_epoch_ms`가 `i64`이고,
  시각 지표는 `MetricValue::Timestamp`로 냄. `ProfileFileChecker::run`은 profile 파일을 블로킹 스레드에서 읽음.
- healthprobe가 `https` TLS 설정을 실행마다 한 번만 블로킹 스레드에서 만들고, `https` 연결을 모든 확인이 끝난 뒤 닫음.
  기한 초과로 끊긴 단일 확인(`--body`)이 CONNECTION_CLOSE 없이 끝나던 문제와, 닫기 대기(최대 100 ms)가 4초 확인 기한을 쓰던 문제를 고침.
- `envutil::Env`의 Go식 기본값 인자를 걷어냄. `Env::string`을 지우고(`Env::get`을 씀), `Env::int`·`Env::bool`은 비었거나 없으면 `None`을 돌려줌.
  기본값은 호출자가 `unwrap_or`로 정함.
- `iris_h3::Server::serve`가 종료 기한을 `shutdown` future의 출력(`tokio::time::Instant`)으로 받고 `Drained`(완료, 또는 강제 종료와 남은 요청·응답 수)를
  돌려줌. `ServerOptions::drain_timeout`을 지우고, 기한을 두 번 쓰던 종료 대기를 한 번으로 줄임. 종료 중 새 연결은 바로 거절하고 handshake 중인 연결은 끊음.
  본문 읽기 기한이 지나거나 읽기가 실패하면 STOP_SENDING(`H3_REQUEST_CANCELLED`)을 보냄. 서버 스트림 어댑터를 직접 두어, handler가 읽기가 대기 중인
  본문을 drop해도 h3-quinn `stop_sending`의 `unwrap` 패닉 없이 응답함. 종료 중 GOAWAY 뒤에 도착한 요청은 계속 `H3_REQUEST_REJECTED`로 거절함.
  handshake 실패와 handler 패닉을 tracing으로 남김.
- `iris_h3::Error`가 QUIC 연결·스트림, TLS·QUIC 설정, bind, CA·인증서 해석, 이름 조회, dial guard 오류의 원인을 `source()`로 돌려줌. 표시 문구는 그대로임.
- `kakaoformat` 렌더 비용을 입력 길이에 비례하게 함. 리터럴 URL 안 구분자 런의 닫힘 판정, URL 안 백슬래시 이스케이프, 링크로 덮인 여는 구분자의 만료, 닫히지 않은 `<sup>`·`<sub>` 탐색,
  같은 토큰 안 URL 재탐색이 입력 길이의 제곱으로 늘던 경로를 고침(50 KB 공격 입력 0.3~0.9 s → 10~30 ms). 출력은 바꾸기 전 구현과 무작위 입력 200만 건에서 같고 Go 기준 기록도 그대로 통과함.
- `sqlitedb` 종료 정리. reader가 연결을 돌려준 직후 닫힘이 실행되면 남은 허가 수를 열린 reader로 세어 `CheckpointIncomplete`를 잘못 내던 문제를 고쳐, 실제로 빌려 간 연결만 셈.
  닫힌 뒤에는 허가를 이미 받은 읽기도 새 reader 연결을 열지 않고 `Error::Closed`로 끝나며, 읽기 함수가 패닉해도 빌려 간 연결 수가 남지 않음.
  배경 유지보수가 이미 시작한 유휴 연결 정리를 종료 신호로 버리지 않고 끝까지 기다려, 닫힘의 WAL checkpoint와 겹치지 않음.
- `workercontract` 설정 검증이 집합(`BTreeSet`·`HashSet`)처럼 원소 순서를 바꾸는 컬렉션을 위치가 아니라 모양으로 맞춰, 유효한 설정을 `got object, want scalar`로 거절하지 않음.
- 크레이트마다 `LICENSE`(저장소 루트 `LICENSE`를 가리키는 symlink)를 둠. Git 의존으로 받은 크레이트 디렉터리에 라이선스 원문이 없어 iris-console 릴리스의 제3자 라이선스 수집이 거절하던 문제를 고침.
- HTTP/3 종료 정리. `iris_h3::Client::close`는 연결을 닫은 뒤 최대 100 ms 동안 endpoint가 비기를 기다려, 곧바로 끝나는 프로세스(healthprobe 등)도
  CONNECTION_CLOSE를 보냄. `iris_h3::Server`는 종료 중 진행 중 요청이 끝나고 보낸 응답을 상대가 모두 확인 응답한 연결을 바로 닫아, 닫지 않는
  유휴 클라이언트가 종료를 붙잡지 않으면서도 느린 경로에서 큰 응답의 끝부분이 잘리지 않음.
- Rust 규칙 점검 반영. `iris_h3::Error`가 원인 오류를 `source()`로 돌려줘 CA·인증서·키 파일 읽기 실패의 `io::Error`가 남음.
  `Env::get`을 더해 기본값 없이 `Option`으로 읽고, healthprobe가 빈 문자열을 "없음"으로 쓰지 않게 함. PEM 크기 상한은 `usize`로 비교함.
- 구현 리뷰 반영. `jsonv::validate`는 serde_json과 같은 127단계까지만 중첩을 받고, f64로 유한하지 않은 정수(400자리 등)도 거부하며, 값 자리 문자열은 복사하지 않고 검사함.
  `iris_h3::load_roots`를 더하고 CA·서버 인증서·키 파일을 막히지 않게 열어 정규 파일만 1 MiB까지 읽으며, 인증서 재적재를 블로킹 스레드에서 함.
  healthprobe는 환경 값을 `envutil::Env` 규칙(앞뒤 공백 제거, UTF-8 아니면 오류)으로 읽음.
- 공개 API에서 Go식 빈 값과 콜백 묶음을 걷어냄. `Env::string_or_secret_file`은 `Option<String>`, `iris_h3::ClientOptions::server_name`과
  healthprobe 설정의 CA·서버 이름은 `Option<String>`을 씀.
  `workercontract`는 `queue_backend`·`queue_scope` 대신 `QueueTarget`을, `load_profile_from`은 `ProfileLookup` 대신 `&envutil::Env`를 받음.
  `sqlitedb::Migration`은 `Cow<'static, str>`을 담고 `const fn from_static`을 더함.
- `jsonv`를 `validate`만 남기고 JavaScript 속성 순서를 따르는 값 모델, `must_marshal`·`to_vec`·`format_float`, 문자열 도우미를 지움.
  `validate`는 유한하지 않은 수도 거부함.
- `iris_h3::Client::close`가 응답 본문이 쥔 연결도 바로 닫음.
- 비밀 파일을 64 KiB까지만 읽음.
- `sqlitedb::Error::Joined`가 첫 오류를 `source`로 드러냄.
- `iris-h3`의 손으로 짠 PEM 해석기를 지우고 `rustls-pki-types`로 읽음. 비 PEM 자료·인증서 밖 블록·헤더를 거부하는 규칙은 그대로 둠.
- healthprobe 오류를 문자열 대신 `Error` 열거형으로 바꾸고, 본문은 `httputil::read_limited`로 읽음. 환경은 `envutil::Env`로 읽음.

- iris-client-go f0c3de2의 범용 Rust 크레이트 9개(`envutil`, `healthprobe`, `httputil`, `iris-h3`, `jsonv`, `kakaoformat`, `retry`, `sqlitedb`, `workercontract`)를 그대로 옮김.
