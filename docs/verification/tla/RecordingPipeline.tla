---- MODULE RecordingPipeline ----
EXTENDS Naturals, FiniteSets, TLC

CONSTANTS
    Streaming,
    PendingBeforeCommit,
    StartupReplayAll,
    CleanupGate,
    DirFsync,
    AppendOnResume

ASSUME Streaming \in BOOLEAN
ASSUME PendingBeforeCommit \in BOOLEAN
ASSUME StartupReplayAll \in BOOLEAN
ASSUME CleanupGate \in BOOLEAN
ASSUME DirFsync \in BOOLEAN
ASSUME AppendOnResume \in BOOLEAN

VARIABLE st

EventTokens == {"request", "response"}
Recs == IF Streaming THEN {"start", "finish"} ELSE {"complete"}
Terminal(k) == k \in {"finish", "complete"}
SegmentOf(k) == IF k = "start" THEN 1 ELSE 2
CheckpointSeg(s) ==
    IF ("finish" \in s) \/ ("complete" \in s) THEN 2
    ELSE IF "start" \in s THEN 1
    ELSE 0

vars == <<st>>

Init ==
    st = [
        submitted |-> {},
        durable |-> {},
        applied |-> {},
        checkpoint |-> {},
        checkpointDurable |-> {},
        checkpointSegment |-> 0,
        durableCheckpointSegment |-> 0,
        pendingResp |-> FALSE,
        responseDurable |-> FALSE,
        activity |-> "none",
        rollout |-> "none",
        turn |-> "none",
        events |-> [e \in EventTokens |-> 0],
        health |-> "ready",
        phase |-> "running",
        identityDeleted |-> FALSE,
        recovered |-> FALSE,
        segments |-> {1, 2}
    ]

Submit(k) ==
    /\ k \in Recs
    /\ k \notin st.submitted
    /\ k \notin st.durable
    /\ st.health /= "blocked"
    /\ ~st.identityDeleted
    /\ st.phase = "running"
    /\ \/ (k = "start" /\ Streaming)
       \/ (k = "finish" /\ Streaming /\ "start" \in st.durable)
       \/ (k = "complete" /\ ~Streaming)
    /\ st' = [st EXCEPT
        !.submitted = st.submitted \cup {k},
        !.pendingResp =
            IF PendingBeforeCommit /\ Terminal(k) THEN TRUE ELSE st.pendingResp
        ]

Commit(k) ==
    /\ k \in st.submitted
    /\ st.health /= "blocked"
    /\ st.phase = "running"
    /\ st' = [st EXCEPT
        !.submitted = st.submitted \ {k},
        !.durable = st.durable \cup {k},
        !.pendingResp =
            IF ~PendingBeforeCommit /\ Terminal(k) THEN TRUE ELSE st.pendingResp
        ]

Apply(k) ==
    /\ k \in st.durable
    /\ k \notin st.applied
    /\ SegmentOf(k) \in st.segments
    /\ st.health /= "blocked"
    /\ ~st.identityDeleted
    /\ st.phase \in {"running", "recovering", "ready"}
    /\ (
        \/ k = "start" /\ st.turn = "none"
            /\ st' = [st EXCEPT
                !.applied = st.applied \cup {k},
                !.activity = "streaming",
                !.rollout = "writing",
                !.turn = "started",
                !.events = [e \in EventTokens |->
                    IF e = "request" THEN 1 ELSE st.events[e]]
            ]
        \/ k = "finish" /\ "start" \in st.applied
            /\ st.turn \in {"started", "half"}
            /\ st' = [st EXCEPT
                !.applied = st.applied \cup {k},
                !.activity = "success",
                !.rollout = "completed",
                !.turn = "complete",
                !.events = [e \in EventTokens |->
                    IF e = "response" THEN
                        IF st.turn = "half" /\ AppendOnResume
                        THEN IF st.events[e] < 2 THEN st.events[e] + 1 ELSE 2
                        ELSE 1
                    ELSE st.events[e]],
                !.pendingResp = FALSE,
                !.responseDurable = TRUE
            ]
        \/ k = "complete" /\ ~Streaming /\ st.turn = "none"
            /\ st' = [st EXCEPT
                !.applied = st.applied \cup {k},
                !.activity = "success",
                !.rollout = "completed",
                !.turn = "complete",
                !.events = [e \in EventTokens |-> 1],
                !.pendingResp = FALSE,
                !.responseDurable = TRUE
            ]
        )

