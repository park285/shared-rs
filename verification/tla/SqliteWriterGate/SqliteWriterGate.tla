---- MODULE SqliteWriterGate ----
EXTENDS Naturals, Sequences, FiniteSets
CONSTANTS Mutation, Waiters, High
Ids == 0..Waiters
VARIABLES held, releasing, phase, high, normal, ticket, wrongOrder
vars == <<held, releasing, phase, high, normal, ticket, wrongOrder>>

Init ==
    /\ held = TRUE /\ releasing = FALSE
    /\ phase = [i \in Ids |-> IF i = 0 THEN "owner" ELSE "new"]
    /\ high = <<>> /\ normal = <<>>
    /\ ticket = [i \in Ids |-> 0]
    /\ wrongOrder = FALSE

Before(a, b) ==
    \/ a \in High /\ b \notin High
    \/ (a \in High) = (b \in High) /\ ticket[a] < ticket[b]

Enter(i) ==
    /\ phase[i] = "new" /\ ~releasing
    /\ ticket' = [ticket EXCEPT ![i] = Cardinality({j \in Ids : phase[j] # "new"})]
    /\ phase' = [phase EXCEPT ![i] = IF held THEN "queued" ELSE "owner"]
    /\ high' = IF held /\ i \in High THEN Append(high, i) ELSE high
    /\ normal' = IF held /\ i \notin High THEN Append(normal, i) ELSE normal
    /\ held' = TRUE
    /\ UNCHANGED <<releasing, wrongOrder>>

CloseReceiver(i) ==
    /\ phase[i] \in {"queued", "notified"}
    /\ phase' = [phase EXCEPT ![i] =
         IF @ = "queued" THEN "cancelled"
         ELSE IF Mutation = "LoseGrant" THEN "done" ELSE "returning"]
    /\ UNCHANGED <<held, releasing, high, normal, ticket, wrongOrder>>

Keep(i) == phase[i] # "cancelled" /\ Mutation # "DropSurvivor"

Forget(i) ==
    /\ ~releasing /\ phase[i] = "cancelled"
    /\ high' = SelectSeq(high, Keep)
    /\ normal' = SelectSeq(normal, Keep)
    /\ phase' = [phase EXCEPT ![i] = "done"]
    /\ UNCHANGED <<held, releasing, ticket, wrongOrder>>

Accept(i) ==
    /\ phase[i] = "notified"
    /\ phase' = [phase EXCEPT ![i] = "owner"]
    /\ UNCHANGED <<held, releasing, high, normal, ticket, wrongOrder>>

Release(i) ==
    /\ ~releasing /\ phase[i] \in {"owner", "returning"}
    /\ releasing' = TRUE /\ phase' = [phase EXCEPT ![i] = "done"]
    /\ UNCHANGED <<held, high, normal, ticket, wrongOrder>>

Pass ==
    LET preferHigh == high # <<>> /\ (normal = <<>> \/ Mutation # "NormalFirst")
        q == IF preferHigh THEN high ELSE normal
        i == IF Mutation = "Lifo" THEN q[Len(q)] ELSE Head(q)
        rest == IF Mutation = "Lifo" THEN SubSeq(q, 1, Len(q) - 1) ELSE Tail(q)
        sent == phase[i] = "queued"
    IN /\ releasing /\ q # <<>>
       /\ high' = IF preferHigh THEN rest ELSE high
       /\ normal' = IF preferHigh THEN normal ELSE rest
       /\ phase' = IF sent THEN [phase EXCEPT ![i] = "notified"] ELSE phase
       /\ releasing' = ~sent
       /\ held' = (~sent \/ Mutation # "UnlockOnNotify")
       /\ wrongOrder' = (sent /\ \E j \in Ids : phase[j] = "queued" /\ Before(j, i))
       /\ UNCHANGED ticket

Unlock ==
    /\ releasing /\ high = <<>> /\ normal = <<>>
    /\ held' = FALSE /\ releasing' = FALSE
    /\ UNCHANGED <<phase, high, normal, ticket, wrongOrder>>

Drained == ~held /\ \A i \in Ids : phase[i] = "done"
Advance ==
    \/ \E i \in Ids : Enter(i) \/ CloseReceiver(i) \/ Forget(i) \/ Accept(i) \/ Release(i)
    \/ Pass \/ Unlock
Next == Advance \/ (Drained /\ UNCHANGED vars)
FairSpec == Init /\ [][Next]_vars /\ WF_vars(Advance)
EventuallyDrained == <>Drained

Responsible == {i \in Ids : phase[i] \in {"owner", "notified", "returning"}}
PermitConserved ==
    Cardinality(Responsible) + (IF releasing THEN 1 ELSE 0) = (IF held THEN 1 ELSE 0)
PriorityThenFIFO == ~wrongOrder
NoLostWaiter ==
    LET q == high \o normal
    IN /\ \A i \in Ids : phase[i] = "queued" =>
             held /\ Cardinality({k \in 1..Len(q) : q[k] = i}) = 1
       /\ \A k \in 1..Len(q) : phase[q[k]] \in {"queued", "cancelled"}
====
