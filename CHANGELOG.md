# 변경 이력

## 미출시

- `iris-shared-templates` 0.1.0에서 키별 변수와 샘플을 검사하고 방별 문구를 한 번만 치환합니다. MiniJinja를 선택적으로 사용할 수 있습니다.
- `iris-shared-templates-sqlite` 0.1.0에서 문구 묶음의 미리보기, 게시 충돌과 중복 요청 처리, 이력 조회, 롤백과 재기동 복원을 지원합니다.
- `templates`에 채널별 문구, 서식 일괄 렌더링과 MiniJinja 필터 등록을 추가했습니다. `templates_sqlite`의 `SnapshotPublisher`와 `TemplateReader`로 여러 프로세스가 같은 게시본을 사용할 수 있습니다.

## v0.3.7 - 2026-12-16

- `iris-shared-h3` 0.3.3의 `ClientEndpoint`로 여러 클라이언트가 UDP 소켓과 수신 버퍼만 공유할 수 있습니다. TLS 설정과 연결, 종료는 독립적입니다.
- `iris-shared-healthprobe` 0.3.3에 Linux 컨테이너용 `--container` 옵션을 추가했습니다. 서비스에서 이미 초기화한 암호 라이브러리를 사용해 점검할 때마다 새 HTTP/3 요청을 보냅니다. 기존 단발 점검과 본문 조회는 그대로 사용할 수 있습니다.

## v0.3.6 - 2026-12-15

- 패치 버전은 `iris-shared-cache` 0.1.1, `iris-shared-healthprobe` 0.3.2, `iris-shared-httputil` 0.2.2, `iris-shared-jsonv` 0.2.1, `iris-shared-kakaoformat` 0.2.1, `iris-shared-logging` 0.2.3, `iris-shared-sqlitedb` 0.3.2, `iris-shared-workercontract` 0.2.2입니다.
- `cache`에서 TTL 만료 순서가 유지되는 동안 유효한 항목의 전체 순회를 줄였습니다. 시간 역행과 교체, 동시 초기화에서도 기존 수집 순서와 저장 조건을 유지합니다.
- `jsonv`의 숫자 중복 변환을 없애고 작은 객체의 중복 키 검사를 가볍게 했습니다. 문자열을 읽거나 건너뛸 때는 같은 코드로 따옴표, 역슬래시와 제어 문자의 위치를 찾습니다.
- `workercontract`는 구조화된 지표와 Prometheus 출력에서 같은 관측·계산 코드를 사용합니다.
- `kakaoformat`의 이스케이프와 링크 처리, `logging`의 스팬 필드 복사와 점 구분 키 병합 비용을 줄였습니다.
- `httputil`의 분할 본문 읽기와 `healthprobe`의 HTTP/3 설정·연결 재사용을 개선했습니다. `sqlitedb`는 유휴 연결을 정리할 때 유지할 연결을 새 벡터로 옮기지 않습니다.

## v0.3.5 - 2026-12-13

- `iris-shared-h3` 0.3.2와 `iris-shared-sqlitedb` 0.3.1을 배포합니다.

- HTTP/3 서버는 주소 확인 후 연결을 배정합니다. 요청 헤더는 64 KiB, 양방향 스트림은 연결당 64개로 제한하고 유휴 연결에 서버가 유지 신호를 보내지 않습니다. 다른 사용자가 쓸 수 있는 개인 키 파일은 거부합니다.
- SQLite 연결은 쓰기·읽기 모두 임시 저장소를 메모리(`PRAGMA temp_store = memory`)로 설정해 임시 파일 시스템 용량 제한에 의존하지 않습니다.

- Tokio 1.54.2와 aws-lc-rs 1.20.0을 반영하고 동시성 시험에 Shuttle 0.9.12를 사용합니다.
