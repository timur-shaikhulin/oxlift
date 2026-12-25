/* A struct passed by value in memory is the function's own copy (oxlift issue
   53): what one side does to it the other does not see. */
#include <stdio.h>
#include <string.h>

struct rec { long v[4]; };
struct big { char name[40]; struct rec r; double d; };

__attribute__((noinline)) static void bump(struct rec *p) { p->v[0] += 5; }

/* changes its own */
__attribute__((noinline)) static long own(struct rec r) { bump(&r); return r.v[0]; }
/* only reads it, while the caller's changes */
__attribute__((noinline)) static long other(struct rec r, struct rec *p) { bump(p); return r.v[0]; }
/* two of them, and what is after them */
__attribute__((noinline)) static long two(struct rec a, int k, struct rec b, int n) {
  a.v[k] = b.v[n];
  bump(&b);
  return a.v[0] * 1000 + b.v[0];
}
/* handed on, by a call that calls itself */
__attribute__((noinline)) static long down(struct rec r, int n) {
  bump(&r);
  return n ? down(r, n - 1) + r.v[0] : r.v[0];
}
__attribute__((noinline)) static struct big named(struct big b, const char *s) {
  strcpy(b.name, s);
  bump(&b.r);
  b.d *= 2;
  return b;
}
/* through a pointer */
static long (*volatile by)(struct rec) = own;

int main(void) {
  struct rec a = {{1, 2, 3, 4}}, b = {{1, 2, 3, 4}};
  struct big x = {"first", {{7, 8, 9, 10}}, 1.5}, y;
  bump(&a);
  bump(&b);
  printf("own: %ld", own(a));
  printf(", then %ld\n", own(a));
  printf("other: %ld", other(b, &b));
  printf(", then %ld\n", b.v[0]);
  printf("two: %ld", two(a, 0, b, 3));
  printf(", same: %ld\n", two(a, 1, a, 2));
  printf("down: %ld, a: %ld\n", down(a, 3), a.v[0]);
  y = named(x, "second");
  printf("%s %ld %g, %s %ld %g\n", x.name, x.r.v[0], x.d, y.name, y.r.v[0], y.d);
  printf("pointer: %ld, a: %ld %ld %ld %ld\n", by(a), a.v[0], a.v[1], a.v[2], a.v[3]);
  return 0;
}
