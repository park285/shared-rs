# 변경 이력

## 미출시

## v0.4.0 - 2026-12-30

봇 세 곳과 Iris에 따로 있던 로깅, HTTP/3 클라이언트, 비밀 파일 검사, Gemini 응답 해석을 합쳤습니다. `iris-shared-h3`와 `iris-shared-logging`은 공개 API가 바뀌므로 코드를 함께 고쳐야 합니다.

### 새 크레이트

- `iris-shared-gemini` 0.1.0은 Gemini API 응답을 해석합니다. HTTP 클라이언트와 재시도, 인증 정보 읽기는 들어 있지 않습니다.
  - `sse::Decoder`는 본문 조각을 받아 이벤트로 나눕니다. 이벤트 하나와 스트림 전체의 크기를 `Limits`로 제한하며, `finish()`를 부르기 전에는 끝이 잘린 이벤트를 내보내지 않습니다.
  - `generate::Chunk`는 `null`인 필드를 빈 값으로 읽고, 응답에 담긴 `error`는 `DecodeError::Api`로 돌려줍니다.
  - `decisions::BadRequest`는 400 본문에서 안전 차단 코드와 사유를 읽습니다. `endpoint`는 `us`와 `eu`를 포함한 Vertex 주소를 만듭니다.

### 호환되지 않는 변경

- `iris-shared-h3` 0.4.0의 `ServerOptions`, `ClientOptions`, `QuicSettings`는 `#[non_exhaustive]`입니다. `ServerOptions::new`와 `ClientOptions::new`로 만든 뒤 필요한 필드만 바꾸세요.
- `iris-shared-h3` 0.4.0 서버는 최대 연결 수를 반드시 지정해야 합니다. 한 주소가 쓸 수 있는 연결은 기본으로 전체의 4분의 1이며 `max_connections_per_peer`로 바꿉니다. IPv6는 같은 네트워크를 한 주소로 셉니다.
- `iris-shared-h3` 0.4.0은 서버와 인증서 해석을 `server`, `x509` 기능으로 나눴습니다. 둘 다 기본으로 켜집니다. `TrustAnchors::PinnedLeaves`는 `x509`가 있어야 합니다.
- `iris-shared-logging` 0.3.0은 파일 출력과 시간대 조회를 기본 기능 `file`로 나눴습니다. 파일에 기록하지 않는 프로그램은 `default-features = false`로 내장 시간대 데이터까지 뺄 수 있습니다.

### 추가와 개선

- `iris-shared-h3` 0.4.0의 `Connection::open`은 요청 헤더를 보낸 시점과 본문을 보내는 단계를 나눕니다. 보내지 않은 것이 확실한 요청만 다시 보낼 때 씁니다. `client_config`는 `ClientSettings`로 세션 티켓 수를 받고, `Error::is_stream_scoped`는 연결을 계속 써도 되는 오류인지 알려 줍니다.
- `iris-shared-h3` 0.4.0은 요청 본문을 보내다 취소하면 스트림을 `H3_REQUEST_CANCELLED`로 재설정합니다. 종전에는 서버가 잘린 본문을 정상으로 끝난 요청으로 받을 수 있었습니다.
- `iris-shared-h3` 0.4.0 서버는 응답을 보내는 동안 상대가 60초 동안 데이터를 전혀 받지 않으면 그 스트림만 재설정합니다. 종전에는 상대가 연결만 유지하면 응답 본문과 스트림이 계속 남았습니다. 느리더라도 계속 받는 클라이언트는 응답을 끝까지 받습니다.
- `iris-shared-logging` 0.3.0에 `Console`을 추가했습니다. 표준 출력이나 표준 오류에 UTC 시각의 JSON을 쓰고, systemd 저널에서 읽을 수 있게 우선순위를 붙입니다. `rust_log_filter`는 `RUST_LOG` 형식의 대상별 수준을 해석합니다. 비밀 가림은 `regex` 없이 처리하며 가리는 대상은 같습니다.
- `iris-shared-envutil` 0.2.4에 `FileAccess::TrustedOwner`를 추가했습니다. 소유자가 root이거나 실행 사용자이고 권한이 `0644` 이내인 파일만 읽으며, 경로 어디에든 심볼릭 링크가 있으면 거부합니다. Linux 5.6 이상이 필요합니다.
- `iris-shared-workercontract` 0.2.4는 `Registry` 없이도 진단을 만들 수 있습니다.
  - `LoadedProfile::from_bytes`는 이미 읽은 바이트를 파일과 같은 규칙으로 검사합니다.
  - `DiagnosticsEnvelope::new`, `ExecutorDiagnostics::new`, `QueueDiagnostics::new`는 `complete`와 `stale`을 계약대로 계산합니다.
  - `DiagnosticsEnvelope::write_prometheus`는 만들어 둔 진단을 `Registry`와 같은 지표로 출력합니다.
- `iris-shared-logging`과 `iris-shared-workercontract`는 숫자를 `itoa` 대신 표준 라이브러리로 출력합니다. 출력 형식은 같습니다.
- `iris-shared-healthprobe` 0.3.7은 `iris-shared-h3` 0.4.0을 사용합니다. 동작은 같습니다.
- `make rust`는 패키지마다 기본 기능을 끈 조합도 Clippy로 검사합니다.

## v0.3.13 - 2026-12-29

