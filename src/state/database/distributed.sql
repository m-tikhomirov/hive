
-- Apply to both predecessor layouts and fresh installations.
ALTER TABLE join_members ADD COLUMN reason TEXT;

-- The external high-water record reserves serials before this range becomes usable.
-- Bindings survive purge. Only the complete namespace can be retired.
CREATE TABLE dh_node(
    id INTEGER PRIMARY KEY CHECK(id=1),
    federation TEXT NOT NULL,
    slot INTEGER NOT NULL CHECK(slot>0),
    anchor TEXT NOT NULL,
    authority TEXT NOT NULL,
    operator INTEGER NOT NULL CHECK(operator IN (0,1)),
    revision INTEGER NOT NULL CHECK(revision>0),
    scan_after TEXT DEFAULT '',
    used INTEGER NOT NULL CHECK(used>=0 AND used<=ceiling),
    ceiling INTEGER NOT NULL CHECK(ceiling>=0)
) STRICT;
CREATE TABLE dh_ids(
    kind TEXT NOT NULL CHECK(kind IN ('a','m','o','p','e','t','f','c')),
    local TEXT NOT NULL,
    issuer INTEGER NOT NULL CHECK(issuer>0),
    serial INTEGER NOT NULL CHECK(serial>0),
    PRIMARY KEY(kind,local),
    UNIQUE(issuer,serial)
) STRICT;
CREATE TRIGGER dh_operator_only BEFORE INSERT ON agents
WHEN EXISTS(SELECT 1 FROM dh_node WHERE operator=1)
BEGIN
    SELECT RAISE(ABORT,'Operator-only node');
END;
CREATE TRIGGER dh_bind_a AFTER INSERT ON agents
WHEN EXISTS(SELECT 1 FROM dh_node)
BEGIN
    UPDATE dh_node SET used=used+1 WHERE id=1;
    INSERT INTO dh_ids(kind,local,issuer,serial) SELECT 'a',new.id,slot,used FROM dh_node;
END;
-- A promoted or quarantined scheduled message retains its original identity.
-- Only move_scheduled reinserts with a deadline and non-scheduled state.
CREATE TRIGGER dh_bind_m AFTER INSERT ON messages
WHEN EXISTS(SELECT 1 FROM dh_node) AND (new.not_before IS NULL OR new.state='scheduled')
 AND NOT EXISTS(SELECT 1 FROM dh_inbound WHERE message=new.id)
BEGIN
    UPDATE dh_node SET used=used+1 WHERE id=1;
    INSERT INTO dh_ids(kind,local,issuer,serial) SELECT 'm',new.id,slot,used FROM dh_node;
END;
CREATE TRIGGER dh_bind_p AFTER INSERT ON approvals
WHEN EXISTS(SELECT 1 FROM dh_node)
BEGIN
    UPDATE dh_node SET used=used+1 WHERE id=1;
    INSERT INTO dh_ids(kind,local,issuer,serial) SELECT 'p',new.id,slot,used FROM dh_node;
END;
CREATE TRIGGER dh_bind_f AFTER INSERT ON artifacts
WHEN EXISTS(SELECT 1 FROM dh_node)
BEGIN
    UPDATE dh_node SET used=used+1 WHERE id=1;
    INSERT INTO dh_ids(kind,local,issuer,serial) SELECT 'f',new.id,slot,used FROM dh_node;
END;
CREATE TRIGGER dh_bind_e AFTER UPDATE OF execution_id ON agents
WHEN EXISTS(SELECT 1 FROM dh_node) AND new.execution_id IS NOT NULL AND new.execution_id IS NOT old.execution_id
BEGIN
    UPDATE dh_node SET used=used+1 WHERE id=1;
    INSERT INTO dh_ids(kind,local,issuer,serial) SELECT 'e',new.execution_id,slot,used FROM dh_node;
