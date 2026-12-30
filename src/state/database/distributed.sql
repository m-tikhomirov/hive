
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