WritePartial(k) ==
    /\ k \in st.durable
    /\ k \notin st.applied
    /\ Terminal(k)
    /\ (k = "finish" => "start" \in st.applied)
    /\ st.turn \in {"none", "started"}
    /\ st.health /= "blocked"
    /\ ~st.identityDeleted
    /\ st.phase \in {"running", "recovering", "ready"}
    /\ st' = [st EXCEPT
        !.turn = "half",
        !.events = [e \in EventTokens |->
            IF e = "request" THEN 1
            ELSE IF e = "response" THEN 1
            ELSE st.events[e]]
        ]

SaveCheckpoint ==
    /\ st.applied /= {}
    /\ st.checkpoint /= st.applied
    /\ st' = [st EXCEPT
        !.checkpoint = st.applied,
        !.checkpointSegment = CheckpointSeg(st.applied),
        !.checkpointDurable =
            IF DirFsync THEN st.applied ELSE st.checkpointDurable,
        !.durableCheckpointSegment =
            IF DirFsync THEN CheckpointSeg(st.applied)
            ELSE st.durableCheckpointSegment
        ]

DeleteSegment(s) ==
    /\ s \in st.segments
    /\ s < st.checkpointSegment
    /\ st' = [st EXCEPT !.segments = st.segments \ {s}]

DeleteIdentity ==
    /\ ~st.identityDeleted
    /\ (CleanupGate =>
        (st.submitted = {} /\ (st.durable \ st.applied) = {} /\
         ~st.pendingResp /\ st.activity /= "streaming"))
    /\ st' = [st EXCEPT
        !.identityDeleted = TRUE,
        !.pendingResp = FALSE
        ]

Crash ==
    /\ st.phase /= "crashed"
    /\ st' = [st EXCEPT
        !.phase = "crashed",
        !.submitted = {},
        !.pendingResp = FALSE,
        !.checkpoint = st.checkpointDurable,
        !.checkpointSegment = st.durableCheckpointSegment,
        !.health = "degraded"
        ]

Restart ==
    /\ st.phase = "crashed"
    /\ st' = [st EXCEPT
        !.phase = "recovering",
        !.submitted = {},
        !.pendingResp = FALSE,
        !.checkpoint = st.checkpointDurable,
        !.checkpointSegment = st.durableCheckpointSegment,
        !.health = "degraded"
        ]

BecomeReady ==
    /\ st.phase = "recovering"
    /\ (StartupReplayAll => (st.durable \ st.applied) = {})
    /\ (("start" \in st.applied /\ "finish" \notin st.durable) => st.recovered)
    /\ st.health /= "blocked"
    /\ st' = [st EXCEPT
        !.phase = "ready",
        !.health = "ready"
        ]

RecoverStarted ==
    /\ st.phase = "recovering"
    /\ "start" \in st.applied
    /\ "finish" \notin st.applied
    /\ "finish" \notin st.durable
    /\ ~st.recovered
    /\ ~st.identityDeleted
    /\ st' = [st EXCEPT
        !.activity = "failed",
        !.rollout = "partial",
        !.turn = "complete",
        !.recovered = TRUE
        ]

BlockPoison ==
    /\ "complete" \in st.durable
    /\ "complete" \notin st.applied
    /\ st.turn = "half"
    /\ st.health /= "blocked"
    /\ st' = [st EXCEPT !.health = "blocked"]

Next ==
    \/ \E k \in Recs : Submit(k)
    \/ \E k \in Recs : Commit(k)
    \/ \E k \in Recs : Apply(k)
    \/ \E k \in Recs : WritePartial(k)
    \/ SaveCheckpoint
    \/ \E s \in {1, 2} : DeleteSegment(s)
    \/ DeleteIdentity
    \/ Crash
    \/ Restart
    \/ BecomeReady
    \/ RecoverStarted
    \/ BlockPoison