END;
-- A redirect can displace a reservation before submission. The claim is
-- the first durable record of which input this execution actually attempted.
CREATE TRIGGER dh_bind_t AFTER UPDATE OF data ON agents
WHEN EXISTS(SELECT 1 FROM dh_node)
 AND new.execution_id IS NOT NULL
 AND json_extract(new.data,'$.last_attempted_turn.execution')=new.execution_id
 AND json_extract(new.data,'$.last_attempted_turn.message') IS NOT NULL
 AND (json_extract(new.data,'$.last_attempted_turn.execution') IS NOT json_extract(old.data,'$.last_attempted_turn.execution')
   OR json_extract(new.data,'$.last_attempted_turn.message') IS NOT json_extract(old.data,'$.last_attempted_turn.message'))
BEGIN
    UPDATE dh_node SET used=used+1 WHERE id=1;
    INSERT INTO dh_ids(kind,local,issuer,serial) SELECT 't',json_array(new.id,new.execution_id,json_extract(new.data,'$.last_attempted_turn.message')),slot,used FROM dh_node;
END;

-- Membership is refreshed before accepting control or peer traffic. Only the
-- public routing projection is replicated. The signed roster remains authoritative.
CREATE TABLE dh_peers(
    slot INTEGER PRIMARY KEY CHECK(slot>0),
    alias TEXT NOT NULL,
    operator INTEGER NOT NULL CHECK(operator IN (0,1)),
    revision INTEGER NOT NULL,
    policy INTEGER NOT NULL DEFAULT 1 CHECK(policy>0),
    inbound_policy INTEGER NOT NULL DEFAULT 0 CHECK(inbound_policy>=0),
    inventory TEXT,
    seen INTEGER,
    connected INTEGER NOT NULL DEFAULT 0 CHECK(connected IN (0,1))
) STRICT;
-- Never scan historical tombstones to page through the live directory.
CREATE TABLE dh_retained(
    issuer INTEGER NOT NULL,
    serial INTEGER NOT NULL,
    local TEXT NOT NULL UNIQUE,
    PRIMARY KEY(issuer,serial)
) STRICT, WITHOUT ROWID;
CREATE TRIGGER dh_retain AFTER INSERT ON dh_ids WHEN new.kind='a'
BEGIN
    INSERT INTO dh_retained VALUES(new.issuer,new.serial,new.local);
END;
CREATE TRIGGER dh_forget AFTER DELETE ON agents
BEGIN
    DELETE FROM dh_retained WHERE local=old.id;
END;
-- This association survives delivery compaction. A steer shares a provider
-- turn but cannot bind a second name because it did not claim a turn.
CREATE TABLE dh_turn_names(
    execution TEXT NOT NULL,
    native TEXT NOT NULL,
    serial INTEGER NOT NULL,
    PRIMARY KEY(execution,native)
) STRICT, WITHOUT ROWID;
CREATE TRIGGER dh_turn_name AFTER UPDATE OF recipient_turn,execution ON deliveries
WHEN new.recipient_turn IS NOT NULL AND new.execution IS NOT NULL AND EXISTS(SELECT 1 FROM dh_node)
BEGIN
    INSERT INTO dh_turn_names
        SELECT new.execution,new.recipient_turn,b.serial
        FROM messages m JOIN dh_ids b ON b.kind='t' AND b.local=json_array(m.recipient,new.execution,m.id)
        WHERE m.id=new.message_id
        ON CONFLICT(execution,native) DO UPDATE SET serial=CASE
            WHEN dh_turn_names.serial=excluded.serial THEN excluded.serial
            ELSE RAISE(ABORT,'Conflicting native turn binding') END;
END;
-- Keep the sender execution even after compaction, logout or sender purge.
-- An event belongs to the recipient, whose execution cannot identify this turn.
CREATE TABLE dh_sent_turns(message TEXT PRIMARY KEY, execution TEXT NOT NULL) STRICT;
CREATE TRIGGER dh_sent_turn AFTER INSERT ON deliveries
WHEN new.sender_turn IS NOT NULL AND EXISTS(SELECT 1 FROM dh_node)
BEGIN
    INSERT INTO dh_sent_turns(message,execution)
        SELECT m.id,a.execution_id FROM messages m JOIN agents a ON a.id=m.sender
        WHERE m.id=new.message_id AND a.execution_id IS NOT NULL AND a.turn_id=new.sender_turn;
