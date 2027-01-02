# SQLite 쓰기 결과와 호출자 취소

COMMIT 오류를 미시작으로 처리하면 반영됐을 수 있는 작업을 다시 실행하게 된다. 이미 실행된 블로킹 작업에서 호출자만 사라져도 쓰기 권한은 정산이 끝날 때까지 유지해야 한다.

## 모델과 구현

| 단계 | `sqlitedb/src/` 대응 |
|---|---|
| `Enter`, `Grant` | `db.rs`의 `Db::write`가 종료 표식을 검사하고 `admit`으로 쓰기 권한을 획득한다. 대기자 선택 순서는 모든 순서를 허용한다. 우선순위는 [별도 모델](../SqliteWriterGate/COVERAGE.md)이 검사한다. |
| `Expire`, `DropCaller` | 기한 도달과 호출자 취소를 분리한다. 대기 중 취소는 작업을 없애며 `spawn_blocking`으로 권한을 넘긴 뒤의 취소는 호출자만 분리한다. |
| `WaitTimeout`, `Take`, `Begin`, `NotStarted` | `writer.rs`의 `Writer::transact`, `take`, `Budget::arm`과 `run`의 IMMEDIATE 트랜잭션 진입이다. 대기 기한이 끝나면 권한을 받지 않고 종료할 수 있다. 기한 검사와 BEGIN을 분리해 검사 직후 기한이 지나는 경우도 포함한다. 시작 전 기한 만료·닫힌 슬롯·BEGIN 실패 등은 미시작 결과로 합친다. |
| `Apply` | 콜백 결과와 `Budget::settle`을 반영한다. 기한 인터럽트 오류는 `Expired`, 일반 오류는 `Aborted`다. 성공 후 기한이 지났으면 `Expired`, 복원 실패는 `RolledBack`, 나머지는 커밋으로 진행한다. 롤백 실패 시 연결을 폐기한다. |
| `Commit`, `Finish` | COMMIT 오류는 호출자에게 `CommitUnknown`으로 남는다. 실제 반영 여부를 별도 불리언으로 양쪽 모두 허용한다. 오류 연결은 돌려놓지 않는다. 성공한 DB 반영을 확정 실패로 바꾸지 않는다. |
| `Panic`, `Unwind` | 콜백 패닉 시 트랜잭션과 연결이 소멸하고 `db.rs`의 블로킹 작업이 권한을 반환한다. `db/inner.rs`의 `joined`가 패닉을 호출자에게 다시 전달한다. |
| `Restore` | `Writer::transact`에서 재사용 가능한 연결에 두 번째 `Budget::settle`을 적용한다. 실패하면 연결을 폐기하고 이미 결정된 쓰기 결과는 보존한다. |
| `Close` | `Db::close`의 진입 차단과 `Writer::close`의 슬롯 닫기를 분리한다. 먼저 진입해 대기하던 작업은 닫힌 슬롯을 만날 수 있다. |

`BudgetIsLocal`은 각 작업에서 사용하는 기한의 소유자를 비교한다.
`DeadlineBeforeCommit`은 커밋 진입 판정을 검사한다.
이 검사와 실제 COMMIT 완료 사이에 기한이 지날 수 있다.
`DiscardFailedConnection`은 다음 작업의 시작 시 폐기 대상 슬롯을 재사용하는지 검사한다.

## 결과와 반증

쓰기 2건과 종료 1회에서 생성 28,569개, 고유 10,539개, 깊이 21이다. `ThreeWrites.cfg`는 쓰기 3건에서 생성 1,420,714개, 고유 456,477개, 깊이 30이다. 모두 남은 상태 0개와 종료 0이다.

