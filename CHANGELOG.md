# 변경 이력

## 미출시

## v0.4.1 - 2026-12-30

- `iris-shared-workercontract` 0.2.5는 `http`와 `tokio`를 선택 기능으로 나눴습니다. 둘 다 기본으로 켜지므로 기존 소비자는 고칠 것이 없습니다.
  - `http`를 끄면 `Registry::response`가, `tokio`를 끄면 `QueueSampler`와 `ProfileFileChecker::run`이 빠집니다.
  - 프로필만 검사하는 프로그램은 `default-features = false`로 `tokio`, `http`, `bytes`를 의존성에서 뺄 수 있습니다.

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
