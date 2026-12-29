// What an atomic operation is given and what it returns: `v = add(c, v)`
// stores c + the old v, though both values are v's in the Rust; and one on a
// record's field.
#include <stdio.h>

#define NOINLINE __attribute__((noinline))

struct rec {
  int id, kind;
};

NOINLINE static int added(int *c, int v) {
  do
    v = __atomic_fetch_add(c, v, __ATOMIC_SEQ_CST);
  while (v < 100);
  return v;
}

NOINLINE static int added_in(struct rec *r, int v, int n) {
  while (n--)
    v = __atomic_fetch_add(&r[v & 3].kind, v, __ATOMIC_SEQ_CST);
  return v;
}

NOINLINE static int taken(struct rec *r, int v) {
  return __atomic_exchange_n(&r->kind, v, __ATOMIC_SEQ_CST) * 100 + r->kind;
}

NOINLINE static int local(int n) {
  int c = n, sum = 0;
  int *volatile p = &c;                      // (c stays in memory)
  while (n--)
    sum += __atomic_fetch_sub(&c, n, __ATOMIC_SEQ_CST);
  return sum * 100 + *p;
}

int main(void) {
  int c = 1;
  printf("added %d\n", added(&c, 1));
  printf("to %d\n", c);

  struct rec r[4] = {{0, 5}, {1, 7}, {2, 11}, {3, 13}};
  printf("added in %d\n", added_in(r, 3, 6));
  printf("to %d %d %d %d\n", r[0].kind, r[1].kind, r[2].kind, r[3].kind);
  printf("taken %d\n", taken(&r[1], 3));
  printf("local %d\n", local(6));
  return 0;
}
