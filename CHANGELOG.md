# 변경 이력

## 미출시

## v0.3.0 - 2026-12-07

- `iris-h3`(`iris-shared-h3` `0.3.0`): `TrustAnchors::from_der(&[CertificateDer])` 및 `load_trust_anchors`·`parse_trust_anchors` 기본 경로가 `CA:TRUE` 및 `KeyUsage::key_cert_sign()`을 만족하는 CA 인증서만 `WebPki` 루트 저장소에 적재하도록 강화하고(기존 자체서명 리프 고정 호출은 `PinnedLeaves` 전용 API 사용 필요, 공개 API·동작 변경), `PinnedLeaves` 비CA 리프 검증과 빈 앵커(`Verifier::new`) 거부 및 critical `BasicConstraints` 검사를 보강함.
- `healthprobe`(`iris-shared-healthprobe` `0.3.0`): `iris-shared-h3` `0.3.0` 의존성으로 갱신하고 `ClientError::Tls` 공개 경계를 정렬함.
- `logging`(`iris-shared-logging` `0.2.1`): `FileLedger` 기반 파일 레인 유실·미정산 추적, `FileQueue`/`StdoutLane` `Drop` 정리, `abandon()` 이후 조기 루프 종료, `shuttle` 동시성 모델을 도입해 스레드 누수·종료 후 쓰기·이중 집계를 차단함. Fallback delta: none.

## v0.2.1 - 2026-12-07

- `envutil`(`iris-shared-envutil` `0.2.1`): `root:<service>-runtime` 그룹 읽기 시크릿 파일 계약(`0440`·`0640`)을 수용하도록 `secret::check` 권한 마스크를 `0o7177`에서 `0o7137`로 교정하고, setuid·setgid·sticky(`0o7000`)와 소유자 실행(`0o0100`), 그룹 쓰기·실행(`0o0030`), 기타(`0o0007`) 차단은 유지함. Fallback delta: none.

## v0.2.0 - 2026-12-07

- Go 내부 동작 동등성 심(shim)과 오라클을 폐기하고 9개 공용 크레이트를 Rust 네이티브 표준으로 전환함(공개 API·계약 변경, `gotext` 크레이트 폐기 및 삭제).
- `envutil`: `zeroize::Zeroizing<String>` 기반 `SecretString`(복제·비상수 비교 금지), `rustix::fs::open` 단일 오픈·`0o7777` 권한 검사, 제네릭 `Env::parse<T: FromStr>`·`Env::path`·`Env::secret`, `thiserror` 오류로 전환하고 `int()`·FIFO 블로킹·Go dotenv 기행을 제거함.
- `jsonv`: `go-jsontext.tsv`와 `Visit`/`Syntax::SERDE`를 제거하고 단일 패스 RFC 8259 파서, `serde::Deserializer`(`Syntax::STRICT` / `Syntax::STRICT_EXACT`), `RawJson`으로 통합함.
- `httputil`: `constant_time_eq`에 프로세스 랜덤 키 HMAC-SHA256 블라인딩을 적용하고, `read_limited`의 `saturating_add`를 `checked_add`로 교체하며 단일 청크 무복사 경로를 추가함.
- `kakaoformat`: PUA 자리표 심·다중 패스 구분자·커스텀 AST·`go-oracle.jsonl`을 제거하고 단일 패스 `pulldown_cmark` 스트리밍 렌더러로 전환하면서 `render`·`escape_markdown`·`code_ranges`를 유지함.
- `logging`: Go `slog`/lumberjack/수동 TZif 기행(`DEBUG-4`, 2개 `Dialect`, `!ERROR:json`, Go golden)을 제거하고 단일 RFC 8259 JSON 병합(중복 키 0건), 논블로킹 `try_send(Bytes)` 파일 레인(`Stats::file_dropped`), `rustix::fs` 권한 검사, `jiff::tz::TimeZone` DST 지원, `Clock` 트레이트로 전환함.
- `iris-h3`: `TrustAnchors::{WebPki, PinnedLeaves}`(WebPKI 표준 검증 분리), `CanonicalIp` 뉴타입과 `DialGuard::check(&self, CanonicalIp)`로 `::ffff:127.0.0.1` 우회 차단, `http_body::Body` 제네릭 `Server::serve`(바디 에러 시 `finish()` 대신 즉시 reset), 풀듀플렉스 `Client::send`로 전환함.
- `healthprobe`: `http::Uri` 기반 `TargetUrl`과 `/?#` 경계 마스킹 `redact_raw_target`(기존 `#`·공백 URL 호스트 파괴 버그 수정), `ClientPool`, `CliCommand`, `ExitCode`를 도입하고 mTLS 거부 가드를 유지함.
- `sqlitedb`: `"/"`를 거부하는 `DbPath`, `Db<Owner>` / `Db<Attached>` type-state(`migrate` 컴파일 타임 분리), lock-free `AtomicBool` 인터럽트 가드를 도입하고 `Options::validate()` 5종 불변식을 보존함.
- `workercontract`: `exact.rs`를 삭제하고 `jsonv::Syntax::STRICT_EXACT`·`RawJson` 단일 패스 디코딩, `PositiveDuration`·`AttemptTimeout`·`QueueMaxAge`·`QueueCapacity` ADT, RAII `AttemptGuard`/`WorkerGuard`, `SampleTime` 단조 시계 staleness 판정, 계약 20종 메트릭 전부를 출력하는 zero-alloc 스트리밍 `Registry::write_prometheus`로 전환함. Fallback delta: none.