END;
-- source_execution fences the current source worker. The actual fork turn
-- can instead belong to an earlier execution, even to a grandparent.
CREATE TABLE dh_fork_points(agent TEXT PRIMARY KEY, serial INTEGER NOT NULL) STRICT;
CREATE TRIGGER dh_capture_fork AFTER INSERT ON branches WHEN EXISTS(SELECT 1 FROM dh_node)
BEGIN
    INSERT INTO dh_fork_points(agent,serial)
      SELECT new.agent,t.serial
      FROM agents a JOIN dh_turn_names t ON t.native=new.source_turn
        AND t.execution=CASE WHEN a.turn_id IS NOT NULL THEN a.execution_id
             WHEN json_extract(a.data,'$.last_finished_turn.message') IS NOT NULL
             THEN json_extract(a.data,'$.last_finished_turn.execution') END
      WHERE a.id=new.source
      UNION ALL
      SELECT new.agent,f.serial FROM agents a JOIN dh_fork_points f ON f.agent=a.id
      WHERE a.id=new.source AND a.turn_id IS NULL
        AND json_extract(a.data,'$.last_finished_turn.message') IS NULL
        AND json_extract(a.data,'$.last_finished_turn.turn')=new.source_turn;
END;
CREATE TABLE dh_directory(
    owner INTEGER NOT NULL,
    serial INTEGER NOT NULL CHECK(serial>0),
    name TEXT,
    role TEXT,
    state TEXT NOT NULL,
    approval INTEGER CHECK(approval>0),
    PRIMARY KEY(owner,serial)
) STRICT;

-- Slot lifetimes outlive roster revisions, agent GC and mailbox compaction.
CREATE TABLE dh_streams(
    peer INTEGER PRIMARY KEY,
    sent INTEGER NOT NULL DEFAULT 0 CHECK(sent>=0),
    received INTEGER NOT NULL DEFAULT 0 CHECK(received>=0),
    serial INTEGER NOT NULL DEFAULT 0,
    digest TEXT,
    decision TEXT,
    retired INTEGER NOT NULL DEFAULT 0 CHECK(retired IN (0,1))
) STRICT;
CREATE TABLE dh_outbox(
    message TEXT PRIMARY KEY,
    peer INTEGER NOT NULL,
    seq INTEGER NOT NULL,
    sender TEXT NOT NULL,
    recipient INTEGER NOT NULL,
    cursor INTEGER NOT NULL,
    collection INTEGER NOT NULL DEFAULT 0 CHECK(collection IN (0,1)),
    not_before INTEGER,
    body TEXT,
    digest TEXT NOT NULL,
    identity_check BLOB NOT NULL CHECK(length(identity_check)=32),
    has_files INTEGER NOT NULL DEFAULT 0 CHECK(has_files IN (0,1)),
    attempted INTEGER NOT NULL DEFAULT 0,
    skip INTEGER NOT NULL DEFAULT 0,
    state TEXT NOT NULL DEFAULT 'queued_remote',
    outcome TEXT,
    notified INTEGER NOT NULL DEFAULT 0,
    UNIQUE(peer,seq)
) STRICT;
CREATE INDEX dh_pending ON dh_outbox(peer,seq) WHERE state='queued_remote';
CREATE INDEX dh_outbound ON dh_outbox(sender,peer,recipient,cursor);
CREATE TABLE dh_mail_events(
    event INTEGER PRIMARY KEY,
    message TEXT NOT NULL,
    state TEXT NOT NULL,
    recorded INTEGER NOT NULL
) STRICT;
CREATE TRIGGER dh_queued AFTER INSERT ON dh_outbox BEGIN
    INSERT INTO dh_mail_events(message,state,recorded) VALUES(new.message,new.state,unixepoch());
END;
CREATE TRIGGER dh_settled AFTER UPDATE OF state,outcome ON dh_outbox BEGIN
    INSERT INTO dh_mail_events(message,state,recorded)
       VALUES(new.message,CASE WHEN new.state<>old.state THEN new.state ELSE new.outcome END,unixepoch());
