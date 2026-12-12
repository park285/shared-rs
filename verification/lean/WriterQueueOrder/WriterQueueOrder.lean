import Init

namespace WriterQueueOrder

structure Entry where
  ticket : Nat
  openReceiver : Bool

abbrev Queue := List Entry
abbrev Queues := Queue × Queue
abbrev Visible := List Nat × List Nat

def live (q : Queue) := (q.filter Entry.openReceiver).map Entry.ticket
def view (q : Queues) : Visible := (live q.1, live q.2)

def poll : Queue → Option Nat × Queue
  | [] => (none, [])
  | w :: ws => if w.openReceiver then (some w.ticket, ws) else poll ws

def grant (q : Queues) : Option Nat × Queues :=
  match poll q.1 with
  | (some t, rest) => (some t, rest, q.2)
  | (none, _) =>
    let (next, rest) := poll q.2
    (next, [], rest)

def first (q : Visible) : Option Nat × Visible :=
  ((q.1 ++ q.2).head?, if q.1.isEmpty then ([], q.2.tail) else (q.1.tail, q.2))

theorem poll_spec (q : Queue) :
    (poll q).1 = (live q).head? ∧ live (poll q).2 = (live q).tail := by
  induction q with
  | nil => simp [poll, live]
  | cons w ws ih =>
    by_cases h : w.openReceiver = true
    · simp [poll, live, h]
    · simpa [poll, live, h] using ih

theorem grant_spec (q : Queues) :
    ((grant q).1, view (grant q).2) = first (view q) := by
  obtain ⟨h, r⟩ := poll_spec q.1
  obtain ⟨l, s⟩ := poll_spec q.2
  unfold grant
  cases e : poll q.1 with
  | mk next rest =>
    rw [e] at h r
    cases next <;> cases a : live q.1 <;>
      simp [first, view, a, l, s] at h r ⊢ <;> simp_all [live]

def close (t : Nat) (q : Queue) : Queue :=
  q.map fun w => if w.ticket = t then { w with openReceiver := false } else w

theorem close_spec (t : Nat) (q : Queue) :
    live (close t q) = (live q).filter (· != t) := by
  induction q with
  | nil => rfl
  | cons w ws ih =>
    by_cases eq : w.ticket = t <;> cases h : w.openReceiver <;>
      simp [close, live, eq, h] at ih ⊢ <;> exact ih

def sweep (q : Queue) := q.filter Entry.openReceiver

theorem sweep_idempotent (q : Queue) : sweep (sweep q) = sweep q := by
  simp [sweep, List.filter_filter]

theorem sweep_spec (q : Queue) : live (sweep q) = live q := by
  simp [live, sweep, List.filter_filter]

inductive Action
  | enter (high : Bool) (ticket : Nat)
  | cancel (ticket : Nat)
  | forget
  | pass

def step (q : Queues) : Action → Option Nat × Queues
  | .enter true t => (none, q.1 ++ [⟨t, true⟩], q.2)
  | .enter false t => (none, q.1, q.2 ++ [⟨t, true⟩])
  | .cancel t => (none, close t q.1, close t q.2)
  | .forget => (none, sweep q.1, sweep q.2)
  | .pass => grant q

def spec (q : Visible) : Action → Option Nat × Visible
  | .enter true t => (none, q.1 ++ [t], q.2)
  | .enter false t => (none, q.1, q.2 ++ [t])
  | .cancel t => (none, q.1.filter (· != t), q.2.filter (· != t))
  | .forget => (none, q)
  | .pass => first q

theorem step_spec (q : Queues) (a : Action) :
    ((step q a).1, view (step q a).2) = spec (view q) a := by
  cases a with
  | pass => exact grant_spec q
  | cancel => simp [step, spec, view, close_spec]
  | forget => simp [step, spec, view, sweep_spec]
  | enter high t => cases high <;> simp [step, spec, view, live]

def run (f : σ → Action → Option Nat × σ) (q : σ) : List Action → List (Option Nat) × σ
  | [] => ([], q)
  | a :: rest =>
    let out := f q a
    let next := run f out.2 rest
    (out.1 :: next.1, next.2)

theorem history_spec (q : Queues) (actions : List Action) :
    ((run step q actions).1, view (run step q actions).2) = run spec (view q) actions := by
  induction actions generalizing q with
  | nil => rfl
  | cons a rest ih =>
    simp only [run, ← step_spec q a, ← ih (step q a).2]

def order (q : Queues) : List Nat := live q.1 ++ live q.2

theorem grant_order (q : Queues) :
    (grant q).1 = (order q).head? ∧ order (grant q).2 = (order q).tail := by
  have eq := grant_spec q
  simp only [Prod.mk.injEq, first, view] at eq
  refine ⟨eq.1, ?_⟩
  have back := eq.2
  cases h : live q.1 <;> simp [h] at back <;> simp [order, h, back]

def passes (q : Queues) (n : Nat) :=
  run step q (List.replicate n Action.pass)

theorem passes_spec (q : Queues) (n : Nat) :
    (passes q n).1.filterMap id = (order q).take n ∧
    order (passes q n).2 = (order q).drop n := by
  induction n generalizing q with
  | zero => simp [passes, run]
  | succ n ih =>
    have next := ih (grant q).2
    have g := grant_order q
    unfold passes at next ⊢
    simp only [List.replicate_succ, run, step, List.filterMap_cons, next.1, next.2,
      g.1, g.2]
    cases h : order q <;> simp

theorem finite_drain (q : Queues) :
    (passes q (order q).length).1 = (order q).map some ∧
    order (passes q (order q).length).2 = [] := by
  suffices ∀ n, ∀ state, (order state).length = n →
      (passes state n).1 = (order state).map some by
    exact ⟨this _ q rfl, by rw [(passes_spec q _).2, List.drop_length]⟩
  intro n
  induction n with
  | zero =>
    intro state h
    simp [passes, run, List.eq_nil_of_length_eq_zero h]
  | succ n ih =>
    intro state h
    have g := grant_order state
    have len : (order (grant state).2).length = n := by simp [g.2, h]
    have tail := ih _ len
    unfold passes at tail ⊢
    simp only [List.replicate_succ, run, step, tail, g.1, g.2]
    cases e : order state <;> simp_all

end WriterQueueOrder
