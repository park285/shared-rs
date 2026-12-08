# 변경 이력

## 미출시

- **Go lint 규칙 제거:** Go 퇴역에 따라 메타에서 동기화하던 ast-grep 규칙 `.ast-grep/rules/no-real-sleep-in-go-tests.yml`을 지웠습니다. Fallback delta: none.
- `httputil`: `constant_time_eq`의 마지막 비교를 `subtle::ConstantTimeEq`에서 `aws_lc_rs::constant_time::verify_slices_are_equal`로 바꾸고 작업공간의 `subtle` 직접 의존을 지움. 공개 API와 비교 결과는 같음. Fallback delta: none.

## v0.3.1 - 2026-12-08

- `cache`(`iris-shared-cache` `0.1.0`): zero-`unsafe` 인덱스 슬랩 `SieveCache`(건수·바이트·단일 항목 상한, `Admit::{Evict, OnlyIfRoom}`, TTL, `retain`/`retain_into`/`purge_expired_into`/`evict_one`, 원인별 `EvictionReport`), `RwLock` + Test-and-Set `AtomicBool` 기반 읽기 무경합 `ConcurrentSieveCache`, 동기 `SyncFlight` 및 `tokio` feature 기반 `SingleFlight`(`CancelPolicy::{DetachOnCancel, AbortWhenAbandoned}`, `WaitLimit::{Timeout, Deadline}`, `retain`, 패닉/취소 안전 정리), SIEVE 고정 상한 `written` 추적과 64-stripe `commit` 펜스를 갖춘 `Generations` 크레이트를 추가함. Fallback delta: none.
- `deps`(#23): 작업공간 `serde_json` 보안 패치 및 호환 의존성 버전을 상향함. Fallback delta: none.

## v0.3.0 - 2026-12-07

- `iris-h3`(`iris-shared-h3` `0.3.0`): `TrustAnchors::from_der(&[CertificateDer])` 및 `load_trust_anchors`·`parse_trust_anchors` 기본 경로가 `CA:TRUE` 및 `KeyUsage::key_cert_sign()`을 만족하는 CA 인증서만 `WebPki` 루트 저장소에 적재하도록 강화하고(기존 자체서명 리프 고정 호출은 `PinnedLeaves` 전용 API 사용 필요, 공개 API·동작 변경), `PinnedLeaves` 비CA 리프 검증과 빈 앵커(`Verifier::new`) 거부 및 critical `BasicConstraints` 검사를 보강함.
- `healthprobe`(`iris-shared-healthprobe` `0.3.0`): `iris-shared-h3` `0.3.0` 의존성으로 갱신하고 `ClientError::Tls` 공개 경계를 정렬함.
- `logging`(`iris-shared-logging` `0.2.1`): `FileLedger` 기반 파일 레인 유실·미정산 추적, `FileQueue`/`StdoutLane` `Drop` 정리, `abandon()` 이후 조기 루프 종료, `shuttle` 동시성 모델을 도입해 스레드 누수·종료 후 쓰기·이중 집계를 차단함. Fallback delta: none.

## v0.2.1 - 2026-12-07

- `envutil`(`iris-shared-envutil` `0.2.1`): `root:<service>-runtime` 그룹 읽기 시크릿 파일 계약(`0440`·`0640`)을 수용하도록 `secret::check` 권한 마스크를 `0o7177`에서 `0o7137`로 교정하고, setuid·setgid·sticky(`0o7000`)와 소유자 실행(`0o0100`), 그룹 쓰기·실행(`0o0030`), 기타(`0o0007`) 차단은 유지함. Fallback delta: none.
