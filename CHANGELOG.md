# 변경 이력

## 미출시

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

## v0.3.4 - 2026-12-12

- `iris-shared-workercontract` 0.2.1에서 설정을 해석하지 못한 작업자를 성공으로 집계하지 않습니다. SQLite의 쓰기 순서와 중단 시 결과를 검증하는 모델과 증명을 추가했습니다.
- `workercontract`에서 큐 조회가 겹쳐도 오래된 응답이 최신 시도의 상태를 덮지 않습니다. 마지막 성공 시각과 최신 실패를 각각 보존합니다.
- **rustls 0.23.49:** `rustls`를 0.23.49로 올리고 `Cargo.toml` 하한도 같은 판으로 맞췄습니다. 0.23.45부터 TLS 1.3 서버가 HelloRetryRequest 뒤 `pre_shared_key`가 빠진 두 번째 ClientHello를 거부하던 회귀(rustls/rustls#3520)가 이 판에서 고쳐졌습니다. 이 판부터 TLS 1.3 클라이언트는 키 공유를 `X25519MLKEM768`과 `SECP384R1`로 보내고(이전 `X25519MLKEM768`·`X25519`), 서버는 클라이언트가 지원하는 그룹 가운데 가장 안전한 것을 고릅니다. 공개 API는 그대로입니다. Fallback delta: none.