END;
CREATE TABLE dh_inbound(
    message TEXT PRIMARY KEY,
    peer INTEGER NOT NULL,
    serial INTEGER NOT NULL,
    issuer INTEGER NOT NULL,
    operation TEXT UNIQUE,
    collection INTEGER NOT NULL DEFAULT 0 CHECK(collection IN (0,1)),
    recipient TEXT NOT NULL,
    external INTEGER NOT NULL,
    pending INTEGER NOT NULL DEFAULT 1,
    UNIQUE(issuer,serial)
) STRICT;
CREATE INDEX dh_mail_capacity ON dh_inbound(peer,recipient) WHERE pending=1;
CREATE TABLE dh_outcomes(
    peer INTEGER NOT NULL,
    serial INTEGER NOT NULL,
    issuer INTEGER NOT NULL,
    operation TEXT,
    state TEXT NOT NULL,
    PRIMARY KEY(peer,issuer,serial)
) STRICT;
-- Outcome delivery survives mailbox purge and is never itself an agent send.
CREATE TRIGGER dh_terminal AFTER UPDATE OF state ON messages
WHEN new.state IN ('failed','interrupted','uncertain','undeliverable','completed','stale_turn')
 AND EXISTS(SELECT 1 FROM dh_inbound WHERE message=new.id AND pending=1)
BEGIN
    INSERT INTO dh_outcomes(peer,issuer,serial,operation,state)
      SELECT i.peer,i.issuer,i.serial,i.operation,new.state FROM dh_inbound i JOIN dh_streams s ON i.peer=s.peer
      WHERE i.message=new.id AND i.external=0 AND i.collection=0 AND s.retired=0 AND new.state<>'completed';
    UPDATE dh_inbound SET pending=0 WHERE message=new.id;
END;

CREATE TRIGGER dh_terminal_insert AFTER INSERT ON messages
WHEN new.state IN ('failed','interrupted','uncertain','undeliverable','completed','stale_turn')
 AND EXISTS(SELECT 1 FROM dh_inbound WHERE message=new.id AND pending=1)
BEGIN
    INSERT INTO dh_outcomes(peer,issuer,serial,operation,state)
      SELECT i.peer,i.issuer,i.serial,i.operation,new.state FROM dh_inbound i JOIN dh_streams s ON i.peer=s.peer
      WHERE i.message=new.id AND i.external=0 AND i.collection=0 AND s.retired=0 AND new.state<>'completed';
    UPDATE dh_inbound SET pending=0 WHERE message=new.id;
END;

CREATE TABLE dh_ranges(artifact TEXT PRIMARY KEY,message TEXT UNIQUE NOT NULL) STRICT;
CREATE TRIGGER dh_result AFTER UPDATE OF output ON call_results
WHEN EXISTS(SELECT 1 FROM dh_inbound WHERE message=new.message_id AND external=1)
BEGIN
    DELETE FROM dh_ranges WHERE message=new.message_id;
    INSERT INTO dh_ranges(artifact,message)
        SELECT json_extract(new.output,'$.artifact.id'),new.message_id
        WHERE json_extract(new.output,'$.artifact.id') IS NOT NULL;
END;
CREATE TRIGGER dh_expire AFTER DELETE ON call_results BEGIN
    DELETE FROM dh_ranges WHERE message=old.message_id;
END;

-- Short-lived prepared changes are invalidated on every daemon restart.
-- Neither a delayed Apply nor a retry may overwrite a committed refusal.
CREATE TABLE dh_permits(
    nonce TEXT PRIMARY KEY,
    peer INTEGER NOT NULL,
    digest TEXT NOT NULL,
    proof TEXT NOT NULL,
    expires INTEGER NOT NULL
) STRICT;
CREATE INDEX dh_expiring ON dh_permits(expires);
CREATE TABLE dh_operations(
    id TEXT PRIMARY KEY,
    peer INTEGER NOT NULL,
    token TEXT NOT NULL,
    sender TEXT,
    recovery TEXT,
    standalone INTEGER NOT NULL DEFAULT 0,
    collection_join TEXT,
    recovering INTEGER NOT NULL DEFAULT 0 CHECK(recovering IN (0,1)),
    cursor INTEGER,
    recipient INTEGER,
    message TEXT UNIQUE,
    outcome TEXT,
    response TEXT
) STRICT;
CREATE UNIQUE INDEX dh_standalone_join ON dh_operations(collection_join) WHERE standalone=1;
CREATE INDEX dh_live_history ON dh_operations(sender,peer,recipient,cursor);
CREATE TABLE dh_decisions(
    id TEXT PRIMARY KEY,
    token TEXT NOT NULL,
    response TEXT NOT NULL
) STRICT;
CREATE TABLE dh_history_outputs(
    event INTEGER PRIMARY KEY,
    artifact TEXT UNIQUE,
    agent TEXT NOT NULL
) STRICT;
CREATE TRIGGER dh_expire_history AFTER DELETE ON events BEGIN
    DELETE FROM dh_history_outputs WHERE event=old.seq;
