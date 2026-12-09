# 변경 이력

## 미출시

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

## v0.3.0 - 2026-12-07

- `iris-h3`(`iris-shared-h3` `0.3.0`): `TrustAnchors::from_der(&[CertificateDer])` 및 `load_trust_anchors`·`parse_trust_anchors` 기본 경로가 `CA:TRUE` 및 `KeyUsage::key_cert_sign()`을 만족하는 CA 인증서만 `WebPki` 루트 저장소에 적재하도록 강화하고(기존 자체서명 리프 고정 호출은 `PinnedLeaves` 전용 API 사용 필요, 공개 API·동작 변경), `PinnedLeaves` 비CA 리프 검증과 빈 앵커(`Verifier::new`) 거부 및 critical `BasicConstraints` 검사를 보강함.
- `healthprobe`(`iris-shared-healthprobe` `0.3.0`): `iris-shared-h3` `0.3.0` 의존성으로 갱신하고 `ClientError::Tls` 공개 경계를 정렬함.
- `logging`(`iris-shared-logging` `0.2.1`): `FileLedger` 기반 파일 레인 유실·미정산 추적, `FileQueue`/`StdoutLane` `Drop` 정리, `abandon()` 이후 조기 루프 종료, `shuttle` 동시성 모델을 도입해 스레드 누수·종료 후 쓰기·이중 집계를 차단함. Fallback delta: none.
