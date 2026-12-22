# 변경 이력

## 미출시

- `iris-shared-healthprobe`의 컨테이너 점검 리스너가 연결 수락에 실패해도 끝나지 않고 1초 뒤 다시 받습니다. 종전에는 열린 파일 한도에 한 번만 걸려도 리스너가 끝나, 서비스가 정상이어도 이후 점검이 모두 실패했습니다. 실패가 이어지는 동안의 점검은 전처럼 실패합니다. 표준 오류 메시지는 `container healthcheck listener stopped`에서 `container healthcheck accept failed`로 바뀝니다. 사용하는 서비스에는 새 버전을 게시하고 핀을 갱신한 뒤 적용됩니다.
- `iris-shared-logging`은 로거가 만드는 시각 형식(`YYYY-MM-DDTHH-MM-SS.mmm`)과 정확히 일치하는 파일만 백업으로 인식합니다. 시를 한 자리로 쓰거나 밀리초 앞에 쉼표를 넣은 이름처럼 형식이 다른 파일은 더 이상 압축하거나 개수·기간 제한에 따라 지우지 않습니다. 로거가 만드는 백업 이름과 정리 기준은 그대로입니다.
- `scripts/ci/cargo-clippy-gate.py`는 컴파일이 실패하면 종료 코드와 함께 컴파일러 오류 내용도 출력합니다. 통과·실패 기준은 그대로입니다.
- 내부 정리로 `iris-shared-h3` 클라이언트의 중복 종료 플래그와 엔드포인트 세대 번호, `iris-shared-logging` 파일 기록기의 불필요한 잠금, `iris-shared-workercontract` 지표의 중복 확인을 없앴습니다. `iris-shared-kakaoformat`과 `iris-shared-logging`에서 쓰지 않는 개발 의존성도 뺐습니다. 공개 API와 지표 이름은 그대로입니다.
- `iris-shared-kakaoformat`의 `escape_markdown()`은 줄 앞부분을 지난 뒤 이스케이프와 관계없는 바이트가 나오면 이스케이프 규칙과 뒤따르는 바이트를 확인하지 않고 넘어갑니다. 이스케이프 결과와 공개 API는 그대로입니다.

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
