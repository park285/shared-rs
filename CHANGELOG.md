# 변경 이력

## 미출시

- `iris-shared-cache`의 `SyncFlight`와 `SingleFlight`가 같은 키의 항목을 숫자 실행 ID 대신 실행마다 만드는 공유 객체의 동일성으로 구분합니다. `retain`으로 분리한 이전 작업이 끝나도 같은 키의 새 작업을 지우지 않는 기존 동작과 공개 API는 같습니다.

## v0.3.8 - 2026-12-20

- `iris-shared-templates` 0.1.0과 `iris-shared-templates-sqlite` 0.1.0을 배포합니다. 키별 변수·샘플 검증, 방·채널 범위 재정의, 일괄 렌더링, 선택적 MiniJinja 필터, SQLite 게시 이력·충돌·중복 작업 처리·롤백, 다중 프로세스 `SnapshotPublisher`/`TemplateReader`를 지원합니다.
- `templates_sqlite`에서 기동·내보내기 시 손상된 파생 스냅샷 파일을 자가 복구하고, 스냅샷 쓰기 크기 상한과 `O_NOFOLLOW` 열기 및 `create`/`open` 실패 시 DB 종료·임시 파일 정리를 보강했습니다.
- `iris-shared-h3` 0.3.4와 `iris-shared-healthprobe` 0.3.4를 배포합니다. 요청 본문 전송과 응답 헤더 대기를 함께 진행하고, 고정 인증서 신뢰 저장소 구성 시 중복 등록과 `RootCertStore::add` 내부 순서 결합을 제거했습니다.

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