END;

-- The derived hold flag also covers a role with no local credential.
ALTER TABLE agents DROP COLUMN comb_bound;
ALTER TABLE agents ADD COLUMN comb_bound INTEGER GENERATED ALWAYS AS
    (json_extract(data,'$.comb') IS NOT NULL OR json_extract(data,'$.mesh_comb_role') IS NOT NULL) VIRTUAL;
CREATE TABLE dh_knowledge_roots(
    id TEXT PRIMARY KEY, store TEXT NOT NULL, name TEXT NOT NULL, registration TEXT NOT NULL,
    binding TEXT NOT NULL, retired INTEGER NOT NULL DEFAULT 0 CHECK(retired IN (0,1))
) STRICT;
CREATE UNIQUE INDEX dh_one_export ON dh_knowledge_roots(store) WHERE retired=0;
-- A local reservation can release its input on definite refusal but may
-- never switch to a remote store. Remote keys stay pinned across turns.
CREATE TABLE dh_knowledge_keys(
    agent TEXT NOT NULL, request TEXT NOT NULL, destination TEXT NOT NULL,
    digest TEXT, operation TEXT UNIQUE, claim TEXT, attempts INTEGER NOT NULL, PRIMARY KEY(agent,request)
) STRICT;
CREATE TABLE dh_knowledge_writes(
    operation TEXT PRIMARY KEY, peer INTEGER NOT NULL, binding TEXT NOT NULL,
    digest TEXT NOT NULL, request TEXT, attempts INTEGER NOT NULL,
    decision TEXT
) STRICT;
CREATE INDEX dh_knowledge_peer ON dh_knowledge_writes(peer) WHERE request IS NOT NULL;

-- Outbound bytes are part of the same transaction as the enqueue receipt.
-- Incoming files use the ordinary attachment store. Charge them until purge.
CREATE TABLE dh_parcels(
    message TEXT PRIMARY KEY,
    peer INTEGER NOT NULL,
    charge INTEGER NOT NULL CHECK(charge>0),
    root TEXT, payload TEXT,
    CHECK((root IS NULL)=(payload IS NULL))
) STRICT;
CREATE INDEX dh_parcel_usage ON dh_parcels(peer,charge);
CREATE TRIGGER dh_parcel_settle AFTER UPDATE OF state ON dh_outbox
WHEN new.state<>'queued_remote' BEGIN
    DELETE FROM dh_parcels WHERE message=new.message AND root IS NOT NULL;
END;
CREATE TRIGGER dh_parcel_release AFTER DELETE ON messages WHEN old.state<>'scheduled' BEGIN
    DELETE FROM dh_parcels WHERE message=old.id AND root IS NULL;
END;

-- A worker attaches a single-member local join to the accepted input.
-- A close can overtake queued input, so keep its receipt after releasing data.
CREATE TABLE dh_sources(
    key TEXT PRIMARY KEY,
    peer INTEGER NOT NULL,
    retained TEXT UNIQUE,
    closed INTEGER NOT NULL DEFAULT 0 CHECK(closed IN (0,1))
) STRICT;
CREATE INDEX dh_retention ON dh_sources(peer) WHERE closed=0;
-- Reuse the normal attempt tracker for a delegated reusable task. This
-- defers failure until controls, redirects and auth continuations settle
-- at commit. Automatic completion is still gated by agent.one_shot.
CREATE TRIGGER dh_track_task AFTER INSERT ON dh_sources
WHEN new.retained IS NOT NULL BEGIN
    INSERT INTO task_turns(agent)
        SELECT target FROM join_members WHERE join_id=new.retained AND task_scoped=1
        ON CONFLICT(agent) DO NOTHING;
