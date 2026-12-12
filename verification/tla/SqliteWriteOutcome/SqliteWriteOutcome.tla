---- MODULE SqliteWriteOutcome ----
EXTENDS Naturals, FiniteSets
CONSTANTS Mutation, WriteCount
Writes == 1..WriteCount
Working == {"granted", "apply", "commit"}
VARIABLES ops, owner, closing, slot, budget, discarded, late, reused, admittedClosed, badVerdict
vars == <<ops, owner, closing, slot, budget, discarded, late, reused, admittedClosed, badVerdict>>
checks == <<discarded, late, reused, admittedClosed, badVerdict>>

Init ==
    /\ owner = 0 /\ closing = FALSE /\ slot = "idle" /\ budget = 0
    /\ badVerdict = FALSE
    /\ ops = [i \in Writes |-> [phase |-> "new", expired |-> FALSE, detached |-> FALSE,
                                result |-> "none", durable |-> FALSE, commitError |-> FALSE]]
    /\ discarded = FALSE /\ late = FALSE /\ reused = FALSE /\ admittedClosed = FALSE

Enter(i) ==
    LET refuse == closing /\ Mutation # "AdmitAfterClose"
    IN /\ ops[i].phase = "new"
       /\ ops' = [ops EXCEPT ![i].phase = IF refuse THEN "done" ELSE "queued",
                             ![i].result = IF refuse THEN "notStarted" ELSE "none"]
       /\ admittedClosed' = (closing /\ ~refuse)
       /\ UNCHANGED <<owner, closing, slot, budget, discarded, late, reused, badVerdict>>

Grant(i) ==
    /\ ops[i].phase = "queued" /\ owner = 0
    /\ owner' = i
    /\ ops' = [ops EXCEPT ![i].phase = "granted"]
    /\ UNCHANGED <<closing, slot, budget, checks>>

Expire(i) ==
    /\ ops[i].phase \in {"queued", "granted", "apply", "commit"} /\ ~ops[i].expired
    /\ ops' = [ops EXCEPT ![i].expired = TRUE]
    /\ UNCHANGED <<owner, closing, slot, budget, checks>>

DropCaller(i) ==
    /\ ops[i].phase \in Working \cup {"queued"} /\ ~ops[i].detached
    /\ ops' = [ops EXCEPT ![i].detached = TRUE,
                          ![i].phase = IF @ = "queued" THEN "done" ELSE @]
    /\ owner' = IF Mutation = "ReleaseOnDrop" /\ owner = i THEN 0 ELSE owner
    /\ UNCHANGED <<closing, slot, budget, checks>>

Begin(i) ==
    /\ ops[i].phase = "granted" /\ slot # "closed" /\ ~ops[i].expired
    /\ ops' = [ops EXCEPT ![i].phase = "apply"]
    /\ budget' = IF Mutation = "InheritDeadline" /\ budget # 0 THEN budget ELSE i
    /\ reused' = (discarded /\ slot = "idle")
    /\ discarded' = FALSE /\ slot' = "taken"
    /\ UNCHANGED <<owner, closing, late, admittedClosed, badVerdict>>

Finish(i, verdict, effect, commitError, discard) ==
    /\ ops' = [ops EXCEPT ![i].phase = "done", ![i].result = verdict,
                          ![i].durable = effect, ![i].commitError = commitError]
    /\ owner' = 0
    /\ slot' = IF discard THEN (IF Mutation = "ReusePoisoned" THEN "idle" ELSE "empty")
               ELSE IF slot = "taken" THEN "idle" ELSE slot
    /\ discarded' = (discard \/ discarded)
    /\ budget' = IF Mutation = "InheritDeadline" THEN budget ELSE 0
    /\ UNCHANGED <<closing, late, reused, admittedClosed>>

NotStarted(i) ==
    /\ ops[i].phase = "granted"
    /\ Finish(i, "notStarted", FALSE, FALSE, FALSE)
    /\ UNCHANGED badVerdict

Apply(i, result, resetOK) ==
    LET expired == ops[i].expired
        interrupted == result = "interrupted"
        decision == CASE interrupted /\ Mutation # "AbortInterrupted" -> "expired"
                      [] result # "ok" /\ (~interrupted \/ Mutation = "AbortInterrupted") -> "aborted"
                      [] result = "ok" /\ expired /\ Mutation # "SkipDeadline" -> "expired"
                      [] result = "ok" /\ (~expired \/ Mutation = "SkipDeadline") /\ ~resetOK -> "rolledBack"
                      [] OTHER -> "commit"
    IN /\ ops[i].phase = "apply"
       /\ interrupted => expired
       /\ IF decision = "commit" THEN
             /\ ops' = [ops EXCEPT ![i].phase = "commit"]
             /\ late' = expired
             /\ UNCHANGED <<owner, closing, slot, budget, discarded, reused, admittedClosed>>
          ELSE
             \E rollbackOK \in BOOLEAN :
                Finish(i, decision, FALSE, FALSE, ~rollbackOK \/ decision = "rolledBack")
       /\ badVerdict' =
           \/ (interrupted /\ ops'[i].result # "expired")
           \/ (result = "error" /\ ops'[i].result # "aborted")
           \/ (result = "ok" /\ expired /\ ops'[i].result # "expired")
           \/ (result = "ok" /\ ~expired /\ ~resetOK /\ ops'[i].result # "rolledBack")
           \/ (result = "ok" /\ ~expired /\ resetOK /\ ops'[i].phase # "commit")

Commit(i) ==
    /\ ops[i].phase = "commit"
    /\ UNCHANGED badVerdict
    /\ \/ Finish(i, IF Mutation = "SuccessAsFailure" THEN "aborted" ELSE "ok", TRUE, FALSE, FALSE)
       \/ \E effect \in BOOLEAN :
            Finish(i, IF Mutation = "UnknownAsNotStarted" THEN "notStarted" ELSE "unknown",
                   effect, TRUE, TRUE)

Close ==
    \/ /\ ~closing /\ closing' = TRUE /\ UNCHANGED slot
       /\ UNCHANGED <<ops, owner, budget, checks>>
    \/ /\ closing /\ owner = 0 /\ slot # "closed" /\ slot' = "closed"
       /\ UNCHANGED <<ops, owner, closing, budget, checks>>

Next ==
    \/ Close
    \/ \E i \in Writes : Enter(i) \/ Grant(i) \/ Expire(i) \/ DropCaller(i)
                          \/ Begin(i) \/ NotStarted(i) \/ Commit(i)
                          \/ (\E r \in {"ok", "error", "interrupted"}, ok \in BOOLEAN : Apply(i, r, ok))
    \/ /\ \A i \in Writes : ops[i].phase = "done"
       /\ UNCHANGED vars

ExclusiveWriter == \A i \in Writes : ops[i].phase \in Working => owner = i
UnknownPreserved == \A i \in Writes : ops[i].commitError => ops[i].result = "unknown"
DiscardFailedConnection == ~reused
BudgetIsLocal == \A i \in Writes : ops[i].phase = "apply" => budget = i
DeadlineBeforeCommit == ~late
NoWorkAfterClose == ~admittedClosed /\ (slot = "closed" => \A i \in Writes : ops[i].phase \notin {"apply", "commit"})
ApplyVerdict == ~badVerdict
ConsistentResult == \A i \in Writes : ops[i].result # "unknown" => (ops[i].result = "ok") = ops[i].durable
====
