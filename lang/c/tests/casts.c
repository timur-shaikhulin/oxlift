// Pointers through casts: to void * and back, an allocator's memory as a
// record, a freed pointer, arrays reached element by element: a view finds
// each record's bytes at its address, as C does.
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

struct point {
  int x, y;
};

struct shape {
  int kind;
  struct point origin;           // a record inside: a projection
  struct point *corners;         // an array on the heap
  int ncorners;
  struct shape *next;
};

// a generic container: void * data, as SQLite's hash tables
struct entry {
  void *data;
  struct entry *next;
};
static struct entry *table;

static void put(void *data) {
  struct entry *e = malloc(sizeof *e);
  e->data = data;
  e->next = table;
  table = e;
}

static struct shape the_unit = {0, {0, 0}, 0, 0, 0};   // a global

static struct shape *new_shape(int kind, int n) {
  struct shape *s = malloc(sizeof *s);
  memset(s, 0, sizeof *s);
  s->kind = kind;
  s->corners = malloc(n * sizeof *s->corners);
  for (int i = 0; i < n; i++) {
    s->corners[i].x = kind * 10 + i;   // p + i: the array's elements
    s->corners[i].y = -i;
  }
  s->ncorners = n;
  return s;
}

static long area(const struct shape *s) {
  long a = s->origin.x + s->origin.y;
  const struct point *p = s->corners;
  for (int i = 0; i < s->ncorners; i++, p++)
    a += p->x * p->y;
  return a;
}

static void shift(struct point *p, int dx) {   // a pointer to a member
  p->x += dx;
  p->y -= dx;
}

static void destroy(void *data) {               // through void *
  struct shape *s = data;
  free(s->corners);
  free(s);
}

int main(void) {
  struct shape *list = 0;
  for (int k = 1; k <= 4; k++) {
    struct shape *s = new_shape(k, k + 1);
    shift(&s->origin, k);
    s->next = list;
    list = s;
    put(s);
  }
  the_unit.kind = 9;
  shift(&the_unit.origin, 3);
  struct shape copy = *list;                    // a struct copy
  copy.kind = 100;
  long total = area(&the_unit) + copy.kind;
  for (struct entry *e = table; e; e = e->next) {
    struct shape *s = e->data;                  // void * back: the same object
    total += area(s) * s->kind;
  }
  for (struct shape *s = list; s; s = s->next)
    total += s == (struct shape *)table->data;  // identity across the casts
  printf("%ld %d %d\n", total, list->corners[2].x, copy.origin.x);
  while (table) {
    struct entry *e = table;
    table = e->next;
    destroy(e->data);
    free(e);
  }
  struct shape *again = new_shape(7, 2);        // memory reused: new objects
  printf("%ld\n", area(again));
  destroy(again);
  return 0;
}
