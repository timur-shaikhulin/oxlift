WITH RECURSIVE c(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM c WHERE n < 100000) SELECT length(group_concat(printf('%0600d', n), '')) FROM c;
