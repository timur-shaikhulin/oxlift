-- Transactions on database files (run by libs/sqlite/suites/shell.sh in a fresh
-- directory): every journal mode, rollback from the journal, savepoints,
-- conflict resolution, deferred constraints, locking, multi-file commits.
.bail off
.headers on
.mode list

-- 1. Each rollback-journal mode, and WAL: commit, rollback, reopen.
.open j_delete.db
PRAGMA journal_mode=DELETE;
CREATE TABLE t(id INTEGER PRIMARY KEY, v TEXT, n INT);
WITH RECURSIVE c(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM c WHERE i<2000)
  INSERT INTO t SELECT i, printf('row-%05d', i), i*i FROM c;
BEGIN; DELETE FROM t WHERE id % 3 = 0; UPDATE t SET v = upper(v) WHERE id < 100; SELECT count(*), sum(n) FROM t; ROLLBACK;
SELECT count(*), sum(n), max(v) FROM t;
BEGIN; UPDATE t SET n = -n WHERE id > 1000; COMMIT;
.open j_delete.db
SELECT count(*), sum(n) FROM t;
PRAGMA integrity_check;

.open j_truncate.db
PRAGMA journal_mode=TRUNCATE;
CREATE TABLE t(a, b);
INSERT INTO t VALUES (1, randomblob(0)), (2, zeroblob(5000));
BEGIN; INSERT INTO t SELECT a+10, b FROM t; INSERT INTO t SELECT a+100, b FROM t; ROLLBACK;
SELECT count(*), sum(length(b)) FROM t;

.open j_persist.db
PRAGMA journal_mode=PERSIST;
CREATE TABLE t(a PRIMARY KEY, b) WITHOUT ROWID;
INSERT INTO t VALUES ('x', 1), ('y', 2);
BEGIN; UPDATE t SET b = b * 100; DELETE FROM t WHERE a = 'x'; ROLLBACK;
BEGIN; INSERT INTO t VALUES ('z', 3); COMMIT;
SELECT group_concat(a || '=' || b, ',') FROM (SELECT * FROM t ORDER BY a);

.open j_memory.db
PRAGMA journal_mode=MEMORY;
CREATE TABLE t(a);
BEGIN; INSERT INTO t VALUES (1), (2), (3); ROLLBACK;
BEGIN; INSERT INTO t VALUES (4); COMMIT;
SELECT group_concat(a) FROM t;

.open j_off.db
PRAGMA journal_mode=OFF;
CREATE TABLE t(a);
INSERT INTO t VALUES (1);
SELECT count(*) FROM t;

.open j_wal.db
PRAGMA journal_mode=WAL;
PRAGMA wal_autocheckpoint=0;
CREATE TABLE t(id INTEGER PRIMARY KEY, v);
WITH RECURSIVE c(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM c WHERE i<500)
  INSERT INTO t SELECT i, hex(randomblob(4)) IS NOT NULL FROM c;
BEGIN; DELETE FROM t WHERE id > 100; ROLLBACK;
BEGIN; UPDATE t SET v = id * 2 WHERE id <= 10; COMMIT;
SELECT count(*), sum(v) FROM t WHERE id <= 10;
PRAGMA wal_checkpoint(TRUNCATE);
.open j_wal.db
PRAGMA journal_mode;
SELECT count(*), sum(v) FROM t WHERE id <= 10;
PRAGMA journal_mode=DELETE;
PRAGMA integrity_check;

-- 2. Savepoints, nested, partly rolled back.
.open sp.db
CREATE TABLE s(x);
SAVEPOINT outer1;
  INSERT INTO s VALUES (1);
  SAVEPOINT inner1;
    INSERT INTO s VALUES (2);
    SAVEPOINT inner2;
      INSERT INTO s VALUES (3);
    ROLLBACK TO inner2;
    INSERT INTO s VALUES (4);
  RELEASE inner1;
  SAVEPOINT inner3;
    DELETE FROM s;
  ROLLBACK TO inner3;
  RELEASE inner3;
RELEASE outer1;
SELECT group_concat(x) FROM s;
BEGIN;
  INSERT INTO s VALUES (5);
  SAVEPOINT a; INSERT INTO s VALUES (6); ROLLBACK TO a; INSERT INTO s VALUES (7); RELEASE a;
ROLLBACK;
SELECT group_concat(x) FROM s;
RELEASE nosuch;
ROLLBACK TO nosuch;

