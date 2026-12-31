# 우선순위별 쓰기 대기열의 순서 보존

살아 있는 대기자를 잘못 제거하거나 순서를 바꾸면 처리 중인 요청이 권한을 얻지 못하거나 긴급한 쓰기가 뒤로 밀린다. `sqlitedb/src/gate.rs`의 순차적인 큐 효과를 임의 길이 목록과 임의 유한 작업 이력에 대해 증명한다.

| Rust 구현 | Lean 대응과 독립 명세 |
|---|---|
| `State::next`, `Gate::release` | `poll`은 닫힌 수신자를 건너뛴다. `grant`는 높은 우선순위 큐부터 꺼낸다. `poll_spec`, `grant_spec`은 살아 있는 두 목록을 우선순위순으로 이어 붙여 첫 항목을 꺼낸 것과 선택 결과 및 남은 목록이 같음을 보인다. |
| `Waiting::abandon`, `Gate::forget_dropped` | `close_spec`은 닫힌 등록 번호만 생존자 목록에서 제거함을 보인다. `sweep_spec`과 `sweep_idempotent`는 물리적 청소가 생존자 순서를 유지하고 두 번 해도 결과가 같음을 보인다. |
| `Gate::enqueue`와 위 동작의 조합 | `step_spec`은 등록·취소·청소·인계가 관찰 가능한 큐와 선택 결과를 보존함을 보인다. `history_spec`은 귀납으로 모든 단계의 통지 이력과 최종 대기열까지 확장한다. |

`grant_order`는 두 큐의 생존자를 우선순위 순으로 합친 목록에서 첫 항목만 꺼낸다는 사실을 도출한다. `passes_spec`은 새 등록과 취소가 없는 구간에서 인계를 임의의 횟수 `n`만큼 반복한 결과가 그 목록의 앞 `n`개이고 잔여 목록은 나머지와 같음을 보인다. `finite_drain`은 생존자 수만큼 인계하면 빈 통지가 한 번도 없고 모든 생존자가 순서대로 통지되며 생존자가 남지 않음을 증명한다. 실제로 인계 단계가 실행된다는 조건은 별도다.

등록 번호는 대기자 한 명의 고유한 등록 사건을 나타낸다. 같은 번호가 입력에서 중복되면 `cancel`은 그 번호를 모두 제거하는 연산으로 해석한다. 비어 있는 Gate의 즉시 허가와 이미 통지된 대기자의 반환, 잠금·스케줄러 경합은 [SqliteWriterGate](../../tla/SqliteWriterGate/COVERAGE.md)가 다룬다. 무한 입력에서의 진행성을 증명하지 않는다.

## 실행과 반증

```sh
bash scripts/ci/verify-tools.sh formal
cargo test --locked -p iris-shared-sqlitedb --lib -- gate::tests::
```

Lean 4.37.1에서 빌드와 130개 선언의 공리 감사를 통과했다. `cancellation_schedules_preserve_priority_and_fifo`는 대기자 4명 각각에 우선순위 2개, 통지 전 취소·통지 후 취소·정상 수신의 세 경로를 조합해 1,296개 일정을 실제 Gate에 적용한다. 우선순위와 등록 순으로 정렬한 독립 목록을 이용해 수신 가능 여부와 마지막 권한 해제를 확인한다.

저장소 밖에서 변형마다 `lake build --wfail`이 종료 1로 실패했다. 닫힌 수신자 선택은 `poll_spec`, 일반 큐 우선과 남은 큐 소실은 `grant_spec`, 다른 번호 취소는 `close_spec`, 살아 있는 항목 청소는 `sweep_spec`, 맨 앞 삽입은 `step_spec`에서 검출했다.

추가로 인계 횟수를 한 번 늘린 사본은 `passes_spec`에서, 인계 대신 큐 청소만 반복하는 사본은 `passes_spec`과 `finite_drain`에서 종료 1로 실패했다.

동기화 커밋: 53807e8ee2aa953d866c18aa55ce72359d41498a. 구현과 함께 이 변경에서 추가한 대조 시험도 검토했다. `seal.sha256`은 Gate, 시험, 증명, 도구 핀과 Tokio 버전을 감시한다.

Tokio 1.55.1의 `oneshot`과 타이머, 블로킹 작업 생성 변경을 대조했습니다. 통지의 성공 여부를 정하는 조건과 수신자를 닫은 뒤 `try_recv`로 권한을 회수하는 조건은 같습니다. 쓰기 대기열·연결 반환과 커밋 결과 처리의 순서와 모델의 가정은 유지됩니다. 이 모델은 내부 런타임에서 연쇄적으로 발생한 패닉을 다루지 않습니다.
