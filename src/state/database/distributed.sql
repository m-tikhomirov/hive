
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
CREATE TABLE dh_exports(
    audience INTEGER NOT NULL,
    agent TEXT NOT NULL,
    PRIMARY KEY(audience,agent)
) STRICT;
CREATE INDEX dh_by_agent ON dh_exports(agent,audience);
CREATE TRIGGER dh_unexport AFTER DELETE ON agents
WHEN EXISTS(SELECT 1 FROM dh_exports WHERE agent=old.id)
BEGIN
    DELETE FROM dh_exports WHERE agent=old.id;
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
    PRIMARY KEY(owner,serial)
) STRICT;