END;
CREATE TRIGGER dh_release_result AFTER UPDATE OF closed ON dh_sources
WHEN old.closed=0 AND new.closed=1 AND old.retained IS NOT NULL BEGIN
    DELETE FROM artifacts WHERE join_id=old.retained;
    DELETE FROM call_results WHERE message_id IN
        (SELECT m.id FROM messages m JOIN dh_inbound i ON i.message=m.id
         WHERE m.join_id=old.retained AND m.state='scheduled' AND i.external=0);
    DELETE FROM task_turns WHERE agent IN (
        SELECT m.target FROM join_members m JOIN agents a ON a.id=m.target
        WHERE m.join_id=old.retained AND m.task_scoped=1
        AND coalesce(json_extract(a.data,'$.one_shot'),0)=0
    );
    DELETE FROM join_members WHERE join_id=old.retained;
    DELETE FROM joins WHERE id=old.retained;
    UPDATE dh_sources SET retained=NULL WHERE key=new.key;
END;

-- A slot belongs to the origin. The close survives requester and join purge.
CREATE TABLE dh_collect(
    key TEXT PRIMARY KEY,
    peer INTEGER NOT NULL,
    join_id TEXT NOT NULL,
    position INTEGER NOT NULL,
    phase TEXT NOT NULL CHECK(phase IN ('binding','collect','close')),
    UNIQUE(join_id,position)
) STRICT;
CREATE INDEX dh_collection_work ON dh_collect(peer,key);
CREATE TRIGGER dh_close_collection AFTER UPDATE OF state ON joins
WHEN new.state IN ('completed','cancelled') BEGIN
    UPDATE dh_collect SET phase='close' WHERE join_id=new.id AND phase<>'binding';
END;
CREATE TRIGGER dh_forget_collection BEFORE DELETE ON joins BEGIN
    UPDATE dh_collect SET phase='close' WHERE join_id=old.id;
END;
CREATE TRIGGER dh_delivery_failure AFTER UPDATE OF state ON dh_outbox
WHEN new.collection=1 AND new.state IN ('rejected','uncertain','undeliverable') BEGIN
    UPDATE join_members SET outcome=CASE WHEN new.state='uncertain' THEN 'uncertain' ELSE 'undeliverable' END,
        reason=coalesce(new.outcome,new.state) WHERE message_id=new.message AND outcome='pending'
            AND EXISTS(SELECT 1 FROM joins WHERE id=join_members.join_id AND state IN ('collecting','deadline_passed'));
    UPDATE joins SET dirty=1 WHERE id=(SELECT join_id FROM join_members WHERE message_id=new.message);
    UPDATE dh_collect SET phase='close' WHERE (join_id,position) IN
        (SELECT join_id,position FROM join_members WHERE message_id=new.message);
END;

-- Live fan-out has no cross-machine commit. A missing token on restart is
-- conclusive proof this node never issued Apply for that operation.
CREATE TABLE dh_slots(
    sender TEXT NOT NULL,
    batch TEXT NOT NULL,
    attempt TEXT NOT NULL,
    intent TEXT,
    position INTEGER NOT NULL,
    request_id TEXT NOT NULL,
    peer INTEGER NOT NULL,
    join_id TEXT,
    member INTEGER,
    operation TEXT UNIQUE,
    result TEXT,
    PRIMARY KEY(sender,batch,position),
    UNIQUE(sender,request_id)
) STRICT;
CREATE INDEX dh_unstarted ON dh_slots(peer) WHERE result IS NULL;
CREATE TRIGGER dh_slot_refused AFTER UPDATE OF result ON dh_slots
WHEN new.result IS NOT NULL AND new.join_id IS NOT NULL AND json_extract(new.result,'$.error') IS NOT NULL BEGIN
    UPDATE join_members SET outcome=CASE WHEN json_extract(new.result,'$.error.code')='remote_operation_uncertain'
        THEN 'uncertain' ELSE 'undeliverable' END,reason=json_extract(new.result,'$.error.code')
        WHERE join_id=new.join_id AND position=new.member AND outcome='pending'
            AND EXISTS(SELECT 1 FROM joins WHERE id=new.join_id AND state IN ('collecting','deadline_passed'));
    UPDATE joins SET dirty=1 WHERE id=new.join_id;
END;
