# 변경 이력

## 미출시

## v0.4.3 - 2026-12-30

- `iris-shared-workercontract` 0.2.6은 프로필의 작업자를 하나씩 넣어 실행 파일 크기를 줄입니다. 해석 결과와 오류 문구는 같습니다.

## v0.4.2 - 2026-12-30

- `iris-shared-logging` 0.3.1은 기본 기능 `file`을 끄면 `jiff`를 의존성에서 뺍니다. 콘솔 로그의 UTC 시각은 직접 계산하며 출력 형식은 같습니다. 1970년 이전 시각은 1970-01-01로 기록합니다.

## v0.4.1 - 2026-12-30

- `iris-shared-workercontract` 0.2.5는 `http`와 `tokio`를 선택 기능으로 나눴습니다. 둘 다 기본으로 켜지므로 기존 소비자는 고칠 것이 없습니다.
  - `http`를 끄면 `Registry::response`가, `tokio`를 끄면 `QueueSampler`와 `ProfileFileChecker::run`이 빠집니다.
  - 프로필만 검사하는 프로그램은 `default-features = false`로 `tokio`, `http`, `bytes`를 의존성에서 뺄 수 있습니다.
