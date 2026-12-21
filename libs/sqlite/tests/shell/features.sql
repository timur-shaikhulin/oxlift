-- A broad pass over SQLite's features for the differential test of the
-- translated shell (same output as the C build is the expectation).
.headers on
.mode list
CREATE TABLE t(id INTEGER PRIMARY KEY, name TEXT NOT NULL, score REAL, data BLOB, grp INT);
INSERT INTO t(name, score, data, grp) VALUES
  ('alpha', 1.5, x'00ff10', 1), ('beta', -2.25, NULL, 2), ('gamma', 3e10, x'', 1),
  ('delta', 0.1, x'deadbeef', 3), ('epsilon', 1e-300, x'23', 2), ('zeta', NULL, NULL, NULL);
CREATE INDEX t_grp ON t(grp, score DESC);
SELECT * FROM t ORDER BY id;
SELECT grp, count(*), sum(score), avg(score), min(name), max(name), group_concat(name, '|') FROM t GROUP BY grp ORDER BY grp;
SELECT name, score, rank() OVER (PARTITION BY grp ORDER BY score), sum(score) OVER (ORDER BY id ROWS BETWEEN 1 PRECEDING AND 1 FOLLOWING) FROM t ORDER BY id;
WITH RECURSIVE fib(n, a, b) AS (SELECT 1, 0, 1 UNION ALL SELECT n+1, b, a+b FROM fib WHERE n < 90) SELECT n, a FROM fib WHERE n % 10 = 0;
WITH RECURSIVE m(x) AS (SELECT 1 UNION ALL SELECT x*3 % 1000003 FROM m LIMIT 2000) SELECT count(*), sum(x), max(x) FROM m;
SELECT printf('%d|%5.2f|%e|%g|%x|%o|%c|%s|%q|%Q|%w', 42, 3.14159, 6.02e23, 1e-7, 255, 8, 'z', 'str', 'it''s', NULL, 'a"b');
SELECT printf('%.20f %.17g %!.30f', 0.1, 1.0/3, 2.0/3), 1e308*10, -1e308*10, 0.0/0.0;
SELECT 9223372036854775807 + 1, -9223372036854775808 - 1, 9223372036854775807 * 2, 7 / 2, 7 % -3, -7 / 2, 1 << 63, -1 >> 1;
SELECT round(2.5), round(-2.5), round(1234.5678, 2), abs(-9223372036854775807), cast('12abc' AS INT), cast(1e20 AS INT), cast('3.9e2' AS REAL);
SELECT sqrt(2), exp(1), ln(10), log10(1000), log(2, 1024), pow(2, 0.5), sin(1), cos(1), tan(1), atan2(1, 2), pi(), ceil(-1.5), floor(-1.5), trunc(-1.5), mod(7.5, 2);
SELECT upper('héllo'), lower('ÀBC'), length('héllo'), octet_length('héllo'), substr('abcdef', -3, 2), replace('aaa', 'a', 'bb'), instr('hello', 'll'), trim('  x  '), ltrim('xxyx', 'x'), hex('héllo'), unhex('48656c6c6f'), char(72, 105), unicode('€'), quote(x'0102'), soundex('Robert'), format('%08.3f', -3.14159);
SELECT 'abc' LIKE 'A%', 'abc' GLOB 'a*', 'a_c' LIKE 'a\_c' ESCAPE '\', 'abc' < 'abd', 'ABC' = 'abc' COLLATE NOCASE, x'01' < 'a', 1 < 'a', NULL IS NULL, NULL = NULL, coalesce(NULL, NULL, 3), nullif(4, 4), iif(1 > 2, 'y', 'n');
SELECT date('2024-02-28', '+1 day'), date('2023-02-28', '+1 day'), datetime(0, 'unixepoch'), julianday('2000-01-01 12:00:00'), strftime('%Y-%m-%d %H:%M:%f %j %w %s', '2026-11-25 07:08:09.123'), time('12:34:56', '+90 minutes'), date('2026-01-31', '+1 month'), timediff('2026-11-25', '2000-02-29'), unixepoch('2038-01-19 03:14:08');
SELECT json('{"a":[1,2,{"b":null}],"c":"xé"}'), json_extract('{"a":[1,2,3]}', '$.a[#-1]'), json_array(1, 'two', 3.5, NULL, json('[4]')), json_object('k', 1, 'l', json_array()), json_patch('{"a":1,"b":2}', '{"b":null,"c":3}'), json_valid('{"x":}'), json_type('[1,2.5]', '$[1]'), json_remove('[1,2,3]', '$[1]'), json_insert('{}', '$.a.b', 1);
SELECT key, value, type, fullkey FROM json_each('{"x":1,"y":[2,3],"z":{"w":true}}');
SELECT fullkey, atom FROM json_tree('[1,[2,[3,[4]]]]') WHERE atom IS NOT NULL;
SELECT jsonb('[1,2,3]') = jsonb('[1, 2, 3]'), json(jsonb('{"a":1.0e2}')), json_group_array(name) FROM t;
CREATE TABLE log(msg TEXT);
CREATE TRIGGER t_upd AFTER UPDATE OF score ON t BEGIN INSERT INTO log VALUES (old.name || ':' || quote(old.score) || '->' || quote(new.score)); END;
UPDATE t SET score = score * 2 WHERE grp = 1;
SELECT * FROM log;
CREATE VIEW v AS SELECT grp, count(*) AS n FROM t GROUP BY grp HAVING n > 1;
SELECT * FROM v;
BEGIN; DELETE FROM t WHERE grp = 2; SELECT count(*) FROM t; ROLLBACK; SELECT count(*) FROM t;
SAVEPOINT a; INSERT INTO t(name) VALUES ('eta'); RELEASE a; SELECT max(id), name FROM t;
INSERT INTO t(id, name) VALUES (3, 'dup') ON CONFLICT(id) DO UPDATE SET name = name || '+';
SELECT id, name FROM t WHERE id = 3;
INSERT OR IGNORE INTO t(id, name) VALUES (1, 'x'); INSERT INTO t(id, name) VALUES (1, 'y');
SELECT changes(), total_changes(), last_insert_rowid();
CREATE TABLE s(a, b, PRIMARY KEY(a, b)) WITHOUT ROWID;
INSERT INTO s SELECT value % 7, value % 5 FROM generate_series(1, 100) WHERE true ON CONFLICT DO NOTHING;
SELECT count(*), sum(a * 10 + b) FROM s;
SELECT a.name, b.name FROM t a JOIN t b ON a.grp = b.grp AND a.id < b.id ORDER BY 1, 2;
SELECT name FROM t WHERE grp IN (SELECT grp FROM t GROUP BY grp HAVING count(*) = 1) ORDER BY name;
SELECT name, (SELECT count(*) FROM t i WHERE i.score > o.score) FROM t o ORDER BY id;
SELECT * FROM t LEFT JOIN log ON 0 RIGHT JOIN s ON s.a = t.grp WHERE s.b = 0 ORDER BY s.a LIMIT 5;
SELECT grp, name FROM t UNION SELECT a, b FROM s WHERE a = 6 EXCEPT SELECT 6, 0 ORDER BY 1, 2 LIMIT 8 OFFSET 2;
SELECT total(x), sum(x) FROM (SELECT 1e308 AS x UNION ALL SELECT 1e308);
SELECT median(value), percentile(value, 25) FROM generate_series(1, 10);
EXPLAIN QUERY PLAN SELECT * FROM t WHERE grp = 1 ORDER BY score DESC;
CREATE VIRTUAL TABLE f USING fts5(body);
INSERT INTO f VALUES ('the quick brown fox'), ('jumps over the lazy dog'), ('quick quick slow');
SELECT rowid, body, bm25(f) FROM f WHERE f MATCH 'quick' ORDER BY rank;
SELECT highlight(f, 0, '[', ']') FROM f WHERE f MATCH 'the';
CREATE VIRTUAL TABLE r USING rtree(id, x0, x1, y0, y1);
INSERT INTO r VALUES (1, 0, 10, 0, 10), (2, 5, 15, 5, 15), (3, 20, 30, 20, 30);
SELECT id FROM r WHERE x1 >= 7 AND x0 <= 8 AND y1 >= 7 AND y0 <= 8 ORDER BY id;
PRAGMA integrity_check;
PRAGMA table_info(t);
SELECT sqlite_version() IS NOT NULL, typeof(1), typeof(1.0), typeof('x'), typeof(x''), typeof(NULL);
.mode box
SELECT id, name, score FROM t ORDER BY id LIMIT 4;
.mode json
SELECT id, name, data FROM t ORDER BY id LIMIT 3;
.mode csv
SELECT * FROM t ORDER BY id;
.mode insert t2
SELECT * FROM t WHERE id < 3;
.mode list
.dump s
.schema
VACUUM;
SELECT count(*) FROM t;
SELECT sum(length(randomblob(1000))) FROM generate_series(1, 50);
SELECT hex(zeroblob(4)), typeof(random()), abs(random() % 1) ;