ApplyAction == \E k \in Recs : Apply(k)
Fairness ==
    /\ SF_st(Restart)
    /\ SF_st(ApplyAction)
    /\ SF_st(SaveCheckpoint)
    /\ SF_st(RecoverStarted)
    /\ SF_st(BecomeReady)
Spec == Init /\ [][Next]_st /\ Fairness

TypeOK ==
    /\ st.submitted \subseteq Recs
    /\ st.durable \subseteq Recs
    /\ st.applied \subseteq Recs
    /\ st.checkpoint \subseteq Recs
    /\ st.checkpointDurable \subseteq Recs
    /\ st.checkpointSegment \in 0..2
    /\ st.durableCheckpointSegment \in 0..2
    /\ st.pendingResp \in BOOLEAN
    /\ st.responseDurable \in BOOLEAN
    /\ st.activity \in {"none", "streaming", "success", "failed"}
    /\ st.rollout \in {"none", "writing", "completed", "failed", "partial"}
    /\ st.turn \in {"none", "started", "half", "complete"}
    /\ st.events \in [EventTokens -> 0..2]
    /\ st.health \in {"ready", "degraded", "blocked"}
    /\ st.phase \in {"running", "crashed", "recovering", "ready"}
    /\ st.identityDeleted \in BOOLEAN
    /\ st.recovered \in BOOLEAN
    /\ st.segments \subseteq {1, 2}

CheckpointApplied == st.checkpoint \subseteq st.applied
CheckpointDurableApplied == st.checkpointDurable \subseteq st.applied
AppliedDurable == st.applied \subseteq st.durable
PendingCommitted ==
    st.pendingResp =>
        (("finish" \in st.durable) \/ ("complete" \in st.durable))
DeletedNoPending ==
    st.identityDeleted => ((st.durable \ st.applied) = {})
Recoverable ==
    \A k \in (st.durable \ st.checkpoint) : SegmentOf(k) \in st.segments
NoDuplicateEvents ==
    \A e \in EventTokens : st.events[e] <= 1
ActivityConsistent ==
    /\ (st.activity = "success" =>
        (st.rollout = "completed" /\ st.turn = "complete" /\
         (("finish" \in st.applied) \/ ("complete" \in st.applied))))
    /\ (st.activity = "failed" =>
        (st.rollout = "failed" \/ st.rollout = "partial"))
    /\ (st.responseDurable => st.activity = "success")
ReadyCaughtUp ==
    st.phase = "ready" => (st.durable \ st.applied) = {}

Inv ==
    /\ TypeOK
    /\ CheckpointApplied
    /\ CheckpointDurableApplied
    /\ AppliedDurable
    /\ PendingCommitted
    /\ DeletedNoPending
    /\ Recoverable
    /\ NoDuplicateEvents
    /\ ActivityConsistent
    /\ ReadyCaughtUp

CommittedEventuallyApplied ==
    /\ ("start" \in st.durable) ~> ("start" \in st.applied)
    /\ ("finish" \in st.durable) ~> ("finish" \in st.applied)
    /\ ("complete" \in st.durable) ~> ("complete" \in st.applied)
PendingEventuallyDurable ==
    st.pendingResp ~> (st.responseDurable \/ ~st.pendingResp)
OnlyStartedEventuallyFailed ==
    (st.phase \in {"crashed", "recovering"} /\
     ("start" \in st.applied) /\ ("finish" \notin st.durable) /\
     ("finish" \notin st.submitted))
        ~> (st.activity = "failed")
RecoveryEventuallyReady ==
    (st.phase = "recovering") ~> ((st.phase = "ready") \/ (st.health = "blocked"))
Liveness ==
    /\ CommittedEventuallyApplied
    /\ PendingEventuallyDurable
    /\ OnlyStartedEventuallyFailed
    /\ RecoveryEventuallyReady

====