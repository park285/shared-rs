# SQLite 쓰기 권한의 전달과 취소

한 Gate에서 쓰기 권한이 두 개가 되면 트랜잭션이 겹치고, 통지 직후 취소로 권한이 사라지면 새 쓰기가 무기한 막힐 수 있다. `sqlitedb/src/gate.rs`의 로컬 대기열과 한 번의 권한 이전을 검증한다.

## 전이와 판정

| 전이 | 코드와 경계 |
|---|---|
| `Enter` | `Gate::acquire`와 `enqueue`가 잠금 안에서 즉시 권한을 얻거나 우선순위별 큐에 추가한다. 관찰용 `ticket`은 등록 순서를 기억한다. |
| `Release`, `Pass`, `Unlock` | `Permit::drop` 또는 `Waiting::abandon`에서 `release`가 잠금을 잡고 `State::next`로 하나씩 선택한다. 통지가 실패하면 같은 잠금을 유지하고 다음 대기자로 진행한다. 빈 큐에서만 `held`를 해제한다. |
| `CloseReceiver`, `Forget` | `Waiting::abandon`은 수신자를 먼저 닫는다. 수신자가 닫히는 순간은 반환자의 잠금 보유 중에도 가능하다. 통지 전이면 `forget_dropped`가 닫힌 수신자를 큐에서 제거한다. 통지 후이면 `try_recv`가 권한을 회수해 반환 책임을 갖는다. |
| `Accept` | 대기자가 통지를 소비해 `Permit`을 얻는 시점이다. 취소 후 반환과 동시에 일어나지 않는다. |

`PermitConserved`는 보유자, 통지된 대기자, 취소 후 반환자와 잠금 안의 인계 책임을 합산한다. `PriorityThenFIFO`는 성공한 인계 직전의 살아 있는 대기자를 실제 큐 위치와 독립적인 등록 번호로 비교한다. `NoLostWaiter`는 살아 있는 대기자가 정확히 한 곳에 등록돼 있는지 검사한다.

## 경계와 결과

초기 보유자 1명과 대기자 3명이 각각 최대 한 번 등록한다. 기본 설정과 `FiniteDrain.cfg`는 1번과 3번이 높은 우선순위다. 각각 생성 3,476개, 고유 1,435개, 깊이 12에서 통과했다. `NormalOnly.cfg`는 전원 일반 우선순위로 생성 3,162개, 고유 1,329개, 깊이 12에서 통과했다. `FourWaiters.cfg`는 대기자 4명 중 1번과 3번이 높은 우선순위이며 생성 72,347개, 고유 24,007개, 깊이 15다. 모두 대기 상태 0개, 종료 0이다.

`FiniteDrain`에서만 `WF_vars(Advance)`를 적용한다. 새 등록은 유한하며 각 단계에 역행이 없고, 계속 가능한 진행 단계를 무기한 미루지 않는 경우에만 전원 종료와 권한 반환을 요구한다. 임시 복사본에서 공정성을 제거하면 대기자 정리를 앞두고 무한 정지해 `EventuallyDrained`가 종료 13으로 실패했다. 무한한 고우선순위 입력, 실행 중인 트랜잭션의 종료, 여러 DB 인스턴스 간 공정성은 범위 밖이다.

| 변형 | 종료 12로 확인한 위반 |
|---|---|
| `LoseGrant`, `UnlockOnNotify` | 각각 통지 후 취소 시 반환 누락, 통지 성공 직후 중복 개방으로 `PermitConserved` 위반 |
| `NormalFirst`, `Lifo` | 일반 큐 우선 또는 뒤에서 꺼내기로 `PriorityThenFIFO` 위반 |
| `DropSurvivor` | 대기 취소 청소가 살아 있는 대기자까지 제거해 `NoLostWaiter` 위반 |

`LoseGrant`의 최단 경로는 등록 → 기존 보유자의 반환 → 통지 성공 → 수신자 취소다. 실제 구현은 이때 `try_recv` 성공 뒤 `release`를 다시 호출한다. `cancelled_grant_rechecks_priority_before_handoff`는 새 고우선순위 요청이 통지와 취소 사이에 들어오면 먼저 권한을 받는지도 확인한다.

```sh
TLC_WORKERS=2 bash scripts/ci/verify-tools.sh formal
cargo test --locked -p iris-shared-sqlitedb --lib -- gate::tests:: db::tests::write::
```

동기화 커밋: 53807e8ee2aa953d866c18aa55ce72359d41498a. 구현과 함께 이 변경에서 추가한 대조 시험도 검토했다. `seal.sha256`은 구현·호출자·시험·설정과 Tokio 버전을 감시한다.

Tokio 1.55.1의 `oneshot`과 타이머, 블로킹 작업 생성 변경을 대조했습니다. 통지의 성공 여부를 정하는 조건과 수신자를 닫은 뒤 `try_recv`로 권한을 회수하는 조건은 같습니다. 쓰기 대기열·연결 반환과 커밋 결과 처리의 순서와 모델의 가정은 유지됩니다. 이 모델은 내부 런타임에서 연쇄적으로 발생한 패닉을 다루지 않습니다.
