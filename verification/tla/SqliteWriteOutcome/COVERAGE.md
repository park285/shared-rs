# SQLite 쓰기 결과와 호출자 취소

COMMIT 오류를 미시작으로 처리하면 반영됐을 수 있는 작업을 다시 실행하게 된다. 이미 실행된 블로킹 작업에서 호출자만 사라져도 쓰기 권한은 정산이 끝날 때까지 유지해야 한다.

## 모델과 구현

| 단계 | `sqlitedb/src/` 대응 |
|---|---|
| `Enter`, `Grant` | `db.rs`의 `Db::write`가 종료 표식을 검사하고 `admit`으로 쓰기 권한을 획득한다. 대기자 선택 순서는 모든 순서를 허용한다. 우선순위는 [별도 모델](../SqliteWriterGate/COVERAGE.md)이 검사한다. |
| `Expire`, `DropCaller` | 기한 도달과 호출자 취소를 분리한다. 대기 중 취소는 작업을 없애며 `spawn_blocking`으로 권한을 넘긴 뒤의 취소는 호출자만 분리한다. |
| `Begin`, `NotStarted` | `writer.rs`의 `Writer::transact`, `take`, `Budget::arm`과 `run`의 IMMEDIATE 트랜잭션 진입이다. 시작 전 기한 만료·닫힌 슬롯·BEGIN 실패 등 콜백이 실행되지 않는 경로를 미시작으로 합친다. |
| `Apply` | 콜백 결과와 `Budget::settle`을 반영한다. 기한 인터럽트 오류는 `Expired`, 일반 오류는 `Aborted`다. 성공 후 기한이 지났으면 `Expired`, 복원 실패는 `RolledBack`, 나머지는 커밋으로 진행한다. 롤백 실패 시 연결을 폐기한다. |
| `Commit`, `Finish` | COMMIT 오류는 호출자에게 `CommitUnknown`으로 남는다. 실제 반영 여부를 별도 불리언으로 양쪽 모두 허용한다. 오류 연결은 돌려놓지 않는다. 성공한 DB 반영을 확정 실패로 바꾸지 않는다. |
| `Close` | `Db::close`의 진입 차단과 `Writer::close`의 슬롯 닫기를 분리한다. 먼저 진입해 대기하던 작업은 닫힌 슬롯을 만날 수 있다. |

`BudgetIsLocal`은 각 작업에서 사용하는 기한의 소유자를 비교한다. `DeadlineBeforeCommit`은 커밋 진입 판정을 검사한다. 이 검사와 실제 COMMIT 완료 사이에 기한이 지날 수 있다. `DiscardFailedConnection`은 다음 작업의 시작 시 폐기 대상 슬롯을 재사용하는지 검사한다.

## 결과와 반증

쓰기 2건과 종료 1회에서 생성 16,479개, 고유 5,467개, 깊이 17, 남은 상태 0개, 종료 0이다. 다음 변형은 모두 의도한 불변식에서 종료 12로 실패했다.

| 변형 | 위반한 불변식 |
|---|---|
| `ReleaseOnDrop` | `ExclusiveWriter` |
| `UnknownAsNotStarted` | `UnknownPreserved` |
| `ReusePoisoned` | `DiscardFailedConnection` |
| `InheritDeadline` | `BudgetIsLocal` |
| `SkipDeadline` | `DeadlineBeforeCommit` |
| `AdmitAfterClose` | `NoWorkAfterClose` |
| `AbortInterrupted` | `ApplyVerdict` |
| `SuccessAsFailure` | `ConsistentResult` |

`UnknownAsNotStarted`는 진입 → 권한 획득 → 시작 → 콜백 성공 → COMMIT 오류의 다섯 단계로 깨진다. `db/tests/write.rs`의 지연 외래 키 시험은 미반영이면서 결과 불명인 사례와 다음 작업의 성공을 확인한다. 호출자가 중단된 후 쓰기가 커밋되는 시험도 별도로 실행한다.

```sh
TLC_WORKERS=2 bash scripts/ci/verify-tools.sh formal
cargo test --locked -p iris-shared-sqlitedb --lib -- writer::tests:: db::tests::write:: db::tests::close::
```

실제 SQLite 파일 복구, 외부 프로세스, 콜백 패닉, 미시작 오류 세부 분류, 연결 자체의 초기화 실패와 정산 후 두 번째 타임아웃 복원은 모델 밖이다. COMMIT 오류 뒤 실제로 반영된 경우는 보수적인 가능성으로만 다룬다.

동기화 커밋: 75b040d91cd50453c77d088ccd14a5e71973ae34. 구현과 함께 이 변경에서 추가한 대조 시험도 검토했다. `seal.sha256`이 대조한 구현·시험·모델과 Tokio·rusqlite 버전을 감시한다.
