---- MODULE CandidateQuota ----
EXTENDS Naturals, FiniteSets, TLC

CONSTANTS
    Requests,
    Tokens,
    Limit,
    AtomicSettle

ASSUME Requests /= {}
ASSUME Tokens > 0
ASSUME Limit > 0
ASSUME AtomicSettle \in BOOLEAN

VARIABLE st

Init ==
    st = [
        held |-> 0,
        pending |-> 0,
        accounted |-> 0,
        phase |-> [r \in Requests |-> "idle"],
        body |-> [r \in Requests |-> "none"],
        outcome |-> [r \in Requests |-> "none"],
        active |-> {},
        settling |-> {}
    ]

Start(r) ==
    /\ r \in Requests
    /\ st.phase[r] = "idle"
    /\ st' = [st EXCEPT !.phase = [q \in Requests |->
        IF q = r THEN "reserving" ELSE st.phase[q]]]

Reserve(r) ==
    /\ r \in Requests
    /\ st.phase[r] = "reserving"
    /\ st.held + st.pending + st.accounted + Tokens <= Limit
    /\ st' = [st EXCEPT
        !.held = st.held + Tokens,
        !.active = st.active \cup {r},
        !.phase = [q \in Requests |->
            IF q = r THEN "attempting" ELSE st.phase[q]]
        ]

Succeed(r) ==
    /\ r \in Requests
    /\ st.phase[r] = "attempting"
    /\ st' = [st EXCEPT
        !.phase = [q \in Requests |->
            IF q = r THEN "body" ELSE st.phase[q]],
        !.body = [q \in Requests |->
            IF q = r THEN "open" ELSE st.body[q]],
        !.outcome = [q \in Requests |->
            IF q = r THEN "success" ELSE st.outcome[q]]
        ]

Fail(r) ==
    /\ r \in Requests
    /\ st.phase[r] = "attempting"
    /\ st' = [st EXCEPT
        !.held = IF r \in st.active THEN st.held - Tokens ELSE st.held,
        !.active = st.active \ {r},
        !.phase = [q \in Requests |->
            IF q = r THEN "failure" ELSE st.phase[q]],
        !.outcome = [q \in Requests |->
            IF q = r THEN "failure" ELSE st.outcome[q]]
        ]

Timeout(r) ==
    /\ r \in Requests
    /\ st.phase[r] = "attempting"
    /\ st' = [st EXCEPT
        !.held = IF r \in st.active THEN st.held - Tokens ELSE st.held,
        !.active = st.active \ {r},
        !.phase = [q \in Requests |->
            IF q = r THEN "timeout" ELSE st.phase[q]],
        !.outcome = [q \in Requests |->
            IF q = r THEN "timeout" ELSE st.outcome[q]]
        ]

CloseBody(r) ==
    /\ r \in Requests
    /\ st.body[r] = "open"
    /\ st' = [st EXCEPT !.body = [q \in Requests |->
        IF q = r THEN "closed" ELSE st.body[q]]]

ReleaseHeld(r) ==
    /\ r \in Requests
    /\ ~AtomicSettle
    /\ st.body[r] = "closed"
    /\ r \in st.active
    /\ st' = [st EXCEPT
        !.held = st.held - Tokens,
        !.active = st.active \ {r},
        !.settling = st.settling \cup {r}
        ]

AddPending(r) ==
    /\ r \in Requests
    /\ ~AtomicSettle
    /\ r \in st.settling
    /\ st' = [st EXCEPT
        !.pending = st.pending + Tokens,
        !.settling = st.settling \ {r}
        ]

AtomicSettleAction(r) ==
    /\ r \in Requests
    /\ AtomicSettle
    /\ st.body[r] = "closed"
    /\ r \in st.active
    /\ st' = [st EXCEPT
        !.held = st.held - Tokens,
        !.pending = st.pending + Tokens,
        !.active = st.active \ {r}
        ]

ApplyUsage ==
    /\ st.pending >= Tokens
    /\ st' = [st EXCEPT
        !.pending = st.pending - Tokens,
        !.accounted = st.accounted + Tokens
        ]

Next ==
    \/ \E r \in Requests : Start(r)
    \/ \E r \in Requests : Reserve(r)
    \/ \E r \in Requests : Succeed(r)
    \/ \E r \in Requests : Fail(r)
    \/ \E r \in Requests : Timeout(r)
    \/ \E r \in Requests : CloseBody(r)
    \/ \E r \in Requests : ReleaseHeld(r)
    \/ \E r \in Requests : AddPending(r)
    \/ \E r \in Requests : AtomicSettleAction(r)
    \/ ApplyUsage

Spec == Init /\ [][Next]_st /\ WF_st(Next)
SpecLiveness == Init /\ [][Next]_st /\ SF_st(ApplyUsage)

TypeOK ==
    /\ st.held \in Nat
    /\ st.pending \in Nat
    /\ st.accounted \in Nat
    /\ st.phase \in [Requests -> {"idle", "reserving", "attempting", "body", "failure", "timeout"}]
    /\ st.body \in [Requests -> {"none", "open", "closed"}]
    /\ st.outcome \in [Requests -> {"none", "success", "failure", "timeout"}]
    /\ st.active \subseteq Requests
    /\ st.settling \subseteq Requests

NonNegative ==
    /\ st.held >= 0
    /\ st.pending >= 0
    /\ st.accounted >= 0

NoOverReservation ==
    st.held + st.pending + st.accounted <= Limit

ActiveHeld ==
    st.held = Tokens * Cardinality(st.active)

NoDoubleSettle ==
    st.active \cap st.settling = {}

NoPendingWithoutSuccess ==
    st.settling \subseteq {r \in Requests : st.outcome[r] = "success"}

Inv ==
    /\ TypeOK
    /\ NonNegative
    /\ NoOverReservation
    /\ ActiveHeld
    /\ NoDoubleSettle
    /\ NoPendingWithoutSuccess

PendingEventuallyAccounted ==
    (st.pending > 0) ~> (st.pending = 0)

RequestsEventuallyTerminal ==
    \A r \in Requests :
        (st.phase[r] \in {"reserving", "attempting"})
            ~> (st.phase[r] \in {"body", "failure", "timeout"})

Liveness ==
    PendingEventuallyAccounted

====