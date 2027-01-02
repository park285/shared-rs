# 변경 이력

## 미출시

## v0.4.7 - 2027-01-02

- `iris-shared-llm` 0.1.0에 Gemini·Vertex AI와 OpenAI Responses·Anthropic Messages 프로토콜을 모아 2027-01-02에 게시했습니다. `iris-shared-gemini` 사용자는 [모듈 경로와 사용량 확인 방법](README.md#llm-프로토콜-전환)을 변경해야 합니다.
- 게시 전에 봇 저장소의 `iris-shared-llm` 사본을 만들던 `make llm-snapshot`을 없앴습니다. ChatBotRs·TwentyQ·Hololive는 게시본을 사용합니다.
- Gemini SSE 이벤트가 한도에 정확히 맞을 때 줄 구분자가 여러 조각으로 나뉘어도 더 이상 초과로 판정하지 않습니다.
- `iris-shared-logging` 0.4.1은 로그 파일에 쓰거나 회전할 때 그 파일에 공유 잠금을 겁니다. 배타 잠금을 걸고 파일을 비우는 롤업 스크립트와 함께 쓰면 비우는 순간의 기록이 사라지지 않습니다.
- `iris-shared-templates-sqlite` 0.1.3은 첫 게시의 커밋 결과를 알 수 없거나 다른 작업과 충돌하면 DB 파일을 지우지 않습니다. 게시가 확실히 실패했을 때만 만들던 파일을 정리합니다. Fallback delta: none.
- `iris-shared-llm`은 Anthropic 스키마를 변환할 때 `const`, `enum`, `default`, `examples`의 값과 이름이 `type`인 속성을 바꾸지 않습니다.
- 모듈의 소유 관계를 정리해 서로 참조하던 모듈을 나눴습니다. 공개 API는 같습니다.
- `iris-shared-logging` 0.4.1은 회전할 로그 파일을 열지 못해 잠그지 못하면 이름을 바꾸지 않습니다. 그 줄은 쓰기 실패로 세고 다음 기록에서 다시 시도합니다. 쓰기 권한이 없는 파일은 전처럼 옮기고 새 파일에 씁니다. Fallback delta: none.
- `iris-shared-templates-sqlite` 0.1.3은 실패한 첫 게시의 파일을 지우지 못하면 경고를 남깁니다.

## v0.4.6 - 2026-12-31

- `iris-shared-logging` 0.4.0은 실행 파일에 넣는 시간대 DB를 `tzdb-bundle` 기능으로 나눕니다. 기본으로 켜지므로 기본 기능을 쓰는 소비자는 고칠 것이 없습니다.
  - `default-features = false`에 `file`만 켜면 시간대 DB를 넣지 않고 시스템 zoneinfo만 읽습니다. 전처럼 쓰려면 `tzdb-bundle`도 켭니다.
- `iris-shared-logging` 0.4.0이 `civil_date`를 공개합니다. 1970-01-01부터 센 일수를 `(연, 월, 일)`로 바꾸는 `const fn`이며 `i64` 전 범위를 받습니다.
- 내부 구현을 Rust 1.101 표준 API(`DropGuard`, `array_windows` 등)로 정리했습니다. 공개 API와 동작은 같습니다.
- `healthprobe`, `iris-h3`, `logging`, `sqlitedb` 시험의 고정 대기를 신호 대기와 가상 시계로 바꿨습니다. 공개 API와 동작은 같습니다.

## v0.4.5 - 2026-12-30

- `iris-shared-gemini` 0.1.2의 `Chunk::from_event`는 데이터가 0바이트인 SSE 이벤트만 건너뜁니다. 0.1.1은 공백이나 줄바꿈만 있는 데이터까지 건너뛰어 손상된 스트림을 알아채지 못할 수 있었습니다. 이런 데이터는 0.1.0처럼 `DecodeError::Syntax`입니다.
