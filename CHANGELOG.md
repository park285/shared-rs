# 변경 이력

## 미출시

- 설정을 해석하지 못한 작업자를 성공으로 집계하지 않습니다. SQLite의 쓰기 순서와 중단 시 결과를 검증하는 모델과 증명을 추가했습니다.
- `workercontract`에서 큐 조회가 겹쳐도 오래된 응답이 최신 시도의 상태를 덮지 않습니다. 마지막 성공 시각과 최신 실패를 각각 보존합니다.
- **rustls 0.23.49:** `rustls`를 0.23.49로 올리고 `Cargo.toml` 하한도 같은 판으로 맞췄습니다. 0.23.45부터 TLS 1.3 서버가 HelloRetryRequest 뒤 `pre_shared_key`가 빠진 두 번째 ClientHello를 거부하던 회귀(rustls/rustls#3520)가 이 판에서 고쳐졌습니다. 이 판부터 TLS 1.3 클라이언트는 키 공유를 `X25519MLKEM768`과 `SECP384R1`로 보내고(이전 `X25519MLKEM768`·`X25519`), 서버는 클라이언트가 지원하는 그룹 가운데 가장 안전한 것을 고릅니다. 공개 API는 그대로입니다. Fallback delta: none.

## v0.3.3 - 2026-12-11

- **의존성 갱신과 h3 패닉 수정:** `h3`를 0.0.9, `h3-quinn`을 0.0.12, `rusqlite`를 0.44로 올리고 호환 범위 의존성(`hyper` 1.13.1, `hyper-util` 0.1.22, `jiff` 1.1.1, `rcgen` 0.14.12 등)을 갱신했습니다. Fallback delta: none.
  - `iris-h3`(`iris-shared-h3` `0.3.1`): h3 0.0.8에서는 요청 본문의 DATA 프레임이 선언 길이보다 짧은 채로 FIN이 오면 본문 끝 확인(`poll_recv_trailers`)이 h3 단언으로 패닉해, 인증 전 상대가 요청 태스크를 끝낼 수 있었습니다(hyperium/h3#386). 0.0.9에서는 연결이 `H3_FRAME_ERROR`로 닫히고 서버는 다음 연결을 계속 받습니다. 인코딩 길이가 1 MiB를 넘는 HEADERS 프레임은 이제 디코딩 전에 `H3_EXCESSIVE_LOAD` 연결 오류가 되며, 프레임 전체를 버퍼링하지 않습니다. 필드 합계만 1 MiB를 넘는 요청은 지금처럼 431로 답합니다. 공개 API는 그대로입니다.
  - `sqlitedb`(`iris-shared-sqlitedb` `0.3.0`): 재노출하는 `rusqlite`가 0.44가 되어 MINOR를 올렸습니다. 0.44는 `types::ToSqlOutput`을 없앴고(`ValueRef`가 직접 `ToSql`), `ffi::Error::extended_code`가 `NonZero<i32>`입니다.
  - `healthprobe`(`iris-shared-healthprobe` `0.3.1`): `iris-shared-h3` 하한을 0.3.1로 올렸습니다.
- **Go 퇴역 잔재 정리:** 메타에서 동기화하는 ast-grep 규칙 `.ast-grep/rules/no-comments.yml`에서 Go 블록(`no-comments-go`)을 지웠습니다. `workercontract` 계약 fixture `valid-envelope-chatbotrs.json`의 `runtime`을 실제 출력과 같은 `"rust"`로 고치고, 시험이 그 값을 덮어쓰던 루프를 지웠습니다. `logging`의 경로 축약 시험 예시를 `.rs` 경로로 바꿨습니다. Fallback delta: none.
- `iris-h3` 시험: 4MiB 본문을 조기 종료하는 서버로 보내는 `a_complete_response_survives_the_server_ending_the_request_early`와 크기 초과 헤더를 보내는 `an_oversized_header_section_is_answered_and_finished_not_reset`을 2-worker 멀티스레드 런타임에서 돌림. 단일 스레드에서는 송신 중 서버가 소켓을 읽지 못해 실행마다 루프백 UDP datagram 168건·24건이 수신 버퍼 부족으로 버려졌고, 빌드 호스트의 `HostUDPReceiveBufferErrors` 경보를 일으켰음. 바꾼 뒤 각 5회 실행에서 0건·0~4건. 개발 의존성 `tokio`에 `rt-multi-thread` 기능을 더함. 공개 API와 배포 crate는 바뀌지 않음. Fallback delta: none.
- **전환 뒤 남은 검사·Go 모방 정리:** `scripts/ci/cargo-clippy-gate.py`의 파일 800줄 한도를 지우고 clippy와 `clippy::tests_outside_test_module` 검사만 남겼습니다. CI에서 지워진 `gotext/*` 경로 분기를 뺐습니다. `kakaoformat`의 링크 문구 비교가 Go `EqualFold`를 옮긴 `simple_fold` 대신 `to_lowercase()` 비교를 쓰고, 유니코드 대소문자 접힘 시험을 더했습니다. `healthprobe` CLI 시험은 usage 문구 전체 대신 종료 코드 2, 빈 stdout, `usage: healthcheck` 접두만 확인합니다. `logging`·`iris-h3` 시험의 Go 이름을 정리했습니다. 공개 API와 CLI 플래그, `iris-h3` `PinnedLeaves`는 그대로입니다. Fallback delta: none.

## v0.3.2 - 2026-12-09

- `httputil`(`iris-shared-httputil` `0.2.1`): `constant_time_eq`의 마지막 비교를 `subtle::ConstantTimeEq`에서 `aws_lc_rs::constant_time::verify_slices_are_equal`로 바꾸고 작업공간의 `subtle` 직접 의존을 지움. 공개 API와 비교 결과는 같음. Fallback delta: none.
- `logging`(`iris-shared-logging` `0.2.2`): 문자열 필드를 인코딩할 때마다 만들던 최대 1KiB의 correlation 사본을 `CORRELATION_KEYS`(`time`·`level`·`msg`·`event`·`trace_id`·`span_id`·`request_id`) 필드에서만 만들도록 함. 다른 필드의 사본은 `Capture`가 읽지 않았으므로 출력은 같음. Fallback delta: none.
- `logging`: 이벤트 필드를 JSON 객체에 넣을 때 값 바이트를 다시 복사하지 않고 옮기며, 필드 이름은 `&'static str`을 빌려 써서 필드마다 하던 이름 할당을 없앰. span 필드는 이벤트마다 재사용되므로 지금처럼 복사함. 키 분류는 점이 없는 키에서 정규화를 한 번만 함. 출력은 같음(재지 않음). Fallback delta: none.
- **Go lint 규칙 제거:** Go 퇴역에 따라 메타에서 동기화하던 ast-grep 규칙 `.ast-grep/rules/no-real-sleep-in-go-tests.yml`을 지웠습니다. Fallback delta: none.

## v0.3.1 - 2026-12-08

- `cache`(`iris-shared-cache` `0.1.0`): zero-`unsafe` 인덱스 슬랩 `SieveCache`(건수·바이트·단일 항목 상한, `Admit::{Evict, OnlyIfRoom}`, TTL, `retain`/`retain_into`/`purge_expired_into`/`evict_one`, 원인별 `EvictionReport`), `RwLock` + Test-and-Set `AtomicBool` 기반 읽기 무경합 `ConcurrentSieveCache`, 동기 `SyncFlight` 및 `tokio` feature 기반 `SingleFlight`(`CancelPolicy::{DetachOnCancel, AbortWhenAbandoned}`, `WaitLimit::{Timeout, Deadline}`, `retain`, 패닉/취소 안전 정리), SIEVE 고정 상한 `written` 추적과 64-stripe `commit` 펜스를 갖춘 `Generations` 크레이트를 추가함. Fallback delta: none.
- `deps`(#23): 작업공간 `serde_json` 보안 패치 및 호환 의존성 버전을 상향함. Fallback delta: none.
