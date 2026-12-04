# 변경 이력

## 미출시

- 크레이트마다 `LICENSE`(저장소 루트 `LICENSE`를 가리키는 symlink)를 둠. Git 의존으로 받은 크레이트 디렉터리에 라이선스 원문이 없어 iris-console 릴리스의 제3자 라이선스 수집이 거절하던 문제를 고침.
- HTTP/3 종료 정리. `iris_h3::Client::close`는 연결을 닫은 뒤 최대 100 ms 동안 endpoint가 비기를 기다려, 곧바로 끝나는 프로세스(healthprobe 등)도
  CONNECTION_CLOSE를 보냄. `iris_h3::Server`는 종료 중 GOAWAY를 보낸 연결에 진행 중 요청이 없으면 1초 뒤 연결을 닫아, 닫지 않는 유휴 클라이언트가
  `drain_timeout`까지 종료를 붙잡지 않음.
- Rust 규칙 점검 반영. `iris_h3::Error`가 원인 오류를 `source()`로 돌려줘 CA·인증서·키 파일 읽기 실패의 `io::Error`가 남음.
  `Env::get`을 더해 기본값 없이 `Option`으로 읽고, healthprobe가 빈 문자열을 "없음"으로 쓰지 않게 함. PEM 크기 상한은 `usize`로 비교함.
- 구현 리뷰 반영. `jsonv::validate`는 serde_json과 같은 127단계까지만 중첩을 받고, f64로 유한하지 않은 정수(400자리 등)도 거부하며, 값 자리 문자열은 복사하지 않고 검사함.
  `iris_h3::load_roots`를 더하고 CA·서버 인증서·키 파일을 막히지 않게 열어 정규 파일만 1 MiB까지 읽으며, 인증서 재적재를 블로킹 스레드에서 함.
  healthprobe는 환경 값을 `envutil::Env` 규칙(앞뒤 공백 제거, UTF-8 아니면 오류)으로 읽음. `retry::RetryPolicy::max_attempts`는 `NonZeroU32`이고
  마지막 시도가 실패하면 `should_retry`를 부르지 않음.
- 공개 API에서 Go식 빈 값과 콜백 묶음을 걷어냄. `Env::string_or_secret_file`은 `Option<String>`, `iris_h3::ClientOptions::server_name`과
  healthprobe 설정의 CA·서버 이름은 `Option<String>`을 씀. `retry`는 `RetryOptions` 대신 `RetryPolicy`와 `RetryHooks<E>`를 받음.
  `workercontract`는 `queue_backend`·`queue_scope` 대신 `QueueTarget`을, `load_profile_from`은 `ProfileLookup` 대신 `&envutil::Env`를 받음.
  `sqlitedb::Migration`은 `Cow<'static, str>`을 담고 `const fn from_static`을 더함.
- `jsonv`를 `validate`만 남기고 JavaScript 속성 순서를 따르는 값 모델, `must_marshal`·`to_vec`·`format_float`, 문자열 도우미를 지움.
  `validate`는 유한하지 않은 수도 거부함.
- `iris_h3::Client::close`가 응답 본문이 쥔 연결도 바로 닫음.
- `retry`가 `max_delay`에 닿은 뒤에도 jitter를 유지함.
- 비밀 파일을 64 KiB까지만 읽음.
- `sqlitedb::Error::Joined`가 첫 오류를 `source`로 드러냄.
- `iris-h3`의 손으로 짠 PEM 해석기를 지우고 `rustls-pki-types`로 읽음. 비 PEM 자료·인증서 밖 블록·헤더를 거부하는 규칙은 그대로 둠.
- healthprobe 오류를 문자열 대신 `Error` 열거형으로 바꾸고, 본문은 `httputil::read_limited`로 읽음. 환경은 `envutil::Env`로 읽음.

- iris-client-go f0c3de2의 범용 Rust 크레이트 9개(`envutil`, `healthprobe`, `httputil`, `iris-h3`, `jsonv`, `kakaoformat`, `retry`, `sqlitedb`, `workercontract`)를 그대로 옮김.