-- 3. Conflict resolution inside and outside transactions.
CREATE TABLE u(k INTEGER PRIMARY KEY, v UNIQUE, w NOT NULL);
INSERT INTO u VALUES (1, 'a', 1), (2, 'b', 2);
BEGIN; INSERT INTO u VALUES (3, 'c', 3); INSERT OR ROLLBACK INTO u VALUES (4, 'a', 4);
SELECT 'after OR ROLLBACK, in txn:', sqlite_version() IS NOT NULL;
COMMIT;
SELECT group_concat(k) FROM u;
BEGIN; INSERT INTO u VALUES (5, 'e', 5); INSERT OR ABORT INTO u VALUES (6, 'b', 6); COMMIT;
SELECT group_concat(k) FROM u;
BEGIN; INSERT OR FAIL INTO u SELECT k+10, v || 'x', CASE WHEN k = 2 THEN NULL ELSE k END FROM u; COMMIT;
SELECT group_concat(k) FROM u;
INSERT OR IGNORE INTO u VALUES (1, 'zz', 9), (30, 'a', 9), (31, 'n', 9);
INSERT OR REPLACE INTO u VALUES (32, 'b', 9);
SELECT group_concat(k || v, ' ') FROM (SELECT * FROM u ORDER BY k);
UPDATE OR ROLLBACK u SET v = 'a' WHERE k = 32;
SELECT changes(), total_changes() > 0;

-- 4. Deferred foreign keys: the commit fails, the transaction stays open.
PRAGMA foreign_keys=ON;
CREATE TABLE p(id INTEGER PRIMARY KEY);
CREATE TABLE c(id INTEGER PRIMARY KEY, pid REFERENCES p(id) DEFERRABLE INITIALLY DEFERRED);
BEGIN; INSERT INTO c VALUES (1, 99); COMMIT;
SELECT 'still open:', count(*) FROM c;
INSERT INTO p VALUES (99); COMMIT;
SELECT count(*) FROM c JOIN p ON p.id = c.pid;
BEGIN; DELETE FROM p; ROLLBACK;
SELECT count(*) FROM p;
PRAGMA foreign_key_check;

-- 5. Locking: a second connection to the same file sees the lock.
.open lk.db
PRAGMA journal_mode=DELETE;
CREATE TABLE l(x);
INSERT INTO l VALUES (1);
.connection 1
.open lk.db
PRAGMA busy_timeout=0;
.connection 0
BEGIN IMMEDIATE; INSERT INTO l VALUES (2);
.connection 1
SELECT count(*) FROM l;
INSERT INTO l VALUES (3);
BEGIN IMMEDIATE;
.connection 0
COMMIT;
BEGIN EXCLUSIVE; INSERT INTO l VALUES (4);
.connection 1
SELECT count(*) FROM l;
.connection 0
COMMIT;
.connection 1
SELECT group_concat(x) FROM l;
BEGIN; SELECT count(*) FROM l; COMMIT;
.connection close 1
.connection 0

-- 6. Two database files in one transaction (super-journal), and rollback across both.
.open main.db
PRAGMA journal_mode=DELETE;
ATTACH 'aux1.db' AS aux1;
PRAGMA aux1.journal_mode=DELETE;
CREATE TABLE m(x);
CREATE TABLE aux1.a(x);
BEGIN; INSERT INTO m VALUES (1); INSERT INTO aux1.a VALUES (1); COMMIT;
BEGIN; INSERT INTO m VALUES (2); INSERT INTO aux1.a VALUES (2); DELETE FROM m WHERE x = 1; ROLLBACK;
SELECT (SELECT group_concat(x) FROM m), (SELECT group_concat(x) FROM aux1.a);
DETACH aux1;
.open aux1.db
SELECT group_concat(x) FROM a;
PRAGMA integrity_check;

-- 7. A statement error inside a transaction keeps the earlier changes.
.open err.db
CREATE TABLE e(x CHECK (x > 0));
BEGIN;
INSERT INTO e VALUES (1);
INSERT INTO e VALUES (-1);
INSERT INTO e VALUES (2);
COMMIT;
SELECT group_concat(x) FROM e;
BEGIN; BEGIN;
COMMIT; COMMIT;
ROLLBACK;
VACUUM;
BEGIN; VACUUM; ROLLBACK;
PRAGMA integrity_check;