`FiniteClose.cfg`는 쓰기 2건과 종료 1회에서 고유 10,539개 상태에 `EventuallyClosed`를 적용했다.
새 유입은 유한하고 블로킹 작업과 정리가 진행할 수 있으며, 계속 가능한 진행을 무한정 미루지 않는 `WF_vars(Advance)`를 가정한다.
이때 종료 요청, 슬롯 닫힘, 전체 작업 종료와 권한 반환이 결국 일어난다.
공정성을 뺀 임시 사본에서는 무한 정지로 종료 13이 나왔다.
다음 변형은 모두 의도한 불변식에서 종료 12로 실패했다.

| 변형 | 위반한 불변식 |
|---|---|
| `ReleaseOnPanic` | 패닉 정리가 끝나기 전 권한을 풀어 `ExclusiveWriter` 위반 |
| `LoseAfterRestore`, `ReuseAfterRestore` | 두 번째 복원 실패가 기존 결과를 바꾸거나 연결을 재사용해 `CleanupPreservesResult` 위반 |
| `CloseDuringRestore` | 반환 중인 연결을 닫아 `NoWorkAfterClose` 위반 |
| `ReleaseOnDrop` | `ExclusiveWriter` |
| `UnknownAsNotStarted` | `UnknownPreserved` |
| `ReusePoisoned` | `DiscardFailedConnection` |
| `InheritDeadline` | `BudgetIsLocal` |
| `SkipDeadline` | `DeadlineBeforeCommit` |
| `AdmitAfterClose` | `NoWorkAfterClose` |
| `AbortInterrupted` | `ApplyVerdict` |
| `SuccessAsFailure` | `ConsistentResult` |

`UnknownAsNotStarted`는 진입 → 권한 획득 → 시작 → 콜백 성공 → COMMIT 오류의 다섯 단계로 깨진다.
`db/tests/write.rs`의 지연 외래 키 시험은 미반영이면서 결과 불명인 사례와 다음 작업의 성공을 확인한다.
연결이 실제로 폐기됐는지도 확인한다.
`panic_after_insert_rolls_back_and_discards_the_connection`은 INSERT 뒤 패닉에서 원래 행이 남지 않고 연결 및 권한이 해제되며 다음 쓰기만 남는지 확인한다.
`close_passes_queued_normal_writes_but_follows_earlier_high_priority_writes`는 종료 직전 대기 중이던 두 쓰기 중 선행 고우선순위 쓰기만 재개방 뒤 남는지 검사한다.
이 순서는 실제 Gate 시험에서 확인하며 본 모델의 `Grant`는 순서를 제약하지 않는다.

```sh
TLC_WORKERS=2 bash scripts/ci/verify-tools.sh formal
cargo test --locked -p iris-shared-sqlitedb --lib -- writer::tests:: db::tests::write:: db::tests::close::
```

실제 SQLite 파일 복구, 외부 프로세스, 패닉 중 프로세스 강제 종료, 미시작 오류 세부 분류와 연결 초기화 세부 단계는 모델 밖이다.
복원 실패와 롤백 실패는 모델에서 비결정적으로 선택하며 실DB에서 강제로 발생시키지 않았다.
COMMIT 오류 뒤 실제로 반영된 경우는 보수적인 가능성으로만 다룬다.

동기화 커밋: 53807e8ee2aa953d866c18aa55ce72359d41498a. 구현과 함께 이 변경에서 추가한 대조 시험도 검토했다. `seal.sha256`이 대조한 구현·시험·모델과 Tokio·rusqlite 버전을 감시한다.

Tokio 1.55.1의 `oneshot`과 타이머, 블로킹 작업 생성 변경을 대조했습니다. 블로킹 스레드를 만들지 못하면 콜백을 실행하지 않고 작업을 폐기하며, 함께 넘긴 쓰기 권한도 반환합니다. 1.54.2에서는 이 작업이 대기열에 남았습니다. 스레드 생성 실패는 모델 밖입니다. 쓰기 대기열·연결 반환과 커밋 결과 처리의 순서와 모델의 가정은 유지됩니다. 이 모델은 내부 런타임에서 연쇄적으로 발생한 패닉을 다루지 않습니다.
