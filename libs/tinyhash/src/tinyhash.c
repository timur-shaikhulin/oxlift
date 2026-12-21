/* tinyhash: open addressing with linear probing (tinyhash.h). */
#include <stdlib.h>
#include <string.h>
#include "tinyhash.h"

struct th_entry {
  char *key;          /* NULL: empty; DELETED: a tombstone */
  long value;
};
struct th_table {
  struct th_entry *e;
  int cap, n, used;
};
static char deleted_mark;
#define DELETED (&deleted_mark)

unsigned th_hash(const char *s) {
  unsigned h = 2166136261u;
  while (*s) {
    h ^= (unsigned char)*s++;
    h *= 16777619u;
  }
  return h;
}

th_table *th_open(int n) {
  th_table *t = malloc(sizeof *t);
  int cap = 8;
  if (!t) return NULL;
  while (cap < 2 * n) cap *= 2;
  t->e = calloc((size_t)cap, sizeof *t->e);
  if (!t->e) { free(t); return NULL; }
  t->cap = cap; t->n = 0; t->used = 0;
  return t;
}

void th_close(th_table *t) {
  int i;
  if (!t) return;
  for (i = 0; i < t->cap; i++)
    if (t->e[i].key && t->e[i].key != DELETED) free(t->e[i].key);
  free(t->e);
  free(t);
}

static struct th_entry *find(const th_table *t, const char *key, int forInsert) {
  unsigned i = th_hash(key) & (unsigned)(t->cap - 1);
  struct th_entry *tomb = NULL;
  for (;;) {
    struct th_entry *e = &t->e[i];
    if (!e->key) return forInsert && tomb ? tomb : e;
    if (e->key == DELETED) {
      if (!tomb) tomb = e;
    } else if (strcmp(e->key, key) == 0) {
      return e;
    }
    i = (i + 1) & (unsigned)(t->cap - 1);
  }
}

static int grow(th_table *t) {
  struct th_entry *old = t->e;
  int oldcap = t->cap, i;
  t->e = calloc((size_t)oldcap * 2, sizeof *t->e);
  if (!t->e) { t->e = old; return -1; }
  t->cap = oldcap * 2; t->used = t->n;
  for (i = 0; i < oldcap; i++)
    if (old[i].key && old[i].key != DELETED) *find(t, old[i].key, 1) = old[i];
  free(old);
  return 0;
}

int th_put(th_table *t, const char *key, long value) {
  struct th_entry *e;
  if (2 * (t->used + 1) > t->cap && grow(t)) return -1;
  e = find(t, key, 1);
  if (e->key && e->key != DELETED) { e->value = value; return 0; }
  if (!e->key) t->used++;
  e->key = malloc(strlen(key) + 1);
  if (!e->key) return -1;
  strcpy(e->key, key);
  e->value = value;
  t->n++;
  return 1;
}

int th_get(const th_table *t, const char *key, long *out) {
  struct th_entry *e = find(t, key, 0);
  if (!e->key) return 0;
  *out = e->value;
  return 1;
}

int th_del(th_table *t, const char *key) {
  struct th_entry *e = find(t, key, 0);
  if (!e->key) return 0;
  free(e->key);
  e->key = DELETED;
  t->n--;
  return 1;
}

int th_count(const th_table *t) { return t->n; }
