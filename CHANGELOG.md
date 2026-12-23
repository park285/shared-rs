# 변경 이력

## 미출시

- `iris-shared-healthprobe`의 컨테이너 점검(`--container`)은 응답하지 않는 대상을 URL과 `deadline exceeded`로 알립니다. 종전에는 `container healthcheck timed out`이나 `invalid healthcheck message`만 나와 어느 대상이 멈췄는지 알 수 없었습니다. 이를 위해 각 대상의 기한을 리스너가 연결을 받은 때부터 3.75초로 줄였습니다. 명령의 전체 기한 4초와 종료 코드, `--container` 없는 단발 점검의 대상별 기한 4초는 그대로입니다. 사용하는 서비스에는 이 변경이 담긴 버전으로 핀을 올린 뒤 적용됩니다.
- `iris-shared-sqlitedb`는 읽기·쓰기 연결을 열 때마다 준비된 SQL 문 캐시를 256개로 설정합니다. 종전에는 `rusqlite` 기본값인 16개여서, 그보다 많은 종류의 SQL 문을 번갈아 쓰면 같은 문을 다시 컴파일했습니다. 공개 API와 다른 연결 설정, 쿼리 결과는 그대로입니다.
- `iris-shared-logging`은 로거가 만드는 시각 형식(`YYYY-MM-DDTHH-MM-SS.mmm`)과 정확히 일치하는 파일만 백업으로 인식합니다. 시를 한 자리로 쓰거나 밀리초 앞에 쉼표를 넣은 이름처럼 형식이 다른 파일은 더 이상 압축하거나 개수·기간 제한에 따라 지우지 않습니다. 로거가 만드는 백업 이름과 정리 기준은 그대로입니다.
- `scripts/ci/cargo-clippy-gate.py`는 컴파일이 실패하면 종료 코드와 함께 컴파일러 오류 내용도 출력합니다. 통과·실패 기준은 그대로입니다.
- 내부 정리로 `iris-shared-h3` 클라이언트의 중복 종료 플래그와 엔드포인트 세대 번호, `iris-shared-logging` 파일 기록기의 불필요한 잠금, `iris-shared-workercontract` 지표의 중복 확인을 없앴습니다. `iris-shared-logging`에서 쓰지 않는 개발 의존성도 뺐습니다. 공개 API와 지표 이름은 그대로입니다.

## v0.3.11 - 2026-12-23

- `iris-shared-healthprobe` 0.3.5의 컨테이너 점검 리스너가 연결 수락에 실패해도 끝나지 않고 1초 뒤 다시 받습니다. 종전에는 열린 파일 한도에 한 번만 걸려도 리스너가 끝나, 서비스가 정상이어도 이후 점검이 모두 실패했습니다. 실패가 이어지는 동안의 점검은 전처럼 실패합니다. 표준 오류 메시지는 `container healthcheck listener stopped`에서 `container healthcheck accept failed`로 바뀝니다. 사용하는 서비스에는 핀을 0.3.5로 올린 뒤 적용됩니다.

## v0.3.10 - 2026-12-23

- `iris-shared-kakaoformat` 0.2.2의 `escape_markdown()`은 줄 앞부분을 지난 뒤 이스케이프와 관계없는 바이트가 나오면 이스케이프 규칙과 뒤따르는 바이트를 확인하지 않고 넘어갑니다. 이스케이프 결과와 공개 API는 그대로입니다.
- `iris-shared-kakaoformat`에서 쓰지 않는 개발 의존성을 뺐습니다.

## v0.3.9 - 2026-12-21

- `iris-shared-cache` 0.1.2는 만료 순서가 뒤바뀌어도 목록 중간에서 항목이 만료될 수 있는 시각까지 캐시 전체를 반복해서 검사하지 않습니다. 만료 항목을 돌려주는 순서와 용량 제한은 그대로입니다.
- `SingleFlight::start_with()`로 한 실행에 합류한 요청끼리 상태를 공유하고, 별도 실행기에 맡긴 작업도 시작 전에 마지막 대기자의 취소를 확인할 수 있습니다. 기존 `run()`과 대기 기한 설정은 그대로 쓸 수 있습니다.
- `SyncFlight`와 `SingleFlight`는 같은 키의 실행을 숫자 ID 대신 실행별 공유 객체로 구분합니다. `retain`으로 분리한 이전 작업이 끝나도 새 작업을 지우지 않습니다.
