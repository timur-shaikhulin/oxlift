// Global initializers in checked mode: nested records, padding, unions,
// bit-fields, arrays of records, addresses of globals and functions.
#include <stdio.h>
#include <string.h>

struct inner { char c; long l; short s; };
struct methods { int (*f)(int); const char *name; };
union num { double d; long long i; };
struct cfg {
  int a;
  unsigned flag1 : 1, flag2 : 3, flag3 : 4;
  struct inner in[2];
  union num u;
  struct methods m;
  const char *str;
  int *ptr;
  char tail[5];
};
static int f1(int x) { return x + 1; }
static int g = 42;
static struct cfg C = {7, 1, 5, 9, {{'x', 100000000000L, -3}, {'y', -1, 7}}, {.i = 0x0102030405060708LL},
                       {f1, "f1"}, "hello", &g, "abc"};
static struct { int n; const struct cfg *c; } holder = {1, &C};
static const int table[3][2] = {{1, 2}, {3, 4}, {5, 6}};

int main(void) {
  printf("%d %u %u %u\n", C.a, C.flag1, C.flag2, C.flag3);
  printf("%c %ld %d %c %ld %d\n", C.in[0].c, C.in[0].l, C.in[0].s, C.in[1].c, C.in[1].l, C.in[1].s);
  printf("%llx %d %s %s %d %s\n", C.u.i, C.m.f(5), C.m.name, C.str, *C.ptr, C.tail);
  printf("%d %d %d %d\n", holder.n, holder.c->a, table[2][1], (int)sizeof(struct cfg));
  C.flag2 = 6;
  C.in[1].s += 10;
  printf("%u %u %u %d\n", C.flag1, C.flag2, C.flag3, C.in[1].s);
  return 0;
}