- `iris-shared-envutil` 0.2.3에 `read_protected`와 `duration`을 추가했습니다. `read_protected`는 비밀 파일을 크기 한도 안에서 읽고 버퍼를 해제할 때 지웁니다. 허용할 권한은 `FileAccess`의 `Unrestricted`, `GroupReadable`, `OwnerOnly` 중에서 고릅니다. `duration::parse`와 `duration::format`은 `1m30s` 형식의 기간을 다룹니다. `Env::secret`의 허용 조건과 오류는 그대로입니다.
- `iris-shared-sqlitedb` 0.3.4에 `open_immutable`과 `verify_migrations`를 추가했습니다. `open_immutable`은 닫힌 DB를 파일을 만들지 않고 읽기 전용으로 엽니다. 다른 프로세스가 쓰는 중이거나 WAL이 남은 DB에는 쓰면 안 됩니다. `verify_migrations`는 적용된 마이그레이션이 목록과 같은지 확인하고 적용된 개수를 돌려줍니다.
- `iris-shared-templates-sqlite` 0.1.2에 `OfflineStore`와 `load_publication`을 추가했습니다. `OfflineStore`는 저장소를 연 프로세스가 없을 때만 게시본을 읽습니다. 파일 권한이 안전하지 않거나, 복구할 WAL이 남았거나, 마이그레이션이 다르면 거부합니다.
- `iris-shared-templates-sqlite` 0.1.2는 `SqliteStore`를 닫거나 해제하면 30초 주기의 감시 작업도 바로 끝냅니다. 종전에는 이 작업이 최대 30초 동안 남아 있었습니다.

## v0.3.12 - 2026-12-26

- 12개 크레이트 모두 Rust 1.101.0 이상이 필요합니다. 공개 API와 저장 형식은 그대로입니다.
- `iris-shared-jsonv` 0.2.2는 역직렬화 중 방문자가 타입 오류를 처리해도 해당 값의 구문과 중복 키를 끝까지 검사합니다. `01`처럼 잘못된 숫자의 일부만 읽고 다음 값으로 넘어갈 수 없습니다.
- `iris-shared-kakaoformat` 0.2.3은 셀 안의 줄바꿈도 표 출력 한도에 포함합니다. 열이 넘치거나 출력 한도를 초과하면 표를 원문으로 남깁니다. 역슬래시 뒤의 `|`와 유니코드 공백으로 시작하는 셀도 구분합니다.
- `iris-shared-cache` 0.1.3은 만료 순서가 섞인 항목을 한 번에 정리합니다. 키를 해시하다 패닉이 나도 인덱스에서 사라진 항목이 용량을 차지하지 않습니다.
- `iris-shared-httputil` 0.2.3과 `iris-shared-h3` 0.3.5는 긴 본문을 처리하는 동안 다른 작업에도 실행 기회를 줍니다. HTTP/3 응답은 트레일러 검증이 끝나야 완료됩니다.
- `iris-shared-logging` 0.2.4는 같은 시각에 회전한 `.gz` 원본과 `.gz.gz` 압축본을 보관 개수에 한 번만 셉니다. `iris-shared-workercontract` 0.2.3은 Prometheus 지표를 쓸 때 긴 라벨 전체를 임시 버퍼로 복사하지 않습니다.
- `iris-shared-envutil` 0.2.2, `iris-shared-templates` 0.1.1과 `iris-shared-templates-sqlite` 0.1.1은 환경 변수와 템플릿을 읽고 비교할 때 불필요한 복사를 줄였습니다.

- `iris-shared-healthprobe` 0.3.6의 컨테이너 점검(`--container`)은 응답하지 않는 대상을 URL과 `deadline exceeded`로 알립니다. 종전에는 `container healthcheck timed out`이나 `invalid healthcheck message`만 나와 어느 대상이 멈췄는지 알 수 없었습니다. 이를 위해 각 대상의 기한을 리스너가 연결을 받은 때부터 3.75초로 줄였습니다. 명령의 전체 기한 4초와 종료 코드, `--container` 없는 단발 점검의 대상별 기한 4초는 그대로입니다.
- `iris-shared-sqlitedb` 0.3.3은 읽기·쓰기 연결을 열 때마다 준비된 SQL 문 캐시를 256개로 설정합니다. 종전에는 `rusqlite` 기본값인 16개여서, 그보다 많은 종류의 SQL 문을 번갈아 쓰면 같은 문을 다시 컴파일했습니다. 공개 API와 다른 연결 설정, 쿼리 결과는 그대로입니다.
- `iris-shared-logging`은 로거가 만드는 시각 형식(`YYYY-MM-DDTHH-MM-SS.mmm`)과 정확히 일치하는 파일만 백업으로 인식합니다. 시를 한 자리로 쓰거나 밀리초 앞에 쉼표를 넣은 이름처럼 형식이 다른 파일은 더 이상 압축하거나 개수·기간 제한에 따라 지우지 않습니다. 로거가 만드는 백업 이름과 정리 기준은 그대로입니다.
- `make rust`에서 Clippy가 컴파일 오류를 직접 출력합니다. 검사 대상 패키지를 고를 때 `jq`가 필요합니다.
- 내부 정리로 `iris-shared-h3` 클라이언트의 중복 종료 플래그와 엔드포인트 세대 번호, `iris-shared-logging` 파일 기록기의 불필요한 잠금, `iris-shared-workercontract` 지표의 중복 확인을 없앴습니다. `iris-shared-logging`에서 쓰지 않는 개발 의존성도 뺐습니다. 공개 API와 지표 이름은 그대로입니다.
