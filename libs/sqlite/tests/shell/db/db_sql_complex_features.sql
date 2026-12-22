WITH RECURSIVE fib(n, a, b) AS (SELECT 1, 0, 1 UNION ALL SELECT n + 1, b, a + b FROM fib WHERE n < 15)
SELECT n, a FROM fib ORDER BY n;
CREATE TABLE sales(dept TEXT, emp TEXT, amt INTEGER);
INSERT INTO sales VALUES ('a','e1',10),('a','e2',20),('a','e3',20),('b','e4',5),('b','e5',30),('b','e6',30),('b','e7',40);
SELECT dept, emp, amt,
  row_number() OVER w AS rn,
  rank() OVER w AS rk,
  dense_rank() OVER w AS dr,
  ntile(2) OVER w AS nt,
  lag(amt, 1, -1) OVER w AS lg,
  lead(amt, 1, -1) OVER w AS ld,
  sum(amt) OVER (PARTITION BY dept ORDER BY amt, emp ROWS BETWEEN 1 PRECEDING AND 1 FOLLOWING) AS wsum,
  sum(amt) OVER (PARTITION BY dept ORDER BY amt RANGE BETWEEN 10 PRECEDING AND 10 FOLLOWING EXCLUDE CURRENT ROW) AS rsum,
  first_value(emp) OVER w AS fv,
  last_value(emp) OVER (PARTITION BY dept ORDER BY amt, emp ROWS BETWEEN UNBOUNDED PRECEDING AND UNBOUNDED FOLLOWING) AS lv,
  nth_value(emp, 2) OVER w AS nv,
  round(percent_rank() OVER w, 4) AS pr,
  round(cume_dist() OVER w, 4) AS cd
FROM sales
WINDOW w AS (PARTITION BY dept ORDER BY amt, emp)
ORDER BY dept, amt, emp;
SELECT dept, count(*) FILTER (WHERE amt >= 20), sum(amt) FILTER (WHERE amt < 30) FROM sales GROUP BY dept ORDER BY dept;
CREATE TABLE up(k TEXT PRIMARY KEY, v INTEGER NOT NULL);
INSERT INTO up VALUES ('a', 1) ON CONFLICT(k) DO UPDATE SET v = up.v + excluded.v RETURNING k, v;
INSERT INTO up VALUES ('a', 5), ('b', 2) ON CONFLICT(k) DO UPDATE SET v = up.v + excluded.v WHERE excluded.v > 3 RETURNING k, v;
INSERT INTO up VALUES ('a', 99) ON CONFLICT(k) DO NOTHING RETURNING k, v;
UPDATE up SET v = v * 10 WHERE k = 'b' RETURNING k, v;
DELETE FROM up WHERE k = 'b' RETURNING k, v;
CREATE TABLE gen(a INTEGER, b INTEGER GENERATED ALWAYS AS (a * 2) VIRTUAL, c INTEGER GENERATED ALWAYS AS (a + 10) STORED);
INSERT INTO gen(a) VALUES (3),(7);
SELECT a, b, c FROM gen ORDER BY a;
CREATE TABLE st(id INTEGER PRIMARY KEY, x INT, t TEXT, r REAL) STRICT;
INSERT INTO st VALUES (1, 42, 'ok', 1.5);
SELECT * FROM st;
PRAGMA foreign_keys = ON;
CREATE TABLE parent(id INTEGER PRIMARY KEY);
CREATE TABLE child(id INTEGER PRIMARY KEY, pid INTEGER REFERENCES parent(id) ON DELETE CASCADE);
INSERT INTO parent VALUES (1),(2);
INSERT INTO child VALUES (10, 1),(11, 1),(12, 2);
DELETE FROM parent WHERE id = 1;
SELECT id, pid FROM child ORDER BY id;
CREATE TABLE alt(a INTEGER, b TEXT, c REAL DEFAULT 1.5);
INSERT INTO alt VALUES (1, 'one', 2.5),(2, 'two', 3.5);
ALTER TABLE alt ADD COLUMN d INTEGER DEFAULT 99;
ALTER TABLE alt RENAME COLUMN b TO name;
ALTER TABLE alt DROP COLUMN c;
SELECT a, name, d FROM alt ORDER BY a;
CREATE TABLE partial(id INTEGER PRIMARY KEY, flag INTEGER, val TEXT CHECK(length(val) <= 10));
CREATE UNIQUE INDEX idx_partial ON partial(val) WHERE flag = 1;
INSERT INTO partial VALUES (1, 0, 'dup'),(2, 0, 'dup'),(3, 1, 'uniq');
SELECT id, flag, val FROM partial ORDER BY id;
SELECT soundex('Robert'), soundex('Rupert'), soundex('Ashcraft'), soundex('');
