# 변경 이력

## 미출시

- `iris-shared-llm` 0.1.0에 Gemini·Vertex AI와 OpenAI Responses·Anthropic Messages 프로토콜을 모아 2027-01-02에 게시했습니다. `iris-shared-gemini` 사용자는 [모듈 경로와 사용량 확인 방법](README.md#llm-프로토콜-전환)을 변경해야 합니다.
- 게시 전에 봇 저장소의 `iris-shared-llm` 사본을 만들던 `make llm-snapshot`을 없앴습니다. ChatBotRs·TwentyQ·Hololive는 게시본을 사용합니다.
- Gemini SSE 이벤트가 한도에 정확히 맞을 때 줄 구분자가 여러 조각으로 나뉘어도 더 이상 초과로 판정하지 않습니다.
- `iris-shared-logging`은 로그 파일에 쓰거나 회전할 때 그 파일에 공유 잠금을 겁니다. 배타 잠금을 걸고 파일을 비우는 롤업 스크립트와 함께 쓰면 비우는 순간의 기록이 사라지지 않습니다.
- `iris-shared-templates-sqlite`는 첫 게시의 커밋 결과를 알 수 없거나 다른 작업과 충돌하면 DB 파일을 지우지 않습니다. 게시가 확실히 실패했을 때만 만들던 파일을 정리합니다. Fallback delta: none.
- `iris-shared-llm`은 Anthropic 스키마를 변환할 때 `const`, `enum`, `default`, `examples`의 값과 이름이 `type`인 속성을 바꾸지 않습니다.
- 모듈의 소유 관계를 정리해 서로 참조하던 모듈을 나눴습니다. 공개 API는 같습니다.
- `iris-shared-logging`은 회전할 로그 파일을 열지 못해 잠그지 못하면 이름을 바꾸지 않습니다. 그 줄은 쓰기 실패로 세고 다음 기록에서 다시 시도합니다. 쓰기 권한이 없는 파일은 전처럼 옮기고 새 파일에 씁니다. Fallback delta: none.
- `iris-shared-templates-sqlite`는 실패한 첫 게시의 파일을 지우지 못하면 경고를 남깁니다.

## v0.4.6 - 2026-12-31

- `iris-shared-logging` 0.4.0은 실행 파일에 넣는 시간대 DB를 `tzdb-bundle` 기능으로 나눕니다. 기본으로 켜지므로 기본 기능을 쓰는 소비자는 고칠 것이 없습니다.
  - `default-features = false`에 `file`만 켜면 시간대 DB를 넣지 않고 시스템 zoneinfo만 읽습니다. 전처럼 쓰려면 `tzdb-bundle`도 켭니다.
- `iris-shared-logging` 0.4.0이 `civil_date`를 공개합니다. 1970-01-01부터 센 일수를 `(연, 월, 일)`로 바꾸는 `const fn`이며 `i64` 전 범위를 받습니다.
- 내부 구현을 Rust 1.101 표준 API(`DropGuard`, `array_windows` 등)로 정리했습니다. 공개 API와 동작은 같습니다.
- `healthprobe`, `iris-h3`, `logging`, `sqlitedb` 시험의 고정 대기를 신호 대기와 가상 시계로 바꿨습니다. 공개 API와 동작은 같습니다.

## v0.4.5 - 2026-12-30

- `iris-shared-gemini` 0.1.2의 `Chunk::from_event`는 데이터가 0바이트인 SSE 이벤트만 건너뜁니다. 0.1.1은 공백이나 줄바꿈만 있는 데이터까지 건너뛰어 손상된 스트림을 알아채지 못할 수 있었습니다. 이런 데이터는 0.1.0처럼 `DecodeError::Syntax`입니다.

## v0.4.4 - 2026-12-30

- `iris-shared-h3` 0.4.1은 요청 취소와 오류 구분을 고칩니다. 0.4.0을 쓰던 소비자는 아래 `TrustAnchors` 예외가 아니면 코드를 고칠 것이 없습니다.
  - 헤더를 보내는 도중 요청을 취소하거나 헤더가 상대의 한도를 넘으면 스트림을 `H3_REQUEST_CANCELLED`로 재설정합니다. 예전에는 스트림이 정상 종료되어 서버가 잘린 요청을 끝난 요청으로 받았습니다.
  - 요청 본문을 만들다 실패한 오류도 `Error::is_stream_scoped`가 `true`입니다. 같은 연결의 다른 요청에는 영향이 없습니다.
  - `ClientEndpoint`로 만든 클라이언트는 공유 소켓에 적용할 수 없는 `QuicSettings::max_udp_payload_size`를 받으면 첫 연결에서 `Kind::Config` 오류를 냅니다. 예전에는 설정을 조용히 무시했습니다.
  - 서버에 설정을 더합니다. 기본값은 단방향 스트림 상한을 빼고 이전 동작과 같습니다.
    - `ServerOptions::quic`은 MTU, UDP 크기, keep-alive, 유휴 시간을, `max_concurrent_streams`는 연결마다 동시에 받을 요청 수(64)를 정합니다.
    - `max_pending_heads`는 헤더를 읽는 중인 요청 수를 서버 전체에서 제한하고, 한 주소에는 그 4분의 1(1~32)만 줍니다. 이미 도착한 헤더는 세지 않습니다. 넘친 요청은 `H3_REQUEST_REJECTED`로 거절합니다.
    - `write_timeout`은 응답의 헤더, 본문 조각, 종료를 쓰는 시간을 각각 제한합니다. 60초 동안 진행이 없으면 끊는 기존 동작은 그대로입니다.
    - `client_ca_file`은 이 CA가 서명한 클라이언트 인증서를 요구하고 TLS 세션 재개를 끕니다. `KeyFileAccess::OwnerOnly`는 소유자 전용이 아니거나 심볼릭 링크인 개인 키를 거부합니다.
    - `periodic_reload`를 끄면 인증서를 `ServerHandle::reload_certificates`로만 바꿉니다. `Server::handle`은 현재 인증서와 연결 수, 거절한 헤더 수, 시간 초과한 쓰기 수도 알려 줍니다.
  - 서버는 클라이언트가 여는 단방향 스트림을 100개에서 32개로 줄입니다. HTTP/3 클라이언트는 보통 서너 개를 엽니다.
  - 서버는 종료할 때 대기열에 남은 새 연결을 바로 거절합니다. 예전에는 상대가 시간 초과까지 기다렸습니다.
  - 처리기가 돌려준 응답 본문은 응답 전체를 QUIC 전송 버퍼에 넘긴 뒤에 해제됩니다. 연결이 끊기면 다음 데이터를 기다리지 않고 바로 해제합니다.
  - `Server::serve`는 종료 기한이 지나도 연결 종료를 알릴 시간을 최대 100ms 더 씁니다. 예전에는 바로 끝나는 프로그램의 클라이언트가 종료를 통보받지 못하고 유휴 시간 초과까지 기다릴 수 있었습니다.
  - 헤더가 너무 크다는 431 응답을 다 보내지 못하면 스트림을 재설정합니다. 예전에는 빈 응답으로 정상 종료했습니다.
  - `TrustAnchors::PinnedLeaves`는 `x509` 기능을 꺼도 있습니다. 이 기능 없이 `client_config`에 넘기면 `Kind::Config` 오류를 냅니다. `x509`를 끄고 이 타입을 직접 `match`하던 코드만 분기를 추가합니다.
- `iris-shared-gemini` 0.1.1의 `Chunk::from_event`는 데이터가 비었거나 공백뿐인 SSE 이벤트에 `None`을 돌려줍니다. 예전에는 이런 이벤트 하나로 응답 해석이 실패했습니다. `Event::data`는 그대로 빈 데이터를 돌려줍니다.
