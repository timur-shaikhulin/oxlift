/* tinyhash: a small hash table of strings to integers, the second library
** of oxlift's gates: it shows that a library is a
** directory of data. Public domain. */
#ifndef TINYHASH_H
#define TINYHASH_H

typedef struct th_table th_table;

/* A table with room for at least `n` entries; NULL when out of memory. */
th_table *th_open(int n);
/* Frees the table and its keys. */
void th_close(th_table *t);
/* Sets `key` to `value`; returns 1 if the key was new, 0 if it was replaced,
** -1 when out of memory. */
int th_put(th_table *t, const char *key, long value);
/* The value of `key` in *out; returns 1 if found, 0 if not. */
int th_get(const th_table *t, const char *key, long *out);
/* Removes `key`; returns 1 if it was there. */
int th_del(th_table *t, const char *key);
/* The number of entries. */
int th_count(const th_table *t);
/* FNV-1a of the string. */
unsigned th_hash(const char *s);

#endif
