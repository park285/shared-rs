# 변경 이력

## 미출시

## v0.3.9 - 2026-12-21

- `iris-shared-cache` 0.1.2는 만료 순서가 뒤바뀌어도 목록 중간에서 항목이 만료될 수 있는 시각까지 캐시 전체를 반복해서 검사하지 않습니다. 만료 항목을 돌려주는 순서와 용량 제한은 그대로입니다.
- `SingleFlight::start_with()`로 한 실행에 합류한 요청끼리 상태를 공유하고, 별도 실행기에 맡긴 작업도 시작 전에 마지막 대기자의 취소를 확인할 수 있습니다. 기존 `run()`과 대기 기한 설정은 그대로 쓸 수 있습니다.
- `SyncFlight`와 `SingleFlight`는 같은 키의 실행을 숫자 ID 대신 실행별 공유 객체로 구분합니다. `retain`으로 분리한 이전 작업이 끝나도 새 작업을 지우지 않습니다.

## v0.3.8 - 2026-12-20

- `iris-shared-templates` 0.1.0과 `iris-shared-templates-sqlite` 0.1.0을 배포합니다. 키별 변수·샘플 검증, 방·채널 범위 재정의, 일괄 렌더링, 선택적 MiniJinja 필터, SQLite 게시 이력·충돌·중복 작업 처리·롤백, 다중 프로세스 `SnapshotPublisher`/`TemplateReader`를 지원합니다.
- `templates_sqlite`에서 기동·내보내기 시 손상된 파생 스냅샷 파일을 자가 복구하고, 스냅샷 쓰기 크기 상한과 `O_NOFOLLOW` 열기 및 `create`/`open` 실패 시 DB 종료·임시 파일 정리를 보강했습니다.
- `iris-shared-h3` 0.3.4와 `iris-shared-healthprobe` 0.3.4를 배포합니다. 요청 본문 전송과 응답 헤더 대기를 함께 진행하고, 고정 인증서 신뢰 저장소 구성 시 중복 등록과 `RootCertStore::add` 내부 순서 결합을 제거했습니다.

## v0.3.7 - 2026-12-16

- `iris-shared-h3` 0.3.3의 `ClientEndpoint`로 여러 클라이언트가 UDP 소켓과 수신 버퍼만 공유할 수 있습니다. TLS 설정과 연결, 종료는 독립적입니다.
- `iris-shared-healthprobe` 0.3.3에 Linux 컨테이너용 `--container` 옵션을 추가했습니다. 서비스에서 이미 초기화한 암호 라이브러리를 사용해 점검할 때마다 새 HTTP/3 요청을 보냅니다. 기존 단발 점검과 본문 조회는 그대로 사용할 수 있습니다.
